use std::path::Path;

use crate::normalize::{NormalizeConfig, DEFAULT_MAX_FILE_SIZE};
use crate::output::{escape_line_breaks, safe_path_display};

use super::editorconfig::{check_editorconfig_conflicts, find_editorconfig, parse_editorconfig};
use super::file::{find_config_file, load_config};
use super::fini_toml::FiniToml;
use super::merge::CliNormalizeOptions;

// A repo-local fini.toml can disable secret detection for the repo being scanned (issue #45):
// allowed, but warned even under --quiet.
pub fn warn_config_downgrades(normalize: &NormalizeConfig, cli: &CliNormalizeOptions) {
    if !normalize.detect_secrets && cli.no_detect_secrets.is_none() {
        eprintln!("Warning: config file disables secret detection (detect_secrets = false)");
    }
    if !normalize.detect_bidi && cli.no_detect_bidi.is_none() {
        eprintln!(
            "Warning: config file disables bidirectional control detection (detect_bidi = false)"
        );
    }
    if cli.max_file_size.is_none() && normalize.max_file_size < DEFAULT_MAX_FILE_SIZE {
        eprintln!(
            "Warning: config file lowers max_file_size to {} bytes; larger input is not checked",
            normalize.max_file_size
        );
    }
}

pub fn load_configuration(
    explicit_path: Option<&Path>,
    quiet: bool,
) -> Result<Option<FiniToml>, String> {
    let p = match explicit_path {
        Some(explicit) => explicit.to_path_buf(),
        None => {
            let Some(discovery) = std::env::current_dir().ok().map(|d| find_config_file(&d)) else {
                return Ok(None);
            };
            // Only discovered paths are skipped, not --config, which the user chose. Warned even
            // under --quiet, like the config warnings in main().
            for skipped in &discovery.skipped {
                eprintln!(
                    "Warning: ignoring {}: not a regular file (a symlink?); pass it with --config to use it",
                    safe_path_display(skipped)
                );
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
                eprintln!("Using config: {}", safe_path_display(&p));
            }
            Ok(Some(config))
        }
        Err(e) => Err(format!("{}: {e}", safe_path_display(&p))),
    }
}

pub fn check_editorconfig_warnings() {
    if let Some(editorconfig_path) = std::env::current_dir()
        .ok()
        .and_then(|d| find_editorconfig(&d))
    {
        if let Ok(settings) = parse_editorconfig(&editorconfig_path) {
            for warning in check_editorconfig_conflicts(&settings) {
                // The warning quotes a value from `.editorconfig`, which the
                // scanned repository controls.
                eprintln!("Warning: {}", escape_line_breaks(&warning));
            }
        }
    }
}
