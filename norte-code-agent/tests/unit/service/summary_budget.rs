//! Real session, route changes and grant publication; no provider call or worker.
use super::*;
use norte_code_plugin_api::ExtensionError;
use norte_code_wire::{PluginId, plugin_manifest::PluginCapability};
use uuid::Uuid;

#[tokio::test]
async fn session_bound_offer_requires_explicit_profile_and_set_model_invalidates_it()
-> Result<(), Box<dyn std::error::Error>> {
    let service = service();
    let key = service.start_session(None).await?;
    let owner = PluginId::new("context-compaction");
    let epoch = Uuid::new_v4();
    assert!(matches!(
        service.offer_summary_approval(&key, &owner, epoch, 13, 8),
        Err(ExtensionError::Denied)
    ));
    let mut profile = service.config();
    profile
        .plugins
        .entry(owner.clone())
        .or_default()
        .capabilities
        .insert(PluginCapability::RequestBudgetedSummary);
    service.replace_test_profile(profile);
    let first = service.offer_summary_approval(&key, &owner, epoch, 13, 8)?;
    assert_eq!(
        (first.total(), first.output(), first.max_operations()),
        (13, 8, 2)
    );
    assert_eq!(first.origin(), "https://example.invalid");
    let model = spec("scripted");
    service.set_model(&key, model.clone()).await?;
    assert!(matches!(first.confirm(), Err(ExtensionError::Revoked)));
    let fresh = service.offer_summary_approval(&key, &owner, epoch, 13, 8)?;
    let approved = fresh.confirm()?;
    let mut foreign = model.clone();
    foreign.endpoint = "https://different.invalid/v1".into();
    assert_eq!(
        approved.before_count(&foreign),
        Err(ExtensionError::Revoked)
    );
    approved.before_count(&model)?;
    assert!(approved.before_count(&model).is_err());
    approved.before_generation(&model, 5, 8)?;
    assert!(approved.before_generation(&model, 5, 8).is_err());
    approved.cancel();
    // Revocation between native count and generation cannot replay either stage.
    let another = service
        .offer_summary_approval(&key, &owner, epoch, 13, 8)?
        .confirm()?;
    another.before_count(&model)?;
    let mut profile = service.config();
    profile.plugins.remove(&owner);
    service.replace_test_profile(profile);
    assert!(another.before_generation(&model, 5, 8).is_err());
    Ok(())
}

#[path = "summary_worker.rs"]
mod worker;
