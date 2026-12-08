mod detect;
mod fix;
mod ignore;
mod pipeline;
mod problem;

pub(crate) use detect::mask_secret_lines;
pub(crate) use fix::{line_after_pre_trim_fixes, normalize_line_endings, trim_trailing_ws};
#[cfg(test)]
use pipeline::identity_line_map;
pub use pipeline::{DEFAULT_MAX_FILE_SIZE, NormalizeConfig, NormalizeResult, normalize_content};
pub(crate) use problem::is_fix_kind_id;
pub use problem::{FIX_KIND_IGNORE_HINT, Problem, ProblemKind};
