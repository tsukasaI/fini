use std::iter;

use super::{Problem, ProblemKind};

const FULLWIDTH_SPACE: char = '\u{3000}';

pub(super) const BOM: char = '\u{FEFF}';

// Not ZWNJ/ZWJ (U+200C/U+200D) or the directional marks (U+200E/U+200F),
// invisible as they are: emoji sequences, Persian and Indic spelling, and
// mixed-direction text depend on them, so removing them changes what the
// file says (issue #265).
pub(super) const ZERO_WIDTH_CHARS: &[char] = &['\u{200B}', '\u{2060}', BOM];

// A bad index here is a bug in the line-map bookkeeping, so it panics like plain indexing.
pub(super) fn original_line(line_map: &[usize], idx: usize) -> usize {
    #[expect(
        clippy::indexing_slicing,
        reason = "every pipeline stage keeps line_map at one entry per line of its content"
    )]
    line_map[idx]
}

#[must_use]
pub(crate) fn normalize_line_endings(content: &str) -> String {
    content.replace("\r\n", "\n").replace('\r', "\n")
}

#[must_use]
pub(super) fn fix_fullwidth_spaces(content: &str, line_map: &[usize]) -> (String, Vec<Problem>) {
    let mut problems = vec![];
    for (line_idx, line) in content.lines().enumerate() {
        let count = line.chars().filter(|&c| c == FULLWIDTH_SPACE).count();
        if count == 0 {
            continue;
        }
        let orig_line = original_line(line_map, line_idx);
        problems.extend(iter::repeat_n(
            Problem {
                line: orig_line,
                kind: ProblemKind::FullWidthSpace,
            },
            count,
        ));
    }

    let result = content.replace(FULLWIDTH_SPACE, " ");
    (result, problems)
}

#[must_use]
pub(crate) fn trim_trailing_ws(line: &str) -> &str {
    line.trim_end_matches([' ', '\t'])
}

#[must_use]
pub(super) fn remove_trailing_whitespace(content: &str) -> String {
    content
        .lines()
        .map(trim_trailing_ws)
        .collect::<Vec<_>>()
        .join("\n")
}

// Not the raw line: zero-width removal and fullwidth conversion run before trailing-whitespace
// removal, so "would trimming change this line" must be asked of what the fixer sees (#94).
// remove_zero_width must match the config (removal is optional; fullwidth conversion always
// runs). Line-dropping fixes (code fences, blank-line limits) are deliberately not reproduced:
// this only asks whether the line's own trailing whitespace is trimmable.
#[must_use]
pub(crate) fn line_after_pre_trim_fixes(line: &str, remove_zero_width: bool) -> String {
    let without_zero_width: String = if remove_zero_width {
        line.chars()
            .filter(|c| !ZERO_WIDTH_CHARS.contains(c))
            .collect()
    } else {
        line.to_string()
    };
    without_zero_width.replace(FULLWIDTH_SPACE, " ")
}

// Not `str::trim`: that strips all Unicode White_Space (form feed, NBSP,
// U+2028, ...), but the other fixes only touch ' ', '\t' and U+3000, so such
// lines would be deleted here while kept everywhere else. U+3000 stays in the
// set: fullwidth conversion plus trailing-whitespace removal turns a
// U+3000-only line into "", and excluding it breaks idempotency.
fn is_blank_line(line: &str) -> bool {
    line.chars()
        .all(|c| matches!(c, ' ' | '\t' | FULLWIDTH_SPACE))
}

fn split_bom(content: &str) -> (&str, &str) {
    content.split_at(if content.starts_with(BOM) {
        BOM.len_utf8()
    } else {
        0
    })
}

// A bare BOM still occupies a line of the output, so keep the map entry of
// the original first line when every body line was dropped.
fn reattach_bom(
    bom: &str,
    kept_lines: &[&str],
    mut kept_map: Vec<usize>,
    line_map: &[usize],
) -> (String, Vec<usize>) {
    if !bom.is_empty() && kept_map.is_empty() {
        kept_map.push(original_line(line_map, 0));
    }
    (format!("{bom}{}", kept_lines.join("\n")), kept_map)
}

#[must_use]
pub(super) fn normalize_eof_newline(content: &str) -> String {
    let trimmed = content.trim_end_matches('\n');
    if trimmed.is_empty() {
        return String::new();
    }
    format!("{trimmed}\n")
}

#[must_use]
pub(super) fn remove_leading_blank_lines(
    content: &str,
    line_map: &[usize],
) -> (String, Vec<usize>, Vec<Problem>) {
    let (bom, body) = split_bom(content);
    let lines: Vec<&str> = body.lines().collect();
    let first_non_blank = lines
        .iter()
        .position(|line| !is_blank_line(line))
        .unwrap_or(lines.len());

    // When only blanks follow a BOM, keep the BOM line: dropping it here would
    // leave a BOM-only line that re-reports a leading blank on every run.
    if !bom.is_empty() && first_non_blank == lines.len() {
        return (content.to_string(), line_map.to_vec(), vec![]);
    }

    let problems = if first_non_blank > 0 {
        vec![Problem {
            line: original_line(line_map, 0),
            kind: ProblemKind::LeadingBlankLines {
                count: first_non_blank,
            },
        }]
    } else {
        vec![]
    };

    #[expect(
        clippy::indexing_slicing,
        reason = "first_non_blank <= lines.len(), and line_map has one entry per line"
    )]
    let (result, new_line_map) = reattach_bom(
        bom,
        &lines[first_non_blank..],
        line_map[first_non_blank..].to_vec(),
        line_map,
    );

    (result, new_line_map, problems)
}

#[must_use]
pub(super) fn limit_consecutive_blank_lines(
    content: &str,
    max: usize,
    line_map: &[usize],
) -> (String, Vec<usize>, Vec<Problem>) {
    let mut problems = vec![];
    let mut result_lines = vec![];
    let mut new_line_map = vec![];
    let mut blank_count = 0;
    let mut problem_start_line = 0;

    let mut flush_run = |run_len: usize, run_start: usize| {
        if run_len > max {
            problems.push(Problem {
                line: run_start,
                kind: ProblemKind::ExcessiveBlankLines {
                    found: run_len,
                    limit: max,
                },
            });
        }
    };

    for (line_idx, line) in content.lines().enumerate() {
        if is_blank_line(line) {
            blank_count += 1;
            if blank_count <= max {
                result_lines.push(line);
                new_line_map.push(original_line(line_map, line_idx));
            } else if blank_count == max + 1 {
                problem_start_line = original_line(line_map, line_idx);
            }
            continue;
        }
        flush_run(blank_count, problem_start_line);
        blank_count = 0;
        result_lines.push(line);
        new_line_map.push(original_line(line_map, line_idx));
    }
    flush_run(blank_count, problem_start_line);

    (result_lines.join("\n"), new_line_map, problems)
}

fn is_code_fence(line: &str) -> bool {
    // ' ', '\t' and U+3000 are fence padding: indentation and trailing blanks
    // around a fence are still a fence, and a leading U+3000 must be included
    // because fullwidth conversion would otherwise turn a kept line into an
    // indented fence that the next run removes (breaking idempotency). Form feed
    // and NBSP are content, so they keep a line from being a fence.
    let trimmed = line.trim_matches([' ', '\t', FULLWIDTH_SPACE]);
    trimmed.strip_prefix("```").is_some_and(|after_backticks| {
        after_backticks
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '+' | ' ' | '\t' | FULLWIDTH_SPACE))
    })
}

#[must_use]
pub(super) fn remove_code_block_remnants(
    content: &str,
    line_map: &[usize],
) -> (String, Vec<usize>, Vec<Problem>) {
    let mut problems = vec![];
    let mut result_lines = vec![];
    let mut new_line_map = vec![];
    let (bom, body) = split_bom(content);

    for (line_idx, line) in body.lines().enumerate() {
        if is_code_fence(line) {
            problems.push(Problem {
                line: original_line(line_map, line_idx),
                kind: ProblemKind::CodeBlockRemnant,
            });
            continue;
        }

        result_lines.push(line);
        new_line_map.push(original_line(line_map, line_idx));
    }

    let (result, new_line_map) = reattach_bom(bom, &result_lines, new_line_map, line_map);

    (result, new_line_map, problems)
}

#[must_use]
pub(super) fn remove_zero_width_chars(content: &str, line_map: &[usize]) -> (String, Vec<Problem>) {
    let mut problems = vec![];
    let mut result = String::with_capacity(content.len());

    for (line_idx, line) in content.lines().enumerate() {
        for (col, ch) in line.chars().enumerate() {
            let is_zero_width = ZERO_WIDTH_CHARS.contains(&ch);
            let is_bom_at_start = ch == BOM && line_idx == 0 && col == 0;

            if is_zero_width && !is_bom_at_start {
                problems.push(Problem {
                    line: original_line(line_map, line_idx),
                    kind: ProblemKind::ZeroWidthCharacter,
                });
            } else {
                result.push(ch);
            }
        }
        result.push('\n');
    }

    if result.ends_with('\n') && !content.ends_with('\n') {
        result.pop();
    }

    (result, problems)
}
