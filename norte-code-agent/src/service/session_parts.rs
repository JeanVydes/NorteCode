//! The state of one session, split by lifecycle.
//!
//! A session record mixed facts that outlive the process (its identity, model
//! settings, the conversation it points at) with facts that describe a live
//! run (the turn running now, what waits behind it). They are kept apart here,
//! so a restart can restore the first and discard the second, instead of
//! rebuilding a running session from a stored one.

use std::collections::HashSet;

use chrono::{DateTime, Utc};

use norte_code_wire::{Phase, Reasoning, SessionKey, SessionTitleSource};

use crate::provider::ModelSpec;

use super::session_record::{ChildTerminalState, TurnBoundary};
use super::steering::Steered;
use super::subagents::ChildLifetime;

/// What a session is, independent of any run: restored at startup.
#[derive(Debug)]
pub(super) struct DurableSession {
    pub(super) title: Option<String>,
    pub(super) title_source: SessionTitleSource,
    /// The model the session is on, when one was resolved.
    pub(super) spec: Option<ModelSpec>,
    /// The agent profile it was created under.
    pub(super) agent_profile: Option<String>,
    pub(super) binding_content: Option<norte::BlobId>,
    pub(super) agent_binding: Option<norte_code_config::SessionAgentBinding>,
    pub(super) active_projection: Option<norte_code_core::context_projection::ActiveProjection>,
    pub(super) extension_state: norte_code_core::extension_state::ExtensionState,
    pub(super) input_receipts: norte_code_core::session_stats::input_receipts::InputReceipts,
    pub(super) supervised_work: norte_code_core::supervised_work::WorkLedger,
    pub(super) child_messages: norte_code_core::supervised_work::MessageReceipts,
    pub(super) prompt_revisions: Vec<norte_code_core::session_stats::PromptRevision>,
    pub(super) model_selection: norte_code_core::session_stats::ModelSelection,
    /// A model switch accepted while it was busy, applied at the next idle
    /// boundary.
    pub(super) pending_model: Option<norte_code_core::pending_model::PendingModel>,
    pub(super) created_at: DateTime<Utc>,
    /// The reasoning override, and the one for the next turn only.
    pub(super) reasoning: Option<Reasoning>,
    pub(super) pending_reasoning: Option<Reasoning>,
    /// Turn ids pinned through compaction.
    pub(super) pinned_turn_ids: HashSet<String>,
    /// Explicit per-session ceiling (including delegation or a legacy frozen list).
    /// Each request intersects it with the effective profile.
    pub(super) tool_selection: super::ToolSelection,
    /// The tools it refuses or allows without asking again.
    pub(super) denied_tools: Vec<String>,
    pub(super) allowed_tools: Vec<String>,
    /// The session it was compacted from, when it was.
    pub(super) compacted_from: Option<norte::SessionId>,
    /// The history length the last compaction wrote.
    pub(super) compaction_baseline: usize,
    /// Durable turn-to-conversation boundaries.
    pub(super) turn_boundaries: Vec<TurnBoundary>,
    /// Write-ahead intent, cleared only when the terminal boundary is saved.
    pub(super) pending_terminal_turn: Option<u64>,
    pub(super) pending_public_id: Option<norte_code_core::session_stats::PublicTurnId>,
    /// History items retained after their turns leave the active context:
    /// turn, role, kind, text, timestamp and the call they belong to.
    pub(super) rewound_history: Vec<norte_code_core::session_stats::RewoundItem>,
    /// Who it came from, for an imported session.
    pub(super) imported_from: Option<norte_code_wire::ImportedFrom>,
    /// An imported root waits for its first controller.
    pub(super) imported_suspended: bool,
    pub(super) archived: bool,
    /// The delegation side: parent, lifetime, depth and terminal state.
    pub(super) delegation: DelegationLinks,
    /// Usage and cost counters.
    pub(super) accounting: Accounting,
}

/// How a session relates to the one that spawned it.
#[derive(Debug)]
pub(super) struct DelegationLinks {
    pub(super) parent_client: Option<SessionKey>,
    pub(super) parent_tool_call_id: Option<String>,
    pub(super) child_lifetime: Option<ChildLifetime>,
    pub(super) child_terminal: Option<ChildTerminalState>,
    /// 0 for a session a client made, one more than its parent's for a child.
    pub(super) depth: u32,
}

/// What a session has spent and what it currently holds.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Accounting {
    /// Messages already reported for usage.
    pub(super) billed: usize,
    /// Model requests reported.
    pub(super) requests: u64,
    /// Provider-reported cost, summed.
    pub(super) cost: f64,
    /// Requests that carried no cost.
    pub(super) unpriced: u64,
    pub(super) input_tokens: u64,
    pub(super) output_tokens: u64,
    pub(super) cache_read_tokens: u64,
    pub(super) cache_write_tokens: u64,
    /// The input tokens of the last request: what the context holds now.
    pub(super) context_used: u64,
}

/// What a live run adds on top: it exists only while the process does.
#[derive(Debug)]
pub(super) struct EphemeralSession {
    /// No production producer: experimental per-session execution ceiling, never a grant.
    pub(super) fixed_text: bool,
    pub(super) fixed_grant: Option<crate::provider::NativeGrant>,
    /// A pin/unpin cycle must not restore a previous request projection.
    pub(super) pin_epoch: uuid::Uuid,
    pub(super) summary_route_epoch: uuid::Uuid,
    pub(super) summary_budget: super::context_projection::SessionBudget,
    pub(super) candidate: Option<super::context_projection::CandidateSlot>,
    pub(super) projection_grant: Option<crate::runtime::request_projection::LiveProjection>,
    /// The phase a client observes.
    pub(super) phase: Phase,
    /// The RAEP turn id of the turn running or last run.
    pub(super) last_turn: u64,
    /// Whether a compaction is running.
    pub(super) compacting: bool,
    /// Messages queued for the next turn boundary, in arrival order.
    pub(super) pending_steers: Vec<Steered>,
    /// Whether the delegator is suspended (RFC 8.2.11).
    pub(super) delegator_suspended: bool,
    pub(super) delegator_queue: Vec<String>,
    pub(super) pending_delegator_messages: Vec<norte_code_core::supervised_work::QueuedMessage>,
    pub(super) pending_delegator_question_id: Option<String>,
    /// When it was last active, in milliseconds since the epoch.
    pub(super) activity_at_ms: Option<i64>,
    pub(super) last_interaction_at_ms: Option<i64>,
}

impl EphemeralSession {
    pub(super) fn invalidate_summary_route(&mut self) {
        self.summary_route_epoch = uuid::Uuid::new_v4();
        self.summary_budget = super::context_projection::SessionBudget::default();
    }
}

impl Default for EphemeralSession {
    fn default() -> Self {
        Self {
            pin_epoch: uuid::Uuid::new_v4(),
            summary_route_epoch: uuid::Uuid::new_v4(),
            fixed_text: false,
            fixed_grant: None,
            summary_budget: super::context_projection::SessionBudget::default(),
            candidate: None,
            projection_grant: None,
            phase: Phase::Idle,
            last_turn: 0,
            compacting: false,
            pending_steers: Vec::new(),
            delegator_suspended: false,
            delegator_queue: Vec::new(),
            pending_delegator_messages: Vec::new(),
            pending_delegator_question_id: None,
            activity_at_ms: None,
            last_interaction_at_ms: None,
        }
    }
}
