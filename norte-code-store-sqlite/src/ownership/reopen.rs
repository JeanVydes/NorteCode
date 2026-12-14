//! Existing host stores only. Provisioning and journal admission are separate.

use super::{Access, Setup, existing, guarded_options, offload};
use crate::{SqliteError, SqliteStore, entity, uploads_entity};
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DbErr, EntityTrait, QuerySelect,
    QueryTrait, Statement,
};
use std::{io, path::Path};

impl SqliteStore {
    /// Reopens an already provisioned, exclusively owned host store.
    ///
    /// Neither creates the directory, lock or database nor runs migrations.
    /// This is a read-write connection: `SQLite` may still manage its own
    /// `-wal` and `-shm` files. Journal validation and reconciliation checks
    /// remain the caller's responsibility before admitting work.
    ///
    /// # Errors
    ///
    /// Returns [`SqliteError`] on contention, missing files, non-WAL mode,
    /// a failed host schema probe or a pending legacy upload migration.
    pub async fn reopen_for_host(path: impl AsRef<Path>) -> Result<Self, SqliteError> {
        let path = path.as_ref();
        let (options, ownership) = guarded_options(path, Access::Host, Setup::Existing).await?;
        let store = Self::pool(options, ownership).await?;
        check_schema(&store.db).await?;
        let receipt = store
            .db
            .query_one_raw(sql("SELECT id FROM main.raep_asset_migration WHERE id = 1"))
            .await?;
        if receipt.is_none() {
            // The provisioning path looks beside the requested name, even
            // when it points to a database in a different directory.
            let legacy = path.with_extension("uploads.db");
            let pending = offload(move || existing(&legacy))
                .await
                .map_err(io::Error::other)??;
            if pending.is_some() {
                return Err(DbErr::Custom("pending legacy upload migration".into()).into());
            }
        }
        Ok(store)
    }
}

fn sql(statement: &str) -> Statement {
    Statement::from_string(DatabaseBackend::Sqlite, statement)
}

fn fields<E: EntityTrait>() -> Statement {
    E::find().limit(0).build(DatabaseBackend::Sqlite)
}

// Check the actual columns used by the ports without reading any user
// rows. This is a startup compatibility probe, not an integrity audit.
async fn check_schema(db: &DatabaseConnection) -> Result<(), DbErr> {
    let mode = db
        .query_one_raw(sql("PRAGMA main.journal_mode"))
        .await?
        .ok_or_else(|| DbErr::Custom("missing journal mode".into()))?
        .try_get_by_index::<String>(0)?;
    if !mode.eq_ignore_ascii_case("wal") {
        return Err(DbErr::Custom("host requires existing WAL mode".into()));
    }
    for statement in [
        fields::<entity::sessions::Entity>(),
        fields::<entity::nodes::Entity>(),
        fields::<entity::blobs::Entity>(),
        fields::<entity::logical_sessions::Entity>(),
        fields::<entity::settings::Entity>(),
        fields::<entity::effects::Entity>(),
        fields::<entity::costs::Entity>(),
        fields::<entity::requests::Entity>(),
        fields::<entity::session_node_owners::Entity>(),
        fields::<entity::session_compactions::Entity>(),
        fields::<uploads_entity::Entity>(),
        sql("SELECT session_id, owner FROM main.raep_session_owners LIMIT 0"),
        sql("SELECT blob_id, owner FROM main.raep_global_artifacts LIMIT 0"),
        sql("SELECT session_id, seq, frame FROM main.replay_frames LIMIT 0"),
        sql("SELECT session_id, bytes FROM main.replay_usage LIMIT 0"),
        sql("SELECT node_id, blob_id FROM main.media_blob_parts LIMIT 0"),
        sql("SELECT session_id, blob_id FROM main.pending_steer_blobs LIMIT 0"),
    ] {
        db.query_one_raw(statement).await?;
    }
    // An owner must be unique per session; the replay byte ceiling relies
    // on both accounting triggers. Never recreate any of them on reopen.
    let checks = sql(
        "SELECT 1 WHERE
         (SELECT count(*) FROM main.sqlite_schema WHERE type='trigger'
            AND tbl_name='replay_frames' AND name IN ('replay_usage_insert','replay_usage_delete')) = 2
         AND (SELECT count(*) FROM pragma_table_info('raep_session_owners') WHERE pk > 0) = 1
         AND EXISTS (SELECT 1 FROM pragma_table_info('raep_session_owners')
            WHERE name='session_id' AND pk=1)",
    );
    if db.query_one_raw(checks).await?.is_none() {
        return Err(DbErr::Custom("incomplete host storage schema".into()));
    }
    Ok(())
}
