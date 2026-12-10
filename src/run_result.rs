use crate::exit::Exit;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Fix,
    Preview,
    Check,
}

#[derive(Default)]
pub struct RunResult {
    pub files_fixed: usize,
    pub files_with_problems: usize,
    pub fullwidth_spaces: usize,
    pub errors: usize,
    pub skipped: usize,
    pub suppressed: usize,
    pub suppressed_secrets: usize,
    pub excluded_arguments: usize,
}

impl RunResult {
    #[must_use]
    pub fn has_problems(&self) -> bool {
        self.files_with_problems > 0
    }

    #[must_use]
    pub fn has_errors(&self) -> bool {
        self.errors > 0
    }

    pub fn exit(&self, action: Action) -> Exit {
        if self.has_errors() {
            Exit::Error
        } else if action == Action::Check && self.has_problems() {
            Exit::Problems
        } else {
            Exit::Success
        }
    }
}
