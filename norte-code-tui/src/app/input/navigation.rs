//! Tab and list navigation helpers.

use crate::ui;
use crate::ui_model::{Tab, UiModel};

pub(in crate::app) fn switch_tab(tree: &mut terminalui::Tree, model: &mut UiModel, tab: Tab) {
    model.tab = tab;
    ui::sync_views(tree, model);
    if tree
        .find::<ui::ModalPane>("root")
        .is_none_or(|root| root.visible() == 0)
    {
        let target = match tab {
            Tab::Chat => "composer",
            Tab::Sessions => "sessions",
            Tab::Models => "models",
            Tab::Telemetry => "telemetry",
            Tab::Settings => "settings",
        };
        tree.focus(target);
    }
}

pub(in crate::app) fn digit_switches_tab(tree: &terminalui::Tree, model: &UiModel) -> bool {
    model.tab != Tab::Chat
        && model.tab != Tab::Models
        && !(model.tab == Tab::Telemetry && telemetry_rankings_focused(tree))
}

pub(in crate::app) fn toggle_list_focus(tree: &mut terminalui::Tree, tab: Tab) {
    match tab {
        Tab::Telemetry => {
            if let Some(page) = tree.find_mut::<ui::TelemetryPage>("telemetry") {
                page.toggle_focus();
            }
        }
        Tab::Settings => {
            if let Some(page) = tree.find_mut::<ui::SettingsPage>("settings") {
                page.toggle_focus();
            }
        }
        Tab::Chat | Tab::Sessions | Tab::Models => {}
    }
}

fn telemetry_rankings_focused(tree: &terminalui::Tree) -> bool {
    tree.find::<ui::TelemetryPage>("telemetry")
        .is_some_and(ui::TelemetryPage::is_leaderboard_focused)
}

/// Move to the next or previous open session, keeping every one of them.
pub(in crate::app) fn cycle_session(
    tree: &mut terminalui::Tree,
    model: &mut UiModel,
    forward: bool,
) {
    let open = model.registry.ordered();
    if open.len() < 2 {
        return;
    }
    let current = model
        .registry
        .focused()
        .and_then(|focused| open.iter().position(|key| *key == focused));
    let next = match (current, forward) {
        (Some(index), true) => (index + 1) % open.len(),
        (Some(index), false) => (index + open.len() - 1) % open.len(),
        (None, _) => 0,
    };
    let target = open[next].clone();
    let leaving = model.registry.focused().cloned();
    model.focus_session(&target);
    super::super::swap_session_workspace(tree, model, leaving.as_ref());
    ui::sync_views(tree, model);
}
