//! Page actions: sessions, models, plugins, and settings.

use terminalui::components::button::Button;

use crate::client::UiCommand;
use crate::ui;
use crate::ui_model::{Tab, UiModel};

use super::super::input::{open_key_prompt, set_model, switch_tab};

/// Drain the MCP overlay's pending actions into the client.
pub(in crate::app) fn drain_mcp_actions(
    tree: &mut terminalui::Tree,
    commands: &mut Option<tokio::sync::mpsc::Sender<UiCommand>>,
) {
    let actions = tree
        .find_mut::<ui::McpOverlay>("mcp_overlay")
        .map_or_else(Vec::new, ui::McpOverlay::take_actions);
    for action in actions {
        let edit = match action {
            ui::McpOverlayAction::Toggle { server, enabled } => norte_code_wire::AgentEdit::Mcp {
                action: norte_code_wire::McpAction::SetEnabled { server, enabled },
            },
            ui::McpOverlayAction::Remove { server } => norte_code_wire::AgentEdit::Mcp {
                action: norte_code_wire::McpAction::Remove { server },
            },
        };
        if let Some(commands) = commands.as_ref() {
            let _ = commands.try_send(UiCommand::ConfigureAgent {
                agent: String::new(),
                change: edit,
            });
            // The host answers a ConfigureAgent with the fresh MCP list, but
            // the stream that carries it is the session's: ask for it too so
            // the overlay updates even when the answer went to another reader.
            let _ = commands.try_send(UiCommand::RefreshMcp);
        }
    }
}

/// Drain the sessions page's pending actions into the client.
pub(in crate::app) fn drain_sessions_actions(
    tree: &mut terminalui::Tree,
    commands: &mut Option<tokio::sync::mpsc::Sender<UiCommand>>,
    model: &mut UiModel,
) {
    if tree
        .find_mut::<Button>("new_session")
        .is_some_and(Button::take_pressed)
    {
        create_session(tree, commands.as_ref(), model);
    }
    let Some(page) = tree.find_mut::<ui::SessionsPage>("sessions") else {
        return;
    };
    for action in page.take_pending() {
        match action {
            ui::SessionsAction::Create => create_session(tree, commands.as_ref(), model),
            ui::SessionsAction::Attach { session } => {
                if let Some(commands) = commands.as_ref() {
                    let _ = commands.try_send(UiCommand::OpenSession { session });
                }
                switch_tab(tree, model, Tab::Chat);
            }
            ui::SessionsAction::Rename { session, title } => {
                if let Some(commands) = commands.as_ref() {
                    let _ = commands.try_send(UiCommand::RenameSession { session, title });
                }
            }
            ui::SessionsAction::Delete { session } => {
                let own = model
                    .session()
                    .key
                    .as_ref()
                    .is_some_and(|active| active.as_str() == session.as_str());
                if own {
                    if let Some(stream) = tree.find_mut::<ui::Transcript>("stream") {
                        stream.push(ui::Item::Notice {
                            text: "cannot delete the attached session; attach to another one first"
                                .to_string(),
                            tone: ui::Tone::Warn,
                        });
                    }
                    continue;
                }
                if let Some(commands) = commands.as_ref() {
                    let _ = commands.try_send(UiCommand::DeleteSession { session });
                }
            }
        }
    }
}

fn create_session(
    tree: &mut terminalui::Tree,
    commands: Option<&tokio::sync::mpsc::Sender<UiCommand>>,
    model: &mut UiModel,
) {
    if let Some(commands) = commands {
        let _ = commands.try_send(UiCommand::NewDraft { model: None });
    }
    switch_tab(tree, model, Tab::Chat);
}

/// Ship a plugin operation to the host; it reports back through the stream.
fn send_plugin_op(
    tree: &mut terminalui::Tree,
    commands: Option<&tokio::sync::mpsc::Sender<UiCommand>>,
    op: crate::client::PluginOp,
    summary: String,
) {
    if let Some(commands) = commands {
        let _ = commands.try_send(UiCommand::Plugin(op));
    }
    if let Some(stream) = tree.find_mut::<ui::Transcript>("stream") {
        stream.push(ui::Item::Notice {
            text: summary,
            tone: ui::Tone::Neutral,
        });
    }
}

/// Drain the settings page's pending plugin actions into the client.
pub(in crate::app) fn drain_plugins_actions(
    tree: &mut terminalui::Tree,
    commands: &mut Option<tokio::sync::mpsc::Sender<UiCommand>>,
) {
    let clear_data = tree
        .find_mut::<ui::SettingsPage>("settings")
        .is_some_and(ui::SettingsPage::take_clear_data_requested);
    if clear_data && let Some(overlay) = tree.find_mut::<ui::ClearDataOverlay>("clear_data_overlay")
    {
        overlay.open();
    }
    let actions = tree
        .find_mut::<ui::SettingsPage>("settings")
        .map_or_else(Vec::new, ui::SettingsPage::take_plugin_actions);
    for action in actions {
        match action {
            ui::PluginsAction::Install { url, package } => {
                send_plugin_op(
                    tree,
                    commands.as_ref(),
                    crate::client::PluginOp::Install {
                        url: url.clone(),
                        package: package.clone(),
                    },
                    format!("plugin install started · {url}"),
                );
            }
            ui::PluginsAction::InstallMany { url, packages } => {
                let summary = format!("plugin install started · {} packages", packages.len());
                send_plugin_op(
                    tree,
                    commands.as_ref(),
                    crate::client::PluginOp::InstallMany { url, packages },
                    summary,
                );
            }
            ui::PluginsAction::InstallAll { url } => {
                send_plugin_op(
                    tree,
                    commands.as_ref(),
                    crate::client::PluginOp::InstallAll { url },
                    "plugin installation started".to_owned(),
                );
            }
            ui::PluginsAction::Update { name } => {
                let summary = match &name {
                    Some(name) => format!("plugin update started · {name}"),
                    None => "updating every plugin".to_owned(),
                };
                send_plugin_op(
                    tree,
                    commands.as_ref(),
                    crate::client::PluginOp::Update { name },
                    summary,
                );
            }
            ui::PluginsAction::Remove { name } => {
                send_plugin_op(
                    tree,
                    commands.as_ref(),
                    crate::client::PluginOp::Remove { name: name.clone() },
                    format!("plugin remove started · {name}"),
                );
            }
            ui::PluginsAction::SetEnabled { name, enabled } => {
                let verb = if enabled { "enabling" } else { "disabling" };
                send_plugin_op(
                    tree,
                    commands.as_ref(),
                    crate::client::PluginOp::SetEnabled {
                        name: name.clone(),
                        enabled,
                    },
                    format!("{verb} plugin · {name}"),
                );
            }
        }
    }
}

/// Apply the preference changes the config tab reported.
pub(in crate::app) fn drain_config_actions(
    tree: &mut terminalui::Tree,
    model: &mut UiModel,
) -> bool {
    use crate::ui::{ConfigAction, Setting};

    let actions = tree
        .find_mut::<ui::SettingsPage>("settings")
        .map_or_else(Vec::new, ui::SettingsPage::take_config_actions);
    let mut changed = false;
    let mut theme_changed = false;
    for action in actions {
        changed = true;
        match action {
            ConfigAction::SetChartValue(setting, value) => match setting {
                Setting::ChartDensity => model.preferences.chart_density = value.clamp(2, 6),
                Setting::ChartContrast => model.preferences.chart_contrast = value.clamp(1, 16),
                Setting::ChartDotSize => model.preferences.chart_dot_size = value.min(2),
                _ => {}
            },
            ConfigAction::Cycle(setting) => match setting {
                Setting::Theme => {
                    let choice = model.preferences.theme.clone();
                    model.preferences.theme = model.preferences.catalog.next(&choice);
                    theme_changed = true;
                }
                Setting::Thinking => {
                    model.preferences.reasoning = model.preferences.reasoning.next();
                }
                Setting::SendMode => {
                    model.preferences.send_mode = model.preferences.send_mode.next();
                }
                Setting::DiffMode => {
                    model.preferences.diff_mode = model.preferences.diff_mode.next();
                }
                Setting::RailPosition => {
                    model.preferences.rail_position = model.preferences.rail_position.next();
                }
                Setting::Debug => {
                    model.preferences.debug = model.preferences.debug.next();
                    model.session_mut().debug_override = None;
                }
                Setting::ShowToolOutput => {
                    model.preferences.show_tool_output = !model.preferences.show_tool_output;
                }
                Setting::ToolVerbosity => {
                    model.preferences.tool_verbosity = !model.preferences.tool_verbosity;
                }
                Setting::ChartDensity | Setting::ChartContrast => {}
                Setting::ChartDotSize => {
                    model.preferences.chart_dot_size = (model.preferences.chart_dot_size + 1) % 3;
                }
            },
        }
    }
    if theme_changed {
        ui::sync_theme(tree, model);
    }
    changed
}

/// Drain the models page's pending actions into the client.
pub(in crate::app) fn drain_models_actions(
    tree: &mut terminalui::Tree,
    commands: &mut Option<tokio::sync::mpsc::Sender<UiCommand>>,
    model: &mut UiModel,
) {
    let Some(page) = tree.find_mut::<ui::ModelsPage>("models") else {
        return;
    };
    for action in page.take_pending() {
        match action {
            ui::ModelsAction::SetModel {
                provider,
                model: model_id,
            } => {
                set_model(tree, commands, model, &provider, &model_id);
            }
            ui::ModelsAction::AskKeyForModel {
                provider,
                model: model_id,
            } => {
                let keys = model.environment_keys(&provider);
                open_key_prompt(tree, &provider, Some(model_id), &keys);
            }
            ui::ModelsAction::AskKeyForExpand { provider } => {
                let keys = model.environment_keys(&provider);
                open_key_prompt(tree, &provider, None, &keys);
            }
            ui::ModelsAction::ToggleExpand { provider } => {
                if let Some(page) = tree.find_mut::<ui::ModelsPage>("models") {
                    page.toggle_expansion(&provider);
                }
            }
            ui::ModelsAction::DeleteKey { provider } => {
                if let Some(commands) = commands.as_ref() {
                    let _ = commands.try_send(UiCommand::DeleteSecret { provider });
                }
            }
        }
    }
}
