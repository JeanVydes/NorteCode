//! The host binds domain services; RAEP owns every connection, receipt and stream.
mod host_config;
mod plugin_reload;

pub use host_config::HostConfig;

use norte_code_agent::{Service, ServiceError};
use norte_code_plugin_host::PluginHostAdapter;
use std::sync::Arc;

pub(crate) fn bind_plugins(
    service: &Arc<Service>,
    plugins: Arc<PluginHostAdapter>,
) -> Result<(), ServiceError> {
    service.bind_plugin_configuration(Arc::new(plugin_reload::RegistryConfig(
        plugins,
        Arc::downgrade(service),
    )))
}
