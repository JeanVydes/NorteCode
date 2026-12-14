//! Route one scoped event, keeping application distinct from visible invalidation.
use super::super::attachment_state;
use super::{ClientEvent, TurnState, UiCommand, UiModel, fold_scoped_event, toast};
use crate::ui;
use norte_code_client::{DecodedEvent, ReceivedKind};
use norte_code_wire::{Delta, SessionKey, TurnPhaseName, events::DeltaEvent};
use tokio::sync::mpsc::Sender;

#[derive(Debug, PartialEq, Eq)]
enum Application {
    Applied { changed: bool },
    Unverified { changed: bool },
    Rejected,
}

// Only the turn-bound text and phase projections have a checked application
// result here. A local control snapshot or a synthetic error is not one.
fn tracked(frame: &DecodedEvent, target: &SessionKey) -> bool {
    frame.seq.is_some()
        && frame.session.as_ref() == Some(target)
        && matches!(
            &frame.kind,
            ReceivedKind::TurnStarted(_)
                | ReceivedKind::TurnPhase(_)
                | ReceivedKind::Delta(DeltaEvent {
                    delta: Delta::Text { .. },
                    ..
                })
        )
}

pub(super) fn route(
    model: &mut UiModel,
    tree: &mut terminalui::Tree,
    target: &SessionKey,
    event: ClientEvent,
    commands: &mut Option<Sender<UiCommand>>,
) -> bool {
    let focused = model.session().key.as_ref() == Some(target);
    // Local replies, connection notices and unsequenced frames retain their
    // own behavior. In particular a history refresh is not a stream delivery.
    match event {
        ClientEvent::Server(frame) if tracked(&frame, target) => {
            let result = apply(model, tree, target, frame, commands);
            // A future application receipt belongs here, before converting
            // the result to the legacy redraw hint. Painting can happen later.
            match result {
                Application::Applied { changed } | Application::Unverified { changed } => changed,
                // The focused stream has always requested refresh even when
                // a stale frame is discarded. Parked rejections never did.
                Application::Rejected => focused,
            }
        }
        other if focused => fold_scoped_event(other, tree, model, commands),
        other => fold_parked_event(model, tree, target, other, commands).unwrap_or(false),
    }
}

fn apply(
    model: &mut UiModel,
    tree: &mut terminalui::Tree,
    target: &SessionKey,
    frame: Box<DecodedEvent>,
    commands: &mut Option<Sender<UiCommand>>,
) -> Application {
    let phase = match &frame.kind {
        ReceivedKind::TurnStarted(_) => Some(TurnPhaseName::Started),
        ReceivedKind::TurnPhase(event) => Some(event.phase),
        _ => None,
    };
    let turn = frame.turn_id.clone();
    let owns_turn = |model: &UiModel| {
        model
            .registry
            .state(target)
            .and_then(|state| state.active_turn.as_ref())
            .zip(turn.as_ref())
            .is_some_and(|(active, id)| active.id == id.as_str())
    };
    let owned_before = owns_turn(model);
    let changed = if model.session().key.as_ref() == Some(target) {
        if attachment_state::outdated(&frame.kind, frame.turn_id.as_ref(), model.session()) {
            return Application::Rejected;
        }
        let changed = fold_scoped_event(ClientEvent::Server(frame), tree, model, commands);
        if tree.find::<ui::Transcript>("stream").is_none() {
            return Application::Rejected;
        }
        changed
    } else {
        let Some(changed) =
            fold_parked_event(model, tree, target, ClientEvent::Server(frame), commands)
        else {
            return Application::Rejected;
        };
        changed
    };

    // The legacy transcript still displays unbound deltas. Displaying them
    // cannot certify that they were applied to the turn named by this frame.
    // Inspect the target registry entry even after a parked fold restored focus.
    let verified = match phase {
        Some(TurnPhaseName::Queued) => turn.is_some(),
        Some(TurnPhaseName::Started) => owns_turn(model),
        _ => owned_before && owns_turn(model),
    };
    if verified {
        Application::Applied { changed }
    } else {
        Application::Unverified { changed }
    }
}

fn fold_parked_event(
    model: &mut UiModel,
    tree: &mut terminalui::Tree,
    target: &SessionKey,
    event: ClientEvent,
    commands: &mut Option<Sender<UiCommand>>,
) -> Option<bool> {
    let state = model.registry.state(target)?;
    if let ClientEvent::Server(incoming) = &event
        && attachment_state::outdated(&incoming.kind, incoming.turn_id.as_ref(), state)
    {
        return None;
    }
    let previous_turn = state.turn;
    let previous_attachment = state.attachment.clone();
    let compaction_dock_message = match &event {
        ClientEvent::SendFailed {
            reason: crate::client_error::ClientError::Compact(_),
        } => Some("Compaction failed"),
        ClientEvent::Server(event) => match &event.kind {
            norte_code_wire::ServerEventKind::CompactionFinished(finished) => {
                Some(if finished.error.is_some() {
                    "Compaction failed"
                } else if finished.compacted {
                    "Context compacted"
                } else {
                    "Nothing to compact"
                })
            }
            _ => None,
        },
        _ => None,
    };
    let detached_job_turn = match &event {
        ClientEvent::Server(event) => {
            let state = model.registry.state_mut(target);
            match &event.kind {
                norte_code_wire::ServerEventKind::TurnFinished(_)
                | norte_code_wire::ServerEventKind::TurnStopped(_) => event
                    .turn_id
                    .as_ref()
                    .is_some_and(|id| state.detached_job_turns.remove(id)),
                _ => false,
            }
        }
        _ => false,
    };
    let end_status = if previous_turn == TurnState::Idle {
        None
    } else {
        match &event {
            ClientEvent::Server(frame) => match &frame.kind {
                norte_code_wire::ServerEventKind::TurnStopped(_) => Some("stopped"),
                norte_code_wire::ServerEventKind::TurnFinished(end) => {
                    Some(if end.cancelled { "stopped" } else { "finished" })
                }
                _ => None,
            },
            _ => None,
        }
    };
    let mut parked = model.workspace.take(target).unwrap_or_default();
    let visible = model.registry.replace_focus(Some(target.clone()));
    fold_scoped_event(event, parked.transcript_tree(), model, commands);
    let changed =
        previous_turn != model.session().turn || previous_attachment != model.session().attachment;
    if let Some(message) = compaction_dock_message
        && let Some(dock) = tree.find_mut::<ui::CommandDock>("command_dock")
    {
        dock.finish_progress_for_session(target.as_str(), message);
    }
    model.registry.replace_focus(visible);
    model.workspace.put(target, parked);
    if let Some(status) = end_status
        && !detached_job_turn
    {
        let title = model
            .registry
            .state(target)
            .and_then(|state| state.title.as_deref())
            .unwrap_or(target.as_str());
        toast(
            tree,
            &format!("{title} {status} its turn"),
            ui::Tone::Neutral,
        );
    }
    Some(changed || end_status.is_some())
}

#[cfg(test)]
#[path = "../../../tests/unit/app/event_fold/session_delivery.rs"]
mod tests;
