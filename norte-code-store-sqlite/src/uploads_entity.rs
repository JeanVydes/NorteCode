//! `raep_uploads` as a `SeaORM` entity.
//!
//! The index lives in the session database and is written by the upload index
//! in [`crate::host::uploads_sqlite`]. It is declared here, beside the store's
//! other entities, so the whole schema of that file is described in one place.

use sea_orm::entity::prelude::*;

/// The `raep_uploads` table.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "raep_uploads")]
pub struct Model {
    /// The upload id handed to the client.
    #[sea_orm(primary_key, auto_increment = false)]
    pub upload_id: String,
    /// The session that owns it.
    pub session_id: String,
    /// The client that uploaded it, when one claimed it.
    pub owner: Option<String>,
    /// The blob holding its bytes.
    pub blob_id: String,
    /// The media type.
    pub mime_type: String,
    /// Its size in bytes.
    pub bytes: i64,
    /// The digest of its bytes.
    pub sha256: String,
    /// When it stops being kept, in milliseconds.
    pub expires_at: i64,
    /// Whether a session references it.
    pub referenced: bool,
    /// Extra fields, as JSON.
    pub details: Option<String>,
}

/// No relation is declared: the index joins on ids by hand.
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
