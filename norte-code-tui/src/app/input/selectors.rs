//! Header and selector changes after the tree has handled an event.

use crate::ui;
use crate::ui_model::{Tab, UiModel};

use super::switch_tab;

/// Apply a click on the strip of open sessions.
///
/// Focusing a tab brings that session forward without disturbing the others;
/// closing one forgets its state. Closing the focused session falls back to
/// whatever session is still open.
pub(in crate::app) fn drain_session_tabs(
    tree: &mut terminalui::Tree,
    model: &mut UiModel,
    commands: Option<&tokio::sync::mpsc::Sender<crate::client::UiCommand>>,
) {
    let Some(action) = tree
        .find_mut::<ui::SessionTabs>("session_tabs")
        .and_then(ui::SessionTabs::take_action)
    else {
        return;
    };
    let opens_chat = matches!(&action, ui::SessionTabsAction::Focus(_));
    let is_draft = |id: &str| id == crate::ui_model::DRAFT_TAB_ID;
    match action {
        ui::SessionTabsAction::Focus(id) if is_draft(&id) => {
            if let Some(leaving) = model.registry.focused().cloned() {
                model.unfocus_session();
                super::super::swap_session_workspace(tree, model, Some(&leaving));
            }
        }
        ui::SessionTabsAction::Close(id) if is_draft(&id) => {
            if let Some(next) = model.registry.ordered().first().map(|key| (*key).clone()) {
                model.focus_session(&next);
                super::super::swap_session_workspace(tree, model, None);
            } else {
                model.unfocus_session();
                if let Some(transcript) = tree.find_mut::<ui::Transcript>("stream") {
                    transcript.clear_all();
                }
                if let Some(composer) = tree.find_mut::<ui::Composer>("composer") {
                    composer.clear_all();
                }
            }
        }
        ui::SessionTabsAction::Focus(id) => {
            let target = norte_code_wire::SessionKey::new(id);
            let leaving = model.registry.focused().cloned();
            if leaving.as_ref() != Some(&target) {
                model.focus_session(&target);
                super::super::swap_session_workspace(tree, model, leaving.as_ref());
            }
        }
        ui::SessionTabsAction::Close(id) => {
            let key = norte_code_wire::SessionKey::new(id);
            if let Some(commands) = commands
                && matches!(
                    commands.try_send(crate::client::UiCommand::CloseSessionTab(key.clone())),
                    Err(tokio::sync::mpsc::error::TrySendError::Full(_))
                )
            {
                return;
            }
            let was_focused = model.registry.focused() == Some(&key);
            model.forget_session(&key);
            model.workspace.forget(&key);
            if was_focused {
                let next = model.registry.ordered().first().map(|key| (*key).clone());
                if let Some(next) = next {
                    model.focus_session(&next);
                }
                crate::app::restore_session_workspace(tree, model);
            }
        }
    }
    if opens_chat {
        switch_tab(tree, model, Tab::Chat);
    } else {
        ui::sync_views(tree, model);
    }
}

/// Apply a tab the header reported as clicked.
pub(in crate::app) fn drain_tab_request(tree: &mut terminalui::Tree, model: &mut UiModel) {
    if let Some(header) = tree.find_mut::<ui::Header>("header")
        && let Some(tab) = header.take_requested_tab()
    {
        switch_tab(tree, model, tab);
    }
}
