//! A tool ceiling is authoritative before dynamic tool metadata discovery.
use super::*;
use crate::service::{
    model_tools::ModelToolRegistration,
    plugin_resources::{PluginConfigurationHost, PreparePluginConfig},
};
use norte_code_plugin_api::tool_gate::{GateSurface, ToolChoiceGate};
use norte_code_wire::plugin_manifest::CompositionPolicy;
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Debug)]
struct Probe {
    names: AtomicUsize,
    sessions: AtomicUsize,
    skills: AtomicUsize,
    schema: schemars::Schema,
}

#[async_trait]
impl norte::AnyFunction for Probe {
    fn name(&self) -> &'static str {
        self.names.fetch_add(1, Ordering::Relaxed);
        "probe"
    }

    fn description(&self) -> &'static str {
        "Metadata probe"
    }

    fn parameters_schema(&self) -> &serde_json::Value {
        self.schema.as_value()
    }

    async fn execute(
        &self,
        _: &ToolContext,
        _: &serde_json::Value,
    ) -> norte::Result<norte::ToolOutput> {
        panic!("registration must not execute tools")
    }
}

impl PluginConfigurationHost for Probe {
    fn session_tools(&self) -> Vec<ModelToolRegistration> {
        self.sessions.fetch_add(1, Ordering::Relaxed);
        vec![]
    }

    fn tool_gates(
        &self,
        _: GateSurface,
        _: &norte_code_config::PluginPolicies,
    ) -> Vec<Arc<dyn ToolChoiceGate>> {
        self.skills.fetch_add(1, Ordering::Relaxed);
        vec![]
    }

    fn reconcile(&self, _: &CompositionPolicy, _: PreparePluginConfig<'_>) -> Result<(), String> {
        Err("unused".into())
    }
}

#[tokio::test]
async fn explicit_empty_skips_metadata_but_preserves_session_validation() {
    let service = service();
    let key = service.start_session(None).await.expect("session");
    let probe = Arc::new(Probe {
        names: AtomicUsize::new(0),
        sessions: AtomicUsize::new(0),
        skills: AtomicUsize::new(0),
        schema: schemars::schema_for!(String),
    });
    service.set_plugin_tools(vec![probe.clone()]);
    service.bind_plugin_configuration(probe.clone()).unwrap();
    let mut config = service.config();
    config.tools.enabled = vec!["probe".into()];
    config.skills.enabled = true;
    let mut disjoint = ToolSelection::default();
    disjoint.restrict(&["read".into()], &[]);
    let (tools, ids) = service
        .registered_tools(&disjoint, Some(&key), &config)
        .unwrap();
    assert!(tools.specs().is_empty() && ids.is_empty());
    let unknown = SessionKey::new("unknown");
    assert!(matches!(
        service.registered_tools(&disjoint, Some(&unknown), &config),
        Err(ServiceError::UnknownSession(_))
    ));
    assert_eq!(probe.names.load(Ordering::Relaxed), 0);
    assert_eq!(probe.sessions.load(Ordering::Relaxed), 0);
    assert_eq!(probe.skills.load(Ordering::Relaxed), 0);
    let (tools, ids) = service
        .registered_tools(&ToolSelection::default(), Some(&key), &config)
        .unwrap();
    assert_eq!(tools.specs().len(), 1);
    assert_eq!(ids.keys().next().unwrap().as_str(), "probe");
    assert!(probe.names.load(Ordering::Relaxed) > 0);
    assert_eq!(probe.sessions.load(Ordering::Relaxed), 1);
    assert_eq!(probe.skills.load(Ordering::Relaxed), 1);
}
