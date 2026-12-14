//! Input dispatch: terminal events into tree events and app actions.

#[path = "input/key.rs"]
mod key;
#[path = "input/modals.rs"]
mod modals;
#[cfg(test)]
#[path = "../../tests/unit/app/input/mouse_session_tabs.rs"]
mod mouse_session_tabs_tests;
#[cfg(test)]
#[path = "../../tests/unit/app/input/multisession.rs"]
mod multisession_tests;
#[path = "input/navigation.rs"]
mod navigation;
#[path = "input/palette.rs"]
mod palette;
mod plugin_command;
mod preferences;
#[path = "input/selectors.rs"]
mod selectors;
#[path = "input/slash_actions.rs"]
mod slash_actions;
#[cfg(test)]
#[path = "../../tests/unit/app/input/slash_actions.rs"]
mod slash_actions_tests;
#[path = "input/slash_command.rs"]
mod slash_command;
#[path = "input/slash_suggestions.rs"]
mod slash_suggestions;

#[cfg(test)]
pub(in crate::app) use key::set_model as set_selected_model;

use std::{io, time::Duration};

use crossterm::event::{self, Event};

use crate::client::{ClientEvent, UiCommand};
use crate::config::ClientConfig;
use crate::ui;
use crate::ui_model::{Tab, UiModel};

use super::PollOutcome;
use super::drain::{
    drain_composer_actions, drain_config_actions, drain_control_action, drain_mcp_actions,
    drain_message_actions, drain_models_actions, drain_plugins_actions, drain_sessions_actions,
    drain_toasts,
};

use key::drain_key_prompt;
use palette::drain_palette;
use selectors::{drain_session_tabs, drain_tab_request};

pub(in crate::app) use key::{apply_key_intent, handle_key, open_key_prompt, set_model};
pub(in crate::app) use navigation::{digit_switches_tab, switch_tab, toggle_list_focus};

/// Fixed for the whole loop, including failed or dropped delivery slots.
pub(crate) enum InputMode {
    Standard,
    #[cfg(all(unix, any(test, feature = "local-prompt")))]
    Local(norte_code_wire::SessionKey),
}

/// Which terminal event woke the loop.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum InputKind {
    Key,
    Mouse,
    Other,
}

/// How input events are folded into the model.
pub(in crate::app) fn poll_event(
    mode: &InputMode,
    tree: &mut terminalui::Tree,
    commands: &mut Option<tokio::sync::mpsc::Sender<UiCommand>>,
    events: &mut Option<tokio::sync::mpsc::Receiver<ClientEvent>>,
    model: &mut UiModel,
    config: Option<&ClientConfig>,
    timeout: Duration,
) -> io::Result<PollOutcome> {
    // A queued F8/F10 pair cannot authorize spending. Arm only after the
    // confirmation hint has painted and the terminal input queue was empty.
    if matches!(mode, InputMode::Standard)
        && let Some(page) = model.review.as_mut()
        && page.awaits_quiet_input()
        && !event::poll(Duration::ZERO)?
    {
        page.observed_quiet_input();
    }
    if !event::poll(timeout)? {
        return Ok(PollOutcome::Idle);
    }
    let event = event::read()?;
    #[cfg(all(unix, any(test, feature = "local-prompt")))]
    if let InputMode::Local(target) = mode {
        let quit = crate::session_state::settled_projection::input(model, tree, target, event);
        ui::sync_views(tree, model);
        return Ok(if quit {
            PollOutcome::Quit
        } else {
            PollOutcome::Event(InputKind::Other)
        });
    }
    let previous = model.preferences.clone();
    if crate::private_review::handle(model, &event) {
        return Ok(PollOutcome::Event(InputKind::Other));
    }
    let outcome = match event {
        Event::Key(key) => {
            let quit = handle_key(tree, key, commands, events, model, config);
            Ok(if quit {
                PollOutcome::Quit
            } else {
                PollOutcome::Event(InputKind::Key)
            })
        }
        Event::Mouse(mouse) if clear_overlay_open(tree) => {
            let action = tree
                .find_mut::<ui::ClearDataOverlay>("clear_data_overlay")
                .and_then(|overlay| overlay.mouse(mouse));
            handle_clear_action(tree, commands.as_ref(), action);
            Ok(PollOutcome::Event(InputKind::Mouse))
        }
        Event::Mouse(mouse) => {
            if let Some(composer) = tree.find_mut::<ui::Composer>("composer") {
                composer.hover(mouse.column, mouse.row);
            }
            let input = terminalui::InputEvent::from(Event::Mouse(mouse));
            // Only scope wheel on a verified painted chat surface. Drag/release
            // retain capture even outside the widget; overlays use their own dispatch.
            if matches!(
                mouse.kind,
                crossterm::event::MouseEventKind::ScrollUp
                    | crossterm::event::MouseEventKind::ScrollDown
            ) && !key::overlay_owns_enter(tree)
                && tree
                    .hit_test(mouse.column, mouse.row)
                    .is_some_and(|h| matches!(h.id, "stream" | "rail"))
            {
                let _ = tree.handle_event_at(&input);
            } else {
                let _ = tree.handle_event(&input);
            }
            drain_tab_request(tree, model);
            // The strip of open sessions answers clicks, and it sits in the
            // frame rather than in a page, so it is drained here.
            drain_session_tabs(tree, model, commands.as_ref());
            drain_models_actions(tree, commands, model);
            drain_plugins_actions(tree, commands);
            drain_mcp_actions(tree, commands);
            drain_message_actions(tree, commands, model);
            drain_composer_actions(tree, commands, model);
            drain_control_action(tree, commands.as_ref(), model);
            drain_toasts(tree);
            if drain_config_actions(tree, model) {
                ui::refresh_views(tree, model);
            }
            drain_sessions_actions(tree, commands, model);
            drain_older_history(tree, commands, model);
            ui::sync_views(tree, model);
            Ok(PollOutcome::Event(InputKind::Mouse))
        }
        other if clear_overlay_open(tree) => {
            let _ = other;
            Ok(PollOutcome::Event(InputKind::Other))
        }
        other => {
            let input = terminalui::InputEvent::from(other);
            let _ = tree.handle_event(&input);
            drain_composer_actions(tree, commands, model);
            ui::sync_views(tree, model);
            Ok(PollOutcome::Event(InputKind::Other))
        }
    };
    if model.preferences != previous {
        ui::refresh_views(tree, model);
        if let Err(error) = crate::config::save_preferences(&model.preferences) {
            super::event_fold::toast(
                tree,
                &format!("Could not save preferences: {error}"),
                ui::Tone::Warn,
            );
        }
    }
    outcome
}

pub(in crate::app) use navigation::{cycle_theme, scroll_page};

pub(in crate::app) fn settle_input(
    tree: &mut terminalui::Tree,
    commands: &mut Option<tokio::sync::mpsc::Sender<UiCommand>>,
    model: &mut UiModel,
) {
    drain_older_history(tree, commands, model);
    drain_palette(tree, commands, model);
    if let Some(prompt) = tree.find_mut::<ui::KeyPrompt>("key_prompt") {
        prompt.drain();
    }
    drain_key_prompt(tree, commands.as_ref());
    drain_models_actions(tree, commands, model);
    drain_sessions_actions(tree, commands, model);
    let modal_focus = tree
        .find::<ui::SessionsPage>("sessions")
        .and_then(ui::SessionsPage::focus_id)
        .or_else(|| {
            tree.find::<ui::ModelsPage>("models")
                .and_then(ui::ModelsPage::focus_id)
        })
        .map(str::to_owned)
        .or_else(|| (model.tab == Tab::Sessions).then(|| "sessions".to_owned()))
        .or_else(|| (model.tab == Tab::Models).then(|| "models".to_owned()));
    if let Some(id) = modal_focus {
        tree.focus(&id);
    }
    drain_plugins_actions(tree, commands);
    drain_message_actions(tree, commands, model);
    drain_composer_actions(tree, commands, model);
    drain_control_action(tree, commands.as_ref(), model);
    drain_toasts(tree);
    if drain_config_actions(tree, model) {
        ui::refresh_views(tree, model);
    }
    drain_tab_request(tree, model);
    drain_session_tabs(tree, model, commands.as_ref());
    ui::sync_views(tree, model);
}

fn drain_older_history(
    tree: &mut terminalui::Tree,
    commands: &mut Option<tokio::sync::mpsc::Sender<UiCommand>>,
    model: &UiModel,
) {
    let Some(stream) = tree.find_mut::<ui::Transcript>("stream") else {
        return;
    };
    let Some(query) = stream.take_history_query() else {
        return;
    };
    let queued = model
        .session()
        .key
        .clone()
        .zip(commands.as_ref())
        .is_some_and(|(session, commands)| {
            commands
                .try_send(UiCommand::FetchOlderHistory {
                    session,
                    query: query.clone(),
                })
                .is_ok()
        });
    if !queued {
        stream.fail_history_query(&query, "not connected or command queue full");
    }
}

use modals::clear_overlay_open;
fn handle_clear_action(
    tree: &mut terminalui::Tree,
    commands: Option<&tokio::sync::mpsc::Sender<UiCommand>>,
    action: Option<ui::ClearAction>,
) {
    let Some(action) = action else {
        return;
    };
    let error = match action {
        ui::ClearAction::Cancel => None,
        ui::ClearAction::Confirm => match commands {
            Some(commands) => commands
                .try_send(UiCommand::ClearData)
                .err()
                .map(|error| format!("Could not start: {error}")),
            None => Some("Service disconnected; nothing was cleared".to_owned()),
        },
    };
    if let Some(overlay) = tree.find_mut::<ui::ClearDataOverlay>("clear_data_overlay") {
        if let Some(error) = error {
            overlay.fail(error);
        } else {
            overlay.close();
        }
    }
}

fn handle_clear_key(
    tree: &mut terminalui::Tree,
    commands: Option<&tokio::sync::mpsc::Sender<UiCommand>>,
    key: crossterm::event::KeyEvent,
) -> bool {
    if !clear_overlay_open(tree) {
        return false;
    }
    let action = tree
        .find_mut::<ui::ClearDataOverlay>("clear_data_overlay")
        .and_then(|overlay| overlay.key(key));
    handle_clear_action(tree, commands, action);
    true
}
