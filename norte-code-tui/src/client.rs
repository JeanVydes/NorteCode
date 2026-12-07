//! The client layer: how the interface talks to the raep server.
//!
//! One task owns the connection; attaching, streaming and sending all
//! happen there. Commands come in on one channel, events go out on
//! another. The behavior is deliberately stricter than a best-effort loop:
//! a failed attach reports its reason and stops, waiting for an explicit
//! retry; a stream that keeps dying gives up after a few attempts instead
//! of retrying forever.

use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use norte_code_client::config::ReconnectConfig;
use norte_code_client::{AgentClient, EventStream, RemoteClient, RestClient};
use norte_code_wire::UserInputPart;
use norte_code_wire::{SessionKey, SessionSummary, UploadReceipt};
use tokio::sync::mpsc::{self, Receiver, Sender};

use crate::attachment::{AttachmentSource, PreparedAttachment};
use crate::client_error::ClientError;
use crate::config::ClientConfig;
use crate::shared_telemetry::SharedTelemetry;
use serde::Serialize;

/// Events the connection reports to the interface.
#[derive(Clone, Debug)]
pub(crate) enum ClientEvent {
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
    /// The session stream is connected.
    Reconnected,
    /// A server event arrived.
    Server(Box<norte_code_wire::ServerEvent>),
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
    /// The plan list of the attached session.
    Plans(Vec<norte_code_wire::PlanSummary>),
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
    /// The full history of the attached session, newest first.
    History(Vec<norte_code_wire::HistoryItem>),
    /// An older page, to put above what is shown.
    OlderHistory(Vec<norte_code_wire::HistoryItem>),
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
    /// Refetch the plans, jobs and subagents shown in the rail.
    RefreshRail(SessionKey),
    /// Fetch the page of history before a turn, for a reader who scrolled up.
    FetchOlderHistory {
        /// The session.
        session: SessionKey,
        /// The first turn on screen; the older page ends before it.
        before_turn_id: String,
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
        turn: Option<u64>,
    },
    /// Rewind the session to a turn.
    Rewind {
        /// The session to rewind.
        session: norte_code_wire::SessionKey,
        /// The turn to rewind to, when known.
        turn: Option<u64>,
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

/// Ask the host to cancel the running turn.
async fn cancel_turn(
    api: &Arc<RestClient>,
    events: &Sender<ClientEvent>,
    target: &SessionKey,
    turn_id: String,
) {
    let result = match norte_code_client::TurnId::new(&turn_id) {
        Ok(turn) => api
            .cancel_turn(target.as_str(), &turn)
            .await
            .map_err(ClientError::cancel),
        Err(error) => Err(ClientError::invalid_turn(error)),
    };
    if let Err(reason) = result {
        let _ = events
            .send(ClientEvent::SendFailed { reason }.for_session(target))
            .await;
    }
}

enum BackgroundOp {
    /// A plugin operation.
    Plugin(PluginOp),
    /// Fetch the current installed plugin list.
    RefreshPlugins,
    /// Fetch the MCP servers and their state.
    RefreshMcp,
    /// Loads a session inventory.
    FetchArtifacts(SessionKey),
    /// Run a plugin command away from the stream loop.
    Command {
        session: SessionKey,
        command: String,
        arguments: Vec<String>,
    },
    /// A session rename.
    Rename {
        /// The session to rename.
        session: norte_code_wire::SessionKey,
        /// The new title.
        title: String,
    },
    /// A session delete.
    Delete {
        /// The session to delete.
        session: norte_code_wire::SessionKey,
    },
    /// A manual session compaction, which may wait on a model call.
    Compact(SessionKey),
}

/// Spawn a host operation without blocking the command loop.
fn spawn_host_op(kind: BackgroundOp, api: Arc<RestClient>, events: Sender<ClientEvent>) {
    tokio::spawn(async move {
        match kind {
            BackgroundOp::Plugin(op) => run_plugin_op(&api, op, &events).await,
            BackgroundOp::RefreshPlugins => refresh_plugins(&api, &events).await,
            BackgroundOp::RefreshMcp => refresh_mcp(&api, &events).await,
            BackgroundOp::FetchArtifacts(session) => {
                let result = api
                    .session_artifacts(session.as_str())
                    .await
                    .map_err(|error| error.to_string());
                let _ = events.send(ClientEvent::Artifacts(session, result)).await;
            }
            BackgroundOp::Command {
                session,
                command,
                arguments,
            } => run_command(&api, &events, &session, &command, arguments).await,
            BackgroundOp::Rename { session, title } => {
                rename_session(&api, &session, &title, &events).await;
            }
            BackgroundOp::Delete { session } => delete_session(&api, &session, &events).await,
            BackgroundOp::Compact(session) => compact_session(&api, &session, &events).await,
        }
    });
}

async fn refresh_mcp(api: &RestClient, events: &Sender<ClientEvent>) {
    match api.mcp_catalog().await {
        Ok(catalog) => {
            let _ = events.send(ClientEvent::McpLoaded(catalog)).await;
        }
        Err(error) => {
            let _ = events
                .send(ClientEvent::McpFailed(ClientError::mcp(error)))
                .await;
        }
    }
}

async fn refresh_plugins(api: &RestClient, events: &Sender<ClientEvent>) {
    match api.plugins().await {
        Ok(plugins) => {
            let _ = events.send(ClientEvent::PluginListLoaded(plugins)).await;
        }
        Err(error) => {
            let _ = events
                .send(ClientEvent::PluginListFailed(ClientError::plugin(error)))
                .await;
        }
    }
}

async fn run_command(
    api: &RestClient,
    events: &Sender<ClientEvent>,
    session: &SessionKey,
    command: &str,
    arguments: Vec<String>,
) {
    match api.run_command(session.as_str(), command, arguments).await {
        Ok(message) => {
            let _ = events.send(ClientEvent::Notice { text: message }).await;
        }
        Err(error) => {
            let _ = events
                .send(ClientEvent::SendFailed {
                    reason: ClientError::plugin(error),
                })
                .await;
        }
    }
}

/// Rename a session; on any outcome re-list the sessions.
async fn rename_session(
    api: &Arc<RestClient>,
    session: &norte_code_wire::SessionKey,
    title: &str,
    events: &Sender<ClientEvent>,
) {
    match api.rename_session(session.as_str(), title).await {
        Ok(()) => {
            let _ = events
                .send(
                    ClientEvent::Notice {
                        text: format!("session renamed · {title}"),
                    }
                    .for_session(session),
                )
                .await;
        }
        Err(error) => {
            let _ = events
                .send(
                    ClientEvent::SendFailed {
                        reason: ClientError::rename(error),
                    }
                    .for_session(session),
                )
                .await;
        }
    }
    if let Ok(sessions) = api.sessions().await {
        let _ = events.send(ClientEvent::Sessions(sessions)).await;
    }
}

/// Delete a session; on any outcome re-list the sessions.
async fn delete_session(
    api: &Arc<RestClient>,
    session: &norte_code_wire::SessionKey,
    events: &Sender<ClientEvent>,
) {
    match api.delete_session(session.as_str()).await {
        Ok(()) => {
            let _ = events
                .send(ClientEvent::Notice {
                    text: "session deleted".to_string(),
                })
                .await;
        }
        Err(error) => {
            let _ = events
                .send(ClientEvent::SendFailed {
                    reason: ClientError::delete(error),
                })
                .await;
        }
    }
    if let Ok(sessions) = api.sessions().await {
        let _ = events.send(ClientEvent::Sessions(sessions)).await;
    }
}

/// Run one plugin operation and re-list the plugins afterwards.
async fn run_plugin_op(api: &Arc<RestClient>, op: PluginOp, events: &Sender<ClientEvent>) {
    if let PluginOp::InstallMany { url, packages } = &op {
        for package in packages {
            let outcome = api.install_plugin(url, Some(package), false).await;
            report_plugin_outcome(outcome, events).await;
        }
        if let Ok(plugins) = api.plugins().await {
            let _ = events.send(ClientEvent::Plugins(plugins)).await;
        }
        return;
    }
    let outcome = match &op {
        PluginOp::Install { url, package } => {
            api.install_plugin(url, package.as_deref(), false).await
        }
        PluginOp::InstallAll { url } => api.install_plugin(url, None, true).await,
        PluginOp::Update { name } => api.update_plugin(name.as_deref()).await,
        PluginOp::Remove { name } => api.remove_plugin(name).await,
        PluginOp::SetEnabled { name, enabled } => api.set_plugin_enabled(name, *enabled).await,
        PluginOp::InstallMany { .. } => unreachable!("multiple packages are handled above"),
    };
    report_plugin_outcome(outcome, events).await;
    if let Ok(plugins) = api.plugins().await {
        let _ = events.send(ClientEvent::Plugins(plugins)).await;
    }
}

async fn report_plugin_outcome(
    outcome: Result<norte_code_client::PluginChange, norte_code_client::ApiError>,
    events: &Sender<ClientEvent>,
) {
    match outcome {
        Ok(change) => {
            let _ = events
                .send(ClientEvent::Notice {
                    text: format!(
                        "plugin {} · {} · restart the service to load changes",
                        change.name, change.operation
                    ),
                })
                .await;
        }
        Err(error) => {
            let _ = events
                .send(ClientEvent::SendFailed {
                    reason: ClientError::plugin(error),
                })
                .await;
        }
    }
}

/// Fetches the telemetry overview for `window` and hands it to the interface.
async fn fetch_telemetry(
    api: &Arc<RestClient>,
    events: &Sender<ClientEvent>,
    window: norte_code_wire::TelemetryWindow,
) {
    match api.telemetry_overview(window, Some(200)).await {
        Ok(overview) => {
            let _ = events
                .send(ClientEvent::Telemetry(Arc::new(overview)))
                .await;
        }
        Err(error) => {
            let _ = events
                .send(ClientEvent::SendFailed {
                    reason: ClientError::telemetry(error),
                })
                .await;
        }
    }
}

/// Fetch everything the interface needs right after attach.
async fn fetch_global_views(api: &Arc<RestClient>, events: &Sender<ClientEvent>) {
    fetch_telemetry(api, events, norte_code_wire::TelemetryWindow::default()).await;
    let (models, plugins, catalog, agents, cost, info, live, ready, quota) = tokio::join!(
        api.models(),
        api.plugins(),
        api.catalog_detail(),
        api.agents(),
        api.cost_report(None),
        api.info(),
        api.health_live(),
        api.health_ready(),
        api.quota(),
    );
    if let Ok(models) = models {
        let _ = events.send(ClientEvent::Models(models)).await;
    }
    if let Ok(plugins) = plugins {
        let _ = events.send(ClientEvent::Plugins(plugins)).await;
    }
    if let Ok(catalog) = catalog {
        let _ = events.send(ClientEvent::Catalog(catalog)).await;
    }
    if let Ok(agents) = agents {
        let _ = events.send(ClientEvent::Agents(agents)).await;
    }
    if let Ok(cost) = cost {
        let _ = events.send(ClientEvent::CostGlobal(cost)).await;
    }
    if let Ok(info) = info {
        let _ = events.send(ClientEvent::ServerInfo(info)).await;
    }
    if let Ok(live) = live {
        let _ = events.send(ClientEvent::Liveness(live)).await;
    }
    if let Ok(ready) = ready {
        let _ = events.send(ClientEvent::Readiness(ready)).await;
    }
    if let Ok(quota) = quota {
        let _ = events.send(ClientEvent::Quota(quota)).await;
    }
}

/// Refetch the session's plans, jobs and children.
async fn refresh_rail(api: &RestClient, session: &SessionKey, events: &Sender<ClientEvent>) {
    let (plans, jobs, children) = tokio::join!(
        api.plans(session.as_str()),
        api.list_jobs(session.as_str()),
        api.child_sessions(session.as_str())
    );
    if let Ok(plans) = plans {
        let _ = events
            .send(ClientEvent::Plans(plans).for_session(session))
            .await;
    }
    if let Ok(jobs) = jobs {
        let _ = events
            .send(ClientEvent::Jobs(jobs).for_session(session))
            .await;
    }
    if let Ok(children) = children {
        let _ = events
            .send(ClientEvent::Children(children).for_session(session))
            .await;
    }
}

/// Starts the connection task and returns (commands, events).
pub(crate) fn start(config: ClientConfig) -> (Sender<UiCommand>, Receiver<ClientEvent>) {
    let (events_tx, events_rx) = mpsc::channel(256);
    let (commands_tx, commands_rx) = mpsc::channel(64);
    std::thread::spawn(move || {
        let runtime = match tokio::runtime::Runtime::new() {
            Ok(runtime) => runtime,
            Err(error) => {
                let _ = events_tx.blocking_send(ClientEvent::Detached {
                    reason: ClientError::runtime(error),
                });
                return;
            }
        };
        runtime.block_on(connection(config, commands_rx, events_tx));
    });
    (commands_tx, events_rx)
}

/// Owns the connection; driven by commands from the interface.
#[allow(clippy::too_many_lines)]
async fn connection(
    config: ClientConfig,
    commands: Receiver<UiCommand>,
    events: Sender<ClientEvent>,
) {
    let reconnect = config.reconnect;
    let client_id = raep_types::FrameId::generate().to_string();
    let client = match RemoteClient::new(
        config.service.url.clone(),
        config.service.token.as_deref(),
        None,
    ) {
        Ok(client) => Arc::new(
            client
                .with_agent_id(config.agent_id.clone())
                .with_client_id(client_id.clone()),
        ),
        Err(error) => {
            let _ = events
                .send(ClientEvent::Detached {
                    reason: ClientError::remote_client(error),
                })
                .await;
            return;
        }
    };
    let api = match RestClient::new(
        &config.service.url,
        config.service.token.as_deref().unwrap_or_default(),
    ) {
        Ok(api) => Arc::new(api.with_client_id(client_id)),
        Err(error) => {
            let _ = events
                .send(ClientEvent::Detached {
                    reason: ClientError::rest_client(error),
                })
                .await;
            return;
        }
    };
    let Some(sessions) = wait_for_sessions(&client, &events, &reconnect).await else {
        return;
    };
    let _ = events.send(ClientEvent::Sessions(sessions)).await;
    let _ = events.send(ClientEvent::Ready).await;
    let views_task = tokio::spawn({
        let api = Arc::clone(&api);
        let events = events.clone();
        async move { Box::pin(fetch_global_views(&api, &events)).await }
    });
    let (outcome_tx, mut outcome_rx) = mpsc::channel(8);
    let command_client = Arc::clone(&client);
    let command_api = Arc::clone(&api);
    let command_events = events.clone();
    let (rail_selection, rail_requests) =
        tokio::sync::watch::channel::<crate::plugin_widgets::WatchSet>(Vec::new());
    let rail_task = tokio::spawn(crate::plugin_widgets::follow(
        Arc::clone(&api),
        rail_requests,
        events.clone(),
    ));
    let command_task = tokio::spawn(async move {
        let mut commands = commands;
        while let Some(command) = commands.recv().await {
            if let UiCommand::WatchPluginWidgets(selection) = command {
                rail_selection.send_replace(selection);
                continue;
            }
            if let Some(outcome) = Box::pin(apply_command(
                command,
                &command_client,
                &command_api,
                &command_events,
            ))
            .await
                && outcome_tx.send(outcome).await.is_err()
            {
                break;
            }
        }
    });
    // Every session the user opened keeps its own stream. Opening another
    // session adds a stream instead of replacing the current one, so a
    // conversation working in the background keeps working.
    let mut hub = crate::connection_hub::ConnectionHub::default();
    loop {
        let Some(outcome) = outcome_rx.recv().await else {
            break;
        };
        let (summary, pending) = match outcome {
            StreamOutcome::Switch(summary) => (summary, None),
            StreamOutcome::SwitchWithMessage(summary, message) => (summary, Some(message)),
            StreamOutcome::RetrySession(session) => {
                hub.retry(&session);
                continue;
            }
            StreamOutcome::TakeControl(session) => {
                hub.take_control(&session);
                continue;
            }
            StreamOutcome::CloseTab(session) => {
                hub.unmount(&session).await;
                // The cursor is kept: reopening the tab resumes the stream from
                // the last seen sequence instead of starting blind mid-turn.
                continue;
            }
            StreamOutcome::Cleared => {
                hub.shutdown();
                let _ = events.send(ClientEvent::DataCleared).await;
                let _ = events.send(ClientEvent::Sessions(Vec::new())).await;
                continue;
            }
            StreamOutcome::Draft(model) => {
                let _ = events.send(ClientEvent::DraftStarted { model }).await;
                continue;
            }
        };
        let session = attach_shared(&client, &events, summary, pending.is_some()).await;
        let client = Arc::clone(&client);
        let mounted = hub.mount(&session, events.clone(), {
            let api = Arc::clone(&api);
            move |target, stream_events, retry, take_control| {
                Box::pin(run_session_stream(
                    target,
                    client,
                    api,
                    stream_events,
                    reconnect,
                    pending,
                    retry,
                    take_control,
                ))
            }
        });
        // A session whose stream is already open was switched to, not
        // remounted: its stream keeps running, so the history on screen is
        // refreshed here instead of waiting for a primed stream that will not
        // come again.
        if !mounted {
            fetch_history(&api, session.as_str(), &events).await;
        }
    }
    command_task.abort();
    rail_task.abort();
    views_task.abort();
}

async fn wait_for_sessions(
    client: &RemoteClient,
    events: &Sender<ClientEvent>,
    reconnect: &ReconnectConfig,
) -> Option<Vec<norte_code_wire::SessionSummary>> {
    let mut attempt = 0u32;
    loop {
        match client.list_sessions().await {
            Ok(sessions) => return Some(sessions),
            Err(error) => {
                attempt = attempt.saturating_add(1);
                if attempt == reconnect.give_up_attempts {
                    let _ = events
                        .send(ClientEvent::Detached {
                            reason: ClientError::list_sessions(error),
                        })
                        .await;
                }
                if events.is_closed() {
                    return None;
                }
                tokio::time::sleep(retry_delay(reconnect, attempt.saturating_sub(1))).await;
            }
        }
    }
}

/// Largest attachment the client will read before asking the host to store it.
const MAX_ATTACHMENT_BYTES: u64 = 16 * 1024 * 1024;

/// Send a user message on the session's stream.
async fn send_prompt(
    api: &Arc<RestClient>,
    events: &Sender<ClientEvent>,
    target: &SessionKey,
    text: String,
    parts: Vec<UserInputPart>,
    queue_mode: String,
) {
    let content = (!parts.is_empty()).then_some(parts);
    if let Err(error) = api
        .send_prompt(
            target.as_str(),
            (!text.is_empty()).then_some(text.as_str()),
            content,
            None,
            &queue_mode,
        )
        .await
    {
        let _ = events
            .send(
                ClientEvent::SendFailed {
                    reason: ClientError::send_prompt(error),
                }
                .for_session(target),
            )
            .await;
    }
}

/// Store one attachment and report the receipt the chip will carry.
async fn upload_attachment(
    api: &Arc<RestClient>,
    events: &Sender<ClientEvent>,
    target: &SessionKey,
    attachment: PreparedAttachment,
    notify_composer: bool,
) -> Option<UploadReceipt> {
    let bytes = match &attachment.source {
        AttachmentSource::Image(bytes) => bytes.clone(),
        AttachmentSource::File(path) => match tokio::fs::read(path).await {
            Ok(bytes) => bytes,
            Err(error) => {
                let _ = events
                    .send(ClientEvent::UploadFailed {
                        reason: ClientError::read_attachment(path, error),
                    })
                    .await;
                return None;
            }
        },
    };
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_ATTACHMENT_BYTES {
        let _ = events
            .send(ClientEvent::UploadFailed {
                reason: ClientError::attachment_too_large(bytes.len(), MAX_ATTACHMENT_BYTES),
            })
            .await;
        return None;
    }
    let name = match &attachment.source {
        AttachmentSource::Image(_) => Some("Clipboard image.png".to_owned()),
        AttachmentSource::File(path) => path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned()),
    };
    match api
        .upload_with_options(
            target.as_str(),
            attachment.mime.as_str(),
            bytes,
            &norte_code_wire::UploadOptions { name },
        )
        .await
    {
        Ok(receipt) => {
            if notify_composer {
                let _ = events
                    .send(ClientEvent::Uploaded {
                        attachment,
                        receipt: receipt.clone(),
                    })
                    .await;
            }
            Some(receipt)
        }
        Err(error) => {
            let _ = events
                .send(ClientEvent::UploadFailed {
                    reason: ClientError::upload(error),
                })
                .await;
            None
        }
    }
}

/// Ask the host to compact a session now; failures reach the transcript.
async fn compact_session(
    api: &RestClient,
    session: &norte_code_wire::SessionKey,
    events: &Sender<ClientEvent>,
) {
    if let Err(error) = api.compact(session.as_str()).await {
        let _ = events
            .send(
                ClientEvent::SendFailed {
                    reason: ClientError::compact(error),
                }
                .for_session(session),
            )
            .await;
    }
}

async fn fork_session(
    client: &RemoteClient,
    api: &RestClient,
    session: &norte_code_wire::SessionKey,
    turn: Option<u64>,
    events: &Sender<ClientEvent>,
) {
    let id = turn.map(turn_id);
    match api.fork(session.as_str(), id.as_deref(), None).await {
        Ok(forked) => {
            // The fork is a real session in the host's list; find its summary
            // so the app can attach to it instead of leaving us on the original.
            let summary = client
                .list_sessions()
                .await
                .ok()
                .and_then(|sessions| {
                    sessions
                        .into_iter()
                        .find(|candidate| candidate.session_id == forked)
                })
                .map(Box::new);
            if let Some(session) = summary {
                let _ = events.send(ClientEvent::Forked { session }).await;
            } else {
                let _ = events
                    .send(ClientEvent::Notice {
                        text: format!("forked session {forked} · reopen it from Sessions"),
                    })
                    .await;
            }
        }
        Err(error) => {
            let _ = events
                .send(ClientEvent::SendFailed {
                    reason: ClientError::fork(error),
                })
                .await;
        }
    }
}

async fn rewind_session(
    api: &RestClient,
    session: &norte_code_wire::SessionKey,
    turn: Option<u64>,
    events: &Sender<ClientEvent>,
) {
    let Some(turn) = turn else {
        let _ = events
            .send(
                ClientEvent::Notice {
                    text: "rewind needs a turn from a replayed message".to_owned(),
                }
                .for_session(session),
            )
            .await;
        return;
    };
    match api.rewind(session.as_str(), &turn_id(turn), true).await {
        Ok(rewound) => {
            let _ = events
                .send(
                    ClientEvent::Notice {
                        text: format!("rewound {} turns", rewound.len()),
                    }
                    .for_session(session),
                )
                .await;
        }
        Err(error) => {
            let _ = events
                .send(
                    ClientEvent::SendFailed {
                        reason: ClientError::rewind(error),
                    }
                    .for_session(session),
                )
                .await;
        }
    }
}

/// Send the attachment frames for a session.
async fn attach_shared(
    client: &Arc<RemoteClient>,
    events: &Sender<ClientEvent>,
    summary: Box<norte_code_wire::SessionSummary>,
    preserve_transcript: bool,
) -> SessionKey {
    let session = SessionKey::new(summary.session_id.clone());
    client.remember_session_agent(&summary);
    let _ = events
        .send(ClientEvent::Attached {
            session: *summary,
            preserve_transcript,
        })
        .await;
    session
}

/// Fetch the session's history; best effort, failure is reported.
async fn fetch_history(api: &Arc<RestClient>, session: &str, events: &Sender<ClientEvent>) {
    let target = SessionKey::new(session);
    match api.history(session).await {
        Ok(items) => {
            let _ = events
                .send(ClientEvent::History(items).for_session(&target))
                .await;
        }
        Err(error) => {
            let _ = events
                .send(
                    ClientEvent::HistoryFailed {
                        reason: ClientError::history(error),
                    }
                    .for_session(&target),
                )
                .await;
        }
    }
}

/// Fetch the page of history before a turn; best effort, failure is reported.
async fn fetch_older_history(
    api: &Arc<RestClient>,
    session: &SessionKey,
    before_turn_id: &str,
    events: &Sender<ClientEvent>,
) {
    match api
        .history_before(session.as_str(), Some(before_turn_id))
        .await
    {
        Ok(page) => {
            let _ = events
                .send(ClientEvent::OlderHistory(page.items).for_session(session))
                .await;
        }
        Err(error) => {
            let _ = events
                .send(
                    ClientEvent::HistoryFailed {
                        reason: ClientError::history(error),
                    }
                    .for_session(session),
                )
                .await;
        }
    }
}

fn retry_delay(reconnect: &ReconnectConfig, attempt: u32) -> Duration {
    Duration::from_millis((reconnect.retry_base_ms << attempt.min(6)).min(reconnect.retry_max_ms))
}

enum StreamOutcome {
    CloseTab(SessionKey),
    RetrySession(SessionKey),
    TakeControl(SessionKey),
    /// The user asked another session.
    Switch(Box<norte_code_wire::SessionSummary>),
    /// Create a session and send its first message once its stream is open.
    SwitchWithMessage(Box<norte_code_wire::SessionSummary>, PendingMessage),
    /// The service cleared its operational data; return to the no-session state.
    Cleared,
    /// Start a new empty draft without creating a server session.
    Draft(Option<NewSessionModel>),
}

struct PendingMessage {
    text: String,
    parts: Vec<UserInputPart>,
    attachments: Vec<PreparedAttachment>,
    queue_mode: String,
    reasoning: Option<norte_code_wire::Reasoning>,
}

async fn send_pending_message(
    api: &Arc<RestClient>,
    events: &Sender<ClientEvent>,
    session: &SessionKey,
    message: PendingMessage,
) {
    if let Some(reasoning) = message.reasoning
        && let Err(error) = api
            .set_reasoning(
                session.as_str(),
                norte_code_wire::ReasoningScope::Session,
                reasoning,
            )
            .await
    {
        let _ = events
            .send(
                ClientEvent::SendFailed {
                    reason: ClientError::set_reasoning(error),
                }
                .for_session(session),
            )
            .await;
    }
    let mut parts = message.parts;
    for attachment in message.attachments {
        let kind = attachment.kind;
        let mime = attachment.mime.to_string();
        if let Some(receipt) = upload_attachment(api, events, session, attachment, false).await {
            parts.push(UserInputPart::upload(kind, receipt.upload_id, mime));
        }
    }
    send_prompt(
        api,
        events,
        session,
        message.text,
        parts,
        message.queue_mode,
    )
    .await;
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
async fn run_session_stream(
    session: SessionKey,
    client: Arc<RemoteClient>,
    api: Arc<RestClient>,
    events: Sender<ClientEvent>,
    reconnect: ReconnectConfig,
    pending: Option<PendingMessage>,
    retry: Arc<tokio::sync::Notify>,
    take_control: Arc<std::sync::atomic::AtomicBool>,
) {
    let mut pending = pending;
    let healthy_stream = Duration::from_secs(reconnect.healthy_stream_s);
    let mut attempt = 0u32;
    let mut announced = false;
    let mut primed = false;
    let mut recovery = StreamRecovery::default();
    while !events.is_closed() {
        let force_control = take_control.swap(false, std::sync::atomic::Ordering::AcqRel);
        let attachment = match client
            .open_events_with_mode(
                session.as_str(),
                Some(raep_types::AttachMode::Controller),
                Some(force_control),
            )
            .await
        {
            Ok(stream) => Ok(stream),
            Err(error) if !force_control && error.to_string().contains("SESSION_BUSY") => {
                client
                    .open_events_with_mode(
                        session.as_str(),
                        Some(raep_types::AttachMode::Observer),
                        Some(false),
                    )
                    .await
            }
            Err(error) => Err(error),
        };
        let reason = match attachment {
            Ok(mut stream) => {
                if !primed && pending.is_none() {
                    fetch_history(&api, session.as_str(), &events).await;
                }
                tokio::spawn({
                    let api = Arc::clone(&api);
                    let events = events.clone();
                    let session = session.clone();
                    async move { refresh_rail(&api, &session, &events).await }
                });
                if !primed {
                    primed = true;
                }
                let opened_at = std::time::Instant::now();
                let pump =
                    drive_stream(&mut stream, &events, &session, &api, &mut recovery, &retry);
                tokio::pin!(pump);
                let requested_takeover = if let Some(message) = pending.take() {
                    let submission = tokio::spawn({
                        let api = Arc::clone(&api);
                        let events = events.clone();
                        let session = session.clone();
                        async move { send_pending_message(&api, &events, &session, message).await }
                    });
                    // Read during uploads and submission, and announce readiness only
                    // while this connection still owns the stream.
                    tokio::select! {
                        takeover = &mut pump => takeover,
                        _ = submission => {
                            if events.send(ClientEvent::Reconnected.for_session(&session)).await.is_ok() {
                                pump.await
                            } else {
                                false
                            }
                        }
                    }
                } else if events
                    .send(ClientEvent::Reconnected.for_session(&session))
                    .await
                    .is_ok()
                {
                    pump.await
                } else {
                    false
                };
                if requested_takeover {
                    attempt = 0;
                    announced = false;
                    continue;
                }
                if events.is_closed() {
                    return;
                }
                if opened_at.elapsed() >= healthy_stream {
                    attempt = 0;
                    announced = false;
                }
                let _ = events
                    .send(ClientEvent::Reconnecting.for_session(&session))
                    .await;
                ClientError::unstable_stream()
            }
            Err(error) => ClientError::lost_stream(error),
        };
        attempt = attempt.saturating_add(1);
        if attempt >= reconnect.give_up_attempts && !announced {
            let _ = events
                .send(ClientEvent::Detached { reason }.for_session(&session))
                .await;
            announced = true;
        }
        tokio::select! {
            () = events.closed() => return,
            () = retry.notified() => {
                attempt = 0;
                announced = false;
            }
            () = tokio::time::sleep(retry_delay(&reconnect, attempt.saturating_sub(1))) => {}
        }
    }
}

/// Sends one agent edit and reports what came back.
async fn configure_agent(
    api: &RestClient,
    events: &Sender<ClientEvent>,
    agent: &str,
    change: norte_code_wire::AgentEdit,
) {
    match api.configure_agent(agent, change).await {
        Ok(()) => {
            let _ = events
                .send(ClientEvent::Notice {
                    text: "agent updated".to_owned(),
                })
                .await;
        }
        Err(error) => {
            let _ = events
                .send(ClientEvent::Notice {
                    text: format!("could not update the agent: {error}"),
                })
                .await;
        }
    }
}

async fn set_model_and_refresh(
    client: &RemoteClient,
    api: &RestClient,
    events: &Sender<ClientEvent>,
    session: &SessionKey,
    provider: &str,
    model: &str,
) {
    if let Err(error) = api
        .set_session_model(session.as_str(), provider, model)
        .await
    {
        let _ = events
            .send(
                ClientEvent::SendFailed {
                    reason: ClientError::set_model(error),
                }
                .for_session(session),
            )
            .await;
        return;
    }
    let _ = events
        .send(ClientEvent::ModelSelection {
            session: session.clone(),
            provider: provider.to_owned(),
            model: model.to_owned(),
        })
        .await;
    if let Ok(models) = api.models().await {
        let _ = events.send(ClientEvent::Models(models)).await;
    }
    if let Ok(sessions) = client.list_sessions().await {
        let _ = events.send(ClientEvent::Sessions(sessions)).await;
    }
}

async fn save_secret(api: &RestClient, events: &Sender<ClientEvent>, provider: &str, key: &str) {
    match api.save_secret(provider, key).await {
        Ok(()) => {
            let _ = events
                .send(ClientEvent::SecretSaved {
                    provider: provider.to_owned(),
                })
                .await;
        }
        Err(error) => {
            let _ = events
                .send(ClientEvent::SecretSaveFailed {
                    reason: ClientError::save_secret(error),
                })
                .await;
        }
    }
}

async fn delete_secret(api: &RestClient, events: &Sender<ClientEvent>, provider: &str) {
    match api.delete_secret(provider).await {
        Ok(()) => {
            let _ = events
                .send(ClientEvent::SecretDeleted {
                    provider: provider.to_owned(),
                })
                .await;
        }
        Err(error) => {
            let _ = events
                .send(ClientEvent::SecretDeleteFailed {
                    reason: ClientError::delete_secret(error),
                })
                .await;
        }
    }
}

#[allow(clippy::too_many_lines)]
async fn apply_command(
    command: UiCommand,
    client: &Arc<RemoteClient>,
    api: &Arc<RestClient>,
    events: &Sender<ClientEvent>,
) -> Option<StreamOutcome> {
    match command {
        UiCommand::WatchPluginWidgets(_) => {}
        UiCommand::OpenSession { session } => return Some(StreamOutcome::Switch(session)),
        UiCommand::Plugin(op) => {
            spawn_host_op(BackgroundOp::Plugin(op), Arc::clone(api), events.clone());
        }
        UiCommand::RunCommand {
            session,
            command,
            arguments,
        } => {
            spawn_host_op(
                BackgroundOp::Command {
                    session,
                    command,
                    arguments,
                },
                Arc::clone(api),
                events.clone(),
            );
        }
        UiCommand::RenameSession { session, title } => {
            spawn_host_op(
                BackgroundOp::Rename { session, title },
                Arc::clone(api),
                events.clone(),
            );
        }
        UiCommand::DeleteSession { session } => {
            spawn_host_op(
                BackgroundOp::Delete { session },
                Arc::clone(api),
                events.clone(),
            );
        }
        UiCommand::ClearData => match api.clear_data().await {
            Ok(()) => {
                client.clear_session_state();
                return Some(StreamOutcome::Cleared);
            }
            Err(error) => {
                let _ = events
                    .send(ClientEvent::SendFailed {
                        reason: ClientError::clear_data(error),
                    })
                    .await;
            }
        },
        UiCommand::CancelTurn { session, turn_id } => {
            cancel_turn(api, events, &session, turn_id).await;
        }
        UiCommand::DetachTurn { session } => {
            let kind = norte_code_wire::ClientRequestKind::DetachTurn {
                session: session.clone(),
            };
            if let Err(reason) = api
                .command(Some(session.as_str()), kind)
                .await
                .map_err(ClientError::cancel)
            {
                let _ = events
                    .send(ClientEvent::SendFailed { reason }.for_session(&session))
                    .await;
            }
        }
        UiCommand::Compact { session } => {
            spawn_host_op(
                BackgroundOp::Compact(session),
                Arc::clone(api),
                events.clone(),
            );
        }
        UiCommand::ConfigureAgent { agent, change } => {
            configure_agent(api, events, &agent, change).await;
        }
        UiCommand::Fork { session, turn } => {
            fork_session(client, api, &session, turn, events).await;
        }
        UiCommand::Rewind { session, turn } => {
            rewind_session(api, &session, turn, events).await;
        }
        UiCommand::Send {
            session,
            text,
            mut parts,
            attachments,
            queue_mode,
            new_session_model,
            new_session_reasoning,
        } => {
            if let Some(session) = session {
                for attachment in attachments {
                    let kind = attachment.kind;
                    let mime = attachment.mime.to_string();
                    if let Some(receipt) =
                        upload_attachment(api, events, &session, attachment, false).await
                    {
                        parts.push(UserInputPart::upload(kind, receipt.upload_id, mime));
                    }
                }
                send_prompt(api, events, &session, text, parts, queue_mode).await;
            } else {
                let idempotency_key = RemoteClient::create_session_key();
                match client
                    .create_session_with_model_with_key(
                        None,
                        new_session_model.as_ref().map(|selection| {
                            (selection.provider.as_str(), selection.model.as_str())
                        }),
                        &idempotency_key,
                    )
                    .await
                {
                    Ok(summary) => {
                        return Some(StreamOutcome::SwitchWithMessage(
                            Box::new(summary),
                            PendingMessage {
                                text,
                                parts,
                                attachments,
                                queue_mode,
                                reasoning: new_session_reasoning,
                            },
                        ));
                    }
                    Err(error) => {
                        let _ = events
                            .send(ClientEvent::SendFailed {
                                reason: ClientError::create_session(error),
                            })
                            .await;
                    }
                }
            }
        }
        UiCommand::Upload {
            session,
            attachment,
        } => {
            let _ = upload_attachment(api, events, &session, attachment, true).await;
        }
        UiCommand::Refresh => {
            if let Ok(sessions) = client.list_sessions().await {
                let _ = events.send(ClientEvent::Sessions(sessions)).await;
            }
        }
        UiCommand::NewDraft { model } => return Some(StreamOutcome::Draft(model)),
        UiCommand::RefreshViews => {
            tokio::spawn({
                let api = Arc::clone(api);
                let events = events.clone();
                async move { Box::pin(fetch_global_views(&api, &events)).await }
            });
        }
        UiCommand::RefreshTelemetry(window) => {
            tokio::spawn({
                let api = Arc::clone(api);
                let events = events.clone();
                async move { fetch_telemetry(&api, &events, window).await }
            });
        }
        UiCommand::FetchArtifacts(session) => {
            spawn_host_op(
                BackgroundOp::FetchArtifacts(session),
                Arc::clone(api),
                events.clone(),
            );
        }
        UiCommand::RefreshPlugins => {
            spawn_host_op(
                BackgroundOp::RefreshPlugins,
                Arc::clone(api),
                events.clone(),
            );
        }
        UiCommand::RefreshMcp => {
            spawn_host_op(BackgroundOp::RefreshMcp, Arc::clone(api), events.clone());
        }
        UiCommand::RefreshRail(session) => {
            tokio::spawn({
                let api = Arc::clone(api);
                let events = events.clone();
                async move { refresh_rail(&api, &session, &events).await }
            });
        }
        UiCommand::FetchOlderHistory {
            session,
            before_turn_id,
        } => {
            tokio::spawn({
                let api = Arc::clone(api);
                let events = events.clone();
                async move { fetch_older_history(&api, &session, &before_turn_id, &events).await }
            });
        }
        UiCommand::CloseSessionTab(session) => return Some(StreamOutcome::CloseTab(session)),
        UiCommand::RetrySessionStream(session) => {
            return Some(StreamOutcome::RetrySession(session));
        }
        UiCommand::TakeControl(session) => {
            return Some(StreamOutcome::TakeControl(session));
        }
        UiCommand::SetModel {
            session,
            provider,
            model,
        } => {
            set_model_and_refresh(client, api, events, &session, &provider, &model).await;
        }
        UiCommand::SaveSecret { provider, key } => {
            save_secret(api, events, &provider, &key).await;
        }
        UiCommand::DeleteSecret { provider } => {
            delete_secret(api, events, &provider).await;
        }
        UiCommand::SetReasoning { session, reasoning } => {
            if let Err(error) = api
                .set_reasoning(
                    session.as_str(),
                    norte_code_wire::ReasoningScope::Session,
                    reasoning,
                )
                .await
            {
                let _ = events
                    .send(
                        ClientEvent::SendFailed {
                            reason: ClientError::set_reasoning(error),
                        }
                        .for_session(&session),
                    )
                    .await;
            }
        }
    }
    None
}

#[derive(Default)]
struct StreamRecovery {
    turn_running: bool,
    history_needed: bool,
}

async fn drive_stream(
    stream: &mut EventStream,
    events: &Sender<ClientEvent>,
    target: &SessionKey,
    api: &Arc<RestClient>,
    recovery: &mut StreamRecovery,
    retry: &tokio::sync::Notify,
) -> bool {
    loop {
        let event = tokio::select! {
            () = events.closed() => return false,
            () = retry.notified() => return true,
            event = stream.next() => event,
        };
        let Some(event) = event else { return false };
        match &event.kind {
            norte_code_wire::ServerEventKind::TurnStarted { .. }
            | norte_code_wire::ServerEventKind::InputAccepted { .. }
            | norte_code_wire::ServerEventKind::TurnPhase { .. }
            | norte_code_wire::ServerEventKind::Delta { .. } => recovery.turn_running = true,
            norte_code_wire::ServerEventKind::TurnFinished { .. }
            | norte_code_wire::ServerEventKind::TurnStopped { .. } => recovery.turn_running = false,
            norte_code_wire::ServerEventKind::Error(error)
                if error.code == norte_code_wire::ErrorCode::ReplayUnavailable =>
            {
                recovery.history_needed = true;
            }
            _ => {}
        }
        if events
            .send(ClientEvent::Server(Box::new(event)).for_session(target))
            .await
            .is_err()
        {
            return false;
        }
        if recovery.history_needed && !recovery.turn_running {
            fetch_history(api, target.as_str(), events).await;
            recovery.history_needed = false;
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/client.rs"]
mod tests;

fn turn_id(turn: u64) -> String {
    format!("turn_{turn}")
}
