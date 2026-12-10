#![warn(unnameable_types)]

mod atomic_write;
mod colors;
mod config;
mod exit;
mod normalize;
mod output;
mod progress;
mod read_gate;
mod run_result;
mod scan;
mod stdin;
mod walker;

pub use colors::should_use_colors;
pub use config::{
    FiniToml, LoadConfigurationError, NormalizeSection, check_editorconfig_warnings,
    generate_init_file, load_configuration, merge_exclude_patterns, merge_normalize_config,
    warn_config_downgrades,
};
pub use exit::Exit;
pub use normalize::NormalizeConfig;
pub use output::{
    OutputContext, OutputMode, eprint_line, escape_line_breaks, escape_multiline_message,
    print_line, safe_path_display,
};
pub use run_result::{Action, RunResult};
pub use scan::{Config, run};
pub use stdin::{StdinOptions, run_stdin};
