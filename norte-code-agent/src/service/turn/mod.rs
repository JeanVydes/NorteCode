//! One turn, from admission to its last event: what it carries, what it
//! streams, what it replays and what it records.
//!
//! The turn is one domain even though it is many files: starting it takes the
//! session's admission, running it walks the engine, and each event is mapped
//! and settled on the way out. They share the `TurnContext` and the stats it
//! carries, so they are modules of this domain rather than of the service.

pub(crate) mod context;
pub(crate) mod events;
mod finish;
pub(crate) mod history;
pub(super) mod input;
pub(crate) mod media;
pub(super) mod observations;
pub(crate) mod parts;
mod run;
mod start;
mod telemetry;

use std::sync::Arc;

use crate::service::{
    EventStream, Service, ServiceError, turn_coordinator::TurnReceipt, turn_names::TurnOrigin,
};
use norte_code_wire::{Attachment, Reasoning as ProtocolReasoning, SessionKey};

struct TurnRequest {
    origin: TurnOrigin,
    input: Option<String>,
    attachments: Vec<Attachment>,
    reasoning: Option<ProtocolReasoning>,
    replay: bool,
}

struct Started {
    receipt: TurnReceipt,
    events: EventStream,
    execution: Option<uuid::Uuid>,
}

impl Service {
    /// The outer option distinguishes a new message (which replaces the
    /// message budget) from a resume (which keeps the one already in force).
    pub(crate) async fn start_turn(
        self: &Arc<Self>,
        origin: impl Into<TurnOrigin>,
        session: Option<SessionKey>,
        input: Option<String>,
        attachments: Vec<Attachment>,
        reasoning: Option<ProtocolReasoning>,
        replay: bool,
    ) -> Result<EventStream, ServiceError> {
        let origin = origin.into();
        let (_, events) = self
            .admit_turn(origin, session, input, attachments, reasoning, replay)
            .await?;
        Ok(events)
    }

    /// An already-consumed job report yields an empty stream and no admission.
    pub(in crate::service) async fn admit_turn(
        self: &Arc<Self>,
        origin: TurnOrigin,
        session: Option<SessionKey>,
        input: Option<String>,
        attachments: Vec<Attachment>,
        reasoning: Option<ProtocolReasoning>,
        replay: bool,
    ) -> Result<(Option<TurnReceipt>, EventStream), ServiceError> {
        let deadline = self.turns.deadline();
        let request = TurnRequest {
            origin,
            input,
            attachments,
            reasoning,
            replay,
        };
        tokio::select! {
            biased;
            () = deadline.cancelled() => Err(ServiceError::TurnGateClosed),
            stream = self.wait_for_turn(session, request) => stream,
        }
    }

    async fn wait_for_turn(
        self: &Arc<Self>,
        session: Option<SessionKey>,
        request: TurnRequest,
    ) -> Result<(Option<TurnReceipt>, EventStream), ServiceError> {
        let key = match session {
            Some(key) => {
                self.require_record(&key)?;
                key
            }
            None => self.create_session(None).await?,
        };
        // Waiting may span a compaction or a model change. Only the owner may
        // resolve the conversation and model used for the next execution.
        let admission = self.turns.admit(&key).await?;
        if !request.origin.needed(self, &key) {
            return Ok((None, Box::pin(futures_util::stream::empty())));
        }
        let started = self.prepare_turn(key, admission, request, None).await?;
        Ok((Some(started.receipt), started.events))
    }
}
