//! Selecting an unavailable automatic strategy is not permission to run the legacy summarizer.
use super::*;
use crate::service::plugin_resources::{PluginConfigurationHost, PreparePluginConfig};
use norte_code_wire::plugin_manifest::CompositionPolicy;

struct DeniedOwner;
impl PluginConfigurationHost for DeniedOwner {
    fn has_context_strategy_selection(&self) -> bool {
        true
    }

    fn reconcile(&self, _: &CompositionPolicy, _: PreparePluginConfig<'_>) -> Result<(), String> {
        Err("fixture has no configuration publisher".into())
    }
}

#[tokio::test]
async fn denied_automatic_owner_reserves_both_native_compaction_boundaries() {
    let service = service();
    let key = service.start_session(None).await.expect("session");
    let spec = spec("scripted");
    let (nid, _, _) = service.require_record(&key).expect("record");
    let mut events = service
        .start_turn(
            1,
            Some(key.clone()),
            Some("ordinary input".into()),
            vec![],
            None,
            false,
        )
        .await
        .expect("turn");
    while events.next().await.is_some() {}

    let mut profile = service.config();
    profile.compaction.enabled = true;
    profile.compaction.trigger = CompactionWhen::Eager;
    profile.compaction.threshold = 0.01;
    profile.compaction.keep_recent = 0;
    service.replace_test_profile(profile.clone());

    assert!(service.compaction_gate(&spec, &profile).is_some());
    assert!(
        service
            .compaction_due(&key, &spec, nid)
            .await
            .expect("threshold")
    );
    service
        .bind_plugin_configuration(Arc::new(DeniedOwner))
        .expect("bind denial");
    assert!(service.selected_context_strategy(&profile).is_none());
    assert!(service.compaction_gate(&spec, &profile).is_none());
    assert!(
        !service
            .compaction_due(&key, &spec, nid)
            .await
            .expect("no fallback")
    );
}
