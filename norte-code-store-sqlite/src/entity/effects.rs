//! The effect journal: what a tool call started and whether it finished.

use sea_orm::entity::prelude::*;

/// The `effects` table.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "effects")]
pub struct Model {
    /// The Norte session the call belongs to.
    #[sea_orm(primary_key, auto_increment = false)]
    pub session: String,
    /// The call that started.
    #[sea_orm(primary_key, auto_increment = false)]
    pub call_id: String,
    /// The tool that started.
    pub tool: String,
    /// `intent` while it runs, `done` once it returned.
    pub status: EffectStatus,
    /// The process epoch that wrote the row.
    pub epoch: String,
    /// Whether the call returned an error, once it finished.
    pub is_error: Option<bool>,
    /// When the row last changed, as RFC 3339.
    pub updated_at: String,
}

/// No relation is declared.
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}

/// Whether a journaled call is still running or returned.
///
/// The column holds a word, but the word is a closed set: a reader that only
/// knows `intent` and `done` should be made to handle a third state when one is
/// added, not silently ignore it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, EnumIter, DeriveActiveEnum)]
#[sea_orm(rs_type = "String", db_type = "Text")]
pub enum EffectStatus {
    /// The call started and has not returned.
    #[sea_orm(string_value = "intent")]
    Intent,
    /// The call returned.
    #[sea_orm(string_value = "done")]
    Done,
}
