use super::context::{OutputContext, OutputMode};
use super::diff::{masked_diff_hides_changes, masked_pair, print_diff_to};
use super::escape::safe_path_display;
use crate::colors::Colors;
use crate::normalize::{EofNewlineFix, FormatFixes, NormalizeResult, Problem, ProblemKind};
use std::io::{self, Write};
use std::path::Path;

pub(crate) fn print_check_result(
    path: &Path,
    original: &str,
    result: &NormalizeResult,
    ctx: &OutputContext,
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
    } = *report;
    let masked_diff = (show_diff == DiffDisplay::Show)
        .then(|| masked_pair(original, &result.content))
        .filter(|masked| masked.old != masked.new);

    if let Some(masked) = masked_diff {
        print_diff_to(w, label, &masked.old, &masked.new)?;
        if masked_diff_hides_changes(original, &result.content, &masked) {
            print_change_summary_to(w, &result.format_fixes)?;
        }
    } else {
        writeln!(w, "{fallback_header}")?;

        if result.has_changes() {
            print_change_summary_to(w, &result.format_fixes)?;
        }
    }
    Ok(())
}

// Line-ending, EOF-newline and trailing-whitespace fixes have no `ProblemKind`, so these
// bullets are their only report (issue #79). Bullets carry line numbers and category names
// only: they are printed next to masked diffs (issue #193).
fn print_change_summary_to<W: Write>(w: &mut W, fixes: &FormatFixes) -> io::Result<()> {
    match fixes.eof_newline {
        Some(EofNewlineFix::Added) => writeln!(w, "  - missing EOF newline")?,
        Some(EofNewlineFix::ExtraRemoved) => {
            writeln!(w, "  - extra trailing newline(s) removed")?;
        }
        None => {}
    }

    if fixes.line_endings {
        writeln!(w, "  - CRLF/CR line endings normalized to LF")?;
    }

    for line in &fixes.trailing_whitespace_lines {
        writeln!(w, "  - trailing whitespace at line {line}")?;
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
