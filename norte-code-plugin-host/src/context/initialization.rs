//! Validate the startup manifest graph before any resident receives a live permit.
use super::{Arc, Inventory, Mutex, Permit, PluginHostAdapter, PoisonError, Registry, RwLock};
impl PluginHostAdapter {
    /// Install a complete, validated generation. Invalid candidates leave the existing graph untouched.
    ///
    /// # Errors
    /// Invalid declarations, dependencies, ambiguity or a conflicting startup are rejected before activation.
    pub fn try_install_plugins(
        &self,
        plugins: Arc<crate::Plugins>,
        widgets: &[norte_code_wire::plugin_widgets::WidgetRegistration],
        policy: &norte_code_wire::plugin_manifest::CompositionPolicy,
    ) -> Result<(), String> {
        self.try_install_distribution(
            plugins,
            widgets,
            policy,
            &super::BundledInventory::default(),
            None,
        )
    }

    /// Register trusted packaged origins together with the other resident plugins.
    ///
    /// # Errors
    /// Unknown, ambiguous or conflicting candidates are not made active.
    pub fn try_install_distribution(
        &self,
        plugins: Arc<crate::Plugins>,
        widgets: &[norte_code_wire::plugin_widgets::WidgetRegistration],
        policy: &norte_code_wire::plugin_manifest::CompositionPolicy,
        bundles: &super::BundledInventory,
        selection: Option<&super::BTreeSet<norte_code_wire::PluginId>>,
    ) -> Result<(), String> {
        if self.registry.get().is_some() {
            return Ok(());
        }
        let inventory = Inventory::new(plugins, widgets)?;
        let mut desired = inventory.manifests.keys().cloned().collect();
        bundles.validate(&inventory)?;
        bundles.select(&mut desired, selection)?;
        let resolved = inventory.resolve(&desired, policy)?;
        let pending = self
            .startup
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let permits = desired
            .iter()
            .map(|name| {
                let permit = pending
                    .get(name)
                    .cloned()
                    .unwrap_or_else(|| Permit::new(&self.transition));
                (name.clone(), permit)
            })
            .collect();
        let view = inventory.view(permits, resolved, policy, &self.transition)?;
        let epoch = self
            .transition
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        if self.registry.get().is_some() {
            return Ok(());
        }
        for permit in view.generation_permits() {
            permit.set(true);
        }
        self.registry
            .set(Registry {
                inventory,
                bundles: bundles.clone(),
                active: RwLock::new(Arc::new(view)),
                retired: Mutex::default(),
            })
            .map_err(|_| "plugin registry already installed".to_owned())?;
        drop(epoch);
        self.startup
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.revisions.send_modify(|r| {
            r.by_widget = widgets.iter().map(|entry| (entry.key.clone(), 0)).collect();
        });
        Ok(())
    }

    /// The validated active order and exclusive strategy choices, if installed.
    #[must_use]
    pub fn composition(&self) -> Option<norte_code_wire::plugin_manifest::ResolvedPlugins> {
        self.registry.get().map(|r| r.current().resolved.clone())
    }
}
