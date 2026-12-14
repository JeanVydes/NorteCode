//! Opening the adapters of the chosen backend.
//!
//! This is the only place that knows which backend is running: every port it
//! returns is used through its trait, so the service and the host never match
//! on a backend.

use std::sync::Arc;

use norte_code_core::Store;
use norte_code_core::directory::DirectoryBackend;
use norte_code_core::replay::ReplayJournal;
use norte_code_core::uploads::{MemoryUploadIndex, UploadIndex};
use norte_code_store_sqlite::SqliteStore;

use crate::storage::Backend;

/// How many bytes of replay each backend keeps per session.
const REPLAY_BYTES: u64 = 8 * 1024 * 1024;

/// The ports one backend answers, all sharing its storage.
pub struct Storage {
    /// The conversation graph.
    pub store: Arc<dyn Store>,
    /// Content-addressed bytes.
    pub blobs: Arc<dyn norte::BlobStore>,
    /// Sessions, telemetry, costs and the effect journal.
    pub directory: Arc<dyn DirectoryBackend>,
    /// The frames a client can resume from.
    pub replay: Arc<dyn ReplayJournal>,
    /// Upload metadata.
    pub uploads: Arc<dyn UploadIndex>,
}

/// The directory the service stores its state in.
///
/// `--data-dir` wins, then `XDG_DATA_HOME`, `HOME` and `APPDATA`, so state is
/// never written across the filesystem and never into the project root. A
/// backend that keeps files puts them all under `norte-code` here.
///
/// # Errors
///
/// Returns an error when no base directory is known or it cannot be created.
pub fn data_root(
    data_dir: Option<&std::path::Path>,
) -> Result<std::path::PathBuf, Box<dyn std::error::Error>> {
    use std::path::PathBuf;

    let base = data_dir
        .map(std::path::Path::to_path_buf)
        .or_else(|| std::env::var_os("XDG_DATA_HOME").map(PathBuf::from))
        .or_else(|| {
            std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local").join("share"))
        })
        .or_else(|| std::env::var_os("APPDATA").map(PathBuf::from))
        .ok_or("neither `XDG_DATA_HOME`, `HOME` nor `APPDATA` is set; pass --data-dir")?;
    let root = base.join("norte-code");
    std::fs::create_dir_all(&root)
        .map_err(|error| format!("could not create {}: {error}", root.display()))?;
    Ok(root)
}

/// Opens the adapters of one backend.
///
/// # Errors
///
/// Returns an error when the backend's storage cannot be opened.
pub async fn open(
    backend: Backend,
    data_dir: Option<&std::path::Path>,
) -> Result<Storage, Box<dyn std::error::Error>> {
    if !backend.is_durable() {
        return Ok(memory());
    }
    let data_dir = data_dir.map(std::path::Path::to_owned);
    let root = norte_code_core::offload::offload(move || {
        data_root(data_dir.as_deref()).map_err(|error| error.to_string())
    })
    .await??;
    match backend {
        Backend::Memory => Ok(memory()),
        Backend::Sqlite => {
            let database = root.join("sessions.db");
            let store = Arc::new(SqliteStore::open_for_unjournaled_host(&database).await?);
            tracing::info!(database = %database.display(), "session database opened");
            Ok(Storage {
                uploads: Arc::new(store.uploads()),
                replay: Arc::new(store.replay(REPLAY_BYTES)),
                store: store.clone(),
                blobs: store.clone(),
                directory: store,
            })
        }
        Backend::Jsonl => Ok(norte_code_core::offload::offload(move || {
            open_jsonl(&root.join("jsonl")).map_err(|e| e.to_string())
        })
        .await??),
    }
}

/// Opens and replays the complete adapter set on one blocking worker.
fn open_jsonl(root: &std::path::Path) -> Result<Storage, Box<dyn std::error::Error + Send + Sync>> {
    let directory = Arc::new(norte_code_store_jsonl::JsonlDirectory::open(root)?);
    let blobs = Arc::new(norte_code_store_jsonl::JsonlBlobStore::open(
        root.join("blobs"),
    )?);
    Ok(Storage {
        store: Arc::new(norte_code_store_jsonl::JsonlStore::open(
            root.join("graph"),
        )?),
        blobs: blobs.clone(),
        replay: Arc::new(norte_code_store_jsonl::JsonlReplayJournal::open(
            root.join("replay"),
            REPLAY_BYTES,
        )),
        uploads: Arc::new(norte_code_store_jsonl::JsonlUploadIndex::open(
            root.join("uploads"),
            blobs,
        )?),
        directory,
    })
}

/// The ports a host gets when nothing is written to disk.
fn memory() -> Storage {
    Storage {
        store: Arc::new(norte_code_store_memory::InMemoryStore::new()),
        blobs: Arc::new(norte::InMemoryBlobStore::new()),
        directory: Arc::new(norte_code_store_memory::InMemoryDirectory::new()),
        replay: Arc::new(norte_code_store_memory::MemoryReplayJournal::new(
            REPLAY_BYTES,
        )),
        uploads: Arc::new(MemoryUploadIndex::default()),
    }
}
