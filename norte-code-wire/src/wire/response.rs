//! Events and errors the host returns to its clients.

use super::*;

/// A service event: a numbered answer to a [`ClientRequest`].
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerEvent<Ordinal = u64, Reference = u64> {
    /// The request this event answers.
    pub request_id: u64,
    /// The session it is about, when it is about one.
    pub session: Option<SessionKey>,
    /// What happened.
    pub kind: ServerEventKind<Ordinal, Reference>,
}

/// The event itself.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum ServerEventKind<Ordinal = u64, Reference = u64> {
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
    TurnStarted(TurnStarted<Ordinal>),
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
    TurnPhase(TurnPhase<Ordinal>),
    /// The session's own phase changed.
    SessionPhaseChanged(SessionPhaseChanged),
    /// The host accepted a user input and named the turn it will run as.
    InputAccepted(InputAccepted),
    /// A stream delta.
    Delta(DeltaEvent<Ordinal>),
    /// A complete generated media part, ready for durable host storage.
    MediaPartCompleted(MediaPartCompleted),
    /// A tool call started.
    ToolStarted(ToolStartedEvent<Ordinal>),
    /// A chunk of a running tool's output, as it arrives.
    ///
    /// A tool that streams — the shell executor does — reports what it reads
    /// while it reads it. The chunks are a view, not the result: the result is
    /// `ToolFinished`, and a client that ignores these only loses the live
    /// view.
    ToolOutput(ToolOutputEvent<Ordinal>),
    /// A plugin asked the host to add a user-role message.
    PluginMessageInjected(PluginMessageInjected),
    /// The host refused a plugin's request for a user-role message.
    PluginMessageRejected(PluginMessageRejected),
    /// A tool call finished.
    ToolFinished(ToolFinishedEvent<Ordinal>),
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
    JobFinished(JobFinishedEvent<Reference>),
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
    TurnFinished(TurnFinished<Ordinal>),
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
