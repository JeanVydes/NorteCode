//! One stored Norte session: its version and the JSON of the session itself.

use sea_orm::entity::prelude::*;

/// The `sessions` table.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "sessions")]
pub struct Model {
    /// The Norte session id, as text.
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: String,
    /// The compare-and-swap version.
    pub version: i64,
    /// The encoded session.
    pub data: String,
}

/// No relation is declared: the graph is walked by id, in the store.
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
