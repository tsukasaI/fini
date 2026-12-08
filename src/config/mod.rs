mod editorconfig;
mod file;
mod fini_toml;
mod init;
mod merge;
mod startup;

pub use editorconfig::{
    EditorConfigSettings, check_editorconfig_conflicts, find_editorconfig, parse_editorconfig,
};
pub use file::{ConfigDiscovery, ConfigError, find_config_file, load_config};
pub use fini_toml::{FiniToml, NormalizeSection};
pub use init::generate_init_file;
pub use merge::{CliNormalizeOptions, merge_exclude_patterns, merge_normalize_config};
pub use startup::{
    LoadConfigurationError, check_editorconfig_warnings, load_configuration, warn_config_downgrades,
};
