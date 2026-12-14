//! An outstanding review is private to the authenticated controller attachment, never a plugin widget.
use super::{HostError, NorteCodeRaepHost, Uuid};
use norte_code_agent::{Service, service::PreparedSummaryApproval};
use norte_code_plugin_api::PluginCapability;
use norte_code_plugin_host::{EffectPermit, GenerationLease};
use norte_code_wire::{PluginId, SessionKey};
use std::{sync::Arc, time::Instant};

pub(super) struct ChallengeSlot<T>(Option<(Uuid, Instant, T)>);
impl<T> Default for ChallengeSlot<T> {
    fn default() -> Self {
        Self(None)
    }
}
impl<T> ChallengeSlot<T> {
    fn issue(&mut self, id: Uuid, value: T, deadline: Instant) {
        self.0 = Some((id, deadline, value));
    }
    fn take(&mut self, id: Uuid, now: Instant) -> Option<T> {
        let (expected, deadline, _) = self.0.as_ref()?;
        if now >= *deadline {
            self.0 = None;
            return None;
        }
        if id != *expected {
            return None;
        }
        self.0.take().map(|(_, _, value)| value)
    }
}

pub(super) struct PendingSummary {
    scope: DeclaredSummary,
    prepared: Option<PreparedSummaryApproval>,
}
impl Drop for PendingSummary {
    fn drop(&mut self) {
        if let Some(prepared) = self.prepared.take() {
            prepared.cancel();
        }
    }
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SummaryOffer {
    action: String,
    source_item_id: String,
    max_total_tokens: u64,
    max_output_tokens: u64,
}
/// Returned only to the same private authenticated controller; no raw endpoint or reusable grant.
#[derive(serde::Serialize)]
pub(crate) struct SummaryReview {
    challenge: Uuid,
    owner: String,
    provider: String,
    model: String,
    origin: String,
    source_item_id: String,
    max_remote_counts: u8,
    max_generations: u8,
    max_total_tokens: u64,
    max_output_tokens: u64,
    expires_in_ms: u64,
}

// Only constructed from an active manifest declaring the dedicated capability.
#[derive(Clone)]
struct DeclaredSummary {
    owner: PluginId,
    generation: GenerationLease,
    revision: u64,
}
const SUMMARY_GRANTS: [PluginCapability; 4] = [
    PluginCapability::ReadHistory,
    PluginCapability::ReadContext,
    PluginCapability::PrepareContext,
    PluginCapability::RequestBudgetedSummary,
];
impl DeclaredSummary {
    fn admit(&self, service: &Service, key: &SessionKey) -> Result<EffectPermit, HostError> {
        let permit = self.generation.admit().map_err(|_| HostError::Forbidden)?;
        if !SUMMARY_GRANTS
            .into_iter()
            .all(|cap| service.permits_extension_operation(key, &self.owner, cap, self.revision))
        {
            return Err(HostError::Forbidden);
        }
        Ok(permit)
    }
}
impl NorteCodeRaepHost {
    pub(crate) async fn offer_summary_review(
        &self,
        session: &str,
        principal: &str,
        secret: Uuid,
        offer: SummaryOffer,
    ) -> Result<SummaryReview, HostError> {
        let source = offer.source_item_id;
        if source.is_empty() || source.len() > 128 || source.chars().any(char::is_control) {
            return Err(HostError::Forbidden);
        }
        // Do not even look up an extension for an unauthorized principal. Registry
        // lookup can touch the resident; keep it outside the controller table lock.
        self.leases
            .authorize(session, principal, secret, || ())
            .ok_or(HostError::Forbidden)?;
        let service = self.service_for_session(session)?;
        let key = SessionKey::new(session);
        let action = self
            .plugin_host
            .as_ref()
            .and_then(|host| host.prepare_action(&offer.action, &[]).ok().flatten())
            .filter(|a| SUMMARY_GRANTS.into_iter().all(|cap| a.allows(cap)))
            .ok_or(HostError::Forbidden)?;
        let scope = DeclaredSummary {
            owner: action.owner().clone(),
            generation: action.generation(),
            revision: service.configuration_revision(),
        };
        drop(action);
        let epoch = scope.generation.epoch().ok_or(HostError::Forbidden)?;
        // Effective route resolution may consult an OS credential store. Never hold the
        // attachment table while preparing this inert offer; recheck at publication.
        let permit = scope.admit(&service, &key)?;
        let prepared = service
            .offer_summary_approval(
                &key,
                &scope.owner,
                epoch,
                offer.max_total_tokens,
                offer.max_output_tokens,
            )
            .map_err(|_| HostError::Forbidden)?;
        drop(permit);
        let authority = self.summary_authority(&service, &key, principal, secret, &scope);
        let prepared = prepared
            .bind_source(&source, move || authority())
            .await
            .map_err(|_| HostError::Forbidden)?;
        let bound = prepared.source_id().ok_or(HostError::Forbidden)?.to_owned();
        let deadline = prepared.expires_at();
        let challenge = Uuid::new_v4();
        let review = SummaryReview {
            challenge,
            owner: scope.owner.to_string(),
            provider: prepared.provider().to_owned(),
            model: prepared.model().to_owned(),
            origin: prepared.origin().to_owned(),
            source_item_id: bound,
            max_remote_counts: 1,
            max_generations: 1,
            max_total_tokens: prepared.total(),
            max_output_tokens: prepared.output(),
            expires_in_ms: u64::try_from(
                deadline
                    .saturating_duration_since(Instant::now())
                    .as_millis(),
            )
            .unwrap_or(u64::MAX),
        };
        let pending = PendingSummary {
            scope,
            prepared: Some(prepared),
        };
        self.leases
            .with_channel(session, principal, secret, |channel| {
                let _publish = pending.scope.admit(&service, &key)?;
                if deadline <= Instant::now() {
                    return Err(HostError::Forbidden);
                }
                channel.summary.issue(challenge, pending, deadline);
                Ok(review)
            })
            .ok_or(HostError::Forbidden)?
    }

    fn summary_authority(
        &self,
        service: &Arc<Service>,
        key: &SessionKey,
        principal: &str,
        secret: Uuid,
        scope: &DeclaredSummary,
    ) -> Arc<dyn Fn() -> Option<EffectPermit> + Send + Sync> {
        let registry = Arc::downgrade(&self.leases);
        let service = Arc::downgrade(service);
        let (key, principal, scope) = (key.clone(), principal.to_owned(), scope.clone());
        Arc::new(move || {
            registry
                .upgrade()?
                .authorize(key.as_str(), &principal, secret, || {
                    scope.admit(service.upgrade()?.as_ref(), &key).ok()
                })?
        })
    }

    pub(crate) fn confirm_summary_review(
        &self,
        session: &str,
        principal: &str,
        secret: Uuid,
        challenge: Uuid,
    ) -> Result<SummaryReceipt, HostError> {
        let key = SessionKey::new(session);
        let (approved, authority) = self
            .leases
            .with_channel(session, principal, secret, |channel| {
                let mut pending = channel
                    .summary
                    .take(challenge, Instant::now())
                    .ok_or(HostError::Forbidden)?;
                let service = self.service_for_session(session)?;
                let _permit = pending.scope.admit(&service, &key)?;
                let authority =
                    self.summary_authority(&service, &key, principal, secret, &pending.scope);
                let grant = pending
                    .prepared
                    .take()
                    .ok_or(HostError::Forbidden)?
                    .confirm()
                    .map_err(|_| HostError::Forbidden)?;
                Ok::<_, HostError>((grant, authority))
            })
            .ok_or(HostError::Forbidden)??;
        // Never re-enter the attachment lock. Every outbound operation revalidates
        // this exact controller and plugin generation independently.
        approved
            .start(authority)
            .map(|ticket| SummaryReceipt { ticket })
            .map_err(|_| HostError::Forbidden)
    }
}
#[derive(serde::Serialize)]
pub(crate) struct SummaryReceipt {
    ticket: norte::CallId,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn challenge_is_replaced_expires_and_consumes_only_once() {
        let now = Instant::now();
        let deadline = now + std::time::Duration::from_secs(1);
        let mut slot = ChallengeSlot::default();
        let old = Uuid::new_v4();
        slot.issue(old, 1, deadline);
        let fresh = Uuid::new_v4();
        slot.issue(fresh, 2, deadline);
        assert_eq!(slot.take(old, now), None);
        assert_eq!(slot.take(fresh, now), Some(2));
        assert_eq!(slot.take(fresh, now), None);
        let expired = Uuid::new_v4();
        slot.issue(expired, 3, deadline);
        assert_eq!(slot.take(expired, deadline), None);
    }
}
