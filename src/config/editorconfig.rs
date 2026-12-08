use std::fs;
use std::io;
use std::path::{Path, PathBuf};

const MAX_EDITORCONFIG_SIZE: u64 = 1024 * 1024;

#[derive(Debug, Default)]
pub struct EditorConfigSettings {
    pub trim_trailing_whitespace: Option<bool>,
    pub insert_final_newline: Option<bool>,
    pub end_of_line: Option<String>,
}

pub fn find_editorconfig(start_dir: &Path) -> Option<PathBuf> {
    start_dir
        .ancestors()
        .map(|dir| dir.join(".editorconfig"))
        .find(|path| path.is_file())
}

pub fn parse_editorconfig(path: &Path) -> io::Result<EditorConfigSettings> {
    use std::io::Read;

    let file = fs::File::open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "editorconfig is not a regular file",
        ));
    }
    let mut bytes = Vec::new();
    file.take(MAX_EDITORCONFIG_SIZE + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_EDITORCONFIG_SIZE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "editorconfig exceeds the size limit",
        ));
    }
    let content =
        String::from_utf8(bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    Ok(parse_editorconfig_str(&content))
}

fn parse_editorconfig_str(content: &str) -> EditorConfigSettings {
    let mut settings = EditorConfigSettings::default();
    let mut in_global_section = false;

    for line in content.lines() {
        let line = line.trim();

        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }

        if line.starts_with('[') && line.ends_with(']') {
            in_global_section = line == "[*]";
            continue;
        }

        if !in_global_section {
            continue;
        }

        if let Some((key, value)) = line.split_once('=') {
            let key = key.trim().to_lowercase();
            let value = value.trim().to_lowercase();

            match key.as_str() {
                "trim_trailing_whitespace" => {
                    settings.trim_trailing_whitespace = parse_bool(&value);
                }
                "insert_final_newline" => {
                    settings.insert_final_newline = parse_bool(&value);
                }
                "end_of_line" => {
                    settings.end_of_line = Some(value);
                }
                _ => {}
            }
        }
    }

    settings
}

fn parse_bool(value: &str) -> Option<bool> {
    match value {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

pub fn check_editorconfig_conflicts(settings: &EditorConfigSettings) -> Vec<String> {
    let mut warnings = Vec::new();

    if settings.trim_trailing_whitespace == Some(false) {
        warnings.push(String::from(
            "editorconfig has trim_trailing_whitespace=false, but fini always trims",
        ));
    }

    if settings.insert_final_newline == Some(false) {
        warnings.push(String::from(
            "editorconfig has insert_final_newline=false, but fini always inserts",
        ));
    }

    if let Some(eol) = &settings.end_of_line
        && eol != "lf"
    {
        warnings.push(format!(
            "editorconfig has end_of_line={eol}, but fini normalizes to LF"
        ));
    }

    warnings
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn test_find_editorconfig() {
        let dir = TempDir::new().unwrap();
        let config_path = dir.path().join(".editorconfig");
        fs::write(&config_path, "root = true\n").unwrap();

        let found = find_editorconfig(dir.path());
        assert_eq!(
            found,
            Some(config_path),
            "an .editorconfig in the start directory must be found"
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_dev_zero_symlink_is_skipped_and_not_read() {
        let parent = TempDir::new().unwrap();
        let parent_config = parent.path().join(".editorconfig");
        fs::write(&parent_config, "root = true\n").unwrap();
        let child = parent.path().join("sub");
        fs::create_dir(&child).unwrap();
        let link = child.join(".editorconfig");
        std::os::unix::fs::symlink("/dev/zero", &link).unwrap();

        assert_eq!(
            find_editorconfig(&child),
            Some(parent_config),
            "a /dev/zero symlink must be skipped in favor of the parent's file"
        );
        assert!(
            parse_editorconfig(&link).is_err(),
            "reading a /dev/zero symlink must fail instead of reading unbounded data"
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_dev_zero_symlink_without_parent_config_finds_none_in_tree() {
        let dir = TempDir::new().unwrap();
        let link = dir.path().join(".editorconfig");
        std::os::unix::fs::symlink("/dev/zero", &link).unwrap();

        assert_ne!(
            find_editorconfig(dir.path()),
            Some(link),
            "a /dev/zero symlink must never be returned as the config"
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_symlink_to_regular_file_is_followed() {
        let dir = TempDir::new().unwrap();
        let target = dir.path().join("shared.ini");
        fs::write(&target, "[*]\ninsert_final_newline = true\n").unwrap();
        let link = dir.path().join(".editorconfig");
        std::os::unix::fs::symlink(&target, &link).unwrap();

        assert_eq!(
            find_editorconfig(dir.path()),
            Some(link.clone()),
            "a symlink to a regular file must be found"
        );
        let settings = parse_editorconfig(&link).unwrap();
        assert_eq!(
            settings.insert_final_newline,
            Some(true),
            "settings must be read through the symlink"
        );
    }

    #[test]
    fn test_parse_editorconfig_rejects_oversize_file() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join(".editorconfig");
        fs::write(&path, vec![b'#'; MAX_EDITORCONFIG_SIZE as usize + 1]).unwrap();

        let err = parse_editorconfig(&path).unwrap_err();
        assert_eq!(
            err.kind(),
            io::ErrorKind::InvalidData,
            "a file over the size limit must be rejected as InvalidData"
        );
    }

    #[test]
    fn test_parse_editorconfig_accepts_file_at_limit() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join(".editorconfig");
        fs::write(&path, vec![b'#'; MAX_EDITORCONFIG_SIZE as usize]).unwrap();

        assert!(
            parse_editorconfig(&path).is_ok(),
            "a file exactly at the size limit must be accepted"
        );
    }

    #[test]
    fn test_find_editorconfig_skips_directory() {
        let parent = TempDir::new().unwrap();
        let parent_config = parent.path().join(".editorconfig");
        fs::write(&parent_config, "root = true\n").unwrap();
        let child = parent.path().join("sub");
        fs::create_dir_all(child.join(".editorconfig")).unwrap();

        assert_eq!(
            find_editorconfig(&child),
            Some(parent_config),
            "a directory named .editorconfig must be skipped"
        );
    }

    #[test]
    fn test_find_editorconfig_in_parent() {
        let parent = TempDir::new().unwrap();
        let config_path = parent.path().join(".editorconfig");
        fs::write(&config_path, "root = true\n").unwrap();

        let child = parent.path().join("subdir");
        fs::create_dir(&child).unwrap();

        let found = find_editorconfig(&child);
        assert_eq!(
            found,
            Some(config_path),
            "the search must walk up to the parent directory"
        );
    }

    #[test]
    fn test_parse_editorconfig_global_section() {
        let dir = TempDir::new().unwrap();
        let config_path = dir.path().join(".editorconfig");
        fs::write(
            &config_path,
            r#"
root = true

[*]
trim_trailing_whitespace = true
insert_final_newline = true
end_of_line = lf

[*.md]
trim_trailing_whitespace = false
"#,
        )
        .unwrap();

        let settings = parse_editorconfig(&config_path).unwrap();
        assert_eq!(
            settings.trim_trailing_whitespace,
            Some(true),
            "trim_trailing_whitespace must come from the [*] section, not [*.md]"
        );
        assert_eq!(
            settings.insert_final_newline,
            Some(true),
            "insert_final_newline must come from the [*] section"
        );
        assert_eq!(
            settings.end_of_line,
            Some("lf".to_string()),
            "end_of_line must come from the [*] section"
        );
    }

    #[test]
    fn test_parse_editorconfig_no_global_section() {
        let dir = TempDir::new().unwrap();
        let config_path = dir.path().join(".editorconfig");
        fs::write(
            &config_path,
            r#"
root = true

[*.js]
indent_style = space
"#,
        )
        .unwrap();

        let settings = parse_editorconfig(&config_path).unwrap();
        assert_eq!(
            settings.trim_trailing_whitespace, None,
            "without a [*] section, trim_trailing_whitespace must stay unset"
        );
        assert_eq!(
            settings.insert_final_newline, None,
            "without a [*] section, insert_final_newline must stay unset"
        );
    }

    #[test]
    fn test_parse_editorconfig_unknown_boolean_is_unset() {
        let settings = parse_editorconfig_str(
            "[*]\ntrim_trailing_whitespace = yes\ninsert_final_newline = unset\n",
        );
        assert_eq!(
            settings.trim_trailing_whitespace, None,
            "an unknown boolean value must parse as unset"
        );
        assert_eq!(
            settings.insert_final_newline, None,
            "an unknown boolean value must parse as unset"
        );
        let warnings = check_editorconfig_conflicts(&settings);
        assert!(
            warnings.is_empty(),
            "unknown boolean values must not warn: {warnings:?}"
        );
    }

    #[test]
    fn test_parse_editorconfig_explicit_false_still_warns() {
        let settings = parse_editorconfig_str(
            "[*]\ntrim_trailing_whitespace = FALSE\ninsert_final_newline = false\n",
        );
        assert_eq!(
            settings.trim_trailing_whitespace,
            Some(false),
            "false must parse as an explicit false, case-insensitively"
        );
        assert_eq!(
            settings.insert_final_newline,
            Some(false),
            "false must parse as an explicit false"
        );
        let warnings = check_editorconfig_conflicts(&settings);
        assert_eq!(
            warnings.len(),
            2,
            "explicit false must still warn for both settings: {warnings:?}"
        );
    }

    #[test]
    fn test_check_conflicts_none() {
        let settings = EditorConfigSettings {
            trim_trailing_whitespace: Some(true),
            insert_final_newline: Some(true),
            end_of_line: Some("lf".to_string()),
        };

        let warnings = check_editorconfig_conflicts(&settings);
        assert!(
            warnings.is_empty(),
            "settings that agree with fini must not warn: {warnings:?}"
        );
    }

    #[test]
    fn test_check_conflicts_all() {
        let settings = EditorConfigSettings {
            trim_trailing_whitespace: Some(false),
            insert_final_newline: Some(false),
            end_of_line: Some("crlf".to_string()),
        };

        let warnings = check_editorconfig_conflicts(&settings);
        assert_eq!(
            warnings.len(),
            3,
            "each conflicting setting must warn once: {warnings:?}"
        );
        assert!(
            warnings[0].contains("trim_trailing_whitespace"),
            "first warning must name trim_trailing_whitespace: {warnings:?}"
        );
        assert!(
            warnings[1].contains("insert_final_newline"),
            "second warning must name insert_final_newline: {warnings:?}"
        );
        assert!(
            warnings[2].contains("end_of_line"),
            "third warning must name end_of_line: {warnings:?}"
        );
    }

    #[test]
    fn test_check_conflicts_partial() {
        let settings = EditorConfigSettings {
            trim_trailing_whitespace: None,
            insert_final_newline: Some(false),
            end_of_line: None,
        };

        let warnings = check_editorconfig_conflicts(&settings);
        assert_eq!(
            warnings.len(),
            1,
            "only the one conflicting setting must warn: {warnings:?}"
        );
        assert!(
            warnings[0].contains("insert_final_newline"),
            "the warning must name insert_final_newline: {warnings:?}"
        );
    }
}
