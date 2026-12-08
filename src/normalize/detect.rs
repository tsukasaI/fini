use std::borrow::Cow;
use std::sync::LazyLock;

use regex::Captures;
use regex::Regex;

use super::fix::{BOM, original_line};
use super::{Problem, ProblemKind};

const DEBUG_PATTERNS: &[&str] = &[
    "console.log(",
    "console.debug(",
    "console.warn(",
    "console.info(",
    "console.trace(",
    "console.table(",
    "console.dir(",
    "print(",
    "println!(",
    "dbg!(",
    "debugger",
];

const STRICT_DEBUG_EXTRA: &[&str] = &["console.error(", "eprintln!("];

struct SecretPattern {
    regex: Regex,
    hint: &'static str,
}

fn compile_pattern(source: &str) -> Regex {
    #[expect(
        clippy::expect_used,
        reason = "every source is a compile-time constant pattern"
    )]
    Regex::new(source).expect("constant regex compiles")
}

const PRIVATE_KEY_HINT: &str = "private key";

static PRIVATE_KEY_BEGIN: LazyLock<Regex> =
    LazyLock::new(|| compile_pattern(r"-----BEGIN\s+([A-Z0-9]+\s+)*PRIVATE\s+KEY(\s+BLOCK)?-----"));

static PRIVATE_KEY_END: LazyLock<Regex> =
    LazyLock::new(|| compile_pattern(r"-----END\s+([A-Z0-9]+\s+)*PRIVATE\s+KEY(\s+BLOCK)?-----"));

// The last marker on the line decides: BEGIN ... END on one line (a JSON string) leaves no
// block open, END ... BEGIN (two key files joined without a newline) opens the next.
fn private_key_open_after(text: &str) -> Option<bool> {
    let last_start = |regex: &Regex| regex.find_iter(text).last().map(|m| m.start());
    match (last_start(&PRIVATE_KEY_BEGIN), last_start(&PRIVATE_KEY_END)) {
        (Some(begin), Some(end)) => Some(begin > end),
        (Some(_), None) => Some(true),
        (None, Some(_)) => Some(false),
        (None, None) => None,
    }
}

static SECRET_PATTERNS: LazyLock<Vec<SecretPattern>> = LazyLock::new(|| {
    vec![
        SecretPattern {
            regex: PRIVATE_KEY_BEGIN.clone(),
            hint: PRIVATE_KEY_HINT,
        },
        SecretPattern {
            regex: compile_pattern(r"\b(AKIA|ASIA)[A-Z0-9]{16}\b"),
            hint: "AWS access key",
        },
        SecretPattern {
            regex: compile_pattern(
                r#"(?i)(aws[_-]?)?secret[_-]?access[_-]?key\s*[=:]\s*["'][a-zA-Z0-9/+]{20,}["']"#,
            ),
            hint: "AWS secret key",
        },
        SecretPattern {
            regex: compile_pattern(
                r#"(?i)(?<key>password|passwd|secret[_-]?key|api[_-]?key|auth[_-]?token|access[_-]?token)["']?\s*[=:]\s*["'](?<value>[a-zA-Z0-9_\-/+@#$%^&*!~.=]{8,})["']"#,
            ),
            hint: "hardcoded secret",
        },
        SecretPattern {
            // Only the dotenv/shell shape: looser (password = user_input, password: string)
            // flags ordinary code and schemas. The key word must end the name:
            // PASSWORD_RESET_URL, API_KEY_FILE hold URLs and paths. R: diffs mask the raw
            // original, where a lone \r is not a line break for plain m.
            regex: compile_pattern(
                r#"(?mR)^\s*(export\s+)?[A-Z0-9_]*(?<key>PASSWORD|PASSWD|SECRET_KEY|API_KEY|AUTH_TOKEN|ACCESS_TOKEN)=(?<value>[^\s"'$<{(\[][^\s]{7,})\s*$"#,
            ),
            hint: "hardcoded secret",
        },
        SecretPattern {
            regex: compile_pattern(r"(?i)bearer\s+[a-zA-Z0-9_\-\.]{20,}"),
            hint: "bearer token",
        },
        SecretPattern {
            regex: compile_pattern(r"gh[pousr]_[a-zA-Z0-9]{36,}|github_pat_[a-zA-Z0-9_]{22,}"),
            hint: "GitHub token",
        },
        SecretPattern {
            regex: compile_pattern(r"xox[baprs]-[a-zA-Z0-9\-]{10,}"),
            hint: "Slack token",
        },
        SecretPattern {
            regex: compile_pattern(r"sk_(live|test)_[a-zA-Z0-9]{20,}"),
            hint: "Stripe API key",
        },
    ]
});

const SECRET_SKIP_PATTERNS: &[&str] = &[
    "process.env",
    "os.environ",
    "std::env",
    "getenv",
    "ENV[",
    "ENV.fetch",
    "<your-",
    "${",
    "{{",
];

fn is_valid_marker(line: &str, marker: &str) -> bool {
    let bytes = line.as_bytes();
    let m = marker.as_bytes();
    debug_assert!(!m.is_empty(), "markers are non-empty constants");
    // Kept in release builds too: `windows(0)` panics, and an empty marker
    // must not match every line.
    if m.is_empty() {
        return false;
    }
    bytes.windows(m.len()).enumerate().any(|(i, w)| {
        w.eq_ignore_ascii_case(m)
            && matches!(
                bytes.get(i + m.len()),
                Some(b':' | b' ' | b'\t' | b'(') | None
            )
            // Not the previous byte: in `método` it is the tail of `é`, which
            // is not ASCII but is a letter. `i` starts an ASCII match, so
            // it is a char boundary.
            && !ends_with_word_char(&line[..i])
    })
}

fn ends_with_word_char(prefix: &str) -> bool {
    prefix
        .chars()
        .next_back()
        .is_some_and(|c| c.is_alphanumeric() || c == '_')
}

#[must_use]
pub(super) fn detect_todo_and_fixme_comments(
    content: &str,
    line_map: &[usize],
) -> (Vec<Problem>, Vec<Problem>) {
    let mut todos = Vec::new();
    let mut fixmes = Vec::new();

    for (line_idx, line) in content.lines().enumerate() {
        // Text after a fini:ignore directive is kind-list syntax, not code;
        // never scan it for markers (issue #95).
        let line = super::ignore::directive_start(line).map_or(line, |pos| &line[..pos]);
        // Not the raw line alone: an invisible character (e.g. the ZWJ/ZWNJ/
        // LRM/RLM the fixer keeps) inside or right after a marker would hide
        // it (issue #277).
        let stripped = stripped_if_changed(line);
        let has_marker = |marker: &str| {
            is_valid_marker(line, marker)
                || stripped
                    .as_deref()
                    .is_some_and(|s| is_valid_marker(s, marker))
        };
        if has_marker("TODO") {
            todos.push(Problem {
                line: original_line(line_map, line_idx),
                kind: ProblemKind::TodoComment,
            });
        }
        if has_marker("FIXME") {
            fixmes.push(Problem {
                line: original_line(line_map, line_idx),
                kind: ProblemKind::FixmeComment,
            });
        }
    }

    (todos, fixmes)
}

// Left word boundary: a match inside eprintln!( must not count as println!(.
fn contains_word_boundary(line: &str, pattern: &str) -> bool {
    if pattern.is_empty() {
        return false;
    }
    line.match_indices(pattern)
        .any(|(i, _)| !ends_with_word_char(&line[..i]))
}

fn first_debug_pattern(line: &str, extra: &[&'static str]) -> Option<&'static str> {
    let stripped = stripped_if_changed(line);
    DEBUG_PATTERNS
        .iter()
        .chain(extra.iter())
        .find(|p| {
            contains_word_boundary(line, p)
                || stripped
                    .as_deref()
                    .is_some_and(|s| contains_word_boundary(s, p))
        })
        .copied()
}

#[must_use]
pub(super) fn detect_debug_code(
    content: &str,
    strict_mode: bool,
    line_map: &[usize],
) -> Vec<Problem> {
    let extra: &[&str] = if strict_mode { STRICT_DEBUG_EXTRA } else { &[] };
    let mut problems = Vec::new();

    for (line_idx, line) in content.lines().enumerate() {
        if let Some(pattern) = first_debug_pattern(line, extra) {
            problems.push(Problem {
                line: original_line(line_map, line_idx),
                kind: ProblemKind::DebugCode {
                    pattern: pattern.trim_end_matches('('),
                },
            });
        }
    }

    problems
}

// Judged on the matched text, not the line: a skip marker anywhere on the line
// (password = "hunter2hunter2"  # ${) would otherwise defeat detection (#77).
fn skip_pattern_within_match(matched: &str) -> bool {
    SECRET_SKIP_PATTERNS.iter().any(|p| matched.contains(p))
}

const PLACEHOLDER_WORDS: &[&str] = &[
    "your",
    "xxx",
    "changeme",
    "example",
    "placeholder",
    "replace",
];

// Token-shaped patterns have no key/value groups and are never excused (the documented
// AKIAIOSFODNN7EXAMPLE must still be reported).
fn is_placeholder_value(caps: &Captures<'_>) -> bool {
    let (Some(key), Some(value)) = (caps.name("key"), caps.name("value")) else {
        return false;
    };
    let value = value.as_str().to_ascii_lowercase();
    let squash = |s: &str| -> String {
        s.chars()
            .filter(|c| !matches!(c, '_' | '-'))
            .collect::<String>()
            .to_ascii_lowercase()
    };
    let mut chars = value.chars();
    let repeated = chars.next().is_some_and(|first| chars.all(|c| c == first));
    repeated
        || PLACEHOLDER_WORDS.iter().any(|w| value.contains(w))
        || squash(&value) == squash(key.as_str())
}

fn first_reportable_secret(line: &str) -> Option<&'static str> {
    // Same raw + stripped match as `mask_secret_lines`, so
    // `--keep-zero-width` can't hide a split secret from the check
    // while the diff masks it.
    let stripped = stripped_if_changed(line);
    SECRET_PATTERNS.iter().find_map(|pattern| {
        // captures_iter (not captures): a skipped placeholder match must not hide a
        // later real secret matching the same pattern on the same line.
        let reportable = |text: &str| {
            pattern
                .regex
                .captures_iter(text)
                .any(|caps| !skip_pattern_within_match(&caps[0]) && !is_placeholder_value(&caps))
        };
        (reportable(line) || stripped.as_deref().is_some_and(reportable)).then_some(pattern.hint)
    })
}

#[must_use]
pub(super) fn detect_secret_patterns(content: &str, line_map: &[usize]) -> Vec<Problem> {
    let mut problems = Vec::new();

    for (line_idx, line) in content.lines().enumerate() {
        if let Some(hint) = first_reportable_secret(line) {
            problems.push(Problem {
                line: original_line(line_map, line_idx),
                kind: ProblemKind::SecretPattern { hint },
            });
        }
    }

    problems
}

// Not the marks LRM/RLM/ALM (U+200E, U+200F, U+061C): they only place neutral punctuation and
// appear in ordinary right-to-left text.
fn is_bidi_control(c: char) -> bool {
    matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

#[must_use]
pub(super) fn detect_bidi_controls(content: &str, line_map: &[usize]) -> Vec<Problem> {
    content
        .lines()
        .enumerate()
        .filter(|(_, line)| line.contains(is_bidi_control))
        .map(|(line_idx, _)| Problem {
            line: original_line(line_map, line_idx),
            kind: ProblemKind::BidiControl,
        })
        .collect()
}

// Superset of fix::ZERO_WIDTH_CHARS (enforced by a test). Stripping can switch a match off
// (U+000B/000C/0085/2028/2029 are regex \s, which bearer\s+ needs), so callers match the raw
// line as well. Not char::is_control(): it would also strip \t, merging tokens a tab separates.
fn is_mask_ignorable(c: char) -> bool {
    matches!(c,
        '\u{00}'..='\u{08}' | '\u{0B}'..='\u{0C}' | '\u{0E}'..='\u{1F}' | '\u{7F}'..='\u{9F}'
        | '\u{2028}' | '\u{2029}'
        | '\u{00AD}' | '\u{034F}' | '\u{061C}' | '\u{115F}' | '\u{1160}'
        | '\u{17B4}' | '\u{17B5}' | '\u{180B}'..='\u{180F}'
        | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}'
        | '\u{2060}'..='\u{206F}' | '\u{3164}' | '\u{FE00}'..='\u{FE0F}'
        | '\u{FEFF}' | '\u{FFA0}' | '\u{FFF0}'..='\u{FFF8}'
        | '\u{1BCA0}'..='\u{1BCA3}' | '\u{1D173}'..='\u{1D17A}'
        | '\u{E0000}'..='\u{E0FFF}')
}

fn strip_mask_ignorable(text: &str) -> Cow<'_, str> {
    if text.contains(is_mask_ignorable) {
        Cow::Owned(text.chars().filter(|&c| !is_mask_ignorable(c)).collect())
    } else {
        Cow::Borrowed(text)
    }
}

fn stripped_if_changed(text: &str) -> Option<String> {
    match strip_mask_ignorable(text) {
        Cow::Owned(s) => Some(s),
        Cow::Borrowed(_) => None,
    }
}

// Ignores SECRET_SKIP_PATTERNS and placeholder values: they only decide whether a match is
// reported, never whether a diff shows raw secret-shaped text (#77). Invisible characters are
// stripped regardless of --keep-zero-width. A private key is masked as a block, BEGIN through
// END, since only the BEGIN line matches a pattern; with no END it runs to the end of the
// content (over-masks rather than leaks).
#[must_use]
pub(crate) fn mask_secret_lines(content: &str) -> String {
    let patterns = &*SECRET_PATTERNS;
    let mut out = String::with_capacity(content.len());
    let mut in_private_key = false;

    for line in content.split_inclusive('\n') {
        let text = line.strip_suffix('\n').unwrap_or(line);
        let stripped = stripped_if_changed(text);
        let matches = |regex: &Regex| {
            regex.is_match(text) || stripped.as_deref().is_some_and(|s| regex.is_match(s))
        };
        let hint = if in_private_key {
            Some(PRIVATE_KEY_HINT)
        } else {
            patterns.iter().find(|p| matches(&p.regex)).map(|p| p.hint)
        };
        // Both views, and open wins: a marker split by an invisible character only
        // shows in the stripped text, while stripping can also remove a marker's own
        // whitespace (see `is_mask_ignorable`). Taking the first view that answers
        // would let a closing END in one view hide a BEGIN in the other; opening
        // wrongly only over-masks.
        let from_stripped = stripped.as_deref().and_then(private_key_open_after);
        let from_raw = private_key_open_after(text);
        in_private_key = match (from_stripped, from_raw) {
            (Some(true), _) | (_, Some(true)) => true,
            (Some(false), _) | (_, Some(false)) => false,
            (None, None) => in_private_key,
        };

        match hint {
            Some(hint) => {
                out.push_str("[line masked: potential ");
                out.push_str(hint);
                out.push(']');
                if line.ends_with('\n') {
                    out.push('\n');
                }
            }
            None => out.push_str(line),
        }
    }

    out
}

#[must_use]
pub(super) fn check_line_length(
    content: &str,
    max_length: usize,
    line_map: &[usize],
) -> Vec<Problem> {
    let content = content.strip_prefix(BOM).unwrap_or(content);
    let mut problems = Vec::new();

    for (line_idx, line) in content.lines().enumerate() {
        if line.len() <= max_length {
            continue;
        }
        let length = line.chars().count();
        if length > max_length {
            problems.push(Problem {
                line: original_line(line_map, line_idx),
                kind: ProblemKind::LongLine {
                    length,
                    limit: max_length,
                },
            });
        }
    }

    problems
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::normalize::identity_line_map;

    fn todo_and_fixme(content: &str) -> (Vec<Problem>, Vec<Problem>) {
        detect_todo_and_fixme_comments(content, &identity_line_map(content))
    }

    fn debug_problems(content: &str, strict: bool) -> Vec<Problem> {
        detect_debug_code(content, strict, &identity_line_map(content))
    }

    fn secret_problems(content: &str) -> Vec<Problem> {
        detect_secret_patterns(content, &identity_line_map(content))
    }

    #[test]
    fn debug_patterns_are_non_empty() {
        // contains_word_boundary treats an empty pattern as "never matches",
        // which would silently disable a pattern rather than flag every line.
        for pattern in DEBUG_PATTERNS.iter().chain(STRICT_DEBUG_EXTRA) {
            assert!(!pattern.is_empty(), "empty debug pattern");
        }
    }

    #[test]
    fn test_todo_basic() {
        let content = "// TODO: fix this\n";
        let (todos, _) = todo_and_fixme(content);
        assert_eq!(
            todos.len(),
            1,
            "a TODO comment must be reported exactly once: {content:?}"
        );
        assert_eq!(
            todos[0].line, 1,
            "the TODO must be reported on line 1: {content:?}"
        );
    }

    #[test]
    fn test_todo_case_insensitive() {
        let content = "// todo: fix\n";
        assert_eq!(
            todo_and_fixme(content).0.len(),
            1,
            "a lowercase todo must still be reported: {content:?}"
        );
        let content = "// Todo fix\n";
        assert_eq!(
            todo_and_fixme(content).0.len(),
            1,
            "a mixed-case Todo must still be reported: {content:?}"
        );
    }

    #[test]
    fn test_todo_requires_word_boundary() {
        let content = "use todoist;\n";
        assert!(
            todo_and_fixme(content).0.is_empty(),
            "todo inside a longer word must not be reported: {content:?}"
        );
    }

    #[test]
    fn test_fixme_detected() {
        let content = "# FIXME: broken\n";
        let (_, fixmes) = todo_and_fixme(content);
        assert_eq!(
            fixmes.len(),
            1,
            "a FIXME comment must be reported exactly once: {content:?}"
        );
    }

    #[test]
    fn test_todo_and_fixme_single_pass_separates_kinds() {
        let content = "// TODO: first\n// FIXME: second\n// TODO: third\n";
        let (todos, fixmes) = todo_and_fixme(content);
        assert_eq!(
            todos.iter().map(|p| p.line).collect::<Vec<_>>(),
            [1, 3],
            "the TODOs must be reported on lines 1 and 3 only: {content:?}"
        );
        assert_eq!(
            fixmes.iter().map(|p| p.line).collect::<Vec<_>>(),
            [2],
            "the FIXME must be reported on line 2 only: {content:?}"
        );
    }

    #[test]
    fn test_issue_95_directive_kind_list_not_detected_as_marker() {
        let content = "// fini:ignore-next-line todo\n";
        let (todos, _) = todo_and_fixme(content);
        assert!(
            todos.is_empty(),
            "a todo kind in an ignore-next-line list must not count as a TODO marker: {content:?}"
        );

        let content = "// TODO: x fini:ignore todo\n";
        let (todos, _) = todo_and_fixme(content);
        assert_eq!(
            todos.len(),
            1,
            "a real TODO before a fini:ignore todo list must still be reported: {content:?}"
        );
    }

    #[test]
    fn test_issue_277_marker_split_by_invisible_character() {
        for content in ["// TO\u{200D}DO: remove\n", "// TODO\u{200C}: remove\n"] {
            let (todos, fixmes) = todo_and_fixme(content);
            assert_eq!(todos.len(), 1, "TODO not found in {content:?}");
            assert!(fixmes.is_empty(), "unexpected FIXME in {content:?}");
        }

        let content = "# FIX\u{200E}ME later\n";
        let (todos, fixmes) = todo_and_fixme(content);
        assert!(
            todos.is_empty(),
            "FIXME split by U+200E must not be reported as a TODO: {content:?}"
        );
        assert_eq!(
            fixmes.len(),
            1,
            "FIXME split by U+200E must still be reported once: {content:?}"
        );
    }

    #[test]
    fn test_issue_277_directive_kind_list_stays_unscanned_when_split() {
        let content = "// fini:ignore-next-line to\u{200D}do\n";
        let (todos, _) = todo_and_fixme(content);
        assert!(
            todos.is_empty(),
            "kind-list text is not code, with or without invisible characters"
        );
    }

    #[test]
    fn test_issue_277_split_directive_does_not_hide_a_marker() {
        for content in [
            "// fini:ig\u{200D}nore to\u{200D}do\n",
            "// TO\u{200D}DO: x fini:ig\u{200D}nore\n",
        ] {
            let (todos, _) = todo_and_fixme(content);
            assert_eq!(todos.len(), 1, "TODO not reported in {content:?}");
        }
    }

    #[test]
    fn test_issue_277_marker_followed_by_right_to_left_mark() {
        let content = "# FIXME\u{200F}: later\n";
        let (_, fixmes) = todo_and_fixme(content);
        assert_eq!(
            fixmes.len(),
            1,
            "a FIXME followed by U+200F before the colon must still be reported: {content:?}"
        );
    }

    #[test]
    fn test_issue_277_strict_debug_pattern_split_by_invisible_character() {
        let content = "console\u{200C}.error(token);\n";
        assert!(
            debug_problems(content, false).is_empty(),
            "console.error split by U+200C must stay unreported without strict mode: {content:?}"
        );
        assert_eq!(
            debug_problems(content, true).len(),
            1,
            "console.error split by U+200C must be reported once in strict mode: {content:?}"
        );
    }

    #[test]
    fn test_bidi_controls_are_reported_per_line() {
        let content = "plain\n/* \u{202E} } \u{2066}if (isAdmin)\u{2069} \u{2066} begin */\nplain\nx = \"\u{202B}\"\n";
        let problems = detect_bidi_controls(content, &identity_line_map(content));
        assert_eq!(
            problems.iter().map(|p| p.line).collect::<Vec<_>>(),
            [2, 4],
            "bidi controls must be reported on lines 2 and 4 only: {content:?}, {problems:?}"
        );
        assert!(
            problems.iter().all(|p| p.kind == ProblemKind::BidiControl),
            "every problem here must be a BidiControl: {content:?}, {problems:?}"
        );
    }

    #[test]
    fn test_every_embedding_override_and_isolate_is_a_bidi_control() {
        for c in ('\u{202A}'..='\u{202E}').chain('\u{2066}'..='\u{2069}') {
            let content = format!("a{c}b\n");
            assert_eq!(
                detect_bidi_controls(&content, &identity_line_map(&content)).len(),
                1,
                "U+{:04X} not reported",
                u32::from(c)
            );
        }
    }

    #[test]
    fn test_marks_and_neighbouring_code_points_are_not_bidi_controls() {
        let content = "a\u{200E}b\u{200F}c\u{061C}d\u{2029}e\u{202F}f\u{2065}g\u{206A}h\n";
        assert!(
            detect_bidi_controls(content, &identity_line_map(content)).is_empty(),
            "marks and code points next to the bidi ranges must not be reported: {content:?}"
        );
    }

    #[test]
    fn test_issue_277_debug_pattern_split_by_invisible_character() {
        let content = "console\u{200C}.log(token);\n";
        let problems = debug_problems(content, false);
        assert_eq!(
            problems.len(),
            1,
            "console.log split by U+200C must be reported once: {content:?}, {problems:?}"
        );
        assert!(
            matches!(
                &problems[0].kind,
                ProblemKind::DebugCode { pattern } if *pattern == "console.log"
            ),
            "the split console.log must be reported as the console.log pattern: {content:?}, {problems:?}"
        );
    }

    #[test]
    fn test_debug_console_log() {
        let content = "console.log('test');\n";
        let problems = debug_problems(content, false);
        assert_eq!(
            problems.len(),
            1,
            "console.log must be reported once: {content:?}, {problems:?}"
        );
        assert!(
            matches!(
                &problems[0].kind,
                ProblemKind::DebugCode { pattern } if *pattern == "console.log"
            ),
            "the finding must name the console.log pattern: {content:?}, {problems:?}"
        );
    }

    #[test]
    fn test_debug_dbg_macro() {
        let content = "dbg!(value);\n";
        let problems = debug_problems(content, false);
        assert_eq!(
            problems.len(),
            1,
            "dbg! must be reported once: {content:?}, {problems:?}"
        );
    }

    #[test]
    fn test_debug_strict_includes_console_error() {
        let content = "console.error('fail');\n";
        assert!(
            debug_problems(content, false).is_empty(),
            "console.error must not be reported without strict mode: {content:?}"
        );
        assert_eq!(
            debug_problems(content, true).len(),
            1,
            "console.error must be reported once in strict mode: {content:?}"
        );
    }

    #[test]
    fn test_debug_strict_includes_eprintln() {
        let content = "eprintln!(\"fail\");\n";
        assert!(
            debug_problems(content, false).is_empty(),
            "eprintln! must not be reported without strict mode: {content:?}"
        );
        assert_eq!(
            debug_problems(content, true).len(),
            1,
            "eprintln! must be reported once in strict mode: {content:?}"
        );
    }

    #[test]
    fn test_debug_print_requires_word_boundary() {
        let content = "sprint(x);\n";
        assert!(
            debug_problems(content, false).is_empty(),
            "print( at the end of sprint( must not be reported: {content:?}"
        );
        let content = "pprint(x);\n";
        assert!(
            debug_problems(content, false).is_empty(),
            "print( at the end of pprint( must not be reported: {content:?}"
        );
    }

    #[test]
    fn test_debug_left_boundary_is_character_based() {
        let debug = |content: &str, strict: bool| debug_problems(content, strict);
        assert!(
            debug("éprintln!(\"x\");\n", false).is_empty(),
            "println! after an accented letter must not be reported"
        );
        assert!(
            debug("値print(x)\n", false).is_empty(),
            "print( after a CJK character must not be reported"
        );
        assert!(
            debug("_println!(\"x\");\n", false).is_empty(),
            "println! after an underscore must not be reported"
        );
        for content in [
            "(println!(\"x\");\n",
            "  println!(\"x\");\n",
            "println!(\"x\");\n",
        ] {
            assert_eq!(
                debug(content, false).len(),
                1,
                "println! after a paren, a space or the line start must be reported once: {content:?}"
            );
        }
        let problems = debug("eprintln!(\"x\");\n", true);
        assert_eq!(
            problems.len(),
            1,
            "eprintln! in strict mode must be reported once, not also as println!: {problems:?}"
        );
        assert!(
            matches!(
                &problems[0].kind,
                ProblemKind::DebugCode { pattern } if *pattern == "eprintln!"
            ),
            "the strict finding must name the eprintln! pattern: {problems:?}"
        );
    }

    #[test]
    fn test_secret_bearer_token() {
        let content = "Authorization: Bearer eyJhbGciOiJSUzI1NiIsInR5cCI6IkpXVCJ9\n";
        let problems = secret_problems(content);
        assert_eq!(
            problems.len(),
            1,
            "a Bearer token must be reported once: {content:?}, {problems:?}"
        );
        assert!(
            matches!(
                &problems[0].kind,
                ProblemKind::SecretPattern { hint } if *hint == "bearer token"
            ),
            "the finding must be the bearer token hint: {content:?}, {problems:?}"
        );
    }

    #[test]
    fn test_secret_github_token() {
        let content = "token = \"ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmn\"\n";
        let problems = secret_problems(content);
        assert_eq!(
            problems.len(),
            1,
            "a GitHub token must be reported once: {content:?}, {problems:?}"
        );
    }

    // Quoted so each input matches the "hardcoded secret" regex; only a skip pattern inside the
    // match suppresses it.
    #[test]
    fn test_secret_skip_env_var_reference() {
        for content in [
            "api_key = \"os.environ.API_KEY\"\n",
            "password = \"getenv.PASSWORD\"\n",
        ] {
            assert!(
                secret_problems(content).is_empty(),
                "an env var reference value must be skipped: {content:?}"
            );
        }
    }

    #[test]
    fn test_secret_skip_quoted_env_reference() {
        let content = "api_key = \"process.env.API_KEY\"\n";
        assert!(
            secret_problems(content).is_empty(),
            "a quoted process.env reference must be skipped: {content:?}"
        );
    }

    #[test]
    fn test_placeholder_value_not_detected() {
        for content in [
            "api_key = \"<your-api-key>\"\n",
            "api_key = \"${API_TOKEN}\"\n",
            "api_key = \"{{API_TOKEN}}\"\n",
            "api_key = \"ENV[API_TOKEN]\"\n",
        ] {
            assert!(
                secret_problems(content).is_empty(),
                "a placeholder value must not be reported: {content:?}"
            );
            assert!(
                SECRET_PATTERNS.iter().all(|p| !p.regex.is_match(content)),
                "placeholder now matches a secret regex, so only the skip list hides it: {content:?}"
            );
        }
    }

    #[test]
    fn test_bearer_with_line_separator_masked_and_detected() {
        let content = "Authorization: Bearer\u{2028}abcdefghijklmnopqrstuvwx\n";
        let problems = secret_problems(content);
        assert_eq!(
            problems.len(),
            1,
            "a bearer token after U+2028 must be reported once: {content:?}, {problems:?}"
        );
        assert!(
            matches!(
                &problems[0].kind,
                ProblemKind::SecretPattern { hint } if *hint == "bearer token"
            ),
            "the finding must be the bearer token hint: {content:?}, {problems:?}"
        );
        assert_eq!(
            mask_secret_lines(content),
            "[line masked: potential bearer token]\n",
            "masking must replace the whole line with the bearer token mask: {content:?}"
        );
    }

    #[test]
    fn test_secret_skipped_match_does_not_shadow_later_secret() {
        let content = "api_key = \"process.env.API_KEY\", password = \"hunter2hunter2\"\n";
        let problems = secret_problems(content);
        assert_eq!(
            problems.len(),
            1,
            "a skipped env reference must not hide the later password: {content:?}, {problems:?}"
        );
        assert!(
            matches!(
                &problems[0].kind,
                ProblemKind::SecretPattern { hint } if *hint == "hardcoded secret"
            ),
            "the surviving finding must be the hardcoded secret: {content:?}, {problems:?}"
        );
    }

    #[test]
    fn test_secret_trailing_comment_does_not_bypass_detection() {
        let content = "password = \"hunter2hunter2\"  # ${\n";
        let problems = secret_problems(content);
        assert_eq!(
            problems.len(),
            1,
            "a ${{ in a trailing comment must not hide the password: {content:?}, {problems:?}"
        );
        assert!(
            matches!(
                &problems[0].kind,
                ProblemKind::SecretPattern { hint } if *hint == "hardcoded secret"
            ),
            "the password finding must be the hardcoded secret hint: {content:?}, {problems:?}"
        );

        let content = "aws_access_key_id = \"AKIAQWERTYUIOPASDFGH\"  // {{\n";
        let problems = secret_problems(content);
        assert_eq!(
            problems.len(),
            1,
            "a {{{{ in a trailing comment must not hide the AWS key: {content:?}, {problems:?}"
        );
    }

    #[test]
    fn test_secret_trailing_comment_still_masked() {
        let masked = mask_secret_lines("password = \"hunter2hunter2\"  # ${\n");
        assert!(
            !masked.contains("hunter2hunter2"),
            "the password must not survive masking: {masked:?}"
        );
        assert!(
            masked.contains("[line masked: potential hardcoded secret]"),
            "the line must be replaced by the hardcoded secret mask: {masked:?}"
        );
    }

    #[test]
    fn test_line_length_under_limit() {
        let content = "short\n";
        assert!(
            check_line_length(content, 80, &identity_line_map(content)).is_empty(),
            "a line under the limit must not be reported: {content:?}"
        );
    }

    #[test]
    fn test_line_length_at_limit() {
        let line = format!("{}\n", "a".repeat(80));
        assert!(
            check_line_length(&line, 80, &identity_line_map(&line)).is_empty(),
            "a line exactly at the limit must not be reported: {line:?}"
        );
    }

    #[test]
    fn test_line_length_over_limit() {
        let line = format!("{}\n", "a".repeat(81));
        let problems = check_line_length(&line, 80, &identity_line_map(&line));
        assert_eq!(
            problems.len(),
            1,
            "a line one over the limit must be reported once: {line:?}, {problems:?}"
        );
        assert!(
            matches!(
                &problems[0].kind,
                ProblemKind::LongLine {
                    length: 81,
                    limit: 80
                }
            ),
            "the finding must carry length 81 and limit 80: {line:?}, {problems:?}"
        );
    }

    #[test]
    fn test_line_length_multibyte_shortcut() {
        let line = "ああああああ\n";
        assert!(
            check_line_length(line, 6, &identity_line_map(line)).is_empty(),
            "six multibyte chars must fit a limit of 6 although they exceed it in bytes: {line:?}"
        );
        assert_eq!(
            check_line_length(line, 5, &identity_line_map(line)).len(),
            1,
            "six multibyte chars must exceed a limit of 5: {line:?}"
        );
    }

    #[test]
    fn test_multiple_debug_on_same_line_reports_first() {
        let content = "console.log(dbg!(x));\n";
        let problems = debug_problems(content, false);
        assert_eq!(
            problems.len(),
            1,
            "two debug patterns on one line must give one problem: {content:?}, {problems:?}"
        );
    }

    #[test]
    fn test_mask_secret_lines_masks_matching_line() {
        let content = "password = \"supersecret123\"\nclean line\n";
        let masked = mask_secret_lines(content);
        assert!(
            !masked.contains("supersecret123"),
            "the secret value must not survive masking: {content:?}, {masked:?}"
        );
        assert!(
            masked.contains("[line masked: potential hardcoded secret]"),
            "the matching line must be replaced by the mask text: {content:?}, {masked:?}"
        );
        assert!(
            masked.contains("clean line\n"),
            "a clean neighbouring line must be kept as is: {content:?}, {masked:?}"
        );
    }

    #[test]
    fn test_mask_secret_lines_masks_dotenv_values() {
        for content in [
            "API_KEY=abcd1234efgh5678\n",
            "export X_PASSWORD=abcd1234efgh5678\n",
        ] {
            let masked = mask_secret_lines(content);
            assert!(
                !masked.contains("abcd1234"),
                "leaked in {content:?}: {masked:?}"
            );
            assert!(
                masked.contains("[line masked: potential hardcoded secret]"),
                "a dotenv secret line must be replaced by the mask text: {content:?}, {masked:?}"
            );
        }
    }

    #[test]
    fn test_mask_secret_lines_masks_dotenv_value_after_lone_cr() {
        for content in [
            "FOO=1\rAPI_KEY=abcd1234efgh5678\r",
            "FOO=1\rAPI_KEY=abcd1234efgh5678\n",
        ] {
            let masked = mask_secret_lines(content);
            assert!(
                !masked.contains("abcd1234"),
                "leaked in {content:?}: {masked:?}"
            );
        }
    }

    #[test]
    fn test_mask_secret_lines_leaves_non_matching_line_untouched() {
        // Unquoted, so it never matches the "hardcoded secret" value pattern in
        // the first place — this is not exercising skip-pattern behavior.
        let content = "password = process.env.PASSWORD\n";
        assert_eq!(
            mask_secret_lines(content),
            content,
            "a line that matches no secret pattern must be returned unchanged: {content:?}"
        );
    }

    #[test]
    fn test_mask_secret_lines_masks_even_when_skip_pattern_present() {
        let content = "api_key = \"process.env.API_KEY\"\n";
        assert!(
            secret_problems(content).is_empty(),
            "detection must skip the env reference here: {content:?}"
        );
        let masked = mask_secret_lines(content);
        assert!(
            !masked.contains("process.env.API_KEY"),
            "masking must still hide a value that detection skips: {content:?}, {masked:?}"
        );
        assert!(
            masked.contains("[line masked: potential hardcoded secret]"),
            "masking must still replace the line with the mask text: {content:?}, {masked:?}"
        );
    }

    #[test]
    fn test_mask_secret_lines_masks_secret_split_by_zero_width() {
        let masked = mask_secret_lines("password = \"hunter\u{200B}2hunter2\"\n");
        assert!(
            !masked.contains("hunter\u{200B}2hunter2"),
            "the secret with U+200B must not survive masking: {masked:?}"
        );
        assert!(
            !masked.contains("hunter2hunter2"),
            "the secret with U+200B removed must not appear either: {masked:?}"
        );
        assert!(
            masked.contains("[line masked: potential hardcoded secret]"),
            "the line must be replaced by the hardcoded secret mask: {masked:?}"
        );
    }

    const MASKED_KEY_LINE: &str = "[line masked: potential private key]";

    #[test]
    fn test_mask_secret_lines_masks_private_key_block_through_end_line() {
        let content = "before\n\
            -----BEGIN RSA PRIVATE KEY-----\n\
            FAKEBODY0001 \n\
            FAKEBODY0002\n\
            -----END RSA PRIVATE KEY-----\n\
            after\n";
        let masked = mask_secret_lines(content);
        assert_eq!(
            masked,
            format!(
                "before\n{}after\n",
                format!("{MASKED_KEY_LINE}\n").repeat(4)
            ),
            "every line of the block is masked, and nothing outside it"
        );
    }

    #[test]
    fn test_mask_secret_lines_masks_crlf_private_key_block() {
        let content =
            "-----BEGIN PRIVATE KEY-----\r\nFAKEBODY0001\r\n-----END PRIVATE KEY-----\r\nafter\r\n";
        let masked = mask_secret_lines(content);
        assert!(
            !masked.contains("FAKEBODY"),
            "the CRLF key body must be masked: {masked:?}"
        );
        assert!(
            masked.ends_with("after\r\n"),
            "the line after the key block must keep its CRLF ending: {masked:?}"
        );
    }

    #[test]
    fn test_mask_secret_lines_masks_unterminated_private_key_to_the_end() {
        let masked = mask_secret_lines("-----BEGIN PRIVATE KEY-----\nFAKEBODY0001\nFAKEBODY0002");
        assert_eq!(
            masked,
            format!("{MASKED_KEY_LINE}\n{MASKED_KEY_LINE}\n{MASKED_KEY_LINE}"),
            "an unterminated key block must be masked to the end of the file: {masked:?}"
        );
    }

    #[test]
    fn test_mask_secret_lines_single_line_private_key_opens_no_block() {
        let content =
            "key = \"-----BEGIN PRIVATE KEY-----\\nFAKE\\n-----END PRIVATE KEY-----\"\nafter\n";
        assert_eq!(
            mask_secret_lines(content),
            format!("{MASKED_KEY_LINE}\nafter\n"),
            "a single-line key literal must be masked without swallowing the next line: {content:?}"
        );
    }

    #[test]
    fn test_mask_secret_lines_end_line_split_by_invisible_character_closes_block() {
        let content =
            "-----BEGIN PRIVATE KEY-----\nFAKEBODY0001\n-----END PRI\u{200D}VATE KEY-----\nafter\n";
        let masked = mask_secret_lines(content);
        assert!(
            !masked.contains("FAKEBODY"),
            "the key body must be masked: {masked:?}"
        );
        assert!(
            masked.ends_with("after\n"),
            "an END line split by U+200D must still close the block so the next line survives: {masked:?}"
        );
    }

    #[test]
    fn test_mask_secret_lines_end_and_begin_on_one_line_opens_the_next_block() {
        let content = "-----BEGIN RSA PRIVATE KEY-----\nFAKEBODY0001\n\
            -----END RSA PRIVATE KEY----------BEGIN RSA PRIVATE KEY-----\n\
            FAKEBODY0002\n-----END RSA PRIVATE KEY-----\nafter\n";
        let masked = mask_secret_lines(content);
        assert!(
            !masked.contains("FAKEBODY"),
            "no body of either key block may survive: {masked:?}"
        );
        assert_eq!(
            masked.matches(MASKED_KEY_LINE).count(),
            5,
            "the five key-block lines must all be masked: {masked:?}"
        );
        assert!(
            masked.ends_with("]\nafter\n"),
            "the line after the second block must be kept: {masked:?}"
        );
    }

    #[test]
    fn test_mask_secret_lines_begin_split_by_vertical_tab_after_end_still_opens_block() {
        let content = "-----END PRIVATE KEY----------BEGIN\x0bPRIVATE KEY-----\n\
            MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQC7\n\
            -----END PRIVATE KEY-----\nx\n";
        let masked = mask_secret_lines(content);
        assert!(
            !masked.contains("MIIEvQ"),
            "the key body after a BEGIN split by a vertical tab must be masked: {masked:?}"
        );
        assert!(
            masked.ends_with("]\nx\n"),
            "the line after the block must be kept: {masked:?}"
        );
    }

    #[test]
    fn test_mask_secret_lines_masks_two_private_key_blocks() {
        let content = "-----BEGIN PRIVATE KEY-----\nFAKEBODY0001\n-----END PRIVATE KEY-----\n\
            between\n\
            -----BEGIN RSA PRIVATE KEY-----\nFAKEBODY0002\n-----END RSA PRIVATE KEY-----\n";
        let masked = mask_secret_lines(content);
        assert!(
            !masked.contains("FAKEBODY"),
            "no body of either key block may survive: {masked:?}"
        );
        assert_eq!(
            masked.matches("between\n").count(),
            1,
            "the text between the two blocks must be kept exactly once: {masked:?}"
        );
        assert_eq!(
            masked.matches(MASKED_KEY_LINE).count(),
            6,
            "all six key-block lines must be masked: {masked:?}"
        );
    }

    fn secret_hints(content: &str) -> Vec<&'static str> {
        secret_problems(content)
            .into_iter()
            .filter_map(|p| match p.kind {
                ProblemKind::SecretPattern { hint } => Some(hint),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn test_common_secret_shapes_are_detected() {
        for (line, hint) in [
            ("\"password\": \"hunter2hunter2\"", "hardcoded secret"),
            ("'api_key': 'abcd1234efgh5678'", "hardcoded secret"),
            ("password = \"dGVzdGRhdGE9PQ==\"", "hardcoded secret"),
            ("API_KEY=abcd1234efgh5678", "hardcoded secret"),
            ("export DB_PASSWORD=hunter2hunter2", "hardcoded secret"),
            ("-----BEGIN OPENSSH PRIVATE KEY-----", "private key"),
            ("-----BEGIN EC PRIVATE KEY-----", "private key"),
            ("-----BEGIN DSA PRIVATE KEY-----", "private key"),
            ("-----BEGIN ENCRYPTED PRIVATE KEY-----", "private key"),
            ("-----BEGIN PGP PRIVATE KEY BLOCK-----", "private key"),
            ("gho_0123456789abcdefghijABCDEFGHIJ012345", "GitHub token"),
            ("ghs_0123456789abcdefghijABCDEFGHIJ012345", "GitHub token"),
            (
                "github_pat_11AAAAAAA0abcdefghijkl_0123456789abcdefghij",
                "GitHub token",
            ),
            ("AKIAIOSFODNN7EXAMPLE", "AWS access key"),
            ("aws_access_key_id = ASIAIOSFODNN7EXAMPLE", "AWS access key"),
            ("xoxs-0123456789-abcdef", "Slack token"),
            ("MY_API_KEY=abcd1234efgh5678", "hardcoded secret"),
            ("DB_PASSWORD=abcd1234efgh5678", "hardcoded secret"),
            ("{ \"password\": \"hunter2hunter2\" }", "hardcoded secret"),
        ] {
            assert_eq!(
                secret_hints(&format!("{line}\n")),
                [hint],
                "this secret shape must be reported with exactly the expected hint: {line}"
            );
        }
    }

    #[test]
    fn test_unquoted_values_outside_the_dotenv_shape_are_not_secrets() {
        for line in [
            "password = user_input",
            "password: string",
            "api_key = get_api_key()",
            "API_KEY = load_key_from_vault()",
            "API_KEY=$OTHER_VARIABLE",
            "API_KEY=<your-api-key>",
            "API_KEY=(read from the vault)",
            "API_KEY=short",
            "XAKIAIOSFODNN7EXAMPLE",
            "AKIAIOSFODNN7EXAMPLEX",
            "-----BEGIN PUBLIC KEY-----",
            "-----BEGIN CERTIFICATE-----",
            "PASSWORD_RESET_URL=https://example.com/reset",
            "API_KEY_FILE=/run/secrets/api_key",
            "AUTH_TOKEN_URL=https://x.example/token",
            "PASSWORD_HASH_ALGORITHM=argon2id",
            "PASSWORD_MIN_LENGTH=12345678",
        ] {
            assert!(
                secret_hints(&format!("{line}\n")).is_empty(),
                "{line} must not be reported"
            );
        }
    }

    #[test]
    fn test_placeholder_values_are_not_secrets() {
        for line in [
            "OPENAI_API_KEY=sk-your-key-here",
            "API_KEY=your_api_key_here",
            "API_KEY=xxxxxxxx",
            "API_KEY=ENV.fetch(\"API_KEY\")",
            "{ \"password\": \"Password\" }",
            "\"password\": \"********\"",
            "\"access_token\": \"accessToken\"",
            "API_KEY=changeme123",
            "api_key = \"replace-with-real-key\"",
            "PASSWORD=example-password",
        ] {
            assert!(
                secret_hints(&format!("{line}\n")).is_empty(),
                "{line} must not be reported"
            );
        }
    }

    #[test]
    fn test_placeholder_value_is_still_masked_in_diffs() {
        let masked = mask_secret_lines("API_KEY=changeme123\n");
        assert!(
            !masked.contains("changeme123"),
            "a placeholder value must still be masked in diff output: {masked:?}"
        );
    }

    #[test]
    fn test_mask_secret_lines_masks_openssh_private_key_block() {
        let content = "-----BEGIN OPENSSH PRIVATE KEY-----\nFAKEBODY0001\n\
            -----END OPENSSH PRIVATE KEY-----\nafter\n";
        let masked = mask_secret_lines(content);
        assert!(
            !masked.contains("FAKEBODY"),
            "the OpenSSH key body must be masked: {masked:?}"
        );
        assert!(
            masked.ends_with("]\nafter\n"),
            "the line after the OpenSSH key block must be kept: {masked:?}"
        );
    }

    #[test]
    fn test_marker_requires_left_word_boundary() {
        for content in [
            "El m\u{e9}todo es simple\n",
            "MYTODO: later\n",
            "auto_fixme: x\n",
        ] {
            let (todos, fixmes) = todo_and_fixme(content);
            assert!(
                todos.is_empty() && fixmes.is_empty(),
                "a marker glued to a word on its left must not be reported: {content:?}"
            );
        }
        for content in ["//TODO: x\n", "#TODO x\n", "/*TODO x */\n"] {
            let (todos, _) = todo_and_fixme(content);
            assert_eq!(
                todos.len(),
                1,
                "a marker right after a comment opener must be reported once: {content:?}"
            );
        }
    }

    #[test]
    fn test_mask_set_is_superset_of_fixer_zero_width_set() {
        for c in crate::normalize::fix::ZERO_WIDTH_CHARS {
            assert!(
                is_mask_ignorable(*c),
                "U+{:04X} missing from mask set",
                u32::from(*c)
            );
        }
    }

    #[test]
    fn test_mask_secret_lines_masks_secret_split_by_other_invisibles() {
        for c in ['\u{00AD}', '\u{2062}', '\u{FE0F}', '\u{2066}', '\u{E0001}'] {
            let line = format!("token = \"ghp_ABCDEFGHIJKLMNOPQRS{c}TUVWXYZabcdefghijklmn\"\n");
            let masked = mask_secret_lines(&line);
            assert!(
                !masked.contains("ghp_"),
                "U+{:04X} leaked: {masked}",
                u32::from(c)
            );
            assert!(
                masked.contains("[line masked: potential"),
                "the line must be replaced by the mask text even when an invisible splits the token: {line:?}, {masked:?}"
            );
        }
    }

    #[test]
    fn test_secret_split_by_control_chars_is_masked_and_detected() {
        for c in [
            '\u{0001}', '\u{0008}', '\u{000B}', '\u{001F}', '\u{007F}', '\u{0085}', '\u{009F}',
            '\u{2028}', '\u{2029}',
        ] {
            let line = format!("token = \"ghp_ABCDEFGHIJKLMNOPQRS{c}TUVWXYZabcdefghijklmn\"\n");
            let masked = mask_secret_lines(&line);
            assert!(
                !masked.contains("ghp_"),
                "U+{:04X} leaked: {masked}",
                u32::from(c)
            );
            assert!(
                masked.contains("[line masked: potential"),
                "the line must be replaced by the mask text even when a control char splits the token: {line:?}, {masked:?}"
            );
            let problems = secret_problems(&line);
            assert_eq!(problems.len(), 1, "U+{:04X} not detected", u32::from(c));
        }
    }

    #[test]
    fn test_is_mask_ignorable_keeps_tab_newline_and_cr() {
        for c in ['\t', '\n', '\r', ' ', 'a'] {
            assert!(
                !is_mask_ignorable(c),
                "U+{:04X} must not be stripped",
                u32::from(c)
            );
        }
    }

    #[test]
    fn test_detect_secret_patterns_sees_through_invisibles_with_correct_line() {
        let content = "ok\naws_access_key_id = AKIA\u{00AD}ABCDEFGHIJKLMNOP\n";
        let problems = secret_problems(content);
        assert_eq!(
            problems.len(),
            1,
            "an AWS key split by a soft hyphen must be reported once: {content:?}, {problems:?}"
        );
        assert_eq!(
            problems[0].line, 2,
            "the AWS key finding must be on line 2: {content:?}, {problems:?}"
        );
    }

    #[test]
    fn test_mask_secret_lines_preserves_missing_eof_newline() {
        let content = "token = \"ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmn\"";
        let masked = mask_secret_lines(content);
        assert!(
            !masked.ends_with('\n'),
            "masking must not add a newline the input lacked: {content:?}, {masked:?}"
        );
        assert!(
            !masked.contains("ghp_"),
            "the token must not survive masking: {content:?}, {masked:?}"
        );
    }

    #[test]
    fn test_is_valid_marker_boundaries() {
        assert!(
            is_valid_marker("// TODO: fix", "TODO"),
            "a marker after a comment opener and a colon must be valid"
        );
        assert!(
            is_valid_marker("// TODO fix", "TODO"),
            "a marker followed by a space must be valid"
        );
        assert!(
            is_valid_marker("// TODO\ttab", "TODO"),
            "a marker followed by a tab must be valid"
        );
        assert!(
            is_valid_marker("// TODO(me)", "TODO"),
            "a marker followed by an opening paren must be valid"
        );
        assert!(
            is_valid_marker("TODO", "TODO"),
            "a marker that is the whole line must be valid"
        );
        assert!(
            !is_valid_marker("TODOLIST", "TODO"),
            "a marker that is a prefix of a longer word must not be valid"
        );
    }

    #[test]
    fn test_issue_75() {
        assert!(
            is_valid_marker("TODOLIST TODO: fix", "TODO"),
            "a standalone TODO after TODOLIST must be a valid marker"
        );

        let content = "// TODOLIST TODO: fix this\n";
        let (todos, _) = todo_and_fixme(content);
        assert_eq!(
            todos.len(),
            1,
            "a TODO after TODOLIST must be reported once: {content:?}"
        );
        assert_eq!(
            todos[0].line, 1,
            "the TODO after TODOLIST must be reported on line 1: {content:?}"
        );

        let content = "// FIXMELIST FIXME: broken\n";
        let (_, fixmes) = todo_and_fixme(content);
        assert_eq!(
            fixmes.len(),
            1,
            "a FIXME after FIXMELIST must be reported once: {content:?}"
        );
        assert_eq!(
            fixmes[0].line, 1,
            "the FIXME after FIXMELIST must be reported on line 1: {content:?}"
        );
    }
}
