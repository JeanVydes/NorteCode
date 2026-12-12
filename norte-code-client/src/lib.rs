//! Transport-neutral client contract for Norte Code.
//!
//! The client is expressed in terms of `norte-code-wire` requests and events,
//! and it is the only place that turns RAEP frames into those events. Every
//! client — a native process or a wasm UI — decodes through [`decode_frame`]
//! and [`take_sse_events`]; only the transport differs, and that is the one
//! thing a platform has to supply.
//!
//! Implement [`AgentClient`] to supply a transport. Its operations return
//! [`ClientError`]; the native feature supplies the HTTP implementation.

#![forbid(unsafe_code)]

pub(crate) mod agent;
pub mod api;
pub(crate) mod canonical;
pub mod config;
pub(crate) mod decode;
pub(crate) mod error;
pub(crate) mod frame;
pub(crate) mod host_error;
mod received;
#[cfg(feature = "native")]
pub(crate) mod remote;
pub(crate) mod sse;
pub(crate) mod upload;

pub use agent::{AgentClient, EventStream, SessionSummary, into_session_info};
pub use api::{
    ApiError, CLIENT_NAME, CatalogDetail, CommandResponse, CostReport, CreateSessionRequest,
    Endpoint, HealthStatus, Liveness, McpCatalog, PluginChange, PluginSummary, PromptSubmission,
    ProtocolInfo, Readiness, RemoteError, RenameSessionRequest, RestClient, ServerInfo,
    ServerLimits, SkillCatalog, TelemetryQuery, ToolRule, now_millis,
};
pub use decode::{decode_frame, history_items};
pub use error::ClientError;
pub use host_error::HostError;
pub use raep_types::{AttachMode, TurnId};
pub use received::{DecodedEvent, ReceivedEvent, ReceivedKind};
#[cfg(feature = "native")]
pub use remote::{ApprovalReview, RemoteClient, RemoteSessionStats, SummaryReview};
pub use sse::take_sse_events;
pub use upload::{input_part_kind, mime_of_path, modality_of, modality_word, upload_part};

#[cfg(test)]
#[path = "../tests/unit/lib.rs"]
mod tests;
