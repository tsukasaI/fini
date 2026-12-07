#![warn(unnameable_types)]

mod atomic_write;
mod colors;
mod config;
mod normalize;
mod output;
mod progress;
mod read_gate;
mod scan;
mod walker;

pub use colors::{should_use_colors, Colors};
pub use config::{
    check_editorconfig_conflicts, find_config_file, find_editorconfig, generate_init_file,
    load_config, merge_exclude_patterns, merge_normalize_config, parse_editorconfig,
    CliNormalizeOptions, ConfigDiscovery, ConfigError, EditorConfigSettings, FiniToml,
    NormalizeSection,
};
pub use normalize::{
    normalize_content, NormalizeConfig, NormalizeResult, Problem, ProblemKind,
    DEFAULT_MAX_FILE_SIZE, FIX_KIND_IGNORE_HINT,
};
pub use output::{
    escape_line_breaks, escape_multiline_message, print_check_report_to, print_problems_to,
    safe_path_display, warn_suppressed_security_detections, OutputContext, OutputMode,
};
pub use read_gate::{read_gated, SkipReason};
pub use scan::{run, Config, RunResult};
