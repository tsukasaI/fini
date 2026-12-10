use std::borrow::Cow;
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

// Other C0 controls pass through (decided in #213): `\t` and the line-ending `\n` must stay
// intact.
pub(super) fn escape_terminal_controls(s: &str) -> Cow<'_, str> {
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
    fn test_safe_path_display_leaves_normal_path_unchanged() {
        assert_eq!(
            safe_path_display(Path::new("src/main.rs")),
            "src/main.rs",
            "an ordinary path must be shown unchanged"
        );
    }
}
