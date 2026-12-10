use std::collections::{HashMap, HashSet};

use super::ProblemKind;
use super::fix::original_line;

const DIRECTIVE: &str = "fini:ignore";
const NEXT_LINE_DIRECTIVE: &str = "fini:ignore-next-line";

pub(super) fn directive_start(line: &str) -> Option<usize> {
    line.find(DIRECTIVE)
}

// `All` is not an empty `Only`: an empty set suppresses nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
enum IgnoredKinds {
    All,
    Only(HashSet<String>),
}

#[derive(Default)]
pub(super) struct IgnoreMap {
    ignores: HashMap<usize, IgnoredKinds>,
    fix_kinds_only_directive: bool,
}

impl IgnoreMap {
    pub(super) fn is_empty(&self) -> bool {
        self.ignores.is_empty()
    }

    pub(super) fn has_fix_kinds_only_directive(&self) -> bool {
        self.fix_kinds_only_directive
    }

    pub(super) fn is_ignored(&self, line: usize, kind: &ProblemKind) -> bool {
        // Fix-type problems change the content regardless, so a directive
        // hiding them would leave `--check` failing with no explanation (#165).
        let Some(id) = kind.ignore_id() else {
            return false;
        };
        match self.ignores.get(&line) {
            None => false,
            Some(IgnoredKinds::All) => true,
            Some(IgnoredKinds::Only(set)) => set.contains(id),
        }
    }

    fn insert(&mut self, line: usize, kinds: IgnoredKinds) {
        // A vacant slot starts as an empty `Only`, not `All`.
        let slot = self
            .ignores
            .entry(line)
            .or_insert_with(|| IgnoredKinds::Only(HashSet::new()));
        match (slot, kinds) {
            (IgnoredKinds::Only(existing), IgnoredKinds::Only(new)) => existing.extend(new),
            (slot, IgnoredKinds::All) => *slot = IgnoredKinds::All,
            (IgnoredKinds::All, IgnoredKinds::Only(_)) => {}
        }
    }
}

pub(super) fn parse_ignore_directives(content: &str, line_map: &[usize]) -> IgnoreMap {
    let mut map = IgnoreMap::default();

    for (idx, line) in content.lines().enumerate() {
        let line_num = original_line(line_map, idx);
        // The user's literal next line, per the README ("suppress all
        // detections on the next line") — not the next surviving line in
        // `content`. If a fix removed that line (e.g. a code fence), the
        // directive simply matches no problem, rather than reaching past it
        // to whatever line took its place.
        let next_line_num = line_num + 1;

        let Some(pos) = directive_start(line) else {
            continue;
        };
        let is_next_line = line[pos..].starts_with(NEXT_LINE_DIRECTIVE);
        let kinds = parse_kind_list(
            line,
            pos + if is_next_line {
                NEXT_LINE_DIRECTIVE.len()
            } else {
                DIRECTIVE.len()
            },
        );
        if let IgnoredKinds::Only(ids) = &kinds
            && ids.iter().all(|id| super::is_fix_kind_id(id))
        {
            map.fix_kinds_only_directive = true;
        }
        if is_next_line {
            // Same kind restriction on the directive's own line as on the
            // next line — not ignore-all (issue #95).
            map.insert(line_num, kinds.clone());
            map.insert(next_line_num, kinds);
        } else {
            map.insert(line_num, kinds);
        }
    }

    map
}

const COMMENT_TERMINATORS: [&str; 5] = ["*/", "-->", "#}", "*)", "%>"];

// Text after the list that is not nothing, a comment terminator or "-- reason" is returned as
// one unknown kind, which suppresses nothing. Not "all kinds": "fini:ignore: todo", a mention
// inside a string, or a reason without "--" would then suppress every detection on the line, a
// secret included.
fn parse_kind_list(line: &str, offset: usize) -> IgnoredKinds {
    let after_directive = line[offset..].trim();
    let mut kinds = HashSet::new();
    let mut rest = after_directive;
    loop {
        let name_len = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
            .unwrap_or(rest.len());
        // Trailing dashes belong to what follows (`todo-->`, `todo--`), and
        // a leading one is the reason marker, never a name.
        let name = rest[..name_len].trim_end_matches('-');
        if name.is_empty() || name.starts_with('-') {
            break;
        }
        kinds.insert(name.to_lowercase());
        rest = rest[name.len()..].trim_start();
        match rest.strip_prefix(',') {
            Some(after_comma) => rest = after_comma.trim_start(),
            None => break,
        }
    }

    let is_reason = rest
        .strip_prefix("--")
        .is_some_and(|reason| reason.is_empty() || reason.starts_with(char::is_whitespace));
    let list_is_complete = rest.is_empty()
        || is_reason
        || COMMENT_TERMINATORS
            .iter()
            .any(|terminator| rest.starts_with(terminator));
    if !list_is_complete {
        return IgnoredKinds::Only(HashSet::from([after_directive.to_lowercase()]));
    }
    if kinds.is_empty() {
        IgnoredKinds::All
    } else {
        IgnoredKinds::Only(kinds)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::normalize;

    #[test]
    fn ignore_all_same_line() {
        let content = "// TODO: fix this fini:ignore\n";
        let map = parse_ignore_directives(content, &normalize::identity_line_map(content));
        assert!(
            map.is_ignored(1, &ProblemKind::TodoComment),
            "a bare fini:ignore must suppress a TODO on its own line: {content:?}"
        );
        assert!(
            map.is_ignored(1, &ProblemKind::DebugCode { pattern: "print(" }),
            "a bare fini:ignore must suppress every kind, including debug code: {content:?}"
        );
    }

    #[test]
    fn ignore_selective_same_line() {
        let content = "console.log('x'); // TODO: fix fini:ignore debug\n";
        let map = parse_ignore_directives(content, &normalize::identity_line_map(content));
        assert!(
            map.is_ignored(
                1,
                &ProblemKind::DebugCode {
                    pattern: "console.log("
                }
            ),
            "fini:ignore debug must suppress console.log on that line: {content:?}"
        );
        assert!(
            !map.is_ignored(1, &ProblemKind::TodoComment),
            "fini:ignore debug must not suppress the TODO on that line: {content:?}"
        );
    }

    #[test]
    fn ignore_multiple_kinds() {
        let content = "// fini:ignore todo,debug,secret\n";
        let map = parse_ignore_directives(content, &normalize::identity_line_map(content));
        assert!(
            map.is_ignored(1, &ProblemKind::TodoComment),
            "a todo,debug,secret list must suppress TODO: {content:?}"
        );
        assert!(
            map.is_ignored(1, &ProblemKind::DebugCode { pattern: "dbg!(" }),
            "a todo,debug,secret list must suppress debug code: {content:?}"
        );
        assert!(
            map.is_ignored(1, &ProblemKind::SecretPattern { hint: "key" }),
            "a todo,debug,secret list must suppress secrets: {content:?}"
        );
        assert!(
            !map.is_ignored(1, &ProblemKind::FixmeComment),
            "a kind missing from the list (fixme) must stay reported: {content:?}"
        );
    }

    #[test]
    fn ignore_kinds_with_spaces() {
        let content = "// fini:ignore todo , debug\n";
        let map = parse_ignore_directives(content, &normalize::identity_line_map(content));
        assert!(
            map.is_ignored(1, &ProblemKind::TodoComment),
            "spaces before a comma must not hide the todo kind: {content:?}"
        );
        assert!(
            map.is_ignored(1, &ProblemKind::DebugCode { pattern: "print(" }),
            "spaces after a comma must not hide the debug kind: {content:?}"
        );
    }

    #[test]
    fn ignore_next_line_all() {
        let content = "// fini:ignore-next-line\n// TODO: fix this\n";
        let map = parse_ignore_directives(content, &normalize::identity_line_map(content));
        assert!(
            map.is_ignored(1, &ProblemKind::TodoComment),
            "the directive line itself must be suppressed: {content:?}"
        );
        assert!(
            map.is_ignored(2, &ProblemKind::TodoComment),
            "a bare ignore-next-line must suppress a TODO on line 2: {content:?}"
        );
        assert!(
            map.is_ignored(2, &ProblemKind::DebugCode { pattern: "dbg!(" }),
            "a bare ignore-next-line must suppress debug code on line 2: {content:?}"
        );
    }

    #[test]
    fn ignore_next_line_selective() {
        let content = "# fini:ignore-next-line debug,secret\nprint('hello')\n";
        let map = parse_ignore_directives(content, &normalize::identity_line_map(content));
        assert!(
            map.is_ignored(2, &ProblemKind::DebugCode { pattern: "print(" }),
            "ignore-next-line debug,secret must suppress debug code on line 2: {content:?}"
        );
        assert!(
            map.is_ignored(2, &ProblemKind::SecretPattern { hint: "key" }),
            "ignore-next-line debug,secret must suppress secrets on line 2: {content:?}"
        );
        assert!(
            !map.is_ignored(2, &ProblemKind::TodoComment),
            "ignore-next-line debug,secret must not suppress a TODO on line 2: {content:?}"
        );
    }

    #[test]
    fn hash_comment_style() {
        let content = "# TODO: something fini:ignore\n";
        let map = parse_ignore_directives(content, &normalize::identity_line_map(content));
        assert!(
            map.is_ignored(1, &ProblemKind::TodoComment),
            "a directive after a # comment must be recognized: {content:?}"
        );
    }

    #[test]
    fn block_comment_style() {
        let content = "/* TODO: something fini:ignore */\n";
        let map = parse_ignore_directives(content, &normalize::identity_line_map(content));
        assert!(
            map.is_ignored(1, &ProblemKind::TodoComment),
            "a directive inside a block comment must be recognized: {content:?}"
        );
    }

    #[test]
    fn html_comment_style() {
        let content = "<!-- TODO: something fini:ignore -->\n";
        let map = parse_ignore_directives(content, &normalize::identity_line_map(content));
        assert!(
            map.is_ignored(1, &ProblemKind::TodoComment),
            "a directive inside an HTML comment must be recognized: {content:?}"
        );
    }

    #[test]
    fn block_comment_selective() {
        let content = "/* fini:ignore todo */\n";
        let map = parse_ignore_directives(content, &normalize::identity_line_map(content));
        assert!(
            map.is_ignored(1, &ProblemKind::TodoComment),
            "a todo kind before the block terminator must suppress TODO: {content:?}"
        );
        assert!(
            !map.is_ignored(1, &ProblemKind::FixmeComment),
            "a todo kind before the block terminator must not suppress FIXME: {content:?}"
        );
    }

    #[test]
    fn other_comment_terminators_mean_all_kinds() {
        for content in [
            "{# TODO: x fini:ignore #}\n",
            "(* TODO: x fini:ignore *)\n",
            "<%# TODO: x fini:ignore %>\n",
            "# TODO: x fini:ignore -- kept on purpose\n",
        ] {
            let map = parse_ignore_directives(content, &normalize::identity_line_map(content));
            assert!(
                map.is_ignored(1, &ProblemKind::TodoComment),
                "a directive before any comment terminator must suppress TODO: {content:?}"
            );
            assert!(
                map.is_ignored(1, &ProblemKind::FixmeComment),
                "no kind named means all kinds: {content:?}"
            );
        }
    }

    #[test]
    fn text_after_a_kind_is_not_part_of_it() {
        for content in [
            "# TODO: x fini:ignore todo -- kept on purpose\n",
            "{# TODO: x fini:ignore todo #}\n",
            "(* TODO: x fini:ignore todo, debug *)\n",
        ] {
            let map = parse_ignore_directives(content, &normalize::identity_line_map(content));
            assert!(
                map.is_ignored(1, &ProblemKind::TodoComment),
                "the named todo kind must still suppress TODO when text follows: {content:?}"
            );
            assert!(
                !map.is_ignored(1, &ProblemKind::FixmeComment),
                "only the named kinds: {content:?}"
            );
        }
    }

    #[test]
    fn second_kind_before_a_terminator_is_read() {
        let content = "(* TODO: x fini:ignore todo, debug *)\n";
        let map = parse_ignore_directives(content, &normalize::identity_line_map(content));
        assert!(
            map.is_ignored(1, &ProblemKind::DebugCode { pattern: "print(" }),
            "a second kind before the terminator must be read as debug: {content:?}"
        );
    }

    #[test]
    fn unrecognized_text_after_the_directive_suppresses_nothing() {
        for content in [
            "token = x # fini:ignore: todo\n",
            "token = x # fini:ignore [todo]\n",
            "token = x # fini:ignore (see #12)\n",
            "token = x # fini:ignore \u{7406}\u{7531}\n",
            "log(\"see fini:ignore\"); token = x\n",
            "token = x # fini:ignore todo debug\n",
            "token = x # fini:ignore\u{202E} todo\n",
        ] {
            let map = parse_ignore_directives(content, &normalize::identity_line_map(content));
            for kind in [
                ProblemKind::SecretPattern { hint: "key" },
                ProblemKind::TodoComment,
                ProblemKind::BidiControl,
            ] {
                assert!(
                    !map.is_ignored(1, &kind),
                    "unrecognized directive text must suppress nothing: {kind:?} in {content:?}"
                );
            }
        }
    }

    #[test]
    fn terminator_glued_to_a_kind_still_ends_the_list() {
        for content in [
            "<!-- TODO: x fini:ignore todo-->\n",
            "<!-- TODO: x fini:ignore line-length, todo-->\n",
            "/* TODO: x fini:ignore todo*/\n",
            "# TODO: x fini:ignore todo--\n",
        ] {
            let map = parse_ignore_directives(content, &normalize::identity_line_map(content));
            assert!(
                map.is_ignored(1, &ProblemKind::TodoComment),
                "a terminator glued to todo must still leave the todo kind suppressed: {content:?}"
            );
            assert!(
                !map.is_ignored(1, &ProblemKind::SecretPattern { hint: "key" }),
                "a terminator glued to the list must not turn it into all kinds: {content:?}"
            );
        }
    }

    #[test]
    fn comma_inside_a_reason_does_not_name_a_kind() {
        let content = "# TODO: x fini:ignore todo -- legacy, secret rotation pending\n";
        let map = parse_ignore_directives(content, &normalize::identity_line_map(content));
        assert!(
            map.is_ignored(1, &ProblemKind::TodoComment),
            "the todo kind before the reason must suppress TODO: {content:?}"
        );
        assert!(
            !map.is_ignored(1, &ProblemKind::SecretPattern { hint: "key" }),
            "a word after a comma inside the reason must not name the secret kind: {content:?}"
        );
    }

    #[test]
    fn unknown_first_word_still_suppresses_nothing() {
        let content = "// TODO: x fini:ignore tood\n";
        let map = parse_ignore_directives(content, &normalize::identity_line_map(content));
        assert!(
            !map.is_ignored(1, &ProblemKind::TodoComment),
            "a misspelled first kind must suppress nothing: {content:?}"
        );
    }

    #[test]
    fn directive_line_self_suppresses() {
        let content = "// fini:ignore-next-line todo\nsome code\n";
        let map = parse_ignore_directives(content, &normalize::identity_line_map(content));
        assert!(
            map.is_ignored(1, &ProblemKind::TodoComment),
            "ignore-next-line todo must suppress the TODO kind on its own line: {content:?}"
        );
        assert!(
            !map.is_ignored(1, &ProblemKind::SecretPattern { hint: "key" }),
            "ignore-next-line todo must not suppress other kinds on its own line: {content:?}"
        );
    }

    #[test]
    fn unknown_kind_silently_ignored() {
        let content = "// fini:ignore unknown,todo\n";
        let map = parse_ignore_directives(content, &normalize::identity_line_map(content));
        assert!(
            map.is_ignored(1, &ProblemKind::TodoComment),
            "an unknown kind in the list must not stop the known todo kind from applying: {content:?}"
        );
    }

    #[test]
    fn ignore_next_line_at_end_of_file() {
        let content = "// fini:ignore-next-line\n";
        let map = parse_ignore_directives(content, &normalize::identity_line_map(content));
        assert!(
            map.is_ignored(1, &ProblemKind::TodoComment),
            "the directive line must suppress its own line: {content:?}"
        );
        assert!(
            map.is_ignored(2, &ProblemKind::TodoComment),
            "a directive on the last line must also cover the nonexistent next line without failing: {content:?}"
        );
    }

    #[test]
    fn multiple_directives_merge() {
        let content = "// fini:ignore-next-line todo\n// FIXME: broken fini:ignore fixme\n";
        let map = parse_ignore_directives(content, &normalize::identity_line_map(content));
        assert!(
            map.is_ignored(2, &ProblemKind::TodoComment),
            "the todo from the ignore-next-line directive must apply to line 2: {content:?}"
        );
        assert!(
            map.is_ignored(2, &ProblemKind::FixmeComment),
            "the fixme from the same-line directive must apply to line 2: {content:?}"
        );
        assert!(
            !map.is_ignored(2, &ProblemKind::DebugCode { pattern: "print(" }),
            "kinds named by neither directive must stay reported on line 2: {content:?}"
        );
    }

    #[test]
    fn ignore_all_wins_over_selective() {
        let content = "// fini:ignore-next-line\n// TODO: fix fini:ignore todo\n";
        let map = parse_ignore_directives(content, &normalize::identity_line_map(content));
        assert!(
            map.is_ignored(2, &ProblemKind::TodoComment),
            "line 2 must stay suppressed for TODO when both directives apply: {content:?}"
        );
        assert!(
            map.is_ignored(2, &ProblemKind::DebugCode { pattern: "print(" }),
            "a bare directive must win over the selective one and suppress debug code: {content:?}"
        );
    }

    #[test]
    fn no_directives_returns_empty() {
        let content = "// just a comment\nfn main() {}\n";
        let map = parse_ignore_directives(content, &normalize::identity_line_map(content));
        assert!(
            map.is_empty(),
            "content without directives must give an empty ignore map: {content:?}"
        );
    }

    #[test]
    fn fix_kinds_never_suppressed() {
        let kinds = [
            ProblemKind::FullWidthSpace,
            ProblemKind::ZeroWidthCharacter,
            ProblemKind::CodeBlockRemnant,
            ProblemKind::LeadingBlankLines { count: 1 },
            ProblemKind::ExcessiveBlankLines { found: 5, limit: 2 },
        ];
        let content = "x fini:ignore fullwidth,zero-width,code-block,leading-blanks,blank-lines\ny fini:ignore\n";
        let map = parse_ignore_directives(content, &normalize::identity_line_map(content));
        for kind in &kinds {
            assert!(!map.is_ignored(1, kind), "selective: {kind:?}");
            assert!(!map.is_ignored(2, kind), "ignore-all: {kind:?}");
        }
        assert!(
            map.is_ignored(2, &ProblemKind::TodoComment),
            "a bare fini:ignore must still suppress detection kinds on line 2: {content:?}"
        );
    }

    #[test]
    fn fix_kinds_only_directive_flag() {
        let flagged = |content: &str| {
            parse_ignore_directives(content, &normalize::identity_line_map(content))
                .has_fix_kinds_only_directive()
        };
        assert!(
            flagged("x fini:ignore fullwidth\n"),
            "a directive naming only a fix kind must set the flag"
        );
        assert!(
            flagged("# fini:ignore-next-line zero-width, blank-lines\n"),
            "an ignore-next-line naming only fix kinds must set the flag"
        );
        assert!(
            flagged("x fini:ignore leading-blanks,code-block\n"),
            "the remaining fix kind ids must be recognized"
        );
        assert!(
            !flagged("x fini:ignore\n"),
            "a bare directive must not set the flag"
        );
        assert!(
            !flagged("x fini:ignore todo\n"),
            "a directive naming a detection kind must not set the flag"
        );
        assert!(
            !flagged("x fini:ignore fullwidth,todo\n"),
            "a list mixing fix and detection kinds must not set the flag"
        );
        assert!(
            !flagged("x fini:ignore bogus\n"),
            "an unknown kind must not set the flag"
        );
    }

    #[test]
    fn insert_merges_all_kind_combinations() {
        let set = |ids: &[&str]| {
            IgnoredKinds::Only(ids.iter().map(|s| s.to_string()).collect::<HashSet<_>>())
        };
        let merged = |first: IgnoredKinds, second: IgnoredKinds| {
            let mut map = IgnoreMap::default();
            map.insert(1, first);
            map.insert(1, second);
            map.ignores.remove(&1).unwrap()
        };
        assert_eq!(
            merged(set(&["todo"]), set(&["fixme"])),
            set(&["todo", "fixme"]),
            "two kind sets must merge into their union"
        );
        assert_eq!(
            merged(set(&["todo"]), IgnoredKinds::All),
            IgnoredKinds::All,
            "merging all kinds into a set must give all kinds"
        );
        assert_eq!(
            merged(IgnoredKinds::All, set(&["todo"])),
            IgnoredKinds::All,
            "merging a set into all kinds must keep all kinds"
        );
        assert_eq!(
            merged(IgnoredKinds::All, IgnoredKinds::All),
            IgnoredKinds::All,
            "merging all kinds with all kinds must stay all kinds"
        );
    }

    #[test]
    fn line_length_ignore() {
        let content =
            "let x = \"a very long string that exceeds the limit\"; // fini:ignore line-length\n";
        let map = parse_ignore_directives(content, &normalize::identity_line_map(content));
        assert!(
            map.is_ignored(
                1,
                &ProblemKind::LongLine {
                    length: 100,
                    limit: 80
                }
            ),
            "fini:ignore line-length must suppress a long-line problem: {content:?}"
        );
    }
}
