//! Active views of trusted resident plugins; a disk edit never loads native code.
use crate::{CommandRegistry, PluginTools, Plugins, identity::LibraryIdentity, plugins::Catalogue};
use norte::{AnyFunction, ToolContext, ToolOutput};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

/// Everything the service must replace together at one configuration revision.
#[derive(Debug, Clone, Default)]
pub struct PluginPublication {
    /// Functions and their declaring plugin.
    pub tools: PluginTools,
    /// Catalogue contributions, excluding the host's file catalogue.
    pub catalogue: Catalogue,
}
/// Native disk changes which the running process could not safely load.
#[derive(Debug, Clone, Default)]
pub struct PluginReloadReport {
    /// New or replaced, enabled libraries requiring a host restart.
    pub restart_required: Vec<String>,
}

#[derive(Default)]
pub(crate) struct Permit(AtomicBool, Arc<std::sync::RwLock<()>>);
impl Permit {
    pub fn new(epoch: &Arc<std::sync::RwLock<()>>) -> Arc<Self> {
        Arc::new(Self(AtomicBool::new(false), epoch.clone()))
    }
    pub fn active(&self) -> bool {
        let _epoch = self
            .1
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.0.load(Ordering::Acquire)
    }
    pub fn set(&self, on: bool) {
        self.0.store(on, Ordering::Release);
    }
}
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
    pub publication: PluginPublication,
}
pub(crate) struct Inventory {
    pub residents: Arc<Plugins>,
    pub libraries: BTreeMap<String, LibraryIdentity>,
    widgets: Vec<norte_code_wire::plugin_widgets::WidgetRegistration>,
    tools: Vec<(String, Arc<dyn AnyFunction>)>,
    catalogues: Vec<(String, Catalogue)>,
}
impl Inventory {
    pub fn new(
        residents: Arc<Plugins>,
        widgets: &[norte_code_wire::plugin_widgets::WidgetRegistration],
    ) -> Self {
        let libraries = crate::identity::identities()
            .into_iter()
            .filter(|(name, _)| residents.names().contains(&name.as_str()))
            .collect();
        let tools = residents.tools_named();
        let catalogues = residents
            .names()
            .into_iter()
            .map(|name| (name.to_owned(), residents.select(|p| p == name).catalogue()))
            .collect();
        Self {
            residents,
            widgets: widgets.to_vec(),
            libraries,
            tools,
            catalogues,
        }
    }
    pub fn view(&self, permits: BTreeMap<String, Arc<Permit>>) -> View {
        let plugins = self.residents.select(|name| permits.contains_key(name));
        let commands = plugins.command_registry();
        let mut tools = PluginTools::default();
        for (name, inner) in &self.tools {
            if let Some(permit) = permits.get(name) {
                tools.origins.insert(inner.name().to_owned(), name.clone());
                tools.functions.push(Arc::new(Function {
                    inner: inner.clone(),
                    permit: Arc::downgrade(permit),
                }));
            }
        }
        let catalogue = Catalogue::merge(
            self.catalogues
                .iter()
                .filter(|(owner, _)| permits.contains_key(owner))
                .map(|(_, offer)| offer.clone()),
        );
        View {
            plugins,
            widgets: self
                .widgets
                .iter()
                .filter(|w| permits.contains_key(&w.key.plugin))
                .cloned()
                .collect(),
            commands,
            permits,
            publication: PluginPublication { tools, catalogue },
        }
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
