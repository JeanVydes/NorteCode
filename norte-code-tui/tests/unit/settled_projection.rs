use super::{
    ContentPart, ExecutionId, Message, MessageId, Observed, Projection, SessionAttachmentState,
    SessionId, SessionKey, Tree, UiModel, fold_ready, mount, ui,
};
use futures_util::poll;
use raep_types_v2::Content;
use std::task::Poll;
use terminalui::node;

pub(super) fn fixture() -> (UiModel, Tree, SessionId, SessionKey, Observed<Message>) {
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
        let apply = mount(&mut model, &tree, &session, 0).unwrap();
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
        assert!(mount(&mut model, &tree, &session, 0).is_none());
    }
}

#[tokio::test]
async fn replacing_or_forgetting_a_mount_refuses_the_old_delivery_even_with_the_same_key() {
    for forget in [false, true] {
        let (mut model, mut tree, session, key, answer) = fixture();
        let first = mount(&mut model, &tree, &session, 0).unwrap();
        let mut old = first(answer.clone());
        assert!(poll!(&mut old).is_pending());
        if forget {
            model.forget_session(&key);
            model.focus_session(&key);
        }
        let second = mount(&mut model, &tree, &session, 0).unwrap();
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
    let apply = mount(&mut model, &tree, &session, 0).unwrap();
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
    let callback = mount(&mut model, &tree, &session, 0).unwrap();
    {
        let mut permit = callback(answer.clone());
        assert!(poll!(&mut permit).is_pending());
    }
    fold_ready(&mut model, &mut tree, &key);
    assert!(rows(&tree).is_empty());
    let callback = mount(&mut model, &tree, &session, 0).unwrap();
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
    let callback = mount(&mut model, &tree, &session, 0).unwrap();
    let mut permit = callback(answer);
    assert_eq!(poll!(&mut permit), Poll::Ready(false));
    fold_ready(&mut model, &mut tree, &key);
    assert!(rows(&tree).is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn local_prompt_checks_runtime_and_endpoint_before_terminal() {
    use super::local::{endpoint, run_local_prompt};
    let session = SessionId::new("target").unwrap();
    let addr = "127.0.0.1:5000".parse().unwrap();
    let credential = "synthetic-credential";
    assert!(endpoint(addr, credential, &session).is_ok());
    assert!(endpoint(addr, "", &session).is_err());
    for rejected in ["192.0.2.1:5000", "127.0.0.1:0", "[::1%1]:5000"] {
        assert!(endpoint(rejected.parse().unwrap(), credential, &session).is_err());
    }
    let error = run_local_prompt(addr, credential, session)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("multithreaded Tokio"));
    assert!(!error.to_string().contains(credential));
}

#[cfg(unix)]
#[test]
fn local_screen_claim_is_permanent() {
    use super::local::claim_screen;
    let screen = std::sync::OnceLock::new();
    assert!(claim_screen(&screen).is_ok());
    assert!(claim_screen(&screen).is_err());
    assert!(claim_screen(&screen).is_err());
}

#[cfg(unix)]
#[test]
fn local_input_is_plain_text_once_and_quit_always_works() {
    use super::input;
    use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
    use tokio::sync::oneshot;
    let (mut model, _, session, key, _) = fixture();
    let mut tree = ui::build_tree(&model);
    let _apply = mount(&mut model, &tree, &session, 0).unwrap();
    let (tx, mut rx) = oneshot::channel();
    if let Some(Projection::Waiting { input, .. }) = &mut model.session_mut().projection {
        *input = Some(tx);
    }
    let press = |code| Event::Key(KeyEvent::new(code, KeyModifiers::NONE));
    let control = |ch| Event::Key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL));
    for event in [
        control('v'),
        control('r'),
        Event::Paste("forbidden".into()),
        press(KeyCode::Char('/')),
        press(KeyCode::Enter),
    ] {
        assert!(!input(&mut model, &mut tree, &key, event));
    }
    assert_eq!(rx.try_recv(), Err(oneshot::error::TryRecvError::Empty));
    let composer = tree.find_mut::<ui::Composer>("composer").unwrap();
    assert_eq!(composer.draft().text(), "/");
    composer.clear();
    for code in "Café".chars().map(KeyCode::Char).chain([
        KeyCode::Enter,
        KeyCode::Enter,
        KeyCode::Char('x'),
    ]) {
        assert!(!input(&mut model, &mut tree, &key, press(code)));
    }
    assert_eq!(rx.try_recv().unwrap(), "Café");
    assert_eq!(
        tree.find::<ui::Composer>("composer")
            .unwrap()
            .draft()
            .text(),
        ""
    );
    model.session_mut().projection = None;
    assert!(input(&mut model, &mut tree, &key, control('q')));
}

#[tokio::test]
async fn successive_local_answers_preserve_prior_rows_and_reject_stale_mounts() {
    let (mut model, mut tree, session, key, mut answer) = fixture();
    for prior in 0..2 {
        assert!(mount(&mut model, &tree, &session, prior + 1).is_none());
        let callback = mount(&mut model, &tree, &session, prior).unwrap();
        answer.execution = ExecutionId::generate();
        answer.value.id = MessageId::generate();
        answer.value.content =
            Content::new(vec![ContentPart::Text(format!("reply {prior}"))]).unwrap();
        let mut permit = callback(answer.clone());
        assert!(poll!(&mut permit).is_pending());
        assert_eq!(rows(&tree).len(), prior);
        fold_ready(&mut model, &mut tree, &key);
        assert_eq!(poll!(&mut permit), Poll::Ready(true));
        assert!(
            matches!(&model.session().projection, Some(Projection::Applied { execution, message })
            if execution == &answer.execution && message == &answer.value.id)
        );
        assert!(mount(&mut model, &tree, &session, prior).is_none());
    }
    assert!(matches!(rows(&tree), [
        ui::Item::Assistant {text: one, turn: None},
        ui::Item::Assistant {text: two, turn: None},
    ] if one == "reply 0" && two == "reply 1"));
}
