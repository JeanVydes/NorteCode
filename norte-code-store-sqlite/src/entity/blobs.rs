//! Attachment bytes, keyed by their content id.

use sea_orm::entity::prelude::*;

/// The `blobs` table.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "blobs")]
pub struct Model {
    /// The content id, as text.
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: String,
    /// The bytes.
    pub bytes: Vec<u8>,
}

/// No relation is declared.
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
