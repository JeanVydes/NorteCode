//! Build the ordered host interceptors for a turn.
use crate::provider::ModelSpec;
use crate::runtime::TurnInterceptor;
use crate::service::{
    Service, plugin_message_interceptor::PluginMessageInterceptor, steering::SteeringInterceptor,
};
use norte_code_config::Config;
use std::sync::Arc;

impl Service {
    pub(super) fn turn_interceptors(
        &self,
        profile: &Config,
        spec: &ModelSpec,
    ) -> Vec<Arc<dyn TurnInterceptor>> {
        // The steering comes first: a message the host holds belongs
        // in the history before anything the host's own interceptor
        // decides about the turn.
        let mut interceptors: Vec<Arc<dyn TurnInterceptor>> = vec![Arc::new(
            SteeringInterceptor::new(Arc::clone(&self.steering)),
        )];
        let plugin_config = &profile.tools.plugin_messages;
        interceptors.push(Arc::new(PluginMessageInterceptor::new(
            Arc::clone(&self.plugin_messages),
            Arc::clone(&self.blobs),
            plugin_config,
            &spec.capabilities,
        )));
        interceptors.extend(self.interceptors.iter().cloned());
        interceptors
    }
}
