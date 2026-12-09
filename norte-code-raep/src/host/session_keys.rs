//! One domain of the RAEP host, as `impl NorteCodeRaepHost` blocks.

#[allow(clippy::wildcard_imports)]
#[allow(unused_imports)]
use super::*;

use super::NorteCodeRaepHost;

impl NorteCodeRaepHost {
    /// The session a previous `Idempotency-Key` created, while it is remembered.
    ///
    /// The key is scoped by the principal that sent it: two users that happen to
    /// choose the same word are two requests, not one.
    pub async fn session_for_create_key(&self, principal: &str, key: &str) -> Option<String> {
        self.state
            .lock()
            .await
            .session_create_keys
            .get(&create_key(principal, key))
            .cloned()
    }
    /// Remembers the session created for an `Idempotency-Key`.
    ///
    /// The map keeps the same bound as the command idempotency cache so a
    /// client that sends a fresh key on every create cannot grow it without
    /// limit.
    pub async fn remember_create_key(&self, principal: &str, key: &str, session_id: &str) {
        let key = create_key(principal, key);
        let mut state = self.state.lock().await;
        if let Some(pending) = state.session_create_pending.remove(&key) {
            pending.notify_waiters();
        }
        state
            .session_create_keys
            .insert(key.clone(), session_id.to_owned());
        state.session_create_order.push_back(key);
        while state.session_create_order.len() > self.config.idempotency_capacity {
            if let Some(oldest) = state.session_create_order.pop_front() {
                state.session_create_keys.remove(&oldest);
            }
        }
    }
    /// Admits one session creation for a principal and key.
    ///
    /// The check and the reservation are one step under the lock of the one
    /// map that holds them, so two requests with the same key cannot both
    /// create a session - and two requests with different keys do not wait for
    /// each other, which a host-wide lock made them do.
    pub(crate) async fn admit_create(&self, principal: &str, key: &str) -> CreateAdmission {
        let key = create_key(principal, key);
        let mut state = self.state.lock().await;
        if let Some(session) = state.session_create_keys.get(&key) {
            return CreateAdmission::Known(session.clone());
        }
        if let Some(pending) = state.session_create_pending.get(&key) {
            return CreateAdmission::InFlight(Arc::clone(pending));
        }
        let pending = Arc::new(tokio::sync::Notify::new());
        state
            .session_create_pending
            .insert(key.clone(), Arc::clone(&pending));
        state.session_create_order.push_back(key);
        CreateAdmission::Admitted
    }
    /// Releases a running request's key, waking whoever waits for it.
    pub(crate) async fn release_idempotency(&self, key: &(String, raep_types::FrameId)) {
        let pending = self.state.lock().await.idempotency_pending.remove(key);
        if let Some(pending) = pending {
            pending.notify_waiters();
        }
    }

    /// Releases a key whose creation failed, so a retry may try again.
    pub(crate) async fn release_create(&self, principal: &str, key: &str) {
        let key = create_key(principal, key);
        let pending = self.state.lock().await.session_create_pending.remove(&key);
        if let Some(pending) = pending {
            pending.notify_waiters();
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

/// The key one principal's idempotency word names.
///
/// The separator is not one a principal or key can contain in a way that
/// would collide: the principal comes from configuration, the key from the
/// client, and joining them with a byte neither may hold keeps
/// `("a", "b:c")` and `("a:b", "c")` apart.
fn create_key(principal: &str, key: &str) -> String {
    format!("{principal}\u{1f}{key}")
}

/// What admitting a session creation decided.
#[derive(Clone, Debug)]
pub(crate) enum CreateAdmission {
    /// The key is new: this request creates the session.
    Admitted,
    /// A session was already created for this principal and key.
    Known(String),
    /// Another request with the same principal and key is creating one now:
    /// waiting on the notification and asking again is how a duplicate joins it.
    InFlight(Arc<tokio::sync::Notify>),
}
