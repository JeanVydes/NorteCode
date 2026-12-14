//! An ordinary reader can outlive publication; a submitted build excludes it.
use super::*;
use crate::service::plugin_resources::{PluginConfigurationHost, PreparePluginConfig};
use norte_code_wire::plugin_manifest::CompositionPolicy;

pub(super) struct Publisher;
impl PluginConfigurationHost for Publisher {
    fn reconcile(&self, _: &CompositionPolicy, _: PreparePluginConfig<'_>) -> Result<(), String> {
        panic!("binding must not run the publisher")
    }
}

#[tokio::test]
async fn only_reservations_of_the_current_instance_exclude_publication_and_binding() {
    let service = service();
    let authority = &service.configuration;
    let reader = authority.active();
    let current = authority.edit(|_| Ok(())).unwrap();
    assert!(!Arc::ptr_eq(&reader, &current));
    assert!(authority.reserve(&reader).is_err());

    let first = authority.reserve(&current).unwrap();
    let second = authority.reserve(&current).unwrap();
    assert!(
        authority
            .publish(&current, current.as_ref().clone())
            .is_err()
    );
    drop(first);
    assert!(authority.edit(|_| Ok(())).is_err());
    assert!(matches!(
        service.bind_plugin_configuration(Arc::new(Publisher)),
        Err(ServiceError::Config(_))
    ));
    assert!(service.plugin_configuration.get().is_none());
    assert!(Arc::ptr_eq(&current, &authority.active()));

    drop(second);
    let replacement = authority
        .publish(&current, current.as_ref().clone())
        .unwrap();
    assert!(authority.reserve(&current).is_err());
    let publisher: Arc<dyn PluginConfigurationHost> = Arc::new(Publisher);
    service
        .bind_plugin_configuration(publisher.clone())
        .unwrap();
    assert!(matches!(
        service.bind_plugin_configuration(Arc::new(Publisher)),
        Err(ServiceError::History(reason)) if reason == "plugin configuration publisher already installed"
    ));
    assert!(Arc::ptr_eq(
        service.plugin_configuration.get().unwrap(),
        &publisher
    ));
    assert!(Arc::ptr_eq(&replacement, &authority.active()));
    service.shutdown().await.unwrap();
}
