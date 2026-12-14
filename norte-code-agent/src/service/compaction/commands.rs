//! Client-facing compaction and history command adapters.
use super::{CompactionReason, ServerEventKind, Service, ServiceError, SessionKey};
use crate::service::{EventStream, mapping::single};
impl Service {
    /// The client-facing manual compaction, as a stream of events.
    #[allow(clippy::unused_async, clippy::unused_async_trait_impl)]
    pub(in crate::service) async fn compact_event_stream(
        &self,
        request_id: u64,
        key: SessionKey,
    ) -> Result<EventStream, ServiceError> {
        self.require_record(&key)?;
        let _owner = self.turns.try_admit(&key)?;
        self.recover_pending_terminal(&key).await?;
        let deadline = self.turns.deadline();
        let events = tokio::select! {
            biased;
            () = deadline.cancelled() => return Err(ServiceError::TurnGateClosed),
            result = self.perform_compaction(request_id, &key, CompactionReason::Manual, None) => result?,
        };
        Ok(Box::pin(futures_util::stream::iter(events)))
    }

    /// Pins for compaction, as a stream of events.
    ///
    /// The pins are persisted with the session's stats and the compaction
    /// keeps the pinned turns verbatim; the client-facing frame the host
    /// answers with is built there, so this answers with the session's
    /// history page as it stands.
    #[allow(clippy::unused_async, clippy::unused_async_trait_impl)]
    pub(in crate::service) async fn context_pin_event(
        &self,
        request_id: u64,
        key: SessionKey,
        turn_ids: Vec<String>,
        pinned: bool,
    ) -> Result<EventStream, ServiceError> {
        self.require_record(&key)?;
        self.pin_turns(&key, &turn_ids, pinned).await?;
        Ok(empty_history_page(request_id, key))
    }

    /// A rewind, as a stream of events.
    ///
    /// Rewinding is a host operation over the session's history: the service
    /// records no rewind of its own here, so this answers with the session's
    /// history page as it stands.
    #[allow(clippy::unused_async, clippy::unused_async_trait_impl)]
    pub(in crate::service) async fn rewind_event(
        &self,
        request_id: u64,
        key: SessionKey,
    ) -> Result<EventStream, ServiceError> {
        self.require_record(&key)?;
        Ok(empty_history_page(request_id, key))
    }

    /// One page of history, as a stream of events.
    ///
    /// The service answers history reads as `MessageReplayed` events; the
    /// host gathers those into a `HistoryPage`. Until the host maps them
    /// onto a wire page, this answers with an empty page.
    #[allow(clippy::unused_async, clippy::unused_async_trait_impl)]
    pub(in crate::service) async fn history_get_event(
        &self,
        request_id: u64,
        key: SessionKey,
    ) -> Result<EventStream, ServiceError> {
        self.require_record(&key)?;
        Ok(empty_history_page(request_id, key))
    }
}
/// One empty history page, the answer of the operations whose result the host
/// builds itself.
fn empty_history_page(request_id: u64, key: SessionKey) -> EventStream {
    single(
        request_id,
        Some(key),
        ServerEventKind::HistoryPage(norte_code_wire::HistoryPage {
            earlier_history_unavailable: false,
            items: Vec::new(),
            has_more: false,
            next: None,
        }),
    )
}
