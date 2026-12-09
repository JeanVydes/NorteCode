use super::*;
use crossterm::event::{KeyEvent, KeyModifiers};
use ratatui::{Terminal, backend::TestBackend};

fn setup(mode: AttachMode, size: usize) -> (UiModel, Pending, oneshot::Receiver<bool>) {
    let key = SessionKey::new("fixture");
    let mut model = UiModel::detached();
    model.focus_session(&key);
    model.session_mut().control_mode = Some(mode);
    let (tx, rx) = oneshot::channel();
    let row = serde_json::from_value(serde_json::json!({
        "id":"request", "turn":3, "name":"read", "identity":"local/read", "call":"00000000-0000-0000-0000-000000000001",
        "resource_generation":null, "config_revision":1, "arguments":{"path":"a".repeat(size)}
    }))
    .unwrap();
    let pending = Pending {
        session: key,
        row: Arc::new(row),
        answer: Arc::new(Mutex::new(Some(tx))),
    };
    (model, pending, rx)
}
fn key(model: &mut UiModel, code: KeyCode) {
    assert!(handle(
        model,
        &Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
    ));
}
#[test]
fn observers_stale_turns_and_lost_focus_cannot_allow() {
    let (mut model, req, mut rx) = setup(AttachMode::Observer, 5);
    assert_eq!(format!("{req:?}"), "Pending(private)");
    assert!(!admit(&mut model, req));
    assert!(!rx.try_recv().unwrap());
    let (mut model, req, mut rx) = setup(AttachMode::Controller, 5);
    model.session_mut().last_finished_turn = Some(3);
    assert!(!admit(&mut model, req));
    assert!(!rx.try_recv().unwrap());
    let (mut model, req, mut rx) = setup(AttachMode::Controller, 5);
    assert!(admit(&mut model, req));
    assert!(handle(&mut model, &Event::FocusLost));
    assert!(!rx.try_recv().unwrap());
    assert!(model.review.is_none());
    let (_, background, mut background_rx) = setup(AttachMode::Controller, 5);
    assert!(!admit(&mut model, background));
    assert!(!background_rx.try_recv().unwrap());
}
#[test]
fn every_page_must_render_before_two_step_consent() {
    let (mut model, req, mut rx) = setup(AttachMode::Controller, 400);
    assert!(admit(&mut model, req));
    let mut term = Terminal::new(TestBackend::new(40, 6)).unwrap();
    term.draw(|f| model.review.as_ref().unwrap().draw(f))
        .unwrap();
    assert!(!model.review.as_ref().unwrap().end.get());
    key(&mut model, KeyCode::F(8));
    key(&mut model, KeyCode::F(10));
    assert!(rx.try_recv().is_err());
    for _ in 0..12 {
        if model.review.as_ref().unwrap().end.get() {
            break;
        }
        key(&mut model, KeyCode::PageDown);
        let pos = model.review.as_ref().unwrap().offset;
        key(&mut model, KeyCode::PageDown);
        assert_eq!(model.review.as_ref().unwrap().offset, pos);
        term.draw(|f| model.review.as_ref().unwrap().draw(f))
            .unwrap();
    }
    assert!(model.review.as_ref().unwrap().end.get());
    key(&mut model, KeyCode::F(10)); // No arming, even on the final page.
    assert!(rx.try_recv().is_err());
    key(&mut model, KeyCode::F(8));
    key(&mut model, KeyCode::F(10));
    assert!(rx.try_recv().unwrap());
    assert!(model.review.is_none());
}
#[test]
fn fields_print_as_data_not_terminal_controls() {
    let safe = sanitize("a\u{1b}\n\u{202e}b");
    assert!(safe.is_ascii());
    assert!(!safe.contains(char::is_control));
    assert!(safe.contains(r"\u{202e}"));
}
