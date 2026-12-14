//! Replaceable child-work policy. The host owns identity, cancellation, quotas and execution.
#![forbid(unsafe_code)]
use norte_code_plugin_api::{
    ActionContribution, ExtensionError, PluginCapability, PluginId, PluginManifest,
    SessionExtension, SessionToolContribution, supervision::WorkOrdering,
};
use norte_code_wire::plugin_manifest::ContributionKind;
use std::sync::Arc;
mod group;
mod model;
mod order;
mod ready;

/// Orchestration uses only the scoped operations granted to the invoking turn.
pub struct SessionOrchestration;
impl SessionExtension for SessionOrchestration {
    fn manifest(&self) -> PluginManifest {
        let mut manifest = PluginManifest::new(PluginId::new("session-orchestration"));
        manifest.capabilities.extend([
            PluginCapability::RunSessionTool,
            PluginCapability::SuperviseJobs,
            PluginCapability::ReadWorkResult,
            PluginCapability::MessageChildWork,
        ]);
        manifest
            .contributions
            .insert("session.work-order".into(), ContributionKind::Strategy);
        manifest
    }
    fn actions(&self) -> Vec<ActionContribution> {
        Vec::new()
    }
    fn session_tools(&self) -> Result<Vec<SessionToolContribution>, ExtensionError> {
        Ok(vec![model::contribution()?])
    }
    fn work_ordering(&self) -> Option<Arc<dyn WorkOrdering>> {
        Some(Arc::new(order::AgingPriority))
    }
}
