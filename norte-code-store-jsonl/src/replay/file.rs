//! Filesystem names and atomic retention-file replacement.

use norte_code_core::replay::ReplayError;
use std::io::Write as _;
use std::path::Path;

/// A session id as a file name: only the bytes a path can hold safely.
///
/// Session ids come from the protocol, not the filesystem, so anything outside
/// the safe set is percent-encoded: an id can never leave the journal root.
pub(super) fn file_stem(session: &str) -> String {
    let mut safe = String::with_capacity(session.len());
    for byte in session.bytes() {
        if byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_' {
            safe.push(char::from(byte));
        } else {
            use std::fmt::Write as _;
            let _ = write!(safe, "%{byte:02X}");
        }
    }
    safe
}

/// Writes `bytes` beside `path` and renames them over it.
///
/// A trim never truncates the file it is replacing: a crash halfway through
/// leaves the old journal whole, not the half of the new one that was written.
pub(super) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), ReplayError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| ReplayError::Backend(format!("replay directory: {error}")))?;
    }
    let temporary = path.with_extension("jsonl.tmp");
    let mut file = std::fs::File::create(&temporary)
        .map_err(|error| ReplayError::Backend(format!("replay trim: {error}")))?;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|error| ReplayError::Backend(format!("replay trim: {error}")))?;
    std::fs::rename(&temporary, path).map_err(|error| {
        let _ = std::fs::remove_file(&temporary);
        ReplayError::Backend(format!("replay rotate: {error}"))
    })
}
