//! Loaded plugins and scoped widget invalidations.

use crate::lifecycle::{Inventory, Permit, PluginPublication, PluginReloadReport, View};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, RwLock};
use std::time::Duration;

use norte_code_wire::plugin_widgets::{
    PluginSelection, PluginWidgetRequest, PluginWidgetSnapshot, Widget, WidgetKey,
    WidgetRegistration, WidgetUpdate,
};
use tokio::sync::watch;

use crate::{
    CommandExecutionError, CommandName, CommandOutput, PluginContext, PluginInvocation, Plugins,
};

const MAX_SUBSCRIBED_WIDGETS: usize = 64;
const MAX_WIDGET_RESPONSE_BYTES: usize = 64 * 1024;

/// What a widget may read about the session it is drawn for.
///
/// The plugin host owns no session state: a host that can answer these
/// questions installs the answers at startup, and a host that cannot leaves
/// them empty.
#[derive(Clone, Debug, Default)]
pub struct SessionView {
    /// The session's title, when one is set.
    pub title: Option<String>,
    /// How much of its model's context the session is using.
    pub context_usage: norte_code_wire::ContextUsage,
}

type SessionResolver =
    dyn Fn(norte::SessionId) -> Option<norte_code_wire::SessionKey> + Send + Sync;
type SessionSteerer = dyn Fn(norte_code_wire::SessionKey, String) -> bool + Send + Sync;
type SessionReader = dyn Fn(&norte_code_wire::SessionKey) -> SessionView + Send + Sync;

/// The three session operations a plugin may reach, as three closures.
///
/// It is the whole surface: a plugin can name a session, read what a widget
/// shows about it, and steer text into it. Nothing else of the host is
/// reachable from here, which is what keeps this a capability set and not a
/// second way to hold the service.
pub struct SessionAccess {
    resolve: Arc<SessionResolver>,
    read: Arc<SessionReader>,
    steer: Arc<SessionSteerer>,
}

impl SessionAccess {
    /// Builds the access from what the host can do, each as its own closure.
    pub fn new(
        resolve: impl Fn(norte::SessionId) -> Option<norte_code_wire::SessionKey>
        + Send
        + Sync
        + 'static,
        read: impl Fn(&norte_code_wire::SessionKey) -> SessionView + Send + Sync + 'static,
        steer: impl Fn(norte_code_wire::SessionKey, String) -> bool + Send + Sync + 'static,
    ) -> Self {
        Self {
            resolve: Arc::new(resolve),
            read: Arc::new(read),
            steer: Arc::new(steer),
        }
    }
}

struct Registry {
    inventory: Inventory,
    active: RwLock<Arc<View>>,
    retired: Mutex<BTreeSet<String>>,
}
impl Registry {
    fn current(&self) -> Arc<View> {
        self.active
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}
#[derive(Default)]
struct WidgetRevisions {
    current: u64,
    by_widget: BTreeMap<WidgetKey, u64>,
}

impl WidgetRevisions {
    fn invalidate(&mut self, key: &WidgetKey) -> bool {
        let Some(revision) = self.by_widget.get_mut(key) else {
            return false;
        };
        self.current = self.current.wrapping_add(1);
        *revision = self.current;
        true
    }

    fn latest(&self, keys: &[WidgetKey]) -> u64 {
        keys.iter()
            .filter_map(|key| self.by_widget.get(key).copied())
            .max()
            .unwrap_or_default()
    }
}

/// The adapter between the plugin ABI and the running host.
pub struct PluginHostAdapter {
    registry: OnceLock<Registry>,
    revisions: Arc<watch::Sender<WidgetRevisions>>,
    startup: Mutex<BTreeMap<String, Arc<Permit>>>,
    transition: Arc<RwLock<()>>,
    admin: Arc<tokio::sync::Mutex<()>>,
    sessions: Arc<RwLock<Option<Arc<SessionAccess>>>>,
}

impl PluginHostAdapter {
    /// An adapter with no plugins installed yet.
    #[must_use]
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            registry: OnceLock::new(),
            startup: Mutex::default(),
            transition: Arc::default(),
            admin: Arc::default(),
            revisions: Arc::new(watch::Sender::new(WidgetRevisions::default())),
            sessions: Arc::new(RwLock::default()),
        })
    }

    /// The context one plugin gets: how to invalidate its widgets, steer a
    /// session, and read what a session is.
    #[must_use]
    pub fn context(&self, plugin: &str) -> PluginContext {
        let permit = self.registry.get().map_or_else(
            || {
                self.startup
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .entry(plugin.to_owned())
                    .or_insert_with(|| Permit::new(&self.transition))
                    .clone()
            },
            |r| r.current().permits.get(plugin).cloned().unwrap_or_default(),
        );
        self.bound_context(plugin, &permit)
    }
    fn bound_context(&self, plugin: &str, permit: &Arc<Permit>) -> PluginContext {
        let widget = Arc::downgrade(permit);
        let resolve = widget.clone();
        let steer = widget.clone();
        let revisions = Arc::clone(&self.revisions);
        let resolver = Arc::clone(&self.sessions);
        let steering = Arc::clone(&self.sessions);
        let plugin = plugin.to_owned();
        PluginContext::new(move |id| {
            if !widget.upgrade().is_some_and(|p| p.active()) {
                return;
            }
            let key = WidgetKey {
                plugin: plugin.clone(),
                widget: id.clone(),
            };
            revisions.send_if_modified(|state| state.invalidate(&key));
        })
        .with_steering(
            move |session| {
                resolve
                    .upgrade()
                    .filter(|p| p.active())
                    .and_then(|_| session_access(&resolver))
                    .and_then(|caps| (caps.resolve)(session))
            },
            move |session, text| {
                steer.upgrade().is_some_and(|p| p.active())
                    && session_access(&steering).is_some_and(|caps| (caps.steer)(session, text))
            },
        )
    }

    /// The session operations the plugin context is given, if any.
    ///
    /// The closures are what the host can do; the plugin host knows nothing
    /// about the service that provides them.
    pub fn set_session_access(&self, access: SessionAccess) {
        *self
            .sessions
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Arc::new(access));
    }

    /// Installs the loaded plugins and the widgets they declare.
    pub fn install_plugins(&self, plugins: Arc<Plugins>, widgets: &[WidgetRegistration]) {
        self.registry.get_or_init(|| {
            self.revisions.send_modify(|revisions| {
                revisions.by_widget = widgets.iter().map(|entry| (entry.key.clone(), 0)).collect();
            });
            let inventory = Inventory::new(plugins, widgets);
            let mut pending = self.startup.lock().unwrap_or_else(PoisonError::into_inner);
            let permits = inventory
                .residents
                .names()
                .into_iter()
                .map(|name| {
                    let permit = pending
                        .remove(name)
                        .unwrap_or_else(|| Permit::new(&self.transition));
                    permit.set(true);
                    (name.to_owned(), permit)
                })
                .collect();
            let active = RwLock::new(Arc::new(inventory.view(permits)));
            Registry {
                inventory,
                active,
                retired: Mutex::default(),
            }
        });
    }

    /// The widget values a client asked for, after waiting for a change.
    pub async fn widgets(&self, mut request: PluginWidgetRequest) -> PluginWidgetSnapshot {
        request.widgets.truncate(MAX_SUBSCRIBED_WIDGETS);
        let mut revisions = self.revisions.subscribe();
        {
            let state = revisions.borrow();
            let mut seen = std::collections::BTreeSet::new();
            request
                .widgets
                .retain(|key| state.by_widget.contains_key(key) && seen.insert(key.clone()));
        }
        let revision = wait_for_revision(&mut revisions, &request).await;
        let updates = if let Some(registry) = self.registry.get() {
            let view = registry.current();
            let access = session_access(&self.sessions);
            tokio::task::spawn_blocking(move || widget_updates(&view, request, access.as_deref()))
                .await
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        PluginWidgetSnapshot { revision, updates }
    }

    /// Runs one plugin command.
    ///
    /// # Errors
    ///
    /// Returns [`CommandExecutionError`] when no plugin declares the command
    /// or the plugin itself fails.
    pub fn execute_command(
        &self,
        name: &str,
        arguments: &[String],
        invocation: Option<&PluginInvocation>,
    ) -> Result<CommandOutput, CommandExecutionError> {
        let name =
            CommandName::new(name.to_owned()).map_err(|_| CommandExecutionError::UnknownCommand)?;
        let registry = self
            .registry
            .get()
            .ok_or(CommandExecutionError::UnknownCommand)?
            .current();
        let owner = registry
            .commands
            .get(&name)
            .ok_or(CommandExecutionError::UnknownCommand)?;
        if !registry
            .permits
            .get(&owner.plugin)
            .is_some_and(|permit| permit.active())
        {
            return Err(CommandExecutionError::UnknownCommand);
        }
        registry
            .plugins
            .execute_command(&registry.commands, &name, arguments, invocation)
    }
}

mod widgets;
pub use widgets::invocation;
use widgets::{session_access, wait_for_revision, widget_updates};
#[cfg(test)]
#[path = "../tests/unit/context.rs"]
mod tests;

mod publication;
