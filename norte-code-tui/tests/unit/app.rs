use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use norte_code_wire::events::*;
use norte_code_wire::{PluginId, ServerEvent, ServerEventKind, SessionKey, UploadReceipt};
use std::sync::Arc;
use terminalui::{InputEvent, Theme, Tree, node};

use super::{
    chrome::sync_chrome,
    drain::drain_sessions_actions,
    event_fold::{drain_server_events, fold, fold_upload_event},
    input::handle_key,
};
use crate::attachment::{AttachmentSource, PreparedAttachment};
use crate::client::{ClientEvent, UiCommand};
use crate::clipboard::{Clipboard, FakeClipboard};
use crate::ui;
use crate::ui::Composer;
use norte_code_wire::Modality;
use tokio::sync::mpsc;

use crate::ui_model::{ActiveTurn, SessionAttachmentState, Tab, TurnState, UiModel};

fn composer_tree(clipboard: Arc<dyn Clipboard>) -> Tree {
    let mut tree = Tree::new(node(
        "composer",
        Composer::new(&Theme::default(), clipboard),
    ));
    assert!(tree.focus("composer"));
    tree
}

fn ctrl_c() -> KeyEvent {
    KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)
}

fn ctrl_q() -> KeyEvent {
    KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL)
}

fn type_text(tree: &mut Tree, text: &str, model: &mut UiModel) {
    for character in text.chars() {
        handle_key(
            tree,
            KeyEvent::new(KeyCode::Char(character), KeyModifiers::NONE),
            &mut None,
            &mut None,
            model,
            None,
        );
    }
}

fn press_app_key(
    tree: &mut Tree,
    key: KeyCode,
    commands: &mut Option<mpsc::Sender<UiCommand>>,
    model: &mut UiModel,
) {
    handle_key(
        tree,
        KeyEvent::new(key, KeyModifiers::NONE),
        commands,
        &mut None,
        model,
        None,
    );
}

fn model_selection_tree() -> (UiModel, Tree) {
    use std::collections::HashMap;

    let mut model = UiModel::detached();
    model.tab = Tab::Models;
    model.session_mut().attachment = SessionAttachmentState::Ready;
    model.models = vec![crate::test_support::model_info("codex", "gpt-6-luna")];
    let mut tree = ui::build_tree(&model);
    ui::sync_views(&mut tree, &model);
    tree.find_mut::<ui::ModelsPage>("models")
        .expect("models page")
        .set_data(ui::ModelsData {
            models: vec![crate::test_support::model_info("codex", "gpt-6-luna")],
            key_status: HashMap::from([(
                "codex".to_owned(),
                crate::test_support::provider_key_status(
                    norte_code_wire::ProviderKeySource::File,
                    &[],
                ),
            )]),
            active: None,
        });
    assert!(tree.focus("models"));
    (model, tree)
}

fn escape() -> KeyEvent {
    KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)
}

fn model_with_active_turn() -> UiModel {
    let mut model = UiModel::detached();
    model.focus_session(&SessionKey::new("session_1"));
    model.session_mut().attachment = SessionAttachmentState::Attached;
    model.session_mut().control_mode = Some(raep_types::AttachMode::Controller);
    model.session_mut().turn = TurnState::Thinking;
    model.session_mut().active_turn = Some(ActiveTurn {
        id: "turn_1".to_owned(),
    });
    model
}

fn receipt() -> UploadReceipt {
    UploadReceipt {
        upload_id: "upl_1".to_owned(),
        mime_type: "image/png".to_owned(),
        bytes: 12,
        sha256: "digest".to_owned(),
        expires_at: 0,
    }
}

fn image_event() -> ClientEvent {
    ClientEvent::Uploaded {
        attachment: PreparedAttachment {
            kind: Modality::Image,
            mime: crate::attachment::MimeType::png(),
            source: AttachmentSource::Image(vec![1, 2, 3]),
            cursor: 0,
        },
        receipt: receipt(),
    }
}

fn turn_finished() -> norte_code_client::DecodedEvent {
    norte_code_wire::ServerEvent {
        request_id: 1,
        session: Some(SessionKey::new("session_1")),
        kind: norte_code_wire::ServerEventKind::TurnFinished(TurnFinished {
            policy_stop: None,
            error: None,
            cancelled: false,
            turn: Some(1),
            phase: norte_code_wire::Phase::Idle,
            committed: true,
            output_schema_valid: None,
        }),
    }
    .into()
}

fn plan(id: &str) -> norte_code_wire::PlanSummary {
    norte_code_wire::PlanSummary {
        id: id.to_owned(),
        title: Some(format!("Plan {id}")),
        content: "body".to_owned(),
        ..Default::default()
    }
}

fn press_button(tree: &mut Tree, id: &str) {
    let mut area = ratatui::layout::Rect::default();
    tree.visit(|node| {
        if node.id == id {
            area = node.area();
        }
    });
    let click = InputEvent::Mouse(crossterm::event::MouseEvent {
        kind: crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left),
        column: area.x,
        row: area.y,
        modifiers: crossterm::event::KeyModifiers::NONE,
    });
    let _ = tree.handle_event(&click);
}

fn rendered_tree(model: &UiModel, height: u16) -> Tree {
    let mut tree = ui::build_tree(model);
    sync_chrome(&mut tree, model);
    let theme = model.preferences.catalog.theme(&model.preferences.theme);
    let area = ratatui::layout::Rect::new(0, 0, 100, height);
    let mut buf = ratatui::buffer::Buffer::empty(area);
    tree.render(area, &mut buf, &theme);
    tree
}

fn painted_text(tree: &mut Tree, model: &UiModel) -> String {
    let theme = model.preferences.catalog.theme(&model.preferences.theme);
    let area = ratatui::layout::Rect::new(0, 0, 100, 24);
    let mut buf = ratatui::buffer::Buffer::empty(area);
    tree.render(area, &mut buf, &theme);
    let sheet = &buf;
    (0..area.height)
        .flat_map(|y| (0..area.width).map(move |x| sheet[(x, y)].symbol().to_string()))
        .collect()
}

fn tool_finished(tool: &str, is_error: bool) -> norte_code_client::DecodedEvent {
    norte_code_wire::ServerEvent {
        request_id: 1,
        session: Some(SessionKey::new("session_1")),
        kind: ServerEventKind::ToolFinished(ToolFinishedEvent {
            turn: Some(1),
            call_id: "call_1".to_owned(),
            tool: tool.to_owned(),
            is_error,
            error: None,
            output: None,
            truncated: false,
            detached: false,
            duration_ms: 1,
        }),
    }
    .into()
}

mod commands;

mod events;

mod keys;

mod rendering;

mod sessions;

#[test]
fn painted_chat_hit_routes_to_transcript_and_modal_fade_eventually_sleeps() {
    use ratatui::{buffer::Buffer, layout::Rect};
    use std::time::Duration;
    let mut model = UiModel::detached();
    model.tab = crate::ui_model::Tab::Chat;
    let mut tree = crate::ui::build_tree(&model);
    let area = Rect::new(0, 0, 96, 28);
    let mut buf = Buffer::empty(area);
    let theme = Theme::default();
    tree.render(area, &mut buf, &theme);
    for _ in 0..12 {
        let demand = tree.tick_report(Duration::from_millis(95));
        assert!(
            !demand.redraw,
            "an unpainted spinner must not submit a frame"
        );
    }
    let hit = tree.hit_test(50, 8).expect("chat body is painted");
    assert_eq!(hit.id, "stream", "actual clipped hit path: {hit:?}");
    tree.find_mut::<crate::ui::ClearDataOverlay>("clear_data_overlay")
        .expect("overlay")
        .open();
    tree.render(area, &mut buf, &theme);
    assert!(tree.tick_report(Duration::ZERO).wake_after.is_some());
    assert!(tree.tick_report(Duration::from_secs(1)).redraw);
    tree.render(area, &mut buf, &theme);
    assert!(
        !tree.tick_report(Duration::from_millis(20)).redraw,
        "static modal must stop submitting redraw demand"
    );
    tree.find_mut::<crate::ui::ClearDataOverlay>("clear_data_overlay")
        .unwrap()
        .close();
    tree.render(area, &mut buf, &theme);
    assert!(tree.tick_report(Duration::from_millis(10)).redraw);
    let small = Rect::new(0, 0, 20, 6);
    let mut small_buf = Buffer::empty(small);
    tree.render(small, &mut small_buf, &theme);
    let _ = tree.tick_report(Duration::from_secs(1));
    tree.render(small, &mut small_buf, &theme);
    assert!(!tree.tick_report(Duration::from_millis(20)).redraw);
}
