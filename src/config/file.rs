use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::bounded_read::read_bounded;
use super::fini_toml::FiniToml;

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

// Must agree with the walk in `find_config_file`, which stops at any existing `.git` entry (a
// directory, even empty, or a worktree/submodule file). Not walker::tracked::has_real_git_repo:
// that requires `.git/HEAD` or a `.git` file, so an empty `.git` directory, where discovery must
// stop, would not count.
fn has_git_marker(start_dir: &Path) -> bool {
    start_dir.ancestors().any(|dir| dir.join(".git").exists())
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct ConfigDiscovery {
    /// The nearest `fini.toml` that is a regular file.
    pub found: Option<PathBuf>,
    /// Nearer `fini.toml` entries that exist but are not regular files, closest first.
    pub skipped: Vec<PathBuf>,
    /// Nearer `fini.toml` paths that could not be inspected for a reason other than not existing
    /// (permission denied, I/O error), closest first.
    pub unreadable: Vec<(PathBuf, io::ErrorKind)>,
}

/// Outside a git repo only `start_dir` itself is checked: nothing would bound the upward walk
/// (issue #86). A non-regular entry (symlink, dangling symlink, directory, FIFO) is recorded and
/// the walk continues, so a `pkg/fini.toml -> ../fini.toml` does not hide the root config. Not
/// followed: a discovered path comes from the scanned repository, and its symlink can point at
/// any file outside the tree.
#[must_use]
pub fn find_config_file(start_dir: &Path) -> ConfigDiscovery {
    let bounded = has_git_marker(start_dir);
    let mut skipped = Vec::new();
    let mut unreadable = Vec::new();
    for dir in start_dir.ancestors() {
        let path = dir.join("fini.toml");
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_file() => {
                return ConfigDiscovery {
                    found: Some(path),
                    skipped,
                    unreadable,
                };
            }
            Ok(_) => skipped.push(path),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => unreadable.push((path, e.kind())),
        }
        if !bounded || dir.join(".git").exists() {
            break;
        }
    }
    ConfigDiscovery {
        found: None,
        skipped,
        unreadable,
    }
}

pub fn load_config(path: &Path) -> Result<FiniToml, ConfigError> {
    let content = read_bounded(fs::File::open(path)?)?;
    let config: FiniToml = toml::from_str(&content)?;
    Ok(config)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::bounded_read::MAX_CONFIG_SIZE;
    use tempfile::TempDir;

    #[test]
    fn test_find_config_in_current_dir() {
        let dir = TempDir::new().unwrap();
        let config_path = dir.path().join("fini.toml");
        fs::write(&config_path, "[normalize]\n").unwrap();

        let found = find_config_file(dir.path());
        assert_eq!(
            found.found,
            Some(config_path),
            "a fini.toml in the start directory must be found"
        );
        assert!(
            found.skipped.is_empty(),
            "a regular file must not be reported as skipped: {:?}",
            found.skipped
        );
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
        assert_eq!(
            found.found,
            Some(config_path),
            "the search must walk up to the parent within the git root"
        );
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

        assert_eq!(
            find_config_file(&child),
            ConfigDiscovery::default(),
            "a fini.toml above the start directory without a git root must not be found"
        );
        assert_eq!(
            find_config_file(&parent),
            ConfigDiscovery::default(),
            "starting at parent, a fini.toml one level up without a git root must not be found"
        );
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

        assert_eq!(
            find_config_file(&child),
            ConfigDiscovery::default(),
            "a symlinked fini.toml above the start directory must neither be found nor reported"
        );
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
        assert_eq!(
            found.found,
            Some(root_config),
            "the search must pass the symlink and find the regular file in the parent"
        );
        assert_eq!(
            found.skipped,
            vec![link],
            "the skipped symlink must be reported"
        );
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
        assert_eq!(
            found.found, None,
            "neither a directory nor a dangling symlink is a config file"
        );
        assert_eq!(
            found.skipped,
            vec![directory, dangling],
            "both unusable candidates must be reported, nearest first"
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_find_config_reports_unreadable_candidate() {
        use std::os::unix::fs::PermissionsExt;

        struct RestoreMode<'a>(&'a Path);
        impl Drop for RestoreMode<'_> {
            fn drop(&mut self) {
                // best effort: panicking in Drop during unwind would abort
                let _ = fs::set_permissions(self.0, fs::Permissions::from_mode(0o755));
            }
        }

        let root = TempDir::new().unwrap();
        let blocked = root.path().join("blocked");
        fs::create_dir(&blocked).unwrap();
        let _restore = RestoreMode(&blocked);
        fs::set_permissions(&blocked, fs::Permissions::from_mode(0o000)).unwrap();

        // Probe the real effect of mode 000: root can still look inside, leaving nothing to
        // report. Outside CI skip; under CI fall through and fail so a permissive runner cannot
        // silently drop this check.
        if fs::symlink_metadata(blocked.join("fini.toml"))
            .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
            && std::env::var_os("CI").is_none()
        {
            eprintln!(
                "skipping test_find_config_reports_unreadable_candidate: a mode-000 directory \
                 is still searchable (running as root?); set CI to run it anyway"
            );
            return;
        }

        let found = find_config_file(&blocked);
        assert_eq!(found.found, None, "an uninspectable path is not a config");
        assert_eq!(
            found.unreadable,
            vec![(blocked.join("fini.toml"), io::ErrorKind::PermissionDenied)],
            "a permission error must be reported, not treated as an absent config"
        );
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
        assert_eq!(
            found.skipped,
            vec![link],
            "the symlink in the start directory must be reported"
        );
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
        assert_eq!(
            found.found,
            Some(child_config),
            "the closer fini.toml must win over the parent's"
        );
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
        assert_eq!(
            config.normalize.max_blank_lines,
            Some(2),
            "max_blank_lines must be read from the file"
        );
        assert_eq!(
            config.normalize.remove_zero_width,
            Some(false),
            "remove_zero_width must be read from the file"
        );
        assert_eq!(
            config.normalize.remove_leading_blanks,
            Some(true),
            "remove_leading_blanks must be read from the file"
        );
        assert_eq!(
            config.normalize.fix_code_blocks,
            Some(true),
            "fix_code_blocks must be read from the file"
        );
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
        assert_eq!(
            config.normalize.max_blank_lines, None,
            "an absent max_blank_lines must stay unset"
        );
        assert_eq!(
            config.normalize.remove_zero_width, None,
            "an absent remove_zero_width must stay unset"
        );
        assert_eq!(
            config.normalize.remove_leading_blanks, None,
            "an absent remove_leading_blanks must stay unset"
        );
        assert_eq!(
            config.normalize.fix_code_blocks,
            Some(true),
            "the one key present must be read"
        );
    }

    #[test]
    fn test_load_config_empty() {
        let dir = TempDir::new().unwrap();
        let config_path = dir.path().join("fini.toml");
        fs::write(&config_path, "").unwrap();

        let config = load_config(&config_path).unwrap();
        assert_eq!(
            config.normalize.max_blank_lines, None,
            "an empty file must leave max_blank_lines unset"
        );
        assert_eq!(
            config.normalize.fix_code_blocks, None,
            "an empty file must leave fix_code_blocks unset"
        );
    }

    #[test]
    fn test_load_config_invalid_toml() {
        let dir = TempDir::new().unwrap();
        let config_path = dir.path().join("fini.toml");
        fs::write(&config_path, "invalid toml {{{\n").unwrap();

        let result = load_config(&config_path);
        assert!(
            matches!(result, Err(ConfigError::Parse(_))),
            "malformed TOML must be a parse error: {result:?}"
        );
    }

    #[test]
    fn test_load_config_rejects_file_over_the_size_limit() {
        let dir = TempDir::new().unwrap();
        let config_path = dir.path().join("fini.toml");
        fs::write(&config_path, "#".repeat(MAX_CONFIG_SIZE as usize + 1)).unwrap();

        let result = load_config(&config_path);
        assert!(
            matches!(&result, Err(ConfigError::Io(e)) if e.kind() == io::ErrorKind::InvalidData),
            "a config one byte over the limit must be an InvalidData I/O error: {result:?}"
        );
    }

    #[test]
    fn test_load_config_accepts_file_at_the_size_limit() {
        let dir = TempDir::new().unwrap();
        let config_path = dir.path().join("fini.toml");
        fs::write(&config_path, "#".repeat(MAX_CONFIG_SIZE as usize)).unwrap();

        let result = load_config(&config_path);
        assert!(
            result.is_ok(),
            "a config exactly at the limit must load: {result:?}"
        );
    }

    #[test]
    fn test_load_config_rejects_unknown_top_level_key() {
        let dir = TempDir::new().unwrap();
        let config_path = dir.path().join("fini.toml");
        fs::write(&config_path, "not_a_real_key = true\n").unwrap();

        let result = load_config(&config_path);
        assert!(
            matches!(result, Err(ConfigError::Parse(_))),
            "an unknown top-level key must be a parse error: {result:?}"
        );
    }

    #[test]
    fn test_load_config_rejects_unknown_normalize_key() {
        let dir = TempDir::new().unwrap();
        let config_path = dir.path().join("fini.toml");
        fs::write(&config_path, "[normalize]\nmax_blank_line = 2\n").unwrap();

        let result = load_config(&config_path);
        assert!(
            matches!(result, Err(ConfigError::Parse(_))),
            "an unknown [normalize] key must be a parse error: {result:?}"
        );
    }
}
