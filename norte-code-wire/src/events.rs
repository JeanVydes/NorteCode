//! The payloads the event enum carries.
//!
//! Each event variant wraps one struct, so a field is declared once: the enum
//! names the event and the struct is its body.

use serde::{Deserialize, Serialize};

use crate::types::{
    CatalogModelInfo, CatalogProviderInfo, Delta, ErrorCode, JobInfo, McpFailure, McpInfo,
    MessageRole, ModelInfo, Phase, PluginInfo, SkillInfo,
};
use crate::wire::SideEffect;
use crate::{
    ActiveTurnInfo, CompactionReason, MediaPart, Modality, OutputStream, PlanSummary, PluginId,
    PluginMessageRejection, ReplayedKind, SessionInfo, SessionKey, TelemetryOverview,
    TelemetryRecord, TodoInfo, ToolInfo, TurnPhaseName, Usage,
};

/// A session now exists.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionCreated {
    /// Its label.
    pub title: Option<String>,
}

/// The known sessions.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionList {
    /// One entry per session.
    pub sessions: Vec<SessionInfo>,
}

/// A session was renamed.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionRenamed {
    /// The new label.
    pub title: String,
}

/// A session was copied.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionForkedEvent {
    /// The session the copy was made from.
    pub from: SessionKey,
    /// The terminal turn copied into the fork.
    #[serde(default)]
    pub from_turn_id: Option<String>,
    /// The title of the fork.
    #[serde(default)]
    pub title: Option<String>,
}

/// A turn started.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TurnStarted {
    /// The turn number.
    pub turn: u64,
}

/// A turn was already running when the client attached.
///
/// Sent right after the replay of an attach, so a client that reconnects
/// mid-turn restores the running turn instead of showing an idle session.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TurnActive {
    /// The turn and what it is doing.
    pub turn: ActiveTurnInfo,
}

/// The connection snapshot carried by `SESSION_ATTACHED`, normalized by the
/// client alongside streaming events so UIs can reconcile stale local state.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AttachmentStateEvent {
    /// Client identity this snapshot is addressed to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    /// This is a targeted notification that this client lost control.
    #[serde(default)]
    pub revoked: bool,
    /// Whether the connection can control the session.
    pub mode: raep_types::AttachMode,
    /// The turn active when the connection attached, if any.
    pub active_turn: Option<ActiveTurnInfo>,
}

/// The turn moved to a new live phase.
///
/// The host reports the phases between a turn's start and its terminal
/// state so a client can say what the turn is doing. They are not turn
/// boundaries: `TurnFinished`/`TurnStopped` still end the turn.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TurnPhase {
    /// The turn.
    pub turn: u64,
    /// What it is doing now.
    pub phase: TurnPhaseName,
}

/// The host accepted a user input and named the turn it will run as.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputAccepted {
    /// The turn.
    pub turn_id: String,
    /// Whether it waits behind the turn already running.
    #[serde(default)]
    pub queued: bool,
}

/// A stream delta.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeltaEvent {
    /// The turn.
    pub turn: u64,
    /// The delta.
    pub delta: Delta,
}

/// A complete generated media part, ready for durable host storage.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MediaPartCompleted {
    /// The turn.
    pub turn: u64,
    /// The part's index in the assistant message.
    pub index: u32,
    /// The generated media and its metadata.
    pub media: MediaPart,
}

/// A tool call started.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolStartedEvent {
    /// The turn.
    pub turn: u64,
    /// The call.
    pub call_id: String,
    /// The tool.
    pub tool: String,
    /// The arguments the call runs with, when they can be recovered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arguments: Option<serde_json::Value>,
    /// The file's contents before an `edit`, when the host captured them.
    ///
    /// The host snapshots the target immediately before the executor runs,
    /// so a preview can show the original lines even when the tool has
    /// already written the file by the time the client renders the event.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// The plugin that declared this tool, when it came from one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<crate::payload::PluginToolOrigin>,
}

/// A chunk of a running tool's output, as it arrives.
///
/// A tool that streams — the shell executor does — reports what it reads
/// while it reads it. The chunks are a view, not the result: the result is
/// `ToolFinished`, and a client that ignores these only loses the live
/// view.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolOutputEvent {
    /// The turn.
    pub turn: u64,
    /// The call the output belongs to.
    pub call_id: String,
    /// The tool.
    pub tool: String,
    /// Which stream the bytes came from: `stdout` or `stderr`.
    pub stream: OutputStream,
    /// The text, already redacted by the tool and decoded as UTF-8.
    pub text: String,
    /// Whether this chunk closes that stream.
    #[serde(default)]
    pub last: bool,
}

/// A plugin asked the host to add a user-role message.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginMessageInjected {
    /// The plugin that supplied the message.
    pub plugin_id: PluginId,
    /// The call whose tool result carried the effect.
    pub call_id: String,
    /// The number of parts in the injected message.
    pub parts: usize,
}

/// The host refused a plugin's request for a user-role message.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginMessageRejected {
    /// The plugin that supplied the message.
    pub plugin_id: PluginId,
    /// The call whose tool result carried the effect.
    pub call_id: String,
    /// Why the host refused it.
    pub reason: PluginMessageRejection,
}

/// A tool call finished.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolFinishedEvent {
    /// The turn.
    pub turn: u64,
    /// The call.
    pub call_id: String,
    /// The tool.
    pub tool: String,
    /// Whether the tool reported an error.
    pub is_error: bool,
    /// The error text the model saw, when the tool failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The text the tool returned, when it succeeded and the host kept it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    /// Whether `output` was shortened for the wire.
    #[serde(default)]
    pub truncated: bool,
    /// Whether the call was let go of rather than finished.
    ///
    /// A detached call is reported as an error like any other — it did not
    /// run to the end, and the model is told so — but it did not fail: it
    /// was asked to stop waiting. A client that draws every error as a
    /// failure needs the difference, and reading it out of the text would be
    /// guessing at a string the tool owns.
    #[serde(default)]
    pub detached: bool,
    /// How long it ran, in milliseconds.
    pub duration_ms: u64,
}

/// A model request was reconstructed: its usage and reported cost.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RequestReconstructed {
    /// The turn.
    pub turn: u64,
    /// The request's index within the turn.
    pub index: u64,
    /// The tokens the provider reported.
    pub usage: Usage,
    /// The cost the provider reported, in USD.
    pub cost_usd: Option<f64>,
    /// Whether the answer's text was truncated by the output budget.
    pub truncated: bool,
    /// How long the request took, including streaming.
    #[serde(default)]
    pub duration_ms: u64,
    /// Time to the first answer token, when one arrived.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_token_ms: Option<u64>,
    /// Answer tokens per second of generation, when both are known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens_per_second: Option<f64>,
    /// Whether the provider served any prompt token from cache.
    #[serde(default)]
    pub cache_hit: bool,
    /// The provider that served the request, when the host reports it.
    ///
    /// A session can switch models between turns, so the transcript's
    /// footer names what actually answered each one rather than the
    /// session's current model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// The model that served the request, when the host reports it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Tools the model called while producing this message, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<String>,
}

/// A commit landed.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Committed {
    /// The turn.
    pub turn: u64,
    /// The session version the commit reached.
    pub version: u64,
}

/// One past message of a session, sent when it is resumed so the client can
/// show where the conversation was. Only the most recent messages are sent,
/// and never across a compaction boundary.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MessageReplayed {
    /// A monotonic index in the replay, starting at 1.
    pub index: u64,
    /// Who spoke.
    pub role: MessageRole,
    /// What kind of content this carries, so the client renders it as the
    /// conversation originally drew it rather than as one block of text.
    pub kind: ReplayedKind,
    /// The content's text.
    pub text: String,
    /// The tool call this part belongs to, when it is a call or its result.
    ///
    /// A client matches a result to its call by this id. Without it the page
    /// only has the order, and one missing result shifts every later one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_id: Option<String>,
}

/// The session moved to a new phase.
///
/// It is the session's own phase (`idle`, `streaming`, `awaiting_tool`), not
/// the turn's finer phase in [`TurnPhase`]. It explains itself: the session
/// travels in the event's envelope, and the turn it belongs to is here, so a
/// late frame can be dropped instead of painted over a later turn.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionPhaseChanged {
    /// The turn running when the phase changed, when there was one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<u64>,
    /// The phase now.
    pub phase: Phase,
}

/// A `SESSION_TODOS` payload.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct SessionTodosEvent {
    /// The session's task list, in the model's order.
    #[serde(default)]
    pub todos: Vec<TodoInfo>,
}

/// Compaction started.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompactionStarted {
    /// Why it started.
    #[serde(default)]
    pub reason: CompactionReason,
}

/// Compaction finished, possibly with a new Norte session behind the same
/// logical one.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompactionFinishedEvent {
    /// Whether compaction happened.
    pub compacted: bool,
    /// The new Norte session id, when one was created.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub norte_session: Option<String>,
    /// The summary the model produced, which is what the fresh session is
    /// seeded with. Sent so a client can show what the history was replaced
    /// by, which is the only way to judge a summary after the fact; a
    /// client that does not care ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// Why it failed, when it did. History is unchanged in that case.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// A `SESSION_STATS` payload.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct SessionStatsEvent {
    /// Input tokens used by the session.
    #[serde(default)]
    pub input_tokens: u64,
    /// Output tokens produced by the session.
    #[serde(default)]
    pub output_tokens: u64,
    /// Provider-reported cost, in US dollars.
    #[serde(default)]
    pub cost_usd: f64,
    /// How many model requests it made.
    #[serde(default)]
    pub requests: u64,
    /// Prompt tokens the provider served from a cache.
    #[serde(default)]
    pub cache_read_tokens: u64,
    /// Prompt tokens the provider wrote to a cache.
    #[serde(default)]
    pub cache_write_tokens: u64,
    /// The tokens the last request carried: the context the session holds.
    #[serde(default)]
    pub context_used: u64,
    /// The context window, when the model declares one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
}

/// The running cost total changed.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CostUpdated {
    /// The total the provider reported, in USD.
    pub total_usd: f64,
    /// How many requests are in the total.
    pub requests: u64,
}

/// A response carried no cost.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CostNotReported {
    /// How many requests so far carried no cost.
    pub requests: u64,
}

/// Provider request telemetry from the service host.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Telemetry {
    /// Request rows, oldest first.
    pub records: Vec<TelemetryRecord>,
}

/// The computed telemetry overview: totals, series and per provider,
/// model and session buckets, plus the newest requests.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TelemetryOverviewEvent {
    /// Boxed: it dwarfs every other variant.
    pub overview: Box<TelemetryOverview>,
}

/// Tool approval state from the service host.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolList {
    /// Tool rules, sorted by tool name.
    pub tools: Vec<ToolInfo>,
}

/// MCP server state from the service host.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpList {
    /// Connected servers.
    pub servers: Vec<McpInfo>,
    /// Servers that failed to start.
    pub failures: Vec<McpFailure>,
}

/// The plugins installed on the remote host.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginList {
    /// Plugin metadata.
    pub plugins: Vec<PluginInfo>,
}

/// A plugin command finished running.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginCommandCompleted {
    /// The command that ran.
    pub command: String,
    /// User-facing result text.
    pub message: String,
}

/// A plugin operation reported a step.
///
/// Installing clones a repository and builds a whole workspace, which can
/// take minutes; a page that showed nothing until the end would look hung.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginProgress {
    /// The operation under way.
    pub operation: PluginProgressOperation,
    /// The step it reached.
    pub step: u64,
    /// How many steps the operation has.
    pub total: u64,
    /// What the step is doing, in a few words.
    pub stage: String,
}

/// A plugin lifecycle operation completed.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginChanged {
    /// The completed operation.
    pub operation: PluginChangeOperation,
    /// Affected plugin name.
    pub name: String,
}

/// An operation that can report progress while managing plugins.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginProgressOperation {
    /// Install one or more plugins.
    Install,
    /// Update installed plugins.
    Update,
    /// Remove an installed plugin.
    Remove,
}

/// A completed plugin lifecycle operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginChangeOperation {
    /// One or more plugins were installed.
    Installed,
    /// One or more plugins were updated.
    Updated,
    /// A plugin was removed.
    Removed,
    /// A plugin was enabled.
    Enabled,
    /// A plugin was disabled.
    Disabled,
}

impl std::fmt::Display for PluginProgressOperation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Install => "install",
            Self::Update => "update",
            Self::Remove => "remove",
        })
    }
}

impl std::fmt::Display for PluginChangeOperation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Installed => "installed",
            Self::Updated => "updated",
            Self::Removed => "removed",
            Self::Enabled => "enabled",
            Self::Disabled => "disabled",
        })
    }
}

/// The host ended the turn on purpose.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TurnStopped {
    /// Numeric execution identity when the sender can attest it. Legacy stops omit it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<u64>,
    /// Why the turn ended.
    pub reason: String,
}

/// The background jobs of one session.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobListEvent {
    /// One entry per job, oldest first.
    pub jobs: Vec<JobInfo>,
}

/// A `JOBS_STOPPED` payload.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub struct JobsStoppedEvent {
    /// How many jobs were stopped.
    pub stopped: usize,
}

/// A detached job wrote a chunk of output.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobProgressDelta {
    /// The job the output belongs to, when the frame names it in the body.
    ///
    /// The envelope carries it too; a reader that has only the payload keeps
    /// this one, and a writer that has only the envelope leaves it out.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub job_id: String,
    /// Which output stream produced the chunk.
    pub stream: OutputStream,
    /// The text in this chunk.
    pub delta: String,
    /// Byte offset in the job's combined output.
    pub index: u64,
}

/// A background job reached a terminal state.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobFinishedEvent {
    /// Its final summary.
    pub job: JobInfo,
    /// Whether this result started a new turn.
    pub triggered_new_turn: bool,
    /// The turn started for this result, when one was started.
    #[serde(default)]
    pub new_turn_id: Option<u64>,
    /// The active turn that received this result, when one was injected.
    #[serde(default)]
    pub injected_into_turn_id: Option<u64>,
}

/// The engine applied a steering message to the request already in flight.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SteerApplied {
    /// The names of the messages that reached the request.
    pub ids: Vec<String>,
    /// The messages themselves, in the order they were applied.
    ///
    /// A client shows them where the conversation reached, so the text has
    /// to travel with the notice: without it the client learns that its own
    /// message landed but has nothing to print, and a message it never saw
    /// (a finished job's report, which the human did not type) can only be
    /// shown by the client that is told its text.
    #[serde(default)]
    pub messages: Vec<String>,
}

/// The session's model changed.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelChanged {
    /// The provider that serves it.
    pub provider: String,
    /// The new model id.
    pub model: String,
}

/// A model switch was accepted while the session was busy and will be
/// applied at the next turn boundary.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelQueued {
    /// The provider that will serve it.
    pub provider: String,
    /// The requested model id.
    pub model: String,
}

/// A `REASONING_DOWNGRADED` payload.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub struct ReasoningDowngradedEvent {
    /// The setting that was asked for.
    pub from: String,
    /// The setting the model will use.
    pub to: String,
    /// Why it changed.
    pub reason: String,
}

/// The catalogue was re-read: how many models it now carries.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogUpdated {
    /// How many models it carries.
    pub models: usize,
}

/// A provider key was stored on the host.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretSaved {
    /// The provider the key belongs to.
    pub provider: String,
}

/// A provider key was removed from the host's key store.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretDeleted {
    /// The provider the key belonged to.
    pub provider: String,
}

/// The editable catalogue: the providers and models written in the files,
/// with which of them came from a plugin and so cannot be edited here.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogDetail {
    /// One entry per provider, file and plugin alike.
    pub providers: Vec<CatalogProviderInfo>,
    /// One entry per model.
    pub models: Vec<CatalogModelInfo>,
}

/// The plans of a session.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanList {
    /// One entry per plan.
    pub plans: Vec<PlanSummary>,
}

/// The models the catalogue knows.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelList {
    /// One entry per model.
    pub models: Vec<ModelInfo>,
}

/// The installed Agent Skills.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkillList {
    /// One entry per valid skill.
    pub skills: Vec<SkillInfo>,
    /// Skills that were skipped, with the reason.
    pub warnings: Vec<String>,
}

/// The skills roots were re-scanned.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkillsUpdated {
    /// How many valid skills were found.
    pub skills: usize,
}

/// The turn ended.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TurnFinished {
    /// The owner accepted cancellation before the terminal result was published.
    /// This is independent of whether any assistant message was committed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cancelled: bool,
    /// The turn.
    pub turn: u64,
    /// The session phase it ended in.
    pub phase: Phase,
    /// Whether the turn committed an assistant message.
    pub committed: bool,
    /// Whether the final text validated against the turn's
    /// `response_format`, when one was requested.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_schema_valid: Option<bool>,
}

/// A transient request failed and the host will retry it.
///
/// The retry resumes the same session, so the user's message is not sent
/// again. No `TurnFinished` follows until the retry succeeds or the host
/// gives up.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetryScheduled {
    /// The turn.
    #[serde(rename = "turn_id")]
    pub turn: u64,
    /// The retry that will run, starting at 1.
    pub attempt: u32,
    /// How long the host will wait before it retries.
    pub delay_ms: u64,
    /// Why the request failed, written for the person reading it.
    pub reason: String,
}

/// The wait before a retry is over and the request is running again.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetryStarted {
    /// The turn.
    #[serde(rename = "turn_id")]
    pub turn: u64,
    /// The retry that is starting, counting from one.
    pub attempt: u32,
}

/// A request failed.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ErrorEvent {
    /// A machine-readable category.
    pub code: ErrorCode,
    /// A message written for the person reading it.
    pub message: String,
}

/// A session was exported (RFC 11.1).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionExportReady {
    /// The export id.
    pub export_id: String,
    /// The bundle as JSON (this host does not build ZIP archives yet).
    pub bundle: serde_json::Value,
}

/// A session was imported (RFC 11.2).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportResult {
    /// The new session id.
    pub session_id: String,
    /// Old id → new id.
    pub id_map: serde_json::Value,
}

pub use crate::wire::HistoryPage;

/// History was rewound to a turn.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryRewoundEvent {
    /// The turn rewound to, in the wire's spelling.
    pub to_turn_id: String,
    /// Whether that turn itself was removed.
    pub inclusive: bool,
    /// The turns that were removed, oldest first.
    pub rewound_turn_ids: Vec<String>,
    /// The tool calls that ran in the removed turns, with their declared
    /// side effects. Calls whose declaration is `side_effects: none` are
    /// not repeated here.
    pub side_effects: Vec<SideEffect>,
    /// Whether the workspace was restored to the rewind point.
    pub workspace_restored: bool,
}

/// A non-text output part started on a turn.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutputPartStarted {
    /// The turn.
    pub turn: u64,
    /// The output id (the host's `part_id`).
    pub part_id: String,
    /// The part index in the assistant message.
    pub index: u32,
    /// The modality in the wire's spelling.
    pub modality: Modality,
    /// The MIME type, when the part names one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    /// Whether the bytes arrived with the stream.
    pub streamed: bool,
    /// How many bytes are expected, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes_expected: Option<u64>,
}

/// A non-text output part finished on a turn.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutputPartFinished {
    /// The turn.
    pub turn: u64,
    /// The output id.
    pub part_id: String,
    /// The part index in the assistant message.
    pub index: u32,
    /// The modality in the wire's spelling.
    pub modality: Modality,
    /// How many bytes were stored.
    pub bytes: u64,
    /// The SHA-256 of the stored bytes.
    pub sha256: String,
    /// The blob id the bytes live in, when the service stored them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blob: Option<String>,
    /// Why the part failed, when it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}
