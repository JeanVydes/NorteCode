//! Drains view-owned actions into client commands.

#[path = "drain/pages.rs"]
mod pages;

use crate::attachment::ComposerAction;
use crate::client::UiCommand;
use crate::ui;
use crate::ui_model::UiModel;

use super::event_fold::push_attachment_notice;
pub(in crate::app) use pages::{
    drain_config_actions, drain_mcp_actions, drain_models_actions, drain_plugins_actions,
    drain_sessions_actions,
};

pub(in crate::app) fn drain_message_actions(
    tree: &mut terminalui::Tree,
    commands: &mut Option<tokio::sync::mpsc::Sender<UiCommand>>,
    model: &UiModel,
) {
    use crate::ui::MessageAction;
    let Some(stream) = tree.find_mut::<ui::Transcript>("stream") else {
        return;
    };
    let actions = stream.take_message_actions();
    let Some(session) = model.session().key.clone() else {
        return;
    };
    for action in actions {
        let command = match action {
            MessageAction::Fork { turn } => UiCommand::Fork {
                session: session.clone(),
                turn,
            },
            MessageAction::Rewind { turn } if model.session().can_write() => UiCommand::Rewind {
                session: session.clone(),
                turn,
            },
            MessageAction::Rewind { .. } => {
                super::event_fold::toast(
                    tree,
                    "Take control before rewinding shared history",
                    ui::Tone::Warn,
                );
                continue;
            }
        };
        if commands
            .as_ref()
            .is_none_or(|tx| tx.try_send(command).is_err())
        {
            super::event_fold::toast(
                tree,
                "Command was not sent; reconnect or retry",
                ui::Tone::Warn,
            );
        }
    }
}

pub(in crate::app) fn drain_toasts(tree: &mut terminalui::Tree) {
    let requests = tree
        .find_mut::<ui::Transcript>("stream")
        .map(ui::Transcript::take_toasts)
        .unwrap_or_default();
    for request in requests {
        super::event_fold::toast(tree, &request.text, request.tone);
    }
}

pub(in crate::app) fn drain_control_action(
    tree: &mut terminalui::Tree,
    commands: Option<&tokio::sync::mpsc::Sender<UiCommand>>,
    model: &mut UiModel,
) {
    if tree
        .find_mut::<terminalui::components::button::Button>("take_control")
        .is_some_and(terminalui::components::button::Button::take_pressed)
    {
        request_control(tree, commands, model);
    }
}

pub(in crate::app) fn request_control(
    tree: &mut terminalui::Tree,
    commands: Option<&tokio::sync::mpsc::Sender<UiCommand>>,
    model: &mut UiModel,
) {
    if !model.session().observer() || model.session().takeover_pending {
        return;
    }
    let submitted = commands
        .zip(model.session().key.clone())
        .is_some_and(|(tx, session)| tx.try_send(UiCommand::TakeControl(session)).is_ok());
    if submitted {
        model.session_mut().takeover_pending = true;
        super::event_fold::toast(tree, "Requesting control from the host", ui::Tone::Neutral);
    } else {
        super::event_fold::toast(
            tree,
            "Control request not sent · Ctrl+R to reconnect",
            ui::Tone::Warn,
        );
    }
}

pub(in crate::app) fn drain_composer_actions(
    tree: &mut terminalui::Tree,
    commands: &mut Option<tokio::sync::mpsc::Sender<UiCommand>>,
    model: &mut UiModel,
) {
    let actions = tree
        .find_mut::<ui::Composer>("composer")
        .map(ui::Composer::take_actions)
        .unwrap_or_default();
    for action in actions {
        match action {
            ComposerAction::Notice(notice) => push_attachment_notice(tree, &notice),
            ComposerAction::Attach(attachment) => {
                if let Err(error) = crate::attachment::validate(model, &attachment.mime) {
                    push_attachment_notice(tree, &error.into());
                    continue;
                }
                if let Some(session) = model.session().key.clone() {
                    if let Some(commands) = commands.as_ref() {
                        let _ = commands.try_send(UiCommand::Upload {
                            session,
                            attachment,
                        });
                    }
                } else if let Some(composer) = tree.find_mut::<ui::Composer>("composer") {
                    composer.insert_pending(attachment);
                }
            }
        }
    }
}
