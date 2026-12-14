//! UI side of an exclusive one-answer mount. No stream, routing or renderer.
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
) -> Option<impl FnOnce(Observed<Message>) -> BoxFuture<'static, bool> + Send + use<>> {
    let target = SessionKey::new(session.as_str());
    let state = model.registry.state(&target)?;
    if model.registry.focused() != Some(&target)
        || !exclusively_idle(state, &target)
        || matches!(state.projection, Some(Projection::Applied { .. }))
        || !tree.find::<ui::Transcript>("stream")?.items().is_empty()
    {
        return None;
    }
    let (send, receive) = oneshot::channel();
    model.session_mut().projection = Some(Projection::Waiting {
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
    let Some(Projection::Waiting { receiver, .. }) = &mut state.projection else {
        return;
    };
    let Ok(delivery) = receiver.try_recv() else {
        return;
    };
    state.projection = None;
    if delivery.receipt.is_closed() || !exclusively_idle(state, target) {
        return;
    }
    let applied = if model.registry.focused() == Some(target) {
        append(tree, delivery.text)
    } else {
        let Some(mut parked) = model.workspace.take(target) else {
            return;
        };
        let applied = parked
            .transcript
            .as_mut()
            .is_some_and(|view| append(view, delivery.text));
        model.workspace.put(target, parked);
        applied
    };
    if applied {
        // This one-row projection keeps typed identity with the owning session,
        // never in the legacy turn field or via a guessed numeric turn.
        model.registry.state_mut(target).projection = Some(Projection::Applied {
            execution: delivery.execution,
            message: delivery.message,
        });
        let _ = delivery.receipt.send(());
    }
}

fn append(tree: &mut Tree, text: String) -> bool {
    let Some(stream) = tree.find_mut::<ui::Transcript>("stream") else {
        return false;
    };
    if !stream.items().is_empty() {
        return false;
    }
    stream.push(ui::Item::Assistant { text, turn: None });
    matches!(stream.items(), [ui::Item::Assistant { turn: None, .. }])
}

use futures_util::poll;
use raep_types_v2::Content;
use std::task::Poll;
use terminalui::node;

fn fixture() -> (UiModel, Tree, SessionId, SessionKey, Observed<Message>) {
    let mut model = UiModel::detached();
    let session = SessionId::new("target").unwrap();
    let key = SessionKey::new(session.as_str());
    model.focus_session(&key);
    let tree = Tree::new(node("stream", ui::Transcript::new()));
    let answer = Observed {
        execution: ExecutionId::generate(),
        value: Message {
            id: MessageId::generate(),
            content: Content::new(vec![
                ContentPart::Text("Café ".into()),
                ContentPart::Text("con leche.".into()),
            ])
            .unwrap(),
        },
    };
    (model, tree, session, key, answer)
}

fn rows(tree: &Tree) -> &[ui::Item] {
    tree.find::<ui::Transcript>("stream").unwrap().items()
}

#[tokio::test]
async fn receipt_follows_the_single_settled_row_in_the_actual_workspace_without_draw() {
    for park in [false, true] {
        let (mut model, mut tree, session, key, answer) = fixture();
        let apply = mount(&mut model, &tree, &session).unwrap();
        let mut permit = apply(answer.clone());
        assert!(poll!(&mut permit).is_pending());
        assert!(rows(&tree).is_empty());
        let other = SessionKey::new("visible");
        if park {
            model.focus_session(&other);
            crate::app::swap_session_workspace(&mut tree, &mut model, Some(&key));
            fold_ready(&mut model, &mut tree, &other);
            assert!(poll!(&mut permit).is_pending());
        }
        fold_ready(&mut model, &mut tree, &key);
        assert!(matches!(
            &model.registry.state(&key).unwrap().projection,
            Some(Projection::Applied { execution, message })
            if execution == &answer.execution && message == &answer.value.id
        ));
        if park {
            assert_eq!(model.registry.focused(), Some(&other));
            assert!(rows(&tree).is_empty());
            assert!(!model.workspace.is_empty());
        }
        assert_eq!(poll!(&mut permit), Poll::Ready(true));
        fold_ready(&mut model, &mut tree, &key);
        if park {
            model.focus_session(&key);
            crate::app::swap_session_workspace(&mut tree, &mut model, Some(&other));
        }
        assert!(
            matches!(rows(&tree), [ui::Item::Assistant { turn: None, text }] if text == "Café con leche.")
        );
        assert!(mount(&mut model, &tree, &session).is_none());
    }
}

#[tokio::test]
async fn replacing_or_forgetting_a_mount_refuses_the_old_delivery_even_with_the_same_key() {
    for forget in [false, true] {
        let (mut model, mut tree, session, key, answer) = fixture();
        let first = mount(&mut model, &tree, &session).unwrap();
        let mut old = first(answer.clone());
        assert!(poll!(&mut old).is_pending());
        if forget {
            model.forget_session(&key);
            model.focus_session(&key);
        }
        let second = mount(&mut model, &tree, &session).unwrap();
        assert_eq!(poll!(&mut old), Poll::Ready(false));
        fold_ready(&mut model, &mut tree, &key);
        assert!(rows(&tree).is_empty());
        let mut replacement = answer;
        replacement.execution = ExecutionId::generate();
        replacement.value.id = MessageId::generate();
        let mut new = second(replacement.clone());
        assert!(poll!(&mut new).is_pending());
        fold_ready(&mut model, &mut tree, &key);
        assert_eq!(poll!(&mut new), Poll::Ready(true));
        assert_eq!(rows(&tree).len(), 1);
        assert!(matches!(
            &model.session().projection,
            Some(Projection::Applied { execution, message })
            if execution == &replacement.execution && message == &replacement.value.id
        ));
    }
}

#[tokio::test]
async fn lost_parked_view_cannot_be_recreated_by_delivery() {
    let (mut model, mut tree, session, key, answer) = fixture();
    let apply = mount(&mut model, &tree, &session).unwrap();
    let mut permit = apply(answer);
    assert!(poll!(&mut permit).is_pending());
    model.focus_session(&SessionKey::new("other"));
    crate::app::swap_session_workspace(&mut tree, &mut model, Some(&key));
    model.workspace.forget(&key);
    fold_ready(&mut model, &mut tree, &key);
    assert_eq!(poll!(&mut permit), Poll::Ready(false));
    assert!(model.workspace.is_empty());
    assert!(rows(&tree).is_empty());
}

#[tokio::test]
async fn dropped_caller_or_late_legacy_attachment_cannot_install_a_row() {
    let (mut model, mut tree, session, key, answer) = fixture();
    let callback = mount(&mut model, &tree, &session).unwrap();
    {
        let mut permit = callback(answer.clone());
        assert!(poll!(&mut permit).is_pending());
    }
    fold_ready(&mut model, &mut tree, &key);
    assert!(rows(&tree).is_empty());
    let callback = mount(&mut model, &tree, &session).unwrap();
    let mut permit = callback(answer);
    assert!(poll!(&mut permit).is_pending());
    model.session_mut().attachment = SessionAttachmentState::Attached;
    fold_ready(&mut model, &mut tree, &key);
    assert_eq!(poll!(&mut permit), Poll::Ready(false));
    assert!(rows(&tree).is_empty());
}

#[tokio::test]
async fn an_unrepresentable_part_rejects_the_entire_answer() {
    let (mut model, mut tree, session, key, mut answer) = fixture();
    answer.value.content = Content::new(vec![
        ContentPart::Text("not a partial reply".into()),
        ContentPart::Structured(serde_json::Value::Null),
    ])
    .unwrap();
    let callback = mount(&mut model, &tree, &session).unwrap();
    let mut permit = callback(answer);
    assert_eq!(poll!(&mut permit), Poll::Ready(false));
    fold_ready(&mut model, &mut tree, &key);
    assert!(rows(&tree).is_empty());
}

#[cfg(unix)]
#[path = "settled_projection/pty.rs"]
mod pty;
