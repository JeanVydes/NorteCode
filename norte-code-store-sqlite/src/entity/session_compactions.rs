//! Which session a compacted one came from.

use sea_orm::entity::prelude::*;

/// The `session_compactions` table.
///
/// A delete walks it backwards: forgetting a session also forgets the earlier
/// ones it was compacted from, unless another session still points at them.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "session_compactions")]
pub struct Model {
    /// The session that was compacted.
    #[sea_orm(primary_key, auto_increment = false)]
    pub session_id: String,
    /// The session it came from.
    pub previous_session_id: String,
}

/// No relation is declared: the chain is walked by id, in the delete.
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
