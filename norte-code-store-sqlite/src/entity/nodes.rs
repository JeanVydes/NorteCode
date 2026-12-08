//! One node of the conversation graph.

use sea_orm::entity::prelude::*;

/// The `nodes` table.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "nodes")]
pub struct Model {
    /// Insertion order, used to keep children in the order they arrived.
    #[sea_orm(primary_key)]
    pub seq: i64,
    /// The node id, unique.
    pub id: String,
    /// The parent node id, when the node has one.
    pub parent: Option<String>,
    /// The encoded node.
    pub data: String,
}

/// No relation is declared: a parent is a column, not a foreign key.
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
