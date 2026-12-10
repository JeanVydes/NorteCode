//! Preparing the next inference without holding a configuration or history lock.
use super::{ConsultationPoint, EngineEvent, Harness, Message, NodeId, Result, Session, mpsc};
impl Harness {
    /// Consults the host without racing consumed injections against cancellation.
    pub(super) async fn prepare_request(
        &self,
        session: &mut Session,
        sender: &mpsc::Sender<EngineEvent>,
    ) -> Result<Option<(NodeId, Vec<Message>)>> {
        let before = session.head;
        let history = if self.interceptors.is_empty() {
            None
        } else {
            Some(self.store.history(before).await?)
        };
        if self
            .consult(
                session,
                sender,
                history.as_deref(),
                ConsultationPoint::PreflightRequest,
            )
            .await?
            .is_some()
        {
            return Ok(None);
        }
        let Some(head) = session.head else {
            return Ok(None);
        };
        let history = match history {
            Some(previous) if session.head == before => previous,
            _ => self.store.history(Some(head)).await?,
        };
        Ok(Some((head, history)))
    }
}
