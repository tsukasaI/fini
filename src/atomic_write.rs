use std::fs;
use std::io;
use std::path::Path;
use std::time::SystemTime;

// Not fs::write: temp file + fsync + rename, so a crash mid-write never truncates the original
// (issue #35).
pub(crate) fn write_atomic(
    path: &Path,
    content: &str,
    read_modified: Option<SystemTime>,
    read_len: u64,
) -> io::Result<()> {
    use std::io::Write;

    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        return Err(io::Error::other(
            "replaced by a symlink since it was read; not writing",
        ));
    }
    // mtime granularity varies by filesystem; length is the cheap second signal
    if meta.len() != read_len || meta.modified().ok() != read_modified {
        return Err(io::Error::other(
            "changed on disk since it was read; not writing (re-run fini)",
        ));
    }
    // Rename succeeds over a read-only file, so refuse explicitly. Keep readonly() and the
    // open-for-write probe: readonly() misses a 0644 file owned by someone else, while root can
    // open a 0444 file for write (issue #100).
    if meta.permissions().readonly() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "permission denied (read-only file)",
        ));
    }
    if let Err(e) = fs::OpenOptions::new().write(true).open(path) {
        return Err(io::Error::new(
            e.kind(),
            format!("cannot open for write: {e}"),
        ));
    }

    let dir = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let mut tmp = tempfile::Builder::new().prefix(".fini-").tempfile_in(dir)?;
    tmp.write_all(content.as_bytes())?;
    tmp.as_file().sync_all()?;
    // tempfile creates 0600 on unix; carry over the original's permissions
    // (owner/xattrs are not preserved — a documented limitation of rename-based writes)
    tmp.as_file().set_permissions(meta.permissions())?;
    tmp.persist(path).map(|_| ()).map_err(|e| e.error)
}
