use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::toml_schema::FiniToml;

#[derive(Debug)]
pub enum ConfigError {
    Io(io::Error),
    Parse(toml::de::Error),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConfigError::Io(e) => write!(f, "failed to read config file: {e}"),
            ConfigError::Parse(e) => write!(f, "failed to parse config file: {e}"),
        }
    }
}

impl std::error::Error for ConfigError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ConfigError::Io(e) => Some(e),
            ConfigError::Parse(e) => Some(e),
        }
    }
}

impl From<io::Error> for ConfigError {
    fn from(e: io::Error) -> Self {
        ConfigError::Io(e)
    }
}

impl From<toml::de::Error> for ConfigError {
    fn from(e: toml::de::Error) -> Self {
        ConfigError::Parse(e)
    }
}

/// With `stop_at_git_root`, outside a git repo only `start_dir` itself is checked: nothing would
/// bound the upward walk (issue #86).
pub fn find_file_upward(
    start_dir: &Path,
    filename: &str,
    stop_at_git_root: bool,
) -> Option<PathBuf> {
    if stop_at_git_root && !has_git_marker(start_dir) {
        let file_path = start_dir.join(filename);
        return file_path.exists().then_some(file_path);
    }

    for dir in start_dir.ancestors() {
        let file_path = dir.join(filename);
        if file_path.exists() {
            return Some(file_path);
        }

        if stop_at_git_root && dir.join(".git").exists() {
            return None;
        }
    }
    None
}

// Must agree with the walk above, which stops at any existing `.git` entry (a directory, even
// empty, or a worktree/submodule file). Not walker::has_real_git_repo: that requires `.git/HEAD`
// or a `.git` file, so an empty `.git` directory, where discovery must stop, would not count.
fn has_git_marker(start_dir: &Path) -> bool {
    start_dir.ancestors().any(|dir| dir.join(".git").exists())
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct ConfigDiscovery {
    /// The nearest `fini.toml` that is a regular file.
    pub found: Option<PathBuf>,
    /// Nearer `fini.toml` entries that exist but are not regular files, closest first.
    pub skipped: Vec<PathBuf>,
}

/// Same bounds as `find_file_upward(.., true)`, but not built on it: that one stops at the first
/// entry that exists, and `.editorconfig` discovery must keep that. Here a non-regular entry
/// (symlink, dangling symlink, directory, FIFO) is recorded and the walk continues, so a
/// `pkg/fini.toml -> ../fini.toml` does not hide the root config. Not followed: a discovered path
/// comes from the scanned repository, and its symlink can point at any file outside the tree.
pub fn find_config_file(start_dir: &Path) -> ConfigDiscovery {
    let bounded = has_git_marker(start_dir);
    let mut skipped = Vec::new();
    for dir in start_dir.ancestors() {
        let path = dir.join("fini.toml");
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_file() => {
                return ConfigDiscovery {
                    found: Some(path),
                    skipped,
                };
            }
            Ok(_) => skipped.push(path),
            Err(_) => {}
        }
        if !bounded || dir.join(".git").exists() {
            break;
        }
    }
    ConfigDiscovery {
        found: None,
        skipped,
    }
}

pub fn load_config(path: &Path) -> Result<FiniToml, ConfigError> {
    let content = fs::read_to_string(path)?;
    let config: FiniToml = toml::from_str(&content)?;
    Ok(config)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    #[test]
    fn test_find_config_in_current_dir() {
        let dir = TempDir::new().unwrap();
        let config_path = dir.path().join("fini.toml");
        fs::write(&config_path, "[normalize]\n").unwrap();

        let found = find_config_file(dir.path());
        assert_eq!(found.found, Some(config_path));
        assert!(found.skipped.is_empty());
    }

    #[test]
    fn test_find_config_in_parent_dir() {
        let parent = TempDir::new().unwrap();
        fs::create_dir(parent.path().join(".git")).unwrap();
        let config_path = parent.path().join("fini.toml");
        fs::write(&config_path, "[normalize]\n").unwrap();

        let child = parent.path().join("subdir");
        fs::create_dir(&child).unwrap();

        let found = find_config_file(&child);
        assert_eq!(found.found, Some(config_path));
    }

    #[test]
    fn test_find_config_stops_at_git_root() {
        let above_repo = TempDir::new().unwrap();
        fs::write(above_repo.path().join("fini.toml"), "[normalize]\n").unwrap();
        let repo = above_repo.path().join("repo");
        fs::create_dir_all(repo.join(".git")).unwrap();
        let subdir = repo.join("subdir");
        fs::create_dir(&subdir).unwrap();

        let found = find_config_file(&subdir);
        assert_eq!(
            found,
            ConfigDiscovery::default(),
            "a fini.toml above the git root belongs to something else"
        );
    }

    #[test]
    fn test_issue_86() {
        let grandparent = TempDir::new().unwrap();
        assert!(
            !has_git_marker(grandparent.path()),
            "TMPDIR is inside a git repo; this test cannot run here"
        );
        let unrelated_config = grandparent.path().join("fini.toml");
        fs::write(&unrelated_config, "[normalize]\n").unwrap();

        let parent = grandparent.path().join("parent");
        fs::create_dir(&parent).unwrap();
        let child = parent.join("child");
        fs::create_dir(&child).unwrap();

        assert_eq!(find_config_file(&child), ConfigDiscovery::default());
        assert_eq!(find_config_file(&parent), ConfigDiscovery::default());
    }

    #[cfg(unix)]
    #[test]
    fn test_issue_86_symlink_above_start_dir_is_not_reported() {
        let grandparent = TempDir::new().unwrap();
        assert!(
            !has_git_marker(grandparent.path()),
            "TMPDIR is inside a git repo; this test cannot run here"
        );
        let real = grandparent.path().join("real.toml");
        fs::write(&real, "[normalize]\n").unwrap();
        std::os::unix::fs::symlink(&real, grandparent.path().join("fini.toml")).unwrap();
        let child = grandparent.path().join("child");
        fs::create_dir(&child).unwrap();

        assert_eq!(find_config_file(&child), ConfigDiscovery::default());
    }

    #[cfg(unix)]
    #[test]
    fn test_find_config_skips_symlink_and_finds_parent_regular_file() {
        let root = TempDir::new().unwrap();
        fs::create_dir(root.path().join(".git")).unwrap();
        let root_config = root.path().join("fini.toml");
        fs::write(&root_config, "[normalize]\n").unwrap();
        let pkg = root.path().join("pkg");
        fs::create_dir(&pkg).unwrap();
        let link = pkg.join("fini.toml");
        std::os::unix::fs::symlink("../fini.toml", &link).unwrap();

        let found = find_config_file(&pkg);
        assert_eq!(found.found, Some(root_config));
        assert_eq!(found.skipped, vec![link]);
    }

    #[cfg(unix)]
    #[test]
    fn test_find_config_reports_dangling_symlink_and_directory_as_skipped() {
        let root = TempDir::new().unwrap();
        fs::create_dir(root.path().join(".git")).unwrap();
        let pkg = root.path().join("pkg");
        fs::create_dir(&pkg).unwrap();
        let dangling = pkg.join("fini.toml");
        std::os::unix::fs::symlink(root.path().join("missing"), &dangling).unwrap();
        let sub = pkg.join("sub");
        fs::create_dir(&sub).unwrap();
        let directory = sub.join("fini.toml");
        fs::create_dir(&directory).unwrap();

        let found = find_config_file(&sub);
        assert_eq!(found.found, None);
        assert_eq!(found.skipped, vec![directory, dangling]);
    }

    #[cfg(unix)]
    #[test]
    fn test_find_config_outside_git_checks_only_start_dir() {
        let grandparent = TempDir::new().unwrap();
        assert!(
            !has_git_marker(grandparent.path()),
            "TMPDIR is inside a git repo; this test cannot run here"
        );
        let real = grandparent.path().join("real.toml");
        fs::write(&real, "[normalize]\n").unwrap();
        let child = grandparent.path().join("child");
        fs::create_dir(&child).unwrap();
        let link = child.join("fini.toml");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        fs::write(grandparent.path().join("fini.toml"), "[normalize]\n").unwrap();

        let found = find_config_file(&child);
        assert_eq!(found.found, None, "the parent is out of bounds");
        assert_eq!(found.skipped, vec![link]);
    }

    #[test]
    fn test_find_config_prefers_closer() {
        let parent = TempDir::new().unwrap();
        // Without a git marker the search never leaves `start_dir`, so the
        // parent config would be unreachable and closer-first would go untested.
        fs::create_dir(parent.path().join(".git")).unwrap();
        let parent_config = parent.path().join("fini.toml");
        fs::write(&parent_config, "[normalize]\nfix_code_blocks = false\n").unwrap();

        let child = parent.path().join("subdir");
        fs::create_dir(&child).unwrap();
        let child_config = child.join("fini.toml");
        fs::write(&child_config, "[normalize]\nfix_code_blocks = true\n").unwrap();

        let found = find_config_file(&child);
        assert_eq!(found.found, Some(child_config));
    }

    #[test]
    fn test_load_config_full() {
        let dir = TempDir::new().unwrap();
        let config_path = dir.path().join("fini.toml");
        fs::write(
            &config_path,
            r#"
[normalize]
max_blank_lines = 2
remove_zero_width = false
remove_leading_blanks = true
fix_code_blocks = true
"#,
        )
        .unwrap();

        let config = load_config(&config_path).unwrap();
        assert_eq!(config.normalize.max_blank_lines, Some(2));
        assert_eq!(config.normalize.remove_zero_width, Some(false));
        assert_eq!(config.normalize.remove_leading_blanks, Some(true));
        assert_eq!(config.normalize.fix_code_blocks, Some(true));
    }

    #[test]
    fn test_load_config_partial() {
        let dir = TempDir::new().unwrap();
        let config_path = dir.path().join("fini.toml");
        fs::write(
            &config_path,
            r#"
[normalize]
fix_code_blocks = true
"#,
        )
        .unwrap();

        let config = load_config(&config_path).unwrap();
        assert_eq!(config.normalize.max_blank_lines, None);
        assert_eq!(config.normalize.remove_zero_width, None);
        assert_eq!(config.normalize.remove_leading_blanks, None);
        assert_eq!(config.normalize.fix_code_blocks, Some(true));
    }

    #[test]
    fn test_load_config_empty() {
        let dir = TempDir::new().unwrap();
        let config_path = dir.path().join("fini.toml");
        fs::write(&config_path, "").unwrap();

        let config = load_config(&config_path).unwrap();
        assert_eq!(config.normalize.max_blank_lines, None);
        assert_eq!(config.normalize.fix_code_blocks, None);
    }

    #[test]
    fn test_load_config_invalid_toml() {
        let dir = TempDir::new().unwrap();
        let config_path = dir.path().join("fini.toml");
        fs::write(&config_path, "invalid toml {{{\n").unwrap();

        let result = load_config(&config_path);
        assert!(matches!(result, Err(ConfigError::Parse(_))));
    }

    #[test]
    fn test_load_config_rejects_unknown_top_level_key() {
        let dir = TempDir::new().unwrap();
        let config_path = dir.path().join("fini.toml");
        fs::write(&config_path, "not_a_real_key = true\n").unwrap();

        let result = load_config(&config_path);
        assert!(matches!(result, Err(ConfigError::Parse(_))));
    }

    #[test]
    fn test_load_config_rejects_unknown_normalize_key() {
        let dir = TempDir::new().unwrap();
        let config_path = dir.path().join("fini.toml");
        fs::write(&config_path, "[normalize]\nmax_blank_line = 2\n").unwrap();

        let result = load_config(&config_path);
        assert!(matches!(result, Err(ConfigError::Parse(_))));
    }
}
