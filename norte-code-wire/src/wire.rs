//! The Norte Code client wire: requests and events.
//!
//! These are the shapes a client sends and a server answers with. They live in
//! this crate, next to the payloads and the resources, so a client that cannot
//! compile the engine (the browser) still speaks the whole protocol instead of
//! a hand-copied subset of it.

#![forbid(unsafe_code)]
#![allow(clippy::wildcard_imports)]

use serde::{Deserialize, Serialize};

use crate::TelemetryWindow;
use crate::events::*;
use crate::payload::{ChildSessionStarted, ChildSessionUpdated, DelegatorStateChanged};
use crate::types::*;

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
    /// Which rule decides it.
    pub scope: RuleScope,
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
///
/// One `Include` per section, not a bool: a client that was upgraded may send
/// a section this build does not know, and `Unset` is different from `No` in a
/// patch. The flags are independent, so this is a set and not one state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportInclude {
    /// Whether child session histories are included.
    #[serde(default)]
    pub children: Include,
    /// Whether uploaded blobs are included.
    #[serde(default)]
    pub uploads: Include,
    /// Whether detached job outputs are included.
    #[serde(default)]
    pub job_output: Include,
    /// Whether produced outputs are included.
    #[serde(default)]
    pub outputs: Include,
    /// Whether the workspace manifest is included.
    #[serde(default)]
    pub workspace: Include,
}

/// Whether one section of an export bundle is wanted.
///
/// It reads from a boolean, which is what a client sends today, and writes as
/// its name, so `unset`, `yes` and `no` stay distinguishable in a response.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Include {
    /// The client did not say; the host default applies.
    #[default]
    Unset,
    /// Include the section.
    Yes,
    /// Leave the section out.
    No,
}

impl<'de> serde::Deserialize<'de> for Include {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(untagged)]
        enum Written {
            Flag(bool),
            Name(String),
        }

        Ok(match Written::deserialize(deserializer)? {
            Written::Flag(true) => Self::Yes,
            Written::Flag(false) => Self::No,
            Written::Name(name) => match name.as_str() {
                "unset" => Self::Unset,
                "yes" => Self::Yes,
                "no" => Self::No,
                other => {
                    return Err(serde::de::Error::unknown_variant(
                        other,
                        &["unset", "yes", "no"],
                    ));
                }
            },
        })
    }
}

impl Include {
    /// Whether the section is wanted.
    #[must_use]
    pub fn is_wanted(self) -> bool {
        matches!(self, Self::Yes)
    }
}

impl ExportInclude {
    /// Whether any section beyond the session itself is asked for.
    ///
    /// The sections are independent flags, not one state: a client may want
    /// uploads without job output. A host that supports none of them asks this
    /// instead of listing them.
    #[must_use]
    pub fn asks_for_more(self) -> bool {
        self.children.is_wanted()
            || self.uploads.is_wanted()
            || self.job_output.is_wanted()
            || self.outputs.is_wanted()
            || self.workspace.is_wanted()
    }
}

impl Default for ExportInclude {
    /// The host default: children, uploads, job output and outputs on.
    fn default() -> Self {
        Self {
            children: Include::Yes,
            uploads: Include::Yes,
            job_output: Include::Yes,
            outputs: Include::Yes,
            workspace: Include::No,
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
        /// A reasoning override for this message only.
        reasoning: Option<Reasoning>,
        /// The modalities this turn may produce, in the order it should
        /// produce them.
        ///
        /// An empty list produces text, as a turn always has. This is what
        /// the host validates against the negotiated output modalities; the
        /// service itself only answers with text.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        output: Vec<Modality>,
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
        /// The rows to return: filters, order and page.
        #[serde(default)]
        query: crate::RequestQuery,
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
    /// The tool call this item belongs to, for a call or its result.
    ///
    /// It is what lets a client match a result to its call: the order alone
    /// shifts every later result when one call has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_id: Option<String>,
}

/// One page of a session's history, as the host sends it.
///
/// It is the payload of `HISTORY_PAGE` and the body of a plain history request,
/// so the host that writes it and the client that reads it use this one shape.
/// `content` is either the text or an object naming its role, which is what an
/// older host wrote.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct HistoryPagePayload {
    /// The page's items, oldest first.
    #[serde(default)]
    pub items: Vec<HistoryItemPayload>,
    /// Whether an earlier page remains.
    #[serde(default)]
    pub has_more: bool,
    /// The spec's spelling of the same fact: another page exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
}

/// One item of a [`HistoryPagePayload`].
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct HistoryItemPayload {
    /// The item's stable id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// The turn it belongs to, in the wire's spelling.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    /// Who spoke.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<MessageRole>,
    /// What kind of content it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<HistoryItemKind>,
    /// The content, as text or as the older object form.
    #[serde(default)]
    pub content: HistoryContentPayload,
    /// When it was created, as Unix milliseconds.
    #[serde(default)]
    pub timestamp: i64,
    /// What the host knows about where it came from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<serde_json::Value>,
    /// Whether the item was removed from the active context by a rewind.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rewound: bool,
    /// Whether the host cut the content short.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truncated: Option<bool>,
    /// The tool call this item belongs to, for a call or its result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_id: Option<String>,
}

/// The content of one history item, in either shape a host has written.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub enum HistoryContentPayload {
    /// The text alone.
    Text(String),
    /// The text with the role beside it.
    Structured(HistoryContentDetails),
}

impl Default for HistoryContentPayload {
    fn default() -> Self {
        Self::Text(String::new())
    }
}

/// A history item's content with its role.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HistoryContentDetails {
    /// Who spoke.
    pub role: MessageRole,
    /// The text.
    pub content: String,
}

impl HistoryItemPayload {
    /// The item as the protocol's plain history entry.
    #[must_use]
    pub fn into_wire(self, index: usize) -> HistoryItem {
        let (speaker, content) = match self.content {
            HistoryContentPayload::Text(content) => (self.role, content),
            HistoryContentPayload::Structured(content) => (Some(content.role), content.content),
        };
        let role = speaker.unwrap_or(MessageRole::Unknown);
        let kind = self.kind.unwrap_or_else(|| role.history_item());
        HistoryItem {
            id: self.id.unwrap_or_else(|| {
                self.turn_id.as_ref().map_or_else(
                    || format!("history:{index}"),
                    |turn| format!("{turn}:{index}"),
                )
            }),
            kind,
            content,
            created_at: self.timestamp,
            turn_id: self.turn_id,
            role,
            provenance: self.origin,
            call_id: self.call_id,
        }
    }
}

/// History was rewound to a turn, as the host reports it.
///
/// The rewrite removed turns from the active context, and `side_effects`
/// names the tool calls that ran in them: the reader is told what happened
/// outside the conversation so they can undo it themselves.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct HistoryRewoundPayload {
    /// The turn rewound to, in the wire's spelling.
    #[serde(default)]
    pub to_turn_id: Option<String>,
    /// Whether the turn itself was removed too.
    #[serde(default)]
    pub inclusive: bool,
    /// The turns that were removed.
    #[serde(default)]
    pub rewound_turn_ids: Vec<String>,
    /// The tool calls that ran in those turns.
    #[serde(default)]
    pub side_effects: Vec<HistorySideEffectPayload>,
    /// Whether the workspace was restored from a snapshot.
    #[serde(default)]
    pub workspace_restored: bool,
}

/// One tool call that ran in a rewound turn.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HistorySideEffectPayload {
    /// The call's id.
    pub tool_call_id: String,
    /// The tool the model called.
    pub tool_name: String,
    /// What it may have changed, as RAEP classifies it.
    pub side_effects: raep_types::ToolSideEffects,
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

/// When automatic compaction may run.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum CompactionWhen {
    /// Only at an idle turn boundary.
    #[default]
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
    /// Nobody wrote a rule: the tool runs.
    Default,
}

/// One compaction setting and its new value.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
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
    pub status: Option<Vec<crate::JobState>>,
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
    /// The provider is streaming reasoning.
    Reasoning,
    /// The provider is streaming the answer.
    Responding,
    /// A tool call's name and arguments are streaming.
    PreparingTool,
    /// Running a tool call.
    ExecutingTool,
    /// The context is being compacted.
    Compacting,
    /// A transient failure is being retried.
    Retrying,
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
    /// Being processed: the work began, nothing from the provider yet.
    Started,
    /// Waiting on the provider.
    CallingProvider,
    /// The provider is streaming reasoning.
    Reasoning,
    /// The provider is streaming the answer.
    Responding,
    /// A tool call's name and arguments are streaming.
    PreparingTool,
    /// Running a tool call.
    ExecutingTool,
    /// The context is being compacted.
    Compacting,
    /// A transient failure is being retried.
    Retrying,
    /// Waiting for a person to approve a call.
    AwaitingApproval,
}

impl TurnPhaseName {
    /// The word the interface shows for this phase.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Started => "starting",
            Self::CallingProvider => "waiting for the model",
            Self::Reasoning => "thinking",
            Self::Responding => "responding",
            Self::PreparingTool => "writing a tool call",
            Self::ExecutingTool => "running a tool",
            Self::AwaitingApproval => "waiting for approval",
            Self::Compacting => "compacting",
            Self::Retrying => "retrying",
        }
    }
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
    SessionCreated(SessionCreated),
    /// The known sessions.
    SessionList(SessionList),
    /// A session was deleted.
    SessionDeleted,
    /// A session was renamed.
    SessionRenamed(SessionRenamed),
    /// A session was copied.
    SessionForked(SessionForkedEvent),
    /// A turn started.
    TurnStarted(TurnStarted),
    /// A turn was already running when the client attached.
    ///
    /// Sent right after the replay of an attach, so a client that reconnects
    /// mid-turn restores the running turn instead of showing an idle session.
    TurnActive(TurnActive),
    /// The attachment's authoritative mode and active-turn snapshot.
    AttachmentState(AttachmentStateEvent),
    /// The turn moved to a new live phase.
    ///
    /// The host reports the phases between a turn's start and its terminal
    /// state so a client can say what the turn is doing. They are not turn
    /// boundaries: `TurnFinished`/`TurnStopped` still end the turn.
    TurnPhase(TurnPhase),
    /// The session's own phase changed.
    SessionPhaseChanged(SessionPhaseChanged),
    /// The host accepted a user input and named the turn it will run as.
    InputAccepted(InputAccepted),
    /// A stream delta.
    Delta(DeltaEvent),
    /// A complete generated media part, ready for durable host storage.
    MediaPartCompleted(MediaPartCompleted),
    /// A tool call started.
    ToolStarted(ToolStartedEvent),
    /// A chunk of a running tool's output, as it arrives.
    ///
    /// A tool that streams — the shell executor does — reports what it reads
    /// while it reads it. The chunks are a view, not the result: the result is
    /// `ToolFinished`, and a client that ignores these only loses the live
    /// view.
    ToolOutput(ToolOutputEvent),
    /// A plugin asked the host to add a user-role message.
    PluginMessageInjected(PluginMessageInjected),
    /// The host refused a plugin's request for a user-role message.
    PluginMessageRejected(PluginMessageRejected),
    /// A tool call finished.
    ToolFinished(ToolFinishedEvent),
    /// A model request was reconstructed: its usage and reported cost.
    RequestReconstructed(RequestReconstructed),
    /// A commit landed.
    Committed(Committed),
    /// One past message of a session, sent when it is resumed so the client can
    /// show where the conversation was. Only the most recent messages are sent,
    /// and never across a compaction boundary.
    MessageReplayed(MessageReplayed),
    /// The session's task list, as the last `todo` call left it.
    ///
    /// The list is the model's, written through the `todo` tool and part of the
    /// conversation, but a client that just attached has not seen that call —
    /// the replay shows messages, and the list is a widget above the input. This
    /// is sent once in a resume's prefix, from the same call the model made, so
    /// the widget comes back with the session instead of starting empty until
    /// the model happens to write it again.
    SessionTodos(SessionTodosEvent),
    /// Compaction started.
    CompactionStarted(CompactionStarted),
    /// Compaction finished, possibly with a new Norte session behind the same
    /// logical one.
    CompactionFinished(CompactionFinishedEvent),
    /// The session's accumulated usage, sent when a client attaches.
    ///
    /// A resume starts a fresh client, so its counters begin at zero; without
    /// this it would report the totals of the messages it happens to see rather
    /// than the ones the session already spent. Sent once, in the prefix of a
    /// resume, and never for an ordinary turn.
    SessionStats(SessionStatsEvent),
    /// The running cost total changed.
    CostUpdated(CostUpdated),
    /// A response carried no cost.
    CostNotReported(CostNotReported),
    /// Provider request telemetry from the service host.
    Telemetry(Telemetry),
    /// The computed telemetry overview: totals, series and per provider,
    /// model and session buckets, plus the newest requests.
    TelemetryOverview(TelemetryOverviewEvent),
    /// Tool approval state from the service host.
    ToolList(ToolList),
    /// MCP server state from the service host.
    McpList(McpList),
    /// The plugins installed on the remote host.
    PluginList(PluginList),
    /// A plugin command finished running.
    PluginCommandCompleted(PluginCommandCompleted),
    /// A plugin operation reported a step.
    ///
    /// Installing clones a repository and builds a whole workspace, which can
    /// take minutes; a page that showed nothing until the end would look hung.
    PluginProgress(PluginProgress),
    /// A plugin lifecycle operation completed.
    PluginChanged(PluginChanged),
    /// The host ended the turn on purpose.
    TurnStopped(TurnStopped),
    /// The background jobs of one session.
    JobList(JobListEvent),
    /// Background jobs were stopped on request.
    ///
    /// It answers `StopJobs` rather than reporting a turn: stopping a job is
    /// not stopping the turn that started it, and a client that asked for one
    /// needs to know how many it reached.
    JobsStopped(JobsStoppedEvent),
    /// A detached tool call became a background job.
    JobStarted(JobInfo),
    /// A detached job wrote a chunk of output.
    JobProgressDelta(JobProgressDelta),
    /// A background job reached a terminal state.
    JobFinished(JobFinishedEvent),
    /// The engine applied a steering message to the request already in flight.
    SteerApplied(SteerApplied),
    /// The session's model changed.
    ModelChanged(ModelChanged),
    /// A model switch was accepted while the session was busy and will be
    /// applied at the next turn boundary.
    ModelQueued(ModelQueued),
    /// The session's reasoning setting was lowered to fit the new model.
    ReasoningDowngraded(ReasoningDowngradedEvent),
    /// The catalogue was re-read: how many models it now carries.
    CatalogUpdated(CatalogUpdated),
    /// A provider key was stored on the host.
    SecretSaved(SecretSaved),
    /// A provider key was removed from the host's key store.
    SecretDeleted(SecretDeleted),
    /// The editable catalogue: the providers and models written in the files,
    /// with which of them came from a plugin and so cannot be edited here.
    CatalogDetail(CatalogDetail),
    /// The plans of a session.
    PlanList(PlanList),
    /// The models the catalogue knows.
    ModelList(ModelList),
    /// The installed Agent Skills.
    SkillList(SkillList),
    /// The skills roots were re-scanned.
    SkillsUpdated(SkillsUpdated),
    /// The turn ended.
    TurnFinished(TurnFinished),
    /// A transient request failed and the host will retry it.
    ///
    /// The retry resumes the same session, so the user's message is not sent
    /// again. No `TurnFinished` follows until the retry succeeds or the host
    /// gives up.
    RetryScheduled(RetryScheduled),
    /// The wait before a retry is over and the request is running again.
    RetryStarted(RetryStarted),
    /// A request failed.
    Error(ErrorEvent),
    /// A session was exported (RFC 11.1).
    SessionExportReady(SessionExportReady),
    /// A session was imported (RFC 11.2).
    ImportResult(ImportResult),
    /// A child session was started (RFC 8.2.10).
    ChildSessionStarted(ChildSessionStarted),
    /// A child session changed state (RFC 8.2.10).
    ChildSessionUpdated(ChildSessionUpdated),
    /// Delegator state changed (RFC 8.2.11).
    DelegatorStateChanged(DelegatorStateChanged),
    /// One page of a session's history, answering [`ClientRequestKind::HistoryGet`].
    HistoryPage(HistoryPage),
    /// History was rewound to a turn.
    HistoryRewound(HistoryRewoundEvent),
    /// A non-text output part started on a turn.
    OutputPartStarted(OutputPartStarted),
    /// A non-text output part finished on a turn.
    OutputPartFinished(OutputPartFinished),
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
            ServerEventKind::Error(ErrorEvent {
                code,
                message: message.into(),
            }),
        )
    }
}

#[cfg(test)]
#[path = "../tests/unit/requests.rs"]
mod tests;
