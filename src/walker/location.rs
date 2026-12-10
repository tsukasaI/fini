use std::collections::HashMap;
use std::fs;
use std::path::{Component, Path, PathBuf};

// Not a lexical strip_prefix on the typed path: /tmp/x vs /private/tmp/x, a symlinked checkout
// and vendor/../src name places the text doesn't show, and matching the text let a directory
// above the project exclude a file (#273). The final component stays unresolved (dedup_key): a
// symlink is matched where it sits, not where it points.
pub(super) fn cwd_relative(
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

pub(super) fn canonical_location(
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

#[derive(Default)]
pub(super) struct CanonicalParentCache(HashMap<PathBuf, Option<PathBuf>>);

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
pub(super) fn dedup_key(path: &Path, cache: &mut CanonicalParentCache) -> PathBuf {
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
}
