//! Report ingestion is a fact of the committing turn, not of job completion.
use super::{JobRegistry, SessionId};
impl JobRegistry {
    pub(in crate::service) fn record_applied(
        &self,
        session: SessionId,
        messages: &[norte_code_core::steered::Steered],
        turn: u64,
    ) {
        for msg in messages {
            if let Some(norte_code_wire::MessageOrigin::Job { job_id }) = &msg.origin {
                self.received_by(session, job_id, turn);
            }
        }
    }
    fn received_by(&self, session: SessionId, job: &str, turn: u64) {
        if let Some(item) = self
            .jobs()
            .get_mut(job)
            .filter(|job| job.summary.session == session)
        {
            item.receiving_turn.get_or_insert(turn);
        }
    }
    pub(in crate::service) fn receiving_turn(&self, session: SessionId, job: &str) -> Option<u64> {
        self.jobs()
            .get(job)
            .filter(|job| job.summary.session == session)?
            .receiving_turn
    }
}
