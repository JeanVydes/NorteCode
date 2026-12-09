//! Loaded plugins and scoped widget invalidations.

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use norte_code_wire::plugin_widgets::{
    PluginSelection, PluginWidgetRequest, PluginWidgetSnapshot, Widget, WidgetKey,
    WidgetRegistration, WidgetUpdate,
};
use tokio::sync::watch;

use crate::{
    CommandExecutionError, CommandName, CommandOutput, CommandRegistry, PluginContext,
    PluginInvocation, Plugins,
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
    plugins: Arc<Plugins>,
    commands: CommandRegistry,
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
    session_resolver: Arc<std::sync::RwLock<Option<Arc<SessionResolver>>>>,
    steering: Arc<std::sync::RwLock<Option<Arc<SessionSteerer>>>>,
    session_reader: Arc<std::sync::RwLock<Option<Arc<SessionReader>>>>,
}

impl PluginHostAdapter {
    /// An adapter with no plugins installed yet.
    #[must_use]
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            registry: OnceLock::new(),
            revisions: Arc::new(watch::Sender::new(WidgetRevisions::default())),
            session_resolver: Arc::new(std::sync::RwLock::new(None)),
            steering: Arc::new(std::sync::RwLock::new(None)),
            session_reader: Arc::new(std::sync::RwLock::new(None)),
        })
    }

    /// The context one plugin gets: how to invalidate its widgets, steer a
    /// session, and read what a session is.
    #[must_use]
    pub fn context(&self, plugin: &str) -> PluginContext {
        let revisions = Arc::clone(&self.revisions);
        let session_resolver = Arc::clone(&self.session_resolver);
        let steering = Arc::clone(&self.steering);
        let plugin = plugin.to_owned();
        PluginContext::new(move |id| {
            let key = WidgetKey {
                plugin: plugin.clone(),
                widget: id.clone(),
            };
            revisions.send_if_modified(|state| state.invalidate(&key));
        })
        .with_steering(
            move |session| {
                session_resolver
                    .read()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .as_ref()
                    .and_then(|resolver| resolver(session))
            },
            move |session, text| {
                steering
                    .read()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .as_ref()
                    .is_some_and(|handler| handler(session, text))
            },
        )
    }

    /// The session operations the plugin context is given, if any.
    ///
    /// The closures are what the host can do; the plugin host knows nothing
    /// about the service that provides them.
    pub fn set_session_access(&self, access: SessionAccess) {
        *self
            .session_resolver
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(access.resolve);
        *self
            .session_reader
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(access.read);
        *self
            .steering
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(access.steer);
    }

    /// Installs the loaded plugins and the widgets they declare.
    pub fn install_plugins(&self, plugins: Arc<Plugins>, widgets: &[WidgetRegistration]) {
        self.revisions.send_modify(|revisions| {
            revisions.by_widget = widgets.iter().map(|entry| (entry.key.clone(), 0)).collect();
        });
        let _ = self.registry.set(Registry {
            commands: plugins.command_registry(),
            plugins,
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
            let plugins = Arc::clone(&registry.plugins);
            let session_reader = Arc::clone(&self.session_reader);
            tokio::task::spawn_blocking(move || widget_updates(&plugins, request, &session_reader))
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
            .ok_or(CommandExecutionError::UnknownCommand)?;
        registry
            .plugins
            .execute_command(&registry.commands, &name, arguments, invocation)
    }
}

async fn wait_for_revision(
    revisions: &mut watch::Receiver<WidgetRevisions>,
    request: &PluginWidgetRequest,
) -> u64 {
    let _ = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if request.after != Some(revisions.borrow_and_update().latest(&request.widgets))
                || revisions.changed().await.is_err()
            {
                break;
            }
        }
    })
    .await;
    // Read the revision before asking the plugins. An update that races with
    // evaluation will remain visible to the client's next request.
    revisions.borrow().latest(&request.widgets)
}

/// What the plugin is told about the session it acts on.
#[must_use]
pub fn invocation(selection: PluginSelection, view: SessionView) -> PluginInvocation {
    PluginInvocation {
        selection,
        title: view.title,
        context_usage: view.context_usage,
    }
}

fn widget_updates(
    plugins: &Plugins,
    request: PluginWidgetRequest,
    session_reader: &std::sync::RwLock<Option<Arc<SessionReader>>>,
) -> Vec<WidgetUpdate> {
    let view = request.selection.session.as_ref().and_then(|session| {
        let reader = session_reader
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()?;
        Some(reader(session))
    });
    let invocation = invocation(request.selection, view.unwrap_or_default());
    let mut bytes_left = MAX_WIDGET_RESPONSE_BYTES;
    request
        .widgets
        .into_iter()
        .filter_map(|key| {
            let mut view = plugins.widget(&key, &invocation)?;
            for widget in &mut view.content {
                if let Widget::Sparkline { samples, .. } = widget {
                    samples.retain(|value| value.is_finite());
                }
            }
            let update = WidgetUpdate { key, view };
            let bytes = serde_json::to_vec(&update).ok()?.len().saturating_add(1);
            bytes_left = bytes_left.checked_sub(bytes)?;
            Some(update)
        })
        .collect()
}

#[cfg(test)]
#[path = "../tests/unit/context.rs"]
mod tests;
