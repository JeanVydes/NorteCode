//! Slash-command execution and composer completion handling.

use crossterm::event::{KeyCode, KeyEventKind, KeyModifiers};

use crate::client::UiCommand;
use crate::ui;
use crate::ui_model::{Tab, UiModel};

use super::super::event_fold::notice;
use super::slash_command::{self, SlashCommand};
use super::slash_suggestions::{self, Live};

/// Opens the MCP overlay and asks for a fresh list.
fn open_mcp_overlay(
    tree: &mut terminalui::Tree,
    commands: Option<&tokio::sync::mpsc::Sender<UiCommand>>,
    model: &UiModel,
) {
    if let Some(overlay) = tree.find_mut::<ui::McpOverlay>("mcp_overlay") {
        overlay.open();
        if commands.is_none() {
            overlay.fail("service is not connected".to_owned());
        }
    }
    if let Some(commands) = commands
        && let Err(error) = commands.try_send(UiCommand::RefreshMcp)
        && let Some(overlay) = tree.find_mut::<ui::McpOverlay>("mcp_overlay")
    {
        overlay.fail(format!("could not request the MCP list: {error}"));
    }
    let _ = model;
}

/// Opens the catalogue, or selects a model for the attached session.
fn select_models(
    tree: &mut terminalui::Tree,
    commands: Option<&tokio::sync::mpsc::Sender<UiCommand>>,
    model: &mut UiModel,
    selection: Option<(String, String)>,
) {
    let Some((provider, model_id)) = selection else {
        super::navigation::switch_tab(tree, model, Tab::Models);
        return;
    };
    let Some(session) = active_command_session(tree, model) else {
        return;
    };
    // The same rule the Models page follows: a provider without a usable key
    // asks for one first, and the prompt selects the model once it is saved.
    if key_available(model, &provider) {
        if let Some(commands) = commands {
            let _ = commands.try_send(UiCommand::SetModel {
                session,
                provider,
                model: model_id,
            });
        }
    } else {
        let keys = model.environment_keys(&provider);
        super::key::open_key_prompt(tree, &provider, Some(model_id), &keys);
    }
}

/// Whether a provider already has a key the client can use.
///
/// The catalogue's key status is the answer the Models page reads; a provider
/// it does not know is treated as having none, so the prompt is offered.
fn key_available(model: &UiModel, provider: &str) -> bool {
    model
        .catalog
        .as_ref()
        .and_then(|catalog| {
            catalog
                .providers
                .iter()
                .find(|entry| entry.provider_id == provider)
        })
        .is_some_and(|entry| {
            matches!(
                entry.key_source,
                norte_code_wire::ProviderKeySource::Environment
                    | norte_code_wire::ProviderKeySource::File
                    | norte_code_wire::ProviderKeySource::Keyring
                    | norte_code_wire::ProviderKeySource::NotNeeded
            )
        })
}

/// Queues one agent edit.
///
/// The error is tokio's own send error, kept whole so the caller can say why
/// the queue refused the command; boxing it would hide that from the notice.
#[allow(clippy::result_large_err)]
fn configure(
    commands: &tokio::sync::mpsc::Sender<UiCommand>,
    agent: String,
    change: norte_code_wire::AgentEdit,
) -> Result<(), tokio::sync::mpsc::error::TrySendError<UiCommand>> {
    commands.try_send(UiCommand::ConfigureAgent { agent, change })
}

/// Parses a slash command, saying why in the transcript when it cannot.
fn parse_or_notice(
    tree: &mut terminalui::Tree,
    model: &UiModel,
    input: &str,
) -> Option<SlashCommand> {
    let reasoning = model.active_model_info().map(|info| &info.reasoning);
    match slash_command::parse(
        input,
        reasoning,
        &model.plugins,
        &model.sessions,
        &model.models,
    ) {
        Ok(command) => Some(command),
        Err(error) => {
            notice(
                tree,
                format!("{error}; draft kept, nothing sent"),
                ui::Tone::Warn,
            );
            None
        }
    }
}

pub(super) fn execute_slash_command(
    tree: &mut terminalui::Tree,
    commands: Option<&tokio::sync::mpsc::Sender<UiCommand>>,
    model: &mut UiModel,
    input: &str,
    parts: &[norte_code_wire::UserInputPart],
) {
    let Some(command) = parse_or_notice(tree, model, input) else {
        return;
    };
    if warn_command_attachments(tree, parts) {
        return;
    }
    if execute_local_slash_command(tree, commands, model, &command, input) {
        return;
    }
    let Some(commands) = commands else {
        notice(
            tree,
            "the service is not connected; draft kept".into(),
            ui::Tone::Warn,
        );
        return;
    };
    let plugin_operation = matches!(&command, SlashCommand::ManagePlugin(_));
    let compact_operation = matches!(&command, SlashCommand::Compact);
    let reasoning_update = match &command {
        SlashCommand::SetReasoning(reasoning) => Some(reasoning.clone()),
        _ => None,
    };
    let Some(queued) = queue_service_command(tree, commands, model, command) else {
        return;
    };
    if let Err(error) = queued.result {
        notice(
            tree,
            format!("command could not be queued: {error}; draft kept"),
            ui::Tone::Warn,
        );
        return;
    }
    if reasoning_update.is_some() {
        model.session_mut().reasoning = reasoning_update;
    }
    clear_command_draft(tree, input);
    if compact_operation {
        if let (Some(dock), Some(session)) = (
            tree.find_mut::<ui::CommandDock>("command_dock"),
            queued.compact_session,
        ) {
            dock.show_for_session(session.as_str(), "Compacting context…", true);
        }
    } else if plugin_operation {
        notice(
            tree,
            "plugin operation started".to_owned(),
            ui::Tone::Neutral,
        );
    }
}

struct QueuedSlashCommand {
    result: Result<(), tokio::sync::mpsc::error::TrySendError<UiCommand>>,
    compact_session: Option<norte_code_wire::SessionKey>,
}

fn queue_service_command(
    tree: &mut terminalui::Tree,
    commands: &tokio::sync::mpsc::Sender<UiCommand>,
    model: &mut UiModel,
    command: SlashCommand,
) -> Option<QueuedSlashCommand> {
    let mut compact_session = None;
    let result = match command {
        SlashCommand::ManagePlugin(op) => commands.try_send(UiCommand::Plugin(op)),
        SlashCommand::New(model) => commands.try_send(UiCommand::NewDraft { model }),
        SlashCommand::Open(session) => commands.try_send(UiCommand::OpenSession { session }),
        SlashCommand::Compact => {
            let session = active_command_session(tree, model)?;
            compact_session = Some(session.clone());
            commands.try_send(UiCommand::Compact { session })
        }
        SlashCommand::SetCompaction(setting) => configure(commands, String::new(), {
            norte_code_wire::AgentEdit::Compaction { setting }
        }),
        SlashCommand::ConfigureAgent { agent, change } => configure(commands, agent, change),
        // The same confirmation the Models page shows before Ctrl-D deletes.
        SlashCommand::DeleteKey(provider) => {
            let models_tab = match tree.find_mut::<ui::ModelsPage>("models") {
                Some(page) => page.request_delete(&provider),
                None => false,
            };
            if models_tab {
                super::navigation::switch_tab(tree, model, Tab::Models);
            }
            Ok(())
        }
        SlashCommand::SetReasoning(reasoning) => {
            let session = active_command_session(tree, model)?;
            commands.try_send(UiCommand::SetReasoning { session, reasoning })
        }
        SlashCommand::Models(selection) => {
            select_models(tree, Some(commands), model, selection);
            Ok(())
        }
        SlashCommand::PrivateAction(_)
        | SlashCommand::SetQueueMode(_)
        | SlashCommand::McpOverlay
        | SlashCommand::ToggleDebug
        | SlashCommand::Artifacts
        | SlashCommand::Plans
        | SlashCommand::ListPlugins
        | SlashCommand::Host
        | SlashCommand::ClearData
        | SlashCommand::Preference(_) => return None,
        SlashCommand::Plugin { command, arguments } => {
            let session = active_command_session(tree, model)?;
            commands.try_send(UiCommand::RunCommand {
                session,
                command,
                arguments,
            })
        }
    };
    Some(QueuedSlashCommand {
        result,
        compact_session,
    })
}

fn command_has_attachments(
    tree: &terminalui::Tree,
    parts: &[norte_code_wire::UserInputPart],
) -> bool {
    !parts.is_empty()
        || tree
            .find::<ui::Composer>("composer")
            .is_some_and(|composer| !composer.pending_attachments().is_empty())
}

fn warn_command_attachments(
    tree: &mut terminalui::Tree,
    parts: &[norte_code_wire::UserInputPart],
) -> bool {
    if !command_has_attachments(tree, parts) {
        return false;
    }
    notice(
        tree,
        "slash commands cannot include attachments; draft kept".into(),
        ui::Tone::Warn,
    );
    true
}

fn execute_local_slash_command(
    tree: &mut terminalui::Tree,
    commands: Option<&tokio::sync::mpsc::Sender<UiCommand>>,
    model: &mut UiModel,
    command: &SlashCommand,
    input: &str,
) -> bool {
    if let SlashCommand::PrivateAction(action) = command {
        super::plugin_command::invoke(tree, model, action);
        return true;
    }
    if matches!(command, SlashCommand::Host) {
        if let Some(overlay) = tree.find_mut::<ui::HostOverlay>("host_overlay") {
            overlay.open(model);
        }
        if let Some(commands) = commands {
            let _ = commands.try_send(UiCommand::RefreshViews);
        }
        clear_command_draft(tree, input);
        ui::sync_views(tree, model);
        return true;
    }
    if let SlashCommand::Preference(preference) = command {
        let theme = model.preferences.theme.clone();
        if super::preferences::apply(preference, &mut model.preferences).is_err() {
            notice(tree, "unknown theme; draft kept".to_owned(), ui::Tone::Warn);
            return true;
        }
        if model.preferences.theme != theme {
            ui::sync_theme(tree, model);
        }
        ui::refresh_views(tree, model);
        let label = preference_feedback(preference, model);
        dock(tree, label, false);
        clear_command_draft(tree, input);
        return true;
    }
    if matches!(command, SlashCommand::ClearData) {
        if let Some(overlay) = tree.find_mut::<ui::ClearDataOverlay>("clear_data_overlay") {
            overlay.open();
        }
        clear_command_draft(tree, input);
        return true;
    }
    if matches!(command, SlashCommand::Artifacts) {
        open_artifacts(tree, commands, model);
        clear_command_draft(tree, input);
        ui::sync_views(tree, model);
        return true;
    }
    if matches!(command, SlashCommand::Plans) {
        if let Some(overlay) = tree.find_mut::<ui::PlanOverlay>("plan_overlay") {
            overlay.open_list(model.session().plans.clone());
        }
        clear_command_draft(tree, input);
        ui::sync_views(tree, model);
        return true;
    }
    if matches!(command, SlashCommand::McpOverlay) {
        open_mcp_overlay(tree, commands, model);
        clear_command_draft(tree, input);
        ui::sync_views(tree, model);
        return true;
    }
    if matches!(command, SlashCommand::ListPlugins) {
        if let Some(overlay) = tree.find_mut::<ui::PluginListOverlay>("plugin_list_overlay") {
            overlay.open(model.plugins.clone());
            if commands.is_some() {
                overlay.set_loading(true);
            } else {
                overlay.fail("service is not connected".to_owned());
            }
        }
        if let Some(commands) = commands
            && let Err(error) = commands.try_send(UiCommand::RefreshPlugins)
            && let Some(overlay) = tree.find_mut::<ui::PluginListOverlay>("plugin_list_overlay")
        {
            overlay.fail(format!("could not request plugin list: {error}"));
        }
        clear_command_draft(tree, input);
        ui::sync_views(tree, model);
        return true;
    }
    let message = match command {
        SlashCommand::SetReasoning(reasoning) if model.session().key.is_none() => {
            model.session_mut().pending_reasoning = Some(reasoning.clone());
            model.session_mut().reasoning = None;
            Some("reasoning set for the next session".to_owned())
        }
        SlashCommand::SetQueueMode(mode) => {
            model.preferences.send_mode = *mode;
            Some(format!("queue mode: {}", mode.label()))
        }
        SlashCommand::ToggleDebug => {
            let mode = model.effective_debug_overlay().next();
            model.session_mut().debug_override = Some(mode);
            Some(format!("debug overlay {}", mode.label()))
        }
        _ => None,
    };
    let Some(message) = message else {
        return false;
    };
    if matches!(command, SlashCommand::SetQueueMode(_)) {
        dock(tree, message.clone(), false);
    } else {
        notice(tree, message, ui::Tone::Neutral);
    }
    clear_command_draft(tree, input);
    true
}

fn open_artifacts(
    tree: &mut terminalui::Tree,
    commands: Option<&tokio::sync::mpsc::Sender<UiCommand>>,
    model: &UiModel,
) {
    let Some(overlay) = tree.find_mut::<ui::ArtifactsOverlay>("artifacts_overlay") else {
        return;
    };
    overlay.open(model.session().key.clone());
    if let Some(session) = &model.session().key {
        let result = commands
            .ok_or_else(|| "The service is disconnected.".to_owned())
            .and_then(|commands| {
                commands
                    .try_send(UiCommand::FetchArtifacts(session.clone()))
                    .map_err(|error| format!("Could not load artifacts: {error}"))
            });
        if let Err(error) = result {
            overlay.finish(session, Err(error));
        }
    }
}

fn preference_feedback(
    preference: &super::preferences::PreferenceCommand,
    model: &UiModel,
) -> String {
    match preference {
        super::preferences::PreferenceCommand::Theme(_) => format!(
            "Theme: {}",
            crate::theme::theme_name(&model.preferences.theme)
        ),
        super::preferences::PreferenceCommand::Diff(_) => {
            format!("Diff: {}", model.preferences.diff_mode.label())
        }
        super::preferences::PreferenceCommand::Rail(_) => {
            format!("Rail: {}", model.preferences.rail_position.label())
        }
        super::preferences::PreferenceCommand::ToolGrouping(_) => format!(
            "Tool grouping: {}",
            if model.preferences.tool_verbosity {
                "on"
            } else {
                "off"
            }
        ),
        super::preferences::PreferenceCommand::ToolOutput(_) => format!(
            "Tool output expanded: {}",
            if model.preferences.show_tool_output {
                "on"
            } else {
                "off"
            }
        ),
        super::preferences::PreferenceCommand::ChartDensity(_) => {
            format!("Chart density: {}", model.preferences.chart_density)
        }
        super::preferences::PreferenceCommand::ChartContrast(_) => format!(
            "Chart contrast: {}",
            f32::from(model.preferences.chart_contrast) / 4.0
        ),
        super::preferences::PreferenceCommand::ChartDotSize(_) => format!(
            "Chart dot size: {}",
            ["small", "medium", "large"]
                .get(usize::from(model.preferences.chart_dot_size))
                .unwrap_or(&"unknown")
        ),
    }
}

fn dock(tree: &mut terminalui::Tree, message: impl Into<String>, progress: bool) {
    if let Some(dock) = tree.find_mut::<ui::CommandDock>("command_dock") {
        dock.show(message, progress);
    }
}

fn clear_command_draft(tree: &mut terminalui::Tree, input: &str) {
    if let Some(composer) = tree.find_mut::<ui::Composer>("composer") {
        composer.push_history(input);
        composer.clear();
    }
}

fn active_command_session(
    tree: &mut terminalui::Tree,
    model: &UiModel,
) -> Option<norte_code_wire::SessionKey> {
    let session = model.session().key.clone();
    if session.is_none() {
        notice(
            tree,
            "this command needs an active session; draft kept".into(),
            ui::Tone::Warn,
        );
    }
    session
}

pub(super) fn sync_slash_suggestions(tree: &mut terminalui::Tree, model: &UiModel) {
    let values = if model.tab == Tab::Chat {
        let input = tree
            .find::<ui::Composer>("composer")
            .map(ui::Composer::expanded_text)
            .unwrap_or_default();
        let servers = tree
            .find::<ui::McpOverlay>("mcp_overlay")
            .map(ui::McpOverlay::server_names)
            .unwrap_or_default();
        let mut suggestions = slash_suggestions::suggestions(
            &input,
            model.active_model_info().map(|info| &info.reasoning),
            &model.plugins,
            &model.sessions,
            &model.models,
            &Live {
                servers: &servers,
                ..Live::default()
            },
        );
        if let Some((label, prefix)) = input.split_once(' ') {
            suggestions.extend(
                super::preferences::values(label, &model.preferences)
                    .into_iter()
                    .filter(|value| value.to_lowercase().starts_with(&prefix.to_lowercase()))
                    .map(|value| ui::CommandSuggestion {
                        completion: format!("{label} {value}"),
                        label: value,
                    }),
            );
        }
        suggestions
    } else {
        Vec::new()
    };
    if let Some(suggestions) = tree.find_mut::<ui::CommandSuggestions>("command_suggestions") {
        suggestions.set(values);
    }
}

pub(super) fn handle_slash_suggestion_key(
    tree: &mut terminalui::Tree,
    key: crossterm::event::KeyEvent,
    model: &UiModel,
) -> bool {
    if model.tab != Tab::Chat
        || key.modifiers != KeyModifiers::NONE
        || key.kind == KeyEventKind::Release
    {
        return false;
    }
    if !tree
        .find::<ui::Composer>("composer")
        .is_some_and(ui::Composer::cursor_at_end)
    {
        return false;
    }
    sync_slash_suggestions(tree, model);
    if !tree
        .find::<ui::CommandSuggestions>("command_suggestions")
        .is_some_and(ui::CommandSuggestions::is_open)
    {
        return false;
    }
    match key.code {
        KeyCode::Tab => complete_selected_suggestion(tree, model),
        KeyCode::Enter => {
            let current = tree
                .find::<ui::Composer>("composer")
                .map(ui::Composer::expanded_text)
                .unwrap_or_default();
            let completion = tree
                .find::<ui::CommandSuggestions>("command_suggestions")
                .and_then(ui::CommandSuggestions::selected)
                .map(str::to_owned);
            let Some(completion) = completion.filter(|completion| completion != &current) else {
                return false;
            };
            if let Some(composer) = tree.find_mut::<ui::Composer>("composer") {
                composer.complete_command(&completion);
            }
            sync_slash_suggestions(tree, model);
            true
        }
        KeyCode::Up => {
            if let Some(suggestions) =
                tree.find_mut::<ui::CommandSuggestions>("command_suggestions")
            {
                suggestions.move_selection(-1);
                true
            } else {
                false
            }
        }
        KeyCode::Down => {
            if let Some(suggestions) =
                tree.find_mut::<ui::CommandSuggestions>("command_suggestions")
            {
                suggestions.move_selection(1);
                true
            } else {
                false
            }
        }
        KeyCode::Esc => {
            if let Some(suggestions) =
                tree.find_mut::<ui::CommandSuggestions>("command_suggestions")
            {
                suggestions.set(Vec::new());
                true
            } else {
                false
            }
        }
        _ => false,
    }
}

fn complete_selected_suggestion(tree: &mut terminalui::Tree, model: &UiModel) -> bool {
    let completion = tree
        .find::<ui::CommandSuggestions>("command_suggestions")
        .and_then(ui::CommandSuggestions::selected)
        .map(str::to_owned);
    if let Some(completion) = completion
        && let Some(composer) = tree.find_mut::<ui::Composer>("composer")
    {
        composer.complete_command(&completion);
    }
    sync_slash_suggestions(tree, model);
    true
}
