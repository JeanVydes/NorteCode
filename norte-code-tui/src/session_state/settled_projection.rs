//! UI side of an exclusive sequential text mount. No parallel stream or cursor.
//! Only the shared client's settled-answer callback may offer this projection.
use super::SessionScopedState;
use crate::{
    ui,
    ui_model::{SessionAttachmentState, TurnState, UiModel},
};
use futures_util::{FutureExt, future::BoxFuture};
use norte_code_wire::SessionKey;
use raep_types_v2::{ContentPart, ExecutionId, Message, MessageId, Observed, SessionId};
use terminalui::Tree;
use tokio::sync::oneshot;

// The single slot belongs to the registered session, not the task or tab index.
// Replacing it drops the pending receipt even if the logical key is reused.
pub(super) enum Projection {
    Waiting {
        prior: usize,
        receiver: oneshot::Receiver<Delivery>,
        #[cfg(unix)]
        input: Option<oneshot::Sender<String>>,
    },
    Applied {
        execution: ExecutionId,
        message: MessageId,
    },
}

pub(super) struct Delivery {
    execution: ExecutionId,
    message: MessageId,
    text: String,
    receipt: oneshot::Sender<()>,
}

fn exclusively_idle(state: &SessionScopedState, target: &SessionKey) -> bool {
    state.key.as_ref() == Some(target)
        && state.attachment == SessionAttachmentState::Disconnected
        && state.turn == TurnState::Idle
        && state.active_turn.is_none()
        && state.active_runtime_turn.is_none()
        && state.control_mode.is_none()
        && !state.takeover_pending
}

fn mount(
    model: &mut UiModel,
    tree: &Tree,
    session: &SessionId,
    prior: usize,
) -> Option<impl FnOnce(Observed<Message>) -> BoxFuture<'static, bool> + Send + use<>> {
    let target = SessionKey::new(session.as_str());
    let state = model.registry.state(&target)?;
    let stream = tree.find::<ui::Transcript>("stream")?;
    if model.registry.focused() != Some(&target)
        || !exclusively_idle(state, &target)
        || matches!(state.projection, Some(Projection::Applied { .. })) != (prior != 0)
        || stream.items().len() != prior
        || !stream.can_append_without_trim()
    {
        return None;
    }
    let (send, receive) = oneshot::channel();
    model.session_mut().projection = Some(Projection::Waiting {
        prior,
        receiver: receive,
        #[cfg(unix)]
        input: None,
    });
    Some(move |answer: Observed<Message>| {
        async move {
            let mut text = String::new();
            for part in answer.value.content.as_slice() {
                let ContentPart::Text(fragment) = part else {
                    return false;
                };
                text.push_str(fragment);
            }
            let (receipt, applied) = oneshot::channel();
            let queued = send.send(Delivery {
                execution: answer.execution,
                message: answer.value.id,
                text,
                receipt,
            });
            queued.is_ok() && applied.await.is_ok()
        }
        .boxed()
    })
}

// A synchronous UI turn never waits on the network. No default snapshot:
// losing the target while the request is running must not recreate a tab.
fn fold_ready(model: &mut UiModel, tree: &mut Tree, target: &SessionKey) {
    if model.registry.state(target).is_none() {
        return;
    }
    let state = model.registry.state_mut(target);
    let Some(Projection::Waiting {
        receiver, prior, ..
    }) = &mut state.projection
    else {
        return;
    };
    let Ok(delivery) = receiver.try_recv() else {
        return;
    };
    let prior = *prior;
    state.projection = None;
    if delivery.receipt.is_closed() || !exclusively_idle(state, target) {
        return;
    }
    let applied = if model.registry.focused() == Some(target) {
        append(tree, prior, delivery.text)
    } else {
        let Some(mut parked) = model.workspace.take(target) else {
            return;
        };
        let applied = parked
            .transcript
            .as_mut()
            .is_some_and(|view| append(view, prior, delivery.text));
        model.workspace.put(target, parked);
        applied
    };
    if applied {
        // The latest response keeps typed identity with the owning session,
        // never in the legacy turn field or via a guessed numeric turn.
        model.registry.state_mut(target).projection = Some(Projection::Applied {
            execution: delivery.execution,
            message: delivery.message,
        });
        let _ = delivery.receipt.send(());
    }
}

fn append(tree: &mut Tree, prior: usize, text: String) -> bool {
    let Some(stream) = tree.find_mut::<ui::Transcript>("stream") else {
        return false;
    };
    if stream.items().len() != prior || !stream.can_append_without_trim() {
        return false;
    }
    stream.push(ui::Item::Assistant { text, turn: None });
    matches!(
        stream.items().get(prior),
        Some(ui::Item::Assistant { turn: None, .. })
    )
}

// Dispatch before *all* normal key, paste, mouse and preference handlers.
// The immutable mode survives loss of a mounted receiver or a rejected fold.
#[cfg(unix)]
pub(crate) fn input(
    model: &mut UiModel,
    tree: &mut Tree,
    target: &SessionKey,
    event: crossterm::event::Event,
) -> bool {
    use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};
    use local::{INVALID, UNKNOWN};
    const TEXT_BYTES: usize = 8 * 1024;
    let Event::Key(key) = event else {
        return false;
    };
    if key.kind == KeyEventKind::Release {
        return false;
    }
    if key.code == KeyCode::Char('q') && key.modifiers == KeyModifiers::CONTROL {
        return true;
    }
    if model.registry.focused() != Some(target)
        || !exclusively_idle(model.session(), target)
        || tree.focused_id() != Some("composer")
    {
        return false;
    }
    let state = model.session_mut();
    let Some(Projection::Waiting {
        input: slot @ Some(_),
        ..
    }) = &mut state.projection
    else {
        return false;
    };
    match (key.modifiers, key.code) {
        (KeyModifiers::NONE, KeyCode::Enter) if key.kind == KeyEventKind::Press => {
            let Some(composer) = tree.find_mut::<ui::Composer>("composer") else {
                return false;
            };
            let draft = composer.draft();
            let text = draft.text();
            if !draft.spans().is_empty()
                || text.len() > TEXT_BYTES
                || text.trim().is_empty()
                || text.trim_start().starts_with('/')
            {
                state.local_status = Some(INVALID);
            } else if let Some(send) = slot.take() {
                state.local_status = if send.send(text.to_owned()).is_ok() {
                    composer.clear();
                    Some("Waiting for the answer · Ctrl-Q leaves without cancelling")
                } else {
                    Some(UNKNOWN)
                };
            }
        }
        (KeyModifiers::NONE | KeyModifiers::SHIFT, KeyCode::Char(ch)) if !ch.is_control() => {
            if let Some(composer) = tree.find_mut::<ui::Composer>("composer") {
                // Retain the first excess character so Enter cannot silently send a prefix.
                let length = composer.draft().text().len();
                if length <= TEXT_BYTES {
                    composer.insert_draft_char(ch);
                }
                if length.saturating_add(ch.len_utf8()) > TEXT_BYTES {
                    state.local_status = Some(INVALID);
                }
            }
        }
        (
            KeyModifiers::NONE,
            KeyCode::Left
            | KeyCode::Right
            | KeyCode::Home
            | KeyCode::End
            | KeyCode::Backspace
            | KeyCode::Delete,
        ) => {
            let _ = tree.handle_event(&terminalui::InputEvent::from(event));
        }
        _ => {}
    }
    false
}

#[cfg(unix)]
pub(crate) mod local;

#[cfg(test)]
#[path = "../../tests/unit/settled_projection.rs"]
mod tests;

#[cfg(all(test, unix))]
#[path = "../../tests/unit/settled_projection/pty.rs"]
mod pty;
