//! The position belongs to one immutable endpoint, carrier choice and session.
use super::{
    Binding, CancelSafeRead, Client, Message, NetworkError, Observed, PromptError, Result,
    SessionId, StreamPosition, TEXT_BYTES, WINDOW, exchange,
};
use raep_net::Endpoint;
use raep_types_v2::{ClientId, Negotiate};

/// Durable local journal for an exclusively locked host, credential and session.
/// A pending marker prevents another process from resubmitting after uncertainty.
pub trait DialogueCheckpoint: Send {
    /// Write the pending marker durably before submitting. False aborts the turn.
    fn begin(&mut self) -> bool;
    /// Atomically replace pending with the fully applied terminal, before its ACK.
    fn save(&mut self, position: &StreamPosition) -> bool;
}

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

    /// Restore only the terminal position durably saved for this same endpoint,
    /// credential and session. Never pass a high-water mark or a partial message.
    /// A missing receipt starts at the origin and cannot bypass a replay gap.
    #[must_use]
    pub fn restore(
        endpoint: Endpoint,
        binding: Binding,
        session: SessionId,
        position: Option<StreamPosition>,
    ) -> Self {
        let mut dialogue = Self::new(endpoint, binding, session);
        if let Some(position) = position {
            dialogue.progress = Progress::Confirmed(position);
        }
        dialogue
    }

    /// Query a discovered read-only contract without moving this dialogue's cursor.
    ///
    /// # Errors
    /// Rejects unsupported contracts, invalid bindings and unavailable replay.
    pub async fn read_operation<T: serde::de::DeserializeOwned>(
        &self,
        operation: &raep_types_v2::OperationContractId,
        input: &impl serde::Serialize,
    ) -> Result<T> {
        super::session::read_at(
            &self.endpoint,
            self.binding,
            &self.session,
            self.observer_cursor()?,
            (operation.name.as_str(), operation.version.as_str()),
            input,
        )
        .await
    }

    /// Apply an answer and commit a terminal receipt before its ACK. A failed or
    /// interrupted exchange may leave a pending marker requiring reconciliation.
    ///
    /// # Errors
    /// Like [`Self::send_with_application`]; a failed local commit never retries.
    pub async fn send_checkpointed<Fut: Future<Output = bool> + Send>(
        &mut self,
        text: &str,
        checkpoint: &mut dyn DialogueCheckpoint,
        apply: impl FnOnce(Observed<Message>) -> Fut + Send,
    ) -> Result<Observed<Message>> {
        Box::pin(run_guarded(
            self.binding.open(&self.endpoint),
            self.binding.open(&self.endpoint),
            &self.session,
            (&mut self.progress, Some(checkpoint)),
            text,
            apply,
            std::future::pending(),
        ))
        .await
    }

    /// Read authorized metadata without acquiring control or advancing ACK.
    ///
    /// # Errors
    /// A closed dialogue, missing prefix, or mismatched session requires
    /// reconciliation. A missing provider is not inferred from agent settings.
    pub async fn session_info(&self) -> Result<norte_code_wire::SessionInfo> {
        let after = self.observer_cursor()?;
        super::session::info_at(&self.endpoint, self.binding, &self.session, after).await
    }

    /// Read one page after this dialogue's last confirmed event. The opaque
    /// page cursor is independent of stream progress. No replay is acknowledged.
    ///
    /// # Errors
    /// A closed dialogue or lost prefix requires reconciliation, not a fresh
    /// attachment from origin or a successful empty page.
    pub async fn history_page(
        &self,
        page: norte_code_wire::HistoryPageRequest,
    ) -> Result<norte_code_wire::HistoryPage> {
        let after = self.observer_cursor()?;
        super::session::history_at(&self.endpoint, self.binding, &self.session, page, after).await
    }

    /// Read a bounded snapshot of live job statuses, not output or control.
    /// `has_more` indicates truncation, not an available continuation cursor.
    ///
    /// # Errors
    /// Requires an open dialogue, retained prefix, a limit of 1..=100 and
    /// the exact session-scoped read-only contract.
    pub async fn jobs(
        &self,
        request: norte_code_wire::SessionJobsRequest,
    ) -> Result<norte_code_wire::SessionJobs> {
        let after = self.observer_cursor()?;
        super::session::jobs_at(&self.endpoint, self.binding, &self.session, request, after).await
    }

    /// Read a single usage snapshot for this session. Missing costs remain
    /// unknown; a subtotal may exclude requests without a reported price.
    ///
    /// # Errors
    /// Requires an open dialogue, retained prefix and an authorized session
    /// usage contract. An absent operation is not an empty snapshot.
    pub async fn usage(&self) -> Result<norte_code_wire::usage::UsageTotal> {
        let after = self.observer_cursor()?;
        super::session::usage_at(&self.endpoint, self.binding, &self.session, after).await
    }

    fn observer_cursor(&self) -> Result<Option<StreamPosition>> {
        Ok(match &self.progress {
            Progress::Start => None,
            Progress::Confirmed(cursor) => Some(cursor.clone()),
            Progress::Closed => return Err(PromptError::OutcomeUnknown),
        })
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
        self.send_cancellable_with_application(text, apply, std::future::pending())
            .await
    }

    /// Request cancellation once on a signalled, accepted execution. A
    /// replacement observer never gains controller authority. Only settlement
    /// determines the result, even if the host acknowledged cancellation.
    ///
    /// # Errors
    /// Same as [`Self::send_with_application`]. A refused or ambiguous
    /// cancellation does not imply that the execution stopped.
    pub async fn send_cancellable_with_application<Fut: Future<Output = bool> + Send>(
        &mut self,
        text: &str,
        apply: impl FnOnce(Observed<Message>) -> Fut + Send,
        cancel: impl Future<Output = ()> + Send,
    ) -> std::result::Result<Observed<Message>, PromptError> {
        Box::pin(run_cancellable(
            self.binding.open(&self.endpoint),
            self.binding.open(&self.endpoint),
            &self.session,
            &mut self.progress,
            text,
            apply,
            cancel,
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
    run_cancellable(
        open,
        reopen,
        session,
        progress,
        text,
        apply,
        std::future::pending(),
    )
    .await
}

pub(super) async fn run_cancellable<
    C: CancelSafeRead<Error = NetworkError>,
    Fut: Future<Output = bool> + Send,
>(
    open: impl Future<Output = Option<C>>,
    reopen: impl Future<Output = Option<C>>,
    session: &SessionId,
    progress: &mut Progress,
    text: &str,
    apply: impl FnOnce(Observed<Message>) -> Fut + Send,
    cancel: impl Future<Output = ()> + Send,
) -> Result<Observed<Message>> {
    run_guarded(open, reopen, session, (progress, None), text, apply, cancel).await
}

async fn run_guarded<C: CancelSafeRead<Error = NetworkError>, Fut: Future<Output = bool> + Send>(
    open: impl Future<Output = Option<C>>,
    reopen: impl Future<Output = Option<C>>,
    session: &SessionId,
    (progress, checkpoint): (&mut Progress, Option<&mut dyn DialogueCheckpoint>),
    text: &str,
    apply: impl FnOnce(Observed<Message>) -> Fut + Send,
    cancel: impl Future<Output = ()> + Send,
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
    let outcome = exchange(
        &mut client,
        session,
        after,
        text,
        reopen,
        cancel,
        (apply, checkpoint),
    )
    .await;
    let confirmed = client.cursor();
    // An I/O error while closing cannot undo an observed settlement.
    let _ = client.shutdown().await;
    let message = outcome?;
    *progress = Progress::Confirmed(confirmed.ok_or(PromptError::OutcomeUnknown)?);
    Ok(message)
}
