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

mod ordinary;
mod reopen;
pub(crate) const JOURNAL_MARKER: &str = "norte-code.raep.session-journal";

// A concurrent fork can briefly hold a duplicate file description until
// exec. Unlock at the last logical owner's drop rather than relying solely
// on the last OS handle closing. File still closes normally on failure.
struct Descriptor(File);

impl Drop for Descriptor {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

#[derive(Clone, Default)]
pub(super) struct Ownership {
    guard: Option<(Access, Arc<Descriptor>)>,
}

#[cfg(any(test, feature = "session-journal"))]
impl Ownership {
    pub(super) fn can_open_journal(&self) -> bool {
        matches!(self.guard, Some((Access::Host, _)))
    }
}

impl fmt::Debug for Ownership {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Ownership")
            .field(
                "exclusive",
                &matches!(self.guard, Some((Access::Host | Access::Ordinary, _))),
            )
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy)]
pub(super) enum Access {
    Shared,
    Host,
    Ordinary,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Setup {
    Provision,
    Existing,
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

    // One connection: SQLite allows one writer. Both startup paths keep
    // the lock before connection and retain it alongside the same pool.
    pub(super) async fn pool(
        mut options: sea_orm::ConnectOptions,
        ownership: Ownership,
    ) -> Result<Self, SqliteError> {
        options.max_connections(1).sqlx_logging(false);
        let db = sea_orm::Database::connect(options).await?;
        Ok(Self { db, ownership })
    }
}

async fn guarded_options(
    path: &Path,
    access: Access,
    setup: Setup,
) -> Result<(sea_orm::ConnectOptions, Ownership), SqliteError> {
    let path = path.to_owned();
    let (database, ownership) = offload(move || acquire(&path, access, setup))
        .await
        .map_err(io::Error::other)??;
    // SQLx parses '?' and percent escapes in a URL. Pass the exact guarded
    // filename instead, including Windows verbatim paths.
    let mut options = sea_orm::ConnectOptions::new(match setup {
        Setup::Provision => "sqlite://?mode=rwc",
        Setup::Existing => "sqlite://?mode=rw",
    });
    options.map_sqlx_sqlite_opts(move |opts| opts.filename(&database));
    Ok((options, ownership))
}

pub(super) async fn open(path: &Path, access: Access) -> Result<SqliteStore, SqliteError> {
    // The legacy index was named beside the requested file, even for a
    // symlink. Only the database and its ownership lock follow the target.
    let uploads = path.with_extension("uploads.db");
    let (options, ownership) = guarded_options(path, access, Setup::Provision).await?;
    let store = SqliteStore::pool(options, ownership).await?;
    if matches!(access, Access::Ordinary) {
        ordinary::preflight(&store.db).await?;
    }
    let store = store.configure().await?;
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

fn canonical_database(path: &Path, setup: Setup) -> io::Result<PathBuf> {
    if setup == Setup::Existing || existing(path)?.is_some() {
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

fn acquire(path: &Path, access: Access, setup: Setup) -> io::Result<(PathBuf, Ownership)> {
    if setup == Setup::Provision
        && let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)?;
    }
    let database = canonical_database(path, setup)?;
    let sidecar = lock_path(&database);
    if let Some(metadata) = existing(&sidecar)? {
        regular(&metadata)?;
    }
    // Never truncate or unlink: another opener must contend on this inode
    // even if its handle was opened before the current owner released it.
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(setup == Setup::Provision)
        .truncate(false)
        .open(&sidecar)?;
    match access {
        Access::Shared => file.try_lock_shared(),
        Access::Host | Access::Ordinary => file.try_lock(),
    }
    .map_err(|error| match error {
        TryLockError::WouldBlock => io::Error::new(ErrorKind::WouldBlock, "SQLite store in use"),
        TryLockError::Error(error) => error,
    })?;
    let descriptor = Descriptor(file);
    let held = descriptor.0.metadata()?;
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
    if database != canonical_database(path, setup)? {
        return Err(invalid());
    }
    Ok((
        database,
        Ownership {
            guard: Some((access, Arc::new(descriptor))),
        },
    ))
}

#[cfg(test)]
#[path = "../tests/unit/ownership.rs"]
mod tests;
