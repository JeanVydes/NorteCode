//! What the delegation tools answer the model with.
//!
//! Each tool returns one of these, serialized. They are structs rather than
//! built JSON so a field cannot be renamed in one arm and missed in another,
//! and so the values the model reads have a shape the compiler checks.

use norte_code_wire::ChildState;
use norte_code_wire::{MessageRole, ReplayedKind};
use serde::Serialize;

/// The payload of `inspect_agent`.
#[derive(Serialize)]
#[serde(tag = "view", rename_all = "snake_case")]
pub(super) enum InspectView<'a> {
    /// Where the child stands.
    Status {
        /// The child's id.
        child_session_id: &'a str,
        /// Its state.
        status: ChildStatus,
    },
    /// The child's recent messages.
    Transcript {
        /// The child's id.
        child_session_id: &'a str,
        /// One line per message.
        items: Vec<String>,
        /// Whether older messages were left out.
        truncated: bool,
    },
    /// Recent replay events from the child's committed history.
    Events {
        /// The child's id.
        child_session_id: &'a str,
        /// The replay events after the requested sequence.
        events: Vec<ReplayEventView>,
        /// Whether newer events remain after this page.
        truncated: bool,
    },
    /// The child's background jobs.
    Jobs {
        /// The child's id.
        child_session_id: &'a str,
        /// One entry per job.
        jobs: Vec<JobView<'a>>,
    },
}

/// One message event in the child's bounded replay window.
#[derive(Serialize)]
pub(super) struct ReplayEventView {
    /// Monotonic replay index.
    pub(super) index: u64,
    /// Who produced this message.
    pub(super) role: MessageRole,
    /// What kind of message content this carries.
    pub(super) kind: ReplayedKind,
    /// Message text.
    pub(super) text: String,
}

/// Where one child session stands.
#[derive(Serialize)]
pub(super) struct ChildStatus {
    /// Its phase, as the wire spells it.
    pub(super) state: ChildState,
    /// Its title.
    pub(super) title: String,
    /// Whether its delegator is suspended.
    pub(super) delegator_suspended: bool,
    /// Why it stands where it does: the phase when it is alive, or why it
    /// failed or stopped when it is terminal.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) reason: Option<String>,
    /// Its last result, for a terminal child.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) result: Option<ChildResult<'static>>,
}

/// One child job, as a listing shows it.
#[derive(Serialize)]
pub(super) struct JobView<'a> {
    /// The job's id.
    pub(super) job_id: &'a str,
    /// The command or label.
    pub(super) command: &'a str,
    /// Where it stands.
    pub(super) status: &'a str,
}

/// The answer to `message_agent` when the message was held.
#[derive(Serialize)]
pub(super) struct HeldMessage {
    /// Whether the message was taken.
    pub(super) accepted: bool,
    /// How it will be delivered.
    pub(super) delivery: crate::service::subagents::MessageDelivery,
    /// Whether the delegator is holding it.
    pub(super) held: bool,
    /// How many messages the delegator holds.
    pub(super) held_count: usize,
}

/// The answer to `message_agent` when the message was taken.
#[derive(Serialize)]
pub(super) struct AcceptedMessage {
    /// Whether the message was taken.
    pub(super) accepted: bool,
    /// How it will be delivered.
    pub(super) delivery: crate::service::subagents::MessageDelivery,
    /// What the child is doing now.
    pub(super) child_state: ChildState,
    /// Whether the delegator is holding it.
    pub(super) held: bool,
}

/// The state of one child, as `stop_agent` reports it.
#[derive(Serialize)]
pub(super) struct ChildStateView<'a> {
    /// The child's id.
    pub(super) child_session_id: &'a str,
    /// Where it stands.
    pub(super) state: ChildState,
}

/// The answer to `wait_agent`.
#[derive(Serialize)]
pub(super) struct WaitView<'a> {
    /// The child's id.
    pub(super) child_session_id: &'a str,
    /// Where it stands now.
    pub(super) state: ChildState,
    /// Why it stands there, when it is terminal.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) reason: Option<String>,
    /// Whether the wait gave up before the child changed.
    pub(super) timed_out: bool,
    /// Whether the call was let go of: the child keeps running as a job.
    pub(super) detached: bool,
    /// Whether the child's own turn was cancelled while this waited.
    pub(super) interrupted: bool,
}

/// The result of one delegated run.
#[derive(Serialize)]
pub(super) struct ChildResult<'a> {
    /// `completed` or `failed`.
    pub(super) status: &'a str,
    /// What the child answered, clipped.
    pub(super) summary: String,
    /// Whether the summary was clipped.
    pub(super) summary_truncated: bool,
    /// Whether the answer validated against the requested schema.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) output_schema_valid: Option<bool>,
    /// The answer parsed as JSON, when the schema asked for structured output.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) output: Option<serde_json::Value>,
}

/// One child, as `list_agents` names it.
#[derive(Serialize)]
pub(super) struct ListedChild {
    /// The child's id.
    pub(super) child_session_id: String,
    /// Where it stands.
    pub(super) state: ChildState,
    /// Why it stands there, when it is terminal.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) reason: Option<String>,
    /// The call that spawned it.
    pub(super) tool_call_id: String,
    /// Its title, as its session names it.
    pub(super) title: String,
    /// The session phase right now, so `idle` with a turn still streaming is
    /// visibly one or the other.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) phase: Option<norte_code_wire::Phase>,
    /// What its last run answered, clipped.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) last_result: Option<String>,
}

/// The answer to `list_agents`.
#[derive(Serialize)]
pub(super) struct ListedChildren {
    /// One entry per child.
    pub(super) children: Vec<ListedChild>,
    /// The agent profiles this session may spawn with `spawn_agent`'s
    /// `agent_id`, in the order the parent profile lists them.
    ///
    /// Each is the profile as `service.json` declares it, with its system
    /// prompt cut short and its empty `tools.enabled` written out.
    pub(super) delegates: Vec<norte_code_protocol::config::Config>,
}

/// A question a child returns to its parent agent.
#[derive(Serialize)]
pub(super) struct DelegatorQuestion {
    pub(super) question_id: String,
    pub(super) question: String,
    pub(super) options: Vec<String>,
    pub(super) parent_session_id: String,
    pub(super) instructions: &'static str,
}
