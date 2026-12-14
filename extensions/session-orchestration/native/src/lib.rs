//! Same-build native entry point; no access to private runtime mechanisms.
use norte_code_extension_session_orchestration::SessionOrchestration;
use norte_code_plugin_host::{ExtensionPlugin, export_plugin};

export_plugin!(ExtensionPlugin::new(&SessionOrchestration));
