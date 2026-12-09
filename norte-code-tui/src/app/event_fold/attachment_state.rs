//! Authority and replay freshness are separate from the turn's visual state.
use crate::{ui, ui_model::UiModel};
use norte_code_wire::{AttachmentStateEvent, ServerEventKind};
pub(super) fn apply(
    snapshot: &AttachmentStateEvent,
    tree: &mut terminalui::Tree,
    model: &mut UiModel,
) -> bool {
    let session = model.session_mut();
    if snapshot.revoked {
        if snapshot.client_id.is_some() && session.client_id == snapshot.client_id {
            session.control_mode = Some(raep_types::AttachMode::Observer);
            session.takeover_pending = false;
            crate::app::event_fold::toast(
                tree,
                "Another client took control · Alt+C to request it back",
                ui::Tone::Warn,
            );
        }
        return false;
    }
    if session.client_id.is_some()
        && snapshot.client_id.is_some()
        && session.client_id != snapshot.client_id
    {
        return false;
    }
    let requested = std::mem::take(&mut session.takeover_pending);
    if snapshot.client_id.is_some() {
        session.client_id.clone_from(&snapshot.client_id);
    }
    session.control_mode = Some(snapshot.mode.clone());
    if requested {
        if session.observer() {
            crate::app::event_fold::toast(
                tree,
                "Still read-only · host did not transfer control",
                ui::Tone::Warn,
            );
        } else {
            crate::app::event_fold::toast(tree, "You now control this session", ui::Tone::Neutral);
        }
    }
    true
}

pub(super) fn outdated(
    kind: &ServerEventKind,
    session: &crate::session_state::SessionScopedState,
) -> bool {
    let active = session
        .active_turn
        .as_ref()
        .and_then(|t| ui::parse_turn(Some(&t.id)));
    let numbered = match kind {
        ServerEventKind::TurnPhase(t) => Some(t.turn),
        ServerEventKind::TurnFinished(t) => Some(t.turn),
        ServerEventKind::TurnStopped(t) => t.turn,
        ServerEventKind::TurnStarted(t) => Some(t.turn),
        ServerEventKind::Delta(t) => Some(t.turn),
        ServerEventKind::InputAccepted(t) => ui::parse_turn(Some(&t.turn_id)),
        ServerEventKind::TurnActive(t) => ui::parse_turn(Some(&t.turn.turn_id)),
        _ => None,
    };
    numbered.is_some_and(|n| {
        active.is_some_and(|current| n < current)
            || session.last_finished_turn.is_some_and(|closed| n <= closed)
    })
}
