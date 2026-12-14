//! Attach, park and detach a session without disturbing other open tabs.
use crate::client::ClientEvent;
use crate::ui;
use crate::ui_model::{SessionAttachmentState, UiModel};

pub(super) fn apply_attached(
    tree: &mut terminalui::Tree,
    model: &mut UiModel,
    session: &norte_code_wire::SessionSummary,
    preserve_transcript: bool,
) -> bool {
    let title = session
        .title
        .clone()
        .unwrap_or_else(|| session.session_id.clone());

    // Opening a session mounts it: its state is created on first sight, and
    // the conversation being left is parked so it comes back intact.
    //
    // The exception is a session created by the first message of a draft: what
    // is on screen is already that session's own optimistic message, so it
    // stays where it is instead of being parked under the draft's placeholder.
    let key = norte_code_wire::SessionKey::new(session.session_id.clone());
    let already_open = model.registry.state(&key).is_some();
    let leaving = model.registry.focused().cloned();
    model.focus_session(&key);
    // The screen already holds this session's own optimistic message when the
    // host is confirming a draft's first send; only a real switch swaps.
    let same_screen = leaving.as_ref() == Some(&key) || preserve_transcript;
    if !same_screen {
        crate::app::swap_session_workspace(tree, model, leaving.as_ref());
    }
    if !already_open {
        let state = model.session_mut();
        state.attachment = SessionAttachmentState::Connecting;
        state.model.clone_from(&session.model);
        state.provider.clone_from(&session.provider);
        state.reasoning.clone_from(&session.reasoning);
        state.is_subagent = session.parent_session_id.is_some();
        state.title = Some(title);
    }
    true
}

pub(super) fn apply_detached(
    tree: &mut terminalui::Tree,
    model: &mut UiModel,
    reason: &crate::client_error::ClientError,
) -> bool {
    let reason = reason.to_string();
    model.session_mut().control_mode = None;
    model.session_mut().takeover_pending = false;
    model.session_mut().attachment = SessionAttachmentState::Failed {
        reason: reason.clone(),
    };
    if let Some(stream) = tree.find_mut::<ui::Transcript>("stream") {
        stream.push(ui::Item::Notice {
            text: reason,
            tone: ui::Tone::Error,
        });
    }
    true
}

pub(super) fn fold_host_event(event: &ClientEvent, model: &mut UiModel) {
    match event {
        ClientEvent::ServerInfo(info) => model.server_info = Some(info.clone()),
        ClientEvent::Liveness(live) => model.liveness = Some(live.clone()),
        ClientEvent::Readiness(ready) => model.readiness = Some(ready.clone()),
        ClientEvent::Quota(quota) => model.quota = Some(quota.clone()),
        _ => {}
    }
}
