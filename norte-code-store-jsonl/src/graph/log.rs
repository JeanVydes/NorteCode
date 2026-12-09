//! Durable graph log writes.
use super::Record;
use norte::{Error, Result};
use std::path::Path;

/// Appends one record as one line, syncing it before the caller publishes.
pub(super) fn append(path: &Path, record: &Record) -> Result<()> {
    use std::io::Write as _;

    let mut text = serde_json::to_string(record)
        .map_err(|error| Error::Other(format!("jsonl graph: {error}")))?;
    text.push('\n');
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| Error::Other(format!("jsonl graph: {error}")))?;
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|error| Error::Other(format!("jsonl graph: {error}")))?;
    file.write_all(text.as_bytes())
        .map_err(|error| Error::Other(format!("jsonl graph: {error}")))?;
    // The line is the commit: an answer before the bytes are with the kernel
    // would let a crash lose a commit the caller was told about.
    file.sync_data()
        .map_err(|error| Error::Other(format!("jsonl graph: {error}")))
}
