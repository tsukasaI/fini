use super::escape::escape_terminal_controls;
use crate::normalize::mask_secret_lines;
use similar::{ChangeTag, DiffTag, TextDiff};
use std::io::{self, Write};

pub(super) struct MaskedPair {
    pub(super) old: String,
    pub(super) new: String,
}

// Unconditional: masking does not depend on whether secret detection is enabled (issue #93).
#[must_use]
pub(super) fn masked_pair(original: &str, content: &str) -> MaskedPair {
    MaskedPair {
        old: mask_secret_lines(original),
        new: mask_secret_lines(content),
    }
}

pub(super) fn print_diff_to<W: Write>(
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

// `masked` must be `masked_pair(original, content)`, i.e. the text passed to `print_diff_to`: the
// diff is taken on the lines as displayed.
pub(super) fn masked_diff_hides_changes(
    original: &str,
    content: &str,
    masked: &MaskedPair,
) -> bool {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::output::escape::safe_path_display;
    use std::path::Path;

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
}
