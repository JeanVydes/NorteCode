//! Administrative changes prepare a candidate, then publish it without running new code.
use super::distribution::Selection;
use super::{
    Arc, BTreeSet, Permit, PluginHostAdapter, PluginPublication, PluginReloadReport, PoisonError,
    Registry,
};
use crate::installer::installed_entries;

impl PluginHostAdapter {
    /// Serializes the filesystem administration and the subsequent live reconciliation.
    pub async fn administration(&self) -> tokio::sync::OwnedMutexGuard<()> {
        self.admin.clone().lock_owned().await
    }

    /// Current tools and catalogue from the very same view as commands and widgets.
    #[must_use]
    pub fn initial_publication(&self) -> PluginPublication {
        self.registry
            .get()
            .map(|r| r.current().publication.clone())
            .unwrap_or_default()
    }

    /// Clone only the current scoped model tool offers, not the catalogue or other resources.
    #[must_use]
    pub fn scoped_model_tools(&self) -> Vec<crate::lifecycle::ScopedModelTool> {
        self.registry
            .get()
            .map(|r| r.current().publication.scoped_tools.clone())
            .unwrap_or_default()
    }

    /// Match installed native files against the actual startup artifact, never load from disk.
    ///
    /// # Errors
    /// A rejected service publication leaves the previous live view intact.
    pub fn reconcile_installed(
        &self,
        publish: impl FnOnce(&PluginPublication) -> Result<(), String>,
    ) -> Result<PluginReloadReport, String> {
        self.reconcile_using(&installed_entries(), None, false, publish)
    }
    /// Prepare and atomically publish the installed set with the operator's composition policy.
    ///
    /// # Errors
    /// A rejected graph, busy retirement or failed service publication preserves the current view.
    pub fn reconcile_composition(
        &self,
        policy: &norte_code_wire::plugin_manifest::CompositionPolicy,
        publish: impl FnOnce(&PluginPublication) -> Result<(), String>,
    ) -> Result<PluginReloadReport, String> {
        self.reconcile_with(&installed_entries(), policy, publish)
    }
    /// Commit an operator configuration with the registry, even when policy or
    /// resolved order is unchanged. A new profile could change an operation grant.
    ///
    /// # Errors
    /// A stale or failed callback, invalid graph or in-flight final effect leaves the
    /// old generation and its grants intact.
    pub fn reconcile_configuration(
        &self,
        policy: &norte_code_wire::plugin_manifest::CompositionPolicy,
        publish: impl FnOnce(&PluginPublication) -> Result<(), String>,
    ) -> Result<PluginReloadReport, String> {
        self.reconcile_using(&installed_entries(), Some(policy), true, publish)
    }
    /// Prepare host routing and catalogue outside publication locks. Only the returned
    /// compare-and-commit operation runs inside the generation transition.
    ///
    /// # Errors
    /// Neither a failed preparation nor a rejected final commit replaces the active generation.
    pub fn prepare_configuration<P>(
        &self,
        policy: &norte_code_wire::plugin_manifest::CompositionPolicy,
        prepare: impl FnOnce(&PluginPublication) -> Result<P, String>,
    ) -> Result<PluginReloadReport, String>
    where
        P: FnOnce() -> Result<(), String>,
    {
        self.prepare_using(
            &installed_entries(),
            Some(policy),
            true,
            Selection::Current,
            prepare,
        )
    }
    #[cfg(test)]
    fn reconcile_paths(
        &self,
        paths: &[std::path::PathBuf],
        publish: impl FnOnce(&PluginPublication) -> Result<(), String>,
    ) -> Result<PluginReloadReport, String> {
        self.reconcile_with(paths, &Default::default(), publish)
    }
    fn reconcile_with(
        &self,
        paths: &[std::path::PathBuf],
        policy: &norte_code_wire::plugin_manifest::CompositionPolicy,
        publish: impl FnOnce(&PluginPublication) -> Result<(), String>,
    ) -> Result<PluginReloadReport, String> {
        self.reconcile_using(paths, Some(policy), false, publish)
    }

    fn reconcile_using(
        &self,
        paths: &[std::path::PathBuf],
        candidate: Option<&norte_code_wire::plugin_manifest::CompositionPolicy>,
        renew: bool,
        publish: impl FnOnce(&PluginPublication) -> Result<(), String>,
    ) -> Result<PluginReloadReport, String> {
        self.prepare_using(paths, candidate, renew, Selection::Current, |value| {
            let publication = value.clone();
            Ok(move || publish(&publication))
        })
    }
    pub(super) fn prepare_using<P>(
        &self,
        paths: &[std::path::PathBuf],
        candidate: Option<&norte_code_wire::plugin_manifest::CompositionPolicy>,
        renew: bool,
        selection: Selection<'_>,
        prepare: impl FnOnce(&PluginPublication) -> Result<P, String>,
    ) -> Result<PluginReloadReport, String>
    where
        P: FnOnce() -> Result<(), String>,
    {
        let registry = self.registry.get().ok_or("plugin host not initialized")?;
        let mut retired = registry
            .retired
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut next_retired = retired.clone();
        let (mut desired, report) = registry.inventory.desired(paths, &mut next_retired);
        let active = registry.current();
        match selection {
            Selection::Configured(selected) => registry.bundles.select(&mut desired, selected)?,
            Selection::Current => desired.retain(|name| {
                !registry
                    .bundles
                    .available
                    .contains(&norte_code_wire::PluginId::new(name))
                    || active.permits.contains_key(name)
            }),
        }
        self.activate(
            registry,
            &desired,
            candidate.unwrap_or(&active.policy),
            renew,
            prepare,
        )?;
        *retired = next_retired;
        Ok(report)
    }
    fn activate<P>(
        &self,
        registry: &Registry,
        desired: &BTreeSet<String>,
        policy: &norte_code_wire::plugin_manifest::CompositionPolicy,
        renew: bool,
        prepare: impl FnOnce(&PluginPublication) -> Result<P, String>,
    ) -> Result<(), String>
    where
        P: FnOnce() -> Result<(), String>,
    {
        let old = registry.current();
        let resolved = registry.inventory.resolve(desired, policy)?;
        if !renew && old.resolved == resolved && &old.policy == policy {
            return Ok(());
        }
        // A change in resolved order or selected strategy also replaces the generation
        // for retained names. A dismissed action cannot use a newly selected strategy.
        let permits = desired
            .iter()
            .map(|name| (name.clone(), Permit::new(&self.transition)))
            .collect();
        let next = Arc::new(registry.inventory.view(permits, resolved, policy)?);
        let commit = prepare(&next.publication)?;
        let widgets = next.widgets.clone();
        let mut slot = registry
            .active
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        // Old tool handles and plugin callbacks must not slip between service
        // publication and revocation. No native callback runs inside this section.
        let _epoch = self
            .transition
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        if old.permits.values().any(|permit| permit.busy()) {
            return Err(
                "plugin retirement busy: a previously admitted effect is committing; retry".into(),
            );
        }
        commit()?;
        for permit in old.permits.values() {
            permit.set(false);
        }
        for permit in next.permits.values() {
            permit.set(true);
        }
        *slot = next.clone();
        self.revisions.send_modify(|state| {
            state.current = state.current.wrapping_add(1);
            state.by_widget = widgets
                .iter()
                .map(|w| (w.key.clone(), state.current))
                .collect();
        });
        drop(_epoch);
        drop(slot);
        for (name, permit) in &next.permits {
            registry
                .inventory
                .residents
                .rebind(name, self.bound_context(name, permit));
        }
        Ok(())
    }

    /// Disk installation/physical residency and *currently available* artifacts.
    #[must_use]
    pub fn plugin_info(&self) -> Vec<norte_code_wire::PluginInfo> {
        let mut rows = crate::plugin_info();
        let Some(registry) = self.registry.get() else {
            return rows;
        };
        let active = registry.current();
        rows.extend(registry.bundles.available.iter().map(|id| {
            let name = id.as_str().to_owned();
            let enabled = active.permits.contains_key(&name);
            norte_code_wire::PluginInfo {
                name,
                enabled,
                loaded: enabled,
                load_error: None,
                source: None,
                package: None,
                tools: Vec::new(),
                commands: Vec::new(),
                widgets: Vec::new(),
            }
        }));
        let widgets = &active.widgets;
        for row in &mut rows {
            let owner = registry
                .inventory
                .libraries
                .iter()
                .find(|(_, l)| {
                    std::path::Path::new(&l.file)
                        .file_stem()
                        .and_then(|f| f.to_str())
                        == Some(&row.name)
                })
                .map(|(n, _)| n.as_str())
                .or_else(|| {
                    registry
                        .bundles
                        .available
                        .get(&norte_code_wire::PluginId::new(&row.name))
                        .map(norte_code_wire::PluginId::as_str)
                });
            row.tools.clear();
            row.widgets.clear();
            row.commands.clear();
            if let Some(owner) = owner.filter(|n| active.permits.contains_key(*n)) {
                row.tools = active
                    .publication
                    .tools
                    .origins
                    .iter()
                    .filter(|(_, o)| o.as_str() == owner)
                    .map(|(n, _)| n.clone())
                    .chain(
                        active
                            .publication
                            .scoped_tools
                            .iter()
                            .filter(|offer| offer.manifest.plugin.as_str() == owner)
                            .map(|offer| offer.tool.name.as_str().to_owned()),
                    )
                    .collect();
                row.widgets = widgets
                    .iter()
                    .filter(|w| w.key.plugin == owner)
                    .cloned()
                    .collect();
                row.commands = active
                    .commands
                    .commands()
                    .filter(|c| c.plugin == owner)
                    .map(crate::offerings::command_info)
                    .collect();
            } else if row.enabled && row.load_error.is_none() {
                row.load_error = Some("restart required to load this native plugin".to_owned());
            }
        }
        rows
    }
}

#[cfg(test)]
#[path = "../../tests/unit/lifecycle.rs"]
mod tests;

#[cfg(test)]
#[path = "../../tests/unit/scoped.rs"]
mod scoped_tests;
