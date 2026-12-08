//! One domain of the RAEP host, as `impl NorteCodeRaepHost` blocks.

#[allow(clippy::wildcard_imports)]
#[allow(unused_imports)]
use super::*;

use super::NorteCodeRaepHost;

impl NorteCodeRaepHost {
    /// The session a previous `Idempotency-Key` created, while it is remembered.
    pub async fn session_for_create_key(&self, key: &str) -> Option<String> {
        self.state
            .lock()
            .await
            .session_create_keys
            .get(key)
            .cloned()
    }
    /// Remembers the session created for an `Idempotency-Key`.
    ///
    /// The map keeps the same bound as the command idempotency cache so a
    /// client that sends a fresh key on every create cannot grow it without
    /// limit.
    pub async fn remember_create_key(&self, key: &str, session_id: &str) {
        let mut state = self.state.lock().await;
        state
            .session_create_keys
            .insert(key.to_owned(), session_id.to_owned());
        state.session_create_order.push_back(key.to_owned());
        while state.session_create_order.len() > self.config.idempotency_capacity {
            if let Some(oldest) = state.session_create_order.pop_front() {
                state.session_create_keys.remove(&oldest);
            }
        }
    }
    pub(crate) async fn restore_session_owners(
        &self,
        owners: std::collections::HashMap<String, String>,
    ) {
        self.state.lock().await.session_owners = owners;
    }
    pub(crate) async fn claim_session(
        &self,
        session_id: &str,
        principal: &str,
    ) -> Result<(), HostError> {
        let mut state = self.state.lock().await;
        match state.session_owners.get(session_id) {
            Some(owner) if owner != principal => Err(HostError::InvalidFrame(
                "session belongs to another principal".to_owned(),
            )),
            Some(_) => Ok(()),
            None => {
                if let Some(index) = &self.upload_index {
                    index.claim_session(session_id, principal).await?;
                }
                state
                    .session_owners
                    .insert(session_id.to_owned(), principal.to_owned());
                Ok(())
            }
        }
    }
}
