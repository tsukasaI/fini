use std::fs;
use std::io::{self, Read};

pub(super) const MAX_CONFIG_SIZE: u64 = 1024 * 1024;

pub(super) fn read_bounded(file: fs::File) -> io::Result<String> {
    let mut bytes = Vec::new();
    file.take(MAX_CONFIG_SIZE + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_CONFIG_SIZE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "file exceeds the 1 MiB size limit",
        ));
    }
    String::from_utf8(bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}
