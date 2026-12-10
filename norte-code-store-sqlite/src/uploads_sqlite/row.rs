//! Conversions between a durable upload row and its typed receipt.
use super::{index, uploads_entity};
use norte_code_core::uploads::{ArtifactDetails, UploadError, UploadRecord};
use sea_orm::Set;

/// Maps an upload record to and from its stored row.
pub trait UploadRow: Sized {
    /// The row this record writes.
    ///
    /// # Errors
    ///
    /// Returns [`UploadError::Corrupt`] when a field cannot be encoded.
    fn into_model(self) -> Result<uploads_entity::ActiveModel, UploadError>;

    /// The record a stored row holds.
    ///
    /// # Errors
    ///
    /// Returns [`UploadError::Corrupt`] when a stored value cannot be read.
    fn from_model(model: uploads_entity::Model) -> Result<Self, UploadError>;
}

impl UploadRow for UploadRecord {
    fn into_model(self) -> Result<uploads_entity::ActiveModel, UploadError> {
        let id = self.id.clone();
        let details = self
            .details
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(index)?;
        Ok(uploads_entity::ActiveModel {
            upload_id: Set(self.id),
            session_id: Set(self.session_id),
            owner: Set(self.owner),
            blob_id: Set(self.blob_id),
            mime_type: Set(self.mime_type),
            bytes: Set(
                i64::try_from(self.bytes).map_err(|error| UploadError::Corrupt {
                    id: id.clone(),
                    reason: error.to_string(),
                })?,
            ),
            sha256: Set(self.sha256),
            expires_at: Set(self.expires_at),
            referenced: Set(self.referenced),
            details: Set(details),
        })
    }

    fn from_model(model: uploads_entity::Model) -> Result<Self, UploadError> {
        let id = model.upload_id.clone();
        let bytes = u64::try_from(model.bytes).map_err(|error| UploadError::Corrupt {
            id: id.clone(),
            reason: error.to_string(),
        })?;
        let details: Option<ArtifactDetails> = model
            .details
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(|error| UploadError::Corrupt {
                id,
                reason: error.to_string(),
            })?;
        Ok(Self {
            id: model.upload_id,
            session_id: model.session_id,
            owner: model.owner,
            blob_id: model.blob_id,
            mime_type: model.mime_type,
            bytes,
            sha256: model.sha256,
            expires_at: model.expires_at,
            referenced: model.referenced,
            details,
        })
    }
}
