// Not `ProblemKind`s: problems are always listed and can be matched against `fini:ignore`, while
// these are printed only where no diff shows the change (issue #79).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FormatFixes {
    pub line_endings: bool,
    pub eof_newline: Option<EofNewlineFix>,
    /// Original 1-indexed line numbers, ascending.
    pub trailing_whitespace_lines: Vec<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EofNewlineFix {
    Added,
    ExtraRemoved,
}
