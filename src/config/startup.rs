use std::fmt;
use std::path::Path;

use crate::normalize::{DEFAULT_MAX_FILE_SIZE, NormalizeConfig};
use crate::output::{eprint_line, escape_line_breaks, safe_path_display};

use super::editorconfig::{check_editorconfig_conflicts, find_editorconfig, parse_editorconfig};
use super::file::{ConfigError, find_config_file, load_config};
use super::fini_toml::FiniToml;
use super::merge::CliNormalizeOptions;

// A repo-local fini.toml can disable secret detection for the repo being scanned (issue #45):
// allowed, but warned even under --quiet.
pub fn warn_config_downgrades(normalize: &NormalizeConfig, cli: &CliNormalizeOptions) {
    if !normalize.detect_secrets && cli.no_detect_secrets.is_none() {
        eprint_line(format_args!(
            "Warning: config file disables secret detection (detect_secrets = false)"
        ));
    }
    if !normalize.detect_bidi && cli.no_detect_bidi.is_none() {
        eprint_line(format_args!(
            "Warning: config file disables bidirectional control detection (detect_bidi = false)"
        ));
    }
    if cli.max_file_size.is_none() && normalize.max_file_size < DEFAULT_MAX_FILE_SIZE {
        eprint_line(format_args!(
            "Warning: config file lowers max_file_size to {} bytes; larger input is not checked",
            normalize.max_file_size
        ));
    }
}

pub struct LoadConfigurationError {
    path: String,
    source: ConfigError,
}

impl fmt::Display for LoadConfigurationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.path, self.source)
    }
}

impl fmt::Debug for LoadConfigurationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl std::error::Error for LoadConfigurationError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.source)
    }
}

pub fn load_configuration(
    explicit_path: Option<&Path>,
    cwd: Option<&Path>,
    quiet: bool,
) -> Result<Option<FiniToml>, LoadConfigurationError> {
    let p = match explicit_path {
        Some(explicit) => explicit.to_path_buf(),
        None => {
            let Some(discovery) = cwd.map(find_config_file) else {
                return Ok(None);
            };
            // Only discovered paths are skipped, not --config, which the user chose. Warned even
            // under --quiet, like warn_config_downgrades.
            for skipped in &discovery.skipped {
                eprint_line(format_args!(
                    "Warning: ignoring {}: not a regular file (a symlink?); pass it with --config to use it",
                    safe_path_display(skipped)
                ));
            }
            for (path, kind) in &discovery.unreadable {
                eprint_line(format_args!(
                    "Warning: cannot check {} for a config file: {kind}",
                    safe_path_display(path)
                ));
            }
            let Some(found) = discovery.found else {
                return Ok(None);
            };
            found
        }
    };

    match load_config(&p) {
        Ok(config) => {
            if !quiet {
                eprint_line(format_args!("Using config: {}", safe_path_display(&p)));
            }
            Ok(Some(config))
        }
        Err(source) => Err(LoadConfigurationError {
            path: safe_path_display(&p),
            source,
        }),
    }
}

pub fn check_editorconfig_warnings(cwd: Option<&Path>) {
    let Some(editorconfig_path) = cwd.and_then(find_editorconfig) else {
        return;
    };
    match parse_editorconfig(&editorconfig_path) {
        Ok(settings) => {
            for warning in check_editorconfig_conflicts(&settings) {
                // The warning quotes a value from `.editorconfig`, which the
                // scanned repository controls.
                eprint_line(format_args!("Warning: {}", escape_line_breaks(&warning)));
            }
        }
        Err(e) => eprint_line(format_args!(
            "Warning: ignoring {}: {}",
            safe_path_display(&editorconfig_path),
            escape_line_breaks(&e.to_string())
        )),
    }
}
