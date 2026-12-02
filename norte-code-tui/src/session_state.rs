//! The state that belongs to exactly one session.
//!
//! Everything here describes a single conversation: its connection, its turn,
//! its plan and todo lists, the question it is parked on, and the model it
//! runs. Keeping it in one struct is what lets the interface hold more than
//! one of them later without hunting for fields scattered across `UiModel`.

use crate::context::ContextUsage;
use crate::ui_model::{
    ActiveTurn, DebugOverlayMode, PendingQuestion, SessionAttachmentState, TurnState,
};
use norte_code_wire::plugin_widgets::WidgetUpdate;

/// The state of one conversation.
pub(crate) struct SessionScopedState {
    /// Where the connection to this session stands.
    pub(crate) attachment: SessionAttachmentState,
    /// Where the running turn is.
    pub(crate) turn: TurnState,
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
    pub(crate) jobs: Vec<norte_code_wire::JobSummary>,
    /// Rail sections tied to the effective selection at request time.
    pub(crate) plugin_rail: Option<(crate::plugin_widgets::Scope, Vec<WidgetUpdate>)>,
    /// The model the host reports, when known.
    pub(crate) model: Option<norte_code_wire::AgentRef>,
    /// The provider the host reports, when known.
    pub(crate) provider: Option<String>,
    /// The question the model is parked on, when one is open.
    pub(crate) question: Option<PendingQuestion>,
    /// How full this session's context window is.
    pub(crate) context: ContextUsage,
}

impl Default for SessionScopedState {
    fn default() -> Self {
        Self {
            attachment: SessionAttachmentState::Disconnected,
            turn: TurnState::Idle,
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
            plugin_rail: None,
            model: None,
            provider: None,
            question: None,
            context: ContextUsage::default(),
        }
    }
}
