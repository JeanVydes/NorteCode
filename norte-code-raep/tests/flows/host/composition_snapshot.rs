//! A resident generation and a session's profile revision are independent.
//! Observe them serially on an isolated host; neither alone authorizes dispatch.
use super::{Paused, PluginCapability, PluginId, host_with_fixture};
use norte_code_config::ServiceConfig;
use norte_code_wire::catalog::{Models, Providers};
use std::sync::Arc;

#[tokio::test]
async fn joint_publication_and_independent_replacements_invalidate_different_handles() {
    let host = host_with_fixture(Arc::new(Paused::default()));
    let service = host.service();
    let registry = host.plugin_host.as_ref().unwrap();
    let key = service
        .start_session(Some("Snapshot".into()))
        .await
        .unwrap();
    let owner = PluginId::new("receipt");
    let generation = || {
        let action = registry
            .prepare_action("checkpoint-receipt", &[])
            .unwrap()
            .unwrap();
        assert_eq!(action.owner(), &owner);
        assert!(action.allows(PluginCapability::WriteState));
        action.generation()
    };
    let allowed = |revision| {
        service.permits_extension_operation(&key, &owner, PluginCapability::WriteState, revision)
    };
    let mut profile = service.config();
    profile.skills.enabled = false;
    let candidate = ServiceConfig {
        default_agent: profile.id.clone(),
        agents: vec![profile],
        ..Default::default()
    };
    // Exercise the host's actual joint publisher with no recipe, action or model.
    let publish = || service.publish_startup_recipe_config(candidate.clone());
    publish().unwrap();
    let original = generation();
    let revision = service.configuration_revision();
    assert!(allowed(revision));

    let effect = original.admit().unwrap();
    assert!(publish().is_err());
    assert_eq!(service.configuration_revision(), revision);
    assert!(allowed(revision));
    assert!(original.same_generation(&generation()));
    drop(effect);

    publish().unwrap();
    let current = generation();
    let renewed = service.configuration_revision();
    assert!(renewed > revision);
    assert!(!original.same_generation(&current));
    assert!(original.admit().is_err());
    assert!(!allowed(revision));
    assert!(allowed(renewed));

    // A resident effect prevents registry retirement, not a service-only edit.
    let effect = current.admit().unwrap();
    let resources = registry.initial_publication();
    service
        .publish_plugin_resources(
            resources.tools.functions,
            resources.tools.origins,
            Providers {
                providers: resources.catalogue.providers,
            },
            Models {
                models: resources.catalogue.models,
            },
        )
        .unwrap();
    let edited = service.configuration_revision();
    assert!(edited > renewed);
    assert!(!allowed(renewed));
    assert!(allowed(edited));
    assert!(current.same_generation(&generation()));
    drop(effect);

    // Conversely the same composition can be renewed independently of Service.
    let policy = &candidate.plugin_composition;
    registry
        .prepare_distribution(policy, policy.bundled.as_ref(), |_| Ok(|| Ok(())))
        .unwrap();
    assert!(!current.same_generation(&generation()));
    assert!(current.admit().is_err());
    assert_eq!(service.configuration_revision(), edited);
    assert!(allowed(edited));
    assert_eq!(service.extension_state(&key, &owner).unwrap().revision, 0);
    service.shutdown().await.unwrap();
}
