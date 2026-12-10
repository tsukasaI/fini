use crate::colors::Colors;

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
