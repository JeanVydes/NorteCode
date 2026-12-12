//! Production binder for model-facing extension functions. Runtime keys and native lifetimes
//! belong to the host, not to the model or the extension implementation.
mod ports;
use super::{Service, turn_coordinator::Admission};
use norte::{AnyFunction, ToolContext, ToolOutput};
use norte_code_plugin_api::{
    ExtensionError, PluginCapability, PluginManifest, SessionToolContribution,
};
use norte_code_wire::SessionKey;
pub use ports::{AdmitOperation, BoundSessionOperations, HeldEffect, ObserveOperation};
use std::{
    fmt,
    sync::{Arc, Weak},
};

/// A service-specific application offer. The binary and caller do not choose the session or turn.
#[derive(Clone)]
pub struct ModelToolRegistration {
    service: Weak<Service>,
    manifest: Arc<PluginManifest>,
    contribution: SessionToolContribution,
    selected_strategy: bool,
    reserve: Arc<dyn Fn() -> Result<HeldEffect, ExtensionError> + Send + Sync>,
}
impl ModelToolRegistration {
    /// Bind the trusted generation's final-effect reservation. No service pointer reaches the plugin.
    pub fn new(
        service: Weak<Service>,
        manifest: Arc<PluginManifest>,
        contribution: SessionToolContribution,
        selected_strategy: bool,
        reserve: impl Fn() -> Result<HeldEffect, ExtensionError> + Send + Sync + 'static,
    ) -> Self {
        Self {
            service,
            manifest,
            contribution,
            selected_strategy,
            reserve: Arc::new(reserve),
        }
    }
    pub(super) fn name(&self) -> &str {
        self.contribution.name.as_str()
    }
    pub(super) fn selects(&self, name: &str) -> bool {
        self.selected_strategy && self.name() == name
    }
    pub(super) fn owner(&self) -> &norte_code_wire::PluginId {
        &self.manifest.plugin
    }
    pub(super) fn visible(&self, profile: &norte_code_config::Config) -> bool {
        let cap = PluginCapability::RunSessionTool;
        self.manifest.capabilities.contains(&cap)
            && norte_code_config::allows_capability(&profile.plugins, self.owner(), cap)
    }
    pub(super) fn bind(
        &self,
        session: Option<&SessionKey>,
        lease: Option<Weak<Admission>>,
        revision: u64,
    ) -> Arc<dyn AnyFunction> {
        Arc::new(BoundFunction {
            binding: self.clone(),
            session: session.cloned(),
            lease,
            revision,
        })
    }
}
struct BoundFunction {
    binding: ModelToolRegistration,
    session: Option<SessionKey>,
    lease: Option<Weak<Admission>>,
    revision: u64,
}
impl fmt::Debug for BoundFunction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ExtensionFunction")
            .field("name", &self.binding.name())
            .finish_non_exhaustive()
    }
}
impl BoundFunction {
    async fn run(
        &self,
        ctx: &ToolContext,
        args: &serde_json::Value,
    ) -> Result<ToolOutput, ExtensionError> {
        let service = self
            .binding
            .service
            .upgrade()
            .ok_or(ExtensionError::Revoked)?;
        let key = self.session.as_ref().ok_or(ExtensionError::Denied)?;
        let engine = ctx.session.ok_or(ExtensionError::Denied)?;
        if ctx.call_id.is_none() || service.session_key_for_engine_id(engine).as_ref() != Some(key)
        {
            return Err(ExtensionError::Denied);
        }
        // This weak reference was captured when this exact execution built its engine. A new
        // turn in the same session cannot lend authority to a late callback from its predecessor.
        let weak = self.lease.as_ref().ok_or(ExtensionError::Revoked)?;
        let turn = service
            .session_active_turn_id(key)
            .ok_or(ExtensionError::Revoked)?;
        let owner = self.binding.owner();
        let authorize = |requested: Option<PluginCapability>| {
            let guard = (self.binding.reserve)()?;
            let lease = weak.upgrade().ok_or(ExtensionError::Revoked)?;
            if !lease.is_running(turn)
                || ctx.is_cancelled()
                || lease.cancellation().is_cancelled()
                || self.revision != service.configuration_revision()
                || service.session_key_for_engine_id(engine).as_ref() != Some(key)
            {
                return Err(ExtensionError::Revoked);
            }
            for cap in std::iter::once(PluginCapability::RunSessionTool).chain(requested) {
                if !self.binding.manifest.capabilities.contains(&cap)
                    || !service.permits_extension_operation(key, owner, cap, self.revision)
                {
                    return Err(ExtensionError::Denied);
                }
            }
            Ok(guard)
        };
        let completion_binding = self.binding.clone();
        let completion_session = key.clone();
        let ops = BoundSessionOperations::new(
            service.clone(),
            key.clone(),
            owner.clone(),
            Box::new(authorize),
            None,
        )
        .with_completion_authority(move || {
            let guard = (completion_binding.reserve)()?;
            let service = completion_binding
                .service
                .upgrade()
                .ok_or(ExtensionError::Revoked)?;
            let capability = PluginCapability::SuperviseJobs;
            if !completion_binding
                .manifest
                .capabilities
                .contains(&capability)
                || !service.permits_extension_operation(
                    &completion_session,
                    completion_binding.owner(),
                    capability,
                    service.configuration_revision(),
                )
            {
                return Err(ExtensionError::Denied);
            }
            Ok(guard)
        });
        ops.check()?;
        let cancellation = ctx.cancellation();
        let text = tokio::select! { biased;
            ()=cancellation.cancelled()=>Err(ExtensionError::Revoked),
            result=self.binding.contribution.execute(args,&ops)=>result,
        }?;
        ops.check()?;
        Ok(ToolOutput::text(text.into_text()))
    }
}
#[async_trait::async_trait]
impl AnyFunction for BoundFunction {
    fn name(&self) -> &str {
        self.binding.name()
    }
    fn description(&self) -> &str {
        &self.binding.contribution.description
    }
    fn parameters_schema(&self) -> &schemars::Schema {
        &self.binding.contribution.parameters
    }
    async fn execute(
        &self,
        ctx: &ToolContext,
        args: &serde_json::Value,
    ) -> norte::Result<ToolOutput> {
        self.run(ctx, args)
            .await
            .map_err(|e| norte::Error::InvalidInput(e.to_string()))
    }
}
