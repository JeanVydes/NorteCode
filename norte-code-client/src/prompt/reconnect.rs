//! A transport replacement is a fresh observer, never another submission.
use super::{
    AttachAccess, AttachMode, AttachRequest, Attachment, CancelSafeRead, Client, Frame,
    InvocationId, MAX_PEER_FRAME, Message, NetworkCarrier, NetworkError, Observed, Processed,
    Progress, PromptError, Response, Result, SessionId, SessionTarget, Utc, response, run,
};
use raep_client::{Delivery, NextError};
use raep_net::Endpoint;
use raep_types_v2::Control;

/// Explicit network binding for both connections. No automatic fallback.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Binding {
    /// RAEP WebSocket with its negotiated subprotocol.
    WebSocket,
    /// RAEP HTTP commands and a single SSE reader.
    HttpSse,
}

impl Binding {
    pub(super) async fn open(self, endpoint: &Endpoint) -> Option<NetworkCarrier> {
        match self {
            Self::WebSocket => endpoint.websocket().await,
            Self::HttpSse => endpoint.http_sse().await,
        }
        .ok()
    }
}

/// Submit once as in [`super::existing_text`]. After correlated acceptance,
/// transport loss permits one observer attachment at the confirmed position.
/// The caller must keep the authenticated host and principal stable throughout.
/// Both connections use the same immutable endpoint, credential and binding.
///
/// # Errors
/// Reports [`PromptError`] as for the single-carrier operation. A failure to
/// reattach or verify the suffix is [`PromptError::OutcomeUnknown`], not a retry.
pub async fn existing_text_at(
    endpoint: &Endpoint,
    binding: Binding,
    session: &SessionId,
    text: &str,
) -> std::result::Result<Observed<Message>, PromptError> {
    existing_text_at_with_application(endpoint, binding, session, text, |_| {
        std::future::ready(true)
    })
    .await
}

/// Apply one complete, successfully settled answer before confirming its terminal
/// delivery. The callback runs once at most, only after correlated acceptance.
/// Earlier message fragments are consumed privately by the shared assembler.
/// Returning true means the application has stored the answer, not that it was
/// painted. Subsequent ACK or shutdown failures do not invalidate that result.
///
/// # Errors
/// As for [`existing_text_at`]. A false callback result leaves the terminal
/// unconfirmed and returns [`PromptError::OutcomeUnknown`] without reattaching.
/// Dropping the future does not cancel the execution or undo application.
pub async fn existing_text_at_with_application<Fut: Future<Output = bool> + Send>(
    endpoint: &Endpoint,
    binding: Binding,
    session: &SessionId,
    text: &str,
    apply: impl FnOnce(Observed<Message>) -> Fut + Send,
) -> std::result::Result<Observed<Message>, PromptError> {
    // Opening is lazy: the replacement future is polled only after eligible I/O loss.
    Box::pin(run(
        binding.open(endpoint),
        binding.open(endpoint),
        session,
        &mut Progress::Start,
        text,
        apply,
    ))
    .await
}

pub(super) fn transport_loss(error: &NetworkError) -> bool {
    matches!(
        error,
        NetworkError::Network | NetworkError::Deadline | NetworkError::Interrupted
    )
}

// None indicates loss of the carrier only. A gap, interruption notice,
// authority error or invalid delivery must not trigger a new connection.
// Bound even an uninterrupted stream of heartbeats and duplicates. The carrier
// owns the per-frame deadline, and the client validates stream and generation.
pub(super) async fn next<C: CancelSafeRead<Error = NetworkError>>(
    client: &mut Client<C>,
    remaining: &mut usize,
) -> Result<Option<Processed>> {
    loop {
        *remaining = remaining
            .checked_sub(1)
            .ok_or(PromptError::OutcomeUnknown)?;
        let item = match client.receive_selectable().await {
            Ok(Some(item)) => item,
            Ok(None) => return Ok(None),
            Err(NextError::Carrier(error)) if transport_loss(&error) => return Ok(None),
            Err(_) => return Err(PromptError::OutcomeUnknown),
        };
        match (&item.frame, &item.delivery) {
            (Frame::Control(frame), Delivery::Unsequenced)
                if matches!(frame.message, Control::Heartbeat(_)) => {}
            (Frame::Event(_), Delivery::Duplicate { .. }) => {}
            (Frame::Event(_), Delivery::Deliver { .. })
            // The upstream client validates an Attach gap and marks the
            // delivery expired. Let the caller verify request correlation.
            | (Frame::Response(_), Delivery::Unsequenced | Delivery::ReplayExpired { .. }) => return Ok(Some(item)),
            _ => return Err(PromptError::OutcomeUnknown),
        }
    }
}

// Preserve the existing application projection and its consumed frame budget.
// The client, not this routine, sets after and discards pending deliveries.
pub(super) async fn resume<C: CancelSafeRead<Error = NetworkError>>(
    client: &mut Client<C>,
    original: &Attachment,
    replacement: &mut Option<impl Future<Output = Option<C>>>,
    remaining: &mut usize,
) -> Result<()> {
    if *remaining == 0 {
        return Err(PromptError::OutcomeUnknown);
    }
    let open = replacement.take().ok_or(PromptError::OutcomeUnknown)?;
    let carrier = open.await.ok_or(PromptError::OutcomeUnknown)?;
    let connection = client.handshake().welcome.connection.clone();
    let confirmed = client.cursor();
    let observe = AttachRequest {
        target: SessionTarget::Existing(original.session.clone()),
        access: AttachAccess::Observe,
        invocation: InvocationId::generate(),
        after: None,
    };
    let id = client
        .reconnect(carrier, observe, Utc::now().timestamp_millis())
        .await
        .map_err(|_| PromptError::OutcomeUnknown)?;
    if client.handshake().welcome.connection == connection
        || client.handshake().hello.limits.max_frame_bytes > MAX_PEER_FRAME
    {
        return Err(PromptError::OutcomeUnknown);
    }
    let item = next(client, remaining)
        .await?
        .ok_or(PromptError::OutcomeUnknown)?;
    let Response::Attached(attached) = response(item, &id)? else {
        return Err(PromptError::OutcomeUnknown);
    };
    // Even if acceptance arrived before the first event, a missing cursor
    // does not authorize following a replacement stream from its origin.
    if attached.session != original.session
        || attached.stream != original.stream
        || attached.mode != AttachMode::Observer
        || attached.attachment == original.attachment
        || client.cursor() != confirmed
    {
        return Err(PromptError::OutcomeUnknown);
    }
    Ok(())
}
