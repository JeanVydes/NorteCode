//! The position belongs to one immutable endpoint, carrier choice and session.
use super::{
    Binding, CancelSafeRead, Client, Message, NetworkError, Observed, PromptError, Result,
    SessionId, StreamPosition, TEXT_BYTES, WINDOW, exchange,
};
use raep_net::Endpoint;
use raep_types_v2::{ClientId, Negotiate};

pub(super) enum Progress {
    Start,
    Confirmed(StreamPosition),
    Closed,
}

/// Sequential text prompts to the same existing session. Keeps only the
/// application's confirmed stream position across successful submissions.
/// No controller takeover, persistence or resubmission.
pub struct ExistingTextSession {
    endpoint: Endpoint,
    binding: Binding,
    session: SessionId,
    progress: Progress,
}

impl ExistingTextSession {
    /// Begin at the stream origin. A missing prefix is not silently skipped.
    #[must_use]
    pub fn new(endpoint: Endpoint, binding: Binding, session: SessionId) -> Self {
        Self {
            endpoint,
            binding,
            session,
            progress: Progress::Start,
        }
    }

    /// Apply the answer before confirming its terminal, as in
    /// [`super::existing_text_at_with_application`]. Reacquire control at
    /// the last confirmed position on the next call.
    ///
    /// # Errors
    /// Invalid text does not begin an exchange. Any other error or dropping
    /// an in-progress exchange closes this handle; reconcile before continuing.
    pub async fn send_with_application<Fut: Future<Output = bool> + Send>(
        &mut self,
        text: &str,
        apply: impl FnOnce(Observed<Message>) -> Fut + Send,
    ) -> std::result::Result<Observed<Message>, PromptError> {
        Box::pin(run(
            self.binding.open(&self.endpoint),
            self.binding.open(&self.endpoint),
            &self.session,
            &mut self.progress,
            text,
            apply,
        ))
        .await
    }
}

pub(super) async fn run<
    C: CancelSafeRead<Error = NetworkError>,
    Fut: Future<Output = bool> + Send,
>(
    open: impl Future<Output = Option<C>>,
    reopen: impl Future<Output = Option<C>>,
    session: &SessionId,
    progress: &mut Progress,
    text: &str,
    apply: impl FnOnce(Observed<Message>) -> Fut + Send,
) -> Result<Observed<Message>> {
    if text.len() > TEXT_BYTES || text.trim().is_empty() {
        return Err(PromptError::Input);
    }
    // Close before the first await. Dropping a pending send is not proof
    // that it did not reach the host, even if the callback never ran.
    let after = match std::mem::replace(progress, Progress::Closed) {
        Progress::Start => None,
        Progress::Confirmed(cursor) => Some(cursor),
        Progress::Closed => return Err(PromptError::OutcomeUnknown),
    };
    let carrier = open.await.ok_or(PromptError::Attach)?;
    let offer = Negotiate {
        client: ClientId::generate(),
        capabilities: vec![],
    };
    let mut client = Client::connect(carrier, offer, WINDOW)
        .await
        .map_err(|_| PromptError::Attach)?;
    let outcome = exchange(&mut client, session, after, text, reopen, apply).await;
    let confirmed = client.cursor();
    // An I/O error while closing cannot undo an observed settlement.
    let _ = client.shutdown().await;
    let message = outcome?;
    *progress = Progress::Confirmed(confirmed.ok_or(PromptError::OutcomeUnknown)?);
    Ok(message)
}
