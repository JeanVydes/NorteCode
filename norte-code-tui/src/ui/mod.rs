//! The view tree: header, rail, stream, composer, status strip, pages.

mod app_frame;
mod artifacts_overlay;
#[path = "chart_renderer.rs"]
mod chart_renderer;
#[cfg(test)]
#[path = "../../tests/unit/ui/chart_renderer.rs"]
mod chart_renderer_tests;
mod chat_layout;
pub(crate) mod chip_preview;
mod clear_data_overlay;
mod command_dock;
mod command_palette;
#[cfg(test)]
#[path = "../../tests/unit/ui/command_palette.rs"]
mod command_palette_tests;
mod command_suggestions;
mod composer;
mod config_page;
mod copy;
mod debug_overlay;
mod detail_panel;
#[cfg(test)]
#[path = "../../tests/unit/ui/detail_panel.rs"]
mod detail_panel_tests;
#[cfg(test)]
#[path = "../../tests/unit/ui/focus.rs"]
mod focus_tests;
mod header;
#[cfg(test)]
#[path = "../../tests/unit/ui/header.rs"]
mod header_tests;
mod host_agent_format;
mod host_agent_info;
mod host_info;
mod host_overlay;
mod key_prompt;
mod key_prompt_action;
#[cfg(test)]
#[path = "../../tests/unit/ui/key_prompt.rs"]
mod key_prompt_tests;
mod key_status;
#[cfg(test)]
#[path = "../../tests/unit/ui/layout.rs"]
mod layout_tests;
mod leaderboard_section;
mod markdown;
mod mcp_overlay;
mod modal_pane;
mod models_page;
mod node_lookup;
mod overlay_frame;
mod overlay_motion;
mod plan_overlay;
mod plugin_list_overlay;
mod plugin_rail_view;
mod plugins_page;
mod rail;
#[cfg(test)]
#[path = "../../tests/unit/ui/rail.rs"]
mod rail_tests;
mod scroll_drag;
mod session_detail;
mod session_tabs;
mod sessions_page;
mod settings_layout;
mod settings_page;
#[cfg(test)]
#[path = "../../tests/unit/ui/status_footer.rs"]
mod status_footer_tests;
mod telemetry_page;
#[cfg(test)]
#[path = "../../tests/unit/ui/telemetry_page.rs"]
mod telemetry_page_tests;
mod toast_host;
#[cfg(test)]
#[path = "../../tests/unit/ui/toast_host.rs"]
mod toast_host_tests;
mod todo_overlay;
mod transcript;
mod view_kinds;
mod welcome;

use norte_code_client::config::RetentionConfig;
use terminalui::{Pane, Spacer};

pub(crate) use artifacts_overlay::ArtifactsOverlay;
pub(crate) use chat_layout::ChatLayout;
pub(crate) use clear_data_overlay::{ClearAction, ClearDataOverlay};
pub(crate) use command_dock::CommandDock;
pub(crate) use command_palette::{CommandPalette, PaletteAction};
pub(crate) use command_suggestions::{CommandSuggestion, CommandSuggestions};
pub(crate) use composer::Composer;
pub(crate) use config_page::{ConfigAction, ConfigData, Setting};
pub(crate) use debug_overlay::{DebugOverlay, OverlayClock};
pub(crate) use header::Header;
pub(crate) use host_overlay::HostOverlay;
pub(crate) use modal_pane::ModalPane;

pub(crate) use key_prompt::{KeyIntent, KeyPrompt, KeyPromptAction};
pub(crate) use key_status::invalidate_key;
pub(crate) use mcp_overlay::{McpOverlay, McpOverlayAction};
pub(crate) use models_page::{ModelsAction, ModelsData, ModelsPage, ProviderKeyStatus};
pub(crate) use plan_overlay::PlanOverlay;
pub(crate) use plugin_list_overlay::PluginListOverlay;
pub(crate) use plugins_page::PluginsAction;
pub(crate) use rail::{Rail, RailPosition};
pub(crate) use session_tabs::{SessionTabs, SessionTabsAction};
pub(crate) use sessions_page::{SessionsAction, SessionsPage};
pub(crate) use settings_page::SettingsPage;
pub(crate) use telemetry_page::TelemetryPage;
pub(crate) use toast_host::ToastHost;
pub(crate) use todo_overlay::TodoOverlay;
pub(crate) use transcript::{Item, MessageAction, Tone, ToolState, Transcript, parse_turn};

use crate::ui_model::{Tab, UiModel};

use terminalui::{Text, TextStyle, Tree, node};

use terminalui::components::button::{Button, ButtonVariant};
use terminalui::components::statusbar::StatusBar;

use self::copy::{READY, ShortcutHint};

/// The chat-only bottom strip: queue mode, hints and connection chip.
fn status_bar_style(_theme: &terminalui::Theme) -> terminalui::Styles {
    terminalui::Styles(vec![
        terminalui::Style::Background(terminalui::ThemeColor::Secondary.into()),
        terminalui::Style::SeparatorColor(terminalui::ThemeColor::Border.into()),
        terminalui::Style::Padding {
            horizontal: 0,
            vertical: 0,
        },
        terminalui::Style::Border {
            color: Some(terminalui::ThemeColor::Border.into()),
            kind: terminalui::BorderKind::None,
            radius: terminalui::CornerRadius::None,
        },
    ])
}

/// The composer's box: a rounded accent border on the secondary surface.
///
/// It is attached to the node rather than kept inside the `Input`, which owns
/// no chrome of its own: the styles a node carries are what the input reads
/// when it draws its box.
fn composer_styles(_theme: &terminalui::Theme) -> terminalui::Styles {
    terminalui::Styles(vec![
        terminalui::Style::Background(terminalui::ThemeColor::Secondary.into()),
        terminalui::Style::Foreground(terminalui::ThemeColor::Foreground.into()),
        terminalui::Style::Accent(terminalui::ThemeColor::Accent.into()),
        terminalui::Style::Border {
            color: Some(terminalui::ThemeColor::Accent.into()),
            kind: terminalui::BorderKind::Rounded,
            radius: terminalui::CornerRadius::Small,
        },
    ])
}

fn status_bar(model: &UiModel, theme: &terminalui::Theme) -> terminalui::Node {
    let observer = model.session().control_mode == raep_types::AttachMode::Observer;
    let state = if observer {
        "observer · Alt+C take control"
    } else {
        READY
    };
    let state_color = if observer {
        theme.warning
    } else {
        theme.success
    };
    let mut right = vec![
        node("hint", ShortcutHint::chat(theme)),
        node(
            "state",
            Text::new(state).with_style(TextStyle::default().fg(state_color).bold()),
        ),
    ];
    if observer {
        right.push(node(
            "take_control",
            Button::new(ButtonVariant::Primary, "Take control"),
        ));
    }
    let mut bar = node("status", StatusBar::new().right(right));
    for style in status_bar_style(theme).0 {
        bar.push_style(style);
    }
    bar
}

#[cfg(test)]
pub(crate) fn build_tree(model: &UiModel) -> Tree {
    build_tree_with_retention(model, RetentionConfig::default())
}

pub(crate) fn build_tree_with_retention(model: &UiModel, retention: RetentionConfig) -> Tree {
    let theme = model.preferences.catalog.theme(&model.preferences.theme);

    let chat = node(
        "chat",
        ChatLayout::with_retention(model.preferences.rail_position, retention),
    );

    let middle = node(
        "middle",
        Pane::new(vec![
            chat,
            node("sessions", sessions_page::SessionsPage::new()),
            node("models", models_page::ModelsPage::new()),
            node("telemetry", TelemetryPage::new()),
            node("settings", settings_page::SettingsPage::new()),
        ]),
    );

    let frame = node(
        "frame",
        app_frame::AppFrame::new(
            vec![
                node(
                    "header",
                    header::Header::new(
                        model.session().turn,
                        crate::theme::theme_name(&model.preferences.theme).to_string(),
                    ),
                ),
                node("session_tabs", session_tabs::SessionTabs::new()),
                middle,
                node(
                    "composer",
                    composer::Composer::new(&theme, crate::clipboard::system()),
                )
                .with_styles(composer_styles(&theme)),
                node(
                    "status_pane",
                    Pane::new(vec![
                        status_bar(model, &theme),
                        node("status_blank", Spacer::new()),
                    ]),
                ),
            ],
            model.tab == Tab::Chat,
        ),
    );

    let root = modal_root(frame);

    let screen = node(
        "screen",
        overlay_frame::OverlayFrame::animated(
            root,
            node(
                "toast_layer",
                overlay_frame::OverlayFrame::new(
                    node("toast", ToastHost::new()),
                    node(
                        "suggestions_layer",
                        overlay_frame::OverlayFrame::new(
                            node(
                                "command_layer",
                                overlay_frame::OverlayFrame::new(
                                    node("command_palette", CommandPalette::new()),
                                    node(
                                        "debug_overlay",
                                        DebugOverlay::new(model.preferences.debug.enabled()),
                                    ),
                                ),
                            ),
                            node(
                                "dock_layer",
                                overlay_frame::OverlayFrame::new(
                                    node("command_dock", CommandDock::default()),
                                    node("command_suggestions", CommandSuggestions::default()),
                                ),
                            ),
                        ),
                    ),
                ),
            ),
        ),
    );

    let screen = node(
        "modal_layer",
        overlay_frame::OverlayFrame::animated(
            screen,
            node("clear_data_overlay", ClearDataOverlay::default()),
        ),
    );
    let mut tree = Tree::new(screen);
    if let Some(rail) = tree.find_mut::<Rail>("rail") {
        rail.set_context(model.effective_context());
    }
    tree.focus("composer");
    tree
}

/// Sync the pane visibility + composer disabled state + tab to the model's tab.
///
/// The key prompt and the ask-user prompt each replace the whole frame while
/// they are open; the frame returns when they close.
#[allow(clippy::too_many_lines)]
pub(crate) fn sync_views(tree: &mut Tree, model: &crate::ui_model::UiModel) {
    if let Some(pane) = tree.find_mut::<Pane>("middle") {
        pane.set_visible(model.tab.index());
    }
    let chat = model.tab == Tab::Chat;
    if let Some(frame) = tree.find_mut::<app_frame::AppFrame>("frame") {
        frame.set_show_chat_chrome(chat);
    }
    if let Some(composer) = tree.find_mut::<Composer>("composer") {
        composer.set_visible(chat);
        composer.set_enabled(model.session().control_mode != raep_types::AttachMode::Observer);
    }
    if let Some(pane) = tree.find_mut::<Pane>("status_pane") {
        pane.set_visible(usize::from(!chat));
    }
    if let Some(header) = tree.find_mut::<Header>("header") {
        header.tab = model.tab;
    }
    let observer = model.session().control_mode == raep_types::AttachMode::Observer;
    let status_text = if observer {
        "observer · Alt+C take control"
    } else {
        READY
    };
    let status_color = if observer {
        model
            .preferences
            .catalog
            .theme(&model.preferences.theme)
            .warning
    } else {
        model
            .preferences
            .catalog
            .theme(&model.preferences.theme)
            .success
    };
    if let Some(state) = tree.find_mut::<Text>("state") {
        state.set_text(status_text);
        state.set_style(TextStyle::default().fg(status_color).bold());
    }
    let button_present = tree.find::<Button>("take_control").is_some();
    if observer != button_present {
        let theme = model.preferences.catalog.theme(&model.preferences.theme);
        tree.visit_mut(|node| {
            if node.id == "status" {
                *node = status_bar(model, &theme);
            }
        });
    }
    if observer && tree.focused_id() == Some("composer") {
        tree.focus("take_control");
    } else if !observer && tree.focused_id() == Some("take_control") {
        tree.focus("composer");
    }
    let tabs = model.open_session_tabs();
    if let Some(strip) = tree.find_mut::<SessionTabs>("session_tabs") {
        let current = model.registry.focused().map_or_else(
            || crate::ui_model::DRAFT_TAB_ID.to_owned(),
            |key| key.as_str().to_owned(),
        );
        strip.set_tabs(tabs, Some(current));
    }
    if let Some(frame) = tree.find_mut::<app_frame::AppFrame>("frame") {
        frame.set_show_session_tabs(true);
    }
    let prompt_open = tree
        .find::<key_prompt::KeyPrompt>("key_prompt")
        .is_some_and(key_prompt::KeyPrompt::is_open);
    let plan_open = tree
        .find::<plan_overlay::PlanOverlay>("plan_overlay")
        .is_some_and(plan_overlay::PlanOverlay::is_open);
    let host_open = tree
        .find::<host_overlay::HostOverlay>("host_overlay")
        .is_some_and(host_overlay::HostOverlay::is_open);
    let plugin_list_open = tree
        .find::<plugin_list_overlay::PluginListOverlay>("plugin_list_overlay")
        .is_some_and(plugin_list_overlay::PluginListOverlay::is_open);
    if let Some(overlay) =
        tree.find_mut::<plugin_list_overlay::PluginListOverlay>("plugin_list_overlay")
    {
        overlay.sync_plugins(&model.plugins);
    }
    let artifacts_open = tree
        .find_mut::<ArtifactsOverlay>("artifacts_overlay")
        .is_some_and(|overlay| {
            overlay.sync_session(model.session().key.as_ref());
            overlay.is_open()
        });
    let todo_open = tree
        .find::<TodoOverlay>("todo_overlay")
        .is_some_and(TodoOverlay::is_open);
    let mcp_open = tree
        .find::<McpOverlay>("mcp_overlay")
        .is_some_and(McpOverlay::is_open);
    let visible = if mcp_open {
        MCP_OVERLAY_LAYER
    } else if todo_open {
        TODO_OVERLAY_LAYER
    } else if artifacts_open {
        ARTIFACTS_OVERLAY_LAYER
    } else if plugin_list_open {
        PLUGIN_LIST_OVERLAY_LAYER
    } else if plan_open {
        PLAN_OVERLAY_LAYER
    } else if host_open {
        HOST_OVERLAY_LAYER
    } else {
        usize::from(prompt_open)
    };
    if let Some(dock) = tree.find_mut::<CommandDock>("command_dock") {
        dock.set_chat_visible(chat && visible == 0);
        dock.set_active_session(
            model
                .session()
                .key
                .as_ref()
                .map(norte_code_wire::SessionKey::as_str),
        );
    }
    let overlay_changed = tree
        .find::<modal_pane::ModalPane>("root")
        .is_none_or(|root| root.visible() != visible);
    if let Some(root) = tree.find_mut::<modal_pane::ModalPane>("root") {
        root.set_visible(visible);
    }
    if overlay_changed {
        let focus = match visible {
            MCP_OVERLAY_LAYER => "mcp_overlay",
            TODO_OVERLAY_LAYER => "todo_overlay",
            ARTIFACTS_OVERLAY_LAYER => "artifacts_overlay",
            PLUGIN_LIST_OVERLAY_LAYER => "plugin_list_overlay",
            HOST_OVERLAY_LAYER => "host_overlay",
            PLAN_OVERLAY_LAYER => "plan_overlay",
            1 => tree
                .find::<key_prompt::KeyPrompt>("key_prompt")
                .and_then(key_prompt::KeyPrompt::focus_id)
                .unwrap_or("composer"),
            _ => "composer",
        };
        tree.focus(focus);
    }
}

pub(crate) const PLAN_OVERLAY_LAYER: usize = 2;
/// Child indices of `modal_root`, in the order the nodes are added there.
/// They are named because a number that drifts from the tree hides the
/// overlay: it is marked invisible, never rendered, and never gets the Esc.
pub(crate) const HOST_OVERLAY_LAYER: usize = 3;
pub(crate) const PLUGIN_LIST_OVERLAY_LAYER: usize = 4;
pub(crate) const MCP_OVERLAY_LAYER: usize = 5;
pub(crate) const ARTIFACTS_OVERLAY_LAYER: usize = 6;
pub(crate) const TODO_OVERLAY_LAYER: usize = 7;

fn update_sessions(tree: &mut Tree, model: &UiModel, usage: crate::session_stats::SharedUsage) {
    let active = model
        .session()
        .key
        .as_ref()
        .map(|key| key.as_str().to_string());
    if let Some(page) = tree.find_mut::<sessions_page::SessionsPage>("sessions") {
        page.set_data(model.sessions.clone(), active, usage);
    }
}

pub(crate) fn update_models(tree: &mut Tree, model: &UiModel) {
    let mut key_status = std::collections::HashMap::new();
    if let Some(catalog) = model.catalog.as_ref() {
        for provider in &catalog.providers {
            let available = match provider.key_source {
                norte_code_wire::ProviderKeySource::Unknown => {
                    key_status::provider_has_key(&provider.provider_id, &provider.environment_keys)
                }
                norte_code_wire::ProviderKeySource::Missing => false,
                _ => true,
            };
            key_status.insert(
                provider.provider_id.clone(),
                ProviderKeyStatus {
                    available,
                    source: provider.key_source,
                    environment_keys: provider.environment_keys.clone(),
                },
            );
        }
    }
    let active = model
        .effective_model_selection()
        .map(|(provider, model)| (provider.to_owned(), model.to_owned()));
    if let Some(page) = tree.find_mut::<models_page::ModelsPage>("models") {
        page.set_data(ModelsData {
            models: model.models.clone(),
            key_status,
            active,
        });
    }
}

fn update_config(tree: &mut Tree, model: &UiModel) {
    if let Some(page) = tree.find_mut::<SettingsPage>("settings") {
        page.set_data(
            model,
            ConfigData {
                theme: crate::theme::theme_name(&model.preferences.theme).to_string(),
                thinking: model.preferences.reasoning.label().to_string(),
                send_mode: model.preferences.send_mode.label().to_string(),
                diff_mode: model.preferences.diff_mode.label().to_string(),
                rail_position: model.preferences.rail_position.label().to_string(),
                debug: model.preferences.debug,
                show_tool_output: model.preferences.show_tool_output,
                tool_verbosity: model.preferences.tool_verbosity,
                chart_density: model.preferences.chart_density,
                chart_contrast: model.preferences.chart_contrast,
                chart_dot_size: model.preferences.chart_dot_size,
            },
        );
    }
    if let Some(stream) = tree.find_mut::<Transcript>("stream") {
        stream.set_diff_mode(model.preferences.diff_mode);
        stream.set_tool_preferences(
            model.preferences.show_tool_output,
            model.preferences.tool_verbosity,
        );
    }
    if let Some(chat) = tree.find_mut::<ChatLayout>("chat") {
        chat.set_position(model.preferences.rail_position);
    }
    if let Some(telemetry) = tree.find_mut::<TelemetryPage>("telemetry") {
        telemetry.set_chart_preferences(
            model.preferences.chart_density,
            model.preferences.chart_contrast,
            model.preferences.chart_dot_size,
        );
    }
}

/// Repaint the status strip's captured colors after a theme change.
pub(crate) fn sync_theme(tree: &mut Tree, model: &UiModel) {
    let theme = model.preferences.catalog.theme(&model.preferences.theme);
    tree.visit_mut(|node| match node.id.as_str() {
        "status" => {
            node.styles = status_bar_style(&theme);
        }
        "composer" => {
            node.styles = composer_styles(&theme);
        }
        "hint" => {
            if let Some(hint) = node.view.as_any().downcast_mut::<ShortcutHint>() {
                hint.restyle(&theme);
            }
        }
        "state" => {
            if let Some(text) = node.view.as_any().downcast_mut::<Text>() {
                let observer = model.session().control_mode == raep_types::AttachMode::Observer;
                text.set_style(
                    TextStyle::default()
                        .fg(if observer {
                            theme.warning
                        } else {
                            theme.success
                        })
                        .bold(),
                );
                text.set_text(if observer {
                    "observer · Alt+C take control"
                } else {
                    READY
                });
            }
        }
        _ => {}
    });
}

/// Refresh the views from the latest model snapshot; called after data arrives.
pub(crate) fn refresh_views(tree: &mut Tree, model: &UiModel) {
    let usage = crate::session_stats::SharedUsage::clone(&model.telemetry_usage);
    update_sessions(
        tree,
        model,
        crate::session_stats::SharedUsage::clone(&usage),
    );
    update_models(tree, model);
    if let Some(page) = tree.find_mut::<TelemetryPage>("telemetry") {
        page.set_report(model.telemetry.clone(), usage);
        page.set_sessions(model.sessions.clone());
    }
    update_config(tree, model);
}

fn modal_root(frame: terminalui::Node) -> terminalui::Node {
    node(
        "root",
        modal_pane::ModalPane::new(vec![
            frame,
            node("key_prompt", key_prompt::KeyPrompt::new()),
            node("plan_overlay", plan_overlay::PlanOverlay::default()),
            node("host_overlay", host_overlay::HostOverlay::default()),
            node("plugin_list_overlay", PluginListOverlay::default()),
            node("mcp_overlay", McpOverlay::default()),
            node("artifacts_overlay", ArtifactsOverlay::default()),
            node("todo_overlay", TodoOverlay::default()),
        ]),
    )
}
