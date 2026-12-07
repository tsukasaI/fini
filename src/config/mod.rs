mod editorconfig;
mod file;
mod fini_toml;
mod init;
mod merge;
mod startup;

pub use editorconfig::{
    check_editorconfig_conflicts, find_editorconfig, parse_editorconfig, EditorConfigSettings,
};
pub use file::{find_config_file, load_config, ConfigDiscovery, ConfigError};
pub use fini_toml::{FiniToml, NormalizeSection};
pub use init::generate_init_file;
pub use merge::{merge_exclude_patterns, merge_normalize_config, CliNormalizeOptions};
pub use startup::{
    check_editorconfig_warnings, load_configuration, warn_config_downgrades, LoadConfigurationError,
};
