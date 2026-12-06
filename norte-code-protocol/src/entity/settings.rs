//! Configuration pairs.

use sea_orm::entity::prelude::*;

/// The `settings` table.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "settings")]
pub struct Model {
    /// The setting name.
    #[sea_orm(primary_key, auto_increment = false)]
    pub key: String,
    /// The setting value.
    pub value: String,
}

/// No relation is declared.
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
