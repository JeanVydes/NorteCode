//! Rebuild the local runner after an eager or threshold compaction.
use super::{Arc, Harness, Service, ServiceError, SessionId, SessionKey, TurnOutput};
use crate::service::Stats;

impl Service {
    /// Runs a compaction and rebuilds the engine on the new session.
    ///
    /// The eight parameters are the turn's state; grouping them would be a
    /// bigger change than this extraction.
    ///
    /// The mid-turn abort and the post-turn threshold both compact; the
    /// differences (whether events are emitted to `tx`, whether the engine
    /// is rebuilt) used to be copied at each site. This is the one place
    /// that compacts, reloads the stats the compaction replaced, rebuilds
    /// the engine and reports the new session id.
    ///
    /// Returns `None` when the compaction failed or left the session
    /// unchanged: the caller finishes the turn in that case.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn compact_and_rebuild(
        self: &Arc<Self>,
        reasoning: Option<norte_code_wire::Reasoning>,
        engine: &mut Harness,
        request_id: u64,
        key: &SessionKey,
        current_nid: SessionId,
        stats: &mut Stats,
        tx: Option<&TurnOutput>,
    ) -> Result<Option<SessionId>, ServiceError> {
        let events = self
            .perform_compaction(
                request_id,
                key,
                norte_code_wire::CompactionReason::Threshold,
                tx.and_then(TurnOutput::direct),
            )
            .await
            .map_err(|error| ServiceError::Compaction(format!("compaction failed: {error}")))?;
        if let Some(tx) = tx {
            for event in events {
                if !tx.send(event).await {
                    return Ok(None);
                }
            }
        }
        let (new_nid, _, _) = self.require_record(key)?;
        if new_nid == current_nid {
            return Ok(None);
        }
        self.sessions.read(key, |record| {
            let usage = record.durable.accounting;
            (stats.billed, stats.requests, stats.cost, stats.unpriced) =
                (usage.billed, usage.requests, usage.cost, usage.unpriced);
            (stats.input_tokens, stats.output_tokens) = (usage.input_tokens, usage.output_tokens);
            (stats.cache_read_tokens, stats.cache_write_tokens) =
                (usage.cache_read_tokens, usage.cache_write_tokens);
        });
        *engine = self.live_engine(key, None, reasoning, None)?;
        Ok(Some(new_nid))
    }
}
