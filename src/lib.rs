#![warn(unnameable_types)]

mod atomic_write;
mod colors;
mod config;
mod exit;
mod normalize;
mod output;
mod progress;
mod read_gate;
mod scan;
mod stdin;
mod walker;

pub use colors::{should_use_colors, Colors};
pub use config::{
    check_editorconfig_conflicts, check_editorconfig_warnings, find_config_file, find_editorconfig,
    generate_init_file, load_config, load_configuration, merge_exclude_patterns,
    merge_normalize_config, parse_editorconfig, warn_config_downgrades, CliNormalizeOptions,
    ConfigDiscovery, ConfigError, EditorConfigSettings, FiniToml, LoadConfigurationError,
    NormalizeSection,
};
pub use exit::Exit;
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
pub use stdin::{run_stdin, StdinOptions};
