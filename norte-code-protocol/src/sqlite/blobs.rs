//! Attachment bytes, keyed by their content id.

use super::{BlobId, BlobStore, Error, Fault, Result, SqliteStore, async_trait};
use crate::entity::blobs;
use sea_orm::{ActiveModelTrait, EntityTrait, Set};

#[async_trait]
impl BlobStore for SqliteStore {
    async fn put(&self, bytes: &[u8]) -> Result<BlobId> {
        let id = BlobId::of(bytes);
        // A blob is content-addressed, so a second put of the same bytes has
        // nothing to write.
        if !self.contains(id).await? {
            blobs::ActiveModel {
                id: Set(id.to_string()),
                bytes: Set(bytes.to_vec()),
            }
            .insert(&self.db)
            .await
            .map_err(Fault::from)?;
        }
        Ok(id)
    }

    async fn get(&self, id: BlobId) -> Result<Vec<u8>> {
        let row = blobs::Entity::find_by_id(id.to_string())
            .one(&self.db)
            .await
            .map_err(Fault::from)?;
        row.map(|row| row.bytes).ok_or(Error::BlobNotFound(id))
    }

    async fn contains(&self, id: BlobId) -> Result<bool> {
        let found = blobs::Entity::find_by_id(id.to_string())
            .one(&self.db)
            .await
            .map_err(Fault::from)?;
        Ok(found.is_some())
    }
}
