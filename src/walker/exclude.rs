use super::location::DirectoryListings;
use ignore::overrides::{Override, OverrideBuilder};
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub(super) const MAX_PATTERN_BRACES: usize = 100;

pub(super) fn build_excludes(patterns: &[&str]) -> io::Result<Option<Override>> {
    if patterns.is_empty() {
        return Ok(None);
    }
    // "." disables `ignore`'s root-prefix stripping, so a pattern applies to
    // exactly the anchor-relative path `AnchoredExcludes` and
    // `is_excluded_argument` hand over.
    let mut overrides = OverrideBuilder::new(".");
    for pattern in patterns {
        // Counts every `{`, not nesting depth: escapes and character classes make a hand-written
        // depth count too low.
        if pattern.matches('{').count() > MAX_PATTERN_BRACES {
            return Err(io::Error::other(format!(
                "invalid exclude pattern: more than {MAX_PATTERN_BRACES} `{{` in one pattern"
            )));
        }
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

// The walk can't answer this: ignore yields a root argument without consulting any filter, so a
// file passed by name (pre-commit, editor hook) would bypass --exclude (#264).
pub(super) fn is_excluded_argument(
    argument: &Path,
    anchored_roots: &[PathBuf],
    excludes: Option<&Override>,
    directory_listings: &mut DirectoryListings,
) -> bool {
    let Some(excludes) = excludes else {
        return false;
    };
    // Not skipped when missing: a path that doesn't exist must still reach
    // the walk and be reported as an error, excluded pattern or not.
    let Ok(metadata) = fs::metadata(argument) else {
        return false;
    };
    let is_dir = metadata.is_dir();
    for anchored_root in anchored_roots {
        if anchored_root.as_os_str().is_empty() {
            // The cwd itself, or an argument outside it. Not its directories
            // (#273): nothing above it is part of the scan. A file is matched by
            // its name, as a walk of its directory would match it, so `*.snap`
            // applies and `vendor/` cannot.
            if !is_dir && file_name_is_excluded(argument, excludes, directory_listings) {
                return true;
            }
            continue;
        }
        let mut entry_is_dir = is_dir;
        for path in anchored_root.ancestors() {
            if path.as_os_str().is_empty() {
                break;
            }
            if excludes.matched(path, entry_is_dir).is_ignore() {
                return true;
            }
            entry_is_dir = true;
        }
    }
    false
}

fn file_name_is_excluded(
    argument: &Path,
    excludes: &Override,
    directory_listings: &mut DirectoryListings,
) -> bool {
    let is_excluded = |name: &OsStr| excludes.matched(Path::new(name), false).is_ignore();
    argument.file_name().is_some_and(is_excluded)
        || directory_listings
            .disk_file_name(argument)
            .is_some_and(|name| is_excluded(&name))
}

#[derive(Clone)]
pub(super) struct AnchoredExcludes {
    pub(super) matcher: Option<Override>,
    pub(super) typed_root: PathBuf,
    // One path per spelling of the argument, see `anchored_candidates`. A single empty path for
    // an argument outside the cwd: patterns then anchor at the argument itself.
    pub(super) anchored_roots: Vec<PathBuf>,
}

impl AnchoredExcludes {
    // The argument itself never matches here; is_excluded_argument decides whether to skip it.
    pub(super) fn matches(&self, entry: &Path, is_dir: bool) -> bool {
        let Some(matcher) = &self.matcher else {
            return false;
        };
        let Ok(below_root) = entry.strip_prefix(&self.typed_root) else {
            return false;
        };
        if below_root.as_os_str().is_empty() {
            return false;
        }
        self.anchored_roots.iter().any(|anchored_root| {
            matcher
                .matched(anchored_root.join(below_root), is_dir)
                .is_ignore()
        })
    }
}
