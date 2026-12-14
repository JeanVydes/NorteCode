//! A single RAEP 2 text submission on an existing, exclusively controlled session.
//! The upstream client owns correlation, ordered delivery, confirmation and ACKs.
//! This operation does not create sessions, replace controllers, reconnect or retry.
mod output;

use chrono::Utc;
use output::Answer;
use raep_client::{Carrier, Client, Correlated, Delivery, MessageAssembler, Processed};
use raep_net::NetworkCarrier;
use raep_types_v2::{
    AttachAccess, AttachMode, AttachRequest, Attachment, ClientId, Content, ContentPart, Control,
    Envelope, ErrorCode, Frame, FrameId, InvocationId, Message, MessageId, Negotiate, Observed,
    Request, Response, SessionId, SessionTarget, StandardErrorCode, SubmitRequest,
};
use std::num::NonZeroUsize;

const TEXT_BYTES: usize = 8 * 1024;
const MAX_PEER_FRAME: u64 = 1024 * 1024;
const WINDOW: usize = 8;
const MAX_FRAMES: usize = 512;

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
    run(carrier, session, text).await
}

async fn run<C: Carrier>(carrier: C, session: &SessionId, text: &str) -> Result<Observed<Message>> {
    if text.len() > TEXT_BYTES || text.trim().is_empty() {
        return Err(PromptError::Input);
    }
    let offer = Negotiate {
        client: ClientId::generate(),
        capabilities: vec![],
    };
    let mut client = Client::connect(carrier, offer, WINDOW)
        .await
        .map_err(|_| PromptError::Attach)?;
    let outcome = exchange(&mut client, session, text).await;
    // An I/O error while closing cannot undo an observed settlement.
    let _ = client.shutdown().await;
    outcome
}

fn request(message: Request) -> Envelope<Request> {
    Envelope::new(
        FrameId::generate(),
        Utc::now().timestamp_millis(),
        (),
        message,
    )
}

// Bound even an uninterrupted stream of heartbeats and duplicates. The carrier
// owns the per-frame deadline, and the client validates stream and generation.
async fn next<C: Carrier>(client: &mut Client<C>, remaining: &mut usize) -> Result<Processed> {
    loop {
        *remaining = remaining
            .checked_sub(1)
            .ok_or(PromptError::OutcomeUnknown)?;
        let item = client
            .receive()
            .await
            .map_err(|_| PromptError::OutcomeUnknown)?
            .ok_or(PromptError::OutcomeUnknown)?;
        match (&item.frame, &item.delivery) {
            (Frame::Control(frame), Delivery::Unsequenced)
                if matches!(frame.message, Control::Heartbeat(_)) => {}
            (Frame::Event(_), Delivery::Duplicate { .. }) => {}
            (Frame::Event(_), Delivery::Deliver { .. })
            | (Frame::Response(_), Delivery::Unsequenced) => return Ok(item),
            _ => return Err(PromptError::OutcomeUnknown),
        }
    }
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

async fn attach<C: Carrier>(
    client: &mut Client<C>,
    session: &SessionId,
    remaining: &mut usize,
) -> Result<(Attachment, MessageAssembler)> {
    if client.handshake().hello.limits.max_frame_bytes > MAX_PEER_FRAME {
        return Err(PromptError::Attach);
    }
    let attach = AttachRequest {
        target: SessionTarget::Existing(session.clone()),
        access: AttachAccess::AcquireController,
        invocation: InvocationId::generate(),
        after: None,
    };
    let id = client
        .send(request(Request::Attach(attach)))
        .await
        .map_err(|_| PromptError::Attach)?;
    let Response::Attached(binding) = response(next(client, remaining).await?, &id)? else {
        return Err(PromptError::Attach);
    };
    if binding.mode != AttachMode::Controller || &binding.session != session {
        return Err(PromptError::Attach);
    }
    let bytes = NonZeroUsize::new(64 * 1024).ok_or(PromptError::Attach)?;
    let mut history = MessageAssembler::new(&binding, None, NonZeroUsize::MIN, bytes);
    // High water is a catch-up target, never a proof that we processed it.
    while client.cursor().map(|p| p.sequence) != binding.high_water {
        let item = next(client, remaining).await?;
        let _ = history.apply(&item).map_err(|_| PromptError::Attach)?;
        client
            .confirm_processed(&item)
            .map_err(|_| PromptError::Attach)?;
    }
    if binding.high_water.is_some() {
        client
            .acknowledge_confirmed(Utc::now().timestamp_millis())
            .await
            .map_err(|_| PromptError::Attach)?;
    }
    // A message opened before submission cannot become its answer. Carry over
    // only the client's confirmed sequence, not any historical fragments.
    drop(history);
    let cursor = client.cursor().map(|p| p.sequence);
    let fresh = MessageAssembler::new(&binding, cursor, NonZeroUsize::MIN, bytes);
    Ok((binding, fresh))
}

async fn exchange<C: Carrier>(
    client: &mut Client<C>,
    session: &SessionId,
    text: &str,
) -> Result<Observed<Message>> {
    let mut remaining = MAX_FRAMES;
    let (binding, assembler) = attach(client, session, &mut remaining)
        .await
        .map_err(|_| PromptError::Attach)?;
    // Prior replay must not consume the response budget for a new effect.
    remaining = MAX_FRAMES;
    let submit = SubmitRequest {
        attachment: binding.attachment,
        invocation: InvocationId::generate(),
        message: Message {
            id: MessageId::generate(),
            content: Content::new(vec![ContentPart::Text(text.into())])
                .map_err(|_| PromptError::Input)?,
        },
    };
    let id = client
        .send(request(Request::Submit(submit)))
        .await
        .map_err(|_| PromptError::OutcomeUnknown)?;
    let mut answer = Answer::new(assembler);
    let mut accepted = false;
    loop {
        let item = next(client, &mut remaining).await?;
        if matches!(item.frame, Frame::Response(_)) {
            match response(item, &id)? {
                Response::Accepted(receipt) => {
                    answer.bind(&receipt.execution)?;
                    accepted = true;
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
            client
                .confirm_processed(&item)
                .map_err(|_| PromptError::OutcomeUnknown)?;
        }
        // A terminal observation may precede the answer. Neither output nor
        // ACK leaves the provisional projection until the identities agree.
        if accepted {
            let ack = client
                .acknowledge_confirmed(Utc::now().timestamp_millis())
                .await;
            if answer.settled() {
                return answer.finish();
            }
            ack.map_err(|_| PromptError::OutcomeUnknown)?;
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/prompt.rs"]
mod tests;
