//! Exclusive text binding. The host's reader permit charges every
//! entry (32 per service pending durable confirmation). No eviction on read:
//! returning an observation is not evidence that the journal accepted it.
//! Dropping this binding after shutdown releases its entire bounded batch.
mod control;
mod retirement;
pub(super) use retirement::Readers;

use self::raep_types::{
    ContentPart, Event, ExecutionId, InteractionAnswer, InteractionId, Message, Principal,
    ResourceRef, ResourceResult, SessionId,
};
use super::{access::ExistingSessions, projection::project};
use norte_code_agent::{
    Service,
    service::{InputIdentity, ObservedTurn, SubmitError, TurnReadError},
};
use norte_code_core::session_stats::input_receipts::InputError;
use norte_code_wire::SessionKey;
use raep_ports::{
    ExecutionControl, ExecutionObservationPort, InteractionAccess, InvocationContext,
    ObservationCursor, ResourceAccess, RuntimeError, RuntimeFuture, SessionAccess,
};
use raep_types_v2 as raep_types;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
};
use uuid::Uuid;

use retirement::Retained;
#[derive(Clone)]
pub(super) struct Executions {
    service: Arc<Service>,
    sessions: ExistingSessions,
    readers: Readers,
    max_text_bytes: usize,
    #[cfg(test)]
    before_submit: super::BeforeSubmit,
}

impl Executions {
    pub(super) fn new(
        service: Arc<Service>,
        sessions: ExistingSessions,
        max_text_bytes: usize,
        readers: Readers,
        #[cfg(test)] before_submit: super::BeforeSubmit,
    ) -> Self {
        Self {
            service,
            sessions,
            readers,
            max_text_bytes,
            #[cfg(test)]
            before_submit,
        }
    }
}
fn exact_id(execution: &ExecutionId) -> Result<Uuid, RuntimeError> {
    let id = Uuid::parse_str(execution.as_str()).map_err(|_| RuntimeError::InvalidIdentifier)?;
    if id.to_string() != execution.as_str() {
        return Err(RuntimeError::InvalidIdentifier);
    }
    Ok(id)
}

fn text_input(input: Message, limit: usize) -> Result<String, RuntimeError> {
    let mut parts = input.content.into_inner().into_iter();
    let (Some(ContentPart::Text(text)), None) = (parts.next(), parts.next()) else {
        return Err(RuntimeError::Unsupported);
    };
    if text.trim().is_empty() || text.len() > limit {
        return Err(RuntimeError::Conflict {
            reason: "expected bounded nonblank text".into(),
        });
    }
    Ok(text)
}

fn unknown() -> RuntimeError {
    RuntimeError::OutcomeUnknown {
        message: "Execution requires host reconciliation".into(),
    }
}

fn rejection(error: &SubmitError) -> RuntimeError {
    match error {
        SubmitError::Receipt(InputError::InvalidIdentity) => RuntimeError::InvalidIdentifier,
        SubmitError::Receipt(InputError::Conflict) => RuntimeError::Conflict {
            reason: "input identity conflict".into(),
        },
        SubmitError::Receipt(InputError::InvalidReservation) | SubmitError::OutcomeUnknown => {
            unknown()
        }
        SubmitError::Busy => RuntimeError::Conflict {
            reason: "session busy".into(),
        },
        SubmitError::Denied => RuntimeError::Denied {
            reason: "input unavailable".into(),
        },
        SubmitError::Capacity | SubmitError::Receipt(InputError::Capacity) => {
            RuntimeError::Failed {
                message: "input capacity unavailable".into(),
                retryable: false,
            }
        }
    }
}

impl ExecutionControl for Executions {
    fn submit<'a>(
        &'a self,
        ctx: &'a InvocationContext,
        session: &'a SessionId,
        input: Message,
    ) -> RuntimeFuture<'a, ExecutionId> {
        Box::pin(async move {
            let principal = ctx.principal();
            if principal.tenant.is_some()
                || !matches!(ctx.key().resource(), ResourceRef::Session(bound) if bound == session)
            {
                return Err(RuntimeError::NotFound);
            }
            #[cfg(test)]
            (self.before_submit)(ctx, &input)?;
            let text = text_input(input, self.max_text_bytes)?;
            let identity = InputIdentity {
                issuer: principal.subject.as_str().to_owned(),
                invocation: ctx.invocation().as_str().to_owned(),
                fingerprint: *ctx.fingerprint().as_bytes(),
            };
            let readers = self.readers.clone();
            let owner = principal.clone();
            let bound = session.clone();
            let key = SessionKey::new(session.as_str());
            if !self.sessions.exists(principal, session).await? {
                return Err(RuntimeError::NotFound);
            }
            // Fresh admission reserves a charged window before writes. A host
            // retry returns only the original ID, even under window pressure.
            let retain = move |execution, reader| {
                readers.insert(execution, owner, bound, reader);
            };
            let id = if self.sessions.managed() {
                self.service
                    .submit_session_input(key, text, identity, retain)
                    .await
            } else {
                self.service
                    .submit_text_input(key, text, identity, retain)
                    .await
            }
            .map_err(|error| rejection(&error))?;
            ExecutionId::new(id.to_string()).map_err(|_| unknown())
        })
    }

    fn cancel<'a>(
        &'a self,
        ctx: &'a InvocationContext,
        execution: &'a ExecutionId,
    ) -> RuntimeFuture<'a, ()> {
        Box::pin(self.request_cancel(ctx, execution))
    }
}

fn read_error(error: TurnReadError) -> RuntimeError {
    match error {
        TurnReadError::InvalidCursor => RuntimeError::InvalidIdentifier,
        TurnReadError::Gap | TurnReadError::Indeterminate => unknown(),
    }
}

impl ExecutionObservationPort for Executions {
    fn next<'a>(
        &'a self,
        execution: &'a ExecutionId,
        after: Option<&'a ObservationCursor>,
    ) -> RuntimeFuture<'a, Option<(ObservationCursor, Event)>> {
        Box::pin(async move {
            let retained = self.lookup(execution)?.ok_or_else(unknown)?;
            let reader = &retained.reader;
            let mut cursor = after
                .map(|token| reader.parse_checkpoint(token.as_str()))
                .transpose()
                .map_err(read_error)?;
            while let Some((next, fact)) = reader.next(cursor).await.map_err(read_error)? {
                if !self.sessions.managed()
                    && matches!(
                        &fact,
                        norte_code_agent::service::TurnFact::ToolStarted(_)
                            | norte_code_agent::service::TurnFact::ToolSettled { .. }
                    )
                {
                    return Err(unknown());
                }
                if let Some(event) = project(execution, fact, self.max_text_bytes)? {
                    let token = ObservationCursor::new(next.checkpoint())?;
                    if event.is_terminal() {
                        retained.record_terminal(&token)?;
                    }
                    return Ok(Some((token, event)));
                }
                // Progress only. Never mutate the caller's checkpoint.
                cursor = Some(next);
            }
            Ok(None)
        })
    }
}

impl ResourceAccess for Executions {
    fn belongs_to<'a>(
        &'a self,
        principal: &'a Principal,
        session: &'a SessionId,
        resource: &'a ResourceRef,
    ) -> RuntimeFuture<'a, bool> {
        Box::pin(async move {
            let ResourceRef::Execution(execution) = resource else {
                return Ok(false);
            };
            Ok(self
                .owned(principal, execution)
                .await?
                .is_some_and(|bound| &bound.session == session))
        })
    }

    fn resolve<'a>(
        &'a self,
        principal: &'a Principal,
        resource: &'a ResourceRef,
    ) -> RuntimeFuture<'a, ResourceResult> {
        Box::pin(async move {
            let ResourceRef::Session(id) = resource else {
                return Err(RuntimeError::Unsupported);
            };
            if !self.sessions.managed() || !self.sessions.exists(principal, id).await? {
                return Err(RuntimeError::NotFound);
            }
            // Read the live profile selection, not a stale persisted route or
            // the directory of every other principal. Reasoning is an override.
            let key = SessionKey::new(id.as_str());
            let mut row = self
                .service
                .session_info(&key)
                .map_err(|error| match error {
                    norte_code_agent::ServiceError::UnknownSession(_) => RuntimeError::NotFound,
                    _ => RuntimeError::Failed {
                        message: "session metadata unavailable".into(),
                        retryable: false,
                    },
                })?;
            if let Some(parent) = &row.parent {
                let parent =
                    SessionId::new(parent.as_str()).map_err(|_| RuntimeError::InvalidIdentifier)?;
                if !self.sessions.exists(principal, &parent).await? {
                    row.parent = None;
                }
            }
            if row.session != key || !self.sessions.exists(principal, id).await? {
                return Err(RuntimeError::NotFound);
            }
            let data = serde_json::to_value(row).map_err(|_| RuntimeError::Failed {
                message: "session metadata unavailable".into(),
                retryable: false,
            })?;
            let content = raep_types::Content::new(vec![ContentPart::Structured(data)])
                .map_err(|_| RuntimeError::InvalidIdentifier)?;
            Ok(ResourceResult {
                resource: resource.clone(),
                content,
            })
        })
    }
}

impl InteractionAccess for Executions {
    fn respond<'a>(
        &'a self,
        _ctx: &'a InvocationContext,
        _session: &'a SessionId,
        _interaction: &'a InteractionId,
        _answer: InteractionAnswer,
    ) -> RuntimeFuture<'a, ()> {
        Box::pin(async { Err(RuntimeError::Unsupported) })
    }
}

#[cfg(test)]
mod tests;
