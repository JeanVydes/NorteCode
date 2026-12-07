//! The client-visible state of one attached session.
//!
//! The view reads this; only the client layer mutates it. Everything here
//! is plain data, free of any notion of terminal or layout.

use crate::context::ContextUsage;
use crate::diff::DiffMode;
use crate::theme::{ThemeCatalog, ThemeChoice, ThemeKind};
use crate::ui::RailPosition;
use norte_code_wire::SessionSummary;
use norte_code_wire::plugin_widgets::PluginSelection;

/// Where the active turn is.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TurnState {
    /// Nothing is being produced.
    #[default]
    Idle,
    /// A turn is being dispatched to the server.
    Connecting,
    /// The server is thinking.
    Thinking,
    /// A turn is streaming in.
    Streaming,
    /// The turn is running a tool call.
    RunningTool,
    /// The host is waiting for an approval.
    AwaitingApproval,
    /// The context is being compacted.
    Compacting,
    /// A transient failure is being retried.
    Retrying,
}

impl TurnState {
    /// The word the header, the tab and the stream's footer show.
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Idle => "ready",
            Self::Connecting => "connecting",
            Self::Thinking => "thinking",
            Self::Streaming => "responding",
            Self::RunningTool => "running a tool",
            Self::AwaitingApproval => "waiting for approval",
            Self::Compacting => "compacting",
            Self::Retrying => "retrying",
        }
    }

    /// Whether the turn is doing something, so a stop or a detach applies.
    pub(crate) const fn is_active(self) -> bool {
        !matches!(self, Self::Idle)
    }
}

/// Where the connection to the raep server stands.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SessionAttachmentState {
    /// Never attached, or attachment was torn down.
    Disconnected,
    /// Attaching now; no messages will flow until this resolves.
    Connecting,
    /// Connected and ready; the first session will be created on first send.
    Ready,
    /// Attached and streaming.
    Attached,
    /// The attach attempt failed; a reason is shown instead of the chat.
    Failed {
        /// What went wrong, in words a person can act on.
        reason: String,
    },
}

impl ReasoningLevel {
    /// The label shown in the config page.
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
        }
    }

    /// Read the label the selector reports.
    #[cfg(test)]
    pub(crate) fn from_label(label: &str) -> Option<Self> {
        match label {
            "auto" => Some(Self::Auto),
            "low" => Some(Self::Low),
            "medium" => Some(Self::Medium),
            "high" => Some(Self::High),
            _ => None,
        }
    }

    /// The next level in the cycle.
    pub(crate) const fn next(self) -> Self {
        match self {
            Self::Auto => Self::Low,
            Self::Low => Self::Medium,
            Self::Medium => Self::High,
            Self::High => Self::Auto,
        }
    }
}

/// The default reasoning effort preference.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ReasoningLevel {
    /// Let the model decide.
    Auto,
    /// Low effort.
    Low,
    /// Medium effort.
    Medium,
    /// High effort.
    High,
}

impl SendMode {
    /// The label shown in the config page.
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Steer => "steer",
            Self::Queue => "queue",
            Self::Interrupt => "interrupt",
            Self::Reject => "reject",
        }
    }

    /// Read the label the selector reports.
    pub(crate) fn from_label(label: &str) -> Option<Self> {
        match label {
            "steer" => Some(Self::Steer),
            "queue" => Some(Self::Queue),
            "interrupt" => Some(Self::Interrupt),
            "reject" => Some(Self::Reject),
            _ => None,
        }
    }

    /// The next mode in the cycle.
    pub(crate) const fn next(self) -> Self {
        match self {
            Self::Steer => Self::Queue,
            Self::Queue => Self::Interrupt,
            Self::Interrupt => Self::Reject,
            Self::Reject => Self::Steer,
        }
    }

    /// Every mode, in selector order.
    pub(crate) const ALL: [Self; 4] = [Self::Steer, Self::Queue, Self::Interrupt, Self::Reject];
}

/// What to do with a message sent while a turn is running.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SendMode {
    /// Steer the running turn.
    Steer,
    /// Wait behind the running turn.
    Queue,
    /// Cancel the running turn, then run the message.
    Interrupt,
    /// Refuse to send while a turn is running.
    Reject,
}

/// Whether the floating performance overlay is shown.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum DebugOverlayMode {
    /// No overlay.
    #[default]
    Off,
    /// Show frame, event and memory metrics.
    On,
}

impl DebugOverlayMode {
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::On => "on",
        }
    }

    pub(crate) const fn next(self) -> Self {
        match self {
            Self::Off => Self::On,
            Self::On => Self::Off,
        }
    }

    pub(crate) const fn enabled(self) -> bool {
        matches!(self, Self::On)
    }
}

impl From<bool> for DebugOverlayMode {
    fn from(enabled: bool) -> Self {
        if enabled { Self::On } else { Self::Off }
    }
}

/// The preferences the client keeps across sessions.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Preferences {
    /// Which theme to paint, built-in or configured.
    pub(crate) theme: ThemeChoice,
    /// Every theme the interface can paint with.
    pub(crate) catalog: ThemeCatalog,
    /// Reasoning effort, sent with every turn.
    pub(crate) reasoning: ReasoningLevel,
    /// What to do with a message sent while a turn is running.
    pub(crate) send_mode: SendMode,
    /// How edit diffs are drawn.
    pub(crate) diff_mode: DiffMode,
    /// Where the session rail sits relative to the stream.
    pub(crate) rail_position: RailPosition,
    /// Whether the floating performance overlay is shown.
    pub(crate) debug: DebugOverlayMode,
    /// Whether tool result panels start expanded.
    pub(crate) show_tool_output: bool,
    /// Whether non-text activity is grouped in expandable blocks.
    pub(crate) tool_verbosity: bool,
    /// Shared chart shading density.
    pub(crate) chart_density: u8,
    /// Chart contrast in quarter steps.
    pub(crate) chart_contrast: u8,
    /// Dot size ordinal: small, medium, large.
    pub(crate) chart_dot_size: u8,
}

/// The turn the host is running, when known.
#[derive(Debug, Default, Clone)]
pub(crate) struct ActiveTurn {
    /// The turn id the host assigned.
    pub(crate) id: String,
}

/// The tab id used for the session that has not been created yet.
pub(crate) const DRAFT_TAB_ID: &str = "draft";

/// The state the interface reads from.
///
/// Only what is shared by every conversation lives here. Anything that
/// describes one conversation sits in [`SessionScopedState`], because the
/// interface is meant to hold more than one.
pub(crate) struct UiModel {
    /// The preferences kept across sessions.
    pub(crate) preferences: Preferences,
    /// The state of every session, and which one is focused.
    pub(crate) registry: crate::session_registry::SessionRegistry,
    /// Each session's conversation, so switching tabs keeps the draft.
    pub(crate) workspace: crate::session_workspace::SessionWorkspace,
    /// The sessions the host listed.
    pub(crate) sessions: Vec<SessionSummary>,
    /// The model catalogue of the attached server.
    pub(crate) models: Vec<norte_code_wire::ModelInfo>,
    /// Fleet telemetry shared with the views.
    pub(crate) telemetry: Option<crate::shared_telemetry::SharedTelemetry>,
    /// Session rollups computed once for each telemetry report.
    pub(crate) telemetry_usage: crate::session_stats::SharedUsage,
    /// Installed plugins.
    pub(crate) plugins: Vec<norte_code_client::PluginSummary>,
    /// The catalogue detail for the HOST view.
    pub(crate) catalog: Option<norte_code_client::CatalogDetail>,
    /// The agents the server reported.
    pub(crate) agents: Vec<norte_code_wire::AgentSummary>,
    /// What the server says about itself.
    pub(crate) server_info: Option<norte_code_client::ServerInfo>,
    /// The liveness probe answer.
    pub(crate) liveness: Option<norte_code_client::Liveness>,
    /// The readiness probe answer.
    pub(crate) readiness: Option<norte_code_client::Readiness>,
    /// The tenant's quota report.
    pub(crate) quota: Option<norte_code_wire::QuotaReport>,
    /// The configured service URL, shown as the host address.
    pub(crate) service_url: String,
    /// The fleet-wide cost total, when the providers report one.
    pub(crate) cost: Option<norte_code_client::CostReport>,
    /// Which tab is showing.
    pub(crate) tab: Tab,
    /// A plugin operation in flight, when one is.
    pub(crate) plugin_job: Option<PluginJob>,
}

/// A plugin operation the host is running right now.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
pub(crate) struct PluginJob {
    /// The operation: `install`, `update` or `remove`.
    pub(crate) operation: norte_code_wire::PluginProgressOperation,
    /// The step it reached.
    pub(crate) step: u64,
    /// How many steps the operation has.
    pub(crate) total: u64,
    /// What the step is doing, in a few words.
    pub(crate) stage: String,
}

/// The tabs of the interface.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize)]
pub(crate) enum Tab {
    /// The conversation.
    #[default]
    Chat,
    /// The sessions list.
    Sessions,
    /// The model catalogue.
    Models,
    /// The telemetry page.
    Telemetry,
    /// The settings page: host, agents, plugins and preferences.
    Settings,
}

impl Tab {
    /// Every tab, in display order.
    pub(crate) const ALL: [Self; 5] = [
        Self::Chat,
        Self::Sessions,
        Self::Models,
        Self::Telemetry,
        Self::Settings,
    ];

    /// The tab's position in display order.
    pub(crate) const fn index(self) -> usize {
        match self {
            Self::Chat => 0,
            Self::Sessions => 1,
            Self::Models => 2,
            Self::Telemetry => 3,
            Self::Settings => 4,
        }
    }

    /// Whether this tab has two lists that Tab switches between.
    pub(crate) const fn is_list_tab(self) -> bool {
        matches!(self, Self::Telemetry | Self::Settings)
    }

    /// Cycle to the next tab.
    #[must_use]
    pub(crate) const fn next(self) -> Self {
        match self {
            Self::Chat => Self::Sessions,
            Self::Sessions => Self::Models,
            Self::Models => Self::Telemetry,
            Self::Telemetry => Self::Settings,
            Self::Settings => Self::Chat,
        }
    }

    /// Cycle to the previous tab.
    #[must_use]
    pub(crate) const fn previous(self) -> Self {
        match self {
            Self::Chat => Self::Settings,
            Self::Sessions => Self::Chat,
            Self::Models => Self::Sessions,
            Self::Telemetry => Self::Models,
            Self::Settings => Self::Telemetry,
        }
    }

    /// The label shown in the tab bar.
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Chat => "Chat",
            Self::Sessions => "Sessions",
            Self::Models => "Models",
            Self::Telemetry => "Telemetry",
            Self::Settings => "Settings",
        }
    }

    /// A short label for narrow screens.
    pub(crate) const fn short_label(self) -> &'static str {
        match self {
            Self::Chat => "Chat",
            Self::Sessions => "Sess",
            Self::Models => "Models",
            Self::Telemetry => "Tele",
            Self::Settings => "Config",
        }
    }

    /// The tab for a digit, when one matches.
    pub(crate) const fn from_digit(digit: char) -> Option<Self> {
        match digit {
            '1' => Some(Self::Chat),
            '2' => Some(Self::Sessions),
            '3' => Some(Self::Models),
            '4' => Some(Self::Telemetry),
            '5' => Some(Self::Settings),
            _ => None,
        }
    }
}

impl UiModel {
    /// The context to show: reported usage, with the window filled from the
    /// active model when the host never sent session stats.
    pub(crate) fn effective_context(&self) -> ContextUsage {
        let mut usage = self.session().context;
        if usage.window.is_none() {
            usage.window = self
                .active_model_info()
                .and_then(|info| info.max_context)
                .filter(|window| *window > 0);
        }
        usage
    }

    /// The catalogue entry for the model the attached session is using.
    pub(crate) fn active_model_info(&self) -> Option<&norte_code_wire::ModelInfo> {
        let (provider, model) = self.effective_model_selection()?;
        self.models
            .iter()
            .find(|info| info.model == model && info.provider == provider)
            .or_else(|| self.models.iter().find(|info| info.model == model))
    }

    /// The effective reasoning label to show in the rail.
    pub(crate) fn thinking_mode(&self) -> String {
        let reasoning = self.session().reasoning.as_ref().or_else(|| {
            if self.session().key.is_none() {
                self.session().pending_reasoning.as_ref()
            } else {
                None
            }
        });
        reasoning.map_or_else(
            || {
                if self.session().key.is_some() {
                    "auto".to_owned()
                } else {
                    self.preferences.reasoning.label().to_owned()
                }
            },
            |reasoning| match reasoning {
                norte_code_wire::Reasoning::Automatic => "auto".to_owned(),
                norte_code_wire::Reasoning::Disabled => "off".to_owned(),
                norte_code_wire::Reasoning::Effort { effort } => effort.clone(),
                norte_code_wire::Reasoning::Budget { tokens } => format!("budget {tokens}"),
            },
        )
    }

    pub(crate) fn effective_debug_overlay(&self) -> DebugOverlayMode {
        self.session()
            .debug_override
            .unwrap_or(self.preferences.debug)
    }

    /// Which session's widgets should be polled right now.
    ///
    /// The focused session is polled, and so is any session that is working:
    /// those are the rails a reader can be looking at. A session that is only
    /// waiting keeps its last snapshot and resumes when it is focused again.
    pub(crate) fn plugin_watch_set(&self) -> crate::plugin_widgets::WatchSet {
        self.registry
            .ordered()
            .into_iter()
            .map(|key| {
                let focused = self.registry.focused() == Some(key);
                let working = self
                    .registry
                    .state(key)
                    .is_some_and(|state| state.turn != TurnState::Idle);
                crate::plugin_widgets::Watch {
                    session: key.clone(),
                    scope: (focused || working).then(|| self.scope_for(key)).flatten(),
                }
            })
            .collect()
    }

    /// The widget scope of one particular session, when it has one.
    fn scope_for(&self, key: &norte_code_wire::SessionKey) -> Option<crate::plugin_widgets::Scope> {
        if self.tab != Tab::Chat || self.preferences.rail_position == RailPosition::Hide {
            return None;
        }
        let state = self.registry.state(key)?;
        if !matches!(
            state.attachment,
            SessionAttachmentState::Ready | SessionAttachmentState::Attached
        ) {
            return None;
        }
        let widgets = self.watched_widgets();
        if widgets.is_empty() {
            return None;
        }
        let provider = state
            .provider
            .clone()
            .or_else(|| {
                state.model.as_ref().and_then(|model| {
                    self.models
                        .iter()
                        .find(|info| info.model == model.id)
                        .map(|info| info.provider.clone())
                })
            })
            .or_else(|| {
                self.default_agent_model()
                    .map(|(provider, _)| provider.to_owned())
            });
        Some(crate::plugin_widgets::Scope {
            selection: PluginSelection {
                session: Some(key.clone()),
                provider,
                model: state.model.as_ref().map(|model| model.id.clone()),
            },
            widgets,
        })
    }

    /// Every widget key declared by a loaded, enabled plugin.
    fn watched_widgets(&self) -> Vec<norte_code_wire::plugin_widgets::WidgetKey> {
        self.plugins
            .iter()
            .filter(|plugin| plugin.loaded && plugin.enabled)
            .flat_map(|plugin| plugin.widgets.iter().map(|widget| widget.key.clone()))
            .collect()
    }

    /// The widget scope of whatever session is on screen.
    pub(crate) fn plugin_widget_scope(&self) -> Option<crate::plugin_widgets::Scope> {
        self.registry.focused().and_then(|key| self.scope_for(key))
    }

    /// The provider and model for the active session or the next draft.
    pub(crate) fn effective_model_selection(&self) -> Option<(&str, &str)> {
        if let Some(model) = self.session().model.as_ref() {
            let provider = self
                .session()
                .provider
                .as_deref()
                .or_else(|| {
                    self.models
                        .iter()
                        .find(|info| info.model == model.id)
                        .map(|info| info.provider.as_str())
                })
                .or_else(|| self.default_agent_model().map(|(provider, _)| provider))?;
            return Some((provider, &model.id));
        }
        if let Some(selection) = self.session().pending_model.as_ref() {
            return Some((&selection.provider, &selection.model));
        }
        if self.session().key.is_some() {
            return None;
        }
        self.default_agent_model()
    }

    /// The id of the agent a session attaches as, for a row that names none.
    pub(crate) fn default_agent_id(&self) -> &str {
        self.server_info
            .as_ref()
            .map_or("norte-code", |info| info.default_agent.as_str())
    }

    fn default_agent_model(&self) -> Option<(&str, &str)> {
        let default_agent = &self.server_info.as_ref()?.default_agent;
        let agent = self
            .agents
            .iter()
            .find(|agent| &agent.id == default_agent)?;
        Some((
            agent.provider.as_ref()?.id.as_str(),
            agent.model.as_ref()?.id.as_str(),
        ))
    }

    /// The focused session's state, or a detached one when nothing is focused.
    ///
    /// Callers that only care about the conversation on screen read this. The
    /// registry behind it keeps every other session intact.
    pub(crate) fn session(&self) -> &crate::session_state::SessionScopedState {
        self.registry.focused_state()
    }

    /// The focused session's state, creating its slot when it is missing.
    pub(crate) fn session_mut(&mut self) -> &mut crate::session_state::SessionScopedState {
        self.registry.focused_state_mut_or_insert()
    }

    /// Point the interface at a session, creating its state if it is new.
    pub(crate) fn focus_session(&mut self, session: &norte_code_wire::SessionKey) {
        self.registry.focus(session);
        self.registry.state_mut(session).key = Some(session.clone());
    }
    /// Point the interface at no session, keeping every session's state.
    pub(crate) fn unfocus_session(&mut self) {
        self.registry.unfocus();
    }

    /// The state of one session, focused or not.
    #[cfg(test)]
    pub(crate) fn session_state_of(
        &self,
        session: &norte_code_wire::SessionKey,
    ) -> Option<&crate::session_state::SessionScopedState> {
        self.registry.state(session)
    }

    /// Forget a session and its state.
    pub(crate) fn forget_session(&mut self, session: &norte_code_wire::SessionKey) {
        self.registry.forget(session);
    }

    /// One tab per open session, in a stable order.
    ///
    /// With nothing open there is still a tab: a draft. The strip is part of
    /// the furniture, so the reader can see where conversations will appear
    /// and always has something to click.
    pub(crate) fn open_session_tabs(&self) -> Vec<crate::session_tab::SessionTab> {
        let mut tabs = self
            .registry
            .ordered()
            .into_iter()
            .map(|key| {
                let state = self.registry.state(key);
                let turn = state.map_or(TurnState::Idle, |state| state.turn);
                crate::session_tab::SessionTab::new(
                    key.as_str().to_owned(),
                    state.and_then(|state| state.title.clone()),
                    crate::session_tab::TabStatus::of(turn),
                )
            })
            .collect::<Vec<_>>();
        if self.registry.focused().is_none() {
            let title = self.session().pending_model.as_ref().map_or_else(
                || "New session".to_owned(),
                |selection| format!("New · {}", selection.model),
            );
            tabs.insert(
                0,
                crate::session_tab::SessionTab::new(
                    DRAFT_TAB_ID.to_owned(),
                    Some(title),
                    crate::session_tab::TabStatus::of(self.session().turn),
                ),
            );
        }
        tabs
    }

    /// The environment variables the catalogue names for a provider.
    pub(crate) fn environment_keys(&self, provider: &str) -> Vec<String> {
        self.catalog
            .as_ref()
            .and_then(|catalog| {
                catalog
                    .providers
                    .iter()
                    .find(|entry| entry.provider_id == provider)
                    .map(|entry| entry.environment_keys.clone())
            })
            .unwrap_or_default()
    }

    /// Whether the attached session has a model configured.
    pub(crate) fn active_session_has_model(&self) -> bool {
        // The session list can lag behind an optimistic switch, including a
        // model accepted as queued by the host. The focused session state is
        // what the composer and rail are showing, so use it as the authority.
        self.session().model.is_some()
    }
    /// A fresh model for a client that never attached yet.
    pub(crate) fn detached() -> Self {
        Self {
            preferences: Preferences {
                theme: ThemeChoice::BuiltIn(ThemeKind::Dark),
                catalog: ThemeCatalog::default(),
                reasoning: ReasoningLevel::Auto,
                send_mode: SendMode::Steer,
                diff_mode: DiffMode::Unified,
                rail_position: RailPosition::Left,
                debug: DebugOverlayMode::Off,
                show_tool_output: false,
                tool_verbosity: false,
                chart_density: 4,
                chart_contrast: 4,
                chart_dot_size: 1,
            },
            registry: crate::session_registry::SessionRegistry::default(),
            workspace: crate::session_workspace::SessionWorkspace::default(),
            sessions: Vec::new(),
            models: Vec::new(),
            telemetry: None,
            telemetry_usage: crate::session_stats::SharedUsage::default(),
            plugins: Vec::new(),
            catalog: None,
            agents: Vec::new(),
            server_info: None,
            liveness: None,
            readiness: None,
            quota: None,
            service_url: String::new(),
            cost: None,
            tab: Tab::Chat,
            plugin_job: None,
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/ui_model.rs"]
mod tests;
