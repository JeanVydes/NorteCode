//! Bind the publication receipt to the durable identity before emitting a start.
use super::{HostError, NorteCodeRaepHost, Publication, SessionKey};

impl NorteCodeRaepHost {
    pub(super) async fn register_publication(
        &self,
        session: &str,
        turn: u64,
        publication: &mut Publication,
    ) -> Result<(), HostError> {
        let requested = publication.requested.take();
        let persisted = self
            .runtime
            .service
            .public_turn_id(&SessionKey::new(session), turn);
        if let (Some(actual), Some(supplied)) = (&persisted, &requested)
            && actual != supplied
        {
            return Err(HostError::InvalidFrame(
                "turn identity differs from the durable intent".into(),
            ));
        }
        let client_turn_id = persisted.or(requested).ok_or_else(|| {
            HostError::InvalidFrame("runtime turn has no retained public identity".into())
        })?;
        let mut state = self.state.lock().await;
        publication.current = Some(
            state
                .turns
                .publishing(session, turn, client_turn_id.clone()),
        );
        let cancel = state.turns.started(session, &client_turn_id);

        drop(state);
        if cancel {
            self.runtime
                .service
                .cancel_active_turn(&SessionKey::new(session), turn);
        }
        Ok(())
    }
}
