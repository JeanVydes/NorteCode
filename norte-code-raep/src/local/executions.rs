//! Exclusive text binding. The host's reader permit charges every
//! entry (32 per service, including terminal windows). No eviction on read:
//! returning an observation is not evidence that the journal accepted it.
//! Dropping this binding after shutdown releases its entire bounded batch.
mod control;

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

struct Retained {
    principal: Principal,
    session: SessionId,
    reader: ObservedTurn,
}

#[derive(Clone)]
pub(super) struct Executions {
    service: Arc<Service>,
    sessions: ExistingSessions,
    readers: Arc<Mutex<HashMap<Uuid, Arc<Retained>>>>,
    max_text_bytes: usize,
    #[cfg(test)]
    before_submit: super::BeforeSubmit,
}

impl Executions {
    pub(super) fn new(
        service: Arc<Service>,
        sessions: ExistingSessions,
        max_text_bytes: usize,
        #[cfg(test)] before_submit: super::BeforeSubmit,
    ) -> Self {
        Self {
            service,
            sessions,
            readers: Arc::default(),
            max_text_bytes,
            #[cfg(test)]
            before_submit,
        }
    }
    fn lookup(&self, execution: &ExecutionId) -> Result<Option<Arc<Retained>>, RuntimeError> {
        let id = exact_id(execution)?;
        Ok(self
            .readers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&id)
            .cloned())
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
            let readers = Arc::clone(&self.readers);
            let owner = principal.clone();
            let bound = session.clone();
            let key = SessionKey::new(session.as_str());
            if !self.sessions.exists(principal, session).await? {
                return Err(RuntimeError::NotFound);
            }
            // Fresh admission reserves a charged window before writes. A host
            // retry returns only the original ID, even under window pressure.
            let id = self
                .service
                .submit_text_input(key, text, identity, move |execution, reader| {
                    // Receipt identity and the reader's volatile cursor namespace
                    // are independent. Neither is permission to address a session.
                    let retained = Arc::new(Retained {
                        principal: owner,
                        session: bound,
                        reader,
                    });
                    readers
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .entry(execution)
                        .or_insert(retained);
                })
                .await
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
                if let Some(event) = project(execution, fact, self.max_text_bytes)? {
                    return Ok(Some((ObservationCursor::new(next.checkpoint())?, event)));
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
        _principal: &'a Principal,
        _resource: &'a ResourceRef,
    ) -> RuntimeFuture<'a, ResourceResult> {
        Box::pin(async { Err(RuntimeError::Unsupported) })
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
mod tests {
    use super::*;
    use raep_types_v2::{Content, MessageId};

    fn message(parts: Vec<ContentPart>) -> Message {
        Message {
            id: MessageId::generate(),
            content: Content::new(parts).expect("nonempty"),
        }
    }

    #[test]
    fn single_part_is_exact_and_bounded_by_utf8_bytes() {
        let input = message(vec![ContentPart::Text(" é ".into())]);
        assert_eq!(text_input(input.clone(), 4), Ok(" é ".into()));
        assert!(text_input(input, 3).is_err());
        assert!(text_input(message(vec![ContentPart::Text(" ".into())]), 4).is_err());
        for parts in [
            vec![ContentPart::Text("x".into()); 2],
            vec![ContentPart::Structured(serde_json::Value::Null)],
        ] {
            let result = text_input(message(parts), 4);
            assert_eq!(result, Err(RuntimeError::Unsupported));
        }
    }

    #[test]
    fn reject_alternate_encodings_and_never_offer_retry_after_uncertainty() {
        let id = Uuid::new_v4();
        let canonical = ExecutionId::new(id.to_string()).expect("id");
        let alias = ExecutionId::new(id.simple().to_string()).expect("alias");
        assert_eq!(exact_id(&canonical), Ok(id));
        assert_eq!(exact_id(&alias), Err(RuntimeError::InvalidIdentifier));
        assert_eq!(rejection(&SubmitError::OutcomeUnknown), unknown());
        assert_eq!(read_error(TurnReadError::Gap), unknown());
        assert_eq!(read_error(TurnReadError::Indeterminate), unknown());
        assert_eq!(
            read_error(TurnReadError::InvalidCursor),
            RuntimeError::InvalidIdentifier
        );
        assert!(!rejection(&SubmitError::Capacity).is_retryable());
        let conflict = rejection(&SubmitError::Receipt(InputError::Conflict));
        assert!(matches!(conflict, RuntimeError::Conflict { .. }));
    }
}
