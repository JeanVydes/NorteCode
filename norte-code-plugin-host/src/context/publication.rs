//! Administrative changes prepare a candidate, then publish it without running new code.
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

    /// Match installed native files against the actual startup artifact, never load from disk.
    ///
    /// # Errors
    /// A rejected service publication leaves the previous live view intact.
    pub fn reconcile_installed(
        &self,
        publish: impl FnOnce(&PluginPublication) -> Result<(), String>,
    ) -> Result<PluginReloadReport, String> {
        self.reconcile_paths(&installed_entries(), publish)
    }
    fn reconcile_paths(
        &self,
        paths: &[std::path::PathBuf],
        publish: impl FnOnce(&PluginPublication) -> Result<(), String>,
    ) -> Result<PluginReloadReport, String> {
        let registry = self.registry.get().ok_or("plugin host not initialized")?;
        let mut retired = registry
            .retired
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut next_retired = retired.clone();
        let (desired, report) = registry.inventory.desired(paths, &mut next_retired);
        self.activate(registry, &desired, publish)?;
        *retired = next_retired;
        Ok(report)
    }
    fn activate(
        &self,
        registry: &Registry,
        desired: &BTreeSet<String>,
        publish: impl FnOnce(&PluginPublication) -> Result<(), String>,
    ) -> Result<(), String> {
        let old = registry.current();
        if old.permits.keys().eq(desired.iter()) {
            return Ok(());
        }
        let permits = desired
            .iter()
            .map(|name| {
                let permit = old.permits.get(name).cloned().unwrap_or_else(|| {
                    let p = Permit::new(&self.transition);
                    registry
                        .inventory
                        .residents
                        .rebind(name, self.bound_context(name, &p));
                    p
                });
                (name.clone(), permit)
            })
            .collect();
        let next = Arc::new(registry.inventory.view(permits));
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
        publish(&next.publication)?;
        for (name, permit) in &old.permits {
            if !desired.contains(name) {
                permit.set(false);
            }
        }
        for permit in next.permits.values() {
            permit.set(true);
        }
        *slot = next;
        self.revisions.send_modify(|state| {
            state.current = state.current.wrapping_add(1);
            state.by_widget = widgets
                .iter()
                .map(|w| (w.key.clone(), state.current))
                .collect();
        });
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
                .map(|(n, _)| n);
            row.tools.clear();
            row.widgets.clear();
            row.commands.clear();
            if let Some(owner) = owner.filter(|n| active.permits.contains_key(*n)) {
                row.tools = active
                    .publication
                    .tools
                    .origins
                    .iter()
                    .filter(|(_, o)| *o == owner)
                    .map(|(n, _)| n.clone())
                    .collect();
                row.widgets = widgets
                    .iter()
                    .filter(|w| w.key.plugin == *owner)
                    .cloned()
                    .collect();
                row.commands = active
                    .commands
                    .commands()
                    .filter(|c| c.plugin == *owner)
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
