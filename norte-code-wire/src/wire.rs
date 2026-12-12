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
    /// Activate an offered, one-time action from this session's authenticated controller.
    ActivatePluginAction {
        /// Must be the session owning the verified controller; this field confers no authority.
        session: SessionKey,
        /// Opaque handle from a private action result.
        ticket: raep_types::FrameId,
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
    /// This is the wire form of `SESSION_COMPACT`; the plain [`Self::Compact`]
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

mod command;
mod history;
mod response;
mod session_request;
mod settings;
mod turn;

pub use command::*;
pub use history::*;
pub use response::*;
pub use session_request::*;
pub use settings::*;
pub use turn::*;

#[cfg(test)]
#[path = "../tests/unit/requests.rs"]
mod tests;
