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

fn completed_turn(cancelled: bool) -> TurnStateChanged {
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

#[cfg(test)]
#[path = "../../tests/unit/payloads.rs"]
mod tests;
