use super::exclude::MAX_PATTERN_BRACES;
use crate::output::safe_path_display;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::Path;

const MAX_IGNORE_FILE_BYTES: u64 = 1024 * 1024;
const IGNORE_FILES: [&str; 3] = [".ignore", ".gitignore", ".git/info/exclude"];

pub(super) fn check_ignore_files(dir: &Path) -> io::Result<()> {
    for name in IGNORE_FILES {
        check_ignore_file(&dir.join(name))?;
    }
    Ok(())
}

fn check_ignore_file(path: &Path) -> io::Result<()> {
    // Not File::open first: opening a FIFO blocks until a writer appears.
    let Ok(metadata) = fs::metadata(path) else {
        return Ok(());
    };
    if metadata.is_dir() {
        return Ok(());
    }
    if !metadata.is_file() {
        return Err(refused(path, "not a regular file"));
    }
    if metadata.len() > MAX_IGNORE_FILE_BYTES {
        return Err(refused(path, "larger than 1 MiB"));
    }
    let Ok(file) = File::open(path) else {
        return Ok(());
    };
    let mut content: Vec<u8> = Vec::new();
    if file
        .take(MAX_IGNORE_FILE_BYTES + 1)
        .read_to_end(&mut content)
        .is_err()
    {
        return Ok(());
    }
    if u64::try_from(content.len()).unwrap_or(u64::MAX) > MAX_IGNORE_FILE_BYTES {
        return Err(refused(path, "larger than 1 MiB"));
    }
    let has_brace_heavy_line = content.split(|byte| *byte == b'\n').any(|line| {
        !line.starts_with(b"#")
            && line.iter().filter(|byte| **byte == b'{').count() > MAX_PATTERN_BRACES
    });
    if has_brace_heavy_line {
        return Err(refused(
            path,
            &format!("a line has more than {MAX_PATTERN_BRACES} `{{`"),
        ));
    }
    Ok(())
}

fn refused(path: &Path, reason: &str) -> io::Error {
    io::Error::other(format!(
        "{}: refusing to read this ignore file: {reason}",
        safe_path_display(path)
    ))
}
