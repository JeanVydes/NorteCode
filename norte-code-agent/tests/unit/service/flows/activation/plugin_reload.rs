//! Disk/profile and resident-extension generation either advance together or not at all.
use super::*;
use crate::service::plugin_resources::{PluginConfigurationHost, PreparePluginConfig};
use norte_code_wire::plugin_manifest::CompositionPolicy;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

#[derive(Default)]
struct Registry {
    busy: AtomicBool,
    generation: AtomicUsize,
}
impl PluginConfigurationHost for Registry {
    fn reconcile(
        &self,
        _: &CompositionPolicy,
        prepare: PreparePluginConfig<'_>,
    ) -> Result<(), String> {
        let commit = prepare(
            vec![],
            std::collections::BTreeMap::new(),
            norte_code_wire::catalog::Providers::default(),
            norte_code_wire::catalog::Models::default(),
            None,
        )?;
        if self.busy.load(Ordering::SeqCst) {
            return Err("busy".into());
        }
        commit()?;
        self.generation.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

#[tokio::test]
async fn plugin_config_rejection_after_prepare_and_stale_base_do_not_publish_either_view() {
    let service = service();
    let registry = Arc::new(Registry::default());
    service.bind_plugin_configuration(registry.clone()).unwrap();
    let base = service.configuration.active();
    let mut changed = base.default_profile().clone();
    changed.max_iterations = Some(9);
    registry.busy.store(true, Ordering::SeqCst);
    assert!(
        service
            .activate_config(&base, candidate(changed.clone()), catalog())
            .is_err()
    );
    assert!(Arc::ptr_eq(&base, &service.configuration.active()));
    assert_eq!(registry.generation.load(Ordering::SeqCst), 0);
    registry.busy.store(false, Ordering::SeqCst);
    service
        .activate_config(&base, candidate(changed.clone()), catalog())
        .unwrap();
    let current = service.configuration.active();
    assert_eq!(current.default_profile().max_iterations, Some(9));
    assert_eq!(registry.generation.load(Ordering::SeqCst), 1);
    assert!(
        service
            .activate_config(&base, candidate(changed), catalog())
            .is_err()
    );
    assert!(Arc::ptr_eq(&current, &service.configuration.active()));
    assert_eq!(registry.generation.load(Ordering::SeqCst), 1);
}
