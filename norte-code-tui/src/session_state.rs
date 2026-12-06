//! The state that belongs to exactly one session.
//!
//! Everything here describes a single conversation: its connection, its turn,
//! its plan and todo lists, and the model it
//! runs. Keeping it in one struct is what lets the interface hold more than
//! one of them later without hunting for fields scattered across `UiModel`.

use crate::context::ContextUsage;
use crate::ui_model::{ActiveTurn, DebugOverlayMode, SessionAttachmentState, TurnState};
use norte_code_wire::plugin_widgets::WidgetUpdate;

/// One subagent of this session, as the rail lists it.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct SubagentRow {
    /// The child session id.
    pub(crate) session: String,
    /// Its title, when the host named it.
    pub(crate) title: Option<String>,
    /// Where it stands, as the wire names it.
    pub(crate) state: norte_code_wire::ChildState,
    /// The session phase, when the host reported one.
    pub(crate) phase: Option<norte_code_wire::Phase>,
}

/// The state of one conversation.
pub(crate) struct SessionScopedState {
    /// Where the connection to this session stands.
    pub(crate) attachment: SessionAttachmentState,
    /// Where the running turn is.
    pub(crate) turn: TurnState,
    /// The session's own phase, as the host last reported it.
    pub(crate) session_phase: Option<norte_code_wire::Phase>,
    /// The turn the host is running, when known; cleared on turn end.
    pub(crate) active_turn: Option<ActiveTurn>,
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
    /// The session's plans.
    pub(crate) plans: Vec<norte_code_wire::PlanSummary>,
    /// The session's task list.
    pub(crate) todos: Vec<norte_code_wire::TodoInfo>,
    /// The session's background jobs.
    pub(crate) jobs: Vec<norte_code_wire::JobInfo>,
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

impl Default for SessionScopedState {
    fn default() -> Self {
        Self {
            attachment: SessionAttachmentState::Disconnected,
            turn: TurnState::Idle,
            session_phase: None,
            active_turn: None,
            key: None,
            is_subagent: false,
            title: None,
            pending_model: None,
            pending_reasoning: None,
            reasoning: None,
            debug_override: None,
            plans: Vec::new(),
            todos: Vec::new(),
            jobs: Vec::new(),
            subagents: Vec::new(),
            plugin_rail: None,
            model: None,
            provider: None,
            context: ContextUsage::default(),
        }
    }
}
