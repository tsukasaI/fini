use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

pub const FINI_TOML_TEMPLATE: &str = r#"# fini.toml - Configuration for fini file normalizer
# https://github.com/tsukasaI/fini
#
# fini normalizes text files by:
# - Ensuring files end with a single newline
# - Converting CRLF/CR line endings to LF
# - Removing trailing whitespace from lines
# - Converting full-width spaces to regular spaces
#
# These behaviors are always enabled. The settings below control
# optional features - uncomment and modify as needed.

# Exclude files matching these patterns (gitignore-style globs).
# CLI --exclude flags override this list.
# exclude = [
#     "vendor/",
#     "node_modules/",
#     "*.min.js",
#     "*.min.css",
# ]

[normalize]
# Maximum consecutive blank lines allowed.
# Set to 0 to remove all blank lines, or comment out for no limit.
# max_blank_lines = 2

# Remove zero-width characters (ZWSP, word joiner, a BOM past the file start).
# Useful for cleaning up text copied from web pages or word processors.
# ZWJ, ZWNJ and directional marks are always kept: emoji sequences and some
# scripts need them.
# Default: true
# remove_zero_width = true

# Remove leading blank lines at the start of files.
# Default: true
# remove_leading_blanks = true

# Remove markdown code block markers (``` fences).
# Enable when extracting code from AI assistant responses.
# Default: false
# fix_code_blocks = false

# Detect TODO comments.
# Default: true
# detect_todos = true

# Detect FIXME comments.
# Default: true
# detect_fixmes = true

# Detect debug code (console.log, print, dbg!, etc.).
# Default: true
# detect_debug = true

# Include console.error/eprintln in debug code detection.
# Default: false
# strict_debug = false

# Detect secret patterns (API keys, tokens, etc.).
# Default: true
# detect_secrets = true

# Detect bidirectional embedding, override and isolate control characters
# (U+202A-U+202E, U+2066-U+2069), which can make text display in a
# different order than it is stored ("Trojan Source").
# Default: true
# detect_bidi = true

# Maximum line length (warn if exceeded). Comment out to disable.
# max_line_length = 120

# Maximum file size in bytes; larger files are skipped like binary files.
# Default: 10485760 (10 MiB)
# max_file_size = 10485760
"#;

pub fn generate_init_file(dir: &Path) -> io::Result<PathBuf> {
    let path = dir.join("fini.toml");

    // Not exists() then fs::write: exists() is false for a dangling symlink, and the write would
    // create the link's target, wherever it points.
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|e| match e.kind() {
            io::ErrorKind::AlreadyExists => {
                io::Error::new(io::ErrorKind::AlreadyExists, "fini.toml already exists")
            }
            _ => e,
        })?;
    file.write_all(FINI_TOML_TEMPLATE.as_bytes())?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::FiniToml;
    use tempfile::TempDir;

    #[test]
    fn test_generate_init_file_creates_file() {
        let dir = TempDir::new().unwrap();

        let result = generate_init_file(dir.path());
        assert!(
            result.is_ok(),
            "init in an empty directory must succeed: {result:?}"
        );

        let path = result.unwrap();
        assert!(
            path.exists(),
            "the returned config path must exist: {path:?}"
        );
        assert_eq!(
            path,
            dir.path().join("fini.toml"),
            "the config must be created as fini.toml in the target directory"
        );

        let content = fs::read_to_string(&path).unwrap();
        assert!(
            content.contains("[normalize]"),
            "the template must have a [normalize] section: {content:?}"
        );
        assert!(
            content.contains("max_blank_lines"),
            "the template must mention max_blank_lines: {content:?}"
        );
    }

    #[test]
    fn test_generate_init_file_fails_if_exists() {
        let dir = TempDir::new().unwrap();
        let config_path = dir.path().join("fini.toml");

        fs::write(&config_path, "existing").unwrap();

        let result = generate_init_file(dir.path());
        assert!(
            result.is_err(),
            "init must refuse to overwrite an existing fini.toml: {result:?}"
        );
        assert_eq!(
            result.unwrap_err().kind(),
            io::ErrorKind::AlreadyExists,
            "an existing fini.toml must be reported as AlreadyExists"
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_generate_init_file_refuses_dangling_symlink() {
        let dir = TempDir::new().unwrap();
        let target = dir.path().join("elsewhere.toml");
        std::os::unix::fs::symlink(&target, dir.path().join("fini.toml")).unwrap();

        let result = generate_init_file(dir.path());

        assert_eq!(
            result.unwrap_err().kind(),
            io::ErrorKind::AlreadyExists,
            "a dangling fini.toml symlink must be reported as AlreadyExists"
        );
        assert!(
            !target.exists(),
            "the template must not be written through the symlink"
        );
    }

    #[test]
    fn test_template_is_valid_toml() {
        let parsed: Result<FiniToml, _> = toml::from_str(FINI_TOML_TEMPLATE);
        assert!(
            parsed.is_ok(),
            "the shipped template must parse as fini.toml: {parsed:?}"
        );
    }

    // issue #82
    #[test]
    fn test_template_fully_uncommented_is_valid_toml() {
        fn is_key_line(trimmed: &str) -> bool {
            let Some(rest) = trimmed.strip_prefix("# ") else {
                return false;
            };
            let Some((key, _)) = rest.split_once(" = ") else {
                return false;
            };
            !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        }

        let mut in_array = false;
        let mut lines: Vec<String> = Vec::new();
        for line in FINI_TOML_TEMPLATE.lines() {
            let trimmed = line.trim_start();
            let key_line = is_key_line(trimmed);
            let is_array_elem_line = in_array && trimmed.strip_prefix("# ").is_some();

            if key_line || is_array_elem_line {
                let uncommented_line = line.replacen("# ", "", 1);
                if key_line && uncommented_line.trim_end().ends_with('[') {
                    in_array = true;
                } else if in_array && uncommented_line.trim_end().ends_with(']') {
                    in_array = false;
                }
                lines.push(uncommented_line);
            } else {
                lines.push(line.to_string());
            }
        }
        let uncommented = lines.join("\n");

        let parsed: Result<FiniToml, _> = toml::from_str(&uncommented);
        let config = parsed.unwrap_or_else(|err| {
            panic!("uncommented template failed to parse: {err:?}\n---\n{uncommented}")
        });

        // Assert every field actually landed, so a key silently missed by the
        // uncomment logic above (or dropped from the template) fails loudly
        // instead of passing on an incompletely-uncommented template.
        assert_eq!(
            config.exclude.as_deref().map(<[String]>::len),
            Some(4),
            "the template must list 4 exclude patterns"
        );
        assert_eq!(
            config.normalize.max_blank_lines,
            Some(2),
            "the uncommented template must set max_blank_lines = 2"
        );
        assert_eq!(
            config.normalize.remove_zero_width,
            Some(true),
            "the uncommented template must set remove_zero_width = true"
        );
        assert_eq!(
            config.normalize.remove_leading_blanks,
            Some(true),
            "the uncommented template must set remove_leading_blanks = true"
        );
        assert_eq!(
            config.normalize.fix_code_blocks,
            Some(false),
            "the uncommented template must set fix_code_blocks = false"
        );
        assert_eq!(
            config.normalize.detect_todos,
            Some(true),
            "the uncommented template must set detect_todos = true"
        );
        assert_eq!(
            config.normalize.detect_fixmes,
            Some(true),
            "the uncommented template must set detect_fixmes = true"
        );
        assert_eq!(
            config.normalize.detect_debug,
            Some(true),
            "the uncommented template must set detect_debug = true"
        );
        assert_eq!(
            config.normalize.strict_debug,
            Some(false),
            "the uncommented template must set strict_debug = false"
        );
        assert_eq!(
            config.normalize.detect_secrets,
            Some(true),
            "the uncommented template must set detect_secrets = true"
        );
        assert_eq!(
            config.normalize.detect_bidi,
            Some(true),
            "the uncommented template must set detect_bidi = true"
        );
        assert_eq!(
            config.normalize.max_line_length,
            Some(120),
            "the uncommented template must set max_line_length = 120"
        );
        assert_eq!(
            config.normalize.max_file_size,
            Some(10_485_760),
            "the uncommented template must set max_file_size = 10485760"
        );
    }
}
