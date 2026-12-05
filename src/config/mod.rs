mod editorconfig;
mod file;
mod init;
mod merge;
mod toml_schema;

pub use editorconfig::{
    check_editorconfig_conflicts, find_editorconfig, parse_editorconfig, EditorConfigSettings,
};
pub use file::{find_config_file, load_config, ConfigDiscovery, ConfigError};
pub use init::generate_init_file;
pub use merge::{merge_exclude_patterns, merge_normalize_config, CliNormalizeOptions};
pub use toml_schema::{FiniToml, NormalizeSection};
