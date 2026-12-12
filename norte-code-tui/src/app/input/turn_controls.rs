//! Controller-only requests. The host, not the button or the command queue,
//! owns the active-turn lifetime.
use crate::app::event_fold::{notice, toast};
use crate::{client::UiCommand, ui, ui_model::UiModel};
/// Ask the host to stop waiting for the running call.
///
/// The turn and any child keep running as a job: this is not a cancel, so the
/// session stays busy and the answer arrives as a job report.
pub(super) fn detach_active_call(
    tree: &mut terminalui::Tree,
    commands: &mut Option<tokio::sync::mpsc::Sender<UiCommand>>,
    model: &mut UiModel,
) {
    if !model.session().can_write() {
        toast(tree, model.session().status(), ui::Tone::Warn);
        return;
    }
    let Some(session) = model.session().key.clone() else {
        notice(
            tree,
            "there is no session to detach the call from".to_string(),
            ui::Tone::Warn,
        );
        return;
    };
    let Some(commands) = commands.as_ref() else {
        return;
    };
    if commands.try_send(UiCommand::DetachTurn { session }).is_ok() {
        toast(tree, "Requested background execution", ui::Tone::Neutral);
    } else {
        toast(tree, "Background request not sent · retry", ui::Tone::Warn);
    }
}

/// Ask the host to cancel the running turn; keeps the TUI up.
pub(super) fn cancel_active_turn(
    tree: &mut terminalui::Tree,
    commands: &mut Option<tokio::sync::mpsc::Sender<UiCommand>>,
    model: &mut UiModel,
) -> bool {
    if !model.session().can_write() {
        toast(tree, model.session().status(), ui::Tone::Warn);
        return false;
    }
    let Some(active) = model.session().active_turn.as_ref() else {
        notice(
            tree,
            "Waiting for the host to identify the active turn".into(),
            ui::Tone::Warn,
        );
        return false;
    };
    let Some((commands, session)) = commands.as_ref().zip(model.session().key.clone()) else {
        return false;
    };
    if commands
        .try_send(UiCommand::CancelTurn {
            session,
            turn_id: active.id.clone(),
        })
        .is_err()
    {
        toast(tree, "Cancellation not sent · retry", ui::Tone::Warn);
        return false;
    }
    // The host reports the end of the turn (`TurnStopped`), and that is where
    // the transcript line and the interrupted tools come from: saying it here
    // as well gave one fact two lines.
    toast(tree, "cancelling the turn", ui::Tone::Neutral);
    false
}
