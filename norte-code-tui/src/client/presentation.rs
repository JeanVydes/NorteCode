//! Shared terminal intents and view events. They do not create a transport,
//! select a protocol, or grant a session capability.
use crate::attachment::PreparedAttachment;
use crate::client_error::ClientError;
use crate::shared_telemetry::SharedTelemetry;
use norte_code_wire::{SessionKey, SessionSummary, UploadReceipt, UserInputPart};
use serde::Serialize;

/// Events the connection reports to the interface.
#[derive(Clone, Debug)]
pub(crate) enum ClientEvent {
    PrivateReview(crate::private_review::Pending),
    PrivateAction(crate::private_actions::Update),
    /// Something that happened to one particular session.
    Session {
        /// The session it is about.
        target: SessionKey,
        /// What happened.
        event: Box<ClientEvent>,
    },
    /// Mount the session workspace before its stream starts.
    Attached {
        /// The session the interface is now attached to.
        session: norte_code_wire::SessionSummary,
        /// Keep the optimistic first message while the new session attaches.
        preserve_transcript: bool,
    },
    /// The service is reachable, but no session has been created yet.
    Ready,
    /// The user started a new empty draft without creating a session.
    DraftStarted {
        /// Optional model to use when this draft creates its first session.
        model: Option<NewSessionModel>,
    },
    /// The connection is down; contains the reason.
    Detached {
        /// What went wrong, in words a person can act on.
        reason: ClientError,
    },
    /// The session lost its stream and is retrying.
    Reconnecting,
    ControlRejected {
        reason: String,
    },
    /// The session stream is connected.
    Reconnected,
    /// A server event arrived.
    Server(Box<norte_code_client::DecodedEvent>),
    /// A model selection was persisted for one session.
    ModelSelection {
        /// Session whose model changed.
        session: SessionKey,
        /// Provider id.
        provider: String,
        /// Model id.
        model: String,
    },
    /// The session list changed.
    Sessions(Vec<SessionSummary>),
    /// The service cleared its operational data.
    DataCleared,
    /// The MCP servers and their state, for the MCP overlay.
    McpLoaded(norte_code_client::McpCatalog),
    /// Asking for the MCP servers failed.
    McpFailed(ClientError),
    /// The catalogue of models, grouped by provider.
    Models(Vec<norte_code_wire::ModelInfo>),
    /// The job list of the attached session.
    Jobs(Vec<norte_code_wire::JobInfo>),
    /// The child sessions the attached session has spawned.
    Children(Vec<norte_code_wire::ChildSessionSummary>),
    /// Telemetry for the whole fleet.
    Telemetry(SharedTelemetry),
    /// The fleet-wide cost total.
    CostGlobal(norte_code_client::CostReport),
    /// The list of installed plugins.
    Plugins(Vec<norte_code_client::PluginSummary>),
    /// A fresh plugin list requested by the command overlay.
    PluginListLoaded(Vec<norte_code_client::PluginSummary>),
    /// The requested plugin list could not be loaded.
    PluginListFailed(ClientError),
    /// The inventory returned for a specific session.
    Artifacts(
        SessionKey,
        Result<Vec<norte_code_wire::SessionArtifact>, String>,
    ),
    PluginWidgets(
        crate::plugin_widgets::Scope,
        Vec<norte_code_wire::plugin_widgets::WidgetUpdate>,
    ),
    /// The catalogue detail (providers, models) for the HOST view.
    Catalog(norte_code_client::CatalogDetail),
    /// The server-reported agents.
    Agents(Vec<norte_code_wire::AgentSummary>),
    /// What the server says about itself.
    ServerInfo(norte_code_client::ServerInfo),
    /// The liveness probe answer.
    Liveness(norte_code_client::Liveness),
    /// The readiness probe answer.
    Readiness(norte_code_client::Readiness),
    /// The tenant's quota report.
    Quota(norte_code_wire::QuotaReport),
    /// A fork completed; the host should open this session.
    Forked {
        /// The new session, as listed by the host.
        session: Box<norte_code_wire::SessionSummary>,
    },
    /// A command failed; carry the reason for the transcript.
    SendFailed {
        /// What went wrong, in words a person can act on.
        reason: ClientError,
    },
    /// Newest page of the attached session, ordered oldest first.
    History(norte_code_wire::HistoryPage),
    /// RPC-confirmed identity for this exact local submission; never inferred from SSE order.
    PromptReceipt {
        ticket: u64,
        turn: Option<norte_code_wire::PublicTurnId>,
    },
    /// An older page, to put above what is shown.
    OlderHistory {
        query: crate::history_paging::HistoryQuery,
        result: Result<norte_code_wire::HistoryPage, ClientError>,
    },
    /// Something the host did, worth telling the reader.
    Notice {
        /// The words.
        text: String,
    },
    /// The session's history could not be fetched; carry the reason.
    HistoryFailed {
        /// The transport or server error.
        reason: ClientError,
    },
    /// The host stored the bytes; the composer can add its chip.
    Uploaded {
        /// The attachment the chip belongs to.
        attachment: PreparedAttachment,
        /// The host's receipt.
        receipt: UploadReceipt,
    },
    /// The bytes never reached the host.
    UploadFailed {
        /// What went wrong, in words a person can act on.
        reason: ClientError,
    },
    /// The host stored a provider key.
    SecretSaved {
        /// The provider the key belongs to.
        provider: String,
    },
    /// The host refused to store a provider key.
    SecretSaveFailed {
        /// What went wrong, in words a person can act on.
        reason: ClientError,
    },
    /// The host removed a provider key.
    SecretDeleted {
        /// The provider the key belonged to.
        provider: String,
    },
    /// The host refused to remove a provider key.
    SecretDeleteFailed {
        /// What went wrong, in words a person can act on.
        reason: ClientError,
    },
}

/// Events that belong to one session travel wrapped, so a multi-stream
/// client can route them without guessing which session they came from.
impl ClientEvent {
    /// Stamp this event with the session it belongs to.
    pub(crate) fn for_session(self, target: &SessionKey) -> Self {
        match self {
            Self::Session { .. } => self,
            other => Self::Session {
                target: target.clone(),
                event: Box::new(other),
            },
        }
    }
}

/// Provider and model selected for a session that has not been created yet.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct NewSessionModel {
    /// Provider id.
    pub(crate) provider: String,
    /// Model id from that provider.
    pub(crate) model: String,
}

/// Commands the interface sends to the connection task.
#[derive(Clone, Debug)]
pub(crate) enum UiCommand {
    /// Send a user message on the session's stream.
    Send {
        /// Identifies the optimistic row, independently of concurrent submissions.
        ticket: u64,
        /// The session to send on.
        session: Option<SessionKey>,
        /// The text of the message.
        text: String,
        /// Uploaded parts that travel with the message.
        parts: Vec<UserInputPart>,
        /// Attachments queued before the first session existed.
        attachments: Vec<PreparedAttachment>,
        /// `steer` or `queue`; forwarded to the host.
        queue_mode: String,
        /// Model to apply if this send creates the first session.
        new_session_model: Option<NewSessionModel>,
        /// Reasoning to apply if this send creates the first session.
        new_session_reasoning: Option<norte_code_wire::Reasoning>,
    },
    /// Store an attachment's bytes before it can be sent.
    Upload {
        /// The session that will own the bytes.
        session: SessionKey,
        /// The attachment to upload.
        attachment: PreparedAttachment,
    },
    /// Refetch the session list.
    Refresh,
    /// Start a blank draft without creating a session.
    NewDraft {
        /// Optional model selection to defer until the first message.
        model: Option<NewSessionModel>,
    },
    /// Set the session's model.
    SetModel {
        /// The session to change.
        session: SessionKey,
        /// The provider the model lives in.
        provider: String,
        /// The model id.
        model: String,
    },
    /// Set the session's reasoning effort.
    SetReasoning {
        /// The session to change.
        session: SessionKey,
        /// The reasoning mode or model-specific setting.
        reasoning: norte_code_wire::Reasoning,
    },
    /// Refetch the catalogue views for the current session.
    RefreshViews,
    /// Refetch the telemetry overview for a window.
    RefreshTelemetry(norte_code_wire::TelemetryWindow),
    /// Fetch installed plugins for the plugin list overlay.
    RefreshPlugins,
    /// Fetch the MCP servers for the MCP overlay.
    RefreshMcp,
    /// Loads a session inventory.
    FetchArtifacts(SessionKey),
    /// Refetch the jobs and subagents shown in the rail.
    RefreshRail(SessionKey),
    /// Fetch the page of history before a turn, for a reader who scrolled up.
    ReloadHistory(SessionKey),
    FetchOlderHistory {
        /// The session.
        session: SessionKey,
        /// The first turn on screen; the older page ends before it.
        query: crate::history_paging::HistoryQuery,
    },
    /// Release the stream owned by a closed tab.
    CloseSessionTab(SessionKey),
    RetrySessionStream(SessionKey),
    /// Reconnect the session stream and take controller ownership.
    TakeControl(SessionKey),
    WatchPluginWidgets(crate::plugin_widgets::WatchSet),
    /// Attach to an existing session, leaving the current stream behind.
    OpenSession {
        /// The session to attach to.
        session: Box<norte_code_wire::SessionSummary>,
    },
    /// Run a plugin operation on the host; completion re-lists the plugins.
    Plugin(PluginOp),
    /// Rename a session in the host's list.
    RenameSession {
        /// The session to rename.
        session: norte_code_wire::SessionKey,
        /// The new title.
        title: String,
    },
    /// Delete a session in the host's list.
    DeleteSession {
        /// The session to delete.
        session: norte_code_wire::SessionKey,
    },
    /// Erase all operational data from the connected service.
    ClearData,
    /// Ask the host to stop waiting for the running call; the turn and any
    /// child keep going as a job.
    DetachTurn {
        /// The session running the call.
        session: norte_code_wire::SessionKey,
    },
    /// Ask the host to cancel the running turn.
    CancelTurn {
        /// The session running the turn.
        session: norte_code_wire::SessionKey,
        /// The turn the host assigned.
        turn_id: String,
    },
    /// Compact the attached session now.
    Compact {
        /// The session to compact.
        session: norte_code_wire::SessionKey,
    },
    /// Change one agent setting through the host.
    ConfigureAgent {
        /// The agent, empty for the default one.
        agent: String,
        /// What to change.
        change: norte_code_wire::AgentEdit,
    },
    /// Run a registered plugin slash command.
    RunCommand {
        /// The session that supplies the plugin context.
        session: norte_code_wire::SessionKey,
        /// Globally unique slash command name.
        command: String,
        /// Parsed argument values.
        arguments: Vec<String>,
    },
    /// Fork the session, optionally at a turn.
    Fork {
        /// The session to fork.
        session: norte_code_wire::SessionKey,
        /// The turn to fork from, when known.
        turn: Option<norte_code_wire::PublicTurnId>,
    },
    /// Rewind the session to a turn.
    Rewind {
        /// The session to rewind.
        session: norte_code_wire::SessionKey,
        /// The turn to rewind to, when known.
        turn: Option<norte_code_wire::PublicTurnId>,
    },
    /// Store a provider key on the host.
    SaveSecret {
        /// The provider the key belongs to.
        provider: String,
        /// The secret value.
        key: String,
    },
    /// Remove a provider key from the host.
    DeleteSecret {
        /// The provider the key belongs to.
        provider: String,
    },
}

/// A plugin operation the host can do for us.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) enum PluginOp {
    /// Install a plugin from a git repository, optionally one package of it.
    Install {
        /// The repository URL.
        url: String,
        /// One workspace package to install instead of the whole workspace.
        package: Option<String>,
    },
    /// Install every plugin package from a workspace.
    InstallAll {
        /// The repository URL.
        url: String,
    },
    /// Install selected workspace packages sequentially.
    InstallMany {
        /// The repository URL.
        url: String,
        /// Workspace packages to install.
        packages: Vec<String>,
    },
    /// Update one plugin, or every plugin with a recorded source.
    Update {
        /// The plugin to update; `None` updates all.
        name: Option<String>,
    },
    /// Remove one plugin.
    Remove {
        /// The plugin to remove.
        name: String,
    },
    /// Enable or disable one plugin.
    SetEnabled {
        /// The plugin to toggle.
        name: String,
        /// What it should be after the change.
        enabled: bool,
    },
}

impl ClientEvent {
    pub(crate) fn plugin_outcome(
        outcome: Result<norte_code_client::PluginChange, ClientError>,
    ) -> Self {
        match outcome {
            Ok(change) => Self::Notice {
                text: format!(
                    "plugin {} · {} · restart the service to load changes",
                    change.name, change.operation
                ),
            },
            Err(reason) => Self::SendFailed { reason },
        }
    }
}
