use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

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

// The paths an exclude pattern is tried against for an argument, relative to the cwd. The first
// is the path as given: it is what excluded an argument before names on disk counted, and must
// keep doing so. The second spells every component as on disk, following symlinks. An empty path
// is an argument outside the cwd. Listings are read only when `match_disk_spelling`, so a run
// without exclude patterns lists nothing.
pub(super) fn anchored_candidates(
    argument: &Path,
    canonical_cwd: Option<&Path>,
    canonical_parent_cache: &mut CanonicalParentCache,
    directory_listings: &mut DirectoryListings,
    match_disk_spelling: bool,
) -> Vec<PathBuf> {
    let as_given = canonical_cwd
        .and_then(|cwd| cwd_relative(argument, cwd, canonical_parent_cache))
        .unwrap_or_default();
    let mut candidates = vec![as_given.clone()];
    if match_disk_spelling
        && !as_given.as_os_str().is_empty()
        && let Some(cwd) = canonical_cwd
    {
        let on_disk = spell_on_disk(cwd, &as_given, directory_listings);
        if on_disk != as_given {
            candidates.push(on_disk);
        }
    }
    candidates
}

// A component with no name on disk keeps its typed spelling.
fn spell_on_disk(
    canonical_cwd: &Path,
    relative: &Path,
    directory_listings: &mut DirectoryListings,
) -> PathBuf {
    let mut directory = canonical_cwd.to_path_buf();
    let mut on_disk = PathBuf::new();
    for component in relative.components() {
        let name = component.as_os_str();
        let spelled = directory_listings
            .disk_name(&directory, name)
            .unwrap_or_else(|| name.to_os_string());
        directory.push(&spelled);
        on_disk.push(&spelled);
    }
    on_disk
}

// Keys an excluded argument, so that VENDOR and vendor on a case-insensitive filesystem count
// once.
pub(super) fn disk_location(
    argument: &Path,
    canonical_parent_cache: &mut CanonicalParentCache,
    directory_listings: &mut DirectoryListings,
) -> Option<PathBuf> {
    let location = canonical_location(argument, canonical_parent_cache)?;
    let on_disk = directory_listings.disk_file_name(&location);
    Some(match (location.parent(), on_disk) {
        (Some(parent), Some(name)) => parent.join(name),
        _ => location,
    })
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

#[derive(Default)]
pub(super) struct DirectoryListings(HashMap<PathBuf, Option<Listing>>);

// The inode is None where the platform offers none.
type Listing = HashMap<OsString, Option<u64>>;

impl DirectoryListings {
    // Exact name first: on a case-sensitive filesystem Vendor and vendor are different files, and
    // hard links share an inode. None when the directory cannot be listed or no single entry is
    // the file.
    pub(super) fn disk_name(&mut self, directory: &Path, name: &OsStr) -> Option<OsString> {
        let listing = self
            .0
            .entry(directory.to_path_buf())
            .or_insert_with(|| list_directory(directory))
            .as_ref()?;
        if listing.contains_key(name) {
            return Some(name.to_os_string());
        }
        name_of_same_file(listing, &directory.join(name))
    }

    pub(super) fn disk_file_name(&mut self, path: &Path) -> Option<OsString> {
        let name = path.file_name()?;
        let directory = match path.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent,
            _ => Path::new("."),
        };
        self.disk_name(directory, name)
    }

    // The path below root with every component spelled as on disk. None when a component has no
    // name on disk, or a directory on the way is a symlink or unreadable: the walk never descends
    // those (#35).
    pub(super) fn disk_path_below(&mut self, root: &Path, relative: &Path) -> Option<PathBuf> {
        let mut directory = root.to_path_buf();
        let mut on_disk = PathBuf::new();
        let mut components = relative.components().peekable();
        while let Some(component) = components.next() {
            let Component::Normal(name) = component else {
                return None;
            };
            let disk_name = self.disk_name(&directory, name)?;
            directory.push(&disk_name);
            on_disk.push(&disk_name);
            let is_last = components.peek().is_none();
            if !is_last && !fs::symlink_metadata(&directory).is_ok_and(|m| m.is_dir()) {
                return None;
            }
        }
        Some(on_disk)
    }
}

// Incomplete listing is no listing: a missed entry could be the file's real name.
fn list_directory(directory: &Path) -> Option<Listing> {
    fs::read_dir(directory)
        .ok()?
        .map(|entry| entry.map(|entry| (entry.file_name(), inode(&entry))))
        .collect::<io::Result<Listing>>()
        .ok()
}

#[cfg(unix)]
fn inode(entry: &fs::DirEntry) -> Option<u64> {
    use std::os::unix::fs::DirEntryExt;
    Some(entry.ino())
}

#[cfg(not(unix))]
fn inode(_entry: &fs::DirEntry) -> Option<u64> {
    None
}

#[cfg(unix)]
fn name_of_same_file(listing: &Listing, path: &Path) -> Option<OsString> {
    use std::os::unix::fs::MetadataExt;
    let wanted = fs::symlink_metadata(path).ok()?.ino();
    let mut same_inode = listing.iter().filter(|(_, ino)| **ino == Some(wanted));
    let (name, _) = same_inode.next()?;
    same_inode.next().is_none().then(|| name.clone())
}

#[cfg(not(unix))]
fn name_of_same_file(_listing: &Listing, _path: &Path) -> Option<OsString> {
    None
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
    use tempfile::TempDir;

    fn is_case_insensitive(dir: &Path) -> bool {
        let probe = dir.join("CaseProbe.tmp");
        fs::write(&probe, "").unwrap();
        let insensitive = dir.join("caseprobe.tmp").exists();
        fs::remove_file(&probe).unwrap();
        insensitive
    }

    #[test]
    fn test_disk_path_below_returns_the_spelling_on_disk() {
        let dir = TempDir::new().unwrap();
        if !is_case_insensitive(dir.path()) {
            return;
        }
        fs::create_dir(dir.path().join(".Config")).unwrap();
        fs::write(dir.path().join(".Config/Note.txt"), "").unwrap();

        let resolved =
            DirectoryListings::default().disk_path_below(dir.path(), Path::new(".config/note.txt"));

        assert_eq!(resolved, Some(PathBuf::from(".Config/Note.txt")));
    }

    #[test]
    fn test_disk_path_below_returns_the_exact_spelling_unchanged() {
        let dir = TempDir::new().unwrap();
        fs::create_dir(dir.path().join("sub")).unwrap();
        fs::write(dir.path().join("sub/a.txt"), "").unwrap();

        let resolved =
            DirectoryListings::default().disk_path_below(dir.path(), Path::new("sub/a.txt"));

        assert_eq!(resolved, Some(PathBuf::from("sub/a.txt")));
    }

    #[test]
    fn test_disk_path_below_is_none_for_a_missing_name() {
        let dir = TempDir::new().unwrap();
        fs::create_dir(dir.path().join("sub")).unwrap();

        let mut listings = DirectoryListings::default();

        assert_eq!(
            listings.disk_path_below(dir.path(), Path::new("sub/missing.txt")),
            None,
            "a file that is not there has no name on disk"
        );
        assert_eq!(
            listings.disk_path_below(dir.path(), Path::new("nodir/a.txt")),
            None,
            "a directory that is not there has no name on disk"
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_disk_path_below_is_none_through_a_symlinked_directory() {
        let dir = TempDir::new().unwrap();
        fs::create_dir(dir.path().join("real")).unwrap();
        fs::write(dir.path().join("real/a.txt"), "").unwrap();
        std::os::unix::fs::symlink(dir.path().join("real"), dir.path().join("link")).unwrap();

        let resolved =
            DirectoryListings::default().disk_path_below(dir.path(), Path::new("link/a.txt"));

        assert_eq!(
            resolved, None,
            "the walk never descends a symlinked directory"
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
}
