//! Bounded, volatile observations for an embedded text execution.
//! A window outlives the runner only while the embedding application holds it.
mod committed;
use super::super::{Service, ServiceError, turn_names::TurnOrigin};
use norte::id::NodeId;
use norte_code_wire::{
    Delta, ErrorCode, Phase, ServerEventKind as Kind, SessionKey, TurnPhaseName,
};
use std::sync::Arc;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, watch};
use uuid::Uuid;

pub(in crate::service) const MAX_WINDOWS: usize = 32;
pub(in crate::service) const MAX_FACTS: usize = 4096;
pub(in crate::service) const MAX_TEXT_BYTES: usize = 1024 * 1024;

/// A position from exactly one volatile window. Not a delivery acknowledgement.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct TurnCursor {
    window: Uuid,
    offset: usize,
}

/// A closed public projection, never a raw event, prompt or tool payload.
#[derive(Clone, PartialEq, Eq)]
pub enum TurnFact {
    /// Runtime ordinal within the admitted session.
    Started(u64),
    /// A phase the runner observed.
    Phase(TurnPhaseName),
    /// A committed assistant message with visible text.
    Opened(NodeId),
    /// One complete public part, not a speculative stream fragment.
    Text {
        /// Immutable assistant node.
        message: NodeId,
        /// Contiguous visible position, starting at zero for this message.
        index: u32,
        /// Complete text, without private continuity data.
        text: Box<str>,
    },
    /// The end of this committed message, not necessarily the turn.
    Closed(NodeId),
    /// The authoritative checkpoint, not an inference from stream closure.
    Finished {
        /// Settled graph phase.
        phase: Phase,
        /// Whether an assistant message was committed.
        committed: bool,
        /// Whether the admission accepted cancellation.
        cancelled: bool,
        /// Sanitized failure category.
        error: Option<ErrorCode>,
        /// A policy ended the turn; the private diagnostic is not part of the view.
        policy_stopped: bool,
        /// Result of requested output validation, when applicable.
        output_schema_valid: Option<bool>,
    },
}

/// A read failure never authorizes repeating the input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TurnReadError {
    /// Cursor belongs to a different window or is beyond its committed prefix.
    #[error("invalid observation cursor")]
    InvalidCursor,
    /// The bounded prefix filled; reconcile with host history.
    #[error("turn observation retention exceeded")]
    Gap,
    /// The host cannot certify this projection. Do not resubmit the input.
    #[error("turn observation incomplete")]
    Indeterminate,
}

/// Failure while opening an embedded observation.
#[derive(Debug, thiserror::Error)]
pub enum ObserveError {
    /// Refused before preflight because all volatile windows are held.
    #[error("turn observation capacity exhausted")]
    Capacity,
    /// Host admission or initialization failed.
    #[error(transparent)]
    Service(#[from] ServiceError),
}

pub(in crate::service) struct Windows(Arc<Semaphore>);

impl Default for Windows {
    fn default() -> Self {
        Self(Arc::new(Semaphore::new(MAX_WINDOWS)))
    }
}

impl Windows {
    pub(in crate::service) fn reserve(&self) -> Result<Arc<Window>, ObserveError> {
        let permit = self
            .0
            .clone()
            .try_acquire_owned()
            .map_err(|_| ObserveError::Capacity)?;
        Ok(Arc::new(Window {
            id: Uuid::new_v4(),
            state: watch::channel(Prefix::default()).0,
            _permit: permit,
        }))
    }
}

#[derive(Default)]
struct Prefix {
    facts: Vec<TurnFact>,
    bytes: usize,
    failure: Option<TurnReadError>,
    staged: Option<TurnFact>,
}

impl Prefix {
    fn ended(&self) -> bool {
        self.failure.is_some() || matches!(self.facts.last(), Some(TurnFact::Finished { .. }))
    }

    fn append(&mut self, fact: TurnFact) {
        let limit = if matches!(fact, TurnFact::Finished { .. }) {
            MAX_FACTS
        } else {
            MAX_FACTS.saturating_sub(1)
        };
        if self.facts.len() >= limit {
            self.failure = Some(TurnReadError::Gap);
            return;
        }
        self.facts.push(fact);
    }
}

pub(in crate::service) struct Window {
    id: Uuid,
    state: watch::Sender<Prefix>,
    _permit: OwnedSemaphorePermit,
}

impl Window {
    pub(in crate::service) fn record(&self, kind: Kind) {
        let fact = match kind {
            Kind::TurnStarted(start) => TurnFact::Started(start.turn),
            Kind::TurnPhase(phase) => TurnFact::Phase(phase.phase),
            Kind::Delta(delta) => match delta.delta {
                // Only the immutable assistant node proves the final output.
                Delta::Text { .. } | Delta::Refusal { .. } | Delta::Reasoning { .. } => return,
                Delta::ToolArguments { .. } | Delta::Media { .. } => return self.interrupt(),
            },
            // These are not execution output. In particular, replay rows never become new text.
            Kind::Committed(_)
            | Kind::RequestReconstructed(_)
            | Kind::MessageReplayed(_)
            | Kind::CompactionStarted(_)
            | Kind::CompactionFinished(_)
            | Kind::SessionStats(_)
            | Kind::RetryScheduled(_)
            | Kind::RetryStarted(_)
            | Kind::Error(_) => return,
            _ => return self.interrupt(),
        };
        self.state.send_if_modified(|prefix| {
            if prefix.ended() {
                return false;
            }
            prefix.append(fact);
            true
        });
    }

    pub(in crate::service) fn interrupt(&self) {
        self.state.send_if_modified(|prefix| {
            if prefix.ended() {
                return false;
            }
            prefix.failure = Some(TurnReadError::Indeterminate);
            true
        });
    }

    // Staging does not wake readers. The original admission releases this result.
    pub(in crate::service) fn stage(&self, kind: Kind) {
        let Kind::TurnFinished(end) = kind else {
            return self.interrupt();
        };
        if !end.phase.is_idle() {
            return self.interrupt();
        }
        self.state.send_if_modified(|prefix| {
            if !prefix.ended() {
                prefix.staged = Some(TurnFact::Finished {
                    phase: end.phase,
                    committed: end.committed,
                    cancelled: end.cancelled,
                    error: end.error,
                    policy_stopped: end.policy_stop.is_some(),
                    output_schema_valid: end.output_schema_valid,
                });
            }
            false
        });
    }

    pub(in crate::service) fn release(&self) {
        self.state.send_if_modified(|prefix| {
            if prefix.ended() {
                return false;
            }
            if let Some(end) = prefix.staged.take() {
                prefix.append(end);
            } else {
                prefix.failure = Some(TurnReadError::Indeterminate);
            }
            true
        });
    }
}

/// A volatile reader. Holding it retains a window slot, never an admission gate.
/// A service retains up to 32 windows, each with up to 4,096 facts (including
/// the terminal) and 1 MiB of text. A gap never advances the reader silently.
pub struct ObservedTurn(pub(in crate::service) Arc<Window>);

impl ObservedTurn {
    /// Read the first retained fact after a cursor (or the start). Only a
    /// successfully read terminal has no successor. Dropping this wait does not
    /// acknowledge, consume or cancel anything.
    ///
    /// # Errors
    /// Reports a foreign cursor, retention gap or indeterminate publication.
    pub async fn next(
        &self,
        after: Option<TurnCursor>,
    ) -> Result<Option<(TurnCursor, TurnFact)>, TurnReadError> {
        if after.is_some_and(|cursor| cursor.window != self.0.id) {
            return Err(TurnReadError::InvalidCursor);
        }
        let index = after.map_or(0, |cursor| cursor.offset);
        let mut reader = self.0.state.subscribe();
        loop {
            {
                let prefix = reader.borrow_and_update();
                if let Some(fact) = prefix.facts.get(index) {
                    let cursor = TurnCursor {
                        window: self.0.id,
                        offset: index.saturating_add(1),
                    };
                    return Ok(Some((cursor, fact.clone())));
                }
                if index > prefix.facts.len() {
                    return Err(TurnReadError::InvalidCursor);
                }
                if let Some(failure) = prefix.failure {
                    return Err(failure);
                }
                if prefix.ended() {
                    return Ok(None);
                }
            }
            reader
                .changed()
                .await
                .map_err(|_| TurnReadError::Indeterminate)?;
        }
    }
}

impl Service {
    /// Run one text input for an existing, exact session key. This is a trusted
    /// embedded call, not remote admission or an idempotent retry API. Tool and
    /// media output are outside this projection and invalidate it, not the run.
    /// The caller must release retained readers to recover their window capacity.
    ///
    /// # Errors
    /// Returns capacity or normal host admission failures.
    pub async fn observe_text_turn(
        self: &Arc<Self>,
        session: SessionKey,
        input: String,
    ) -> Result<ObservedTurn, ObserveError> {
        let window = self.turns.windows.reserve()?;
        let mut origin = TurnOrigin::from(self.next_auto_request_id());
        origin.window = Some(Arc::clone(&window));
        let _ = self
            .admit_turn(origin, Some(session), Some(input), Vec::new(), None, false)
            .await?;
        Ok(ObservedTurn(window))
    }
}
