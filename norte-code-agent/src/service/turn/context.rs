//! The state one turn carries while it runs.

use super::observations::Window;
use crate::service::{EventStream, mapping, turn_coordinator::Publication};
use futures_util::StreamExt;
use norte::domain::part::Part;
use std::sync::Arc;
use tokio::sync::mpsc;

use crate::runtime::Harness;
use norte::id::SessionId;
use norte_code_wire::{ServerEvent, SessionKey};

use crate::service::Stats;
use crate::service::compaction_mechanism::CompactionGate;

pub(crate) struct TurnContext<'a> {
    pub(super) engine: &'a Harness,
    pub(super) request_id: u64,
    pub(super) key: &'a SessionKey,
    pub(super) nid: SessionId,
    pub(super) stats: &'a mut Stats,
    pub(super) tx: &'a TurnOutput,
    pub(super) gate: Option<&'a CompactionGate>,
    pub(super) output_schema_valid: Option<bool>,
}

/// The producer writes to exactly one destination. An embedded reader is not
/// part of the runner's cancellation or backpressure policy.
pub(super) enum TurnOutput {
    Direct(mpsc::Sender<ServerEvent>),
    Retained(Arc<Window>),
}

impl TurnOutput {
    pub(super) fn open(
        window: Option<Arc<Window>>,
        leading: Vec<ServerEvent>,
    ) -> (Self, EventStream) {
        if let Some(window) = window {
            for event in leading {
                if matches!(event.kind, norte_code_wire::ServerEventKind::TurnStarted(_)) {
                    window.record(event.kind);
                }
            }
            return (
                Self::Retained(window),
                Box::pin(futures_util::stream::empty()),
            );
        }
        let (tx, rx) = mpsc::channel(256);
        let events = futures_util::stream::iter(leading)
            .chain(futures_util::stream::unfold(rx, |mut rx| async move {
                rx.recv().await.map(|event| (event, rx))
            }));
        (Self::Direct(tx), Box::pin(events))
    }

    pub(super) fn check_part(&self, event: &crate::runtime::EngineEvent) {
        if let Self::Retained(window) = self
            && let crate::runtime::EngineEvent::PartCompleted { part, .. } = event
            && !matches!(part, Part::Text(_) | Part::Refusal(_) | Part::Reasoning(_))
            && !(window.tool_status && matches!(part, Part::ToolCall(_)))
        {
            window.interrupt();
        }
    }

    pub(super) fn direct(&self) -> Option<&mpsc::Sender<ServerEvent>> {
        match self {
            Self::Direct(tx) => Some(tx),
            Self::Retained(_) => None,
        }
    }

    pub(super) async fn send(&self, event: ServerEvent) -> bool {
        match self {
            Self::Direct(tx) => mapping::emit(tx, event).await,
            Self::Retained(window) => {
                window.record(event.kind);
                true
            }
        }
    }

    pub(super) async fn stage(&self, owner: &Publication, event: ServerEvent) -> bool {
        match self {
            Self::Direct(tx) => owner.after_release(tx, event).await,
            Self::Retained(window) => {
                window.stage(event.kind);
                true
            }
        }
    }
}
