#[derive(Debug, Clone)]
pub struct Problem {
    pub line: usize,
    pub kind: ProblemKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProblemKind {
    FullWidthSpace,
    LeadingBlankLines { count: usize },
    ZeroWidthCharacter,
    ExcessiveBlankLines { found: usize, limit: usize },
    CodeBlockRemnant,
    TodoComment,
    FixmeComment,
    DebugCode { pattern: &'static str },
    SecretPattern { hint: &'static str },
    LongLine { length: usize, limit: usize },
    BidiControl,
}

const FIX_KIND_IDS: [&str; 5] = [
    "fullwidth",
    "leading-blanks",
    "zero-width",
    "blank-lines",
    "code-block",
];

pub(crate) fn is_fix_kind_id(id: &str) -> bool {
    FIX_KIND_IDS.contains(&id)
}

pub const FIX_KIND_IGNORE_HINT: &str = "Hint: fini:ignore only suppresses detections (todo, fixme, debug, secret, line-length, bidi); fix kinds like 'fullwidth' cannot be suppressed";

impl ProblemKind {
    #[must_use]
    pub fn is_detection_only(&self) -> bool {
        self.ignore_id().is_some()
    }

    #[must_use]
    pub fn fix_id(&self) -> Option<&'static str> {
        match self {
            ProblemKind::FullWidthSpace => Some("fullwidth"),
            ProblemKind::LeadingBlankLines { .. } => Some("leading-blanks"),
            ProblemKind::ZeroWidthCharacter => Some("zero-width"),
            ProblemKind::ExcessiveBlankLines { .. } => Some("blank-lines"),
            ProblemKind::CodeBlockRemnant => Some("code-block"),
            ProblemKind::TodoComment
            | ProblemKind::FixmeComment
            | ProblemKind::DebugCode { .. }
            | ProblemKind::SecretPattern { .. }
            | ProblemKind::LongLine { .. }
            | ProblemKind::BidiControl => None,
        }
    }

    /// None for fix kinds, which a directive never suppresses. Exhaustive (no wildcard) so a new
    /// variant must be classified here and in fix_id; `is_detection_only` derives from this.
    #[must_use]
    pub fn ignore_id(&self) -> Option<&'static str> {
        match self {
            ProblemKind::TodoComment => Some("todo"),
            ProblemKind::FixmeComment => Some("fixme"),
            ProblemKind::DebugCode { .. } => Some("debug"),
            ProblemKind::SecretPattern { .. } => Some("secret"),
            ProblemKind::LongLine { .. } => Some("line-length"),
            ProblemKind::BidiControl => Some("bidi"),
            ProblemKind::FullWidthSpace
            | ProblemKind::LeadingBlankLines { .. }
            | ProblemKind::ZeroWidthCharacter
            | ProblemKind::ExcessiveBlankLines { .. }
            | ProblemKind::CodeBlockRemnant => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Every variant, walked through a no-wildcard match: adding a variant
    // fails to compile in `next` instead of silently escaping the tests
    // below (a fixed-length array would not).
    fn all_kinds() -> Vec<ProblemKind> {
        // Invariant: exactly one arm returns `None` (the terminal). A new
        // variant must be chained from the current terminal and become the
        // new terminal; a bare `NewKind => None` arm would drop it from the
        // walk.
        fn next(kind: &ProblemKind) -> Option<ProblemKind> {
            match kind {
                ProblemKind::FullWidthSpace => Some(ProblemKind::LeadingBlankLines { count: 1 }),
                ProblemKind::LeadingBlankLines { .. } => Some(ProblemKind::ZeroWidthCharacter),
                ProblemKind::ZeroWidthCharacter => {
                    Some(ProblemKind::ExcessiveBlankLines { found: 3, limit: 2 })
                }
                ProblemKind::ExcessiveBlankLines { .. } => Some(ProblemKind::CodeBlockRemnant),
                ProblemKind::CodeBlockRemnant => Some(ProblemKind::TodoComment),
                ProblemKind::TodoComment => Some(ProblemKind::FixmeComment),
                ProblemKind::FixmeComment => Some(ProblemKind::DebugCode { pattern: "print(" }),
                ProblemKind::DebugCode { .. } => Some(ProblemKind::SecretPattern { hint: "key" }),
                ProblemKind::SecretPattern { .. } => Some(ProblemKind::LongLine {
                    length: 100,
                    limit: 80,
                }),
                ProblemKind::LongLine { .. } => Some(ProblemKind::BidiControl),
                ProblemKind::BidiControl => None,
            }
        }
        let mut kinds = vec![ProblemKind::FullWidthSpace];
        while let Some(k) = next(kinds.last().unwrap()) {
            kinds.push(k);
        }
        assert!(
            matches!(kinds.last(), Some(ProblemKind::BidiControl)),
            "walk must end at the last-declared ProblemKind variant"
        );
        kinds
    }

    #[test]
    fn test_fix_kind_ids_match_ignore_id_split() {
        let kinds = all_kinds();
        let fix_ids: Vec<&str> = kinds.iter().filter_map(ProblemKind::fix_id).collect();
        assert_eq!(
            FIX_KIND_IDS.to_vec(),
            fix_ids,
            "the fix kinds in the walk must be exactly FIX_KIND_IDS in order: {fix_ids:?}"
        );
        for kind in &kinds {
            assert_ne!(
                kind.fix_id().is_some(),
                kind.ignore_id().is_some(),
                "every kind must be exactly one of fix-only or ignorable: {kind:?}"
            );
            if let Some(id) = kind.ignore_id() {
                assert!(
                    !is_fix_kind_id(id),
                    "an ignorable kind id must not be listed as a fix kind id: {id}"
                );
                assert!(FIX_KIND_IGNORE_HINT.contains(id), "hint omits {id}");
            }
        }
    }

    #[test]
    fn test_fix_kind_hint_says_cannot_be_suppressed() {
        assert!(
            FIX_KIND_IGNORE_HINT.contains("cannot be suppressed"),
            "the hint must tell users fix kinds cannot be suppressed"
        );
        assert!(
            !FIX_KIND_IGNORE_HINT.contains("always applied"),
            "the hint must not claim fix kinds are always applied"
        );
    }
}
