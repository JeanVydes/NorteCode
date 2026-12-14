//! Subagents: a delegated turn on a child session.
//!
//! `spawn_agent` runs one turn on a child session as a background job: the
//! call answers with the job id and the child id, the result arrives as a
//! steered message when the child settles, `wait_agent` can wait for it, and
//! `manage_jobs` can read it and stop it.
//!
//! The child is a session like any other, created from the same service. The
//! constraints are the service's, not the engine's: the child never sees the
//! internal `subagent` spelling, while `spawn_agent` checks a bounded nesting
//! depth. How many may run at once is a semaphore, not a queue: past the cap,
//! the call is an error the model reads.
//!
//! The wrapper is here and not in the broker for the same reason `ShellCalls`
//! wraps the shell: what a job needs, a registration, an output that a reader
//! can find later, an end reported to a model that has no call left to answer
//!: is the host's business, and the engine knows nothing about it.

use std::sync::Arc;

use async_trait::async_trait;
use norte::{CallId, Cancellation, FnExecutor, SessionId, ToolContext, ToolOutput};
use norte_code_wire::{ChildState, SessionKey};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::delegation::ports::{Slot, connected};
use super::detach::DetachRegistry;
use super::jobs::JobRegistry;
use super::subagent_views::ChildResult;
use super::turn::parts::clip_report;

/// How much of a child's answer the parent reads at once.
const REPORT_LIMIT: usize = 4000;

/// The child session id is the parent-visible name of a child: the
/// `SessionKey` the service created for it, which is what `children_of`
/// returns and what the delegating tools address.
type ChildId = SessionKey;

/// The arguments of `spawn_agent` (RFC 8.2.5).
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct SubagentArgs {
    /// The one task, with everything the child needs. The child starts blank.
    pub prompt: String,
    /// The child session's title.
    pub title: Option<String>,
    /// The child must return a JSON value matching this schema, when set.
    pub output_schema: Option<serde_json::Value>,
    /// Whether the child is tied to the parent turn or session.
    pub lifetime: ChildLifetime,
    /// The configured child agent to use, when one is requested explicitly.
    /// It must be in the parent profile's `delegates`; when omitted, the
    /// profile's `subagent` default (or the parent's own) is used. `list_agents`
    /// shows the allowed `delegates` for this session.
    pub agent_id: Option<String>,
    /// Whether to include a redacted excerpt of the parent history.
    pub context_mode: Option<ContextMode>,
    /// Delete the child after its turn. Only a turn-scoped child honours it.
    pub delete_after: bool,
}

/// What one run of a child session produced.
#[derive(Debug)]
pub(super) struct SubagentOutcome {
    /// The child's final message, when it committed one.
    pub text: String,
    /// Whether the child ended with an error.
    pub is_error: bool,
    /// The child session this run happened on, when the runner created one.
    ///
    /// It is what `spawn_agent` returns and what the delegating tools
    /// address the child by (RFC 8.2.7): without it the parent has a result
    /// but no session to inspect, message or stop.
    pub child: Option<ChildId>,
    /// Whether the child's output validated against the caller's
    /// `output_schema`, when one was given (RFC 8.2.6).
    pub output_schema_valid: Option<bool>,
}

/// Input to one delegated run.
pub(super) struct SubagentRequest {
    pub(super) prompt: String,
    pub(super) title: Option<String>,
    pub(super) parent: SessionId,
    pub(super) tool_call_id: String,
    pub(super) output_schema: Option<serde_json::Value>,
    pub(super) lifetime: ChildLifetime,
    pub(super) agent_id: Option<String>,
    pub(super) context_mode: Option<ContextMode>,
    pub(super) delete_after: bool,
    /// Where the runner reports the child as soon as it exists, so the call
    /// can answer with both its job id and the session id.
    pub(super) child_started: Option<tokio::sync::oneshot::Sender<ChildId>>,
}

/// Where a subagent's turn is run from.
///
/// The service implements this: create the child, build its engine, run one
/// turn, and read back what it committed. The tool does not reach into the
/// service's lock-guarded state: it asks through this trait.
#[async_trait]
pub(super) trait SubagentRunner: Send + Sync {
    /// Runs one turn of `prompt` on a fresh child session.
    ///
    /// `label` is what the job registry prints for the run; `cancel` stops it.
    async fn run(
        self: Arc<Self>,
        request: SubagentRequest,
        cancel: Arc<Cancellation>,
    ) -> SubagentOutcome;
}

/// The tool itself: a runner, plus where its jobs and its detach tokens live.
pub(super) struct SubagentTool {
    runner: Arc<dyn SubagentRunner>,
    jobs: Arc<JobRegistry>,
    detaches: Arc<DetachRegistry>,
    /// The service, so a finished subagent can start a turn of its own when
    /// the flag is on.
    control: Slot<dyn SpawnControl>,
}

impl SubagentTool {
    pub(super) fn new(
        runner: Arc<dyn SubagentRunner>,
        jobs: Arc<JobRegistry>,
        detaches: Arc<DetachRegistry>,
        control: Slot<dyn SpawnControl>,
    ) -> Self {
        Self {
            runner,
            jobs,
            detaches,
            control,
        }
    }

    /// RAEP delegation equivalent: `spawn_agent`.
    ///
    /// A child created through it is a full session the parent can attach
    /// to and inspect. The other delegation tools (`inspect_agent`,
    /// `message_agent`, `stop_agent`, `wait_agent`, `list_agents`,
    /// and `ask_delegator`) are separate
    /// declarations over the same child registry, registered alongside this
    /// one in `Service::tools`.
    pub(super) fn into_delegation_declaration(self) -> norte::ToolDeclaration<SpawnArgs> {
        norte::ToolDeclaration::new(
            "spawn_agent",
            norte_code_prompts::TOOL_SPAWN_AGENT,
            Arc::new(SpawnTool::new(self)),
        )
    }
}

/// What a spawn hands back before the child has anything to show.
///
/// It is a normal tool result, which is the point: the conversation stays
/// coherent: a `tool_call` always has its `tool_result`: and the child
/// reports separately when it has something to say.
fn started(id: &str, label: &str, child: Option<&str>, tool_call_id: &str) -> ToolOutput {
    let child = child.map_or_else(
        || {
            format!(
                "\nThe child session id is not reported yet: find it with `list_agents`, \
                 the entry carrying tool call id `{tool_call_id}`."
            )
        },
        |child| {
            format!("\nChild session id (use it with inspect_agent, message_agent, wait_agent or stop_agent): `{child}`.")
        },
    );
    ToolOutput::text(format!(
        "Subagent `{id}` is running in the background: {label}\n\n\
         Its result will arrive as a message when it ends. Use `manage_jobs` with \
         `action: check` and this id to read what it has written so far, or `action: stop` \
         to end it.{child}"
    ))
}

/// What the model reads when a subagent job ends.
fn report(id: &str, outcome: &SubagentOutcome) -> String {
    let head = if outcome.is_error {
        "Subagent error"
    } else {
        "Subagent result"
    };
    let (clipped, cut) = clip_report(&outcome.text, REPORT_LIMIT);
    let tail = if cut {
        "\n[result truncated; read the rest with manage_jobs]"
    } else {
        ""
    };
    format!("{head} from `{id}`.\n\n{clipped}{tail}")
}

/// The one line a listing has for the child.
fn subagent_label(args: &SubagentArgs) -> String {
    match &args.title {
        Some(title) if !title.trim().is_empty() => format!("subagent: {title}"),
        _ => {
            let prompt: String = args.prompt.chars().take(80).collect();
            format!("subagent: {prompt}")
        }
    }
}

/// `spawn_agent` wrapper: it forwards `SpawnArgs` onto `SubagentTool`.
pub(crate) struct SpawnTool(pub(crate) SubagentTool);

impl SpawnTool {
    fn new(inner: SubagentTool) -> Self {
        Self(inner)
    }
}

fn validate_spawn_args(args: &SpawnArgs) -> Option<String> {
    if args.task.trim().is_empty() {
        return Some("INVALID_TASK: task must contain the complete work request; include the goal, needed context, and expected result.".to_owned());
    }
    let task_chars = args.task.chars().count();
    if task_chars > args::MAX_SPAWN_TASK_CHARS {
        return Some(format!(
            "TASK_TOO_LONG: task is {task_chars} characters; the limit is {}. Send only context needed by the child, or summarize it.",
            args::MAX_SPAWN_TASK_CHARS
        ));
    }
    if let Some(title) = args.title.as_deref() {
        if title.trim().is_empty() {
            return Some("INVALID_TITLE: title must contain non-whitespace text; omit it to derive a label from the task.".to_owned());
        }
        let title_chars = title.chars().count();
        if title_chars > args::MAX_SPAWN_TITLE_CHARS {
            return Some(format!(
                "TITLE_TOO_LONG: title is {title_chars} characters; the limit is {}. Use a short label or omit it.",
                args::MAX_SPAWN_TITLE_CHARS
            ));
        }
    }
    if let Some(agent_id) = args.agent_id.as_deref() {
        if agent_id.trim().is_empty() {
            return Some("INVALID_AGENT_ID: omit `agent_id` to use the default profile, or provide an id returned by `list_agents`.".to_owned());
        }
        let chars = agent_id.chars().count();
        if chars > args::MAX_AGENT_ID_CHARS {
            return Some(format!(
                "AGENT_ID_TOO_LONG: agent_id is {chars} characters; the limit is {}. Use an id returned by `list_agents`.",
                args::MAX_AGENT_ID_CHARS
            ));
        }
    }
    None
}

#[async_trait]
impl FnExecutor<SpawnArgs, ToolOutput> for SpawnTool {
    async fn call(&self, _args: SpawnArgs) -> norte::Result<ToolOutput> {
        Ok(ToolOutput::error("spawn_agent needs a session"))
    }

    async fn call_with_context(
        &self,
        context: &ToolContext,
        args: SpawnArgs,
    ) -> norte::Result<ToolOutput> {
        if let Some(error) = validate_spawn_args(&args) {
            return Ok(ToolOutput::error(error));
        }
        self.0
            .call_with_context(
                context,
                SubagentArgs {
                    prompt: args.task.clone(),
                    title: args.title.clone(),
                    output_schema: args.output_schema.clone(),
                    lifetime: args.lifetime,
                    agent_id: args.agent_id.clone(),
                    context_mode: args.context_mode,
                    delete_after: args.delete_after,
                },
            )
            .await
    }
}

/// The arguments of `spawn_agent` (RFC 8.2.5).
///
/// The supported spawn arguments. Unsupported RFC fields are rejected rather
/// than silently accepted with no effect.
#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct SpawnArgs {
    /// The configured child agent, which must be allowed by the parent profile.
    #[serde(default)]
    #[schemars(length(min = 1, max = args::MAX_AGENT_ID_CHARS))]
    pub agent_id: Option<String>,
    /// The task for the child (1 to 32768 characters).
    #[schemars(length(min = 1, max = args::MAX_SPAWN_TASK_CHARS))]
    pub task: String,
    /// The child session's title (1 to 120 characters, when provided).
    #[schemars(length(min = 1, max = args::MAX_SPAWN_TITLE_CHARS))]
    pub title: Option<String>,
    /// How long the child lives: `turn` (default) or `session` (RFC 8.2.2).
    ///
    /// `session` keeps the child session available after its first turn.
    #[serde(default)]
    pub lifetime: ChildLifetime,
    /// A JSON Schema the child's final output must validate against
    /// (RFC 8.2.6). Validated against the child's text as JSON when it
    /// parses, and against the text itself otherwise.
    #[serde(default)]
    pub output_schema: Option<serde_json::Value>,
    /// `summary` adds a redacted, bounded excerpt of the parent history.
    #[serde(default)]
    pub context_mode: Option<ContextMode>,
    /// Delete the child and its session once its turn ends. Only for
    /// `lifetime: turn`; a session child is deleted with `delete_agent`.
    #[serde(default)]
    pub delete_after: bool,
}

/// What a child is doing, as the model reads it (RFC 8.2.7, `child_status`).
pub(super) fn child_state_label(phase: norte_code_wire::Phase) -> norte_code_wire::ChildState {
    use norte_code_wire::Phase;
    match phase {
        Phase::AwaitingTool => ChildState::AwaitingApproval,
        Phase::Idle => ChildState::Idle,
        // Streaming, and any phase a later build adds, is a child at work.
        _ => ChildState::Running,
    }
}
pub(super) fn child_result(outcome: &SubagentOutcome) -> serde_json::Value {
    let summary: String = outcome.text.chars().take(CHILD_RESULT_LIMIT).collect();
    let output = outcome
        .output_schema_valid
        .filter(|valid| *valid)
        .and_then(|_| serde_json::from_str(&outcome.text).ok());
    serde_json::to_value(ChildResult {
        status: if outcome.is_error {
            "failed"
        } else {
            "completed"
        },
        summary,
        summary_truncated: outcome.text.chars().count() > CHILD_RESULT_LIMIT,
        output_schema_valid: outcome.output_schema_valid,
        output,
    })
    .unwrap_or(serde_json::Value::Null)
}

/// How much of a child's answer a result keeps.
pub(super) const CHILD_RESULT_LIMIT: usize = 2048;
mod admission;
pub(super) use admission::{Gate, Permit};
mod args;
mod command;
mod dispatch;
mod handlers;
mod plugin_delivery;
pub(in crate::service) mod plugin_work;
mod run;
mod spawn_control;
mod state;
mod updates;
pub(super) use spawn_control::SpawnControl;
mod validation;

pub(super) use super::delegator::QueueMessageError;
pub(super) use args::*;
pub(super) use command::{
    AskDelegator, Commands, DeleteAgent, InspectAgent, ListAgents, MessageAgent, StopAgent,
    WaitAgent,
};
pub(super) use norte_code_wire::ChildLifetime;
pub(super) use state::{
    ResolvedChild, child_key, child_not_found, child_state_reason, parent_key, phase_of,
    registered_child_state, resolve_child, run_session_message,
};
pub(super) use validation::{output_schema_is_supported, validate_output_schema};

fn answer<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "{}".to_owned())
}

#[cfg(test)]
#[path = "../../../tests/unit/service/subagents/validation.rs"]
mod validation_tests;
