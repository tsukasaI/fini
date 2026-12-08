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

pub use colors::{Colors, should_use_colors};
pub use config::{
    CliNormalizeOptions, ConfigDiscovery, ConfigError, EditorConfigSettings, FiniToml,
    LoadConfigurationError, NormalizeSection, check_editorconfig_conflicts,
    check_editorconfig_warnings, find_config_file, find_editorconfig, generate_init_file,
    load_config, load_configuration, merge_exclude_patterns, merge_normalize_config,
    parse_editorconfig, warn_config_downgrades,
};
pub use exit::Exit;
pub use normalize::{
    DEFAULT_MAX_FILE_SIZE, FIX_KIND_IGNORE_HINT, NormalizeConfig, NormalizeResult, Problem,
    ProblemKind, normalize_content,
};
pub use output::{
    OutputContext, OutputMode, eprint_line, escape_line_breaks, escape_multiline_message,
    print_check_report_to, print_line, print_problems_to, safe_path_display,
    warn_suppressed_security_detections,
};
pub use read_gate::{SkipReason, read_gated};
pub use scan::{Config, RunResult, run};
pub use stdin::{StdinOptions, run_stdin};
