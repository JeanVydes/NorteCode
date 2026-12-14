//! Cooperative exclusion for one database-backed host, not a journal lease.
//! The session directory is read and repaired at startup, before a protocol
//! session can acquire its fence. Every derived writer retains the same file.
use crate::{SqliteError, SqliteStore, assets};
use norte_code_core::offload::offload;
use std::{
    fmt,
    fs::{self, File, Metadata, OpenOptions, TryLockError},
    io::{self, ErrorKind},
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Clone, Default)]
pub(super) struct Ownership {
    guard: Option<(Access, Arc<File>)>,
}

impl Ownership {
    pub(super) fn is_host(&self) -> bool {
        matches!(self.guard, Some((Access::Host, _)))
    }
}

impl fmt::Debug for Ownership {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Ownership")
            .field("exclusive", &self.is_host())
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy)]
pub(super) enum Access {
    Shared,
    Host,
}

impl SqliteStore {
    /// Opens one host's exclusive store before migration and session repair.
    /// Excludes cooperating openers on a stable local filesystem only, not
    /// older binaries or applications opening the database directly.
    ///
    /// # Errors
    ///
    /// Returns [`SqliteError::Io`] with [`ErrorKind::WouldBlock`] on contention.
    /// Unsafe paths, lock failures and database setup failures abort startup.
    pub async fn open_for_host(path: impl AsRef<Path>) -> Result<Self, SqliteError> {
        open(path.as_ref(), Access::Host).await
    }
}

pub(super) async fn open(path: &Path, access: Access) -> Result<SqliteStore, SqliteError> {
    // The legacy index was named beside the requested file, even for a
    // symlink. Only the database and its ownership lock follow the target.
    let uploads = path.with_extension("uploads.db");
    let path = path.to_owned();
    let (database, ownership) = offload(move || acquire(&path, access))
        .await
        .map_err(io::Error::other)??;
    // SQLx parses '?' and percent escapes in a URL. Pass the exact guarded
    // filename instead, including Windows verbatim paths.
    let mut options = sea_orm::ConnectOptions::new("sqlite://?mode=rwc");
    options.map_sqlx_sqlite_opts(move |opts| opts.filename(&database));
    let store = SqliteStore::connect(options, ownership).await?;
    assets::migrate(&store.db, &uploads).await?;
    Ok(store)
}

fn invalid() -> io::Error {
    io::Error::new(
        ErrorKind::InvalidInput,
        "unsafe SQLite database or lock path",
    )
}

fn regular(metadata: &Metadata) -> io::Result<()> {
    if !metadata.is_file() {
        return Err(invalid());
    }
    // A hard link can give the same file independent sidecar names.
    #[cfg(unix)]
    if std::os::unix::fs::MetadataExt::nlink(metadata) != 1 {
        return Err(invalid());
    }
    Ok(())
}

fn existing(path: &Path) -> io::Result<Option<Metadata>> {
    match path.symlink_metadata() {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn canonical_database(path: &Path) -> io::Result<PathBuf> {
    if existing(path)?.is_some() {
        // A dangling symlink is not a new database.
        let database = path.canonicalize()?;
        regular(&database.symlink_metadata()?)?;
        return Ok(database);
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    Ok(parent
        .canonicalize()?
        .join(path.file_name().ok_or_else(invalid)?))
}

fn lock_path(database: &Path) -> PathBuf {
    let mut name = database.as_os_str().to_owned();
    name.push(".host.lock");
    name.into()
}

fn acquire(path: &Path, access: Access) -> io::Result<(PathBuf, Ownership)> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    let database = canonical_database(path)?;
    let sidecar = lock_path(&database);
    if let Some(metadata) = existing(&sidecar)? {
        regular(&metadata)?;
    }
    // Never truncate or unlink: another opener must contend on this inode
    // even if its handle was opened before the current owner released it.
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&sidecar)?;
    match access {
        Access::Shared => file.try_lock_shared(),
        Access::Host => file.try_lock(),
    }
    .map_err(|error| match error {
        TryLockError::WouldBlock => io::Error::new(ErrorKind::WouldBlock, "SQLite store in use"),
        TryLockError::Error(error) => error,
    })?;
    let held = file.metadata()?;
    let named = sidecar.symlink_metadata()?;
    regular(&held)?;
    regular(&named)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (held.dev(), held.ino()) != (named.dev(), named.ino()) {
            return Err(invalid());
        }
    }
    if database != canonical_database(path)? {
        return Err(invalid());
    }
    Ok((
        database,
        Ownership {
            guard: Some((access, Arc::new(file))),
        },
    ))
}

#[cfg(test)]
#[path = "../tests/unit/ownership.rs"]
mod tests;
