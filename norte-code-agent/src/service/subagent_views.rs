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
        /// An earlier compaction predates reliable pagination.
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        earlier_history_unavailable: bool,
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
    pub(super) delegates: Vec<DelegateProfile>,
}

/// What a listing says about one delegable profile.
///
/// It is the part of `service.json`'s agent that decides what the profile can
/// do, not the whole declaration: models, compaction, retry and the rest are
/// the profile's own business, and a prompt is not the place for them.
#[derive(Serialize)]
pub(super) struct DelegateProfile {
    /// The profile's id, as `spawn_agent` names it.
    pub(super) name: String,
    /// What it is for.
    pub(super) description: Option<String>,
    /// Who publishes it.
    pub(super) author: Option<String>,
    /// The model a session of it uses when none is named.
    pub(super) default_provider: Option<String>,
    /// The model id for that provider.
    pub(super) default_model: Option<String>,
    /// The profiles it may itself delegate to.
    pub(super) delegates: Vec<String>,
    /// The agent a delegation from it uses when none is named.
    pub(super) default_subagent_delegation: Option<String>,
    /// Its system prompt, cut to what a listing can afford to show.
    pub(super) system_prompt: Option<String>,
    /// Depth and concurrency bounds for the children it spawns.
    pub(super) delegation: norte_code_config::DelegationConfig,
    /// Its default reasoning setting.
    pub(super) reasoning: norte_code_config::ReasoningConfig,
    /// Tool names always allowed or denied across its sessions.
    pub(super) approvals: norte_code_config::ApprovalsConfig,
    /// How many model iterations one turn may run.
    pub(super) max_iterations: Option<usize>,
    /// Vendor request extras, by `<wire-family>:<dotted.path>`.
    pub(super) extensions: std::collections::BTreeMap<String, serde_json::Value>,
    /// The tools it may reach.
    pub(super) tools: DelegateTools,
    /// Its Agent Skills settings.
    pub(super) skills: norte_code_config::SkillsConfig,
    /// The MCP servers whose tools it may call, with their secrets redacted.
    pub(super) mcp_servers: std::collections::BTreeMap<String, DelegateMcp>,
}

/// One MCP server of a delegate, as a listing may show it.
#[derive(Serialize)]
pub(super) struct DelegateMcp {
    /// The program to run, for a local server.
    pub(super) command: String,
    /// The endpoint, for a remote server.
    pub(super) url: Option<String>,
    /// Its arguments, in order.
    pub(super) args: Vec<String>,
    /// Extra environment variables, with every value redacted: they are where
    /// a server's token lives, and a token has no place in a prompt.
    pub(super) env: std::collections::BTreeMap<String, String>,
    /// Request headers, redacted for the same reason.
    pub(super) headers: std::collections::BTreeMap<String, String>,
    /// Whether the server is started.
    pub(super) enabled: bool,
    /// The tools of it that may reach the model.
    pub(super) allow: Vec<String>,
    /// The tools of it that never do.
    pub(super) deny: Vec<String>,
}

/// The tool switches a delegate is listed with.
#[derive(Serialize)]
pub(super) struct DelegateTools {
    /// The exact tools it may get.
    ///
    /// An empty `enabled` in the profile means every tool, so the listing
    /// writes them out: all the tools it reaches, which is what remains after
    /// `disabled` is applied.
    pub(super) enabled: Vec<String>,
    /// The tools it never gets. It is the profile's own list, unchanged: it
    /// wins over `enabled`, and rewriting it would hide that.
    pub(super) disabled: Vec<String>,
    /// Whether a finished job starts a turn by itself.
    pub(super) auto_turn_on_job_end: bool,
    /// How far its tools may reach.
    pub(super) confinement: norte_code_config::ConfinementConfig,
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

/// Shortens text to at most `max` characters for a bounded summary.
pub(super) fn clip_chars(text: &str, max: usize) -> String {
    let mut chars = text.chars();
    let mut clipped: String = chars.by_ref().take(max).collect();
    if chars.next().is_some() {
        clipped.push('…');
    }
    clipped
}
