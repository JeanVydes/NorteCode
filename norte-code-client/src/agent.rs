use async_trait::async_trait;
use futures_core::Stream;
use norte_code_wire::{ClientRequest, ServerEvent};
use raep_types::TurnId;

pub use norte_code_wire::SessionSummary;
use std::pin::Pin;

use crate::error::ClientError;

/// A stream of events answering one client request.
pub type EventStream = Pin<Box<dyn Stream<Item = ServerEvent> + Send>>;

/// A transport-independent Norte Code client.
///
/// Implementations may submit requests in-process, over RAEP WebSocket, or
/// through another transport. The stream remains the same protocol-level
/// event stream in every case.
///
/// Session management goes through the RAEP standard resource
/// (`/raep/v1/sessions`), turn input through `UserInput`, cancellation
/// through `CancelTurn`, and configuration through `SessionConfigure`:
/// those are operations the spec owns, so they are typed methods here, not
/// extension requests. Everything the spec does not cover (plugins, skills,
/// MCP, approvals, observability) still goes through `submit`.
#[async_trait]
pub trait AgentClient: Send + Sync {
    /// Submits one request and returns its event stream.
    async fn submit(&self, request: ClientRequest) -> Result<EventStream, ClientError>;

    /// Lists the sessions the server holds, newest content first.
    async fn list_sessions(&self) -> Result<Vec<SessionSummary>, ClientError>;

    /// Creates a session and returns its summary.
    async fn create_session(&self, title: Option<&str>) -> Result<SessionSummary, ClientError>;

    /// Renames a session.
    async fn rename_session(&self, session: &str, title: &str) -> Result<(), ClientError>;

    /// Deletes a session and everything keyed by it.
    async fn delete_session(&self, session: &str) -> Result<(), ClientError>;

    /// Sends one user message as a standard `UserInput` frame and streams
    /// the turn's events.
    async fn send_message(
        &self,
        session: &str,
        text: &str,
        attachments: &[norte_code_wire::Attachment],
    ) -> Result<EventStream, ClientError>;

    /// Sends one user message through the standard `UserInput` frame and
    /// streams the resulting events. The `queue_policy` decides what happens
    /// while the session has a turn running: `reject` refuses, `queue` waits
    /// behind it, `interrupt` cancels it, and `steer` reaches the request in
    /// flight.
    async fn steer_message(
        &self,
        session: &str,
        text: &str,
        queue_policy: raep_types::QueuePolicy,
    ) -> Result<EventStream, ClientError>;

    /// Cancels the session's running turn through `CancelTurn`.
    async fn cancel_turn(&self, session: &str, turn: &TurnId) -> Result<(), ClientError>;

    /// Rewinds the session to a turn through `SessionRewind` and reports the
    /// turns it removed.
    async fn rewind(
        &self,
        session: &str,
        to_turn_id: &str,
        inclusive: bool,
    ) -> Result<Vec<String>, ClientError>;

    /// Pins or unpins turns through `ContextPin` and reports the turns that
    /// are pinned.
    async fn pin_turns(
        &self,
        session: &str,
        turn_ids: &[String],
        pinned: bool,
    ) -> Result<Vec<String>, ClientError>;

    /// Lists the session's background jobs through `JobList`.
    async fn list_jobs(&self, session: &str) -> Result<Vec<norte_code_wire::JobInfo>, ClientError>;

    /// Stops one background job through `CancelJob` and reports how it ended.
    async fn stop_job(
        &self,
        session: &str,
        job_id: &str,
    ) -> Result<norte_code_wire::JobInfo, ClientError>;

    /// Changes the session's model through `SessionConfigure`.
    async fn set_model(
        &self,
        session: &str,
        provider: &str,
        model: &str,
    ) -> Result<EventStream, ClientError>;

    /// Changes the session's reasoning through `SessionConfigure`.
    async fn set_reasoning(
        &self,
        session: &str,
        reasoning: norte_code_wire::Reasoning,
    ) -> Result<EventStream, ClientError>;

    /// Sets the session's budget through `SessionConfigure`.
    async fn set_budget(
        &self,
        session: &str,
        budget: norte_code_wire::Budget,
    ) -> Result<EventStream, ClientError>;

    /// Replays the session's history through `SessionAttach` with
    /// `resume_from_seq`, instead of a `Resume` command.
    async fn resume(&self, session: &str) -> Result<EventStream, ClientError>;

    /// Opens the session's event stream and keeps it open.
    ///
    /// The stream is the attachment: the host binds the session to it and
    /// releases it when the stream closes. A client that keeps one stream per
    /// session sees every event of that session, whether a turn is running or
    /// not.
    async fn open_events(&self, session: &str) -> Result<EventStream, ClientError>;

    /// Forks a session through `SessionFork`.
    async fn fork_session(&self, session: &str) -> Result<SessionSummary, ClientError>;

    /// Compacts a session through `SessionCompact`.
    async fn compact_session(&self, session: &str) -> Result<EventStream, ClientError>;

    /// Exports a session through `SessionExport`.
    async fn export_session(&self, session: &str) -> Result<EventStream, ClientError>;

    /// Imports a session through `SessionImport`.
    async fn import_session(
        &self,
        session: &str,
        bundle: serde_json::Value,
    ) -> Result<EventStream, ClientError>;
}

/// Converts a session summary into the protocol's session info shape.
#[must_use]
pub fn into_session_info(summary: SessionSummary) -> norte_code_wire::SessionInfo {
    norte_code_wire::SessionInfo {
        session: norte_code_wire::SessionKey::new(summary.session_id),
        title: summary.title,
        title_source: summary.title_source,
        provider: None,
        model: None,
        created_at: None,
        updated_at: None,
        last_activity_at: summary.last_activity_at.and_then(|milliseconds| {
            chrono::DateTime::from_timestamp_millis(milliseconds).map(|moment| moment.to_rfc3339())
        }),
        turn_count: None,
        phase: norte_code_wire::Phase::Idle,
        reasoning: None,
        parent: None,
        archived: summary.archived,
    }
}
