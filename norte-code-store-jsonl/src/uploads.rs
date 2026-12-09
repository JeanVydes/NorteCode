//! Upload metadata kept as one JSON Lines record per upload.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

use async_trait::async_trait;
use norte_code_protocol::time::now_millis;
use norte_code_protocol::uploads::{ArtifactRef, UploadError, UploadIndex, UploadRecord};

/// Takes one of the index's locks.
///
/// A poisoned lock is still usable: the maps are the state and a panic in one
/// writer left them consistent, so the guard is taken through the poison.
fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// An upload index backed by one JSON Lines file.
///
/// A record is appended when it is written and the file is replayed on open,
/// so the last line for an id is the one that counts.
#[derive(Debug)]
pub struct JsonlUploadIndex {
    path: PathBuf,
    uploads: Mutex<HashMap<String, UploadRecord>>,
    owners: Mutex<HashMap<String, String>>,
    globals: Mutex<HashMap<String, String>>,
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
        let index = Self {
            path,
            uploads: Mutex::new(HashMap::new()),
            owners: Mutex::new(HashMap::new()),
            globals: Mutex::new(HashMap::new()),
        };
        let text = match std::fs::read_to_string(&index.path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(index),
            Err(error) => return Err(UploadError::Index(format!("jsonl uploads: {error}"))),
        };
        {
            let mut uploads = lock(&index.uploads);
            let mut owners = lock(&index.owners);
            let mut globals = lock(&index.globals);
            for line in text.lines().filter(|line| !line.trim().is_empty()) {
                let record: Record = serde_json::from_str(line)
                    .map_err(|error| UploadError::Index(format!("jsonl uploads: {error}")))?;
                match record {
                    Record::Upload(upload) => {
                        uploads.insert(upload.id.clone(), upload);
                    }
                    Record::Owner { session, owner } => {
                        owners.insert(session, owner);
                    }
                    Record::Global { blob_id, owner } => {
                        globals.insert(blob_id, owner);
                    }
                }
            }
        }
        Ok(index)
    }

    /// Appends one record.
    fn append(&self, record: &Record) -> Result<(), UploadError> {
        use std::io::Write as _;

        let line = serde_json::to_string(record)
            .map_err(|error| UploadError::Index(format!("jsonl uploads: {error}")))?;
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| UploadError::Index(format!("jsonl uploads: {error}")))?;
        }
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .map_err(|error| UploadError::Index(format!("jsonl uploads: {error}")))?;
        writeln!(file, "{line}")
            .map_err(|error| UploadError::Index(format!("jsonl uploads: {error}")))
    }
}

#[async_trait]
impl UploadIndex for JsonlUploadIndex {
    async fn insert(&self, record: UploadRecord) -> Result<(), UploadError> {
        self.append(&Record::Upload(record.clone()))?;
        lock(&self.uploads).insert(record.id.clone(), record);
        Ok(())
    }

    async fn claim_session(&self, session: &str, owner: &str) -> Result<(), UploadError> {
        self.append(&Record::Owner {
            session: session.to_owned(),
            owner: owner.to_owned(),
        })?;
        lock(&self.owners).insert(session.to_owned(), owner.to_owned());
        Ok(())
    }

    async fn session_owners(&self) -> Result<HashMap<String, String>, UploadError> {
        Ok(lock(&self.owners).clone())
    }

    async fn store_global(
        &self,
        mime: &str,
        bytes: &[u8],
        owner: &str,
    ) -> Result<Option<ArtifactRef>, UploadError> {
        let id = norte::BlobId::of(bytes).to_string();
        self.append(&Record::Global {
            blob_id: id.clone(),
            owner: owner.to_owned(),
        })?;
        lock(&self.globals).insert(id.clone(), owner.to_owned());
        Ok(Some(ArtifactRef {
            id,
            mime_type: mime.to_owned(),
            bytes: bytes.len() as u64,
        }))
    }

    async fn owns_global(&self, id: &str, owner: &str) -> Result<bool, UploadError> {
        Ok(lock(&self.globals)
            .get(id)
            .is_some_and(|stored| stored == owner))
    }

    async fn for_session(
        &self,
        session: &str,
        owner: Option<&str>,
    ) -> Result<Vec<UploadRecord>, UploadError> {
        let now = now_millis();
        Ok(lock(&self.uploads)
            .values()
            .filter(|record| {
                record.visible(session, owner) && (record.referenced || record.expires_at > now)
            })
            .cloned()
            .collect())
    }

    async fn delete_session(&self, session: &str) -> Result<Vec<String>, UploadError> {
        let mut uploads = lock(&self.uploads);
        let removed: Vec<String> = uploads
            .values()
            .filter(|record| record.session_id == session)
            .map(|record| record.blob_id.clone())
            .collect();
        uploads.retain(|_, record| record.session_id != session);
        Ok(removed)
    }

    async fn get(&self, id: &str) -> Result<Option<UploadRecord>, UploadError> {
        Ok(lock(&self.uploads).get(id).cloned())
    }

    async fn mark_referenced(
        &self,
        session_id: &str,
        owner: Option<&str>,
        ids: &[String],
    ) -> Result<(), UploadError> {
        let mut uploads = lock(&self.uploads);
        let mut changed = Vec::new();
        for id in ids {
            let record = uploads
                .get_mut(id)
                .filter(|record| {
                    record.session_id == session_id && record.owner.as_deref() == owner
                })
                .ok_or_else(|| UploadError::NotFound(id.clone()))?;
            record.referenced = true;
            changed.push(record.clone());
        }
        drop(uploads);
        for record in changed {
            self.append(&Record::Upload(record))?;
        }
        Ok(())
    }

    async fn clear(&self) -> Result<(), UploadError> {
        lock(&self.uploads).clear();
        lock(&self.owners).clear();
        lock(&self.globals).clear();
        match std::fs::remove_file(&self.path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(UploadError::Index(format!("jsonl uploads: {error}"))),
        }
    }
}
