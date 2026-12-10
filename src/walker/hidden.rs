#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Hidden {
    Skip,
    Include,
}

impl From<bool> for Hidden {
    fn from(include_hidden: bool) -> Self {
        if include_hidden {
            Hidden::Include
        } else {
            Hidden::Skip
        }
    }
}
