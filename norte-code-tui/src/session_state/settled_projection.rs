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
        replay_gap: bool,
        receiver: oneshot::Receiver<Delivery>,
        input: Option<oneshot::Sender<String>>,
        cancel: Option<oneshot::Sender<()>>,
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
        replay_gap: false,
        input: None,
        cancel: None,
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
    if stream.items().len() != prior || !stream.can_append_answer() {
        return false;
    }
    stream.push(ui::Item::Assistant { text, turn: None });
    matches!(
        stream.items().get(prior),
        Some(ui::Item::Assistant { turn: None, .. })
    )
}

/// Submit from the regular composer. The shared client owns admission,
/// correlation, recovery and the settled answer receipt.
pub(crate) fn submit(model: &mut UiModel, tree: &mut Tree) {
    use dialogue::{INVALID, UNKNOWN};
    let Some(target) = model.registry.focused().cloned() else {
        return;
    };
    if !exclusively_idle(model.session(), &target) || tree.focused_id() != Some("composer") {
        return;
    }
    let state = model.session_mut();
    if state.loading_history {
        return;
    }
    let Some(Projection::Waiting {
        input,
        prior,
        replay_gap: false,
        ..
    }) = &mut state.projection
    else {
        return;
    };
    let Some(composer) = tree.find::<ui::Composer>("composer") else {
        return;
    };
    let draft = composer.draft();
    let text = draft.text();
    if !draft.spans().is_empty() || text.len() > 8192 || text.trim().is_empty() {
        state.prompt_status = Some(INVALID);
        return;
    }
    let Some(stream) = tree.find_mut::<ui::Transcript>("stream") else {
        return;
    };
    if !stream.can_append_without_trim() {
        state.prompt_status = Some("Transcript full · Ctrl-Q exits");
        return;
    }
    let Some(send) = input.take() else {
        return;
    };
    if send.send(text.to_owned()).is_err() {
        state.prompt_status = Some(UNKNOWN);
        return;
    }
    stream.push(ui::Item::User {
        request: None,
        text: text.to_owned(),
        turn: None,
    });
    *prior = stream.items().len();
    state.prompt_status =
        Some("Waiting for the answer · Ctrl-C requests cancellation · Ctrl-Q leaves");
    if let Some(composer) = tree.find_mut::<ui::Composer>("composer") {
        composer.push_history(text);
        composer.clear();
    }
}

/// Signal only the exact running prompt in the focused tab. The common
/// client knows the execution and lease; the UI does not infer either.
pub(crate) fn request_cancel(model: &mut UiModel) -> bool {
    if model.registry.focused().is_none()
        || model.registry.focused() != model.session().key.as_ref()
    {
        return false;
    }
    let state = model.session_mut();
    let Some(Projection::Waiting {
        input: None,
        cancel,
        ..
    }) = &mut state.projection
    else {
        return false;
    };
    if !cancel.take().is_some_and(|tx| tx.send(()).is_ok()) {
        return false;
    }
    state.prompt_status = Some("Cancellation selected · awaiting execution outcome");
    true
}

pub(crate) mod dialogue;

#[cfg(test)]
#[path = "../../tests/unit/settled_projection.rs"]
mod tests;

#[cfg(all(test, unix))]
#[path = "../../tests/unit/settled_projection/pty.rs"]
mod pty;
