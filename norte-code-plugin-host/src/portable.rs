//! Adapt a public extension to the existing trusted native entry points.
use crate::{CommandName, CommandRegistry, Plugin};
use norte_code_plugin_api::{ActionContribution, PluginManifest, SessionAction, SessionExtension};
use std::sync::Arc;

/// Resident adapter for a downstream extension written only against the public API.
pub struct ExtensionPlugin {
    manifest: PluginManifest,
    context_strategy: Option<Arc<dyn norte_code_plugin_api::context_projection::ContextStrategy>>,
    retention: Option<Arc<dyn norte_code_plugin_api::retention::RetentionPolicy>>,
    gate: Option<Arc<dyn norte_code_plugin_api::tool_gate::ToolChoiceGate>>,
    layer: Option<Arc<dyn norte::Layer>>,
    policy: Option<Arc<dyn norte_code_plugin_api::inference_policy::InferencePolicy>>,
    actions: Vec<ActionContribution>,
    tools: Result<
        Vec<norte_code_plugin_api::SessionToolContribution>,
        norte_code_plugin_api::ExtensionError,
    >,
}
impl ExtensionPlugin {
    /// Collect immutable declarations once at load time.
    pub fn new(extension: &impl SessionExtension) -> Self {
        Self {
            manifest: extension.manifest(),
            actions: extension.actions(),
            context_strategy: extension.context_strategy(),
            retention: extension.retention_policy(),
            gate: extension.tool_gate(),
            layer: extension.inference_layer(),
            policy: extension.inference_policy(),
            tools: extension.session_tools(),
        }
    }
}

impl Plugin for ExtensionPlugin {
    fn name(&self) -> &str {
        self.manifest.plugin.as_str()
    }
    fn manifest(&self) -> PluginManifest {
        self.manifest.clone()
    }
    fn session_tools(
        &self,
    ) -> Result<
        Vec<norte_code_plugin_api::SessionToolContribution>,
        norte_code_plugin_api::ExtensionError,
    > {
        self.tools.clone()
    }
    fn context_strategy(
        &self,
    ) -> Option<Arc<dyn norte_code_plugin_api::context_projection::ContextStrategy>> {
        self.context_strategy.clone()
    }
    fn inference_layer(&self) -> Option<Arc<dyn norte::Layer>> {
        self.layer.clone()
    }
    fn inference_policy(
        &self,
    ) -> Option<Arc<dyn norte_code_plugin_api::inference_policy::InferencePolicy>> {
        self.policy.clone()
    }
    fn retention_policy(
        &self,
    ) -> Option<Arc<dyn norte_code_plugin_api::retention::RetentionPolicy>> {
        self.retention.clone()
    }
    fn tool_gate(&self) -> Option<Arc<dyn norte_code_plugin_api::tool_gate::ToolChoiceGate>> {
        self.gate.clone()
    }
    fn register_commands(&self, registry: &mut CommandRegistry) {
        for contribution in &self.actions {
            // Registry retains the first error; a candidate with any rejected declaration cannot publish.
            let _ = registry.register(self.name(), contribution.command.clone());
        }
    }
    fn session_action(&self, name: &CommandName) -> Option<Arc<dyn SessionAction>> {
        self.actions
            .iter()
            .find(|entry| &entry.command.name == name)
            .map(|entry| entry.action.clone())
    }
}

/// Exports the version symbol and the factory required by the existing trusted native
/// loader. The macro does not provide binary compatibility or isolation: the library
/// must be built for this host toolchain, target, feature set and allocator.
#[macro_export]
macro_rules! export_plugin {
    ($plugin:expr) => {
        /// Native interface version reported before the factory is called.
        #[unsafe(no_mangle)]
        pub extern "C" fn norte_plugin_abi_version() -> u32 {
            $crate::PLUGIN_ABI_VERSION
        }
        /// Transfers exactly one plugin allocation to this trusted, matching host.
        #[unsafe(no_mangle)]
        #[allow(
            improper_ctypes_definitions,
            reason = "existing same-build Rust plugin ABI passes its trait object; not stable C ABI"
        )]
        pub extern "C" fn create_plugin() -> *mut dyn $crate::Plugin {
            let plugin: ::std::boxed::Box<dyn $crate::Plugin> = ::std::boxed::Box::new($plugin);
            ::std::boxed::Box::into_raw(plugin)
        }
    };
}
