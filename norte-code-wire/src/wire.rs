//! The Norte Code client wire: requests and events.
//!
//! These are the shapes a client sends and a server answers with. They live in
//! this crate, next to the payloads and the resources, so a client that cannot
//! compile the engine (the browser) still speaks the whole protocol instead of
//! a hand-copied subset of it.

#![forbid(unsafe_code)]
#![allow(clippy::wildcard_imports)]

use serde::{Deserialize, Serialize};

use crate::resource::PlanSummary;
use crate::types::*;
use crate::{MediaPart, TelemetryOverview, TelemetryRecord, TelemetryWindow};

fn default_resume_replay() -> bool {
    true
}

/// One tool and the rule currently deciding whether it may run.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ToolInfo {
    /// The tool name.
    pub name: String,
    /// Whether a call is allowed.
    pub allowed: bool,
    /// `session`, `global`, or `default`.
    pub scope: String,
}

/// Which attachments a session fork copies from the source session.
///
/// Every flag defaults to `false`: an old fork that asked for no copies keeps
/// copying none. Whether uploads and outputs are copied by default, and what
/// the host does with the flags, is decided by the host, not by the wire.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ForkInclude {
    /// Whether the fork copies the source session's uploads.
    #[serde(default)]
    pub uploads: bool,
    /// Whether the fork copies the source session's produced outputs.
    #[serde(default)]
    pub outputs: bool,
    /// Whether the fork copies the source session's workspace.
    #[serde(default)]
    pub workspace: bool,
}

/// The strategy a `SESSION_COMPACT` uses when it names none.
const fn default_compact_strategy() -> CompactStrategy {
    CompactStrategy::Summarize
}

/// How a compaction replaces the history it removes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompactStrategy {
    /// Summarise the removed history and seed a fresh session with it.
    Summarize,
    /// Drop the removed history without summarising it.
    Truncate,
}

/// Why a compaction was requested.
///
/// Clients ask for manual compaction with [`CompactTrigger::Manual`].
/// `Auto` is reserved for the server itself: it names a compaction the
/// service started without a client request (for example the automatic
/// context-threshold compaction).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompactTrigger {
    /// A client asked for compaction explicitly.
    #[default]
    Manual,
    /// The server started compaction on its own (automatic).
    Auto,
}

/// What happens to the workspace when history is rewound.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RewindWorkspace {
    /// Leave the workspace files as they are.
    Keep,
    /// Restore the workspace to the snapshot at the rewind point.
    Restore,
}

/// The shape a service event's turn answer must take.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResponseFormatType {
    /// Plain text.
    Text,
    /// JSON validated against [`ResponseFormat::schema`].
    JsonSchema,
}

/// The shape a `SendMessage` turn's final answer must take.
///
/// The wire key is `type`, as the standard names it: `{"type":"text"}` or
/// `{"type":"json_schema","schema":...,"strict":...}`. The Rust field is
/// called `kind` because `type` is a keyword.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResponseFormat {
    /// Which shape the answer takes.
    #[serde(rename = "type")]
    pub kind: ResponseFormatType,
    /// The JSON Schema the `json_schema` answer must validate against.
    ///
    /// At most 16 KiB with local `$ref` only, as the standard requires; the
    /// host validates that, not the wire.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<serde_json::Value>,
    /// Whether a schema-invalid answer fails the turn, instead of earning a
    /// correction message to the provider.
    #[serde(default)]
    pub strict: bool,
}

/// A modality a model may produce for a turn.
///
/// The wire's name for what a client asks for in `SendMessage.output`: plain
/// text, rendered media, or a document. It mirrors [`Modality`] for output,
/// saying what the service may hand back rather than what it accepts as
/// input; input keeps using `Modality` and `Attachment`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputModality {
    /// Plain text.
    Text,
    /// An image.
    Image,
    /// Recorded audio.
    Audio,
    /// Recorded video.
    Video,
    /// A document, which is what a PDF is.
    Document,
}

/// A model chosen for a session and not yet applied.
///
/// A provider/model pair is never one string: a model id may carry slashes
/// of its own, so the two are never written as one to be taken apart again.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PendingModel {
    /// The provider that serves it.
    pub provider: String,
    /// The model id.
    pub model: String,
}

/// A model, reasoning or budget change waiting for the next turn.
///
/// This is what a session configure with `apply: next_turn` carries: the
/// service stores it when the turn is busy and applies it when the next turn
/// starts. Every field is optional and means "change only this".
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PendingOverride {
    /// The model switch waiting for the next turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<PendingModel>,
    /// The reasoning setting waiting for the next turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<Reasoning>,
    /// The budget waiting for the next turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget: Option<Budget>,
}

/// When a session configure is applied.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigureApply {
    /// Apply immediately; refused when a turn is running.
    #[default]
    Now,
    /// Queue for the next turn boundary.
    NextTurn,
}

/// Which sections an export bundle carries.
/// The many bools here mirror the bundle's own include flags; the lint
/// that counts bools in a struct does not apply because unset sections
/// are worse (three-valued include state) than packed bools.
#[allow(clippy::struct_excessive_bools)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportInclude {
    /// Whether child session histories are included.
    #[serde(default)]
    pub children: bool,
    /// Whether uploaded blobs are included.
    #[serde(default)]
    pub uploads: bool,
    /// Whether detached job outputs are included.
    #[serde(default)]
    pub job_output: bool,
    /// Whether produced outputs are included.
    #[serde(default)]
    pub outputs: bool,
    /// Whether the workspace manifest is included.
    #[serde(default)]
    pub workspace: bool,
}

impl Default for ExportInclude {
    /// The host default: children, uploads, job output and outputs on.
    fn default() -> Self {
        Self {
            children: true,
            uploads: true,
            job_output: true,
            outputs: true,
            workspace: false,
        }
    }
}

/// What to do when an export is requested while a session is busy.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportQuiesce {
    /// Refuse with `SESSION_BUSY` when the session is not idle.
    #[default]
    Reject,
    /// Wait for the session to become idle before exporting.
    Wait {
        /// How long to wait, in seconds (0 means the default).
        #[serde(default)]
        timeout_s: u64,
    },
    /// Stop the session's background jobs first, then export.
    KillJobs,
}

/// The declared side effects of one tool call that a rewind removed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SideEffect {
    /// The tool call id.
    pub tool_call_id: String,
    /// The tool name the model called.
    pub tool_name: String,
    /// The declared side effects, in the wire's spelling.
    pub side_effects: String,
}

/// A client request: a numbered command for the service.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientRequest {
    /// Chosen by the client and echoed on every event that answers it.
    pub request_id: u64,
    /// What to do.
    pub kind: ClientRequestKind,
}

/// The command itself.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ClientRequestKind {
    /// Create a session and answer with [`ServerEventKind::SessionCreated`].
    CreateSession {
        /// A human label for the session.
        title: Option<String>,
    },
    /// List the known sessions.
    ListSessions,
    /// Copy a session's history into a new session.
    ForkSession {
        /// The session to copy.
        session: SessionKey,
        /// A label for the copy.
        title: Option<String>,
        /// The terminal turn to fork from. Defaults to the latest terminal turn.
        #[serde(default)]
        from_turn_id: Option<String>,
        /// Whether the named turn is included. Defaults to true.
        #[serde(default)]
        inclusive: Option<bool>,
        /// Whether usage counters are carried to the fork. Defaults to true.
        #[serde(default)]
        carry_usage: Option<bool>,
        /// The agent the fork runs on, when it is not the source session's
        /// agent. `None` keeps the source session's agent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent_id: Option<String>,
        /// Which attachments the fork copies. `None` copies none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        include: Option<ForkInclude>,
    },
    /// Rename a session.
    RenameSession {
        /// The session.
        session: SessionKey,
        /// The new label.
        title: String,
    },
    /// Delete a session.
    DeleteSession {
        /// The session.
        session: SessionKey,
    },
    /// Start a turn. With no session, one is created first.
    SendMessage {
        /// The session, or `None` to create one.
        session: Option<SessionKey>,
        /// The user message.
        text: String,
        /// Media to send beside the text, in the order it should appear.
        ///
        /// The bytes are the host's to store: a client puts them in the blob
        /// store it shares with the service and names the blob here, which is
        /// what the engine does with media the vendor returns. That keeps a
        /// pasted photo out of the wire *and* out of the session: what is
        /// stored is one blob, named from both sides.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<Attachment>,
        /// A budget for this message only.
        budget: Option<Budget>,
        /// A reasoning override for this message only.
        reasoning: Option<Reasoning>,
        /// The modalities this turn may produce, in the order it should
        /// produce them.
        ///
        /// An empty list produces text, as a turn always has. This is what
        /// the host validates against the negotiated output modalities; the
        /// service itself only answers with text.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        output: Vec<OutputModality>,
        /// The shape the turn's final answer must take.
        ///
        /// `None` is a plain text answer, the default. A host that cannot
        /// produce the shape refuses the request instead of ignoring it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        response_format: Option<ResponseFormat>,
        /// Caller metadata (RFC 12.4): an opaque object of at most 4 KiB,
        /// stored with the turn and never shown to the model.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        metadata: Option<serde_json::Value>,
        /// Whether the client is attaching to a session that already has a
        /// history, and wants it replayed before the answer.
        ///
        /// A client that starts blank cannot tell what the session holds, so it
        /// asks for the transcript. The service used to infer this from the
        /// request having no message, which is true for a resume and false for
        /// `run --session KEY`: a message sent to an existing session got no
        /// transcript at all.
        #[serde(default)]
        replay: bool,
    },
    /// Ask the running turn to stop.
    CancelTurn {
        /// The session.
        session: SessionKey,
    },
    /// Stop a session's background jobs.
    StopJobs {
        /// The session.
        session: SessionKey,
        /// One job by id, or every job of the session when omitted.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    /// Stop waiting for the running call and leave it running.
    ///
    /// The turn keeps its process and gives up its hold on it: the call answers
    /// as a background job does, and its output arrives as a message.
    DetachTurn {
        /// The session.
        session: SessionKey,
    },
    /// List the background jobs of a session.
    ListJobs {
        /// The session.
        session: SessionKey,
    },
    /// Continue a session that is parked or interrupted.
    Resume {
        /// The session.
        session: SessionKey,
        /// Whether to replay the committed transcript before continuing.
        #[serde(default = "default_resume_replay")]
        replay: bool,
    },
    /// Switch the session's model at a turn boundary.
    SetModel {
        /// The session.
        session: SessionKey,
        /// The provider that serves it.
        provider: String,
        /// The model id.
        model: String,
    },
    /// Set the reasoning setting for a scope.
    SetReasoning {
        /// The session.
        session: SessionKey,
        /// Whether the setting applies to the session or one message.
        scope: ReasoningScope,
        /// The setting.
        reasoning: Reasoning,
    },
    /// Set a session budget.
    SetBudget {
        /// The session.
        session: SessionKey,
        /// The budget.
        budget: Budget,
    },
    /// Compact the session now.
    Compact {
        /// The session.
        session: SessionKey,
    },
    /// List the models the catalogue knows.
    ListModels,
    /// List the catalogue with its origin: what is editable in the files and
    /// what a plugin injected.
    ListCatalog,
    /// Re-read the catalogue files.
    ///
    /// It reads the two files the host owns — the providers and the models —
    /// and replaces what is in memory. Nothing is fetched: the files are a
    /// person's, and a plugin that writes them is what changes them.
    RefreshCatalog,
    /// Add or replace a provider in `providers.json`.
    ///
    /// Only catalogue files are written: a provider a plugin injects is the
    /// plugin's, and editing it here would be overwritten on the next start.
    CatalogUpsertProvider {
        /// The provider id, the key it lives under in the file.
        provider_id: String,
        /// The entry to write under that key.
        provider: crate::catalog::Provider,
    },
    /// Remove a provider and every model that names it.
    CatalogRemoveProvider {
        /// The provider id to remove.
        provider_id: String,
    },
    /// Add or replace a model in `models.json`, keyed by `provider_id` + `id`.
    CatalogUpsertModel {
        /// The entry to write.
        model: Box<crate::catalog::Model>,
    },
    /// Remove one model from `models.json`.
    CatalogRemoveModel {
        /// The provider the model belongs to.
        provider_id: String,
        /// The model id the provider expects.
        model_id: String,
    },
    /// List the plans of a session, newest first.
    ListPlans {
        /// The session whose plans are listed.
        session: SessionKey,
    },
    /// List the installed Agent Skills.
    ListSkills,
    /// Re-scan the skills roots.
    RefreshSkills,
    /// List plugins installed on the remote host.
    ListPlugins,
    /// Run a plugin slash command on an attached session.
    RunCommand {
        /// The attached session whose plugin context applies.
        session: SessionKey,
        /// The globally unique command name without `/`.
        command: String,
        /// Parsed arguments after the command name.
        arguments: Vec<String>,
    },
    /// Install one plugin from a remote git repository.
    InstallPlugin {
        /// Repository URL.
        url: String,
        /// Optional workspace package.
        package: Option<String>,
        /// Install every plugin package in the workspace.
        all: bool,
    },
    /// Update one plugin, or every plugin with a recorded source.
    UpdatePlugins {
        /// Optional plugin name.
        name: Option<String>,
    },
    /// Remove one plugin.
    RemovePlugin {
        /// Plugin name.
        name: String,
    },
    /// Enable or disable one plugin on the remote host.
    SetPluginEnabled {
        /// Plugin name.
        name: String,
        /// Desired state.
        enabled: bool,
    },
    /// Report the ledger's totals.
    CostReport {
        /// One session, or every session.
        session: Option<SessionKey>,
    },
    /// Return provider request telemetry from the service host.
    ListTelemetry {
        /// One session, or every session.
        session: Option<SessionKey>,
    },
    /// Return the computed telemetry overview: totals, series and per
    /// provider, model and session buckets.
    ListTelemetryOverview {
        /// How far back to look.
        window: TelemetryWindow,
        /// How many recent requests to include.
        recent: Option<usize>,
    },
    /// Return tool rules as evaluated by the service host.
    ListTools {
        /// The session whose rules should be shown.
        session: Option<SessionKey>,
    },
    /// Return MCP server state from the service host.
    ListMcp,
    /// Rebuild MCP connections from the service configuration.
    RefreshMcp,
    /// Change one agent's own settings: its approval rules, its MCP
    /// servers, or its compaction.
    ///
    /// One command for every edit of an agent, so a client has one place to
    /// change any of them and the answer is the agent as it now stands.
    ConfigureAgent {
        /// The agent to change. An empty id means the host's default agent.
        agent_id: String,
        /// What to change.
        change: AgentEdit,
    },
    /// Compact a session now, with an explicit strategy.
    ///
    /// This is the wire form of `SESSION_COMPACT`; the plain [`Compact`]
    /// variant keeps the one-argument shape for clients that name no
    /// strategy. At most one compaction runs at a time: a request while one
    /// is running, or while a turn is active, is refused.
    SessionCompact {
        /// The session.
        session: SessionKey,
        /// How the removed history is replaced.
        strategy: CompactStrategy,
        /// How many of the most recent turns to keep verbatim, when stated.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        keep_last_turns: Option<u32>,
        /// Guidance for the summary, at most 1 KiB, when stated.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        instructions: Option<String>,
        /// Why compaction was requested. Clients send `manual`; `auto`
        /// names a compaction the server started on its own.
        #[serde(default)]
        trigger: CompactTrigger,
    },
    /// Pin or unpin turns so compaction keeps them verbatim.
    ContextPin {
        /// The session.
        session: SessionKey,
        /// The turns to pin or unpin.
        turn_ids: Vec<String>,
        /// Whether to pin them (`true`) or unpin them (`false`).
        pinned: bool,
    },
    /// Rewind a session to a turn, dropping everything after it.
    SessionRewind {
        /// The session.
        session: SessionKey,
        /// The turn to rewind to.
        to_turn_id: String,
        /// Whether to rewind that turn as well. Defaults to `false`.
        #[serde(default)]
        inclusive: bool,
        /// Whether to cancel a pending turn. Defaults to `false`.
        #[serde(default)]
        cancel_pending: bool,
        /// What happens to the workspace files.
        workspace: RewindWorkspace,
    },
    /// Fetch one page of a session's history.
    HistoryGet {
        /// The session.
        session: SessionKey,
        /// The page ends before this turn, when stated.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before_turn_id: Option<String>,
        /// How many items the page holds.
        limit: u32,
        /// Whether rewound items are included.
        include_rewound: bool,
    },
    /// Export a session as a bundle the host packages.
    SessionExport {
        /// The session to export.
        session: SessionKey,
        /// Which sections the bundle carries.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        include: Option<ExportInclude>,
        /// What to do when the session is busy.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        quiesce: Option<ExportQuiesce>,
    },
    /// Import a bundle produced by [`ClientRequestKind::SessionExport`].
    SessionImport {
        /// The bundle as JSON (the host unpacks the archive form).
        bundle: serde_json::Value,
        /// The JWK that decrypts an encrypted bundle, when one was supplied.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        decryption_jwk: Option<serde_json::Value>,
    },
    /// Store a provider key in the host's key store.
    SaveSecret {
        /// The provider the key belongs to.
        provider: String,
        /// The secret value.
        key: String,
    },
    /// Remove a provider key from the host's key store.
    DeleteSecret {
        /// The provider the key belongs to.
        provider: String,
    },
}

/// What a replayed message carries, so the client renders it the way the
/// conversation originally drew it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReplayedKind {
    /// Plain text the model or the human said.
    Text,
    /// Reasoning the model produced.
    Reasoning,
    /// A tool call the model asked for.
    ToolCall,
    /// The result of a tool call.
    ToolResult,
    /// A refusal the model produced.
    Refusal,
}

/// One item of a history page.
///
/// The wire's plain form of one history entry: who spoke, what they said, and
/// when. A host that keeps more — a rewound flag, an origin, a tool call —
/// maps it onto these fields; the data the wire has no field for stays in
/// `provenance`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryItem {
    /// The item's stable id.
    pub id: String,
    /// The kind of history item.
    pub kind: HistoryItemKind,
    /// The item's text.
    pub content: String,
    /// When it was created, as Unix milliseconds.
    pub created_at: i64,
    /// The turn it belongs to, when it belongs to one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    /// Who spoke.
    pub role: MessageRole,
    /// What the host knows about where the item came from, when it knows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<serde_json::Value>,
}

/// One edit to an agent's settings.
///
/// Each variant names the field it owns, so an edit is a subset of the agent
/// and never a whole document written back: a client that changes the
/// compaction threshold cannot drop an MCP server it never read.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "change", rename_all = "snake_case", deny_unknown_fields)]
pub enum AgentEdit {
    /// Allow or deny one tool.
    Approval {
        /// The tool.
        tool: String,
        /// Whether it is allowed.
        allow: bool,
        /// Where the rule applies.
        scope: RuleScope,
        /// The session a session rule belongs to; ignored for a global one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<SessionKey>,
    },
    /// Forget a tool's rule.
    ForgetApproval {
        /// The tool.
        tool: String,
        /// Which rule to forget.
        scope: RuleScope,
        /// The session a session rule belongs to; ignored for a global one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<SessionKey>,
    },
    /// Add, remove, enable or disable one MCP server.
    Mcp {
        /// What to do with it.
        action: McpAction,
    },
    /// Change one compaction setting.
    Compaction {
        /// The setting.
        setting: CompactionSetting,
    },
    /// Change one confinement setting.
    Confinement {
        /// The setting.
        setting: ConfinementSetting,
    },
}

/// One confinement setting and its new value.
///
/// Confinement is what bounds a tool: the workspace gate on its paths and the
/// sandbox around a shell command. Each is a separate switch because each
/// answers a different question.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "setting", rename_all = "snake_case", deny_unknown_fields)]
pub enum ConfinementSetting {
    /// Whether tool paths are confined to the workspace.
    WorkspaceOnly {
        /// The new value.
        workspace_only: bool,
    },
    /// Whether shell commands run in the platform sandbox.
    Sandbox {
        /// The new value.
        sandbox: bool,
    },
    /// Whether the sandboxed command may use the network.
    SandboxNetwork {
        /// The new value.
        network: bool,
    },
}

/// One change to an agent's MCP servers.
///
/// The same closed set the config holds: a server is a command with arguments
/// and environment, or a remote URL, and it is on or off. An edit names one
/// server and what to do with it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum McpAction {
    /// Configure a server, replacing any entry of the same name.
    Add {
        /// The server's name.
        server: String,
        /// How it is reached.
        target: McpTarget,
        /// Whether it starts enabled.
        enabled: bool,
    },
    /// Forget a server.
    Remove {
        /// The server's name.
        server: String,
    },
    /// Start or stop using a configured server.
    SetEnabled {
        /// The server's name.
        server: String,
        /// Whether it is on.
        enabled: bool,
    },
}

/// How an MCP server is reached.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum McpTarget {
    /// A program speaking the protocol over its standard streams.
    Stdio {
        /// The program.
        command: String,
        /// Its arguments.
        #[serde(default)]
        args: Vec<String>,
        /// Extra environment for the child.
        #[serde(default)]
        env: std::collections::BTreeMap<String, String>,
    },
    /// A Streamable HTTP endpoint.
    Remote {
        /// The endpoint.
        url: String,
    },
}

/// When an automatic compaction may run, as an edit names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompactionWhen {
    /// Only at an idle turn boundary.
    Idle,
    /// At the first safe request boundary inside a turn.
    Eager,
}

/// Where an approval rule applies.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleScope {
    /// This session only, kept with the session.
    Session,
    /// This agent, in its config file.
    Global,
}

/// One compaction setting and its new value.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "setting", rename_all = "snake_case", deny_unknown_fields)]
pub enum CompactionSetting {
    /// Whether compaction may run.
    Enabled {
        /// The new value.
        enabled: bool,
    },
    /// The used-context fraction that triggers it.
    Threshold {
        /// A fraction in `(0, 1]`.
        threshold: f64,
    },
    /// When it may run.
    Trigger {
        /// The trigger.
        trigger: CompactionWhen,
    },
    /// How many recent messages stay verbatim.
    KeepRecent {
        /// At least one.
        keep_recent: usize,
    },
}

/// The role a portable text history may carry.
///
/// The text bundle formats (export, import, the RAEP history page) restore only
/// what a person or the model said; tool and system content is either
/// reproducible or the host's own.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TextRole {
    /// A user message.
    User,
    /// An assistant message.
    Assistant,
}

/// The kind of one history item.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum HistoryItemKind {
    /// User-authored text.
    User,
    /// Assistant-authored text.
    Assistant,
    /// Tool output.
    Tool,
    /// A system event.
    SystemEvent,
    /// Assistant reasoning.
    Reasoning,
    /// A tool invocation.
    ToolCall,
    /// A tool result.
    ToolResult,
    /// A refusal.
    Refusal,
}

/// A `SESSION_COMPACT` body: how the removed history is replaced.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionCompactRequest {
    /// How the removed history is replaced.
    #[serde(default = "default_compact_strategy")]
    pub strategy: CompactStrategy,
    /// How many of the most recent turns to keep verbatim, when stated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_last_turns: Option<u32>,
    /// Guidance for the summary, when stated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    /// Why compaction was requested.
    #[serde(default)]
    pub trigger: CompactTrigger,
}

/// A `JOB_LIST` body: which jobs to list, and how many.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobListRequest {
    /// Only jobs in these states, or every state when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<Vec<crate::JobStatus>>,
    /// How many jobs to return.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u64>,
}

/// A `HISTORY_GET` body.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryGetRequest {
    /// The page ends before this turn, when stated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_turn_id: Option<String>,
    /// How many items the page holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u64>,
    /// Whether rewound items are included.
    #[serde(default)]
    pub include_rewound: bool,
}

/// A `SESSION_EXPORT` body.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportRequest {
    /// Which sections the bundle carries.
    #[serde(default)]
    pub include: ExportInclude,
    /// What to do when the session is busy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quiesce: Option<ExportQuiesce>,
    /// How long to wait for an idle session, with `quiesce: wait`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_timeout_s: Option<u64>,
    /// The JWK an encrypted export is sealed to, when one was supplied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encrypt: Option<serde_json::Value>,
}

/// A `SESSION_FORK` body.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ForkRequest {
    /// The fork source, when a client repeats it from the envelope.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// A label for the copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The terminal turn to fork from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_turn_id: Option<String>,
    /// Whether the named turn is included.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inclusive: Option<bool>,
    /// Whether usage counters are carried to the fork.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub carry_usage: Option<bool>,
    /// The agent the fork runs on, when it is not the source's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    /// Which attachments the fork copies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include: Option<ForkInclude>,
}

/// A `SESSION_REWIND` body.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RewindRequest {
    /// The turn to rewind to.
    pub to_turn_id: String,
    /// Whether that turn itself is removed.
    #[serde(default)]
    pub inclusive: bool,
    /// Whether a pending turn is cancelled.
    #[serde(default)]
    pub cancel_pending: bool,
    /// What happens to the workspace files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<RewindWorkspace>,
}

/// What a turn that is still running is doing, as an attaching client reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActiveTurnPhase {
    /// Accepted, before the service reported its first event.
    Accepted,
    /// Waiting on the provider.
    CallingProvider,
    /// Running a tool call.
    ExecutingTool,
}

/// A turn that was still running when a client attached.
///
/// The attach carries it so a client that starts blank knows the session is
/// busy, can address the turn, and can offer to cancel it. Without it the
/// stream looked idle while the host kept working.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActiveTurnInfo {
    /// The turn id the client cancels with.
    pub turn_id: String,
    /// What it is doing.
    pub phase: ActiveTurnPhase,
}

/// The reason a cancelled turn reports.
///
/// It is the one spelling of the cancellation reason: the service writes it
/// into `TurnStopped` and hosts read it back to tell a cancel from a failure.
pub const TURN_CANCELLED_REASON: &str = "cancelled";

/// A turn's live phase, between its start and its terminal state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnPhaseName {
    /// Accepted, waiting for the turn already running.
    Queued,
    /// Waiting on the provider.
    CallingProvider,
    /// Running a tool call.
    ExecutingTool,
    /// Waiting for a person to approve a call.
    AwaitingApproval,
}

/// A service event: a numbered answer to a [`ClientRequest`].
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerEvent {
    /// The request this event answers.
    pub request_id: u64,
    /// The session it is about, when it is about one.
    pub session: Option<SessionKey>,
    /// What happened.
    pub kind: ServerEventKind,
}

/// The event itself.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum ServerEventKind {
    /// A session now exists.
    SessionCreated {
        /// Its label.
        title: Option<String>,
    },
    /// The known sessions.
    SessionList {
        /// One entry per session.
        sessions: Vec<SessionInfo>,
    },
    /// A session was deleted.
    SessionDeleted,
    /// A session was renamed.
    SessionRenamed {
        /// The new label.
        title: String,
    },
    /// A session was copied.
    SessionForked {
        /// The session the copy was made from.
        from: SessionKey,
        /// The terminal turn copied into the fork.
        #[serde(default)]
        from_turn_id: Option<String>,
        /// The title of the fork.
        #[serde(default)]
        title: Option<String>,
    },
    /// A turn started.
    TurnStarted {
        /// The turn number.
        turn: u64,
    },
    /// A turn was already running when the client attached.
    ///
    /// Sent right after the replay of an attach, so a client that reconnects
    /// mid-turn restores the running turn instead of showing an idle session.
    TurnActive {
        /// The turn and what it is doing.
        turn: ActiveTurnInfo,
    },
    /// The turn moved to a new live phase.
    ///
    /// The host reports the phases between a turn's start and its terminal
    /// state so a client can say what the turn is doing. They are not turn
    /// boundaries: `TurnFinished`/`TurnStopped` still end the turn.
    TurnPhase {
        /// The turn.
        turn: u64,
        /// What it is doing now.
        phase: TurnPhaseName,
    },
    /// The host accepted a user input and named the turn it will run as.
    InputAccepted {
        /// The turn.
        turn_id: String,
        /// Whether it waits behind the turn already running.
        #[serde(default)]
        queued: bool,
    },
    /// A stream delta.
    Delta {
        /// The turn.
        turn: u64,
        /// The delta.
        delta: Delta,
    },
    /// A complete generated media part, ready for durable host storage.
    MediaPartCompleted {
        /// The turn.
        turn: u64,
        /// The part's index in the assistant message.
        index: u32,
        /// The generated media and its metadata.
        media: MediaPart,
    },
    /// A tool call started.
    ToolStarted {
        /// The turn.
        turn: u64,
        /// The call.
        call_id: String,
        /// The tool.
        tool: String,
        /// The arguments the call runs with, when they can be recovered.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        arguments: Option<serde_json::Value>,
        /// The file's contents before an `edit`, when the host captured them.
        ///
        /// The host snapshots the target immediately before the executor runs,
        /// so a preview can show the original lines even when the tool has
        /// already written the file by the time the client renders the event.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<String>,
        /// The plugin that declared this tool, when it came from one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        origin: Option<crate::payload::PluginToolOrigin>,
    },
    /// A chunk of a running tool's output, as it arrives.
    ///
    /// A tool that streams — the shell executor does — reports what it reads
    /// while it reads it. The chunks are a view, not the result: the result is
    /// `ToolFinished`, and a client that ignores these only loses the live
    /// view.
    ToolOutput {
        /// The turn.
        turn: u64,
        /// The call the output belongs to.
        call_id: String,
        /// The tool.
        tool: String,
        /// Which stream the bytes came from: `stdout` or `stderr`.
        stream: OutputStream,
        /// The text, already redacted by the tool and decoded as UTF-8.
        text: String,
        /// Whether this chunk closes that stream.
        #[serde(default)]
        last: bool,
    },
    /// A plugin asked the host to add a user-role message.
    PluginMessageInjected {
        /// The plugin that supplied the message.
        plugin_id: PluginId,
        /// The call whose tool result carried the effect.
        call_id: String,
        /// The number of parts in the injected message.
        parts: usize,
    },
    /// The host refused a plugin's request for a user-role message.
    PluginMessageRejected {
        /// The plugin that supplied the message.
        plugin_id: PluginId,
        /// The call whose tool result carried the effect.
        call_id: String,
        /// Why the host refused it.
        reason: PluginMessageRejection,
    },
    /// A tool call finished.
    ToolFinished {
        /// The turn.
        turn: u64,
        /// The call.
        call_id: String,
        /// The tool.
        tool: String,
        /// Whether the tool reported an error.
        is_error: bool,
        /// The error text the model saw, when the tool failed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
        /// The text the tool returned, when it succeeded and the host kept it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output: Option<String>,
        /// Whether `output` was shortened for the wire.
        #[serde(default)]
        truncated: bool,
        /// Whether the call was let go of rather than finished.
        ///
        /// A detached call is reported as an error like any other — it did not
        /// run to the end, and the model is told so — but it did not fail: it
        /// was asked to stop waiting. A client that draws every error as a
        /// failure needs the difference, and reading it out of the text would be
        /// guessing at a string the tool owns.
        #[serde(default)]
        detached: bool,
        /// How long it ran, in milliseconds.
        duration_ms: u64,
    },
    /// A model request was reconstructed: its usage and reported cost.
    RequestReconstructed {
        /// The turn.
        turn: u64,
        /// The request's index within the turn.
        index: u64,
        /// The tokens the provider reported.
        usage: Usage,
        /// The cost the provider reported, in USD.
        cost_usd: Option<f64>,
        /// Whether the answer's text was truncated by the output budget.
        truncated: bool,
        /// How long the request took, including streaming.
        #[serde(default)]
        duration_ms: u64,
        /// Time to the first answer token, when one arrived.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        first_token_ms: Option<u64>,
        /// Answer tokens per second of generation, when both are known.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tokens_per_second: Option<f64>,
        /// Whether the provider served any prompt token from cache.
        #[serde(default)]
        cache_hit: bool,
        /// The provider that served the request, when the host reports it.
        ///
        /// A session can switch models between turns, so the transcript's
        /// footer names what actually answered each one rather than the
        /// session's current model.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        provider: Option<String>,
        /// The model that served the request, when the host reports it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        /// Tools the model called while producing this message, in order.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        tools: Vec<String>,
    },
    /// A commit landed.
    Committed {
        /// The turn.
        turn: u64,
        /// The session version the commit reached.
        version: u64,
    },
    /// One past message of a session, sent when it is resumed so the client can
    /// show where the conversation was. Only the most recent messages are sent,
    /// and never across a compaction boundary.
    MessageReplayed {
        /// A monotonic index in the replay, starting at 1.
        index: u64,
        /// Who spoke.
        role: MessageRole,
        /// What kind of content this carries, so the client renders it as the
        /// conversation originally drew it rather than as one block of text.
        kind: ReplayedKind,
        /// The content's text.
        text: String,
    },
    /// The session's task list, as the last `todo` call left it.
    ///
    /// The list is the model's, written through the `todo` tool and part of the
    /// conversation, but a client that just attached has not seen that call —
    /// the replay shows messages, and the list is a widget above the input. This
    /// is sent once in a resume's prefix, from the same call the model made, so
    /// the widget comes back with the session instead of starting empty until
    /// the model happens to write it again.
    SessionTodos {
        /// One entry per task, in the model's order.
        todos: Vec<TodoInfo>,
    },
    /// Compaction started.
    CompactionStarted {
        /// Why it started.
        #[serde(default)]
        reason: CompactionReason,
    },
    /// Compaction finished, possibly with a new Norte session behind the same
    /// logical one.
    CompactionFinished {
        /// Whether compaction happened.
        compacted: bool,
        /// The new Norte session id, when one was created.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        norte_session: Option<String>,
        /// The summary the model produced, which is what the fresh session is
        /// seeded with. Sent so a client can show what the history was replaced
        /// by, which is the only way to judge a summary after the fact; a
        /// client that does not care ignores it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        summary: Option<String>,
        /// Why it failed, when it did. History is unchanged in that case.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// A budget crossed its warning threshold.
    BudgetWarning {
        /// What was measured.
        scope: BudgetScope,
        /// The unit the figures are in.
        unit: BudgetUnit,
        /// What was spent.
        spent: f64,
        /// The limit.
        limit: f64,
    },
    /// A budget was exhausted.
    BudgetExceeded {
        /// What was measured.
        scope: BudgetScope,
        /// The unit the figures are in.
        unit: BudgetUnit,
        /// What was spent.
        spent: f64,
        /// The limit.
        limit: f64,
        /// What the service did about it.
        action: BudgetAction,
    },
    /// The session's budget changed.
    BudgetChanged {
        /// The budget now in force, or `None` when it was cleared.
        budget: Option<Budget>,
    },
    /// The session's accumulated usage, sent when a client attaches.
    ///
    /// A resume starts a fresh client, so its counters begin at zero; without
    /// this it would report the totals of the messages it happens to see rather
    /// than the ones the session already spent. Sent once, in the prefix of a
    /// resume, and never for an ordinary turn.
    SessionStats {
        /// Input tokens summed over the session's reported requests.
        input_tokens: u64,
        /// Output tokens summed over the session's reported requests.
        output_tokens: u64,
        /// Prompt tokens the provider served from its cache, summed.
        #[serde(default)]
        cache_read_tokens: u64,
        /// Prompt tokens the provider wrote to its cache, summed.
        #[serde(default)]
        cache_write_tokens: u64,
        /// Provider-reported cost, summed, in USD.
        cost_usd: f64,
        /// Model requests reported for usage.
        requests: u64,
        /// How much of the context window the current history occupies.
        context_used: u64,
        /// The context window, when the model declares one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        context_window: Option<u64>,
    },
    /// The running cost total changed.
    CostUpdated {
        /// The total the provider reported, in USD.
        total_usd: f64,
        /// How many requests are in the total.
        requests: u64,
    },
    /// A response carried no cost.
    CostNotReported {
        /// How many requests so far carried no cost.
        requests: u64,
    },
    /// Provider request telemetry from the service host.
    Telemetry {
        /// Request rows, oldest first.
        records: Vec<TelemetryRecord>,
    },
    /// The computed telemetry overview: totals, series and per provider,
    /// model and session buckets, plus the newest requests.
    TelemetryOverview {
        /// Boxed: it dwarfs every other variant.
        overview: Box<TelemetryOverview>,
    },
    /// Tool approval state from the service host.
    ToolList {
        /// Tool rules, sorted by tool name.
        tools: Vec<ToolInfo>,
    },
    /// MCP server state from the service host.
    McpList {
        /// Connected servers.
        servers: Vec<McpInfo>,
        /// Servers that failed to start.
        failures: Vec<McpFailure>,
    },
    /// The plugins installed on the remote host.
    PluginList {
        /// Plugin metadata.
        plugins: Vec<PluginInfo>,
    },
    /// A plugin command finished running.
    PluginCommandCompleted {
        /// The command that ran.
        command: String,
        /// User-facing result text.
        message: String,
    },
    /// A plugin operation reported a step.
    ///
    /// Installing clones a repository and builds a whole workspace, which can
    /// take minutes; a page that showed nothing until the end would look hung.
    PluginProgress {
        /// The operation under way: `install`, `update` or `remove`.
        operation: String,
        /// The step it reached.
        step: u64,
        /// How many steps the operation has.
        total: u64,
        /// What the step is doing, in a few words.
        stage: String,
    },
    /// A plugin lifecycle operation completed.
    PluginChanged {
        /// Operation description.
        operation: String,
        /// Affected plugin name.
        name: String,
    },
    /// The host ended the turn on purpose.
    TurnStopped {
        /// Why the turn ended.
        reason: String,
    },
    /// The background jobs of one session.
    JobList {
        /// One entry per job, oldest first.
        jobs: Vec<JobInfo>,
    },
    /// Background jobs were stopped on request.
    ///
    /// It answers `StopJobs` rather than reporting a turn: stopping a job is
    /// not stopping the turn that started it, and a client that asked for one
    /// needs to know how many it reached.
    JobsStopped {
        /// How many jobs the request stopped.
        stopped: usize,
    },
    /// A detached tool call became a background job.
    JobStarted {
        /// The job's stable id.
        job_id: String,
        /// The tool call that started it.
        tool_call_id: String,
        /// The command or task description.
        command: String,
        /// Unix timestamp in milliseconds when the job started.
        #[serde(default)]
        started_at: u64,
        /// Effective runtime and output limits.
        #[serde(default)]
        limits: JobLimits,
    },
    /// A detached job wrote a chunk of output.
    JobProgressDelta {
        /// The job the output belongs to.
        job_id: String,
        /// Which output stream produced the chunk.
        stream: OutputStream,
        /// The text in this chunk.
        delta: String,
        /// Byte offset in the job's combined output.
        index: u64,
    },
    /// A background job reached a terminal state.
    JobFinished {
        /// Its final summary.
        job: JobInfo,
        /// Whether this result started a new turn.
        triggered_new_turn: bool,
        /// The turn started for this result, when one was started.
        #[serde(default)]
        new_turn_id: Option<u64>,
        /// The active turn that received this result, when one was injected.
        #[serde(default)]
        injected_into_turn_id: Option<u64>,
    },
    /// The engine applied a steering message to the request already in flight.
    SteerApplied {
        /// The names of the messages that reached the request.
        ids: Vec<String>,
        /// The messages themselves, in the order they were applied.
        ///
        /// A client shows them where the conversation reached, so the text has
        /// to travel with the notice: without it the client learns that its own
        /// message landed but has nothing to print, and a message it never saw
        /// (a finished job's report, which the human did not type) can only be
        /// shown by the client that is told its text.
        #[serde(default)]
        messages: Vec<String>,
    },
    /// The session's model changed.
    ModelChanged {
        /// The provider that serves it.
        provider: String,
        /// The new model id.
        model: String,
    },
    /// A model switch was accepted while the session was busy and will be
    /// applied at the next turn boundary.
    ModelQueued {
        /// The provider that will serve it.
        provider: String,
        /// The requested model id.
        model: String,
    },
    /// The session's reasoning setting was lowered to fit the new model.
    ReasoningDowngraded {
        /// What was asked for.
        from: String,
        /// What was applied.
        to: String,
        /// Why.
        reason: String,
    },
    /// The catalogue was re-read: how many models it now carries.
    CatalogUpdated {
        /// How many models it carries.
        models: usize,
    },
    /// A provider key was stored on the host.
    SecretSaved {
        /// The provider the key belongs to.
        provider: String,
    },
    /// A provider key was removed from the host's key store.
    SecretDeleted {
        /// The provider the key belonged to.
        provider: String,
    },
    /// The editable catalogue: the providers and models written in the files,
    /// with which of them came from a plugin and so cannot be edited here.
    CatalogDetail {
        /// One entry per provider, file and plugin alike.
        providers: Vec<CatalogProviderInfo>,
        /// One entry per model.
        models: Vec<CatalogModelInfo>,
    },
    /// The plans of a session.
    PlanList {
        /// One entry per plan.
        plans: Vec<PlanSummary>,
    },
    /// The models the catalogue knows.
    ModelList {
        /// One entry per model.
        models: Vec<ModelInfo>,
    },
    /// The installed Agent Skills.
    SkillList {
        /// One entry per valid skill.
        skills: Vec<SkillInfo>,
        /// Skills that were skipped, with the reason.
        warnings: Vec<String>,
    },
    /// The skills roots were re-scanned.
    SkillsUpdated {
        /// How many valid skills were found.
        skills: usize,
    },
    /// The turn ended.
    TurnFinished {
        /// The turn.
        turn: u64,
        /// The session phase it ended in.
        phase: Phase,
        /// Whether the turn committed an assistant message.
        committed: bool,
        /// Whether the final text validated against the turn's
        /// `response_format`, when one was requested.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output_schema_valid: Option<bool>,
    },
    /// A transient request failed and the host will retry it.
    ///
    /// The retry resumes the same session, so the user's message is not sent
    /// again. No `TurnFinished` follows until the retry succeeds or the host
    /// gives up.
    RetryScheduled {
        /// The turn.
        turn: u64,
        /// The retry that will run, starting at 1.
        attempt: u32,
        /// How long the host will wait before it retries.
        delay_ms: u64,
        /// Why the request failed, written for the person reading it.
        reason: String,
    },
    /// The wait before a retry is over and the request is running again.
    RetryStarted {
        /// The turn.
        turn: u64,
        /// The retry that is starting, counting from one.
        attempt: u32,
    },
    /// A request failed.
    Error {
        /// A machine-readable category.
        code: ErrorCode,
        /// A message written for the person reading it.
        message: String,
    },
    /// A session was exported (RFC 11.1).
    SessionExportReady {
        /// The export id.
        export_id: String,
        /// The bundle as JSON (this host does not build ZIP archives yet).
        bundle: serde_json::Value,
    },
    /// A session was imported (RFC 11.2).
    ImportResult {
        /// The new session id.
        session_id: String,
        /// Old id → new id.
        id_map: serde_json::Value,
    },
    /// A child session was started (RFC 8.2.10).
    ChildSessionStarted {
        /// The child session id.
        child_session_id: String,
        /// The child agent id.
        agent_id: String,
        /// The tool call that spawned it.
        tool_call_id: String,
        /// The delegation lifetime.
        lifetime: String,
        /// Task summary (up to 512 chars).
        task_summary: String,
    },
    /// A child session changed state (RFC 8.2.10).
    ChildSessionUpdated {
        /// The child session id.
        child_session_id: String,
        /// The new child state.
        state: crate::ChildState,
        /// Why it changed.
        reason: String,
        /// The child's final result, when it reached a terminal state.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        result: Option<serde_json::Value>,
        /// Whether the child's output validated against `output_schema`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output_schema_valid: Option<bool>,
    },
    /// Delegator state changed (RFC 8.2.11).
    DelegatorStateChanged {
        /// The child session id.
        child_session_id: String,
        /// Whether the delegator is suspended.
        delegator_suspended: bool,
        /// Who changed it: `client`, `server` or the parent agent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by: Option<String>,
        /// Messages held while the delegator is suspended.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        queued_messages: Option<usize>,
    },
    /// One page of a session's history, answering [`ClientRequestKind::HistoryGet`].
    HistoryPage {
        /// The page's items, oldest first.
        items: Vec<HistoryItem>,
        /// Whether an earlier page remains.
        has_more: bool,
    },
    /// History was rewound to a turn.
    HistoryRewound {
        /// The turn rewound to, in the wire's spelling.
        to_turn_id: String,
        /// Whether that turn itself was removed.
        inclusive: bool,
        /// The turns that were removed, oldest first.
        rewound_turn_ids: Vec<String>,
        /// The tool calls that ran in the removed turns, with their declared
        /// side effects. Calls whose declaration is `side_effects: none` are
        /// not repeated here.
        side_effects: Vec<SideEffect>,
        /// Whether the workspace was restored to the rewind point.
        workspace_restored: bool,
    },
    /// A non-text output part started on a turn.
    OutputPartStarted {
        /// The turn.
        turn: u64,
        /// The output id (the host's `part_id`).
        part_id: String,
        /// The part index in the assistant message.
        index: u32,
        /// The modality in the wire's spelling.
        modality: OutputModality,
        /// The MIME type, when the part names one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mime_type: Option<String>,
        /// Whether the bytes arrived with the stream.
        streamed: bool,
        /// How many bytes are expected, when known.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bytes_expected: Option<u64>,
    },
    /// A non-text output part finished on a turn.
    OutputPartFinished {
        /// The turn.
        turn: u64,
        /// The output id.
        part_id: String,
        /// The part index in the assistant message.
        index: u32,
        /// The modality in the wire's spelling.
        modality: OutputModality,
        /// How many bytes were stored.
        bytes: u64,
        /// The SHA-256 of the stored bytes.
        sha256: String,
        /// The blob id the bytes live in, when the service stored them.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        blob: Option<String>,
        /// Why the part failed, when it did.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
}

/// One piece of media travelling with a message.
///
/// It is a path, not the bytes: the client and the service share a filesystem,
/// and a pasted photo is a file either way. The service reads it where its blob
/// store is and files it there, so the bytes never travel on the wire.
impl ServerEvent {
    /// Builds an event answering `request_id`, about `session`.
    #[must_use]
    pub fn new(request_id: u64, session: Option<SessionKey>, kind: ServerEventKind) -> Self {
        Self {
            request_id,
            session,
            kind,
        }
    }

    /// A failure event.
    #[must_use]
    pub fn error(
        request_id: u64,
        session: Option<SessionKey>,
        code: ErrorCode,
        message: impl Into<String>,
    ) -> Self {
        Self::new(
            request_id,
            session,
            ServerEventKind::Error {
                code,
                message: message.into(),
            },
        )
    }
}

#[cfg(test)]
#[path = "wire_tests.rs"]
mod tests;
