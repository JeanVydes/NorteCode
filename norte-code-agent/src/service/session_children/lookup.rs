//! Correlate user-facing keys and engine records without changing the session.
use crate::provider::ModelSpec as ProviderModelSpec;
use crate::service::{Service, ServiceError};
use norte_code_wire::{Phase as ProtocolPhase, SessionKey};

impl Service {
    /// The record of a session, with the model and the phase it is in.
    pub(in crate::service) fn require_record(
        &self,
        key: &SessionKey,
    ) -> Result<(norte::SessionId, Option<ProviderModelSpec>, ProtocolPhase), ServiceError> {
        self.sessions
            .read(key, |record| {
                (record.id(), record.durable.spec.clone(), record.phase())
            })
            .ok_or_else(|| self.sessions.lookup_error(key))
    }

    /// Finds the logical session that currently owns an engine session id.
    ///
    /// Norte Code's session key survives compaction, so plugins that retain an
    /// engine id must resolve it at delivery time instead of assuming that the
    /// engine id is the public session key.
    #[must_use]
    pub fn session_key_for_engine_id(&self, id: norte::SessionId) -> Option<SessionKey> {
        self.sessions.key_for(id)
    }

    /// The session a client named, which may be a prefix of its id.
    ///
    /// The footer names a session by the first eight characters of its id, and
    /// that is not enough to ask for it back: `resume 801605a1` answered
    /// "session `801605a1` is not known" while the footer on screen showed
    /// exactly those eight. A name that matches one session resolves to it; one
    /// that matches several is an error naming them, because silently taking
    /// the first would continue the wrong conversation; and one that matches
    /// none stays unknown, so the message people already know is unchanged.
    pub(in crate::service) fn resolve_key(
        &self,
        key: &SessionKey,
    ) -> Result<SessionKey, ServiceError> {
        self.sessions.resolve(key)
    }
}
