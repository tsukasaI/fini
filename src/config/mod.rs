mod editorconfig;
mod file;
mod fini_toml;
mod init;
mod merge;
mod startup;

pub use fini_toml::{FiniToml, NormalizeSection};
pub use init::generate_init_file;
pub use merge::{CliNormalizeOptions, merge_exclude_patterns, merge_normalize_config};
pub use startup::{
    LoadConfigurationError, check_editorconfig_warnings, load_configuration, warn_config_downgrades,
};
