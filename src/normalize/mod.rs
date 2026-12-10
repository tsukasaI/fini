mod detect;
mod fix;
mod format_fixes;
mod ignore;
mod pipeline;
mod problem;

pub(crate) use detect::mask_secret_lines;
pub(crate) use format_fixes::{EofNewlineFix, FormatFixes};
pub use pipeline::NormalizeConfig;
#[cfg(test)]
use pipeline::identity_line_map;
pub(crate) use pipeline::{DEFAULT_MAX_FILE_SIZE, NormalizeResult, normalize_content};
pub(crate) use problem::{FIX_KIND_IGNORE_HINT, Problem, ProblemKind, is_fix_kind_id};
