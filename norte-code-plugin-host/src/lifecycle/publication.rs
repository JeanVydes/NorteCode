//! Resources derived from a single prospective registry view.
use super::{Arc, BTreeSet, Catalogue, GenerationLease, PluginManifest, PluginTools};
/// Atomic plugin configuration resources.
#[derive(Debug, Clone, Default)]
pub struct PluginPublication {
    /// Absent for an unknown/global strategy or catalog contribution. Otherwise profiles
    /// with configured fallback routes cannot be fixed-text workers even without grants.
    pub(super) fixed_text_exclusions: Option<BTreeSet<String>>,
    /// Functions and their declaring plugin.
    pub tools: PluginTools,
    /// Catalogue contributions, excluding the host's file catalogue.
    pub catalogue: Catalogue,
    /// Turn-bound tools from the same immutable registry view.
    pub scoped_tools: Vec<ScopedModelTool>,
}
/// Scoped model tool paired with the exact live owner and generation that declared it.
#[derive(Clone)]
pub struct ScopedModelTool {
    /// Manifest defining the contribution's capability ceiling.
    pub manifest: Arc<PluginManifest>,
    /// Tool declaration and implementation.
    pub tool: norte_code_plugin_api::SessionToolContribution,
    /// Generation checked again at every permitted effect.
    pub generation: GenerationLease,
}

impl std::fmt::Debug for ScopedModelTool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScopedModelTool")
            .field("tool", &self.tool)
            .finish_non_exhaustive()
    }
}

impl PluginPublication {
    /// Restrictive facts derived by the host from this prospective view, not live plugin callbacks.
    #[must_use]
    pub fn fixed_text_exclusions(&self) -> Option<BTreeSet<String>> {
        self.fixed_text_exclusions.clone()
    }
}
