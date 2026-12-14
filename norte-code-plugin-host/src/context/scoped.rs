//! Bind a registered action to its resident owner. Authentication and persistence stay at the host boundary.
use super::PluginHostAdapter;
use crate::{CommandExecutionError, CommandName, GenerationLease};
use norte_code_plugin_api::{
    ExtensionError, PluginCapability, PluginId, PluginManifest, SessionAction, SessionOperations,
};
use std::{collections::BTreeSet, sync::Arc};

/// Live action resolved by the host registry, not by plugin-supplied selections.
pub struct PreparedAction {
    action: Arc<dyn SessionAction>,
    name: CommandName,
    manifest: Arc<PluginManifest>,
    generation: GenerationLease,
    arguments: Vec<String>,
}
impl PreparedAction {
    /// Name of the command resolved in this generation.
    #[must_use]
    pub fn name(&self) -> &CommandName {
        &self.name
    }
    /// Stable owner proven by registration.
    #[must_use]
    pub fn owner(&self) -> &PluginId {
        &self.manifest.plugin
    }
    /// Generation of the active declaration.
    #[must_use]
    pub fn generation(&self) -> GenerationLease {
        self.generation.clone()
    }
    /// Declared ceiling, never an operator grant.
    #[must_use]
    pub fn capabilities(&self) -> &BTreeSet<PluginCapability> {
        &self.manifest.capabilities
    }
    /// Whether this manifest declared a specific capability.
    #[must_use]
    pub fn allows(&self, capability: PluginCapability) -> bool {
        self.capabilities().contains(&capability)
    }
    /// Execute with host-authored capabilities scoped to this authenticated invocation.
    ///
    /// # Errors
    /// Retired generations or an action failure return a typed error.
    pub async fn run(self, ops: &dyn SessionOperations) -> Result<String, ExtensionError> {
        Ok(self.run_presented(ops).await?.message)
    }
    /// Run once and retain the structured response for further host validation.
    ///
    /// # Errors
    /// A retired generation or a failed action cannot produce a valid presentation.
    pub async fn run_presented(
        self,
        ops: &dyn SessionOperations,
    ) -> Result<norte_code_plugin_api::ActionOutput, ExtensionError> {
        if !self.generation.active() {
            return Err(ExtensionError::Revoked);
        }
        let result = self.action.present(&self.arguments, ops).await?;
        if !self.generation.active() {
            return Err(ExtensionError::Revoked);
        }
        Ok(result)
    }
}

impl PluginHostAdapter {
    /// Validate a command and bind its actual declaration to a generation. A legacy
    /// command with no scoped action returns None and receives no capability handle.
    ///
    /// # Errors
    /// Unknown, invalid or withdrawn commands do not get an invocation.
    pub fn prepare_action(
        &self,
        name: &str,
        arguments: &[String],
    ) -> Result<Option<PreparedAction>, CommandExecutionError> {
        let name = CommandName::new(name).map_err(|_| CommandExecutionError::UnknownCommand)?;
        let registry = self
            .registry
            .get()
            .ok_or(CommandExecutionError::UnknownCommand)?;
        let active = registry.current();
        let owner = active
            .plugins
            .command_owner(&active.commands, &name, arguments)?;
        let permit = active
            .permits
            .get(owner.name())
            .filter(|p| p.active())
            .ok_or(CommandExecutionError::UnknownCommand)?;
        let manifest = registry
            .inventory
            .manifests
            .get(owner.name())
            .ok_or(CommandExecutionError::UnknownCommand)?;
        let action = owner.read().session_action(&name);
        Ok(action.map(|action| PreparedAction {
            action,
            name,
            manifest: manifest.clone(),
            generation: GenerationLease::new(permit),
            arguments: arguments.to_vec(),
        }))
    }
}

impl PluginHostAdapter {
    /// Snapshot explicitly public, zero-argument state projections from the active generation.
    /// Registration grants no session access. No arguments, actions or executable selectors
    /// cross this boundary; consumers must still restrict operations to an authorized state read.
    #[must_use]
    pub fn public_state_reads(&self) -> Vec<PreparedAction> {
        let Some(registry) = self.registry.get() else {
            return Vec::new();
        };
        let active = registry.current();
        active
            .commands
            .commands()
            .filter(|entry| entry.spec.arguments.is_empty())
            .filter_map(|entry| {
                let name = entry.spec.name.as_str();
                let owner = registry.inventory.manifests.get(&entry.plugin)?;
                if owner
                    .contributions
                    .get(&format!("session.public-read.{name}"))
                    != Some(&norte_code_plugin_api::ContributionKind::Observation)
                    || !owner.capabilities.contains(&PluginCapability::ReadState)
                {
                    return None;
                }
                let lease = GenerationLease::new(active.permits.get(&entry.plugin)?);
                let action = self.prepare_action(name, &[]).ok()??;
                (action.owner() == &owner.plugin && lease.same_generation(&action.generation()))
                    .then_some(action)
            })
            .collect()
    }
}

impl PreparedAction {
    /// Run a public read using the already bound action, without any private presentation.
    /// # Errors
    /// Rejects non-observations, retired generations and unauthorized reads.
    pub async fn public_state_text(
        &self,
        ops: &dyn SessionOperations,
    ) -> Result<String, ExtensionError> {
        if !self.arguments.is_empty()
            || !self.generation.active()
            || !self.allows(PluginCapability::ReadState)
            || self
                .manifest
                .contributions
                .get(&format!("session.public-read.{}", self.name.as_str()))
                != Some(&norte_code_plugin_api::ContributionKind::Observation)
        {
            return Err(ExtensionError::Denied);
        }
        let result = self.action.run(&[], ops).await?;
        if !self.generation.active() {
            return Err(ExtensionError::Revoked);
        }
        Ok(result)
    }
}
