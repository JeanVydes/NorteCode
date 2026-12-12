//! Active views of trusted resident plugins; a disk edit never loads native code.
use crate::{CommandRegistry, PluginTools, Plugins, identity::LibraryIdentity, plugins::Catalogue};
use norte::{AnyFunction, ToolContext, ToolOutput};
use norte_code_wire::plugin_manifest::{
    CompositionPolicy, PluginManifest, ResolvedPlugins, resolve,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::Arc,
};

/// Everything the service must replace together at one configuration revision.
#[derive(Debug, Clone, Default)]
pub struct PluginPublication {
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
    /// The manifest and composition designate this implementation as a strategy.
    pub selected_strategy: bool,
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

/// Native disk changes which the running process could not safely load.
#[derive(Debug, Clone, Default)]
pub struct PluginReloadReport {
    /// New or replaced, enabled libraries requiring a host restart.
    pub restart_required: Vec<String>,
}

mod generation;
pub(crate) use generation::Permit;
pub use generation::{EffectPermit, GenerationLease};
#[derive(Debug)]
struct Function {
    inner: Arc<dyn AnyFunction>,
    permit: std::sync::Weak<Permit>,
}
#[async_trait::async_trait]
impl AnyFunction for Function {
    fn name(&self) -> &str {
        self.inner.name()
    }
    fn description(&self) -> &str {
        self.inner.description()
    }
    fn parameters_schema(&self) -> &schemars::Schema {
        self.inner.parameters_schema()
    }
    fn kind(&self) -> norte::ToolKind {
        self.inner.kind()
    }
    fn declaration(&self) -> Option<serde_json::Value> {
        self.inner.declaration()
    }
    async fn execute(
        &self,
        context: &ToolContext,
        arguments: &serde_json::Value,
    ) -> norte::Result<ToolOutput> {
        if !self.permit.upgrade().is_some_and(|p| p.active()) {
            return Err(norte::Error::InvalidInput(
                "plugin tool instance is no longer active".into(),
            ));
        }
        self.inner.execute(context, arguments).await
    }
}

pub(crate) struct View {
    pub plugins: Plugins,
    pub commands: CommandRegistry,
    pub widgets: Vec<norte_code_wire::plugin_widgets::WidgetRegistration>,
    pub permits: BTreeMap<String, Arc<Permit>>,
    pub resolved: ResolvedPlugins,
    pub policy: CompositionPolicy,
    pub publication: PluginPublication,
}
pub(crate) struct Inventory {
    pub residents: Arc<Plugins>,
    pub manifests: BTreeMap<String, Arc<PluginManifest>>,
    pub libraries: BTreeMap<String, LibraryIdentity>,
    widgets: Vec<norte_code_wire::plugin_widgets::WidgetRegistration>,
    tools: Vec<(String, Arc<dyn AnyFunction>)>,
    catalogues: Vec<(String, Catalogue)>,
    scoped_tools: Vec<(String, norte_code_plugin_api::SessionToolContribution)>,
}
impl Inventory {
    pub fn new(
        residents: Arc<Plugins>,
        widgets: &[norte_code_wire::plugin_widgets::WidgetRegistration],
    ) -> Result<Self, String> {
        let manifests = residents.manifests()?;
        let libraries = crate::identity::identities()
            .into_iter()
            .filter(|(name, _)| residents.names().contains(&name.as_str()))
            .collect();
        let tools = residents.tools_named();
        let scoped_tools = residents.session_tools_named()?;
        let catalogues = residents
            .names()
            .into_iter()
            .map(|name| (name.to_owned(), residents.select(|p| p == name).catalogue()))
            .collect();
        Ok(Self {
            residents,
            manifests,
            widgets: widgets.to_vec(),
            libraries,
            tools,
            catalogues,
            scoped_tools,
        })
    }
    pub fn resolve(
        &self,
        desired: &BTreeSet<String>,
        policy: &CompositionPolicy,
    ) -> Result<ResolvedPlugins, String> {
        resolve(
            self.manifests
                .iter()
                .filter(|(owner, _)| desired.contains(*owner))
                .map(|(_, manifest)| manifest.as_ref()),
            policy,
        )
        .map_err(|e| e.to_string())
    }

    pub fn view(
        &self,
        permits: BTreeMap<String, Arc<Permit>>,
        resolved: ResolvedPlugins,
        policy: &CompositionPolicy,
    ) -> Result<View, String> {
        let plugins = self.residents.ordered(&resolved.order);
        let commands = plugins.command_registry();
        if let Some(error) = &commands.first_error {
            return Err(error.to_string());
        }
        let mut tools = PluginTools::default();
        let mut offers = Vec::new();
        let mut scoped_tools = Vec::new();
        let mut names = BTreeSet::new();
        let mut widgets = Vec::new();
        for owner in &resolved.order {
            let name = owner.as_str();
            let permit = permits
                .get(name)
                .ok_or_else(|| format!("inactive plugin: {name}"))?;
            for (_, inner) in self.tools.iter().filter(|(id, _)| id == name) {
                if !names.insert(inner.name()) {
                    return Err(format!("ambiguous plugin tool: {}", inner.name()));
                }
                tools
                    .origins
                    .insert(inner.name().to_owned(), name.to_owned());
                tools.functions.push(Arc::new(Function {
                    inner: inner.clone(),
                    permit: Arc::downgrade(permit),
                }));
            }
            for (_, tool) in self.scoped_tools.iter().filter(|(id, _)| id == name) {
                let manifest = self
                    .manifests
                    .get(name)
                    .ok_or_else(|| format!("missing plugin manifest: {name}"))?;
                if !manifest
                    .capabilities
                    .contains(&norte_code_plugin_api::PluginCapability::RunSessionTool)
                {
                    return Err(format!(
                        "model tool missing its manifest capability: {name}"
                    ));
                }
                let key = norte_code_wire::plugin_manifest::tool_strategy(tool.name.as_str());
                let selected_strategy = match resolved.strategies.get(&key) {
                    Some(selected) if selected == owner => policy.strategies.contains_key(&key),
                    Some(_) => continue,
                    None => false,
                };
                if !names.insert(tool.name.as_str()) {
                    return Err(format!("ambiguous plugin tool: {}", tool.name));
                }
                scoped_tools.push(ScopedModelTool {
                    manifest: manifest.clone(),
                    tool: tool.clone(),
                    selected_strategy,
                    generation: GenerationLease::new(permit),
                });
            }
            offers.extend(
                self.catalogues
                    .iter()
                    .filter(|(id, _)| id == name)
                    .map(|(_, c)| c.clone()),
            );
            widgets.extend(
                self.widgets
                    .iter()
                    .filter(|w| w.key.plugin == name)
                    .cloned(),
            );
        }
        let catalogue = Catalogue::merge(offers);
        Ok(View {
            plugins,
            widgets,
            resolved,
            policy: policy.clone(),
            commands,
            permits,
            publication: PluginPublication {
                tools,
                catalogue,
                scoped_tools,
            },
        })
    }

    pub fn desired(
        &self,
        paths: &[PathBuf],
        retired: &mut BTreeSet<String>,
    ) -> (BTreeSet<String>, PluginReloadReport) {
        let mut desired: BTreeSet<_> = self
            .residents
            .names()
            .into_iter()
            .map(str::to_owned)
            .collect();
        let mut restart = BTreeSet::new();
        let mut known = BTreeSet::new();
        for (owner, identity) in &self.libraries {
            let filename = &identity.file;
            known.insert(filename.as_str());
            let enabled = paths
                .iter()
                .find(|p| p.file_name().is_some_and(|f| f == filename.as_str()));
            let off = format!("{filename}.disabled");
            let disabled = paths
                .iter()
                .find(|p| p.file_name().is_some_and(|f| f == off.as_str()));
            let matches = enabled.or(disabled).is_some_and(|path| {
                identity.hash.is_some() && identity.hash == crate::identity::digest(path)
            });
            if !matches || (enabled.is_some() && disabled.is_some()) {
                retired.insert(owner.clone());
            }
            if retired.contains(owner) || enabled.is_none() {
                desired.remove(owner);
            }
            if retired.contains(owner) && enabled.is_some() {
                restart.insert(filename.clone());
            }
        }
        for path in paths {
            let file = path
                .file_name()
                .and_then(|f| f.to_str())
                .unwrap_or_default();
            if !file.ends_with(".disabled") && !known.contains(file) {
                restart.insert(file.to_owned());
            }
        }
        (
            desired,
            PluginReloadReport {
                restart_required: restart
                    .into_iter()
                    .map(|file| {
                        Path::new(&file)
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .unwrap_or(&file)
                            .to_owned()
                    })
                    .collect(),
            },
        )
    }
}
