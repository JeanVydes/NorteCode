//! One authorized logical key, not a listing, alias lookup or store repair.
use super::{Arc, ModelSpec, Service, ServiceError, SessionInfo, SessionKey, SessionRecord};

impl Service {
    /// Project a single session under the current profile. The host must authorize
    /// observation separately. An absent reasoning override means inheritance.
    ///
    /// # Errors
    /// Fails for unknown sessions, invalid routes, missing profiles and concurrent
    /// changes to the selected session or configuration during resolution.
    pub fn session_info(&self, key: &SessionKey) -> Result<SessionInfo, ServiceError> {
        let state = self.configuration.active();
        let route = |record: &SessionRecord| {
            let stored = &record.durable;
            (
                record.id(),
                stored.agent_profile.clone(),
                stored.binding_content,
                stored.model_selection,
                stored
                    .spec
                    .as_ref()
                    .map(|s| (s.provider.clone(), s.model.clone())),
            )
        };
        let before = self
            .sessions
            .read(key, route)
            .ok_or_else(|| self.sessions.lookup_error(key))?;
        // Resolution may consult the catalogue. Do not hold the registry lock or
        // turn an invalid selection into an apparently unconfigured session.
        let spec = self.effective_spec_at(key, &state)?;
        let info = self
            .sessions
            .read(key, |record| {
                (route(record) == before).then(|| project(key, record, spec.as_ref()))
            })
            .ok_or_else(|| self.sessions.lookup_error(key))?
            .ok_or(ServiceError::SessionBusy)?;
        if !Arc::ptr_eq(&state, &self.configuration.active()) {
            return Err(ServiceError::SessionBusy);
        }
        Ok(info)
    }
}

pub(super) fn project(
    key: &SessionKey,
    record: &SessionRecord,
    spec: Option<&ModelSpec>,
) -> SessionInfo {
    SessionInfo {
        session: key.clone(),
        title: record.durable.title.clone(),
        title_source: record.durable.title_source,
        provider: spec.map(|s| s.provider.clone()),
        model: spec.map(|s| s.model.clone()),
        created_at: Some(record.durable.created_at.to_rfc3339()),
        updated_at: record.live.activity_at_ms.and_then(|milliseconds| {
            chrono::DateTime::from_timestamp_millis(milliseconds).map(|moment| moment.to_rfc3339())
        }),
        last_activity_at: record.live.last_interaction_at_ms.and_then(|milliseconds| {
            chrono::DateTime::from_timestamp_millis(milliseconds).map(|moment| moment.to_rfc3339())
        }),
        turn_count: Some(record.live.last_turn),
        phase: record.phase(),
        reasoning: record.durable.reasoning.clone(),
        parent: record.durable.delegation.parent_client.clone(),
        archived: record.durable.archived,
    }
}
