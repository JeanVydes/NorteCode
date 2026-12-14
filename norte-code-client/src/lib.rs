//! Norte Code projections and native RAEP 2 client operations.
//! Correlation, transport, ACKs and replay are owned by the upstream client.
#![forbid(unsafe_code)]

/// Domain summaries shared by presentation clients, not a transport.
#[path = "api/types.rs"]
pub mod api;
mod projection;
#[cfg(feature = "native")]
pub mod prompt;
mod received;
pub use projection::SessionProjection;
/// Typed validation for private, display-only controller records.
#[cfg(feature = "native")]
pub mod review;
mod upload;

pub use api::{
    CatalogDetail, CostReport, HealthStatus, Liveness, McpCatalog, PluginChange, PluginSummary,
    ProtocolInfo, Readiness, RemoteSessionStats, ServerInfo, ServerLimits, SkillCatalog,
    TelemetryQuery, ToolRule,
};
pub use norte_code_wire::{PublicTurnId, SessionSummary};
pub use received::{DecodedEvent, ReceivedEvent, ReceivedKind};
pub use upload::{input_part_kind, mime_of_path, modality_of, modality_word, upload_part};
/// Converts a session summary into the protocol's session info shape.
#[must_use]
pub fn into_session_info(summary: SessionSummary) -> norte_code_wire::SessionInfo {
    norte_code_wire::SessionInfo {
        session: norte_code_wire::SessionKey::new(summary.session_id),
        title: summary.title,
        title_source: summary.title_source,
        provider: None,
        model: None,
        created_at: None,
        updated_at: None,
        last_activity_at: summary.last_activity_at.and_then(|milliseconds| {
            chrono::DateTime::from_timestamp_millis(milliseconds).map(|moment| moment.to_rfc3339())
        }),
        turn_count: None,
        phase: norte_code_wire::Phase::Idle,
        reasoning: None,
        parent: None,
        archived: summary.archived,
    }
}

/// Read domain history from a stored page, preserving every item's provenance.
/// This does not accept or interpret a protocol envelope.
///
/// # Errors
/// Returns a shape error for a malformed domain page.
pub fn history_items(
    payload: &serde_json::Value,
) -> Result<Vec<norte_code_wire::HistoryItem>, serde_json::Error> {
    serde_json::from_value::<norte_code_wire::HistoryPagePayload>(payload.clone())
        .map(|page| page.into_page().items)
}

#[cfg(test)]
#[path = "../tests/flows/session_creation.rs"]
mod session_creation;

#[cfg(test)]
#[path = "../tests/unit/history.rs"]
mod history_tests;
