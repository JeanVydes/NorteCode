//! The cost ledger.

use sea_orm::entity::prelude::*;

/// The `costs` table.
#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "costs")]
pub struct Model {
    /// The logical session key.
    #[sea_orm(primary_key, auto_increment = false)]
    pub session: String,
    /// The index of the request inside the session.
    #[sea_orm(primary_key, auto_increment = false)]
    pub request_index: i64,
    /// The turn the request belonged to.
    pub turn: i64,
    /// The model id.
    pub model: String,
    /// Prompt tokens.
    pub input_tokens: Option<i64>,
    /// Answer tokens.
    pub output_tokens: Option<i64>,
    /// Reasoning tokens.
    pub reasoning_tokens: Option<i64>,
    /// Prompt tokens served from cache.
    pub cache_read_tokens: Option<i64>,
    /// Prompt tokens written to cache.
    pub cache_write_tokens: Option<i64>,
    /// The reported cost, in USD.
    pub cost_usd: Option<f64>,
    /// When the row was written, as RFC 3339.
    pub recorded_at: String,
}

/// No relation is declared.
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
