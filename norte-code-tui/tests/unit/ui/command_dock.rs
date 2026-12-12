use super::CommandDock;
use ratatui::{buffer::Buffer, layout::Rect};
use std::time::Duration;
use terminalui::{Theme, Tree, node};

#[test]
fn feedback_slides_in_then_expires_and_progress_waits_for_completion() {
    let mut tree = Tree::new(node("dock", CommandDock::default()));
    let area = Rect::new(0, 0, 80, 24);
    let dock = tree.find_mut::<CommandDock>("dock").unwrap();
    dock.set_chat_visible(true);
    dock.set_active_session(Some("session"));
    dock.show_for_session("session", "Chart density: 4", false);
    tree.tick(Duration::from_millis(300));
    let mut buf = Buffer::empty(area);
    tree.render(area, &mut buf, &Theme::default());
    let row = (0..80).map(|x| buf[(x, 16)].symbol()).collect::<String>();
    assert!(row.contains("Chart density: 4"), "{row}");
    tree.tick(Duration::from_millis(5001));
    assert!(!tree.find::<CommandDock>("dock").unwrap().is_active());
    tree.find_mut::<CommandDock>("dock")
        .unwrap()
        .show_for_session("session", "Compacting", true);
    tree.tick(Duration::from_secs(20));
    assert!(tree.find::<CommandDock>("dock").unwrap().is_active());
    tree.find_mut::<CommandDock>("dock")
        .unwrap()
        .finish_progress_for_session("session", "Context compacted");
    tree.tick(Duration::from_millis(5301));
    assert!(!tree.find::<CommandDock>("dock").unwrap().is_active());
}

#[test]
fn private_result_is_bound_to_controller_channel_and_never_serialized() {
    use crate::private_actions::{Input, State, Update};
    use norte_code_wire::{PluginCommandCompleted, SessionKey};
    let key = SessionKey::new("origin");
    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    let (other, _receiver) = tokio::sync::mpsc::channel(1);
    let mut tree = Tree::new(node("dock", CommandDock::default()));
    let dock = tree.find_mut::<CommandDock>("dock").unwrap();
    let reply = || {
        State::Completed(Box::new(PluginCommandCompleted {
            command: "test".into(),
            message: "private-canary".into(),
            presentation: None,
        }))
    };
    let update = |requests, state| Update {
        session: key.clone(),
        requests,
        state,
    };
    assert!(dock.private.apply(update(tx.clone(), State::Ready)));
    assert!(
        dock.private
            .send(&key, &Input::Run("test".into(), vec![]))
            .is_ok()
    );
    assert!(rx.try_recv().is_ok());
    assert!(!dock.private.apply(update(other, reply())));
    assert!(dock.private.apply(update(tx, reply())));
    assert!(
        !serde_json::to_string(dock)
            .unwrap()
            .contains("private-canary")
    );
    dock.controller = true;
    dock.set_chat_visible(true);
    dock.set_active_session(Some(key.as_str()));
    let text = |tree: &mut Tree| {
        let area = Rect::new(0, 0, 80, 24);
        let mut buf = Buffer::empty(area);
        tree.render(area, &mut buf, &Theme::default());
        buf.content()
            .iter()
            .map(ratatui::buffer::Cell::symbol)
            .collect::<String>()
    };
    assert!(text(&mut tree).contains("private-canary"));
    tree.find_mut::<CommandDock>("dock").unwrap().controller = false;
    assert!(!text(&mut tree).contains("private-canary"));
    tree.find_mut::<CommandDock>("dock").unwrap().controller = true;
    tree.find_mut::<CommandDock>("dock")
        .unwrap()
        .set_active_session(Some("different"));
    assert!(!text(&mut tree).contains("private-canary"));
    drop(rx);
    tree.find_mut::<CommandDock>("dock")
        .unwrap()
        .set_active_session(Some(key.as_str()));
    assert!(!text(&mut tree).contains("private-canary"));
}
