use crate::{
    AgentChange, CanonicalRetryState, CatalogUpdatedDetails, ReasoningDowngradedEvent,
    SkillsUpdatedDetails,
};
use serde_json::Value;

/// A canonical `session_created` payload.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct CanonicalSessionCreated {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// The `title` value.
    pub title: Option<String>,
}

/// Replay range and completeness reported when a session is attached.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct ReplayMeta {
    /// First sequence number in the replay, when any was sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_seq: Option<u64>,
    /// Last sequence number in the replay, when any was sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_seq: Option<u64>,
    /// Whether the replay window omitted earlier events.
    #[serde(default)]
    pub truncated: bool,
}

impl ReplayMeta {
    /// A window of the frames after `after`, ending at `to_seq`.
    ///
    /// It starts right after the sequence the client already has, so the two
    /// numbers always describe one contiguous window.
    #[must_use]
    pub fn after(after: u64, to_seq: u64, truncated: bool) -> Self {
        Self {
            from_seq: Some(after.saturating_add(1)),
            to_seq: Some(to_seq),
            truncated,
        }
    }
}

/// The session snapshot sent with the attach response.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct SessionAttachedPayload {
    /// Whether attaching created the session.
    pub created: bool,
    /// Whether this client can control the session.
    pub mode: raep_types::AttachMode,
    /// The client identity assigned by the host.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    /// The latest session event sequence number.
    pub last_seq: u64,
    /// Replay window metadata.
    pub replay: ReplayMeta,
    /// Capabilities negotiated for this connection.
    pub negotiated_capabilities: Vec<crate::ServerCapability>,
    /// The effective agent serving this session.
    pub agent: crate::AgentSummary,
    /// The turn active when the client attached, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_turn: Option<crate::ActiveTurnInfo>,
}

impl Default for SessionAttachedPayload {
    fn default() -> Self {
        Self {
            created: false,
            mode: raep_types::AttachMode::Controller,
            client_id: None,
            last_seq: 0,
            replay: ReplayMeta::default(),
            negotiated_capabilities: Vec::new(),
            agent: crate::AgentSummary::default(),
            active_turn: None,
        }
    }
}

/// A canonical `session_list` payload.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct CanonicalSessionList {
    #[serde(default)]
    /// The `sessions` value.
    pub sessions: Vec<crate::SessionInfo>,
}

/// A canonical `session_forked` payload.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct CanonicalSessionForked {
    #[serde(rename = "from_session_id")]
    /// The `from` value.
    pub from: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// The `from_turn_id` value.
    pub from_turn_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// The `title` value.
    pub title: Option<String>,
}

/// A canonical `turn_started` payload.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct CanonicalTurnStarted {
    /// The `turn` value.
    pub turn: u64,
}

/// A canonical `attachment_state` payload.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct CanonicalAttachmentState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// The `client_id` value.
    pub client_id: Option<String>,
    #[serde(default)]
    /// The `revoked` value.
    pub revoked: bool,
    /// The `mode` value.
    pub mode: raep_types::AttachMode,
    #[serde(default)]
    /// The `active_turn` value.
    pub active_turn: Option<crate::ActiveTurnInfo>,
}

/// A canonical `session_phase_changed` payload.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct CanonicalSessionPhaseChanged {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// The `turn` value.
    pub turn: Option<u64>,
    /// The `phase` value.
    pub phase: crate::Phase,
}

/// A canonical `token_delta` payload.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct CanonicalTokenDelta {
    /// The `turn` value.
    pub turn: u64,
    /// The `delta` value.
    pub delta: crate::Delta,
}

/// A canonical `committed` payload.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct CanonicalCommitted {
    /// The `turn` value.
    pub turn: u64,
    /// The `version` value.
    pub version: u64,
}

/// A canonical `history_message` payload.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct CanonicalHistoryMessage {
    /// The `index` value.
    pub index: u64,
    /// The `role` value.
    pub role: crate::MessageRole,
    /// The `kind` value.
    pub kind: crate::ReplayedKind,
    /// The `text` value.
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// The `call_id` value.
    pub call_id: Option<String>,
}

/// A canonical `session_todos` payload.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct CanonicalSessionTodos {
    /// The `todos` value.
    pub todos: Vec<crate::TodoInfo>,
}

/// A canonical `plan_list` payload.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct CanonicalPlanList {
    #[serde(default)]
    /// The `plans` value.
    pub plans: Vec<crate::PlanSummary>,
}

/// A canonical `tool_call_started` payload.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct CanonicalToolCallStarted {
    /// The `turn` value.
    pub turn: u64,
    /// The `call_id` value.
    pub call_id: String,
    /// The `tool` value.
    pub tool: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// The `arguments` value.
    pub arguments: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// The `source` value.
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// The `origin` value.
    pub origin: Option<crate::payload::PluginToolOrigin>,
}

/// A canonical `job_progress_delta` payload.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct CanonicalJobProgressDelta {
    /// The `turn` value.
    pub turn: u64,
    /// The `call_id` value.
    pub call_id: String,
    /// The `tool` value.
    pub tool: String,
    /// The `stream` value.
    pub stream: crate::OutputStream,
    /// The `text` value.
    pub text: String,
    #[serde(default)]
    /// The `last` value.
    pub last: bool,
}

/// A canonical `tool_call_finished` payload.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct CanonicalToolCallFinished {
    /// The `turn` value.
    pub turn: u64,
    /// The `call_id` value.
    pub call_id: String,
    /// The `tool` value.
    pub tool: String,
    /// The `is_error` value.
    pub is_error: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// The `error` value.
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// The `output` value.
    pub output: Option<String>,
    /// The `truncated` value.
    pub truncated: bool,
    /// The `detached` value.
    pub detached: bool,
    /// The `duration_ms` value.
    pub duration_ms: u64,
}

/// A canonical `output_part_started` payload.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct CanonicalOutputPartStarted {
    /// The `turn` value.
    pub turn: u64,
    /// The `part_id` value.
    pub part_id: String,
    /// The `index` value.
    pub index: u32,
    /// The `modality` value.
    pub modality: crate::Modality,
    #[serde(default)]
    /// The `mime_type` value.
    pub mime_type: Option<String>,
    /// The `streamed` value.
    pub streamed: bool,
    #[serde(default)]
    /// The `bytes_expected` value.
    pub bytes_expected: Option<u64>,
}

/// A canonical `output_part_finished` payload.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct CanonicalOutputPartFinished {
    /// The `turn` value.
    pub turn: u64,
    /// The `part_id` value.
    pub part_id: String,
    /// The `index` value.
    pub index: u32,
    /// The `modality` value.
    pub modality: crate::Modality,
    #[serde(default)]
    /// The `bytes` value.
    pub bytes: u64,
    #[serde(default)]
    /// The `sha256` value.
    pub sha256: String,
    #[serde(default)]
    /// The `blob` value.
    pub blob: Option<String>,
    #[serde(default)]
    /// The `error` value.
    pub error: Option<String>,
}

/// A canonical `request_completed` payload.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct CanonicalRequestCompleted {
    /// The `turn` value.
    pub turn: u64,
    /// The `index` value.
    pub index: u64,
    /// The `usage` value.
    pub usage: crate::Usage,
    #[serde(default)]
    /// The `cost_usd` value.
    pub cost_usd: Option<f64>,
    /// The `truncated` value.
    pub truncated: bool,
    /// The `duration_ms` value.
    pub duration_ms: u64,
    #[serde(default)]
    /// The `first_token_ms` value.
    pub first_token_ms: Option<u64>,
    #[serde(default)]
    /// The `tokens_per_second` value.
    pub tokens_per_second: Option<f64>,
    /// The `cache_hit` value.
    pub cache_hit: bool,
    /// The `tools` value.
    pub tools: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// The `provider` value.
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// The `model` value.
    pub model: Option<String>,
}

/// A canonical `user_input_accepted` payload.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct CanonicalUserInputAccepted {
    /// The `ids` value.
    pub ids: Vec<String>,
    /// The `messages` value.
    pub messages: Vec<String>,
}

/// A canonical `provider_retry` payload.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct CanonicalProviderRetry {
    /// The `state` value.
    pub state: CanonicalRetryState,
    /// The `turn` value.
    pub turn: u64,
    /// The `attempt` value.
    pub attempt: u32,
    #[serde(default)]
    /// The `delay_ms` value.
    pub delay_ms: Option<u64>,
    #[serde(default)]
    /// The `reason` value.
    pub reason: Option<String>,
}

/// A canonical `agent_changed` payload.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct CanonicalAgentChanged {
    /// The `change` value.
    pub change: AgentChange,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// The `provider` value.
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// The `model` value.
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// The `details` value.
    pub details: Option<AgentChangeDetails>,
}

/// Typed details carried by the corresponding agent change.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
pub enum AgentChangeDetails {
    /// The requested reasoning setting was lowered.
    ReasoningDowngraded(ReasoningDowngradedEvent),
    /// The provider catalogue was reloaded.
    CatalogUpdated(CatalogUpdatedDetails),
    /// Installed skills were rescanned.
    SkillsUpdated(SkillsUpdatedDetails),
}
