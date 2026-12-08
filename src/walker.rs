use ignore::WalkBuilder;
use ignore::overrides::{Override, OverrideBuilder};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

pub struct Walked {
    pub entries: Vec<io::Result<PathBuf>>,
    pub excluded_arguments: Vec<PathBuf>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Hidden {
    Skip,
    Include,
}

impl From<bool> for Hidden {
    fn from(include_hidden: bool) -> Self {
        if include_hidden {
            Hidden::Include
        } else {
            Hidden::Skip
        }
    }
}

// Exclude patterns are matched relative to the cwd for every argument inside it; an argument
// outside it anchors them at itself (a file argument, at its directory).
//
// Err for a fatal configuration error (an invalid exclude pattern) so callers fail closed
// instead of walking with no excludes. Per-entry errors (permission denied on a subdirectory)
// come back as Err elements, not an aborted walk.
pub fn walk_paths(
    paths: &[String],
    exclude_patterns: &[String],
    hidden: Hidden,
) -> io::Result<Walked> {
    let canonical_cwd = std::env::current_dir().and_then(fs::canonicalize).ok();
    walk_paths_from(canonical_cwd.as_deref(), paths, exclude_patterns, hidden)
}

fn walk_paths_from(
    canonical_cwd: Option<&Path>,
    paths: &[String],
    exclude_patterns: &[String],
    hidden: Hidden,
) -> io::Result<Walked> {
    let mut all_files: Vec<io::Result<PathBuf>> = vec![];
    let mut excluded_arguments: Vec<PathBuf> = vec![];
    let mut seen_excluded: HashSet<PathBuf> = HashSet::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut canonical_parent_cache = CanonicalParentCache::default();

    let user_patterns: Vec<&str> = exclude_patterns.iter().map(String::as_str).collect();
    let argument_excludes = build_excludes(&user_patterns)?;
    let mut walk_patterns = user_patterns;
    if hidden == Hidden::Include {
        // No trailing slash: a worktree or submodule checkout has
        // ".git" as a *file* (containing "gitdir: ..."), not a
        // directory, and a directory-only pattern wouldn't match it.
        walk_patterns.push(".git");
    }
    let walk_excludes = build_excludes(&walk_patterns)?;

    for path in paths {
        if is_symlinked_dir_root(path) {
            all_files.push(Err(io::Error::other(format!(
                "{path}: refusing to walk a symlinked directory root (pass its target directly if that's intended)"
            ))));
            continue;
        }

        let root = Path::new(path);
        let anchored_root = canonical_cwd
            .and_then(|cwd| cwd_relative(root, cwd, &mut canonical_parent_cache))
            .unwrap_or_default();
        if is_excluded_argument(root, &anchored_root, argument_excludes.as_ref()) {
            // Not keyed on the typed text: `vendor`, `./vendor` and `vendor/`
            // are one argument given three times, as for files (issue #81).
            let location = canonical_location(root, &mut canonical_parent_cache)
                .unwrap_or_else(|| root.to_path_buf());
            if seen_excluded.insert(location) {
                excluded_arguments.push(root.to_path_buf());
            }
            continue;
        }
        let excludes = AnchoredExcludes {
            matcher: walk_excludes.clone(),
            typed_root: root.to_path_buf(),
            anchored_root,
        };

        let mut builder = WalkBuilder::new(path);
        builder
            // --hidden does not override git_ignore/git_global/git_exclude: a user's own or
            // global ignore (often listing ".env") still hides a file. Deliberate (#101).
            .hidden(hidden == Hidden::Skip)
            // Only effective inside a git repository (require_git defaults to true): a git
            // archive export or tarball ignores its .gitignore files. Deliberate (#86, #105).
            .git_ignore(true)
            .git_global(true)
            .git_exclude(true);

        if excludes.matcher.is_some() {
            // Not `builder.overrides`: `ignore` matches an override against
            // the entry path as typed, which is only relative to the cwd for
            // some spellings of the argument.
            let filter = excludes.clone();
            builder.filter_entry(move |entry| {
                let is_dir = entry.file_type().is_some_and(|ft| ft.is_dir());
                !filter.matches(entry.path(), is_dir)
            });
        }

        collect_walk_entries(
            &builder,
            &excludes,
            &mut seen,
            &mut canonical_parent_cache,
            &mut all_files,
        );

        // Known gap: a .ignore file (as opposed to .gitignore) is not consulted, so a tracked
        // file it excludes is still rescued.
        if root.is_dir() {
            let rescued = rescue_tracked_files(
                root,
                hidden,
                &excludes,
                &mut seen,
                &mut canonical_parent_cache,
            );
            all_files.extend(rescued.into_iter().map(Ok));
        }
    }

    Ok(Walked {
        entries: all_files,
        excluded_arguments,
    })
}

// WalkBuilder follows a symlinked directory root before any per-entry policy, so its
// target (possibly outside the tree) would be walked and rewritten (#91). Probe the
// Components-normalized path: a trailing "/" or "/." makes lstat resolve through the
// link. Only a root that names the link directly is guarded; "link/sub" is not.
fn is_symlinked_dir_root(path: &str) -> bool {
    let probe = Path::new(path).components().as_path();
    fs::symlink_metadata(probe).is_ok_and(|m| m.is_symlink())
        && fs::metadata(probe).is_ok_and(|m| m.is_dir())
}

fn collect_walk_entries(
    builder: &WalkBuilder,
    excludes: &AnchoredExcludes,
    seen: &mut HashSet<PathBuf>,
    canonical_parent_cache: &mut CanonicalParentCache,
    all_files: &mut Vec<io::Result<PathBuf>>,
) {
    for entry in builder.build() {
        match entry {
            Ok(entry) => {
                // Symlinks too: process_file reports each as skipped; filtering them out
                // here would leave no trace.
                let file_type = entry.file_type();
                let is_file_or_symlink =
                    file_type.is_some_and(|ft| ft.is_file() || ft.is_symlink());
                // A link to a directory is not a directory entry, so a
                // directory-only pattern (`vendor/`) did not filter it
                // above. An excluded path must not be reported as
                // "skipped, not inspected".
                let is_excluded_dir_link = file_type.is_some_and(|ft| ft.is_symlink())
                    && excludes.matches(entry.path(), true)
                    && fs::metadata(entry.path()).is_ok_and(|m| m.is_dir());
                if is_file_or_symlink && !is_excluded_dir_link {
                    let entry_path = entry.into_path();
                    if seen.insert(dedup_key(&entry_path, canonical_parent_cache)) {
                        all_files.push(Ok(entry_path));
                    }
                }
            }
            Err(e) => {
                all_files.push(Err(io::Error::other(e)));
            }
        }
    }
}

fn build_excludes(patterns: &[&str]) -> io::Result<Option<Override>> {
    if patterns.is_empty() {
        return Ok(None);
    }
    // "." disables `ignore`'s root-prefix stripping, so a pattern applies to
    // exactly the anchor-relative path `AnchoredExcludes` and
    // `is_excluded_argument` hand over.
    let mut overrides = OverrideBuilder::new(".");
    for pattern in patterns {
        // OverrideBuilder uses inverted ! semantics:
        // !pattern = exclude, pattern = whitelist
        overrides
            .add(&format!("!{pattern}"))
            .map_err(|e| io::Error::other(format!("invalid exclude pattern '{pattern}': {e}")))?;
    }
    overrides
        .build()
        .map(Some)
        .map_err(|e| io::Error::other(format!("failed to build exclude patterns: {e}")))
}

// Not a lexical strip_prefix on the typed path: /tmp/x vs /private/tmp/x, a symlinked checkout
// and vendor/../src name places the text doesn't show, and matching the text let a directory
// above the project exclude a file (#273). The final component stays unresolved (dedup_key): a
// symlink is matched where it sits, not where it points.
fn cwd_relative(
    argument: &Path,
    canonical_cwd: &Path,
    canonical_parent_cache: &mut CanonicalParentCache,
) -> Option<PathBuf> {
    canonical_location(argument, canonical_parent_cache)?
        .strip_prefix(canonical_cwd)
        .ok()
        .map(Path::to_path_buf)
        .or_else(|| typed_below_cwd(argument, canonical_cwd))
}

fn canonical_location(
    argument: &Path,
    canonical_parent_cache: &mut CanonicalParentCache,
) -> Option<PathBuf> {
    if argument.file_name().is_some() {
        Some(dedup_key(argument, canonical_parent_cache))
    } else {
        // Not `dedup_key`: for `.`, `..` or `src/..` it has no final
        // component to keep and would return the parent it resolved.
        fs::canonicalize(argument).ok()
    }
}

// Fallback for a path through a symlinked directory that leads out of the cwd (data ->
// /mnt/data, data/x.csv): a walk never descends the link, so an exclude on the typed path
// (data/) is all that keeps the file from being rewritten. No `..` is allowed, so no directory
// above the cwd can match (#273).
fn typed_below_cwd(argument: &Path, canonical_cwd: &Path) -> Option<PathBuf> {
    let relative = if argument.is_absolute() {
        argument.strip_prefix(canonical_cwd).ok()?
    } else {
        argument
    };
    let mut below_cwd = PathBuf::new();
    for component in relative.components() {
        match component {
            Component::Normal(name) => below_cwd.push(name),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(below_cwd)
}

// The walk can't answer this: ignore yields a root argument without consulting any filter, so a
// file passed by name (pre-commit, editor hook) would bypass --exclude (#264).
fn is_excluded_argument(
    argument: &Path,
    anchored_root: &Path,
    excludes: Option<&Override>,
) -> bool {
    let Some(excludes) = excludes else {
        return false;
    };
    // Not skipped when missing: a path that doesn't exist must still reach
    // the walk and be reported as an error, excluded pattern or not.
    let Ok(metadata) = fs::metadata(argument) else {
        return false;
    };
    let mut is_dir = metadata.is_dir();
    if anchored_root.as_os_str().is_empty() {
        // The cwd itself, or an argument outside it. Not its directories
        // (#273): nothing above it is part of the scan. A file is matched by
        // its name, as a walk of its directory would match it, so `*.snap`
        // applies and `vendor/` cannot.
        return !is_dir
            && argument
                .file_name()
                .is_some_and(|name| excludes.matched(Path::new(name), false).is_ignore());
    }
    for path in anchored_root.ancestors() {
        if path.as_os_str().is_empty() {
            break;
        }
        if excludes.matched(path, is_dir).is_ignore() {
            return true;
        }
        is_dir = true;
    }
    false
}

#[derive(Clone)]
struct AnchoredExcludes {
    matcher: Option<Override>,
    typed_root: PathBuf,
    // Empty for an argument outside the cwd: patterns then anchor at the argument itself.
    anchored_root: PathBuf,
}

impl AnchoredExcludes {
    // The argument itself is is_excluded_argument's to judge.
    fn matches(&self, entry: &Path, is_dir: bool) -> bool {
        let Some(matcher) = &self.matcher else {
            return false;
        };
        let Ok(below_root) = entry.strip_prefix(&self.typed_root) else {
            return false;
        };
        if below_root.as_os_str().is_empty() {
            return false;
        }
        matcher
            .matched(self.anchored_root.join(below_root), is_dir)
            .is_ignore()
    }
}

// Any component, not just the file name: the walk (builder.hidden) skips everything under a
// dotdir too.
fn has_hidden_component(relative: &Path) -> bool {
    relative
        .components()
        .any(|c| c.as_os_str().to_string_lossy().starts_with('.'))
}

fn rescue_tracked_files(
    root: &Path,
    hidden: Hidden,
    excludes: &AnchoredExcludes,
    seen: &mut HashSet<PathBuf>,
    canonical_parent_cache: &mut CanonicalParentCache,
) -> Vec<PathBuf> {
    let mut rescued: Vec<PathBuf> = vec![];
    for relative in git_tracked_files_relative(root) {
        // A hand-crafted .git/index (git validates paths on add, not on read) can hold an
        // absolute path or "..": root.join() on an absolute path discards root, so reject
        // anything but plain components first.
        if !is_plain_relative_path(&relative) {
            continue;
        }

        if hidden == Hidden::Skip && has_hidden_component(&relative) {
            continue;
        }

        let absolute = root.join(&relative);

        let key = dedup_key(&absolute, canonical_parent_cache);
        if seen.contains(&key) {
            continue;
        }

        if is_ancestor_blocked(&absolute, root, excludes) {
            continue;
        }
        if excludes.matches(&absolute, false) {
            continue;
        }

        // symlink_metadata (not metadata): the primary walk never follows
        // symlinks into content outside the tree (issue #35), so neither
        // may this rescue.
        let is_file = fs::symlink_metadata(&absolute).is_ok_and(|m| m.is_file());
        if is_file {
            seen.insert(key);
            rescued.push(absolute);
        }
    }
    rescued
}

// The primary walk prunes an excluded directory before testing any
// file under it, and never descends a symlinked directory (issue
// #35). Both are properties of the path, so check every ancestor
// between the file and root, not just the file path.
fn is_ancestor_blocked(absolute: &Path, root: &Path, excludes: &AnchoredExcludes) -> bool {
    for ancestor in absolute.ancestors().skip(1).take_while(|a| *a != root) {
        let is_symlink_or_unreadable = fs::symlink_metadata(ancestor)
            .map(|m| m.is_symlink())
            .unwrap_or(true);
        if is_symlink_or_unreadable || excludes.matches(ancestor, true) {
            return true;
        }
    }
    false
}

// GIT_CEILING_DIRECTORIES is deliberately absent: it only bounds upward repo discovery and never
// redirects git to a different repo, so stripping it would widen discovery.
const GIT_ENV_TO_STRIP: &[&str] = &[
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
];

fn strip_inherited_git_env(command: &mut Command) {
    for var in GIT_ENV_TO_STRIP {
        command.env_remove(var);
    }
}

// Empty on any git failure; it warns only when a real git repo exists (has_real_git_repo),
// because this security fallback must fail loud, not silently disable itself.
fn git_tracked_files_relative(root: &Path) -> Vec<PathBuf> {
    let mut command = Command::new("git");
    strip_inherited_git_env(&mut command);
    let output = command
        // A repo-local .git/config could otherwise run an arbitrary
        // core.fsmonitor hook, or ls-files could block on an index lock;
        // this call is a read-only supplement to the walk, not something
        // that should ever shell out further or wait on a lock. Likewise a
        // partial-clone lazy fetch would run a fetch, and with it any
        // repo-configured transport command.
        .args(["-c", "core.fsmonitor=", "-c", "core.useBuiltinFSMonitor="])
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .arg("-C")
        .arg(root)
        .args(["ls-files", "-z", "--recurse-submodules"])
        .output();

    let output = match output {
        Ok(o) => o,
        Err(e) => {
            if has_real_git_repo(root) {
                crate::output::eprint_line(format_args!(
                    "Warning: could not run git ({e}); tracked-but-gitignored files under {} were not rescanned",
                    crate::output::safe_path_display(root)
                ));
            }
            return Vec::new();
        }
    };
    if !output.status.success() {
        if has_real_git_repo(root) {
            crate::output::eprint_line(format_args!(
                "Warning: `git ls-files` failed in {}: {} (tracked-but-gitignored files there were not rescanned)",
                crate::output::safe_path_display(root),
                crate::output::escape_line_breaks(String::from_utf8_lossy(&output.stderr).trim())
            ));
        }
        return Vec::new();
    }

    output
        .stdout
        .split(|&b| b == 0)
        .filter(|chunk| !chunk.is_empty())
        .map(bytes_to_path)
        .collect()
}

fn is_plain_relative_path(relative: &Path) -> bool {
    relative
        .components()
        .all(|c| matches!(c, Component::Normal(_)))
}

// Not unified with config::file::has_git_marker (see the comment there). An empty .git directory
// must not count: git fails there and warning would be noise.
fn has_real_git_repo(root: &Path) -> bool {
    let Ok(root) = root.canonicalize() else {
        return false;
    };
    root.ancestors().any(|dir| {
        let git_entry = dir.join(".git");
        git_entry.join("HEAD").exists() || git_entry.is_file()
    })
}

#[cfg(unix)]
fn bytes_to_path(bytes: &[u8]) -> PathBuf {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    PathBuf::from(OsStr::from_bytes(bytes))
}

#[cfg(not(unix))]
fn bytes_to_path(bytes: &[u8]) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(bytes).into_owned())
}

#[derive(Default)]
struct CanonicalParentCache(HashMap<PathBuf, Option<PathBuf>>);

impl CanonicalParentCache {
    fn canonical_parent(&mut self, parent: &Path) -> Option<&Path> {
        self.0
            .entry(parent.to_path_buf())
            .or_insert_with(|| parent.canonicalize().ok())
            .as_deref()
    }
}

// Not a full canonicalize(): that resolves a symlink to its target, and one of the two would be
// dropped as a duplicate. Falls back to the literal path when the parent can't be canonicalized:
// the worst case is a duplicate, never a dropped file. Known limitation: on a case-insensitive
// filesystem A.rs and a.rs are not deduped.
fn dedup_key(path: &Path, cache: &mut CanonicalParentCache) -> PathBuf {
    let parent = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    match cache.canonical_parent(parent) {
        Some(canonical_parent) => match path.file_name() {
            Some(name) => canonical_parent.join(name),
            None => canonical_parent.to_path_buf(),
        },
        None => path.to_path_buf(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    fn walk_results(
        paths: &[String],
        exclude_patterns: &[String],
        hidden: Hidden,
    ) -> io::Result<Vec<io::Result<PathBuf>>> {
        walk_paths(paths, exclude_patterns, hidden).map(|walked| walked.entries)
    }

    fn walk_ok(paths: &[String], exclude_patterns: &[String], hidden: Hidden) -> Vec<PathBuf> {
        ok_entries(walk_paths(paths, exclude_patterns, hidden).unwrap())
    }

    fn ok_entries(walked: Walked) -> Vec<PathBuf> {
        walked
            .entries
            .into_iter()
            .map(|entry| entry.unwrap())
            .collect()
    }

    fn git_command() -> Command {
        let mut command = Command::new("git");
        strip_inherited_git_env(&mut command);
        command
    }

    fn git_init(dir: &Path) {
        assert!(
            git_command()
                .args(["init", "-q"])
                .arg(dir)
                .status()
                .unwrap()
                .success(),
            "git init must succeed in {dir:?}"
        );
    }

    fn git_in<const N: usize>(dir: &Path, args: [&str; N]) {
        assert!(
            git_command()
                .arg("-C")
                .arg(dir)
                .args(args)
                .status()
                .unwrap()
                .success(),
            "git {args:?} must succeed in {dir:?}"
        );
    }

    // Literal list on purpose (not GIT_ENV_TO_STRIP): deriving the expectations
    // from the constant would stay green if a var were dropped from it.
    #[test]
    fn test_issue_164_strip_inherited_git_env_removes_redirecting_vars() {
        let must_strip = [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_INDEX_FILE",
            "GIT_COMMON_DIR",
            "GIT_OBJECT_DIRECTORY",
            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        ];
        let mut command = Command::new("git");
        for var in must_strip {
            command.env(var, "/nonexistent/fini-bogus");
        }
        strip_inherited_git_env(&mut command);
        for var in must_strip {
            let entry = command.get_envs().find(|(k, _)| *k == var).unwrap();
            assert_eq!(entry.1, None, "{var} must be removed, not passed through");
        }

        let dir = TempDir::new().unwrap();
        git_init(dir.path());
        fs::write(dir.path().join("a.txt"), "x\n").unwrap();
        git_in(dir.path(), ["add", "a.txt"]);
        let out = command
            .arg("-C")
            .arg(dir.path())
            .args(["ls-files"])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git ls-files failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&out.stdout).trim(),
            "a.txt",
            "git must resolve the repository from -C once the inherited env is stripped"
        );
    }

    #[test]
    fn test_dedup_key_falls_back_to_literal_path_when_parent_missing() {
        let mut cache = CanonicalParentCache::default();
        let path = Path::new("/definitely/nonexistent/dir/f.txt");
        assert_eq!(
            dedup_key(path, &mut cache),
            path.to_path_buf(),
            "a path whose parent cannot be resolved must be keyed as typed"
        );
    }

    #[test]
    fn test_walk_single_file() {
        let dir = TempDir::new().unwrap();
        let file_path = dir.path().join("test.txt");
        fs::write(&file_path, "hello").unwrap();

        let paths = vec![file_path.to_string_lossy().to_string()];
        let files = walk_results(&paths, &[], Hidden::Skip).unwrap();

        assert_eq!(
            files.len(),
            1,
            "a single file argument must yield one entry: {files:?}"
        );
        assert!(
            files[0].is_ok(),
            "an existing file must walk without error: {files:?}"
        );
    }

    #[test]
    fn test_recursive_directory_traversal() {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("file1.txt"), "content1").unwrap();
        fs::create_dir(dir.path().join("subdir")).unwrap();
        fs::write(dir.path().join("subdir/file2.txt"), "content2").unwrap();

        let paths = vec![dir.path().to_string_lossy().to_string()];
        let files = walk_ok(&paths, &[], Hidden::Skip);

        assert_eq!(
            files.len(),
            2,
            "both the top-level and nested file must be found: {files:?}"
        );
    }

    #[test]
    fn test_skip_hidden_files() {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("visible.txt"), "visible").unwrap();
        fs::write(dir.path().join(".hidden"), "hidden").unwrap();

        let paths = vec![dir.path().to_string_lossy().to_string()];
        let files = walk_ok(&paths, &[], Hidden::Skip);

        assert_eq!(
            files.len(),
            1,
            "hidden files must be skipped by default: {files:?}"
        );
        assert!(
            files[0].to_string_lossy().contains("visible.txt"),
            "the visible file must be the one kept: {files:?}"
        );
    }

    #[test]
    fn test_issue_101() {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("visible.txt"), "visible").unwrap();
        fs::write(dir.path().join(".env"), "SECRET=1").unwrap();

        let paths = vec![dir.path().to_string_lossy().to_string()];
        let files = walk_ok(&paths, &[], Hidden::Include);

        assert_eq!(
            files.len(),
            2,
            "Hidden::Include must walk both files: {files:?}"
        );
        assert!(
            files.iter().any(|f| f.to_string_lossy().contains(".env")),
            "the hidden .env must be walked with Hidden::Include: {files:?}"
        );
        assert!(
            files
                .iter()
                .any(|f| f.to_string_lossy().contains("visible.txt")),
            "the visible file must still be walked: {files:?}"
        );
    }

    #[test]
    fn test_issue_101_git_dir_still_excluded_with_hidden() {
        // Obscure filename, not .env: with a real .git dir git_global(true) reads the
        // machine's global gitignore, which often lists .env and would make this test
        // machine-dependent.
        let dir = TempDir::new().unwrap();
        fs::create_dir(dir.path().join(".git")).unwrap();
        fs::write(dir.path().join(".git/config"), "git config").unwrap();
        fs::write(dir.path().join(".fini_test_hidden_marker"), "SECRET=1").unwrap();

        let paths = vec![dir.path().to_string_lossy().to_string()];
        let files = walk_ok(&paths, &[], Hidden::Include);

        assert!(
            files
                .iter()
                .any(|f| f.to_string_lossy().contains(".fini_test_hidden_marker")),
            "the hidden marker file must be walked with Hidden::Include: {files:?}"
        );
        assert!(
            !files.iter().any(|f| f.to_string_lossy().contains(".git")),
            "the .git directory must stay excluded even with Hidden::Include: {files:?}"
        );
    }

    #[test]
    fn test_issue_101_git_file_still_excluded_with_hidden() {
        let dir = TempDir::new().unwrap();
        fs::write(
            dir.path().join(".git"),
            "gitdir: /elsewhere/.git/worktrees/x\n",
        )
        .unwrap();
        fs::write(dir.path().join(".fini_test_hidden_marker"), "SECRET=1").unwrap();

        let paths = vec![dir.path().to_string_lossy().to_string()];
        let files = walk_ok(&paths, &[], Hidden::Include);

        assert!(
            files
                .iter()
                .any(|f| f.to_string_lossy().contains(".fini_test_hidden_marker")),
            "the hidden marker file must be walked with Hidden::Include: {files:?}"
        );
        assert!(
            !files.iter().any(|f| f.to_string_lossy().ends_with(".git")),
            "a .git file must stay excluded even with Hidden::Include: {files:?}"
        );
    }

    #[test]
    fn test_issue_101_gitignore_rescue_reaches_hidden_files_with_hidden() {
        // Obscure filename, not .env: a real .git dir makes git_global(true) consult the
        // machine's global gitignore, which commonly lists .env.
        let dir = TempDir::new().unwrap();
        git_init(dir.path());

        let tracked = dir.path().join(".fini_test_hidden_tracked");
        fs::write(&tracked, "SECRET=hunter2\n").unwrap();
        git_in(dir.path(), ["add", "-f", ".fini_test_hidden_tracked"]);
        fs::write(dir.path().join(".gitignore"), ".fini_test_hidden_tracked\n").unwrap();

        let paths = vec![dir.path().to_string_lossy().to_string()];

        let without_hidden = walk_ok(&paths, &[], Hidden::Skip);
        assert!(
            !without_hidden
                .iter()
                .any(|f| f.to_string_lossy().contains(".fini_test_hidden_tracked")),
            "without --hidden, a hidden tracked file stays hidden: {without_hidden:?}"
        );

        let with_hidden = walk_ok(&paths, &[], Hidden::Include);
        assert!(
            with_hidden
                .iter()
                .any(|f| f.to_string_lossy().contains(".fini_test_hidden_tracked")),
            "--hidden must let the gitignore rescue reach a tracked hidden file too: {with_hidden:?}"
        );
    }

    #[test]
    fn test_skip_git_directory() {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("file.txt"), "content").unwrap();
        fs::create_dir(dir.path().join(".git")).unwrap();
        fs::write(dir.path().join(".git/config"), "git config").unwrap();

        let paths = vec![dir.path().to_string_lossy().to_string()];
        let files = walk_ok(&paths, &[], Hidden::Skip);

        assert_eq!(
            files.len(),
            1,
            "only the regular file must be walked: {files:?}"
        );
        assert!(
            !files[0].to_string_lossy().contains(".git"),
            "the .git directory must be skipped: {files:?}"
        );
    }

    #[test]
    fn test_respect_gitignore() {
        let dir = TempDir::new().unwrap();

        fs::create_dir(dir.path().join(".git")).unwrap();
        fs::write(dir.path().join(".gitignore"), "ignored.txt\n").unwrap();
        fs::write(dir.path().join("kept.txt"), "kept").unwrap();
        fs::write(dir.path().join("ignored.txt"), "ignored").unwrap();

        let paths = vec![dir.path().to_string_lossy().to_string()];
        let files = walk_ok(&paths, &[], Hidden::Skip);

        assert!(
            files
                .iter()
                .all(|f| !f.to_string_lossy().contains("ignored.txt")),
            "a gitignored file must not be walked: {files:?}"
        );
        assert!(
            files
                .iter()
                .any(|f| f.to_string_lossy().contains("kept.txt")),
            "a file not in .gitignore must be walked: {files:?}"
        );
    }

    #[test]
    fn test_issue_105() {
        let dir = TempDir::new().unwrap();
        assert!(
            !dir.path().ancestors().any(|a| a.join(".git").exists()),
            "TMPDIR is inside a git repo; this test cannot run here"
        );
        fs::write(dir.path().join(".gitignore"), "ignored.txt\n").unwrap();
        fs::write(dir.path().join("kept.txt"), "kept").unwrap();
        fs::write(dir.path().join("ignored.txt"), "ignored").unwrap();

        let paths = vec![dir.path().to_string_lossy().to_string()];
        let files = walk_ok(&paths, &[], Hidden::Skip);

        assert!(
            files
                .iter()
                .any(|f| f.to_string_lossy().contains("ignored.txt")),
            "outside a git repo, .gitignore must not be consulted: {files:?}"
        );
        assert!(
            files
                .iter()
                .any(|f| f.to_string_lossy().contains("kept.txt")),
            "a file outside any git repo must be walked: {files:?}"
        );
    }

    #[test]
    fn test_exclude_patterns() {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("main.rs"), "fn main() {}").unwrap();
        fs::write(dir.path().join("style.min.js"), "minified").unwrap();
        fs::create_dir(dir.path().join("vendor")).unwrap();
        fs::write(dir.path().join("vendor/lib.js"), "vendor code").unwrap();

        let paths = vec![dir.path().to_string_lossy().to_string()];
        let exclude = vec!["*.min.js".to_string(), "vendor/".to_string()];
        let files = walk_ok(&paths, &exclude, Hidden::Skip);

        assert_eq!(
            files.len(),
            1,
            "both exclude patterns must apply: {files:?}"
        );
        assert!(
            files[0].to_string_lossy().contains("main.rs"),
            "only main.rs must survive the excludes: {files:?}"
        );
    }

    #[test]
    fn test_exclude_specific_directory() {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("app.js"), "app").unwrap();
        fs::create_dir_all(dir.path().join("node_modules/pkg")).unwrap();
        fs::write(dir.path().join("node_modules/pkg/index.js"), "pkg").unwrap();

        let paths = vec![dir.path().to_string_lossy().to_string()];
        let exclude = vec!["node_modules/".to_string()];
        let files = walk_ok(&paths, &exclude, Hidden::Skip);

        assert_eq!(
            files.len(),
            1,
            "node_modules/ must be pruned from the walk: {files:?}"
        );
        assert!(
            files[0].to_string_lossy().contains("app.js"),
            "only app.js must survive the exclude: {files:?}"
        );
    }

    fn walk_from(cwd: &Path, paths: &[&Path], exclude: &[&str]) -> Walked {
        let cwd = cwd.canonicalize().unwrap();
        let paths: Vec<String> = paths
            .iter()
            .map(|p| p.to_string_lossy().to_string())
            .collect();
        let exclude: Vec<String> = exclude.iter().map(|p| (*p).to_string()).collect();
        walk_paths_from(Some(&cwd), &paths, &exclude, Hidden::Skip).unwrap()
    }

    fn walk_files_from(cwd: &Path, paths: &[&Path], exclude: &[&str]) -> Vec<PathBuf> {
        ok_entries(walk_from(cwd, paths, exclude))
    }

    fn write_file(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "content").unwrap();
    }

    #[test]
    fn test_exclude_applies_to_explicit_file() {
        let dir = TempDir::new().unwrap();
        let kept = dir.path().join("main.rs");
        let minified = dir.path().join("style.min.js");
        let vendored = dir.path().join("vendor/lib.js");
        let file_named_like_dir = dir.path().join("sub/vendor");
        for file in [&kept, &minified, &vendored, &file_named_like_dir] {
            write_file(file);
        }

        let files = walk_files_from(
            dir.path(),
            &[&kept, &minified, &vendored, &file_named_like_dir],
            &["*.min.js", "vendor/"],
        );

        assert_eq!(
            files,
            vec![kept, file_named_like_dir],
            "excludes must apply to explicit file arguments, and vendor/ must not match a file named vendor"
        );
    }

    #[test]
    fn test_excluded_missing_file_is_still_an_error() {
        let dir = TempDir::new().unwrap();
        let missing = dir.path().join("gone.min.js");

        let results = walk_from(dir.path(), &[&missing], &["*.min.js"]).entries;

        assert_eq!(
            results.len(),
            1,
            "the missing file argument must yield exactly one entry: {results:?}"
        );
        assert!(
            results[0].is_err(),
            "a path that does not exist must be reported, not hidden by an exclude: {results:?}"
        );
    }

    #[test]
    fn test_issue_273_file_argument_outside_cwd_is_matched_by_name_only() {
        let base = TempDir::new().unwrap();
        let cwd = base.path().join("proj");
        fs::create_dir(&cwd).unwrap();
        let outside = base.path().join("vendor/lib.js");
        write_file(&outside);

        let files = walk_files_from(&cwd, &[&outside], &["vendor/", "/vendor/lib.js"]);
        assert_eq!(
            files,
            vec![outside.clone()],
            "no directory above an argument outside the cwd is part of the scan"
        );

        let files = walk_files_from(&cwd, &[&outside], &["*.js"]);
        assert!(
            files.is_empty(),
            "a file-name pattern applies wherever the file is, as it would under a directory argument: {files:?}"
        );
    }

    #[test]
    fn test_unresolved_cwd_anchors_patterns_at_the_argument() {
        let dir = TempDir::new().unwrap();
        let vendored = dir.path().join("vendor/lib.js");
        let kept = dir.path().join("src/a.rs");
        for file in [&vendored, &kept, &dir.path().join("src/gen/x.rs")] {
            write_file(file);
        }
        let walk = |argument: &Path, exclude: &str| -> Vec<PathBuf> {
            let paths = [argument.to_string_lossy().to_string()];
            ok_entries(walk_paths_from(None, &paths, &[exclude.to_string()], Hidden::Skip).unwrap())
        };

        assert_eq!(
            walk(&vendored, "vendor/"),
            vec![vendored.clone()],
            "without a cwd, a file argument is matched by name only, so vendor/ above it must not exclude it"
        );
        assert_eq!(
            walk(&dir.path().join("src"), "/gen/"),
            vec![kept],
            "without a cwd, /gen/ must anchor at the directory argument"
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_issue_273_symlinked_directory_component_is_resolved() {
        let base = TempDir::new().unwrap();
        let cwd = base.path().join("proj");
        write_file(&cwd.join("tests/a.txt"));
        write_file(&cwd.join("tests/fixtures/x.txt"));
        let link = base.path().join("link");
        std::os::unix::fs::symlink(&cwd, &link).unwrap();

        let files = walk_files_from(
            &cwd,
            &[&link.join("tests/fixtures/x.txt"), &link.join("tests")],
            &["tests/fixtures/"],
        );

        assert_eq!(
            files,
            vec![link.join("tests/a.txt")],
            "link/tests is <cwd>/tests, so tests/fixtures/ must apply under it"
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_symlink_argument_is_matched_where_the_link_sits() {
        let dir = TempDir::new().unwrap();
        write_file(&dir.path().join("vendor/lib.txt"));
        let link = dir.path().join("link.txt");
        std::os::unix::fs::symlink(dir.path().join("vendor/lib.txt"), &link).unwrap();

        let files = walk_files_from(dir.path(), &[&link], &["vendor/"]);

        assert_eq!(
            files,
            vec![link],
            "the link is not under vendor/; only its target is"
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_file_under_symlinked_directory_leaving_cwd_is_matched_as_typed() {
        let base = TempDir::new().unwrap();
        // Canonical, so the absolute arguments below start with the cwd as
        // fini resolves it (macOS reaches the temp dir through a symlink).
        let cwd = base.path().canonicalize().unwrap().join("proj");
        fs::create_dir(&cwd).unwrap();
        write_file(&base.path().join("big/x.csv"));
        std::os::unix::fs::symlink(base.path().join("big"), cwd.join("data")).unwrap();
        let through_link = cwd.join("data/x.csv");

        let files = walk_files_from(&cwd, &[&through_link], &["data/"]);
        assert!(
            files.is_empty(),
            "data/ is the only thing keeping a file behind the link from being rewritten: {files:?}"
        );

        let files = walk_files_from(&cwd, &[&through_link], &["big/"]);
        assert_eq!(
            files,
            vec![through_link],
            "big/ is outside the cwd and not in the typed path"
        );
    }

    #[test]
    fn test_issue_273_directory_above_cwd_does_not_exclude() {
        let base = TempDir::new().unwrap();
        let cwd = base.path().join("vendor/proj");
        let file = cwd.join("main.rs");
        write_file(&file);

        let files = walk_files_from(&cwd, &[&file], &["vendor/"]);

        assert_eq!(
            files,
            vec![file],
            "a vendor/ directory above the cwd must not exclude files under the cwd"
        );
    }

    #[test]
    fn test_issue_273_parent_component_is_resolved_before_matching() {
        let dir = TempDir::new().unwrap();
        fs::create_dir(dir.path().join("vendor")).unwrap();
        write_file(&dir.path().join("src/main.rs"));
        let through_vendor = dir.path().join("vendor/../src/main.rs");

        let files = walk_files_from(dir.path(), &[&through_vendor], &["vendor/"]);

        assert_eq!(
            files,
            vec![through_vendor],
            "src/main.rs is not under vendor/, however the path was spelled"
        );
    }

    #[test]
    fn test_issue_273_argument_ending_in_parent_component_names_the_parent() {
        let dir = TempDir::new().unwrap();
        write_file(&dir.path().join("main.rs"));
        write_file(&dir.path().join("src/a.rs"));
        let cwd_through_src = dir.path().join("src/..");

        let files = walk_files_from(dir.path(), &[&cwd_through_src], &["src/"]);

        assert_eq!(
            files,
            vec![cwd_through_src.join("main.rs")],
            "src/.. is the cwd, not src: only what is under src/ may be skipped"
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_symlink_to_an_excluded_directory_is_not_listed() {
        let dir = TempDir::new().unwrap();
        write_file(&dir.path().join("third_party/lib.js"));
        let kept = dir.path().join("proj/main.rs");
        write_file(&kept);
        let file_link = dir.path().join("proj/link.rs");
        std::os::unix::fs::symlink(&kept, &file_link).unwrap();
        std::os::unix::fs::symlink(
            dir.path().join("third_party"),
            dir.path().join("proj/vendor"),
        )
        .unwrap();

        let mut files = walk_files_from(dir.path(), &[&dir.path().join("proj")], &["vendor/"]);
        files.sort();

        assert_eq!(
            files,
            vec![file_link, kept],
            "the link to a file is listed (to be reported as skipped); the link named by vendor/ is excluded"
        );
    }

    #[test]
    fn test_excluded_arguments_are_reported_as_typed() {
        let dir = TempDir::new().unwrap();
        let kept = dir.path().join("main.rs");
        let excluded_file = dir.path().join("style.min.js");
        let excluded_dir = dir.path().join("vendor");
        for file in [&kept, &excluded_file, &excluded_dir.join("lib.js")] {
            write_file(file);
        }

        let same_dir_with_slash = dir.path().join("vendor/");
        let walked = walk_from(
            dir.path(),
            &[&kept, &excluded_file, &excluded_dir, &same_dir_with_slash],
            &["*.min.js", "vendor/"],
        );

        assert_eq!(
            walked.excluded_arguments,
            vec![excluded_file, excluded_dir],
            "an argument given twice in different spellings is reported once"
        );
        assert_eq!(
            walked.entries.len(),
            1,
            "only the kept file must remain as an entry: {:?}",
            walked.entries
        );
    }

    #[test]
    fn test_entry_excluded_inside_a_walk_is_not_an_excluded_argument() {
        let dir = TempDir::new().unwrap();
        write_file(&dir.path().join("vendor/lib.js"));

        let walked = walk_from(dir.path(), &[dir.path()], &["vendor/"]);

        assert!(
            walked.entries.is_empty(),
            "vendor/ must prune everything under the walked directory: {:?}",
            walked.entries
        );
        assert!(
            walked.excluded_arguments.is_empty(),
            "only arguments are reported, not what a walk filters: {:?}",
            walked.excluded_arguments
        );
    }

    #[test]
    fn test_issue_275_excluded_directory_argument_is_skipped() {
        let dir = TempDir::new().unwrap();
        write_file(&dir.path().join("vendor/sub/lib.js"));

        for argument in ["vendor", "vendor/sub"] {
            let files = walk_files_from(dir.path(), &[&dir.path().join(argument)], &["vendor/"]);
            assert!(
                files.is_empty(),
                "{argument} is excluded, so nothing under it may be walked: {files:?}"
            );
        }
    }

    #[test]
    fn test_issue_275_pattern_is_anchored_at_cwd_under_a_directory_argument() {
        let dir = TempDir::new().unwrap();
        let kept = dir.path().join("src/a.rs");
        let elsewhere = dir.path().join("other/src/gen/y.rs");
        for file in [&kept, &elsewhere, &dir.path().join("src/gen/x.rs")] {
            write_file(file);
        }

        let files = walk_files_from(dir.path(), &[&dir.path().join("src")], &["src/gen/"]);
        assert_eq!(
            files,
            vec![kept],
            "src/gen/ must be excluded under the src directory argument"
        );

        let files = walk_files_from(dir.path(), &[&dir.path().join("other")], &["src/gen/"]);
        assert_eq!(
            files,
            vec![elsewhere],
            "src/gen/ names <cwd>/src/gen, not other/src/gen"
        );
    }

    #[test]
    fn test_issue_275_anchored_exclude_wins_over_tracked_file_under_directory_argument() {
        let dir = TempDir::new().unwrap();
        git_init(dir.path());
        write_file(&dir.path().join("conf/tracked.env"));
        git_in(dir.path(), ["add", "-f", "conf/tracked.env"]);
        fs::write(dir.path().join(".gitignore"), "tracked.env\n").unwrap();

        let files = walk_files_from(
            dir.path(),
            &[&dir.path().join("conf")],
            &["conf/tracked.env"],
        );

        assert!(
            files.is_empty(),
            "the tracked-file rescue must anchor the pattern at the cwd too: {files:?}"
        );
    }

    #[test]
    fn test_overlapping_dir_and_file_args_dedup_to_one() {
        let dir = TempDir::new().unwrap();
        let subdir = dir.path().join("dupdir");
        fs::create_dir(&subdir).unwrap();
        let file_path = subdir.join("f.txt");
        fs::write(&file_path, "hello").unwrap();

        let paths = vec![
            subdir.to_string_lossy().to_string(),
            file_path.to_string_lossy().to_string(),
        ];
        let files = walk_ok(&paths, &[], Hidden::Skip);

        assert_eq!(
            files.len(),
            1,
            "duplicate path args must collapse: {files:?}"
        );
    }

    #[test]
    fn test_dotdot_path_and_plain_path_dedup_to_one() {
        // "/../", not "/./": Path equality already ignores an interior "/./", so only a
        // canonicalizing dedup key makes this pass.
        let dir = TempDir::new().unwrap();
        let subdir = dir.path().join("dupdir");
        fs::create_dir(&subdir).unwrap();
        fs::write(subdir.join("f.txt"), "hello").unwrap();

        let paths = vec![
            subdir.to_string_lossy().to_string(),
            format!("{}/../dupdir", subdir.to_string_lossy()),
        ];
        let files = walk_ok(&paths, &[], Hidden::Skip);

        assert_eq!(
            files.len(),
            1,
            "equivalent dir args must collapse: {files:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_symlink_and_target_are_not_deduped_together() {
        let dir = TempDir::new().unwrap();
        let target = dir.path().join("target.txt");
        let link = dir.path().join("link.txt");
        fs::write(&target, "hello").unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();

        let paths = vec![
            link.to_string_lossy().to_string(),
            target.to_string_lossy().to_string(),
        ];
        let files = walk_ok(&paths, &[], Hidden::Skip);

        assert_eq!(
            files.len(),
            2,
            "a symlink root and its target are distinct paths, not duplicates: {files:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_issue_91() {
        let outside = TempDir::new().unwrap();
        fs::write(outside.path().join("secret.txt"), "hello").unwrap();

        let container = TempDir::new().unwrap();
        let link = container.path().join("link");
        std::os::unix::fs::symlink(outside.path(), &link).unwrap();

        let paths = vec![link.to_string_lossy().to_string()];
        let results = walk_results(&paths, &[], Hidden::Skip).unwrap();

        assert!(
            results.iter().all(|r| r.is_err()),
            "a symlinked directory root must be refused, not walked: {results:?}"
        );
        assert!(
            results
                .iter()
                .any(|r| matches!(r, Err(e) if e.to_string().contains("symlink"))),
            "the refusal should say why: {results:?}"
        );

        for suffix in ["/", "//", "/."] {
            let path_with_suffix = format!("{}{suffix}", link.to_string_lossy());
            let paths = vec![path_with_suffix.clone()];
            let results = walk_results(&paths, &[], Hidden::Skip).unwrap();
            assert!(
                results.iter().all(|r| r.is_err()),
                "{path_with_suffix:?} must also be refused, not walked: {results:?}"
            );
            assert!(
                results
                    .iter()
                    .any(|r| matches!(r, Err(e) if e.to_string().contains("symlink"))),
                "{path_with_suffix:?}: refusal should say why, not just any walk error: {results:?}"
            );
        }
    }

    #[test]
    fn test_invalid_exclude_pattern_returns_err() {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("main.rs"), "fn main() {}").unwrap();

        let paths = vec![dir.path().to_string_lossy().to_string()];
        let exclude = vec!["[invalid".to_string()];
        let result = walk_results(&paths, &exclude, Hidden::Skip);

        let err = result.expect_err("invalid glob pattern should error");
        assert!(
            err.to_string().contains("invalid exclude pattern"),
            "the error must say it is an invalid exclude pattern: {err}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_per_entry_walk_error_does_not_abort_walk() {
        use std::os::unix::fs::PermissionsExt;

        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("good.txt"), "content").unwrap();
        let blocked_dir = dir.path().join("blocked");
        fs::create_dir(&blocked_dir).unwrap();
        fs::write(blocked_dir.join("inner.txt"), "content").unwrap();

        let mut permissions = fs::metadata(&blocked_dir).unwrap().permissions();
        permissions.set_mode(0o000);
        fs::set_permissions(&blocked_dir, permissions.clone()).unwrap();

        // Probe the real effect of mode 000 instead of checking the uid: root
        // (and CAP_DAC_OVERRIDE) can still read the directory, leaving nothing
        // to exercise. Outside CI, skip with a reason; under CI, fall through
        // and fail so a permissive runner cannot silently drop this check.
        if fs::read_dir(&blocked_dir).is_ok() && std::env::var_os("CI").is_none() {
            permissions.set_mode(0o755);
            fs::set_permissions(&blocked_dir, permissions).unwrap();
            eprintln!(
                "skipping test_per_entry_walk_error_does_not_abort_walk: \
                 a mode-000 directory is still readable (running as root?); \
                 set CI to run it anyway"
            );
            return;
        }

        let paths = vec![dir.path().to_string_lossy().to_string()];
        let entries = walk_results(&paths, &[], Hidden::Skip).unwrap();

        permissions.set_mode(0o755);
        fs::set_permissions(&blocked_dir, permissions).unwrap();

        assert!(
            entries
                .iter()
                .filter_map(|r| r.as_ref().ok())
                .any(|p| p.to_string_lossy().contains("good.txt")),
            "sibling files must still be walked after a per-entry error: {entries:?}"
        );
        assert!(
            entries.iter().any(|r| r.is_err()),
            "permission-denied subdirectory should surface as an Err entry"
        );
    }

    #[test]
    fn test_issue_85() {
        let dir = TempDir::new().unwrap();
        git_init(dir.path());

        let tracked = dir.path().join("tracked.env");
        fs::write(&tracked, "SECRET=hunter2\n").unwrap();
        git_in(dir.path(), ["add", "-f", "tracked.env"]);

        fs::write(dir.path().join(".gitignore"), "tracked.env\n").unwrap();

        let paths = vec![dir.path().to_string_lossy().to_string()];
        let files = walk_ok(&paths, &[], Hidden::Skip);

        assert!(
            files.iter().any(|f| f.ends_with("tracked.env")),
            "a tracked-but-now-gitignored file must still be walked: {files:?}"
        );
    }

    #[test]
    fn test_issue_85_untracked_gitignored_file_still_excluded() {
        let dir = TempDir::new().unwrap();
        git_init(dir.path());
        fs::write(dir.path().join(".gitignore"), "ignored.txt\n").unwrap();
        fs::write(dir.path().join("ignored.txt"), "never tracked").unwrap();

        let paths = vec![dir.path().to_string_lossy().to_string()];
        let files = walk_ok(&paths, &[], Hidden::Skip);

        assert!(
            files
                .iter()
                .all(|f| !f.to_string_lossy().contains("ignored.txt")),
            "an untracked gitignored file must stay excluded: {files:?}"
        );
    }

    #[test]
    fn test_issue_85_explicit_exclude_still_wins_over_tracked_file() {
        let dir = TempDir::new().unwrap();
        git_init(dir.path());
        let tracked = dir.path().join("tracked.env");
        fs::write(&tracked, "SECRET=hunter2\n").unwrap();
        git_in(dir.path(), ["add", "-f", "tracked.env"]);
        fs::write(dir.path().join(".gitignore"), "tracked.env\n").unwrap();

        let paths = vec![dir.path().to_string_lossy().to_string()];
        let exclude = vec!["tracked.env".to_string()];
        let files = walk_ok(&paths, &exclude, Hidden::Skip);

        assert!(
            files.iter().all(|f| !f.ends_with("tracked.env")),
            "an explicit exclude must beat the tracked-file rescue: {files:?}"
        );
    }

    #[test]
    fn test_issue_85_directory_exclude_still_wins_over_tracked_file() {
        let dir = TempDir::new().unwrap();
        git_init(dir.path());
        fs::create_dir(dir.path().join("vendor")).unwrap();
        let tracked = dir.path().join("vendor/lib.rs");
        fs::write(&tracked, "SECRET=hunter2\n").unwrap();
        git_in(dir.path(), ["add", "-f", "vendor/lib.rs"]);
        fs::write(dir.path().join(".gitignore"), "vendor/\n").unwrap();

        let paths = vec![dir.path().to_string_lossy().to_string()];
        let exclude = vec!["vendor/".to_string()];
        let files = walk_ok(&paths, &exclude, Hidden::Skip);

        assert!(
            files
                .iter()
                .all(|f| !f.to_string_lossy().contains("vendor")),
            "a directory-form exclude must still prune a tracked file under it: {files:?}"
        );
    }

    #[test]
    fn test_issue_85_hidden_tracked_file_stays_excluded() {
        let dir = TempDir::new().unwrap();
        git_init(dir.path());
        let tracked = dir.path().join(".env");
        fs::write(&tracked, "SECRET=hunter2\n").unwrap();
        // -f: the user's global gitignore commonly excludes .env, which
        // would otherwise make `git add` refuse it here regardless of this
        // repo's own (not-yet-written) .gitignore.
        git_in(dir.path(), ["add", "-f", ".env"]);
        fs::write(dir.path().join(".gitignore"), ".env\n").unwrap();

        let paths = vec![dir.path().to_string_lossy().to_string()];
        let files = walk_ok(&paths, &[], Hidden::Skip);

        assert!(
            files.iter().all(|f| !f.to_string_lossy().contains(".env")),
            "a tracked dotfile must stay hidden like every other dotfile: {files:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_issue_85_tracked_symlink_not_followed() {
        let dir = TempDir::new().unwrap();
        git_init(dir.path());
        let target = dir.path().join("outside_target.txt");
        fs::write(&target, "hello").unwrap();
        let link = dir.path().join("link.txt");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        git_in(dir.path(), ["add", "link.txt"]);
        fs::write(dir.path().join(".gitignore"), "link.txt\n").unwrap();

        let paths = vec![dir.path().to_string_lossy().to_string()];
        let files = walk_ok(&paths, &[], Hidden::Skip);

        assert!(
            files.iter().all(|f| !f.ends_with("link.txt")),
            "a tracked symlink must not be rescued via a metadata() call that follows it: {files:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_issue_85_symlinked_intermediate_dir_not_descended_into() {
        let outer = TempDir::new().unwrap();
        let outside_target = outer.path().join("outside_target");
        fs::create_dir(&outside_target).unwrap();
        fs::write(outside_target.join("tracked.txt"), "hello").unwrap();

        let dir = TempDir::new().unwrap();
        git_init(dir.path());
        // Track "sub/tracked.txt" as a real directory first, so the git
        // index still references that path once "sub" is replaced with a
        // symlink below — this is how a tracked path ends up "inside" what
        // is, on disk, a symlinked directory.
        let sub = dir.path().join("sub");
        fs::create_dir(&sub).unwrap();
        fs::write(sub.join("tracked.txt"), "hello").unwrap();
        git_in(dir.path(), ["add", "sub/tracked.txt"]);
        fs::remove_dir_all(&sub).unwrap();
        std::os::unix::fs::symlink(&outside_target, &sub).unwrap();
        fs::write(dir.path().join(".gitignore"), "sub/\n").unwrap();

        let paths = vec![dir.path().to_string_lossy().to_string()];
        let files = walk_ok(&paths, &[], Hidden::Skip);

        assert!(
            files
                .iter()
                .all(|f| !f.to_string_lossy().contains("tracked.txt")),
            "must never descend through a symlinked intermediate directory: {files:?}"
        );
    }

    #[test]
    fn test_issue_85_rejects_absolute_or_dotdot_tracked_paths() {
        assert!(
            is_plain_relative_path(Path::new("src/main.rs")),
            "a plain relative path must be accepted"
        );
        assert!(
            !is_plain_relative_path(Path::new("/etc/passwd")),
            "an absolute tracked path must be rejected"
        );
        assert!(
            !is_plain_relative_path(Path::new("../outside.txt")),
            "a leading .. must be rejected"
        );
        assert!(
            !is_plain_relative_path(Path::new("a/../../outside.txt")),
            "a .. component anywhere must be rejected"
        );
        assert!(
            !is_plain_relative_path(Path::new("./a.txt")),
            "a . component must be rejected"
        );
    }
}
