//! Canonical RAEP payloads emitted by the `NorteCode` adapter.

use norte_code_wire::CatalogKind;
use norte_code_wire::Delta;
#[cfg(test)]
use norte_code_wire::JobInfo;
use norte_code_wire::payload::{
    AgentChanged, ChildSessionStarted, ChildSessionUpdated, CompactionFinished,
    DelegatorStateChanged, TokenChannel, TokenDelta, ToolFinished, ToolOutput, ToolStarted,
    ToolStatus,
};
use norte_code_wire::{
    JobsStoppedEvent, ReasoningDowngradedEvent, SessionStatsEvent, SessionTodosEvent,
};
use raep_types::{ErrorPayload, HistoryItem, HistoryPage, StopReason, TurnState, TurnStateChanged};
use serde::Serialize;
use serde_json::Value;

mod canonical;
mod standard;

pub(crate) use canonical::canonical_event_payload;
#[cfg(test)]
use serde_json::json;
pub(crate) use standard::standard_event_payload;

/// Serializes a typed RAEP payload. Call sites never build wire JSON by hand.
///
/// The return is `Value` only because the envelope's payload slot is the
/// spec's generic `P`. Every caller passes a closed struct, and the client
/// decodes it back into the matching struct. No payload is built as `Value`.
pub(crate) fn payload<T: Serialize>(value: T) -> Value {
    serialized(value)
}

/// Converts a value that is known to be serializable without aborting the host.
pub(crate) fn serialized<T: Serialize>(value: T) -> Value {
    serde_json::to_value(value).unwrap_or_else(|error| {
        tracing::warn!("could not serialize a RAEP payload: {error}");
        Value::Null
    })
}

fn completed_turn(done: &norte_code_wire::TurnFinished) -> TurnStateChanged {
    let cancelled = done.cancelled || done.policy_stop.is_some();
    if let Some(code) = done.error.filter(|_| !cancelled) {
        return TurnStateChanged {
            state: TurnState::Failed,
            stop_reason: Some(StopReason::Error),
            usage: None,
            error: Some(ErrorPayload {
                code: code.to_string(),
                message: format!("Turn failed: {code}."),
                retryable: None,
                details: None,
            }),
        };
    }
    TurnStateChanged {
        state: if cancelled {
            TurnState::Cancelled
        } else {
            TurnState::Completed
        },
        stop_reason: Some(if cancelled {
            StopReason::Cancelled
        } else {
            StopReason::EndTurn
        }),
        usage: None,
        error: None,
    }
}

/// Why a turn stopped, read from the reason the service reported.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TurnStop {
    /// The person or a parent cancelled it.
    Cancelled,
    /// It ended for any other reason: a provider failure, a hook.
    Failed,
}

impl TurnStop {
    /// Reads the reason the service wrote. The cancellation reason is a wire
    /// fact, spelled once in `norte_code_wire`.
    pub(crate) fn of(reason: &str) -> Self {
        if reason == norte_code_wire::TURN_CANCELLED_REASON {
            Self::Cancelled
        } else {
            Self::Failed
        }
    }
}

/// The wire turn state a client attached mid-turn is told about.
fn active_turn_state(
    phase: norte_code_wire::ActiveTurnPhase,
) -> norte_code_wire::CanonicalTurnState {
    use norte_code_wire::ActiveTurnPhase;
    match phase {
        ActiveTurnPhase::Accepted => norte_code_wire::CanonicalTurnState::Queued,
        ActiveTurnPhase::CallingProvider => norte_code_wire::CanonicalTurnState::CallingProvider,
        ActiveTurnPhase::Reasoning => norte_code_wire::CanonicalTurnState::Reasoning,
        ActiveTurnPhase::Responding => norte_code_wire::CanonicalTurnState::Responding,
        ActiveTurnPhase::PreparingTool => norte_code_wire::CanonicalTurnState::PreparingTool,
        ActiveTurnPhase::ExecutingTool => norte_code_wire::CanonicalTurnState::ExecutingTool,
        ActiveTurnPhase::Compacting => norte_code_wire::CanonicalTurnState::Compacting,
        ActiveTurnPhase::Retrying => norte_code_wire::CanonicalTurnState::Retrying,
    }
}

#[cfg(test)]
#[path = "../../tests/unit/payloads.rs"]
mod tests;
