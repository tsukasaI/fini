use crate::colors::Colors;
use crate::normalize::{
    NormalizeResult, Problem, ProblemKind, line_after_pre_trim_fixes, mask_secret_lines,
    normalize_line_endings, trim_trailing_ws,
};
use crate::scan::{Action, RunResult};
use similar::{ChangeTag, DiffTag, TextDiff};
use std::borrow::Cow;
use std::fmt;
use std::io::{self, Write};
use std::path::Path;

/// A raw line break would forge output lines: `--quiet`'s one-path-per-line contract, or a fake
/// `Fixed: <other-file>` (issue #87).
#[must_use]
pub fn escape_line_breaks(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in escape_terminal_controls(s).chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push(c),
            '\u{2028}' | '\u{2029}' => out.push_str(&format!("\\u{{{:x}}}", u32::from(c))),
            c if c.is_control() => out.push_str(&format!("\\x{:02x}", u32::from(c))),
            c => out.push(c),
        }
    }
    out
}

/// Lines after the first are indented: the text can hold newlines the input's author chose (toml
/// echoes a quoted key's `\n`), and such a line must not start at column 0, where it would read as
/// output of its own.
#[must_use]
pub fn escape_multiline_message(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in escape_terminal_controls(&s.replace("\r\n", "\n"))
        .trim_end()
        .chars()
    {
        match c {
            '\n' => out.push_str("\n  "),
            '\r' => out.push_str("\\r"),
            '\t' => out.push(c),
            c if c.is_control() => out.push_str(&format!("\\x{:02x}", u32::from(c))),
            c => out.push(c),
        }
    }
    out
}

#[must_use]
pub fn safe_path_display(path: &Path) -> String {
    escape_line_breaks(&path.display().to_string())
}

pub fn eprint_line(args: fmt::Arguments<'_>) {
    // Not the std stderr print macro: it panics (exit 101) when stderr cannot be written.
    let _ = writeln!(io::stderr(), "{args}");
}

pub fn print_line(args: fmt::Arguments<'_>) -> io::Result<()> {
    writeln!(io::stdout(), "{args}")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputMode {
    Normal,
    Quiet,
    Diff,
}

pub struct OutputContext {
    pub(crate) mode: OutputMode,
    pub(crate) colors: Colors,
    pub(crate) verbose: bool,
    pub(crate) show_progress: bool,
}

impl OutputContext {
    pub fn new(mode: OutputMode, use_colors: bool, verbose: bool, show_progress: bool) -> Self {
        Self {
            mode,
            colors: Colors::new(use_colors),
            verbose: verbose && mode != OutputMode::Quiet,
            show_progress,
        }
    }
}

pub(crate) fn print_check_result(
    path: &Path,
    original: &str,
    result: &NormalizeResult,
    ctx: &OutputContext,
    remove_zero_width: bool,
) -> io::Result<()> {
    let mut stdout = io::stdout().lock();
    if ctx.mode == OutputMode::Quiet {
        return writeln!(stdout, "{}", safe_path_display(path));
    }

    print_check_report_to(
        &mut stdout,
        &safe_path_display(path),
        original,
        result,
        ctx.mode == OutputMode::Diff,
        &ctx.colors,
        remove_zero_width,
    )
}

/// `label` must already be safe to print as a line (see `safe_path_display`).
pub fn print_check_report_to<W: Write>(
    w: &mut W,
    label: &str,
    original: &str,
    result: &NormalizeResult,
    show_diff: bool,
    colors: &Colors,
    remove_zero_width: bool,
) -> io::Result<()> {
    let fallback_header = format!("{}Error:{} {}", colors.error, colors.reset(), label);
    let show_diff = if show_diff {
        DiffDisplay::Show
    } else {
        DiffDisplay::Hide
    };
    print_diff_or_header_to(
        w,
        &FileReport {
            label,
            original,
            result,
            remove_zero_width,
        },
        show_diff,
        &fallback_header,
    )?;
    print_problems_to(w, &result.problems)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DiffDisplay {
    Show,
    Hide,
}

struct FileReport<'a> {
    label: &'a str,
    original: &'a str,
    result: &'a NormalizeResult,
    remove_zero_width: bool,
}

struct MaskedPair {
    old: String,
    new: String,
}

// A diff that masking collapses to identical text takes the fallback branch too, so the problem
// list the caller prints next still gets a label (issue #104).
fn print_diff_or_header_to<W: Write>(
    w: &mut W,
    report: &FileReport<'_>,
    show_diff: DiffDisplay,
    fallback_header: &str,
) -> io::Result<()> {
    let FileReport {
        label,
        original,
        result,
        remove_zero_width,
    } = *report;
    let masked_diff = (show_diff == DiffDisplay::Show)
        .then(|| masked_pair(original, &result.content))
        .filter(|masked| masked.old != masked.new);

    if let Some(masked) = masked_diff {
        print_diff_to(w, label, &masked.old, &masked.new)?;
        if masked_diff_hides_changes(original, &result.content, &masked) {
            print_change_summary_to(w, original, &result.content, remove_zero_width)?;
        }
    } else {
        writeln!(w, "{fallback_header}")?;

        if result.has_changes() {
            print_change_summary_to(w, original, &result.content, remove_zero_width)?;
        }
    }
    Ok(())
}

// Line-ending, EOF-newline and trailing-whitespace fixes have no `ProblemKind`, so these
// bullets are their only report (issue #79). Bullets carry line numbers and category names
// only: they are printed next to masked diffs (issue #193).
fn print_change_summary_to<W: Write>(
    w: &mut W,
    original: &str,
    result_content: &str,
    remove_zero_width: bool,
) -> io::Result<()> {
    // Not the raw `original`: `str::lines()` doesn't split on a lone `\r` and the `\n` count below
    // doesn't see it, so a CR-only file would get wrong EOF/trailing-whitespace bullets (issue #83).
    let original_lf = normalize_line_endings(original);

    let orig_trailing_newlines = original_lf.len() - original_lf.trim_end_matches('\n').len();
    let result_trailing_newlines =
        result_content.len() - result_content.trim_end_matches('\n').len();

    if orig_trailing_newlines == 0 && result_trailing_newlines > 0 {
        writeln!(w, "  - missing EOF newline")?;
    } else if orig_trailing_newlines > 1 && result_trailing_newlines < orig_trailing_newlines {
        writeln!(w, "  - extra trailing newline(s) removed")?;
    }

    if original.contains('\r') {
        writeln!(w, "  - CRLF/CR line endings normalized to LF")?;
    }

    for (i, orig_line) in original_lf.lines().enumerate() {
        let after_earlier_fixes = line_after_pre_trim_fixes(orig_line, remove_zero_width);
        if after_earlier_fixes.len() != trim_trailing_ws(&after_earlier_fixes).len() {
            writeln!(w, "  - trailing whitespace at line {}", i + 1)?;
        }
    }
    Ok(())
}

pub fn print_problems_to<W: Write>(w: &mut W, problems: &[Problem]) -> io::Result<()> {
    for problem in problems {
        print_problem_to(w, problem)?;
    }
    Ok(())
}

fn print_problem_to<W: Write>(w: &mut W, problem: &Problem) -> io::Result<()> {
    match &problem.kind {
        ProblemKind::FullWidthSpace => {
            writeln!(w, "  - full-width space at line {}", problem.line)?;
        }
        ProblemKind::LeadingBlankLines { count } => {
            writeln!(w, "  - {} leading blank line(s)", count)?;
        }
        ProblemKind::ZeroWidthCharacter => {
            writeln!(w, "  - zero-width character at line {}", problem.line)?;
        }
        ProblemKind::ExcessiveBlankLines { found, limit } => {
            writeln!(
                w,
                "  - {} consecutive blank lines at line {} (limit: {})",
                found, problem.line, limit
            )?;
        }
        ProblemKind::CodeBlockRemnant => {
            writeln!(w, "  - code block remnant at line {}", problem.line)?;
        }
        ProblemKind::TodoComment => {
            writeln!(w, "  - TODO comment at line {}", problem.line)?;
        }
        ProblemKind::FixmeComment => {
            writeln!(w, "  - FIXME comment at line {}", problem.line)?;
        }
        ProblemKind::DebugCode { pattern } => {
            writeln!(w, "  - debug code '{}' at line {}", pattern, problem.line)?;
        }
        ProblemKind::SecretPattern { hint } => {
            writeln!(
                w,
                "  - potential secret ({}) at line {}",
                hint, problem.line
            )?;
        }
        ProblemKind::LongLine { length, limit } => {
            writeln!(
                w,
                "  - line {} is too long ({} > {} chars)",
                problem.line, length, limit
            )?;
        }
        ProblemKind::BidiControl => {
            writeln!(
                w,
                "  - bidirectional control character at line {}",
                problem.line
            )?;
        }
    }
    Ok(())
}

pub(crate) fn print_fix_result(
    path: &Path,
    original: &str,
    result: &NormalizeResult,
    ctx: &OutputContext,
    remove_zero_width: bool,
) -> io::Result<()> {
    let mut stdout = io::stdout().lock();
    match ctx.mode {
        OutputMode::Quiet => writeln!(stdout, "{}", safe_path_display(path))?,
        OutputMode::Diff => {
            // Not only when `problems` is non-empty: a change on a masked secret line can leave no
            // diff and no problem, so this header is the only line naming the file (#185).
            let (color, label) = if result.has_changes() {
                (ctx.colors.success, "Would fix:")
            } else {
                (ctx.colors.warning, "Detected:")
            };
            let display_path = safe_path_display(path);
            let fallback_header =
                format!("{}{}{} {}", color, label, ctx.colors.reset(), display_path);
            print_diff_or_header_to(
                &mut stdout,
                &FileReport {
                    label: &display_path,
                    original,
                    result,
                    remove_zero_width,
                },
                DiffDisplay::Show,
                &fallback_header,
            )?;
            print_problems_to(&mut stdout, &result.problems)?;
        }
        OutputMode::Normal => {
            for problem in &result.problems {
                if !matches!(problem.kind, ProblemKind::FullWidthSpace) {
                    continue;
                }
                writeln!(
                    stdout,
                    "{}Warning:{} {}:{} full-width space",
                    ctx.colors.warning,
                    ctx.colors.reset(),
                    safe_path_display(path),
                    problem.line
                )?;
            }

            if result.has_changes() {
                writeln!(
                    stdout,
                    "{}Fixed:{} {}",
                    ctx.colors.success,
                    ctx.colors.reset(),
                    safe_path_display(path)
                )?;
            } else {
                writeln!(
                    stdout,
                    "{}Detected:{} {}",
                    ctx.colors.warning,
                    ctx.colors.reset(),
                    safe_path_display(path)
                )?;
            }

            // Detection-only problems never change result.content, so a rewritten file must still
            // list them here: fix mode never fails on them, so this is their only report (issue #78).
            for problem in &result.problems {
                if problem.kind.is_detection_only() {
                    print_problem_to(&mut stdout, problem)?;
                }
            }
        }
    }
    Ok(())
}

/// Printed even under --quiet: a `fini:ignore` that hides a secret must stay reviewable
/// (issue #46). Returns how many of the suppressed detections were secrets; `label` must already
/// be safe to print as a line.
pub fn warn_suppressed_security_detections(
    label: &str,
    suppressed: &[Problem],
) -> io::Result<usize> {
    let mut secrets = 0;
    let mut stderr = io::stderr().lock();
    for problem in suppressed {
        let what = match &problem.kind {
            ProblemKind::SecretPattern { hint } => {
                secrets += 1;
                format!("potential secret ({hint})")
            }
            ProblemKind::BidiControl => String::from("bidirectional control character"),
            _ => continue,
        };
        writeln!(
            stderr,
            "Warning: {}:{} {what} suppressed by fini:ignore",
            label, problem.line
        )
        .map_err(|e| audit_write_error(&e))?;
    }
    Ok(secrets)
}

fn audit_write_error(e: &io::Error) -> io::Error {
    io::Error::new(
        e.kind(),
        format!("failed to write suppressed-secret audit to stderr: {e}"),
    )
}

pub(crate) fn print_checked(path: &Path, ctx: &OutputContext) -> io::Result<()> {
    writeln!(
        io::stdout().lock(),
        "{}Checked:{} {}",
        ctx.colors.info,
        ctx.colors.reset(),
        safe_path_display(path)
    )
}

pub(crate) fn print_skipped(path: &Path, reason: &str, ctx: &OutputContext) -> io::Result<()> {
    writeln!(
        io::stdout().lock(),
        "{}Skipping {}: {}{}",
        ctx.colors.info,
        reason,
        ctx.colors.reset(),
        safe_path_display(path)
    )
}

// Unconditional: masking does not depend on whether secret detection is enabled (issue #93).
#[must_use]
fn masked_pair(original: &str, content: &str) -> MaskedPair {
    MaskedPair {
        old: mask_secret_lines(original),
        new: mask_secret_lines(content),
    }
}

fn print_diff_to<W: Write>(
    w: &mut W,
    label: &str,
    original: &str,
    content: &str,
) -> io::Result<()> {
    let diff = TextDiff::from_lines(original, content);

    writeln!(w, "--- {label}")?;
    writeln!(w, "+++ {label}")?;

    for (idx, group) in diff.grouped_ops(3).iter().enumerate() {
        if idx > 0 {
            writeln!(w)?;
        }

        for op in group {
            for change in diff.iter_changes(op) {
                let sign = match change.tag() {
                    ChangeTag::Delete => '-',
                    ChangeTag::Insert => '+',
                    ChangeTag::Equal => ' ',
                };
                let text = change.to_string();
                // `similar` splits on a lone CR and adds no `\n` there; a raw CR would let the
                // next line overwrite this one on a terminal.
                match text.strip_suffix('\r') {
                    Some(body) => writeln!(w, "{sign}{}\\r", escape_terminal_controls(body))?,
                    None => write!(w, "{sign}{}", escape_terminal_controls(&text))?,
                }
            }
        }
    }
    Ok(())
}

// Other C0 controls pass through (decided in #213): `\t` and the line-ending `\n` must stay
// intact.
fn escape_terminal_controls(s: &str) -> Cow<'_, str> {
    let needs_escape = |c: char| c == '\u{1B}' || ('\u{80}'..='\u{9F}').contains(&c);
    if !s.contains(needs_escape) {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\u{1B}' => out.push_str("\\x1b"),
            c if needs_escape(c) => out.push_str(&format!("\\u{{{:x}}}", u32::from(c))),
            c => out.push(c),
        }
    }
    Cow::Owned(out)
}

// `masked` must be `masked_pair(original, content)`, i.e. the text passed to `print_diff_to`: the
// diff is taken on the lines as displayed.
fn masked_diff_hides_changes(original: &str, content: &str, masked: &MaskedPair) -> bool {
    let raw_old: Vec<&str> = original.split_inclusive('\n').collect();
    let raw_new: Vec<&str> = content.split_inclusive('\n').collect();
    let masked_old: Vec<&str> = masked.old.split_inclusive('\n').collect();
    let masked_new: Vec<&str> = masked.new.split_inclusive('\n').collect();
    if raw_old.len() != masked_old.len() || raw_new.len() != masked_new.len() {
        return true;
    }

    let diff = TextDiff::configure().diff_slices(&masked_old, &masked_new);
    for op in diff.ops() {
        let (tag, mut old, mut new) = op.as_tag_tuple();
        let hides = if tag == DiffTag::Equal {
            old.zip(new).any(|(i, j)| raw_old.get(i) != raw_new.get(j))
        } else {
            old.any(|i| raw_old.get(i) != masked_old.get(i))
                || new.any(|j| raw_new.get(j) != masked_new.get(j))
        };
        if hides {
            return true;
        }
    }
    false
}

pub(crate) fn print_summary(
    result: &RunResult,
    action: Action,
    ctx: &OutputContext,
) -> io::Result<()> {
    if ctx.mode == OutputMode::Quiet {
        return Ok(());
    }

    let colored = |color: &str, text: String| format!("{color}{text}{}", ctx.colors.reset());
    let mut parts = vec![];

    if action == Action::Check {
        if result.files_with_problems > 0 {
            parts.push(colored(
                ctx.colors.error,
                format!("{} files with problems", result.files_with_problems),
            ));
        }
    } else {
        if result.files_fixed > 0 {
            let label = if action == Action::Fix {
                "files fixed"
            } else {
                "files would be fixed"
            };
            parts.push(colored(
                ctx.colors.success,
                format!("{} {}", result.files_fixed, label),
            ));
        }
        if result.fullwidth_spaces > 0 {
            parts.push(colored(
                ctx.colors.warning,
                format!("{} warnings", result.fullwidth_spaces),
            ));
        }
    }

    if result.errors > 0 {
        parts.push(colored(
            ctx.colors.error,
            format!("{} errors", result.errors),
        ));
    }
    if result.skipped > 0 {
        parts.push(colored(
            ctx.colors.info,
            format!("{} files skipped (see --verbose)", result.skipped),
        ));
    }
    if result.excluded_arguments > 0 {
        parts.push(colored(
            ctx.colors.info,
            format!(
                "{} arguments excluded (see --verbose)",
                result.excluded_arguments
            ),
        ));
    }
    if result.suppressed > 0 {
        let secrets = if result.suppressed_secrets > 0 {
            format!(" ({} secrets)", result.suppressed_secrets)
        } else {
            String::new()
        };
        parts.push(colored(
            ctx.colors.warning,
            format!(
                "{} problems suppressed by fini:ignore{}",
                result.suppressed, secrets
            ),
        ));
    }

    if !parts.is_empty() {
        let mut stdout = io::stdout().lock();
        writeln!(stdout)?;
        writeln!(stdout, "{}", parts.join(", "))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_escape_multiline_message_escapes_controls_and_keeps_newline() {
        assert_eq!(
            escape_multiline_message("a\x1b[2J\u{85}b\rc\nd"),
            "a\\x1b[2J\\u{85}b\\rc\n  d",
            "controls must be escaped and the continuation line indented"
        );
    }

    #[test]
    fn test_escape_multiline_message_escapes_other_controls_but_not_tab() {
        assert_eq!(
            escape_multiline_message("a\x08b\x07c\x7fd\te"),
            "a\\x08b\\x07c\\x7fd\te",
            "C0 controls and DEL must be escaped while tab stays literal"
        );
    }

    #[test]
    fn test_escape_multiline_message_drops_the_cr_of_crlf_only() {
        assert_eq!(
            escape_multiline_message("a\r\nb\rc"),
            "a\n  b\\rc",
            "CRLF is one line break; a lone CR must be escaped"
        );
    }

    #[test]
    fn test_escape_multiline_message_indents_every_line_after_the_first() {
        assert_eq!(
            escape_multiline_message("unknown field `zz\nError: forged`\n"),
            "unknown field `zz\n  Error: forged`",
            "a line the input chose must not start at column 0"
        );
        assert_eq!(
            escape_multiline_message("line one\n  | x\n"),
            "line one\n    | x",
            "existing leading spaces must be kept after the continuation indent"
        );
    }

    #[test]
    fn test_safe_path_display_escapes_newline_and_cr() {
        assert_eq!(
            safe_path_display(Path::new("evil\nFixed: other.txt")),
            "evil\\nFixed: other.txt",
            "a newline in a path must not start a forged output line"
        );
        assert_eq!(
            safe_path_display(Path::new("a\rb")),
            "a\\rb",
            "a CR in a path must be escaped"
        );
    }

    #[test]
    fn test_safe_path_display_escapes_other_c0_and_line_separators() {
        assert_eq!(
            safe_path_display(Path::new("a\u{8}b\u{b}c\u{c}d\u{7f}e\u{2028}f\u{2029}g")),
            "a\\x08b\\x0bc\\x0cd\\x7fe\\u{2028}f\\u{2029}g",
            "C0 controls, DEL and Unicode line separators in a path must be escaped"
        );
        assert_eq!(
            safe_path_display(Path::new("a\tb")),
            "a\tb",
            "a tab in a path must stay literal"
        );
    }

    #[test]
    fn test_print_diff_to_shows_lone_cr_line_endings_on_separate_lines() {
        let mut out = Vec::new();
        print_diff_to(&mut out, "f", "a\rb\r", "a\nb\n").unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(!text.contains('\r'), "raw CR leaked: {text:?}");
        assert!(
            text.contains("-a\\r\n"),
            "removed line a must show its CR escaped: {text:?}"
        );
        assert!(
            text.contains("-b\\r\n"),
            "removed line b must show its CR escaped: {text:?}"
        );
    }

    #[test]
    fn test_print_diff_to_keeps_crlf_line_ending_as_is() {
        let mut out = Vec::new();
        print_diff_to(&mut out, "f", "a\r\n", "a\n").unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(
            text.contains("-a\r\n"),
            "a CRLF ending must be printed as is: {text:?}"
        );
    }

    // issue #213
    #[test]
    fn test_print_diff_to_escapes_esc_and_c1_but_keeps_tab() {
        let mut out = Vec::new();
        print_diff_to(&mut out, "f", "\x1b[8mhidden\n", "a\t\u{85}b\u{9f}\n").unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(
            !text.contains('\u{1B}') && !text.chars().any(|c| ('\u{80}'..='\u{9F}').contains(&c)),
            "raw control char leaked: {text:?}"
        );
        assert!(
            text.contains("-\\x1b[8mhidden\n"),
            "ESC in a removed line must be shown escaped: {text:?}"
        );
        assert!(
            text.contains("+a\t\\u{85}b\\u{9f}\n"),
            "C1 controls in an added line must be escaped and the tab kept: {text:?}"
        );
    }

    // issue #229
    #[test]
    fn test_safe_path_display_escapes_esc_and_c1() {
        assert_eq!(
            safe_path_display(Path::new("a\u{1b}[8mb\u{9b}c")),
            "a\\x1b[8mb\\u{9b}c",
            "ESC and C1 controls in a path must be escaped"
        );
    }

    #[test]
    fn test_diff_header_label_carries_no_raw_esc_or_c1() {
        let label = safe_path_display(Path::new("evil\u{1b}[2J\u{9b}x"));
        let mut out = Vec::new();
        print_diff_to(&mut out, &label, "a\n", "b\n").unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(
            !text.contains('\u{1B}') && !text.chars().any(|c| ('\u{80}'..='\u{9F}').contains(&c)),
            "raw control char leaked: {text:?}"
        );
        assert!(
            text.starts_with("--- evil\\x1b[2J\\u{9b}x\n"),
            "the diff header must carry the escaped label: {text:?}"
        );
    }

    const SECRET_LINE: &str = "password = \"hunter2hunter2\"";

    fn hides_changes(old: &str, new: &str) -> bool {
        let masked = masked_pair(old, new);
        masked_diff_hides_changes(old, new, &masked)
    }

    #[test]
    fn test_masked_diff_hides_changes_leading_blank_and_trailing_ws_before_secret() {
        let old = format!("\n{SECRET_LINE}  \n");
        let new = format!("{SECRET_LINE}\n");
        assert!(
            hides_changes(&old, &new),
            "a leading-blank and trailing-whitespace change hidden by masking around a secret must be reported"
        );
    }

    #[test]
    fn test_masked_diff_hides_changes_secret_line_missing_eof_newline() {
        let old = format!("x = 1\n{SECRET_LINE}");
        let new = format!("x = 1\n{SECRET_LINE}\n");
        assert!(
            hides_changes(&old, &new),
            "an EOF newline added after a secret line and hidden by masking must be reported"
        );
    }

    #[test]
    fn test_masked_diff_hides_changes_lone_cr_inside_secret_line() {
        let old = format!("{SECRET_LINE}\rfoo\n");
        let new = format!("{SECRET_LINE}\nfoo\n");
        assert!(
            hides_changes(&old, &new),
            "a lone-CR change inside a secret line and hidden by masking must be reported"
        );
    }

    #[test]
    fn test_masked_diff_hides_changes_false_without_secrets() {
        assert!(
            !hides_changes("a  \nb\n", "a\nb\n"),
            "a diff with no secret lines must not be reported as hidden"
        );
    }

    #[test]
    fn test_safe_path_display_leaves_normal_path_unchanged() {
        assert_eq!(
            safe_path_display(Path::new("src/main.rs")),
            "src/main.rs",
            "an ordinary path must be shown unchanged"
        );
    }
}
