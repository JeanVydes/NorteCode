//! The executable, not a resident manifest, attests which extensions it ships.
use super::{BTreeSet, Inventory, PluginHostAdapter, PluginPublication, PluginReloadReport};
use norte_code_wire::{PluginId, plugin_manifest::CompositionPolicy};

/// Trusted inventory supplied by the executable alongside its actual resident instances.
#[derive(Clone, Debug, Default)]
pub struct BundledInventory {
    /// Selectable packaged residents, including alternative implementations.
    pub available: BTreeSet<PluginId>,
    /// Selected when the operator has not configured a selection.
    pub defaults: BTreeSet<PluginId>,
}

impl BundledInventory {
    pub(super) fn validate(&self, inventory: &Inventory) -> Result<(), String> {
        if !self.defaults.is_subset(&self.available) {
            return Err("default bundle is not present in the host distribution".into());
        }
        for id in &self.available {
            if !inventory.manifests.contains_key(id.as_str())
                || inventory.libraries.contains_key(id.as_str())
            {
                return Err(format!("missing or ambiguous bundled extension: {id}"));
            }
        }
        Ok(())
    }

    pub(super) fn select(
        &self,
        desired: &mut BTreeSet<String>,
        selected: Option<&BTreeSet<PluginId>>,
    ) -> Result<(), String> {
        let selected = selected.unwrap_or(&self.defaults);
        if let Some(unknown) = selected.difference(&self.available).next() {
            return Err(format!("unknown bundled extension: {unknown}"));
        }
        desired.retain(|name| {
            let id = PluginId::new(name);
            !self.available.contains(&id) || selected.contains(&id)
        });
        Ok(())
    }
}

/// Whether a reload preserves the active packaged selection (disk administration), or
/// resolves the candidate's explicit selection, including None = executable defaults.
#[derive(Clone, Copy)]
pub(super) enum Selection<'a> {
    Current,
    Configured(Option<&'a BTreeSet<PluginId>>),
}

impl PluginHostAdapter {
    /// Atomically validate the installed and configured packaged sets, then publish both.
    ///
    /// # Errors
    /// Unknown IDs, absent dependencies, conflicting registrations and a rejected host
    /// update leave the currently selected graph in place.
    pub fn prepare_distribution<P>(
        &self,
        policy: &CompositionPolicy,
        selection: Option<&BTreeSet<PluginId>>,
        prepare: impl FnOnce(&PluginPublication) -> Result<P, String>,
    ) -> Result<PluginReloadReport, String>
    where
        P: FnOnce() -> Result<(), String>,
    {
        self.prepare_using(
            &crate::installer::installed_entries(),
            Some(policy),
            true,
            Selection::Configured(selection),
            prepare,
        )
    }
}
