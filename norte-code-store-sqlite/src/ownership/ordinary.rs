//! Ordinary startup must not migrate or repair a dedicated journal deployment.
//! This check is present even in builds without the optional journal adapter.
use super::{Access, JOURNAL_MARKER, Path, SqliteError, SqliteStore, open};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, DbErr, Statement};

impl SqliteStore {
    /// Open the ordinary host, excluding stores reserved for a session journal.
    /// The same exclusive lock and pool cover the check and subsequent migrations.
    /// This handle cannot initialize or open a journal.
    ///
    /// This cooperative check does not constrain older binaries or detect loss
    /// of all journal evidence (including restoring a pre-journal backup).
    /// Opening the database may still create lock files or `SQLite` sidecars.
    ///
    /// # Errors
    /// Fails on contention, journal evidence, or any inspection or setup error.
    pub async fn open_for_unjournaled_host(path: impl AsRef<Path>) -> Result<Self, SqliteError> {
        open(path.as_ref(), Access::Ordinary).await
    }
}

pub(super) async fn preflight(db: &DatabaseConnection) -> Result<(), DbErr> {
    let reserved = || DbErr::Custom("session journal requires a dedicated host".into());
    let query = |sql: &str| Statement::from_string(DatabaseBackend::Sqlite, sql);
    if db
        .query_one_raw(query(
            "SELECT 1 FROM main.sqlite_schema WHERE lower(name) GLOB 'raep_journal_*'
         OR lower(tbl_name) GLOB 'raep_journal_*' LIMIT 1",
        ))
        .await?
        .is_some()
    {
        return Err(reserved());
    }
    // A new or older database may not have settings at all. If present,
    // inspect the key regardless of the marker's version or value.
    if db
        .query_one_raw(query(
            "SELECT 1 FROM main.sqlite_schema WHERE lower(name) = 'settings' LIMIT 1",
        ))
        .await?
        .is_some()
        && db
            .query_one_raw(Statement::from_sql_and_values(
                DatabaseBackend::Sqlite,
                "SELECT 1 FROM main.settings WHERE key = ? LIMIT 1",
                [JOURNAL_MARKER.into()],
            ))
            .await?
            .is_some()
    {
        return Err(reserved());
    }
    Ok(())
}
