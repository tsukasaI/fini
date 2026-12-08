use std::fmt;
use std::io::{self, Read};

const BINARY_CHECK_SIZE: usize = 8192;

#[must_use]
fn is_binary(content: &[u8]) -> bool {
    let check_len = content.len().min(BINARY_CHECK_SIZE);
    content[..check_len].contains(&0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkipReason {
    Empty,
    Symlink,
    TooLarge,
    Utf16,
    Binary,
    NonUtf8,
}

impl SkipReason {
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Empty => "empty",
            Self::Symlink => "symlink",
            Self::TooLarge => "too large (exceeds max-file-size)",
            Self::Utf16 => "UTF-16 (unsupported encoding)",
            Self::Binary => "binary",
            Self::NonUtf8 => "non-UTF-8",
        }
    }

    #[must_use]
    pub fn counts_as_skipped(self) -> bool {
        !matches!(self, Self::Empty)
    }
}

impl fmt::Display for SkipReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

pub fn read_gated(
    mut reader: impl Read,
    max_file_size: u64,
) -> io::Result<Result<String, SkipReason>> {
    // Classify from the first 8 KiB before reading the rest, so huge binaries
    // are never fully buffered just to be skipped (issue #39). Capped at the
    // limit + 1 as well so a tiny limit is not overshot by the prefix read.
    let prefix_len = (BINARY_CHECK_SIZE as u64).min(max_file_size.saturating_add(1));
    let mut bytes = Vec::new();
    Read::by_ref(&mut reader)
        .take(prefix_len)
        .read_to_end(&mut bytes)?;

    if bytes.is_empty() {
        return Ok(Err(SkipReason::Empty));
    }

    // Before is_binary, which would report most UTF-16 text as binary (issue #40)
    if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
        return Ok(Err(SkipReason::Utf16));
    }

    if is_binary(&bytes) {
        return Ok(Err(SkipReason::Binary));
    }

    // Bound this read too: a file can grow after the stat-time size gate and stdin has no length.
    // +1 so input of exactly the limit still passes.
    let remaining_allowed = max_file_size
        .saturating_add(1)
        .saturating_sub(bytes.len() as u64);
    Read::by_ref(&mut reader)
        .take(remaining_allowed)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max_file_size {
        return Ok(Err(SkipReason::TooLarge));
    }

    Ok(String::from_utf8(bytes).map_err(|_| SkipReason::NonUtf8))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_detect_binary_with_null_byte() {
        let content = b"hello\x00world";
        assert!(
            is_binary(content),
            "a null byte must mark content as binary"
        );
    }

    #[test]
    fn test_non_binary_text() {
        let content = b"hello world\nthis is text";
        assert!(
            !is_binary(content),
            "content without a null byte must be text"
        );
    }

    #[test]
    fn test_binary_check_within_8192_bytes() {
        let mut content = vec![b'a'; 8000];
        content.push(0);
        content.extend(vec![b'b'; 1000]);
        assert!(
            is_binary(&content),
            "a null byte at offset 8000 is inside the 8192-byte window"
        );
    }

    #[test]
    fn test_binary_null_after_8192_bytes_not_detected() {
        let mut content = vec![b'a'; 9000];
        content.push(0);
        content.extend(vec![b'b'; 1000]);
        assert!(
            !is_binary(&content),
            "a null byte at offset 9000 is past the 8192-byte window"
        );
    }

    #[test]
    fn test_empty_content_not_binary() {
        let content: &[u8] = b"";
        assert!(!is_binary(content), "empty content has no null byte");
    }
}
