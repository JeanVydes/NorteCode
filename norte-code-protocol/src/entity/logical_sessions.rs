//! The client-facing session list.

use sea_orm::entity::prelude::*;

/// The `logical_sessions` table.
///
/// The columns exist for listing and filtering; `data` is the encoded session
/// and holds everything else, so a field added to the session needs no column.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "logical_sessions")]
pub struct Model {
    /// The stable client-facing key.
    #[sea_orm(primary_key, auto_increment = false)]
    pub key: String,
    /// The Norte session it maps to.
    pub norte: String,
    /// The user-visible title, when one was set.
    pub title: Option<String>,
    /// The provider that served the session.
    pub provider: String,
    /// The model id the session last used.
    pub model: String,
    /// When the session was created, as RFC 3339.
    pub created_at: String,
    /// The last phase observed.
    pub phase: String,
    /// Host counters, as JSON.
    pub stats: String,
    /// The encoded session.
    pub data: String,
}

/// No relation is declared.
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}

/// Parse the stored `norte_code_wire::Phase` column through its enum.
impl Model {
    /// The phase as the protocol names it.
    ///
    /// # Errors
    ///
    /// Returns the parse error when the column holds a word this build does
    /// not know.
    pub fn phase(&self) -> serde_json::Result<norte_code_wire::Phase> {
        serde_json::from_value(serde_json::Value::String(self.phase.clone()))
    }
}
