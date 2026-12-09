//! Upload metadata kept as one JSON Lines record per upload.
//!
//! Every write is a read-modify-write under one lock: the file is the durable
//! truth and the maps are its decoded copy, so a change is persisted first and
//! published second, and a reader never sees a value the file does not hold.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use async_trait::async_trait;
use norte_code_core::time::now_millis;
use norte_code_core::uploads::{ArtifactRef, UploadError, UploadIndex, UploadRecord};

/// Takes the index's lock.
///
/// A poisoned lock is still usable: the maps are the state and a panic in one
/// writer left them consistent, so the guard is taken through the poison.
fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Everything the file holds, decoded.
#[derive(Debug, Default)]
struct Index {
    uploads: HashMap<String, UploadRecord>,
    owners: HashMap<String, String>,
    globals: HashMap<String, String>,
}

/// An upload index backed by one JSON Lines file.
///
/// A record is appended when it is written and the file is replayed on open,
/// so the last line for an id is the one that counts.
#[derive(Debug)]
pub struct JsonlUploadIndex {
    path: PathBuf,
    /// The decoded file and the lock every write holds across its own
    /// persist-then-publish step.
    index: Mutex<Index>,
}

/// One line of the file.
#[derive(serde::Deserialize, serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Record {
    /// An upload's metadata.
    Upload(UploadRecord),
    /// The principal bound to a session.
    Owner { session: String, owner: String },
    /// A public artifact's blob and owner.
    Global { blob_id: String, owner: String },
}

impl JsonlUploadIndex {
    /// Opens the index at `path`, replaying it.
    ///
    /// # Errors
    ///
    /// Returns [`UploadError`] when the file cannot be read or holds a line
    /// this build cannot parse.
    pub fn open(path: impl Into<PathBuf>) -> Result<Self, UploadError> {
        let path = path.into();
        let index = match std::fs::read_to_string(&path) {
            Ok(text) => decode(&text)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Index::default(),
            Err(error) => return Err(UploadError::Index(format!("jsonl uploads: {error}"))),
        };
        Ok(Self {
            path,
            index: Mutex::new(index),
        })
    }

    /// Appends one record to the file.
    fn append(&self, record: &Record) -> Result<(), UploadError> {
        let line = serde_json::to_string(record)
            .map_err(|error| UploadError::Index(format!("jsonl uploads: {error}")))?;
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| UploadError::Index(format!("jsonl uploads: {error}")))?;
        }
        append_line(&self.path, &line)
    }

    /// Persists `record`, then applies it to the decoded copy.
    ///
    /// The caller holds the lock, so no other writer can append between this
    /// line and the map it changes: the file's order and the map's content are
    /// the same order.
    fn commit(&self, index: &mut Index, record: Record) -> Result<(), UploadError> {
        self.append(&record)?;
        match record {
            Record::Upload(upload) => {
                index.uploads.insert(upload.id.clone(), upload);
            }
            Record::Owner { session, owner } => {
                index.owners.insert(session, owner);
            }
            Record::Global { blob_id, owner } => {
                index.globals.insert(blob_id, owner);
            }
        }
        Ok(())
    }
}

/// Decodes every line, in order, so the last record for a key wins.
fn decode(text: &str) -> Result<Index, UploadError> {
    let mut index = Index::default();
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        let record: Record = serde_json::from_str(line)
            .map_err(|error| UploadError::Index(format!("jsonl uploads: {error}")))?;
        match record {
            Record::Upload(upload) => {
                index.uploads.insert(upload.id.clone(), upload);
            }
            Record::Owner { session, owner } => {
                index.owners.insert(session, owner);
            }
            Record::Global { blob_id, owner } => {
                index.globals.insert(blob_id, owner);
            }
        }
    }
    Ok(index)
}

/// Appends one line, syncing it so a crash cannot lose an accepted record.
fn append_line(path: &Path, line: &str) -> Result<(), UploadError> {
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
fn write_atomic(path: &Path, index: &Index) -> Result<(), UploadError> {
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
    for (blob_id, owner) in &index.globals {
        push_record(
            &mut text,
            &Record::Global {
                blob_id: blob_id.clone(),
                owner: owner.clone(),
            },
        )?;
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

#[async_trait]
impl UploadIndex for JsonlUploadIndex {
    async fn insert(&self, record: UploadRecord) -> Result<(), UploadError> {
        let mut index = lock(&self.index);
        self.commit(&mut index, Record::Upload(record))
    }

    async fn claim_session(&self, session: &str, owner: &str) -> Result<(), UploadError> {
        let mut index = lock(&self.index);
        self.commit(
            &mut index,
            Record::Owner {
                session: session.to_owned(),
                owner: owner.to_owned(),
            },
        )
    }

    async fn session_owners(&self) -> Result<HashMap<String, String>, UploadError> {
        Ok(lock(&self.index).owners.clone())
    }

    async fn store_global(
        &self,
        mime: &str,
        bytes: &[u8],
        owner: &str,
    ) -> Result<Option<ArtifactRef>, UploadError> {
        let id = norte::BlobId::of(bytes).to_string();
        let mut index = lock(&self.index);
        self.commit(
            &mut index,
            Record::Global {
                blob_id: id.clone(),
                owner: owner.to_owned(),
            },
        )?;
        Ok(Some(ArtifactRef {
            id,
            mime_type: mime.to_owned(),
            bytes: bytes.len() as u64,
        }))
    }

    async fn owns_global(&self, id: &str, owner: &str) -> Result<bool, UploadError> {
        Ok(lock(&self.index)
            .globals
            .get(id)
            .is_some_and(|stored| stored == owner))
    }

    async fn for_session(
        &self,
        session: &str,
        owner: Option<&str>,
    ) -> Result<Vec<UploadRecord>, UploadError> {
        let now = now_millis();
        Ok(lock(&self.index)
            .uploads
            .values()
            .filter(|record| {
                record.visible(session, owner) && (record.referenced || record.expires_at > now)
            })
            .cloned()
            .collect())
    }

    async fn delete_session(&self, session: &str) -> Result<Vec<String>, UploadError> {
        let mut index = lock(&self.index);
        let removed: Vec<String> = index
            .uploads
            .values()
            .filter(|record| record.session_id == session)
            .map(|record| record.blob_id.clone())
            .collect();
        index
            .uploads
            .retain(|_, record| record.session_id != session);
        write_atomic(&self.path, &index)?;
        Ok(removed)
    }

    async fn get(&self, id: &str) -> Result<Option<UploadRecord>, UploadError> {
        Ok(lock(&self.index).uploads.get(id).cloned())
    }

    async fn mark_referenced(
        &self,
        session_id: &str,
        owner: Option<&str>,
        ids: &[String],
    ) -> Result<(), UploadError> {
        let mut index = lock(&self.index);
        for id in ids {
            let record = index
                .uploads
                .get(id)
                .filter(|record| {
                    record.session_id == session_id && record.owner.as_deref() == owner
                })
                .cloned()
                .ok_or_else(|| UploadError::NotFound(id.clone()))?;
            let marked = UploadRecord {
                referenced: true,
                ..record
            };
            self.commit(&mut index, Record::Upload(marked))?;
        }
        Ok(())
    }

    async fn clear(&self) -> Result<(), UploadError> {
        let mut index = lock(&self.index);
        // The file goes first: a failed removal leaves the maps matching it,
        // so the instance never claims records that a restart would bring back.
        match std::fs::remove_file(&self.path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(UploadError::Index(format!("jsonl uploads: {error}"))),
        }
        *index = Index::default();
        Ok(())
    }
}
