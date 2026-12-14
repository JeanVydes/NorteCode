//! RAEP 2 session lifecycle and sequential text submissions.
//! The upstream client owns correlation, ordered delivery, confirmation and ACKs.
mod cancellation;
mod session;
pub use session::{
    discover, history_page, open_session, read_operation, session_info, session_reads,
};
mod dialogue;
pub use dialogue::{DialogueCheckpoint, ExistingTextSession};
use dialogue::{Progress, run};
mod output;
mod reconnect;

pub use reconnect::{Binding, existing_text_at, existing_text_at_with_application};
use reconnect::{next, resume, transport_loss};

use chrono::Utc;
use output::Answer;
use raep_client::{CancelSafeRead, Client, Correlated, MessageAssembler, Processed, SendError};
use raep_net::{NetworkCarrier, NetworkError};
use raep_types_v2::{
    AttachAccess, AttachMode, AttachRequest, Attachment, Content, ContentPart, Envelope, ErrorCode,
    Frame, FrameId, InvocationId, Message, MessageId, Observed, Request, Response, SessionId,
    SessionTarget, StandardErrorCode, StreamPosition, SubmitRequest,
};
use std::{future::ready, num::NonZeroUsize};

const TEXT_BYTES: usize = 8 * 1024;
const MAX_PEER_FRAME: u64 = 1024 * 1024;
const WINDOW: usize = 8;
const MAX_FRAMES: usize = 512;
// The assembler reserves even closed identities until execution settlement.
// Allow tool-loop prefaces without resetting replay or forgetting duplicate IDs.
const MAX_MESSAGES_PER_EXECUTION: usize = 32;

/// Outcome of a failed one-shot prompt. No failure requests automatic resubmission.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PromptError {
    /// The input was blank or outside the local text bound.
    #[error("expected nonblank text of at most 8 KiB")]
    Input,
    /// Negotiation, controller access or catch-up failed before submission.
    #[error("could not attach to the existing session")]
    Attach,
    /// A known pre-admission refusal with no provisional execution observation.
    #[error("prompt rejected: {0:?}")]
    Rejected(ErrorCode),
    /// A submission may have taken effect. Reconcile it; never infer success or retry.
    #[error("could not confirm the prompt outcome")]
    OutcomeUnknown,
    /// The admitted execution settled as cancelled.
    #[error("the execution was cancelled")]
    Cancelled,
    /// The admitted execution settled with a failure.
    #[error("execution failed: {0:?}")]
    Failed(ErrorCode),
}

type Result<T> = std::result::Result<T, PromptError>;

/// Send exactly one text input (up to 8 KiB) once control and prior replay
/// have been verified. Supply an exclusive carrier from an authenticated
/// [`raep_net::Endpoint`]. This owns the connection through best-effort shutdown.
/// Only the complete text message of the accepted, successfully settled execution
/// is returned. No historic text, speculative fragment or partial answer escapes.
/// This pre-opened carrier is never replaced. For one observer reconnect, use
/// [`existing_text_at`] with a pinned endpoint instead.
///
/// # Errors
/// Returns [`PromptError`] for invalid input, missing authority, refusal, ambiguous
/// delivery, mixed executions, unsupported output, cancellation or failure. Dropping
/// this future after submission also leaves the outcome unknown, not cancelled.
pub async fn existing_text(
    carrier: NetworkCarrier,
    session: &SessionId,
    text: &str,
) -> std::result::Result<Observed<Message>, PromptError> {
    run(
        ready(Some(carrier)),
        ready(None),
        session,
        &mut Progress::Start,
        text,
        |_| std::future::ready(true),
    )
    .await
}

fn request(message: Request) -> Envelope<Request> {
    Envelope::new(
        FrameId::generate(),
        Utc::now().timestamp_millis(),
        (),
        message,
    )
}

fn response(item: Processed, id: &FrameId) -> Result<Response> {
    if let Correlated::Answer { request, .. } = item.correlation
        && &request == id
        && let Frame::Response(frame) = item.frame
    {
        return Ok(frame.message);
    }
    Err(PromptError::OutcomeUnknown)
}

async fn attach<C: CancelSafeRead<Error = NetworkError>>(
    client: &mut Client<C>,
    session: &SessionId,
    after: Option<StreamPosition>,
    remaining: &mut usize,
) -> Result<(Attachment, MessageAssembler)> {
    if client.handshake().hello.limits.max_frame_bytes > MAX_PEER_FRAME {
        return Err(PromptError::Attach);
    }
    let attach = AttachRequest {
        target: SessionTarget::Existing(session.clone()),
        access: AttachAccess::AcquireController,
        invocation: InvocationId::generate(),
        after: after.clone(),
    };
    let id = client
        .send(request(Request::Attach(attach)))
        .await
        .map_err(|_| PromptError::Attach)?;
    let item = next(client, remaining)
        .await
        .map_err(|_| PromptError::Attach)?
        .ok_or(PromptError::Attach)?;
    let binding = match response(item, &id) {
        Ok(Response::Attached(binding)) => binding,
        Ok(Response::Rejected(error))
            if error.code == ErrorCode::Standard(StandardErrorCode::ReplayUnavailable) =>
        {
            return Err(PromptError::Rejected(error.code));
        }
        _ => return Err(PromptError::Attach),
    };
    if binding.mode != AttachMode::Controller
        || &binding.session != session
        || client.cursor() != after
    {
        return Err(PromptError::Attach);
    }
    let bytes = NonZeroUsize::new(64 * 1024).ok_or(PromptError::Attach)?;
    let identities = NonZeroUsize::new(MAX_MESSAGES_PER_EXECUTION).ok_or(PromptError::Attach)?;
    let previous = after.map(|p| p.sequence);
    let mut history = MessageAssembler::new(&binding, previous, identities, bytes);
    // High water is a catch-up target, never a proof that we processed it.
    while client.cursor().map(|p| p.sequence) != binding.high_water {
        let item = next(client, remaining)
            .await
            .map_err(|_| PromptError::Attach)?
            .ok_or(PromptError::Attach)?;
        let _ = history.apply(&item).map_err(|_| PromptError::Attach)?;
        client
            .confirm_processed(&item)
            .map_err(|_| PromptError::Attach)?;
    }
    if binding.high_water != previous {
        client
            .acknowledge_confirmed(Utc::now().timestamp_millis())
            .await
            .map_err(|_| PromptError::Attach)?;
    }
    // A message opened before submission cannot become its answer. Carry over
    // only the client's confirmed sequence, not any historical fragments.
    drop(history);
    let cursor = client.cursor().map(|p| p.sequence);
    let fresh = MessageAssembler::new(&binding, cursor, identities, bytes);
    Ok((binding, fresh))
}

async fn exchange<C: CancelSafeRead<Error = NetworkError>, Fut: Future<Output = bool> + Send>(
    client: &mut Client<C>,
    session: &SessionId,
    after: Option<StreamPosition>,
    text: &str,
    reopen: impl Future<Output = Option<C>>,
    cancel: impl Future<Output = ()> + Send,
    (apply, mut checkpoint): (
        impl FnOnce(Observed<Message>) -> Fut + Send,
        Option<&mut dyn DialogueCheckpoint>,
    ),
) -> Result<Observed<Message>> {
    let mut remaining = MAX_FRAMES;
    let (binding, assembler) = attach(client, session, after, &mut remaining).await?;
    // Prior replay must not consume the response budget for a new effect.
    remaining = MAX_FRAMES;
    let submit = SubmitRequest {
        attachment: binding.attachment.clone(),
        invocation: InvocationId::generate(),
        message: Message {
            id: MessageId::generate(),
            content: Content::new(vec![ContentPart::Text(text.into())])
                .map_err(|_| PromptError::Input)?,
        },
    };
    if let Some(store) = checkpoint.as_deref_mut()
        && !store.begin()
    {
        return Err(PromptError::Attach);
    }
    let id = client
        .send(request(Request::Submit(submit)))
        .await
        .map_err(|_| PromptError::OutcomeUnknown)?;
    let mut answer = Answer::new(assembler);
    let mut cancellation = cancellation::Cancellation::new(cancel);
    let mut replacement = Some(reopen);
    let mut terminal = None;
    loop {
        let Some(item) = cancellation
            .receive(client, &binding, replacement.is_some(), &mut remaining)
            .await?
        else {
            if !cancellation.accepted() {
                return Err(PromptError::OutcomeUnknown);
            }
            resume(client, &binding, &mut replacement, &mut remaining).await?;
            continue;
        };
        if matches!(item.frame, Frame::Response(_)) {
            if cancellation.accepted() {
                cancellation.receipt(item)?;
                continue;
            }
            match response(item, &id)? {
                Response::Accepted(receipt) => {
                    answer.bind(&receipt.execution)?;
                    cancellation.accept(receipt.execution);
                }
                // On this server even authorization can fail after an effect.
                // Only unambiguous pre-admission refusals are safe to classify.
                Response::Rejected(error)
                    if !answer.observed()
                        && matches!(
                            &error.code,
                            ErrorCode::Standard(
                                StandardErrorCode::CapabilityRequired
                                    | StandardErrorCode::InvalidPrecondition
                                    | StandardErrorCode::ResourceExhausted
                            )
                        ) =>
                {
                    return Err(PromptError::Rejected(error.code));
                }
                _ => return Err(PromptError::OutcomeUnknown),
            }
        } else {
            answer.apply(&item)?;
            if answer.settled() {
                terminal = Some(item);
            } else {
                client
                    .confirm_processed(&item)
                    .map_err(|_| PromptError::OutcomeUnknown)?;
            }
        }
        // A terminal observation may precede the answer. Neither output nor
        // ACK leaves the provisional projection until the identities agree.
        if cancellation.accepted() {
            if let Some(item) = terminal {
                return settle_terminal(client, &binding, &item, answer, apply, checkpoint).await;
            }
            match client
                .acknowledge_confirmed(Utc::now().timestamp_millis())
                .await
            {
                Ok(_) => {}
                Err(SendError::Carrier(error)) if transport_loss(&error) => {
                    resume(client, &binding, &mut replacement, &mut remaining).await?;
                }
                Err(_) => return Err(PromptError::OutcomeUnknown),
            }
        }
    }
}

// The local application must finish before confirmation, and the durable
// receipt must precede a terminal ACK that can release the retained prefix.
async fn settle_terminal<
    C: CancelSafeRead<Error = NetworkError>,
    Fut: Future<Output = bool> + Send,
>(
    client: &mut Client<C>,
    binding: &Attachment,
    item: &Processed,
    answer: Answer,
    apply: impl FnOnce(Observed<Message>) -> Fut + Send,
    checkpoint: Option<&mut dyn DialogueCheckpoint>,
) -> Result<Observed<Message>> {
    let outcome = answer.finish();
    if let Ok(message) = &outcome
        && !apply(message.clone()).await
    {
        return Err(PromptError::OutcomeUnknown);
    }
    client
        .confirm_processed(item)
        .map_err(|_| PromptError::OutcomeUnknown)?;
    if let Some(store) = checkpoint {
        // Never advance durable state through an incomplete projection.
        outcome.as_ref().map_err(Clone::clone)?;
        let cursor = client.cursor().ok_or(PromptError::OutcomeUnknown)?;
        if cursor.stream != binding.stream || !store.save(&cursor) {
            return Err(PromptError::OutcomeUnknown);
        }
    }
    // Never replace the transport to repeat a committed local action.
    let _ = client
        .acknowledge_confirmed(Utc::now().timestamp_millis())
        .await;
    outcome
}

#[cfg(test)]
#[path = "../tests/unit/prompt.rs"]
mod tests;
