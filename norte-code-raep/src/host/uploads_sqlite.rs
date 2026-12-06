use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait, QueryFilter, Set, Statement,
    sea_query::ExprTrait,
};

use super::uploads_entity::{self, Entity as Uploads};
use super::{
    ArtifactRef, ArtifactStore, HashMap, HostError, UploadIndex, UploadRecord, now_millis,
};
use async_trait::async_trait;

/// `SeaORM`-backed index sharing the production session database.
///
/// It writes through the same connection the session store uses, so an upload,
/// the session row it belongs to and the blob it points at are one transaction
/// over one file instead of a second connection racing the first.
pub struct SqliteUploadIndex {
    db: DatabaseConnection,
}

impl SqliteUploadIndex {
    /// Opens an index on a database initialized by the session store.
    #[must_use]
    pub fn open(db: DatabaseConnection) -> Self {
        Self { db }
    }

    /// Loads persisted session owners before the host accepts requests.
    ///
    /// # Errors
    ///
    /// Returns a storage error if the ownership index cannot be read.
    pub async fn session_owners(&self) -> Result<HashMap<String, String>, HostError> {
        let rows = self
            .db
            .query_all_raw(Statement::from_string(
                self.db.get_database_backend(),
                "SELECT session_id, owner FROM raep_session_owners".to_owned(),
            ))
            .await
            .map_err(artifact)?;
        rows.into_iter()
            .map(|row| {
                let session: String = row.try_get("", "session_id").map_err(artifact)?;
                let owner: String = row.try_get("", "owner").map_err(artifact)?;
                Ok((session, owner))
            })
            .collect()
    }

    /// Runs one statement and returns how many rows it changed.
    async fn execute(&self, sql: &str, values: Vec<sea_orm::Value>) -> Result<u64, HostError> {
        self.db
            .execute_raw(Statement::from_sql_and_values(
                self.db.get_database_backend(),
                sql,
                values,
            ))
            .await
            .map(|result| result.rows_affected())
            .map_err(artifact)
    }

    /// Reads one boolean `EXISTS(...)` query.
    async fn exists(&self, sql: &str, values: Vec<sea_orm::Value>) -> Result<bool, HostError> {
        let row = self
            .db
            .query_one_raw(Statement::from_sql_and_values(
                self.db.get_database_backend(),
                sql,
                values,
            ))
            .await
            .map_err(artifact)?
            .ok_or_else(|| HostError::Artifact("the query returned no row".to_owned()))?;
        row.try_get_by_index::<bool>(0).map_err(artifact)
    }
}

/// The error the upload index reports for a storage failure.
fn artifact(error: impl std::fmt::Display) -> HostError {
    HostError::Artifact(error.to_string())
}

/// The outcome of a transaction, with its commit error unwrapped.
fn transaction_result(
    result: Result<(), sea_orm::TransactionError<HostError>>,
) -> Result<(), HostError> {
    result.map_err(|error| match error {
        sea_orm::TransactionError::Connection(error) => artifact(error),
        sea_orm::TransactionError::Transaction(error) => error,
    })
}

#[async_trait]
impl UploadIndex for SqliteUploadIndex {
    async fn insert(&self, record: UploadRecord) -> Result<(), HostError> {
        let model = record.into_model()?;
        Uploads::insert(model)
            .exec(&self.db)
            .await
            .map(|_| ())
            .map_err(artifact)
    }

    async fn store(
        &self,
        _: &dyn ArtifactStore,
        record: UploadRecord,
        bytes: &[u8],
    ) -> Result<(), HostError> {
        let blob_id = record.blob_id.clone();
        let session_id = record.session_id.clone();
        let model = record.into_model()?;
        let bytes = bytes.to_vec();
        let db = self.db.clone();
        let result = db
            .transaction_async(async |transaction| -> Result<(), HostError> {
                transaction
                    .execute_raw(Statement::from_sql_and_values(
                        transaction.get_database_backend(),
                        "INSERT OR IGNORE INTO blobs (id, bytes) VALUES (?1, ?2)",
                        vec![blob_id.clone().into(), bytes.into()],
                    ))
                    .await
                    .map_err(artifact)?;
                let exists = transaction
                    .query_one_raw(Statement::from_sql_and_values(
                        transaction.get_database_backend(),
                        "SELECT EXISTS(SELECT 1 FROM logical_sessions WHERE key = ?1)",
                        vec![session_id.into()],
                    ))
                    .await
                    .map_err(artifact)?;
                let found = exists
                    .and_then(|row| row.try_get_by_index::<bool>(0).ok())
                    .unwrap_or(false);
                if !found {
                    return Err(HostError::Artifact("session not found".to_owned()));
                }
                Uploads::insert(model)
                    .exec(transaction)
                    .await
                    .map_err(artifact)?;
                Ok(())
            })
            .await;
        transaction_result(result)
    }

    async fn claim_session(&self, session: &str, owner: &str) -> Result<(), HostError> {
        self.execute(
            "INSERT OR IGNORE INTO raep_session_owners (session_id, owner)
             SELECT key, ?2 FROM logical_sessions WHERE key = ?1",
            vec![session.to_owned().into(), owner.to_owned().into()],
        )
        .await
        .map(|_| ())
    }

    async fn store_global(
        &self,
        mime: &str,
        bytes: &[u8],
        owner: &str,
    ) -> Result<Option<ArtifactRef>, HostError> {
        let id = norte::BlobId::of(bytes).to_string();
        let reference = ArtifactRef {
            id: id.clone(),
            mime_type: mime.to_owned(),
            bytes: bytes.len() as u64,
        };
        let bytes = bytes.to_vec();
        let owner = owner.to_owned();
        let db = self.db.clone();
        let result = db.transaction_async(async |transaction| -> Result<(), HostError> {
                transaction
                    .execute_raw(Statement::from_sql_and_values(
                        transaction.get_database_backend(),
                        "INSERT OR IGNORE INTO blobs (id, bytes) VALUES (?1, ?2)",
                        vec![id.clone().into(), bytes.into()],
                    ))
                    .await
                    .map_err(artifact)?;
                transaction
                    .execute_raw(Statement::from_sql_and_values(
                        transaction.get_database_backend(),
                        "INSERT OR IGNORE INTO raep_global_artifacts (blob_id, owner) VALUES (?1, ?2)",
                        vec![id.clone().into(), owner.into()],
                    ))
                    .await
                    .map_err(artifact)?;
                Ok(())
        })
        .await;
        transaction_result(result)?;
        Ok(Some(reference))
    }

    async fn owns_global(&self, id: &str, owner: &str) -> Result<bool, HostError> {
        self.exists(
            "SELECT EXISTS(SELECT 1 FROM raep_global_artifacts WHERE blob_id = ?1 AND owner = ?2)",
            vec![id.to_owned().into(), owner.to_owned().into()],
        )
        .await
    }

    async fn for_session(
        &self,
        session: &str,
        owner: Option<&str>,
    ) -> Result<Vec<UploadRecord>, HostError> {
        let rows = Uploads::find()
            .filter(uploads_entity::Column::SessionId.eq(session))
            .filter(match owner {
                Some(owner) => uploads_entity::Column::Owner.eq(owner),
                None => uploads_entity::Column::Owner.is_null(),
            })
            .filter(
                uploads_entity::Column::Referenced
                    .eq(true)
                    .or(uploads_entity::Column::ExpiresAt.gt(now_millis())),
            )
            .all(&self.db)
            .await
            .map_err(artifact)?;
        rows.into_iter().map(UploadRecord::from_model).collect()
    }

    async fn delete_session(&self, _: &str) -> Result<(), HostError> {
        // The SQLite session store removes index rows and collects their blobs in its transaction.
        Ok(())
    }

    async fn get(&self, id: &str) -> Result<Option<UploadRecord>, HostError> {
        let row = Uploads::find_by_id(id.to_owned())
            .one(&self.db)
            .await
            .map_err(artifact)?;
        row.map(UploadRecord::from_model).transpose()
    }

    async fn mark_referenced(
        &self,
        session_id: &str,
        owner: Option<&str>,
        ids: &[String],
    ) -> Result<(), HostError> {
        let db = self.db.clone();
        let session_id = session_id.to_owned();
        let owner = owner.map(str::to_owned);
        let ids = ids.to_vec();
        let result = db
            .transaction_async(async |transaction| -> Result<(), HostError> {
                for id in ids {
                    let mut update = Uploads::update_many()
                        .col_expr(
                            uploads_entity::Column::Referenced,
                            sea_orm::sea_query::Expr::value(true),
                        )
                        .filter(uploads_entity::Column::UploadId.eq(id.clone()))
                        .filter(uploads_entity::Column::SessionId.eq(session_id.clone()))
                        .filter(
                            uploads_entity::Column::Referenced
                                .eq(true)
                                .or(uploads_entity::Column::ExpiresAt.gt(now_millis())),
                        );
                    update = match &owner {
                        Some(owner) => {
                            update.filter(uploads_entity::Column::Owner.eq(owner.clone()))
                        }
                        None => update.filter(uploads_entity::Column::Owner.is_null()),
                    };
                    let result = update.exec(transaction).await.map_err(artifact)?;
                    if result.rows_affected != 1 {
                        return Err(HostError::Artifact("upload not found".to_owned()));
                    }
                }
                Ok(())
            })
            .await;
        transaction_result(result)
    }

    async fn clear(&self) -> Result<(), HostError> {
        Uploads::delete_many()
            .exec(&self.db)
            .await
            .map(|_| ())
            .map_err(artifact)
    }
}

impl UploadRecord {
    /// The row this record writes.
    fn into_model(self) -> Result<uploads_entity::ActiveModel, HostError> {
        let details = self
            .details
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(artifact)?;
        Ok(uploads_entity::ActiveModel {
            upload_id: Set(self.id),
            session_id: Set(self.session_id),
            owner: Set(self.owner),
            blob_id: Set(self.blob_id),
            mime_type: Set(self.mime_type),
            bytes: Set(i64::try_from(self.bytes).unwrap_or(i64::MAX)),
            sha256: Set(self.sha256),
            expires_at: Set(self.expires_at),
            referenced: Set(self.referenced),
            details: Set(details),
        })
    }

    /// The record a stored row holds.
    fn from_model(model: uploads_entity::Model) -> Result<Self, HostError> {
        let details = model
            .details
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(artifact)?;
        Ok(Self {
            id: model.upload_id,
            session_id: model.session_id,
            owner: model.owner,
            blob_id: model.blob_id,
            mime_type: model.mime_type,
            bytes: u64::try_from(model.bytes).unwrap_or(0),
            sha256: model.sha256,
            expires_at: model.expires_at,
            referenced: model.referenced,
            details,
        })
    }
}
