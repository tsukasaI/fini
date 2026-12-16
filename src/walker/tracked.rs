use super::exclude::AnchoredExcludes;
use super::hidden::Hidden;
use super::location::{CanonicalParentCache, DirectoryListings, dedup_key};
use std::collections::HashSet;
use std::collections::hash_map::RandomState;
use std::fs;
use std::hash::BuildHasher;
use std::hash::Hasher;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

// Any component, not just the file name: the walk (builder.hidden) skips everything under a
// dotdir too.
fn has_hidden_component(relative: &Path) -> bool {
    relative
        .components()
        .any(|c| c.as_os_str().to_string_lossy().starts_with('.'))
}

pub(super) fn rescue_tracked_files(
    root: &Path,
    hidden: Hidden,
    excludes: &AnchoredExcludes,
    seen: &mut HashSet<PathBuf>,
    canonical_parent_cache: &mut CanonicalParentCache,
    directory_listings: &mut DirectoryListings,
) -> Vec<PathBuf> {
    let mut rescued: Vec<PathBuf> = vec![];
    for relative in git_tracked_files_relative(root) {
        // A hand-crafted .git/index (git validates paths on add, not on read) can hold an
        // absolute path or "..": root.join() on an absolute path discards root, so reject
        // anything but plain components first.
        if !is_plain_relative_path(&relative) {
            continue;
        }

        // Not redundant with the same check on the on-disk name below: that one has to list
        // directories first, which is slow in a repository with many tracked dotfiles.
        if hidden == Hidden::Skip && has_hidden_component(&relative) {
            continue;
        }

        let as_indexed = root.join(&relative);
        if seen.contains(&dedup_key(&as_indexed, canonical_parent_cache)) {
            continue;
        }
        if is_excluded(&as_indexed, root, excludes) {
            continue;
        }
        // symlink_metadata (not metadata): the primary walk never follows
        // symlinks into content outside the tree (issue #35), so neither
        // may this rescue.
        if !fs::symlink_metadata(&as_indexed).is_ok_and(|m| m.is_file()) {
            continue;
        }

        // The index may spell a name differently from the disk; an exclude matching either
        // spelling applies, and so does the hidden check.
        let Some(on_disk) = directory_listings.disk_path_below(root, &relative) else {
            continue;
        };
        if hidden == Hidden::Skip && has_hidden_component(&on_disk) {
            continue;
        }
        let absolute = root.join(&on_disk);

        let key = dedup_key(&absolute, canonical_parent_cache);
        if seen.contains(&key) || is_excluded(&absolute, root, excludes) {
            continue;
        }

        seen.insert(key);
        rescued.push(absolute);
    }
    rescued
}

fn is_excluded(path: &Path, root: &Path, excludes: &AnchoredExcludes) -> bool {
    is_ancestor_excluded(path, root, excludes) || excludes.matches(path, false)
}

// The primary walk prunes an excluded directory before testing any
// file under it. That is a property of the path, so check every
// ancestor between the file and root, not just the file path.
fn is_ancestor_excluded(absolute: &Path, root: &Path, excludes: &AnchoredExcludes) -> bool {
    absolute
        .ancestors()
        .skip(1)
        .take_while(|a| *a != root)
        .any(|ancestor| excludes.matches(ancestor, true))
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

pub(super) fn strip_inherited_git_env(command: &mut Command) {
    for var in GIT_ENV_TO_STRIP {
        command.env_remove(var);
    }
}

fn unguessable_protocol_name() -> String {
    format!("{:016x}", RandomState::new().build_hasher().finish())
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
        // repo-configured transport command. GIT_NO_LAZY_FETCH alone is not enough:
        // older git (2.39.3 and 2.45.0, for example) ignores it when fetching. The allow list
        // holds a random name because a repository's config can name a transport after any fixed
        // value, the empty one included; fetch.bundleURI is downloaded without consulting the list.
        .args([
            "-c",
            "core.fsmonitor=",
            "-c",
            "core.useBuiltinFSMonitor=",
            "-c",
            "fetch.bundleURI=",
        ])
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", unguessable_protocol_name())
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

// An empty .git directory must not count: git fails there and warning would be noise.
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

#[cfg(test)]
mod tests {
    use super::*;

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
