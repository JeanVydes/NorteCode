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
            session.control_mode = Some(norte_code_wire::ControlRole::Observer);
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
    kind: &norte_code_client::ReceivedKind,
    id: Option<&norte_code_wire::PublicTurnId>,
    session: &crate::session_state::SessionScopedState,
) -> bool {
    let ordinal = match kind {
        ServerEventKind::TurnPhase(t) => t.turn,
        ServerEventKind::TurnFinished(t) => t.turn,
        ServerEventKind::TurnStopped(t) => t.turn,
        ServerEventKind::TurnStarted(t) => t.turn,
        ServerEventKind::Delta(t) => t.turn,
        ServerEventKind::ToolStarted(t) => t.turn,
        ServerEventKind::ToolOutput(t) => t.turn,
        ServerEventKind::ToolFinished(t) => t.turn,
        ServerEventKind::InputAccepted(_) => None,
        _ => return false,
    };
    if id.is_some() && session.last_finished_id.as_ref() == id {
        return true;
    }
    if let (Some(id), Some(active)) = (id, session.active_turn.as_ref())
        && active.id != id.as_str()
        && !matches!(
            kind,
            ServerEventKind::TurnStarted(_) | ServerEventKind::InputAccepted(_)
        )
        && !matches!(kind, ServerEventKind::TurnPhase(p) if p.phase == norte_code_wire::TurnPhaseName::Started)
    {
        return true;
    }
    ordinal.is_some_and(|n| {
        session
            .active_runtime_turn
            .is_some_and(|current| n < current)
            || session.last_finished_turn.is_some_and(|closed| n <= closed)
    })
}

pub(super) fn settle(
    kind: &norte_code_client::ReceivedKind,
    id: Option<&norte_code_wire::PublicTurnId>,
    model: &mut crate::ui_model::UiModel,
) {
    let terminal = match kind {
        ServerEventKind::TurnFinished(finished) => Some(finished.turn),
        ServerEventKind::TurnStopped(stopped) => Some(stopped.turn),
        _ => None,
    };
    if let Some(ordinal) = terminal {
        let state = model.session_mut();
        if let Some(n) = ordinal.or(state.active_runtime_turn) {
            state.last_finished_turn = Some(n);
        }
        if let Some(id) = id {
            state.detached_job_turns.remove(id);
        }
        state.last_finished_id = id.cloned().or_else(|| {
            state
                .active_turn
                .as_ref()
                .and_then(|t| norte_code_wire::PublicTurnId::new(&t.id).ok())
        });
    }
}
