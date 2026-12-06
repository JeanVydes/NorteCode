//! `session_node_owners`: which session a node belongs to.

use sea_orm::entity::prelude::*;

/// The `session_node_owners` table.
///
/// It lives beside the graph because a commit writes one row per new node, and
/// a delete walks it to find the nodes a session owns.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "session_node_owners")]
pub struct Model {
    /// The Norte session.
    #[sea_orm(primary_key, auto_increment = false)]
    pub session_id: String,
    /// One of its nodes.
    #[sea_orm(primary_key, auto_increment = false)]
    pub node_id: String,
}

/// No relation is declared.
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
