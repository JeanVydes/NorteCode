//! Authorized automatic context, without a new persistence or inference authority.
use crate::{
    Service,
    runtime::request_projection::{AutomaticProjection, LiveProjection},
};
use norte_code_config::Config;
use norte_code_plugin_api::{
    PluginId,
    context_projection::{ContextPressure, ContextStrategy},
};
use norte_code_wire::{CompactionWhen, SessionKey, plugin_manifest::PluginCapability};
use std::sync::Arc;

type Permit = Box<dyn Send + Sync>;
/// One resolved strategy, with its registry identity and generation reservation.
pub struct AutomaticContextRegistration {
    owner: PluginId,
    epoch: uuid::Uuid,
    policy: Arc<dyn ContextStrategy>,
    reserve: Arc<dyn Fn() -> Option<Permit> + Send + Sync>,
}
impl AutomaticContextRegistration {
    /// Package a resident registry generation, never a plugin-supplied proof.
    pub fn new(
        owner: PluginId,
        epoch: uuid::Uuid,
        policy: Arc<dyn ContextStrategy>,
        reserve: impl Fn() -> Option<Permit> + Send + Sync + 'static,
    ) -> Self {
        Self {
            owner,
            epoch,
            policy,
            reserve: Arc::new(reserve),
        }
    }
}
impl Service {
    pub(in crate::service) fn selected_context_strategy(
        &self,
        profile: &Config,
    ) -> Option<AutomaticContextRegistration> {
        if !profile.compaction.enabled {
            return None;
        }
        self.plugin_configuration
            .get()?
            .context_strategy(&profile.plugins)
    }
    pub(in crate::service) fn automatic_projection(
        self: &Arc<Self>,
        key: &SessionKey,
        profile: &Config,
        max_context: Option<u64>,
        revision: u64,
    ) -> Option<AutomaticProjection> {
        let registration = self.selected_context_strategy(profile)?;
        let key = key.clone();
        let weak = Arc::downgrade(self);
        let check = weak.clone();
        let session = key.clone();
        let owner = registration.owner.clone();
        let reserve = registration.reserve;
        let pin_epoch = self.pin_epoch(&key)?;
        let authority = Arc::new(move || {
            let permit = reserve()?;
            let service = check.upgrade()?;
            if service.pin_epoch(&session)? != pin_epoch {
                return None;
            }
            [
                PluginCapability::ReadHistory,
                PluginCapability::ReadContext,
                PluginCapability::TransformContext,
            ]
            .into_iter()
            .all(|cap| service.permits_extension_operation(&session, &owner, cap, revision))
            .then_some(permit)
        });
        let grant = LiveProjection::new(authority.clone());
        let threshold = profile.compaction.threshold;
        let keep_recent = profile.compaction.keep_recent;
        let eager = profile.compaction.trigger == CompactionWhen::Eager;
        Some(AutomaticProjection::new(
            eager,
            grant,
            Arc::new(move |graph, head, reported_tokens| {
                let (weak, authority, key, owner, policy) = (
                    weak.clone(),
                    authority.clone(),
                    key.clone(),
                    registration.owner.clone(),
                    registration.policy.clone(),
                );
                let epoch = registration.epoch;
                Box::pin(async move {
                    let pressure = ContextPressure {
                        reported_tokens,
                        max_context,
                        threshold,
                        keep_recent,
                    };
                    let _permit = authority()?;
                    if !policy.needed(pressure) {
                        return None;
                    }
                    let service = weak.upgrade()?;
                    let snapshot = service
                        .context_snapshot_with_retention(&key, &owner, epoch, keep_recent)
                        .await
                        .ok()?;
                    if service
                        .sessions
                        .read(&key, crate::service::session_index::SessionRecord::id)
                        != Some(graph)
                        || service.store.load(graph).await.ok()?.head != Some(head)
                    {
                        return None;
                    }
                    let _current = authority()?;
                    let edits = policy.project(pressure, &snapshot)?;
                    edits
                        .as_slice()
                        .iter()
                        .all(|e| snapshot.editable.values().any(|slot| *slot == e.target))
                        .then_some(edits)
                })
            }),
        ))
    }
}
