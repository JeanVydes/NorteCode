//! Durable upload delta decoding and atomic file replacement.
use super::{Index, Record};
use norte_code_core::uploads::UploadError;
use std::collections::HashSet;
use std::path::Path;

/// Applies one persisted delta; a dangling reference makes a replay fail closed.
pub(super) fn apply(index: &mut Index, record: Record) -> Result<(), UploadError> {
    match record {
        Record::Upload(upload) => {
            index.uploads.insert(upload.id.clone(), upload);
        }
        Record::Referenced { ids } => {
            for id in ids {
                index
                    .uploads
                    .get_mut(&id)
                    .ok_or(UploadError::NotFound(id))?
                    .referenced = true;
            }
        }
        Record::Owner { session, owner } => {
            index.owners.insert(session, owner);
        }
        Record::Global { blob_id, owner } => {
            index.globals.insert(blob_id, HashSet::from([owner]));
        }
        Record::Grant { blob_id, owner } => {
            index.globals.entry(blob_id).or_default().insert(owner);
        }
    }
    Ok(())
}

/// Decodes every line, in order, so the last record for a key wins.
pub(super) fn decode(text: &str) -> Result<Index, UploadError> {
    let mut index = Index::default();
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        let record: Record = serde_json::from_str(line)
            .map_err(|error| UploadError::Index(format!("jsonl uploads: {error}")))?;
        apply(&mut index, record)?;
    }
    Ok(index)
}

/// Appends one line, syncing it so a crash cannot lose an accepted record.
pub(super) fn append_line(path: &Path, line: &str) -> Result<(), UploadError> {
    use std::io::Write as _;

    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|error| UploadError::Index(format!("jsonl uploads: {error}")))?;
    writeln!(file, "{line}")
        .map_err(|error| UploadError::Index(format!("jsonl uploads: {error}")))?;
    file.sync_data()
        .map_err(|error| UploadError::Index(format!("jsonl uploads: {error}")))
}

/// Writes the whole index to a temporary file and renames it over the old one.
pub(super) fn write_atomic(path: &Path, index: &Index) -> Result<(), UploadError> {
    let mut text = String::new();
    for upload in index.uploads.values() {
        push_record(&mut text, &Record::Upload(upload.clone()))?;
    }
    for (session, owner) in &index.owners {
        push_record(
            &mut text,
            &Record::Owner {
                session: session.clone(),
                owner: owner.clone(),
            },
        )?;
    }
    for (blob_id, owners) in &index.globals {
        for owner in owners {
            push_record(
                &mut text,
                &Record::Grant {
                    blob_id: blob_id.clone(),
                    owner: owner.clone(),
                },
            )?;
        }
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| UploadError::Index(format!("jsonl uploads: {error}")))?;
    }
    let temporary = path.with_extension("jsonl.tmp");
    std::fs::write(&temporary, text)
        .map_err(|error| UploadError::Index(format!("jsonl uploads: {error}")))?;
    std::fs::rename(&temporary, path).map_err(|error| {
        let _ = std::fs::remove_file(&temporary);
        UploadError::Index(format!("jsonl uploads: {error}"))
    })
}

fn push_record(text: &mut String, record: &Record) -> Result<(), UploadError> {
    text.push_str(
        &serde_json::to_string(record)
            .map_err(|error| UploadError::Index(format!("jsonl uploads: {error}")))?,
    );
    text.push('\n');
    Ok(())
}
