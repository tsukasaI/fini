use super::detect;
use super::fix;
use super::format_fixes::{EofNewlineFix, FormatFixes};
use super::ignore;
use super::problem::Problem;

#[derive(Debug, Clone)]
pub struct NormalizeConfig {
    pub max_blank_lines: Option<usize>,
    pub remove_zero_width: bool,
    pub remove_leading_blanks: bool,
    pub fix_code_blocks: bool,
    pub detect_todos: bool,
    pub detect_fixmes: bool,
    pub detect_debug: bool,
    pub strict_debug: bool,
    pub detect_secrets: bool,
    pub detect_bidi: bool,
    pub max_line_length: Option<usize>,
    /// Larger files are skipped, not buffered: normalization makes several full-length copies and
    /// CHUNK_SIZE files run in parallel, so a multi-GB text file can OOM (#103).
    pub max_file_size: u64,
}

pub const DEFAULT_MAX_FILE_SIZE: u64 = 10 * 1024 * 1024;

impl Default for NormalizeConfig {
    fn default() -> Self {
        Self {
            max_blank_lines: None,
            remove_zero_width: true,
            remove_leading_blanks: true,
            fix_code_blocks: false,
            detect_todos: true,
            detect_fixmes: true,
            detect_debug: true,
            strict_debug: false,
            detect_secrets: true,
            detect_bidi: true,
            max_line_length: None,
            max_file_size: DEFAULT_MAX_FILE_SIZE,
        }
    }
}

#[derive(Debug, Clone)]
pub struct NormalizeResult {
    pub content: String,
    pub changed: bool,
    pub problems: Vec<Problem>,
    pub suppressed: Vec<Problem>,
    pub format_fixes: FormatFixes,
    pub ignores_only_fix_kinds: bool,
}

impl NormalizeResult {
    #[must_use]
    pub fn has_changes(&self) -> bool {
        self.changed
    }

    #[must_use]
    pub fn has_detection_problems(&self) -> bool {
        self.problems.iter().any(|p| p.kind.is_detection_only())
    }
}

pub(super) fn identity_line_map(content: &str) -> Vec<usize> {
    (1..=content.lines().count()).collect()
}

fn assert_line_map_covers(line_map: &[usize], content: &str) {
    debug_assert!(
        line_map.len() >= content.lines().count(),
        "line_map must have an entry for every line: map {} < lines {}",
        line_map.len(),
        content.lines().count()
    );
}

#[must_use]
pub fn normalize_content(content: &str, config: &NormalizeConfig) -> NormalizeResult {
    let mut result: String = fix::normalize_line_endings(content);
    let original_trailing_newlines = trailing_newlines(&result);
    let mut problems = vec![];

    // line_map[i]: original 1-indexed line of result line i (0-indexed). A fix that drops or
    // reorders lines must return an updated map, or later problems report post-fix line numbers
    // (#76).
    let mut line_map: Vec<usize> = identity_line_map(&result);

    if config.remove_zero_width {
        assert_line_map_covers(&line_map, &result);
        let (fixed, zero_width_problems) = fix::remove_zero_width_chars(&result, &line_map);
        result = fixed;
        problems.extend(zero_width_problems);
    }

    let started_with_bom = result.starts_with(fix::BOM);
    (result, line_map) = drop_lines(result, line_map, config, &mut problems);
    // Not a loop: dropping lines can bring a kept U+FEFF (`remove_zero_width: false`) to position
    // 0, where the next run reads it as a BOM and judges the text after it. One more pass does
    // that, and a U+FEFF at position 0 stays there, so it cannot happen twice.
    if !started_with_bom && result.starts_with(fix::BOM) {
        (result, line_map) = drop_lines(result, line_map, config, &mut problems);
    }

    assert_line_map_covers(&line_map, &result);
    let (fixed, fullwidth_problems) = fix::fix_fullwidth_spaces(&result, &line_map);
    result = fixed;
    problems.extend(fullwidth_problems);

    // `line_map` is no longer updated past this point: none of the remaining
    // fixes may remove or reorder a non-trailing line without threading a new
    // map through, the same way the fixes above do. Trailing-newline
    // collapsing below is fine as-is since it only shortens the tail.
    let (trimmed, trailing_whitespace_lines) = fix::remove_trailing_whitespace(&result, &line_map);
    result = trimmed;

    // Not judged at this step: the earlier fixes already drop the final newline through
    // `lines().join`, so the original is compared with the final content.
    result = fix::normalize_eof_newline(&result);
    let final_trailing_newlines = trailing_newlines(&result);
    let eof_newline = if original_trailing_newlines == 0 && final_trailing_newlines > 0 {
        Some(EofNewlineFix::Added)
    } else if final_trailing_newlines < original_trailing_newlines {
        Some(EofNewlineFix::ExtraRemoved)
    } else {
        None
    };

    if config.detect_todos || config.detect_fixmes {
        let (todo_problems, fixme_problems) =
            detect::detect_todo_and_fixme_comments(&result, &line_map);
        if config.detect_todos {
            problems.extend(todo_problems);
        }
        if config.detect_fixmes {
            problems.extend(fixme_problems);
        }
    }

    if config.detect_debug {
        problems.extend(detect::detect_debug_code(
            &result,
            config.strict_debug,
            &line_map,
        ));
    }

    if config.detect_secrets {
        problems.extend(detect::detect_secret_patterns(&result, &line_map));
    }

    if config.detect_bidi {
        problems.extend(detect::detect_bidi_controls(&result, &line_map));
    }

    if let Some(max_length) = config.max_line_length {
        problems.extend(detect::check_line_length(&result, max_length, &line_map));
    }

    let mut suppressed = vec![];
    let mut ignores_only_fix_kinds = false;
    if !problems.is_empty() {
        let ignore_map = ignore::parse_ignore_directives(&result, &line_map);
        ignores_only_fix_kinds = ignore_map.has_fix_kinds_only_directive();
        if !ignore_map.is_empty() {
            let (suppressed_here, kept_problems): (Vec<_>, Vec<_>) = problems
                .into_iter()
                .partition(|p| ignore_map.is_ignored(p.line, &p.kind));
            suppressed = suppressed_here;
            problems = kept_problems;
        }
    }

    let changed = result != content;

    NormalizeResult {
        content: result,
        changed,
        problems,
        suppressed,
        format_fixes: FormatFixes {
            line_endings: content.contains('\r'),
            eof_newline,
            trailing_whitespace_lines,
        },
        ignores_only_fix_kinds,
    }
}

fn drop_lines(
    mut result: String,
    mut line_map: Vec<usize>,
    config: &NormalizeConfig,
    problems: &mut Vec<Problem>,
) -> (String, Vec<usize>) {
    // Not after the blank-line fixes: removing a fence exposes blank lines, and the output
    // would then fail an immediate `fini --check`.
    if config.fix_code_blocks {
        assert_line_map_covers(&line_map, &result);
        let (fixed, new_line_map, code_block_problems) =
            fix::remove_code_block_remnants(&result, &line_map);
        result = fixed;
        line_map = new_line_map;
        problems.extend(code_block_problems);
    }

    if config.remove_leading_blanks {
        assert_line_map_covers(&line_map, &result);
        let (fixed, new_line_map, leading_problems) =
            fix::remove_leading_blank_lines(&result, &line_map);
        result = fixed;
        line_map = new_line_map;
        problems.extend(leading_problems);
    }

    if let Some(max) = config.max_blank_lines {
        assert_line_map_covers(&line_map, &result);
        let (fixed, new_line_map, blank_problems) =
            fix::limit_consecutive_blank_lines(&result, max, &line_map);
        result = fixed;
        line_map = new_line_map;
        problems.extend(blank_problems);
    }

    (result, line_map)
}

fn trailing_newlines(content: &str) -> usize {
    content.len() - content.trim_end_matches('\n').len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::normalize::ProblemKind;

    #[test]
    fn test_first_directive_on_line_decides() {
        for input in [
            "// TODO x fini:ignore fini:ignore-next-line\n// TODO y\n",
            "// see fini:ignored; fini:ignore-next-line\n// TODO y\n",
        ] {
            let result = normalize_content(input, &NormalizeConfig::default());
            assert!(
                result
                    .problems
                    .iter()
                    .any(|p| p.kind == ProblemKind::TodoComment && p.line == 2),
                "only the first directive on a line may apply, so the TODO on line 2 must still be reported: {input:?}"
            );
        }
    }

    #[test]
    fn test_ignore_next_line_does_not_suppress_fix_kind() {
        for input in [
            "# fini:ignore-next-line\na\u{3000}b\n",
            "# fini:ignore-next-line fullwidth\na\u{3000}b\n",
        ] {
            let result = normalize_content(input, &NormalizeConfig::default());
            assert!(
                result.suppressed.is_empty(),
                "a fix kind must never land in the suppressed list: {input:?}"
            );
            assert!(
                result
                    .problems
                    .iter()
                    .any(|p| p.kind == ProblemKind::FullWidthSpace && p.line == 2),
                "the fullwidth space on line 2 must still be reported despite ignore-next-line: {input:?}"
            );
        }
    }

    #[test]
    fn test_ignore_does_not_suppress_zero_width() {
        let result = normalize_content("x\u{200B}y # fini:ignore\n", &NormalizeConfig::default());
        assert!(
            result.suppressed.is_empty(),
            "a zero width fix must never land in the suppressed list: {result:?}"
        );
        assert!(
            result
                .problems
                .iter()
                .any(|p| p.kind == ProblemKind::ZeroWidthCharacter && p.line == 1),
            "the zero width character on line 1 must still be reported despite fini:ignore: {result:?}"
        );
    }

    #[test]
    fn test_fix_kinds_only_directive_sets_flag() {
        let config = NormalizeConfig::default();
        let flagged = |input: &str| normalize_content(input, &config).ignores_only_fix_kinds;
        assert!(
            flagged("a\u{3000}b # fini:ignore fullwidth\n"),
            "a directive naming only fullwidth must set the fix-kinds-only flag"
        );
        assert!(
            !flagged("a\u{3000}b # fini:ignore\n"),
            "a bare directive must not set the fix-kinds-only flag"
        );
        assert!(
            !flagged("a\u{3000}b # fini:ignore todo\n"),
            "a directive naming a detection kind must not set the fix-kinds-only flag"
        );
    }

    #[test]
    fn test_ignored_problems_recorded_as_suppressed() {
        let input = "password = \"supersecret123\" # fini:ignore secret\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        assert!(
            result
                .problems
                .iter()
                .all(|p| !matches!(p.kind, ProblemKind::SecretPattern { .. })),
            "the ignored secret must be gone from the reported problems: {input:?}, {result:?}"
        );
        assert_eq!(
            result.suppressed.len(),
            1,
            "the ignored secret must be recorded once as suppressed: {input:?}, {result:?}"
        );
        assert!(
            matches!(result.suppressed[0].kind, ProblemKind::SecretPattern { .. }),
            "the suppressed record must be the secret finding: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_ignore_directive_suppressed_line_uses_original_number_after_shift() {
        let input = "\n\npassword = \"supersecret123\" # fini:ignore secret\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        assert_eq!(
            result.suppressed.len(),
            1,
            "the suppressed secret must be recorded once: {input:?}, {result:?}"
        );
        assert_eq!(
            result.suppressed[0].line, 3,
            "the suppressed secret must keep line 3 although leading blanks were removed: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_ignore_next_line_targets_literal_next_line_after_shift() {
        let input = "\n\n// fini:ignore-next-line\n// TODO: x\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        assert!(
            result
                .problems
                .iter()
                .all(|p| !matches!(p.kind, ProblemKind::TodoComment)),
            "the TODO on the line after the directive must be suppressed: {input:?}, {result:?}"
        );
        assert_eq!(
            result.suppressed.len(),
            1,
            "the suppressed TODO must be recorded once: {input:?}, {result:?}"
        );
        assert_eq!(
            result.suppressed[0].line, 4,
            "the suppressed TODO must keep line 4 although leading blanks were removed: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_no_directives_leaves_suppressed_empty() {
        let input = "// TODO: fix this\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        assert!(
            result.suppressed.is_empty(),
            "without a directive nothing may be suppressed: {input:?}, {result:?}"
        );
        assert_eq!(
            result.problems.len(),
            1,
            "without a directive the TODO must be reported once: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_add_eof_newline_when_missing() {
        let input = "hello";
        let result = normalize_content(input, &NormalizeConfig::default());
        assert_eq!(
            result.content, "hello\n",
            "a missing final newline must be added: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_no_change_when_eof_newline_exists() {
        let input = "hello\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        assert_eq!(
            result.content, "hello\n",
            "content that already ends with one newline must stay unchanged: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_normalize_multiple_trailing_newlines() {
        let input = "hello\n\n\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        assert_eq!(
            result.content, "hello\n",
            "extra trailing newlines must collapse to one: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_normalize_multiple_trailing_newlines_with_content() {
        let input = "line1\nline2\n\n\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        assert_eq!(
            result.content, "line1\nline2\n",
            "extra trailing newlines after several lines must collapse to one: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_crlf_to_lf() {
        let input = "line1\r\nline2\r\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        assert_eq!(
            result.content, "line1\nline2\n",
            "CRLF line endings must become LF: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_cr_only_to_lf() {
        let input = "line1\rline2\r";
        let result = normalize_content(input, &NormalizeConfig::default());
        assert_eq!(
            result.content, "line1\nline2\n",
            "lone CR line endings must become LF: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_mixed_line_endings() {
        let input = "line1\r\nline2\rline3\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        assert_eq!(
            result.content, "line1\nline2\nline3\n",
            "CRLF, CR and LF mixed in one file must all become LF: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_lf_unchanged() {
        let input = "line1\nline2\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        assert_eq!(
            result.content, "line1\nline2\n",
            "LF-only content must stay unchanged: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_remove_trailing_spaces() {
        let input = "hello   \nworld  \n";
        let result = normalize_content(input, &NormalizeConfig::default());
        assert_eq!(
            result.content, "hello\nworld\n",
            "trailing spaces must be removed from every line: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_remove_trailing_tabs() {
        let input = "hello\t\t\nworld\t\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        assert_eq!(
            result.content, "hello\nworld\n",
            "trailing tabs must be removed from every line: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_preserve_blank_lines() {
        let input = "line1\n\nline2\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        assert_eq!(
            result.content, "line1\n\nline2\n",
            "a single blank line between lines must be kept: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_preserve_indentation() {
        let input = "    indented\n\tTabbed\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        assert_eq!(
            result.content, "    indented\n\tTabbed\n",
            "leading spaces and tabs must be kept: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_mixed_trailing_whitespace() {
        let input = "hello  \t \nworld\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        assert_eq!(
            result.content, "hello\nworld\n",
            "mixed trailing spaces and tabs must be removed: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_detect_fullwidth_space() {
        let input = "hello\u{3000}world\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        assert!(
            result
                .problems
                .iter()
                .any(|p| p.kind == ProblemKind::FullWidthSpace),
            "a fullwidth space must be reported: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_fix_fullwidth_space() {
        let input = "hello\u{3000}world\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        assert_eq!(
            result.content, "hello world\n",
            "a fullwidth space must become an ASCII space: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_report_fullwidth_space_line_number() {
        let input = "line1\nline2\u{3000}here\nline3\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        let problem = result
            .problems
            .iter()
            .find(|p| p.kind == ProblemKind::FullWidthSpace);
        assert!(
            problem.is_some(),
            "the fullwidth space must be reported: {input:?}"
        );
        assert_eq!(
            problem.unwrap().line,
            2,
            "the fullwidth space must be reported on line 2: {input:?}"
        );
    }

    #[test]
    fn test_multiple_fullwidth_spaces() {
        let input = "a\u{3000}b\u{3000}c\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        assert_eq!(
            result.content, "a b c\n",
            "every fullwidth space must become an ASCII space: {input:?}, {result:?}"
        );
        assert_eq!(
            result
                .problems
                .iter()
                .filter(|p| p.kind == ProblemKind::FullWidthSpace)
                .count(),
            2,
            "each of the two fullwidth spaces must be reported: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_has_changes_when_content_modified() {
        let input = "hello";
        let result = normalize_content(input, &NormalizeConfig::default());
        assert!(
            result.has_changes(),
            "adding a final newline must count as a change: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_no_changes_when_content_already_normalized() {
        let input = "hello\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        assert!(
            !result.has_changes(),
            "already normalized content must report no change: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_has_changes_with_trailing_whitespace() {
        let input = "hello   \n";
        let result = normalize_content(input, &NormalizeConfig::default());
        assert!(
            result.has_changes(),
            "removing trailing whitespace must count as a change: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_remove_leading_blank_lines() {
        let input = "\n\n\nhello\nworld\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        assert_eq!(
            result.content, "hello\nworld\n",
            "all leading blank lines must be removed: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_single_leading_blank_line() {
        let input = "\nhello\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        assert_eq!(
            result.content, "hello\n",
            "a single leading blank line must be removed: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_no_leading_blank_lines_unchanged() {
        let input = "hello\nworld\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        assert_eq!(
            result.content, "hello\nworld\n",
            "content without leading blank lines must stay unchanged: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_keep_leading_blanks_when_disabled() {
        let config = NormalizeConfig {
            remove_leading_blanks: false,
            ..NormalizeConfig::default()
        };
        let input = "\n\nhello\n";
        let result = normalize_content(input, &config);
        assert_eq!(
            result.content, "\n\nhello\n",
            "leading blank lines must be kept when removal is disabled: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_leading_blank_problem_reports_count() {
        let input = "\n\n\nhello\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        let problem = result
            .problems
            .iter()
            .find(|p| matches!(p.kind, ProblemKind::LeadingBlankLines { .. }));
        assert!(
            problem.is_some(),
            "removing leading blank lines must be reported: {input:?}"
        );
        let ProblemKind::LeadingBlankLines { count } = problem.unwrap().kind else {
            panic!("expected a LeadingBlankLines problem");
        };
        assert_eq!(
            count, 3,
            "the report must say 3 leading blank lines were removed: {input:?}"
        );
    }

    #[test]
    fn test_whitespace_only_normalizes_in_one_pass_when_keeping_leading_blanks() {
        let config = NormalizeConfig {
            remove_leading_blanks: false,
            ..NormalizeConfig::default()
        };
        for input in ["\n \n", "\r\r", "\n\n\n"] {
            let once = normalize_content(input, &config).content;
            assert_eq!(
                once, "",
                "whitespace-only input must normalize to empty in one pass: {input:?}"
            );
            assert_eq!(
                normalize_content(&once, &config).content,
                once,
                "a second pass over the normalized output must not change it: {input:?}"
            );
        }
    }

    #[test]
    fn test_bom_does_not_block_leading_blank_removal() {
        let input = "\u{FEFF}\n\nfoo\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        assert_eq!(
            result.content, "\u{FEFF}foo\n",
            "leading blank lines after a BOM must be removed while the BOM stays: {input:?}, {result:?}"
        );
        let problem = result
            .problems
            .iter()
            .find(|p| matches!(p.kind, ProblemKind::LeadingBlankLines { count: 2 }));
        assert_eq!(
            problem.map(|p| p.line),
            Some(1),
            "the removal of 2 leading blanks must be reported on line 1: {input:?}"
        );
        let again = normalize_content(&result.content, &NormalizeConfig::default());
        assert_eq!(
            again.content, result.content,
            "normalizing the output again must not change it: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_bom_only_and_blank_inputs_do_not_panic_and_are_idempotent() {
        for fix_code_blocks in [false, true] {
            for remove_leading_blanks in [true, false] {
                let config = NormalizeConfig {
                    fix_code_blocks,
                    remove_leading_blanks,
                    ..NormalizeConfig::default()
                };
                let mut inputs = vec![
                    "\u{FEFF}",
                    "\u{FEFF}\n",
                    "\u{FEFF}\n\n",
                    "\u{FEFF} \n",
                    "\u{FEFF}\r\n",
                ];
                if fix_code_blocks {
                    inputs.extend(["\u{FEFF}```\n", "\u{FEFF}```py\n```\n"]);
                }
                for input in inputs {
                    let first = normalize_content(input, &config);
                    assert_eq!(
                        first.content, "\u{FEFF}\n",
                        "a BOM with only blank or fence-only content must normalize to a BOM and one newline: {input:?} (fix_code_blocks={fix_code_blocks}, remove_leading_blanks={remove_leading_blanks})"
                    );
                    let second = normalize_content(&first.content, &config);
                    assert_eq!(
                        second.content, first.content,
                        "a second pass over the BOM-only output must not change it: {input:?} (fix_code_blocks={fix_code_blocks}, remove_leading_blanks={remove_leading_blanks})"
                    );
                    assert!(
                        second.problems.is_empty(),
                        "a second pass over the BOM-only output must report no problems: {input:?} (fix_code_blocks={fix_code_blocks}, remove_leading_blanks={remove_leading_blanks})"
                    );
                }
            }
        }
    }

    #[test]
    fn test_bom_does_not_block_first_line_fence_removal() {
        let config = NormalizeConfig {
            fix_code_blocks: true,
            ..NormalizeConfig::default()
        };
        let input = "\u{FEFF}```py\nx\n```\n";
        let result = normalize_content(input, &config);
        assert_eq!(
            result.content, "\u{FEFF}x\n",
            "a fence on the first line after a BOM must be removed while the BOM stays: {input:?}, {result:?}"
        );
        assert!(
            result
                .problems
                .iter()
                .any(|p| matches!(p.kind, ProblemKind::CodeBlockRemnant) && p.line == 1),
            "the removed fence on line 1 must be reported as a code block remnant: {input:?}, {result:?}"
        );
        let again = normalize_content(&result.content, &config);
        assert_eq!(
            again.content, result.content,
            "normalizing the output again must not change it: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_remove_zwsp() {
        let input = "hello\u{200B}world\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        assert_eq!(
            result.content, "helloworld\n",
            "a zero width space must be removed: {input:?}, {result:?}"
        );
    }

    fn assert_untouched_by_zero_width_removal(input: &str) {
        let result = normalize_content(input, &NormalizeConfig::default());
        assert_eq!(
            result.content, input,
            "a kept invisible character must not be removed: {result:?}"
        );
        assert!(
            !result
                .problems
                .iter()
                .any(|p| matches!(p.kind, ProblemKind::ZeroWidthCharacter)),
            "nothing was removed, so nothing may be reported: {:?}",
            result.problems
        );
    }

    #[test]
    fn test_keeps_zwj_in_emoji_sequence() {
        assert_untouched_by_zero_width_removal("\u{1F468}\u{200D}\u{1F4BB}\n");
    }

    #[test]
    fn test_keeps_zwnj_in_persian_text() {
        assert_untouched_by_zero_width_removal(
            "\u{0645}\u{06CC}\u{200C}\u{062E}\u{0648}\u{0627}\u{0647}\u{0645}\n",
        );
    }

    #[test]
    fn test_keeps_directional_marks() {
        assert_untouched_by_zero_width_removal("a\u{200E}b\u{200F}c\n");
    }

    #[test]
    fn test_secret_split_by_kept_zwj_is_still_detected() {
        let input = "password = \"hunter\u{200D}2hunter2\"\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        assert_eq!(
            result.content, input,
            "the joiner inside the password must be kept: {input:?}, {result:?}"
        );
        assert!(
            result
                .problems
                .iter()
                .any(|p| matches!(p.kind, ProblemKind::SecretPattern { .. })),
            "keeping the joiner must not let it hide a secret: {:?}",
            result.problems
        );
    }

    #[test]
    fn test_markers_split_by_kept_invisible_characters_are_still_detected() {
        let input = "// TO\u{200D}DO: remove\nconsole\u{200C}.log(token);\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        assert_eq!(
            result.content, input,
            "the joiner and non-joiner must be kept: {input:?}, {result:?}"
        );
        let lines_of = |want: fn(&ProblemKind) -> bool| -> Vec<usize> {
            result
                .problems
                .iter()
                .filter(|p| want(&p.kind))
                .map(|p| p.line)
                .collect()
        };
        assert_eq!(
            lines_of(|k| matches!(k, ProblemKind::TodoComment)),
            [1],
            "the TODO split by a joiner must be reported on line 1 only: {:?}",
            result.problems
        );
        assert_eq!(
            lines_of(|k| matches!(k, ProblemKind::DebugCode { .. })),
            [2],
            "console.log split by a non-joiner must be reported on line 2 only: {:?}",
            result.problems
        );
    }

    fn bidi_lines(problems: &[Problem]) -> Vec<usize> {
        problems
            .iter()
            .filter(|p| p.kind == ProblemKind::BidiControl)
            .map(|p| p.line)
            .collect()
    }

    #[test]
    fn test_bidi_control_is_reported_and_left_in_place() {
        let input = "let role = \"\u{202E}user\";\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        assert_eq!(result.content, input, "a detection never rewrites the file");
        assert!(
            !result.has_changes(),
            "a bidi control must not count as a change: {input:?}, {result:?}"
        );
        assert_eq!(
            bidi_lines(&result.problems),
            [1],
            "the bidi control must be reported on line 1: {input:?}, {result:?}"
        );
        assert!(
            result.has_detection_problems(),
            "a bidi control must count as a detection problem: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_bidi_detection_disabled() {
        let config = NormalizeConfig {
            detect_bidi: false,
            ..NormalizeConfig::default()
        };
        let result = normalize_content("let role = \"\u{202E}user\";\n", &config);
        assert!(result.problems.is_empty(), "{:?}", result.problems);
    }

    #[test]
    fn test_ignore_bidi_suppresses_and_keeps_the_record() {
        let input = "let role = \"\u{2066}user\u{2069}\"; // fini:ignore bidi\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        assert!(
            bidi_lines(&result.problems).is_empty(),
            "fini:ignore bidi must remove the bidi control from the reported problems: {input:?}, {result:?}"
        );
        assert_eq!(
            bidi_lines(&result.suppressed),
            [1],
            "the suppressed bidi control must be recorded on line 1: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_marker_found_only_after_stripping_is_still_suppressible() {
        let input = "// TO\u{200D}DO: x fini:ignore todo\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        let is_todo = |p: &&Problem| matches!(p.kind, ProblemKind::TodoComment);
        assert_eq!(
            result.problems.iter().filter(is_todo).count(),
            0,
            "a TODO split by U+200D must not stay reported after fini:ignore todo: {:?}",
            result.problems
        );
        assert_eq!(
            result.suppressed.iter().filter(is_todo).count(),
            1,
            "a TODO split by U+200D must be recorded once as suppressed: {:?}",
            result.suppressed
        );
    }

    #[test]
    fn test_marker_split_by_kept_zwsp_is_detected() {
        let config = NormalizeConfig {
            remove_zero_width: false,
            ..NormalizeConfig::default()
        };
        let input = "// TO\u{200B}DO: x\n";
        let result = normalize_content(input, &config);
        assert_eq!(
            result.content, input,
            "a kept zero width space must not be removed: {input:?}, {result:?}"
        );
        assert!(
            result
                .problems
                .iter()
                .any(|p| matches!(p.kind, ProblemKind::TodoComment)),
            "a TODO split by a kept zero width space must still be reported: {:?}",
            result.problems
        );
    }

    #[test]
    fn test_remove_word_joiner() {
        let input = "a\u{2060}b\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        assert_eq!(
            result.content, "ab\n",
            "a word joiner must be removed: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_preserve_bom_at_file_start() {
        let input = "\u{FEFF}hello\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        assert_eq!(
            result.content, "\u{FEFF}hello\n",
            "a BOM at the start of the file must be kept: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_remove_bom_in_middle_of_file() {
        let input = "hello\u{FEFF}world\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        assert_eq!(
            result.content, "helloworld\n",
            "a BOM in the middle of a line must be removed: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_keep_zero_width_when_disabled() {
        let config = NormalizeConfig {
            remove_zero_width: false,
            ..NormalizeConfig::default()
        };
        let input = "hello\u{200B}world\n";
        let result = normalize_content(input, &config);
        assert_eq!(
            result.content, "hello\u{200B}world\n",
            "a zero width space must be kept when removal is disabled: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_zero_width_problem_reports_line() {
        let input = "line1\nline2\u{200B}here\nline3\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        let problem = result
            .problems
            .iter()
            .find(|p| matches!(p.kind, ProblemKind::ZeroWidthCharacter));
        assert!(
            problem.is_some(),
            "the removed zero width space must be reported: {input:?}"
        );
        assert_eq!(
            problem.unwrap().line,
            2,
            "the zero width space must be reported on line 2: {input:?}"
        );
    }

    #[test]
    fn test_multiple_zero_width_chars() {
        let input = "a\u{200B}b\u{2060}c\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        assert_eq!(
            result.content, "abc\n",
            "every zero width character must be removed: {input:?}, {result:?}"
        );
        assert_eq!(
            result
                .problems
                .iter()
                .filter(|p| matches!(p.kind, ProblemKind::ZeroWidthCharacter))
                .count(),
            2,
            "each of the two zero width characters must be reported: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_limit_blank_lines_to_2() {
        let config = NormalizeConfig {
            max_blank_lines: Some(2),
            ..NormalizeConfig::default()
        };
        let input = "line1\n\n\n\n\nline2\n";
        let result = normalize_content(input, &config);
        assert_eq!(
            result.content, "line1\n\n\nline2\n",
            "four blank lines must be cut to the limit of two: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_blank_lines_under_limit_unchanged() {
        let config = NormalizeConfig {
            max_blank_lines: Some(2),
            ..NormalizeConfig::default()
        };
        let input = "line1\n\nline2\n";
        let result = normalize_content(input, &config);
        assert_eq!(
            result.content, "line1\n\nline2\n",
            "one blank line under a limit of two must be kept: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_limit_blank_lines_to_1() {
        let config = NormalizeConfig {
            max_blank_lines: Some(1),
            ..NormalizeConfig::default()
        };
        let input = "line1\n\n\nline2\n";
        let result = normalize_content(input, &config);
        assert_eq!(
            result.content, "line1\n\nline2\n",
            "two blank lines must be cut to the limit of one: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_limit_blank_lines_to_0() {
        let config = NormalizeConfig {
            max_blank_lines: Some(0),
            ..NormalizeConfig::default()
        };
        let input = "line1\n\nline2\n";
        let result = normalize_content(input, &config);
        assert_eq!(
            result.content, "line1\nline2\n",
            "a limit of zero must remove the blank line: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_no_limit_by_default() {
        let input = "line1\n\n\n\n\nline2\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        assert_eq!(
            result.content, "line1\n\n\n\n\nline2\n",
            "blank lines must not be limited unless configured: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_excessive_blank_lines_problem_reports() {
        let config = NormalizeConfig {
            max_blank_lines: Some(1),
            ..NormalizeConfig::default()
        };
        let input = "line1\n\n\n\nline2\n";
        let result = normalize_content(input, &config);
        let problem = result
            .problems
            .iter()
            .find(|p| matches!(p.kind, ProblemKind::ExcessiveBlankLines { .. }));
        assert!(
            problem.is_some(),
            "excess blank lines must be reported: {input:?}"
        );
        let ProblemKind::ExcessiveBlankLines { found, limit } = problem.unwrap().kind else {
            panic!("expected an ExcessiveBlankLines problem");
        };
        assert_eq!(
            found, 3,
            "the report must say 3 blank lines were found: {input:?}"
        );
        assert_eq!(
            limit, 1,
            "the report must carry the configured limit of 1: {input:?}"
        );
    }

    #[test]
    fn test_multiple_excessive_blank_line_groups() {
        let config = NormalizeConfig {
            max_blank_lines: Some(1),
            ..NormalizeConfig::default()
        };
        let input = "a\n\n\n\nb\n\n\nc\n";
        let result = normalize_content(input, &config);
        assert_eq!(
            result.content, "a\n\nb\n\nc\n",
            "each blank line group must be cut to the limit: {input:?}, {result:?}"
        );
        assert_eq!(
            result
                .problems
                .iter()
                .filter(|p| matches!(p.kind, ProblemKind::ExcessiveBlankLines { .. }))
                .count(),
            2,
            "each of the two excessive groups must be reported: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_remove_code_fence_opening() {
        let config = NormalizeConfig {
            fix_code_blocks: true,
            ..NormalizeConfig::default()
        };
        let input = "```rust\nfn main() {}\n";
        let result = normalize_content(input, &config);
        assert_eq!(
            result.content, "fn main() {}\n",
            "an opening code fence with a language must be removed: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_remove_code_fence_closing() {
        let config = NormalizeConfig {
            fix_code_blocks: true,
            ..NormalizeConfig::default()
        };
        let input = "fn main() {}\n```\n";
        let result = normalize_content(input, &config);
        assert_eq!(
            result.content, "fn main() {}\n",
            "a closing code fence must be removed: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_remove_code_fence_both() {
        let config = NormalizeConfig {
            fix_code_blocks: true,
            ..NormalizeConfig::default()
        };
        let input = "```rust\nfn main() {}\n```\n";
        let result = normalize_content(input, &config);
        assert_eq!(
            result.content, "fn main() {}\n",
            "both fences around the code must be removed: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_no_false_positive_backticks_in_string() {
        let config = NormalizeConfig {
            fix_code_blocks: true,
            ..NormalizeConfig::default()
        };
        let input = "let s = \"use ```code``` blocks\";\n";
        let result = normalize_content(input, &config);
        assert_eq!(
            result.content, "let s = \"use ```code``` blocks\";\n",
            "backticks inside a string literal must not be treated as a fence: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_code_block_disabled_by_default() {
        let input = "```rust\nfn main() {}\n```\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        assert_eq!(
            result.content, "```rust\nfn main() {}\n```\n",
            "fences must be kept unless code block fixing is enabled: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_code_block_fence_padding_is_space_tab_fullwidth_only() {
        let config = NormalizeConfig {
            fix_code_blocks: true,
            ..NormalizeConfig::default()
        };
        for kept in ["\u{0c}```\n", "```\u{a0}\n"] {
            let result = normalize_content(kept, &config);
            assert_eq!(
                result.content, kept,
                "a fence padded by form feed or nbsp is not a fence and must be kept: {kept:?}, {result:?}"
            );
            assert!(
                result.problems.is_empty(),
                "a kept fence-like line must report no problem: {kept:?}, {result:?}"
            );
            assert_eq!(
                normalize_content(&result.content, &config).content,
                kept,
                "normalizing a kept fence-like line again must not change it: {kept:?}, {result:?}"
            );
        }
        for fence in [
            "```rust\n",
            "  ```  \n",
            "\t```\t\n",
            "```\u{3000}\n",
            "\u{3000}```\n",
            "```rust\u{3000}\n",
        ] {
            let result = normalize_content(fence, &config);
            assert_eq!(
                result.content, "",
                "a fence padded only by space, tab or fullwidth space must be removed: {fence:?}, {result:?}"
            );
            assert!(
                result
                    .problems
                    .iter()
                    .any(|p| matches!(p.kind, ProblemKind::CodeBlockRemnant)),
                "the removed padded fence must be reported as a code block remnant: {fence:?}, {result:?}"
            );
            let wrapped = format!("a\n{fence}b\n");
            let once = normalize_content(&wrapped, &config).content;
            assert_eq!(
                once, "a\nb\n",
                "a fence between two lines must leave exactly those lines: {wrapped:?}"
            );
            assert_eq!(
                normalize_content(&once, &config).content,
                once,
                "removing a fence between two lines must be idempotent: {wrapped:?}"
            );
        }
    }

    #[test]
    fn test_code_block_problem_reports_line() {
        let config = NormalizeConfig {
            fix_code_blocks: true,
            ..NormalizeConfig::default()
        };
        let input = "line1\n```rust\ncode\n```\nline2\n";
        let result = normalize_content(input, &config);
        let problems: Vec<_> = result
            .problems
            .iter()
            .filter(|p| matches!(p.kind, ProblemKind::CodeBlockRemnant))
            .collect();
        assert_eq!(
            problems.len(),
            2,
            "the opening and closing fence must each be reported: {input:?}, {problems:?}"
        );
        assert_eq!(
            problems[0].line, 2,
            "the opening fence must be reported on line 2: {input:?}, {problems:?}"
        );
        assert_eq!(
            problems[1].line, 4,
            "the closing fence must be reported on line 4: {input:?}, {problems:?}"
        );
    }

    #[test]
    fn test_code_fence_with_language_variants() {
        let config = NormalizeConfig {
            fix_code_blocks: true,
            ..NormalizeConfig::default()
        };
        for lang in ["python", "javascript", "c++", "c-sharp", ""] {
            let input = format!("```{lang}\ncode\n");
            let result = normalize_content(&input, &config);
            assert_eq!(result.content, "code\n", "Failed for lang: {lang}");
        }
    }

    #[test]
    fn test_file_with_only_blank_lines() {
        let input = "\n\n\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        assert_eq!(
            result.content, "",
            "a file of only blank lines must become empty: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_whitespace_only_lines_at_start() {
        let input = "   \n\t\n  \t  \nhello\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        assert_eq!(
            result.content, "hello\n",
            "leading whitespace-only lines must be removed: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_empty_file_unchanged() {
        let input = "";
        let result = normalize_content(input, &NormalizeConfig::default());
        assert_eq!(
            result.content, "",
            "an empty file must stay empty: {input:?}, {result:?}"
        );
        assert!(
            !result.has_changes(),
            "an empty file must report no change: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_zero_width_at_start_of_line() {
        let input = "\u{200B}hello\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        assert_eq!(
            result.content, "hello\n",
            "a zero width space at the start of a line must be removed: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_zero_width_at_end_of_line() {
        let input = "hello\u{200B}\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        assert_eq!(
            result.content, "hello\n",
            "a zero width space at the end of a line must be removed: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_bom_on_second_line_removed() {
        let input = "line1\n\u{FEFF}line2\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        assert_eq!(
            result.content, "line1\nline2\n",
            "a BOM that is not at the start of the file must be removed: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_consecutive_zero_width_chars() {
        let input = "a\u{200B}\u{2060}\u{FEFF}b\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        assert_eq!(
            result.content, "ab\n",
            "consecutive zero width characters must all be removed: {input:?}, {result:?}"
        );
        assert_eq!(
            result
                .problems
                .iter()
                .filter(|p| matches!(p.kind, ProblemKind::ZeroWidthCharacter))
                .count(),
            3,
            "each of the three consecutive characters must be reported: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_blank_lines_at_end_of_file() {
        let config = NormalizeConfig {
            max_blank_lines: Some(1),
            remove_leading_blanks: false,
            ..NormalizeConfig::default()
        };
        let input = "hello\n\n\n\n";
        let result = normalize_content(input, &config);
        assert_eq!(
            result.content, "hello\n",
            "trailing blank lines must collapse to one final newline: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_form_feed_and_nbsp_lines_are_not_blank() {
        let config = NormalizeConfig {
            max_blank_lines: Some(1),
            ..NormalizeConfig::default()
        };
        for ch in ['\u{0c}', '\u{a0}', '\u{2028}', '\u{85}'] {
            let leading = format!("{ch}\nfoo\n");
            assert_eq!(
                normalize_content(&leading, &config).content,
                leading,
                "a leading line holding only {ch:?} is not blank and must be kept: {leading:?}"
            );
            let bom_leading = format!("\u{feff}{leading}");
            assert_eq!(
                normalize_content(&bom_leading, &config).content,
                bom_leading,
                "a line holding only {ch:?} after a BOM must be kept too: {bom_leading:?}"
            );
            let run = format!("a\n{ch}\n{ch}\n{ch}\nb\n");
            let result = normalize_content(&run, &config);
            assert_eq!(
                result.content, run,
                "a run of lines holding only {ch:?} must not be cut by the blank line limit: {result:?}"
            );
            assert!(
                result.problems.is_empty(),
                "kept lines holding only {ch:?} must report no problem: {result:?}"
            );
        }
    }

    #[test]
    fn test_fullwidth_only_lines_still_blank_and_idempotent() {
        let config = NormalizeConfig {
            max_blank_lines: Some(1),
            ..NormalizeConfig::default()
        };
        let input = "\u{3000}\n\u{3000}\na\n\u{3000}\n\u{3000}\n\u{3000}\nb\n";
        let once = normalize_content(input, &config).content;
        assert_eq!(
            once, "a\n\nb\n",
            "fullwidth-only lines must count as blank and be cut to the limit: {input:?}"
        );
        assert_eq!(
            normalize_content(&once, &config).content,
            once,
            "a second pass over the limited output must not change it: {input:?}"
        );
    }

    #[test]
    fn test_fix_fullwidth_spaces_short_line_map_without_fullwidth_does_not_panic() {
        let (result, problems) = fix::fix_fullwidth_spaces("a\nb\nc\n", &[]);
        assert_eq!(
            result, "a\nb\nc\n",
            "text without fullwidth spaces must come back unchanged with an empty line map"
        );
        assert!(
            problems.is_empty(),
            "text without fullwidth spaces must report no problem with an empty line map"
        );
    }

    #[test]
    fn test_whitespace_lines_count_as_blank_for_limit() {
        let config = NormalizeConfig {
            max_blank_lines: Some(1),
            ..NormalizeConfig::default()
        };
        let input = "a\n   \n\t\n  \nb\n";
        let result = normalize_content(input, &config);
        assert_eq!(
            result.content, "a\n\nb\n",
            "whitespace-only lines must count as blank for the limit: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_blank_limit_with_leading_removal_interaction() {
        let config = NormalizeConfig {
            max_blank_lines: Some(1),
            remove_leading_blanks: true,
            ..NormalizeConfig::default()
        };
        let input = "\n\n\na\n\n\n\nb\n";
        let result = normalize_content(input, &config);
        assert_eq!(
            result.content, "a\n\nb\n",
            "leading blanks must be removed and later blank runs cut to the limit: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_indented_code_fence() {
        let config = NormalizeConfig {
            fix_code_blocks: true,
            ..NormalizeConfig::default()
        };
        let input = "  ```rust\ncode\n  ```\n";
        let result = normalize_content(input, &config);
        assert_eq!(
            result.content, "code\n",
            "indented fences must be removed: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_code_fence_with_numbers_is_removed() {
        let config = NormalizeConfig {
            fix_code_blocks: true,
            ..NormalizeConfig::default()
        };
        let input = "```123\ncode\n";
        let result = normalize_content(input, &config);
        assert_eq!(
            result.content, "code\n",
            "a fence whose language is digits must be removed: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_backticks_with_content_before_not_removed() {
        let config = NormalizeConfig {
            fix_code_blocks: true,
            ..NormalizeConfig::default()
        };
        let input = "some text ```\ncode\n";
        let result = normalize_content(input, &config);
        assert_eq!(
            result.content, "some text ```\ncode\n",
            "backticks after other text on the line must be kept: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_four_backticks_not_removed() {
        let config = NormalizeConfig {
            fix_code_blocks: true,
            ..NormalizeConfig::default()
        };
        let input = "````rust\ncode\n";
        let result = normalize_content(input, &config);
        assert_eq!(
            result.content, "````rust\ncode\n",
            "a four-backtick line is not a fence and must be kept: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_all_features_combined() {
        let config = NormalizeConfig {
            max_blank_lines: Some(1),
            remove_zero_width: true,
            remove_leading_blanks: true,
            fix_code_blocks: true,
            ..NormalizeConfig::default()
        };
        let input = "\n\n```rust\nfn main() {\n    let x\u{200B} = 1;\n\n\n\n}\n```\n";
        let result = normalize_content(input, &config);
        assert_eq!(
            result.content, "fn main() {\n    let x = 1;\n\n}\n",
            "leading blanks, fences, zero width and blank runs must all be fixed in one pass: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_fix_output_is_idempotent_with_blank_limit_and_code_blocks() {
        let config = NormalizeConfig {
            max_blank_lines: Some(1),
            fix_code_blocks: true,
            ..NormalizeConfig::default()
        };
        let input = "a\n\n```py\n\nb\n";
        let first = normalize_content(input, &config);
        assert_eq!(
            first.content, "a\n\nb\n",
            "the fence and the blank it exposes must be cleaned in the first pass: {input:?}"
        );

        let second = normalize_content(&first.content, &config);
        assert!(
            !second.has_changes(),
            "a second pass must report no change: {input:?}"
        );
        assert!(
            second.problems.is_empty(),
            "a second pass must report no problem: {input:?}"
        );
    }

    #[test]
    fn test_idempotency_matrix_across_fix_flag_combinations() {
        let inputs = [
            "```rust\nfn main() {}\n```\n",
            "\n\n```py\ncode\n```\n\nafter\n",
            "before\n```py\n\ncode\n\n```\nafter\n",
            "```\ncode\n```\n\n\n\nmore\n",
            "line1\r\n\r\n```js\r\ncode   \r\n```\r\n\r\nline2\r\n",
            "\n\n\n```\ncode\n```\n",
        ];

        for &max_blank_lines in &[None, Some(0), Some(1), Some(2)] {
            for &fix_code_blocks in &[false, true] {
                for &remove_leading_blanks in &[false, true] {
                    let config = NormalizeConfig {
                        max_blank_lines,
                        fix_code_blocks,
                        remove_leading_blanks,
                        ..NormalizeConfig::default()
                    };

                    for input in &inputs {
                        let first = normalize_content(input, &config);
                        let second = normalize_content(&first.content, &config);
                        assert!(
                            !second.has_changes(),
                            "not idempotent for input {input:?} with config {config:?}: \
                             {:?} -> {:?}",
                            first.content,
                            second.content
                        );
                        assert!(
                            second.problems.iter().all(|p| p.kind.is_detection_only()),
                            "leftover fixable problems for input {input:?} with config \
                             {config:?}: {:?}",
                            second.problems
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn test_zero_width_in_code_fence_line() {
        let config = NormalizeConfig {
            fix_code_blocks: true,
            remove_zero_width: true,
            ..NormalizeConfig::default()
        };
        let input = "```\u{200B}rust\ncode\n";
        let result = normalize_content(input, &config);
        assert_eq!(
            result.content, "code\n",
            "a fence with a zero width space inside must still be removed: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_detect_line_over_default_limit() {
        let config = NormalizeConfig {
            max_line_length: Some(120),
            ..NormalizeConfig::default()
        };
        let input = format!("{}\n", "a".repeat(121));
        let result = normalize_content(&input, &config);
        let problem = result
            .problems
            .iter()
            .find(|p| matches!(p.kind, ProblemKind::LongLine { .. }));
        assert!(
            problem.is_some(),
            "a line of 121 characters must be reported at a limit of 120: {input:?}"
        );
        let ProblemKind::LongLine { length, limit } = problem.unwrap().kind else {
            panic!("expected a LongLine problem");
        };
        assert_eq!(
            length, 121,
            "the report must carry the length 121: {input:?}"
        );
        assert_eq!(limit, 120, "the report must carry the limit 120: {input:?}");
    }

    #[test]
    fn test_no_problem_for_line_at_limit() {
        let config = NormalizeConfig {
            max_line_length: Some(120),
            ..NormalizeConfig::default()
        };
        let input = format!("{}\n", "a".repeat(120));
        let result = normalize_content(&input, &config);
        let problem = result
            .problems
            .iter()
            .find(|p| matches!(p.kind, ProblemKind::LongLine { .. }));
        assert!(
            problem.is_none(),
            "a line exactly at the limit must not be reported: {input:?}"
        );
    }

    #[test]
    fn test_detect_multiple_long_lines() {
        let config = NormalizeConfig {
            max_line_length: Some(120),
            ..NormalizeConfig::default()
        };
        let input = format!("{}\n{}\n", "a".repeat(150), "b".repeat(130));
        let result = normalize_content(&input, &config);
        let problems: Vec<_> = result
            .problems
            .iter()
            .filter(|p| matches!(p.kind, ProblemKind::LongLine { .. }))
            .collect();
        assert_eq!(
            problems.len(),
            2,
            "both long lines must be reported: {input:?}, {problems:?}"
        );
        assert_eq!(
            problems[0].line, 1,
            "the first long line must be reported on line 1: {input:?}, {problems:?}"
        );
        assert_eq!(
            problems[1].line, 2,
            "the second long line must be reported on line 2: {input:?}, {problems:?}"
        );
    }

    #[test]
    fn test_line_length_counts_characters_not_bytes() {
        let config = NormalizeConfig {
            max_line_length: Some(40),
            ..NormalizeConfig::default()
        };
        let input = format!("{}\n", "あ".repeat(41));
        let result = normalize_content(&input, &config);
        let problem = result
            .problems
            .iter()
            .find(|p| matches!(p.kind, ProblemKind::LongLine { .. }));
        assert!(
            problem.is_some(),
            "41 multibyte characters must exceed a limit of 40: {input:?}"
        );
        let ProblemKind::LongLine { length, limit } = problem.unwrap().kind else {
            panic!("expected a LongLine problem");
        };
        assert_eq!(
            length, 41,
            "the length must be counted in characters (41), not bytes: {input:?}"
        );
        assert_eq!(limit, 40, "the report must carry the limit 40: {input:?}");
    }

    #[test]
    fn test_line_length_excludes_leading_bom() {
        let config = NormalizeConfig {
            max_line_length: Some(10),
            ..NormalizeConfig::default()
        };
        let at_limit = normalize_content("\u{FEFF}aaaaaaaaaa\n", &config);
        assert!(
            !at_limit
                .problems
                .iter()
                .any(|p| matches!(p.kind, ProblemKind::LongLine { .. })),
            "a BOM is an encoding mark, not line content: {:?}",
            at_limit.problems
        );

        let over_limit = normalize_content("\u{FEFF}aaaaaaaaaaa\n", &config);
        let long_lines: Vec<_> = over_limit
            .problems
            .iter()
            .filter(|p| matches!(p.kind, ProblemKind::LongLine { .. }))
            .collect();
        assert_eq!(long_lines.len(), 1, "11 visible chars exceed the limit");
        assert_eq!(
            long_lines[0].line, 1,
            "the long line must be reported on line 1"
        );
        assert!(
            matches!(
                long_lines[0].kind,
                ProblemKind::LongLine {
                    length: 11,
                    limit: 10
                }
            ),
            "the length must exclude the BOM (11 characters, limit 10)"
        );
    }

    #[test]
    fn test_line_length_disabled_by_default() {
        let input = format!("{}\n", "a".repeat(200));
        let result = normalize_content(&input, &NormalizeConfig::default());
        let problem = result
            .problems
            .iter()
            .find(|p| matches!(p.kind, ProblemKind::LongLine { .. }));
        assert!(
            problem.is_none(),
            "line length must not be checked unless a limit is configured: {input:?}"
        );
    }

    #[test]
    fn test_detect_todo_in_single_line_comment() {
        let input = "// TODO: fix this later\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        let problem = result
            .problems
            .iter()
            .find(|p| matches!(p.kind, ProblemKind::TodoComment));
        assert!(
            problem.is_some(),
            "a TODO in a line comment must be reported: {input:?}"
        );
        assert_eq!(
            problem.unwrap().line,
            1,
            "the TODO must be reported on line 1: {input:?}"
        );
    }

    #[test]
    fn test_detect_fixme_in_single_line_comment() {
        let input = "// FIXME: urgent bug\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        let problem = result
            .problems
            .iter()
            .find(|p| matches!(p.kind, ProblemKind::FixmeComment));
        assert!(
            problem.is_some(),
            "a FIXME in a line comment must be reported: {input:?}"
        );
        assert_eq!(
            problem.unwrap().line,
            1,
            "the FIXME must be reported on line 1: {input:?}"
        );
    }

    #[test]
    fn test_detect_todo_case_insensitive() {
        let input = "// todo: lowercase\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        let problem = result
            .problems
            .iter()
            .find(|p| matches!(p.kind, ProblemKind::TodoComment));
        assert!(
            problem.is_some(),
            "a lowercase todo must be reported: {input:?}"
        );
    }

    #[test]
    fn test_detect_multiple_todos_in_file() {
        let input = "// TODO: first\ncode\n// TODO: second\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        let problems: Vec<_> = result
            .problems
            .iter()
            .filter(|p| matches!(p.kind, ProblemKind::TodoComment))
            .collect();
        assert_eq!(
            problems.len(),
            2,
            "both TODOs must be reported: {input:?}, {problems:?}"
        );
        assert_eq!(
            problems[0].line, 1,
            "the first TODO must be reported on line 1: {input:?}, {problems:?}"
        );
        assert_eq!(
            problems[1].line, 3,
            "the second TODO must be reported on line 3: {input:?}, {problems:?}"
        );
    }

    #[test]
    fn test_todo_detection_disabled() {
        let config = NormalizeConfig {
            detect_todos: false,
            ..NormalizeConfig::default()
        };
        let input = "// TODO: fix this\n";
        let result = normalize_content(input, &config);
        let problem = result
            .problems
            .iter()
            .find(|p| matches!(p.kind, ProblemKind::TodoComment));
        assert!(
            problem.is_none(),
            "a TODO must not be reported when todo detection is off: {input:?}"
        );
    }

    #[test]
    fn test_fixme_detection_disabled() {
        let config = NormalizeConfig {
            detect_fixmes: false,
            ..NormalizeConfig::default()
        };
        let input = "// FIXME: urgent\n";
        let result = normalize_content(input, &config);
        let problem = result
            .problems
            .iter()
            .find(|p| matches!(p.kind, ProblemKind::FixmeComment));
        assert!(
            problem.is_none(),
            "a FIXME must not be reported when fixme detection is off: {input:?}"
        );
    }

    #[test]
    fn test_detect_console_log() {
        let input = "console.log('debug');\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        let problem = result
            .problems
            .iter()
            .find(|p| matches!(p.kind, ProblemKind::DebugCode { .. }));
        assert!(
            problem.is_some(),
            "console.log must be reported as debug code: {input:?}"
        );
        let ProblemKind::DebugCode { pattern } = &problem.unwrap().kind else {
            panic!("expected a DebugCode problem");
        };
        assert_eq!(
            *pattern, "console.log",
            "the debug finding must name the console.log pattern: {input:?}"
        );
    }

    #[test]
    fn test_detect_console_error_with_strict_mode() {
        let config = NormalizeConfig {
            strict_debug: true,
            ..NormalizeConfig::default()
        };
        let input = "console.error('error');\n";
        let result = normalize_content(input, &config);
        let problem = result
            .problems
            .iter()
            .find(|p| matches!(p.kind, ProblemKind::DebugCode { .. }));
        assert!(
            problem.is_some(),
            "console.error must be reported in strict debug mode: {input:?}"
        );
    }

    #[test]
    fn test_console_error_not_detected_by_default() {
        let input = "console.error('error');\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        let problem = result
            .problems
            .iter()
            .find(|p| matches!(p.kind, ProblemKind::DebugCode { .. }));
        assert!(
            problem.is_none(),
            "console.error must not be reported without strict debug mode: {input:?}"
        );
    }

    #[test]
    fn test_debug_detection_disabled() {
        let config = NormalizeConfig {
            detect_debug: false,
            ..NormalizeConfig::default()
        };
        let input = "console.log('debug');\n";
        let result = normalize_content(input, &config);
        let problem = result
            .problems
            .iter()
            .find(|p| matches!(p.kind, ProblemKind::DebugCode { .. }));
        assert!(
            problem.is_none(),
            "console.log must not be reported when debug detection is off: {input:?}"
        );
    }

    #[test]
    fn test_detect_api_key_pattern() {
        let input = "const API_KEY = \"sk_live_abcd1234\";\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        let problem = result
            .problems
            .iter()
            .find(|p| matches!(p.kind, ProblemKind::SecretPattern { .. }));
        assert!(
            problem.is_some(),
            "a quoted API key must be reported as a secret: {input:?}"
        );
    }

    #[test]
    fn test_unquoted_env_var_reference_not_detected() {
        let input = "API_KEY = process.env.API_KEY\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        let problem = result
            .problems
            .iter()
            .find(|p| matches!(p.kind, ProblemKind::SecretPattern { .. }));
        assert!(
            problem.is_none(),
            "an unquoted env var reference must not be reported as a secret: {input:?}"
        );
    }

    #[test]
    fn test_secret_detection_disabled() {
        let config = NormalizeConfig {
            detect_secrets: false,
            ..NormalizeConfig::default()
        };
        let input = "API_KEY = \"sk_live_abcd1234\"\n";
        let result = normalize_content(input, &config);
        let problem = result
            .problems
            .iter()
            .find(|p| matches!(p.kind, ProblemKind::SecretPattern { .. }));
        assert!(
            problem.is_none(),
            "a secret must not be reported when secret detection is off: {input:?}"
        );
    }

    #[test]
    fn test_ignore_does_not_suppress_fix_kinds() {
        for input in [
            "a\u{3000}b # fini:ignore fullwidth\n",
            "a\u{3000}b # fini:ignore\n",
        ] {
            let result = normalize_content(input, &NormalizeConfig::default());
            assert!(
                result
                    .problems
                    .iter()
                    .any(|p| p.kind == ProblemKind::FullWidthSpace && p.line == 1),
                "the fullwidth space on line 1 must stay reported with or without a directive: {input:?}"
            );
            assert!(
                result.suppressed.is_empty(),
                "a fix kind must never land in the suppressed list: {input:?}, {result:?}"
            );
        }
    }

    #[test]
    fn test_ignore_inline_suppresses_todo() {
        let input = "// TODO: fix this fini:ignore\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        assert!(
            result.problems.is_empty(),
            "an inline fini:ignore must remove the TODO from the reported problems: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_ignore_next_line_suppresses_todo() {
        let input = "// fini:ignore-next-line\n// TODO: fix this\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        assert!(
            result.problems.is_empty(),
            "ignore-next-line must remove the TODO on the next line from the reported problems: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_ignore_selective_debug() {
        let input = "console.log('test'); // fini:ignore debug\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        assert!(
            result.problems.is_empty(),
            "fini:ignore debug must remove the console.log from the reported problems: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_ignore_selective_does_not_suppress_other() {
        let input = "console.log('test'); // TODO: fix fini:ignore debug\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        assert_eq!(
            result.problems.len(),
            1,
            "only the TODO must remain after fini:ignore debug: {input:?}, {result:?}"
        );
        assert!(
            matches!(result.problems[0].kind, ProblemKind::TodoComment),
            "the remaining problem must be the TODO: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_ignore_next_line_selective() {
        let config = NormalizeConfig::default();
        let input = "# fini:ignore-next-line debug\nprint('hello') # TODO: later\n";
        let result = normalize_content(input, &config);
        assert_eq!(
            result.problems.len(),
            1,
            "only the TODO must remain after ignore-next-line debug: {input:?}, {result:?}"
        );
        assert!(
            matches!(result.problems[0].kind, ProblemKind::TodoComment),
            "the remaining problem must be the TODO: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_ignore_without_directive_still_detects() {
        let input = "// TODO: fix this\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        assert_eq!(
            result.problems.len(),
            1,
            "without a directive the TODO must be reported once: {input:?}, {result:?}"
        );
        assert!(
            matches!(result.problems[0].kind, ProblemKind::TodoComment),
            "the reported problem must be the TODO: {input:?}, {result:?}"
        );
    }

    #[test]
    fn test_detection_line_number_reports_original_line_after_leading_blanks_removed() {
        let input = "\n\n\n// TODO: fix this\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        let problem = result
            .problems
            .iter()
            .find(|p| matches!(p.kind, ProblemKind::TodoComment));
        assert!(
            problem.is_some(),
            "the TODO must be reported even after leading blanks are removed: {input:?}"
        );
        assert_eq!(
            problem.unwrap().line,
            4,
            "the TODO must keep its original line 4: {input:?}"
        );
    }

    #[test]
    fn test_fullwidth_space_line_number_reports_original_line_after_leading_blanks_removed() {
        let input = "\n\nhello\u{3000}world\n";
        let result = normalize_content(input, &NormalizeConfig::default());
        let problem = result
            .problems
            .iter()
            .find(|p| p.kind == ProblemKind::FullWidthSpace);
        assert!(
            problem.is_some(),
            "the fullwidth space must be reported even after leading blanks are removed: {input:?}"
        );
        assert_eq!(
            problem.unwrap().line,
            3,
            "the fullwidth space must keep its original line 3: {input:?}"
        );
    }

    #[test]
    fn test_detection_line_number_reports_original_line_after_code_block_and_blank_shift() {
        let config = NormalizeConfig {
            fix_code_blocks: true,
            max_blank_lines: Some(0),
            ..NormalizeConfig::default()
        };
        let input = "```rust\nfn main() {}\n\n\n// TODO: fix\n";
        let result = normalize_content(input, &config);
        let problem = result
            .problems
            .iter()
            .find(|p| matches!(p.kind, ProblemKind::TodoComment));
        assert!(
            problem.is_some(),
            "the TODO must be reported after a fence and blanks are removed: {input:?}"
        );
        assert_eq!(
            problem.unwrap().line,
            5,
            "the TODO must keep its original line 5: {input:?}"
        );
    }

    fn format_fixes_of(input: &str) -> FormatFixes {
        normalize_content(input, &NormalizeConfig::default()).format_fixes
    }

    #[test]
    fn test_format_fixes_record_line_endings() {
        assert!(
            format_fixes_of("a\r\nb\r").line_endings,
            "CRLF and CR input must record the line-ending fix"
        );
        assert!(
            !format_fixes_of("a\nb\n").line_endings,
            "LF input must not record the line-ending fix"
        );
    }

    #[test]
    fn test_format_fixes_record_eof_newline() {
        assert_eq!(
            format_fixes_of("a").eof_newline,
            Some(EofNewlineFix::Added),
            "a missing final newline must be recorded as added"
        );
        assert_eq!(
            format_fixes_of("a\n\n\n").eof_newline,
            Some(EofNewlineFix::ExtraRemoved),
            "extra final newlines must be recorded as removed"
        );
        assert_eq!(
            format_fixes_of("a\n").eof_newline,
            None,
            "exactly one final newline needs no fix"
        );
        assert_eq!(
            format_fixes_of("a\r").eof_newline,
            None,
            "a lone CR is one final newline once line endings are normalized"
        );
    }

    #[test]
    fn test_format_fixes_record_eof_newline_for_newline_only_content() {
        let config = NormalizeConfig {
            remove_leading_blanks: false,
            ..NormalizeConfig::default()
        };
        assert_eq!(
            normalize_content("\n", &config).format_fixes.eof_newline,
            Some(EofNewlineFix::ExtraRemoved),
            "a lone newline that normalization empties must be recorded as removed"
        );
    }

    #[test]
    fn test_format_fixes_record_trailing_whitespace_lines() {
        assert_eq!(
            format_fixes_of("a \nb\nc\t\n").trailing_whitespace_lines,
            vec![1, 3],
            "trimmed lines must be listed in ascending order"
        );
        assert_eq!(
            format_fixes_of("\n\nx  \n").trailing_whitespace_lines,
            vec![3],
            "the line number must be the original one after leading blanks are removed"
        );
        assert_eq!(
            format_fixes_of("a\u{200b} \nb\u{3000}\n").trailing_whitespace_lines,
            vec![1, 2],
            "whitespace exposed by zero-width removal or fullwidth conversion must count"
        );
        let keep_zero_width = NormalizeConfig {
            remove_zero_width: false,
            ..NormalizeConfig::default()
        };
        assert_eq!(
            normalize_content("a \u{200b}\n", &keep_zero_width)
                .format_fixes
                .trailing_whitespace_lines,
            Vec::<usize>::new(),
            "a kept zero-width character ends the line, so nothing is trimmed"
        );
    }

    #[test]
    fn test_format_fixes_skip_lines_another_fix_deletes() {
        assert_eq!(
            format_fixes_of("  \nx\n").trailing_whitespace_lines,
            Vec::<usize>::new(),
            "a leading blank line is deleted, not trimmed"
        );
        let config = NormalizeConfig {
            max_blank_lines: Some(1),
            fix_code_blocks: true,
            ..NormalizeConfig::default()
        };
        assert_eq!(
            normalize_content("x\n\n\n   \n``` \ny\n", &config)
                .format_fixes
                .trailing_whitespace_lines,
            Vec::<usize>::new(),
            "an excess blank line and a code fence are deleted, not trimmed"
        );
        assert_eq!(
            normalize_content("a \n\n\n \nb \n``` \nc \n", &config)
                .format_fixes
                .trailing_whitespace_lines,
            vec![1, 5, 7],
            "lines after a deleted blank line or fence must keep their original numbers"
        );
    }

    fn short_inputs() -> Vec<String> {
        const TOKENS: [&str; 8] = [
            "\n", "\r", " ", "\u{3000}", "\u{feff}", "\u{200b}", "a", "```",
        ];
        let mut inputs: Vec<String> = vec![String::new()];
        let mut start = 0;
        for _ in 0..4 {
            let end = inputs.len();
            for idx in start..end {
                for token in TOKENS {
                    inputs.push(format!("{}{token}", inputs[idx]));
                }
            }
            start = end;
        }
        inputs.remove(0);
        inputs
    }

    #[test]
    fn test_keep_zero_width_fix_output_is_stable_on_short_inputs() {
        for input in short_inputs() {
            for max_blank_lines in [None, Some(0), Some(1)] {
                for remove_leading_blanks in [false, true] {
                    for fix_code_blocks in [false, true] {
                        let config = NormalizeConfig {
                            max_blank_lines,
                            remove_leading_blanks,
                            remove_zero_width: false,
                            fix_code_blocks,
                            ..NormalizeConfig::default()
                        };
                        let first = normalize_content(&input, &config);
                        let second = normalize_content(&first.content, &config);
                        assert!(
                            !second.has_changes(),
                            "second pass changed {input:?} with {config:?}: {:?} -> {:?}",
                            first.content,
                            second.content
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn test_bom_exposed_by_dropped_lines_keeps_original_line_numbers() {
        let config = NormalizeConfig {
            remove_zero_width: false,
            ..NormalizeConfig::default()
        };
        let result = normalize_content("\n\u{FEFF}\na  \n", &config);
        assert_eq!(
            result.content, "\u{FEFF}a\n",
            "the blank line after the exposed BOM must go in the same pass"
        );
        assert_eq!(
            result.format_fixes.trailing_whitespace_lines,
            vec![3],
            "the second call must keep the original line numbers"
        );

        let config = NormalizeConfig {
            fix_code_blocks: true,
            ..config
        };
        let result = normalize_content("\n\u{FEFF}```\na\n", &config);
        assert!(
            result
                .problems
                .iter()
                .any(|p| p.line == 2 && matches!(p.kind, ProblemKind::CodeBlockRemnant)),
            "a fence only the second call removes must be reported: {result:?}"
        );
    }

    #[test]
    fn test_every_change_on_short_inputs_is_recorded() {
        let base = NormalizeConfig::default();
        let configs = [
            base.clone(),
            NormalizeConfig {
                remove_leading_blanks: false,
                ..base.clone()
            },
            NormalizeConfig {
                remove_zero_width: false,
                ..base.clone()
            },
            NormalizeConfig {
                fix_code_blocks: true,
                ..base.clone()
            },
            NormalizeConfig {
                max_blank_lines: Some(0),
                ..base.clone()
            },
            NormalizeConfig {
                max_blank_lines: Some(1),
                ..base
            },
        ];

        for input in &short_inputs() {
            for config in &configs {
                let result = normalize_content(input, config);
                let recorded = result.format_fixes != FormatFixes::default()
                    || result.problems.iter().any(|p| !p.kind.is_detection_only());
                if result.has_changes() {
                    assert!(
                        recorded,
                        "a changed file must record a fix: {input:?}, {config:?}, {result:?}"
                    );
                } else {
                    assert_eq!(
                        result.format_fixes,
                        FormatFixes::default(),
                        "an unchanged file must record no format fix: {input:?}, {config:?}"
                    );
                }
            }
        }
    }
}
