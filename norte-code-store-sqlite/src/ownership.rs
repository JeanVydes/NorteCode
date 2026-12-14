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

mod reopen;
#[cfg(any(test, feature = "session-journal"))]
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
            .field("exclusive", &matches!(self.guard, Some((Access::Host, _))))
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy)]
pub(super) enum Access {
    Shared,
    Host,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Setup {
    Provision,
    Existing,
    Fresh,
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

    /// Create only in a new, empty, stable private directory supplied by the host.
    /// Never imports adjacent data or adopts a partially initialized deployment.
    /// The caller must still initialize the session journal before serving.
    ///
    /// # Errors
    /// Refuses existing entries, unsafe paths, a failed lock or any setup error.
    /// A failed attempt may leave an incomplete directory; do not retry in it.
    #[cfg(any(test, feature = "session-journal"))]
    pub async fn create_for_host(path: impl AsRef<Path>) -> Result<Self, SqliteError> {
        let (options, ownership) =
            guarded_options(path.as_ref(), Access::Host, Setup::Fresh).await?;
        let store = Self::pool(options, ownership).await?.configure().await?;
        crate::creation::initialize(&store.db).await?;
        Ok(store)
    }

    // One connection: SQLite allows one writer. Both startup paths keep
    // the lock before connection and retain it alongside the same pool.
    pub(super) async fn pool(
        mut options: sea_orm::ConnectOptions,
        ownership: Ownership,
    ) -> Result<Self, SqliteError> {
        options.max_connections(1).sqlx_logging(false);
        let db = sea_orm::Database::connect(options).await?;
        Ok(Self {
            db,
            ownership,
            #[cfg(any(test, feature = "session-journal"))]
            creation_limits: crate::SessionCreationLimits::default(),
        })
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
        Setup::Existing | Setup::Fresh => "sqlite://?mode=rw",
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
    if setup == Setup::Fresh {
        let parent = path.parent().ok_or_else(invalid)?;
        if !path.is_absolute()
            || parent.canonicalize()?.as_os_str() != parent.as_os_str()
            || parent.read_dir()?.next().is_some()
        {
            return Err(invalid());
        }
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
        .create_new(setup == Setup::Fresh)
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
    if setup == Setup::Fresh {
        let mut options = OpenOptions::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options.write(true).create_new(true).open(&database)?;
        regular(&file.metadata()?)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let meta = file.metadata()?;
            if meta.uid() != database.parent().ok_or_else(invalid)?.metadata()?.uid()
                || meta.mode() & 0o7777 != 0o600
            {
                return Err(invalid());
            }
        }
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
