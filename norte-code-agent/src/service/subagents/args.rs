//! The arguments of the delegation tools.

use norte_code_wire::{ChildState, SessionKey};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub(super) const MAX_WAIT_TIMEOUT_SECS: u64 = 600;
pub(super) const MAX_STOP_TIMEOUT_SECS: u64 = 600;
pub(super) const MAX_LIST_CHILDREN: usize = 100;
pub(super) const MAX_INSPECT_ITEMS: usize = 200;
pub(super) const MAX_INSPECT_JOBS: usize = 100;
pub(super) const MAX_CHILD_STATE_FILTERS: usize = 5;
pub(super) const MAX_CHILD_ID_CHARS: usize = 128;
pub(super) const MAX_SPAWN_TASK_CHARS: usize = 32_768;
pub(super) const MAX_SPAWN_TITLE_CHARS: usize = 120;
pub(super) const MAX_AGENT_ID_CHARS: usize = 128;
pub(super) const MAX_STOP_REASON_CHARS: usize = 256;
pub(super) const MAX_QUESTION_CHARS: usize = 4_096;
pub(super) const MAX_QUESTION_OPTIONS: usize = 8;
pub(super) const MAX_OPTION_CHARS: usize = 160;

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum InspectViewKind {
    #[default]
    Status,
    Transcript,
    Events,
    Jobs,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum MessageDelivery {
    #[default]
    Steer,
    Queue,
    Interrupt,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum StopMode {
    #[default]
    Graceful,
    Kill,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum WaitTarget {
    #[default]
    Idle,
    Finished,
}

/// The arguments of `inspect_agent` (RFC 8.2.7).
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct InspectArgs {
    /// The child to inspect, by the id `spawn_agent` returned.
    #[schemars(length(min = 1, max = MAX_CHILD_ID_CHARS))]
    pub child_session_id: SessionKey,
    /// What to look at: `status` (default), `transcript`, replayable `events` or `jobs`.
    #[serde(default)]
    pub view: Option<InspectViewKind>,
    /// Only the events after this sequence.
    #[serde(default)]
    pub from_seq: Option<u64>,
    /// How many entries at most.
    #[serde(default)]
    #[schemars(range(min = 1, max = MAX_INSPECT_ITEMS))]
    pub limit: Option<usize>,
    /// The first N entries, in order (transcript, events, jobs).
    #[serde(default)]
    #[schemars(range(min = 1, max = MAX_INSPECT_ITEMS))]
    pub head: Option<usize>,
    /// The last N entries, in order (transcript, events, jobs).
    #[serde(default)]
    #[schemars(range(min = 1, max = MAX_INSPECT_ITEMS))]
    pub tail: Option<usize>,
}

/// The arguments of `message_agent` (RFC 8.2.8).
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct MessageArgs {
    /// The child to message.
    #[schemars(length(min = 1, max = MAX_CHILD_ID_CHARS))]
    pub child_session_id: SessionKey,
    /// The message. A string, or an array of content parts (only text is
    /// carried here; a part that is not text is refused).
    pub content: serde_json::Value,
    /// How it is delivered: `steer` (default), `queue` or `interrupt`.
    #[serde(default)]
    pub delivery: Option<MessageDelivery>,
    /// The question ID returned by `ask_delegator`, when answering that request.
    #[serde(default)]
    pub reply_to_question_id: Option<String>,
}

/// The arguments of `stop_agent` (RFC 8.2.7).
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct StopArgs {
    /// The child to stop.
    #[schemars(length(min = 1, max = MAX_CHILD_ID_CHARS))]
    pub child_session_id: SessionKey,
    /// `graceful` (default) waits for its turn to end; `kill` cancels it.
    #[serde(default)]
    pub mode: Option<StopMode>,
    /// Why it is being stopped.
    #[serde(default)]
    #[schemars(length(min = 1, max = MAX_STOP_REASON_CHARS))]
    pub reason: Option<String>,
    /// Grace period before escalation to cancellation.
    #[serde(default)]
    #[schemars(range(min = 1, max = MAX_STOP_TIMEOUT_SECS))]
    pub timeout_s: Option<u64>,
}

/// The arguments of `delete_agent`.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct DeleteArgs {
    /// The child to delete, by the id `spawn_agent` returned.
    #[schemars(length(min = 1, max = MAX_CHILD_ID_CHARS))]
    pub child_session_id: SessionKey,
}

/// The arguments of `wait_agent` (RFC 8.2.7).
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct WaitArgs {
    /// The child to wait for.
    #[schemars(length(min = 1, max = MAX_CHILD_ID_CHARS))]
    pub child_session_id: SessionKey,
    /// `idle` (default) waits for its current turn to finish; `finished`
    /// waits for it to reach a terminal state.
    #[serde(default)]
    pub until: Option<WaitTarget>,
    /// How long to wait, in seconds (default 300, maximum 600; zero checks immediately).
    #[serde(default)]
    #[schemars(range(max = MAX_WAIT_TIMEOUT_SECS))]
    pub timeout_s: Option<u64>,
}

/// The arguments of `list_agents` (RFC 8.2.7).
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ListArgs {
    /// Only the children in these states (one to five distinct enum values).
    #[serde(default)]
    #[schemars(length(min = 1, max = MAX_CHILD_STATE_FILTERS))]
    pub state: Option<Vec<ChildState>>,
    /// How many at most.
    #[serde(default)]
    #[schemars(range(min = 1, max = MAX_LIST_CHILDREN))]
    pub limit: Option<usize>,
}

/// The arguments of `ask_delegator` (RFC 8.2.9).
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct AskDelegatorArgs {
    /// The question for the parent agent, from 1 to 4096 characters.
    #[schemars(length(min = 1, max = MAX_QUESTION_CHARS))]
    pub question: String,
    /// Suggested answers for the parent agent (up to 8, 160 characters each).
    #[serde(default)]
    #[schemars(
        length(min = 1, max = MAX_QUESTION_OPTIONS),
        inner(length(min = 1, max = MAX_OPTION_CHARS))
    )]
    pub options: Option<Vec<String>>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ChildLifetime {
    #[default]
    Turn,
    Session,
}

impl ChildLifetime {
    pub(crate) const fn as_wire_str(self) -> &'static str {
        match self {
            Self::Turn => "turn",
            Self::Session => "session",
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ContextMode {
    Summary,
}

// ---------------------------------------------------------------------------
// The delegating tools (RFC 8.2.7-8.2.9, 8.3)
//
// Each tool is a thin declaration over the shared services the parent and
// the child both live in: the child registry (who is whose child, and
// whether its delegator is suspended) and the service (to read the child's
// phase and to steer it. `ask_delegator` stores a correlated question on the
// child session, which the parent agent answers through `message_agent`.
// ---------------------------------------------------------------------------
