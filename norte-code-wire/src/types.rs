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

/// The name a loaded plugin reports to the host.
#[derive(
    Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(transparent)]
pub struct PluginId(String);

impl PluginId {
    /// Wraps a plugin name.
    #[must_use]
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    /// The name as a string slice.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for PluginId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Why the host did not inject a message a plugin requested.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginMessageRejection {
    /// Plugin messages are switched off globally.
    Disabled,
    /// The named plugin has no permission to ask for messages.
    PluginNotAllowed,
    /// The draft carried media while media is switched off.
    MediaNotAllowed,
    /// The draft was larger than the configured byte cap.
    TooLarge,
    /// The model does not accept one of the draft's modalities.
    UnsupportedModality,
    /// The turn already injected its allowed number of plugin messages.
    LimitReached,
    /// The reserved envelope could not be read.
    InvalidEnvelope,
}

impl PluginMessageRejection {
    /// A short reason for host-side display.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Disabled => "plugin messages are disabled",
            Self::PluginNotAllowed => "the plugin has no message permission",
            Self::MediaNotAllowed => "media is not allowed in plugin messages",
            Self::TooLarge => "the plugin message is too large",
            Self::UnsupportedModality => "the model does not accept the message parts",
            Self::LimitReached => "the turn reached its plugin message limit",
            Self::InvalidEnvelope => "the plugin returned an invalid host envelope",
        }
    }
}

/// One piece of media travelling with a message.
///
/// Local clients may provide `path`; remote clients should provide `blob` after
/// uploading through the host. The latter avoids shared-filesystem assumptions
/// and lets the service use its content-addressed store directly.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Attachment {
    /// The path to a local file, for in-process clients.
    #[serde(default)]
    pub path: String,
    /// A content-addressed blob already stored by the host, as its lowercase
    /// hex digest.
    ///
    /// It is the string the wire carries and not the server's parsed id: this
    /// crate is the shapes, and putting a parser here would be a parser every
    /// client has to agree with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blob: Option<String>,
    /// The media type, as `type/subtype`.
    pub mime: String,
    /// What the client called it, for a person reading the transcript.
    pub name: String,
    /// Media duration in milliseconds, for audio or video.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// Client-provided transcript for audio.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcript: Option<String>,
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

/// Metadata for one plugin managed by the remote host.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginInfo {
    /// Plugin name or installed library stem.
    pub name: String,
    /// Whether the plugin is enabled for the next host start.
    pub enabled: bool,
    /// Whether the host currently loaded it successfully.
    pub loaded: bool,
    /// Why loading failed, when it did; empty when it loaded or never tried.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub load_error: Option<String>,
    /// The repository it was installed from, when recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// The workspace package installed from that source, when recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package: Option<String>,
    /// The names of the tools this plugin declared.
    #[serde(default)]
    pub tools: Vec<String>,
    /// Slash commands this loaded plugin registered.
    #[serde(default)]
    pub commands: Vec<PluginCommandInfo>,
    /// Widget declarations clients may choose to display.
    #[serde(default)]
    pub widgets: Vec<crate::plugin_widgets::WidgetRegistration>,
}

/// Client-visible metadata for one plugin slash command.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginCommandInfo {
    /// Command name without its leading slash.
    pub name: String,
    /// Short description shown in autocomplete.
    pub description: String,
    /// Arguments in command order.
    #[serde(default)]
    pub arguments: Vec<PluginCommandArgumentInfo>,
}

/// Client-visible metadata and completions for one plugin command argument.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginCommandArgumentInfo {
    /// Argument name shown in help.
    pub name: String,
    /// Short explanation shown in help.
    pub description: String,
    /// Whether a value must be provided.
    pub required: bool,
    /// Closed choices, or an empty list for free text.
    #[serde(default)]
    pub choices: Vec<String>,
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

/// One kind of content a model accepts or produces.
///
/// It is Norte's own enum, not a copy: the catalogue, the host and the clients
/// all name the same type, so a modality the engine adds reaches every one of
/// them at once instead of being mapped between two spellings.
///
/// `File` in a catalogue entry is Norte's `Document`, which is what a PDF is.
pub use norte::{MediaKind, Modality};

/// Where a provider's key comes from, as the host resolves it.
///
/// Only `File` can be removed from a client: environment variables and
/// keyring entries are not in the secrets file. `Unknown` is what an older
/// host sends, so clients stay conservative until they hear otherwise.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKeySource {
    /// The provider needs no key.
    NotNeeded,
    /// A set environment variable supplies the key.
    Environment,
    /// The 0600 secrets file supplies the key.
    File,
    /// The operating system keyring supplies the key.
    Keyring,
    /// No source currently holds a key.
    Missing,
    /// The host did not report a source.
    #[default]
    Unknown,
}

/// One provider as the editor shows it.
///
/// The wire is additive: a host may carry fields this build does not know
/// yet, and a client that refuses them is a client that crashes on upgrade
/// while the rest of the session keeps working. Unknown fields are ignored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogProviderInfo {
    /// The provider id.
    pub provider_id: String,
    /// The display name.
    pub name: String,
    /// The base URL of its preferred wire.
    pub api: Option<String>,
    /// Whether it lives in `providers.json`. A plugin's provider does not, and
    /// editing one here would be lost on the next start.
    pub from_file: bool,
    /// Whether any of its models is in use by a session.
    pub model_count: usize,
    /// The environment variables that name this provider's key, first set and
    /// non-blank wins. A provider with none needs no key.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub environment_keys: Vec<String>,
    /// Where the host found this provider's key. Defaults to `Unknown` for
    /// hosts that predate the field.
    #[serde(default)]
    pub key_source: ProviderKeySource,
}

/// One model as the editor shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogModelInfo {
    /// The provider id.
    pub provider: String,
    /// The model id.
    pub model: String,
    /// The display name.
    pub name: String,
    /// Whether it lives in `models.json`.
    pub from_file: bool,
}

/// One model the catalogue knows, flattened for a picker.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelInfo {
    /// The provider id.
    pub provider: String,
    /// The model id the provider expects.
    pub model: String,
    /// The display name.
    pub name: String,
    /// A one-line description.
    pub description: Option<String>,
    /// The context window, when known and plausible.
    pub max_context: Option<u64>,
    /// The output limit, when known and plausible.
    pub max_output: Option<u64>,
    /// Whether the model calls host functions.
    pub tools: bool,
    /// Accepted input modalities.
    pub input: Vec<Modality>,
    /// Produced output modalities.
    pub output: Vec<Modality>,
    /// The reasoning controls the host may offer.
    pub reasoning: ReasoningInfo,
    /// Whether the catalogue marks the model deprecated.
    pub deprecated: bool,
}

/// Where a background job stands.
///
/// It is RAEP's own job state, not a copy: the host writes it on the wire
/// (`JOB_LIST_RESULT`, `JOB_STATE`) and the service, the clients and the
/// prompt all read the same five outcomes. It is an enum and not a word: an
/// unknown variant in a payload is a parse error naming the variant, which is
/// the failure a reader can act on.
pub use raep_types::JobState;

/// The state a payload without one reads as: a job that just started.
#[must_use]
pub fn job_state_running() -> JobState {
    JobState::Running
}

/// The readings and spellings a job state needs beyond its variants.
///
/// `JobState` belongs to `raep-types`, so this crate cannot add inherent
/// methods to it; a trait is the only way to give every caller the same
/// answer instead of each one matching the enum again.
pub trait JobStateExt {
    /// Whether the job is still doing work.
    fn is_running(&self) -> bool;
    /// Whether the job is over.
    fn is_done(&self) -> bool;
    /// The word a person and the model read.
    fn label(&self) -> &'static str;
}

impl JobStateExt for JobState {
    fn is_running(&self) -> bool {
        *self == Self::Running
    }

    fn is_done(&self) -> bool {
        !self.is_running()
    }

    fn label(&self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Killed => "stopped",
            Self::TimedOut => "timed out",
        }
    }
}

/// Effective limits applied to a detached job.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobLimits {
    /// Runtime ceiling in seconds, when the runner is bounded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_s: Option<u64>,
    /// Maximum captured output in bytes, when the runner has an output cap.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_bytes: Option<u64>,
}

/// When the result of a detached job is offered to the agent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobTurnPolicy {
    /// Start a turn for every terminal job result.
    Always,
    /// Start a turn only for failed, killed, or timed-out jobs.
    OnFailure,
    /// Record the result for the next user turn without starting one.
    #[default]
    Never,
}

/// One background job, as a client sees it.
///
/// It is the registry's summary, flattened for the wire: the output is a string
/// rather than a byte buffer, the state is the word the model reads, and the
/// timings are milliseconds. A client that only lists jobs ignores the output;
/// one that checks a job reads it.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobInfo {
    /// The id the model was given.
    #[serde(default)]
    pub id: String,
    /// The tool call that started it, when a call did.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tool_call_id: String,
    /// Unix timestamp in milliseconds when it started.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub started_at: u64,
    /// The runtime and output bounds it was given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limits: Option<JobLimits>,
    /// The label, clipped to one line: a shell's script, a subagent's title.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
    /// Where it stands.
    #[serde(default = "job_state_running")]
    pub state: JobState,
    /// The exit code, once it ended on its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    /// Whether its time bound killed it.
    #[serde(default)]
    pub timed_out: bool,
    /// Milliseconds since it started.
    #[serde(default)]
    pub elapsed_ms: u64,
    /// The most recent output.
    #[serde(default)]
    pub output: String,
    /// Whether older output was dropped to stay within the buffer.
    #[serde(default)]
    pub dropped: bool,
    /// Total output bytes written, including bytes no longer retained.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub output_bytes_total: u64,
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_zero_u64(value: &u64) -> bool {
    *value == 0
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

/// Where a media part's bytes live.
///
/// Adjacently tagged, as the engine writes it: `tag = "source"` alone cannot
/// hold a variant whose payload is a string or the bytes themselves.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "source", content = "value")]
pub enum MediaSource {
    /// Bytes held in the blob store, as their lowercase hex digest.
    Blob(String),
    /// A URL the provider fetches itself.
    Url(String),
    /// A file the provider already holds.
    ProviderFile(ProviderFileRef),
    /// The bytes themselves, base64 in JSON.
    #[serde(with = "bytes_base64")]
    Inline(Vec<u8>),
}

/// A file a provider holds, so its bytes need not travel again.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderFileRef {
    /// The provider that holds the file.
    pub provider: String,
    /// The provider's id for the file.
    pub file_id: String,
    /// When the reference stops being usable, in RFC 3339, where it says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
    /// Durable fallback for the bytes, so an expired reference can be revived.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blob: Option<String>,
}

/// Descriptive fields a media part may carry. Every one is optional.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaMetadata {
    /// Length in milliseconds, for audio and video.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// Pixel width, for images and video.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    /// Pixel height, for images and video.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    /// A transcript the provider produced for audio.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcript: Option<String>,
    /// Anything else the provider sent, under its own key.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub extension: std::collections::BTreeMap<String, Value>,
}

impl MediaPart {
    /// The bytes, when they travel inline.
    #[must_use]
    pub fn inline_bytes(&self) -> &[u8] {
        match &self.source {
            MediaSource::Inline(bytes) => bytes,
            MediaSource::Blob(_) | MediaSource::Url(_) | MediaSource::ProviderFile(_) => &[],
        }
    }
}

/// One piece of media in a message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaPart {
    /// The kind of media.
    pub kind: norte::MediaKind,
    /// Where the bytes live.
    pub source: MediaSource,
    /// The media type, as `type/subtype`.
    pub mime: String,
    /// The descriptive fields.
    #[serde(default)]
    pub metadata: MediaMetadata,
}

/// Base64 in JSON, the encoding the engine writes inline media with.
mod bytes_base64 {
    use base64::Engine as _;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&base64::engine::general_purpose::STANDARD.encode(bytes))
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Vec<u8>, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        base64::engine::general_purpose::STANDARD
            .decode(value)
            .map_err(serde::de::Error::custom)
    }
}
