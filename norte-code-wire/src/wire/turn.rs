//! Turn phase and active turn snapshots.

use super::*;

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
