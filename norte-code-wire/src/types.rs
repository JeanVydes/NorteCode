//! Wire-supporting types for the Norte Code protocol.
//!
//! Re-exported from the crate root; nothing here is Norte-specific.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::HistoryItemKind;

/// A stable identifier of a logical Norte Code session.
///
/// It is Norte Code's own id, not the engine's: a compaction replaces the
/// underlying Norte session while the logical id stays the same.
#[derive(
    Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(transparent)]
#[schemars(transparent)]
pub struct SessionKey(String);

impl SessionKey {
    /// Wraps `id`.
    #[must_use]
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    /// The id as a string slice.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for SessionKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A session as the client sees it.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionInfo {
    /// The logical id.
    pub session: SessionKey,
    /// The label.
    pub title: Option<String>,
    /// Who named the session.
    #[serde(default)]
    pub title_source: crate::SessionTitleSource,
    /// The provider that serves the model in use.
    ///
    /// Its own field and not half of a `provider/model` string: a model id may
    /// carry slashes of its own, so the two are never written as one to be
    /// taken apart again.
    pub provider: Option<String>,
    /// The model id in use.
    pub model: Option<String>,
    /// When it was created, as RFC 3339.
    pub created_at: Option<String>,
    /// When it last finished a turn, as RFC 3339. Missing when it has
    /// never completed one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    /// When a client last attached or sent work to the session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_activity_at: Option<String>,
    /// How many turns it has run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_count: Option<u64>,
    /// Where it currently is.
    pub phase: Phase,
    /// The session-wide reasoning override, when one is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<Reasoning>,
    /// The client key of the parent, when this session is a subagent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<SessionKey>,
    /// Whether the session has been archived after inactivity.
    #[serde(default)]
    pub archived: bool,
}

/// One MCP server visible to the service.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpInfo {
    /// Configuration name.
    pub name: String,
    /// Command label.
    pub command: String,
    /// Published tool names.
    pub tools: Vec<String>,
    /// Tools filtered by configuration.
    pub filtered: Vec<String>,
    /// Whether its tools are enabled.
    pub active: bool,
}

/// An MCP server that could not be started.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpFailure {
    /// Configuration name.
    pub name: String,
    /// Startup failure.
    pub reason: String,
}

/// The `data` of an `mcp_list` service payload.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpListData {
    /// Connected servers.
    #[serde(default)]
    pub servers: Vec<McpInfo>,
    /// Servers that failed to start.
    #[serde(default)]
    pub failures: Vec<McpFailure>,
}

/// One task in a session's list, as a client renders it.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TodoInfo {
    /// What the task says, as the model wrote it.
    pub content: String,
    /// Where it stands.
    pub status: TodoStatus,
}

/// The state of one task.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TodoStatus {
    /// Not started.
    Pending,
    /// Being worked on.
    InProgress,
    /// Done.
    Completed,
}

/// Which output stream a tool's progress chunk came from.
///
/// The wire's own name for the two streams Norte carries, plus a fallback for
/// a stream a future Norte build may add: a stream this build does not know
/// is reported rather than dropped or panicked on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputStream {
    /// Standard output.
    #[default]
    Stdout,
    /// Standard error.
    Stderr,
    /// A stream this build does not know by name.
    Other,
}

/// Who spoke, as a client renders a replayed message.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageRole {
    /// The human.
    User,
    /// The model.
    Assistant,
    /// A tool result.
    Tool,
    /// A system message.
    System,
    /// A developer message.
    Developer,
    /// A role this build does not know by name.
    Unknown,
}

impl MessageRole {
    /// The name a history payload writes for this speaker.
    ///
    /// A system, developer or unknown message is one event of the host's own,
    /// so all three read as `system_event`.
    #[must_use]
    pub const fn history_label(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Assistant => "assistant",
            Self::Tool => "tool",
            Self::System | Self::Developer | Self::Unknown => "system_event",
        }
    }

    /// The kind of history item a text part of this speaker is.
    #[must_use]
    pub const fn history_item(self) -> HistoryItemKind {
        match self {
            Self::User => HistoryItemKind::User,
            Self::Assistant => HistoryItemKind::Assistant,
            Self::Tool => HistoryItemKind::Tool,
            Self::System | Self::Developer | Self::Unknown => HistoryItemKind::SystemEvent,
        }
    }
}

impl fmt::Display for MessageRole {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::User => "user",
            Self::Assistant => "assistant",
            Self::Tool => "tool",
            Self::System => "system",
            Self::Developer => "developer",
            Self::Unknown => "unknown",
        })
    }
}

/// Why a compaction started.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CompactionReason {
    /// Requested by a person.
    Manual,
    /// Triggered by the context threshold.
    #[default]
    Threshold,
}

impl fmt::Display for CompactionReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Manual => "manual",
            Self::Threshold => "threshold",
        })
    }
}

/// One installed Agent Skill, as a client sees it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkillInfo {
    /// The validated name, equal to its directory name.
    pub name: String,
    /// What the skill does and when to use it.
    pub description: String,
    /// The skill directory.
    pub root: String,
    /// Tools the skill declares as pre-approved, when the host honors them.
    pub allowed_tools: Vec<String>,
}

/// The reasoning controls a model declares.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReasoningInfo {
    /// Whether the model reasons at all.
    pub supported: bool,
    /// Whether reasoning may be turned off.
    pub can_disable: bool,
    /// The effort names the host may offer, in Norte's spelling.
    pub efforts: Vec<String>,
    /// Whether a token budget is accepted.
    pub supports_budget: bool,
    /// The largest accepted budget.
    pub max_budget: Option<u32>,
}

/// Where a session currently is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Phase {
    /// Nothing in flight.
    Idle,
    /// A turn is running: the engine's own word for work in flight, which
    /// covers generating, tools and compaction alike.
    ///
    /// `streaming` is what it was called when it meant only the model's output;
    /// stored sessions still carry that word, so it is read back as this one.
    #[serde(alias = "streaming")]
    Running,
    /// A tool call is authorised and about to run.
    AwaitingTool,
}

impl Phase {
    /// Whether nothing is in flight.
    #[must_use]
    pub const fn is_idle(self) -> bool {
        matches!(self, Self::Idle)
    }
}

impl fmt::Display for Phase {
    /// The wire name, which is also what a session's phase is stored as: a
    /// display label here would be written to the database and fail to read
    /// back.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Idle => "idle",
            Self::Running => "running",
            Self::AwaitingTool => "awaiting_tool",
        })
    }
}

impl std::str::FromStr for Phase {
    type Err = UnknownPhase;

    fn from_str(word: &str) -> Result<Self, Self::Err> {
        match word {
            "idle" => Ok(Self::Idle),
            "running" | "streaming" => Ok(Self::Running),
            "awaiting_tool" => Ok(Self::AwaitingTool),
            other => Err(UnknownPhase(other.to_owned())),
        }
    }
}

/// A stored phase word this build does not know.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UnknownPhase(String);

impl fmt::Display for UnknownPhase {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "`{}` is not a phase this build knows", self.0)
    }
}

impl std::error::Error for UnknownPhase {}

/// Where a delegated child session stands.
///
/// It travels on the wire and is read by clients that show a subagent list, so
/// it is a closed set here rather than a string each producer spells: a typo in
/// `"running"` used to be a child that silently read as `Stopped`. It is spelled
/// like the rest of the protocol's values, in `snake_case`.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ChildState {
    /// Started, with no turn in flight.
    #[default]
    Idle,
    /// A turn is running.
    Running,
    /// Parked on an approval.
    AwaitingApproval,
    /// It ended in failure.
    Failed,
    /// It stopped without failing.
    Stopped,
}

impl ChildState {
    /// Whether nothing more will happen in this child.
    #[must_use]
    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Failed | Self::Stopped)
    }

    /// The word a list shows.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Running => "running",
            Self::AwaitingApproval => "waiting",
            Self::Failed => "failed",
            Self::Stopped => "stopped",
        }
    }

    /// Whether it is doing something now.
    #[must_use]
    pub const fn is_working(self) -> bool {
        matches!(self, Self::Running | Self::AwaitingApproval)
    }
}

impl fmt::Display for ChildState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Idle => "idle",
            Self::Running => "running",
            Self::AwaitingApproval => "awaiting_approval",
            Self::Failed => "failed",
            Self::Stopped => "stopped",
        })
    }
}

/// Why a child's state changed, on the wire.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChildStateReason {
    /// Its turn finished.
    TurnFinished,
    /// A turn failed.
    TurnFailed,
    /// It was stopped on request.
    #[default]
    StateChange,
    /// Its live phase changed.
    PhaseChanged,
}

/// A server capability it can negotiate for a client connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ServerCapability {
    /// WebSocket transport.
    #[serde(rename = "transport.ws")]
    TransportWs,
    /// Server-sent events transport.
    #[serde(rename = "transport.sse")]
    TransportSse,
    /// Session resume from a sequence cursor.
    #[serde(rename = "resume")]
    Resume,
    /// History pages.
    #[serde(rename = "history")]
    History,
    /// Session-scoped input uploads.
    #[serde(rename = "uploads")]
    Uploads,
    /// Fetchable non-text model outputs.
    #[serde(rename = "output.parts")]
    OutputParts,
    /// Structured JSON output.
    #[serde(rename = "structured_output")]
    StructuredOutput,
    /// Text compaction and context pin support.
    #[serde(rename = "X_NORTECODE_COMPACTION_BASIC")]
    NorteCodeCompactionBasic,
    /// Text history fork support.
    #[serde(rename = "X_NORTECODE_FORK_TEXT")]
    NorteCodeForkText,
    /// Basic job query and control support.
    #[serde(rename = "X_NORTECODE_JOBS_BASIC")]
    NorteCodeJobsBasic,
    /// Basic child session inspection support.
    #[serde(rename = "X_NORTECODE_DELEGATION_BASIC")]
    NorteCodeDelegationBasic,
}

/// How long a delegated child session remains available.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
#[schemars(rename_all = "snake_case")]
pub enum ChildLifetime {
    /// The child is deleted when its delegated turn finishes.
    #[default]
    Turn,
    /// The child remains available until it is explicitly deleted or expires.
    Session,
}

impl fmt::Display for ChildStateReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::TurnFinished => "turn_finished",
            Self::TurnFailed => "turn_failed",
            Self::StateChange => "state_change",
            Self::PhaseChanged => "phase_changed",
        })
    }
}

/// A stream delta.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "delta", rename_all = "snake_case")]
pub enum Delta {
    /// Answer text.
    Text {
        /// The part index.
        index: u32,
        /// The text.
        text: String,
    },
    /// Reasoning text.
    Reasoning {
        /// The part index.
        index: u32,
        /// The text.
        text: String,
    },
    /// Refusal text.
    Refusal {
        /// The part index.
        index: u32,
        /// The text.
        text: String,
    },
    /// A fragment of a tool call's arguments.
    ToolArguments {
        /// The part index.
        index: u32,
        /// The call.
        call_id: String,
        /// The fragment.
        arguments: String,
    },
    /// Generated media, as a byte count.
    Media {
        /// The part index.
        index: u32,
        /// How many bytes.
        bytes: u64,
        /// Whether the part ends here.
        last: bool,
    },
}

/// Provider-reported token counters and cost.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Usage {
    /// Input tokens.
    pub input_tokens: Option<u64>,
    /// Output tokens.
    pub output_tokens: Option<u64>,
    /// Reasoning tokens, counted inside the output.
    pub reasoning_tokens: Option<u64>,
    /// Tokens read from the provider's cache.
    pub cache_read_tokens: Option<u64>,
    /// Tokens written to the provider's cache.
    pub cache_write_tokens: Option<u64>,
    /// The cost the provider reported, in USD, when it reported one.
    pub cost_usd: Option<f64>,
    /// Provider-specific counters, kept verbatim.
    pub vendor: BTreeMap<String, Value>,
}

/// A reasoning setting.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reasoning", rename_all = "snake_case")]
pub enum Reasoning {
    /// Let the model decide.
    Automatic,
    /// Turn reasoning off, when the model allows it.
    Disabled,
    /// A named effort.
    Effort {
        /// The effort name.
        effort: String,
    },
    /// A token budget for reasoning.
    Budget {
        /// The budget.
        tokens: u32,
    },
}

/// Whether a reasoning setting applies to a session or one message.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasoningScope {
    /// The session default.
    Session,
    /// The next message only.
    Message,
}

/// A machine-readable error category.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// The request was malformed.
    InvalidRequest,
    /// The named session, model or approval does not exist.
    NotFound,
    /// The session moved and the action could not be applied.
    Conflict,
    /// The model cannot do what was asked.
    Capability,
    /// The provider failed.
    Provider,
    /// The service failed internally.
    Internal,
    /// Events are no longer available for replay.
    ReplayUnavailable,
    /// The feature is not implemented yet.
    Unsupported,
}

impl std::fmt::Display for ErrorCode {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::InvalidRequest => "invalid_request",
            Self::NotFound => "not_found",
            Self::Conflict => "conflict",
            Self::Capability => "capability",
            Self::Provider => "provider",
            Self::Internal => "internal",
            Self::ReplayUnavailable => "replay_unavailable",
            Self::Unsupported => "unsupported",
        })
    }
}

#[cfg(test)]
mod child_state_tests {
    use super::{ChildState, ChildStateReason};

    #[test]
    fn a_child_state_spells_the_wire_name_in_every_direction() {
        for (state, wire) in [
            (ChildState::Idle, "\"idle\""),
            (ChildState::Running, "\"running\""),
            (ChildState::AwaitingApproval, "\"awaiting_approval\""),
            (ChildState::Failed, "\"failed\""),
            (ChildState::Stopped, "\"stopped\""),
        ] {
            assert_eq!(serde_json::to_string(&state).expect("serializable"), wire);
            let decoded: ChildState = serde_json::from_str(wire).expect("deserializable");
            assert_eq!(decoded, state);
            assert_eq!(state.to_string(), wire.trim_matches('"'));
        }
    }

    #[test]
    fn a_state_this_build_does_not_know_fails_instead_of_guessing() {
        // The closed set is the point: an unknown word is a build that is out
        // of date, not a child that stopped.
        assert!(serde_json::from_str::<ChildState>("\"PAUSED\"").is_err());
    }

    #[test]
    fn only_failed_and_stopped_are_terminal() {
        assert!(ChildState::Failed.is_terminal());
        assert!(ChildState::Stopped.is_terminal());
        assert!(!ChildState::Idle.is_terminal());
        assert!(!ChildState::Running.is_terminal());
        assert!(!ChildState::AwaitingApproval.is_terminal());
    }

    #[test]
    fn a_reason_keeps_its_wire_spelling() {
        let reason = serde_json::to_string(&ChildStateReason::TurnFinished).expect("serializable");
        assert_eq!(reason, "\"turn_finished\"");
    }
}

mod job;
mod media;
mod model;
mod plugin;

pub use job::*;
pub use media::*;
pub use model::*;
pub use plugin::*;
