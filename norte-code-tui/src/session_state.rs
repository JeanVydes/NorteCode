//! The state that belongs to exactly one session.
//!
//! Everything here describes a single conversation: its connection, its turn,
//! and the model it runs. Keeping it in one struct is what lets the interface hold more than
//! one of them later without hunting for fields scattered across `UiModel`.

use crate::context::ContextUsage;
use crate::ui_model::{ActiveTurn, DebugOverlayMode, SessionAttachmentState, TurnState};
use norte_code_wire::plugin_widgets::WidgetUpdate;
use std::collections::HashSet;

/// One subagent of this session, as the rail lists it.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct SubagentRow {
    /// The child session id.
    pub(crate) session: String,
    /// The agent profile running the child.
    pub(crate) agent: Option<String>,
    /// Its title, when the host named it.
    pub(crate) title: Option<String>,
    /// Where it stands, as the wire names it.
    pub(crate) state: norte_code_wire::ChildState,
    /// The session phase, when the host reported one.
    pub(crate) phase: Option<norte_code_wire::Phase>,
}

/// The state of one conversation.
pub(crate) struct SessionScopedState {
    pub(crate) prompt_status: Option<&'static str>,
    loading_history: bool,
    projection: Option<settled_projection::Projection>,
    /// Where the connection to this session stands.
    pub(crate) attachment: SessionAttachmentState,
    /// Whether this client can send commands to the attached session.
    pub(crate) control_mode: Option<norte_code_wire::ControlRole>,
    /// The request is in flight, not a locally granted lease.
    pub(crate) takeover_pending: bool,
    /// Runtime order is supplied explicitly; the protocol ID is never parsed.
    pub(crate) active_runtime_turn: Option<u64>,
    pub(crate) last_finished_id: Option<norte_code_wire::PublicTurnId>,
    pub(crate) last_finished_turn: Option<u64>,
    /// Identity used by this TUI process for controller notifications.
    pub(crate) client_id: Option<String>,
    /// Where the running turn is.
    pub(crate) turn: TurnState,
    /// The session's own phase, as the host last reported it.
    pub(crate) session_phase: Option<norte_code_wire::Phase>,
    /// The turn the host is running, when known; cleared on turn end.
    pub(crate) active_turn: Option<ActiveTurn>,
    /// Auto-turns started to deliver a detached job result; ending these is
    /// normal job delivery and should not produce a separate turn-finished toast.
    pub(crate) detached_job_turns: HashSet<norte_code_wire::PublicTurnId>,
    /// The session's key, when the host assigned one.
    pub(crate) key: Option<norte_code_wire::SessionKey>,
    /// Whether the session has a parent session.
    pub(crate) is_subagent: bool,
    /// The title the host reports, for the attach notice.
    pub(crate) title: Option<String>,
    /// Model selection to apply when a draft creates its first session.
    pub(crate) pending_model: Option<crate::client::NewSessionModel>,
    /// Reasoning selection to apply when a draft creates its first session.
    pub(crate) pending_reasoning: Option<norte_code_wire::Reasoning>,
    /// The reasoning override the host reports for this session.
    pub(crate) reasoning: Option<norte_code_wire::Reasoning>,
    /// A session-local debug toggle; never written to the preferences file.
    pub(crate) debug_override: Option<DebugOverlayMode>,
    /// The session's background jobs.
    pub(crate) jobs: Vec<norte_code_wire::JobInfo>,
    /// Status-only snapshots cannot stand in for full job events.
    pub(crate) job_snapshot: JobSnapshot,
    pub(crate) session_usage: UsageSnapshot,
    /// The children this session spawned, in spawn order.
    pub(crate) subagents: Vec<SubagentRow>,
    /// Rail sections tied to the effective selection at request time.
    pub(crate) plugin_rail: Option<(crate::plugin_widgets::Scope, Vec<WidgetUpdate>)>,
    /// The model the host reports, when known.
    pub(crate) model: Option<norte_code_wire::AgentRef>,
    /// The provider the host reports, when known.
    pub(crate) provider: Option<String>,
    /// How full this session's context window is.
    pub(crate) context: ContextUsage,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum JobSnapshot {
    NotRequested,
    Unavailable,
    Loaded { running: usize, partial: bool },
}

/// One attachment-scoped read, independent of fleet telemetry.
#[derive(Clone, Default)]
pub(crate) enum UsageSnapshot {
    #[default]
    NotRequested,
    Unavailable,
    Loaded(norte_code_wire::usage::UsageTotal),
}

impl Default for SessionScopedState {
    fn default() -> Self {
        Self {
            prompt_status: None,
            loading_history: false,
            projection: None,
            attachment: SessionAttachmentState::Disconnected,
            control_mode: None,
            takeover_pending: false,
            active_runtime_turn: None,
            last_finished_id: None,
            last_finished_turn: None,
            client_id: None,
            turn: TurnState::Idle,
            session_phase: None,
            active_turn: None,
            detached_job_turns: HashSet::new(),
            key: None,
            is_subagent: false,
            title: None,
            pending_model: None,
            pending_reasoning: None,
            reasoning: None,
            debug_override: None,
            jobs: Vec::new(),
            job_snapshot: JobSnapshot::NotRequested,
            session_usage: UsageSnapshot::NotRequested,
            subagents: Vec::new(),
            plugin_rail: None,
            model: None,
            provider: None,
            context: ContextUsage::default(),
        }
    }
}

impl SessionScopedState {
    pub(crate) fn observer(&self) -> bool {
        self.control_mode == Some(norte_code_wire::ControlRole::Observer)
    }
    pub(crate) fn can_write(&self) -> bool {
        match self.attachment {
            SessionAttachmentState::Ready => self.key.is_none(),
            SessionAttachmentState::Attached => {
                self.control_mode == Some(norte_code_wire::ControlRole::Controller)
            }
            _ => false,
        }
    }
    pub(crate) fn status(&self) -> &'static str {
        if let Some(status) = self.prompt_status {
            return status;
        }
        if self.takeover_pending {
            return "requesting control…";
        }
        if self.observer() {
            return "read-only · Alt+C take control";
        }
        match (&self.attachment, &self.control_mode) {
            (SessionAttachmentState::Attached, Some(norte_code_wire::ControlRole::Controller)) => {
                "● controller"
            }
            (SessionAttachmentState::Attached, _) => "checking control…",
            (SessionAttachmentState::Connecting, _) => "connecting…",
            (SessionAttachmentState::Failed { .. }, _) => "offline · Ctrl+R retry",
            (SessionAttachmentState::Disconnected, _) if self.key.is_some() => "disconnected",
            _ => "● ready",
        }
    }
}

pub(crate) mod settled_projection;
