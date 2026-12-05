//! App-level clipboard routing and upload event folding.

use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use norte_code_wire::events::*;
use norte_code_wire::{PluginId, ServerEvent, ServerEventKind, SessionKey, UploadReceipt};
use terminalui::{InputEvent, Theme, Tree, node};
use tokio::sync::mpsc;

use super::{
    chrome::sync_chrome,
    drain::drain_sessions_actions,
    event_fold::{drain_server_events, fold, fold_upload_event},
    input::handle_key,
};
use crate::attachment::{AttachmentKind, AttachmentSource, PreparedAttachment};
use crate::client::{ClientEvent, UiCommand};
use crate::clipboard::{Clipboard, FakeClipboard};
use crate::ui;
use crate::ui::Composer;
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
            kind: AttachmentKind::Image,
            mime: crate::attachment::MimeType::png(),
            source: AttachmentSource::Image(vec![1, 2, 3]),
            cursor: 0,
        },
        receipt: receipt(),
    }
}

#[test]
fn a_session_renamed_event_updates_the_list_and_attached_title() {
    let key = SessionKey::new("session_1");
    let mut model = UiModel::detached();
    model.focus_session(&key);
    model.sessions = vec![norte_code_wire::SessionSummary {
        session_id: key.to_string(),
        ..Default::default()
    }];
    let clipboard: Arc<dyn Clipboard> = Arc::new(FakeClipboard::default());
    let mut tree = composer_tree(clipboard);
    let mut commands = None;

    fold(
        &ServerEvent {
            request_id: 1,
            session: Some(key),
            kind: ServerEventKind::SessionRenamed(SessionRenamed {
                title: "Login redirect fix".to_owned(),
            }),
        },
        &mut tree,
        &mut model,
        &mut commands,
    );

    assert_eq!(
        model.sessions[0].title.as_deref(),
        Some("Login redirect fix")
    );
    assert_eq!(model.session().title.as_deref(), Some("Login redirect fix"));
}

#[test]
fn a_session_renamed_event_reaches_the_rail() {
    let key = SessionKey::new("session_1");
    let mut model = UiModel::detached();
    model.focus_session(&key);
    let mut tree = ui::build_tree(&model);
    let mut commands = None;

    fold(
        &ServerEvent {
            request_id: 1,
            session: Some(key),
            kind: ServerEventKind::SessionRenamed(SessionRenamed {
                title: "Login redirect fix".to_owned(),
            }),
        },
        &mut tree,
        &mut model,
        &mut commands,
    );
    sync_chrome(&mut tree, &model);

    assert_eq!(
        tree.find::<ui::Rail>("rail")
            .expect("rail")
            .title
            .as_deref(),
        Some("Login redirect fix")
    );
}

#[test]
fn ctrl_c_copies_the_composer_selection_without_quitting() {
    let clipboard = Arc::new(FakeClipboard::default());
    let shared: Arc<dyn Clipboard> = clipboard.clone();
    let mut tree = composer_tree(shared);
    for ch in "hello world".chars() {
        tree.handle_event(&InputEvent::Key(KeyEvent::new(
            KeyCode::Char(ch),
            KeyModifiers::NONE,
        )));
    }
    for _ in 0..5 {
        tree.handle_event(&InputEvent::Key(KeyEvent::new(
            KeyCode::Left,
            KeyModifiers::SHIFT,
        )));
    }
    let mut model = UiModel::detached();
    let quit = handle_key(&mut tree, ctrl_c(), &mut None, &mut None, &mut model, None);
    assert!(!quit);
    assert_eq!(clipboard.written(), vec!["world"]);
}

#[test]
fn ctrl_c_without_a_selection_does_not_quit() {
    let mut tree = composer_tree(Arc::new(FakeClipboard::default()));
    let mut model = UiModel::detached();
    assert!(!handle_key(
        &mut tree,
        ctrl_c(),
        &mut None,
        &mut None,
        &mut model,
        None
    ));
}

#[test]
fn escape_cancels_the_active_turn_and_keeps_the_tui_open() {
    let mut tree = composer_tree(Arc::new(FakeClipboard::default()));
    let (commands_tx, mut commands_rx) = mpsc::channel(4);
    let mut commands = Some(commands_tx);
    let mut model = model_with_active_turn();

    assert!(!handle_key(
        &mut tree,
        escape(),
        &mut commands,
        &mut None,
        &mut model,
        None
    ));
    assert_eq!(model.session().turn, TurnState::Idle);
    assert!(model.session().active_turn.is_none());
    assert!(
        matches!(commands_rx.try_recv(), Ok(UiCommand::CancelTurn { turn_id, .. }) if turn_id == "turn_1")
    );
}

#[test]
fn a_turn_active_event_restores_the_running_turn() {
    let mut tree = composer_tree(Arc::new(FakeClipboard::default()));
    let mut model = UiModel::detached();
    model.focus_session(&SessionKey::new("session_1"));
    assert!(model.session().active_turn.is_none());
    let event = ServerEvent {
        request_id: 0,
        session: Some(SessionKey::new("session_1")),
        kind: ServerEventKind::TurnActive(TurnActive {
            turn: norte_code_wire::ActiveTurnInfo {
                turn_id: "turn_9".to_owned(),
                phase: norte_code_wire::ActiveTurnPhase::ExecutingTool,
            },
        }),
    };

    fold(&event, &mut tree, &mut model, &mut None);

    let active = model
        .session()
        .active_turn
        .as_ref()
        .expect("the turn is back");
    assert_eq!(active.id, "turn_9");
    assert_eq!(model.session().turn, TurnState::Streaming);
}

#[test]
fn escape_without_a_turn_id_keeps_the_turn_running() {
    let mut tree = composer_tree(Arc::new(FakeClipboard::default()));
    let (commands_tx, mut commands_rx) = mpsc::channel(4);
    let mut commands = Some(commands_tx);
    let mut model = UiModel::detached();
    model.focus_session(&SessionKey::new("session_1"));
    model.session_mut().turn = TurnState::Thinking;

    handle_key(
        &mut tree,
        escape(),
        &mut commands,
        &mut None,
        &mut model,
        None,
    );

    assert_eq!(model.session().turn, TurnState::Thinking);
    assert!(commands_rx.try_recv().is_err());
}

#[test]
fn an_invalid_slash_command_stays_in_the_composer_and_is_not_sent() {
    let mut model = UiModel::detached();
    model.tab = Tab::Chat;
    let mut tree = ui::build_tree(&model);
    let (sender, mut receiver) = mpsc::channel(4);
    let mut commands = Some(sender);
    let mut events = None;
    type_text(&mut tree, "/not-a-command", &mut model);

    handle_key(
        &mut tree,
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &mut commands,
        &mut events,
        &mut model,
        None,
    );

    assert!(matches!(
        receiver.try_recv(),
        Err(mpsc::error::TryRecvError::Empty)
    ));
    assert_eq!(
        tree.find::<Composer>("composer").expect("composer").text(),
        "/not-a-command"
    );
}

#[test]
fn double_slash_is_sent_as_an_ordinary_message() {
    let mut model = UiModel::detached();
    model.tab = Tab::Chat;
    model.session_mut().attachment = SessionAttachmentState::Ready;
    let mut tree = ui::build_tree(&model);
    let (sender, mut receiver) = mpsc::channel(4);
    let mut commands = Some(sender);
    let mut events = None;
    type_text(&mut tree, "//comment", &mut model);

    handle_key(
        &mut tree,
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &mut commands,
        &mut events,
        &mut model,
        None,
    );

    let UiCommand::Send { text, .. } = receiver.try_recv().expect("message sent") else {
        panic!("expected a user message");
    };
    assert_eq!(text, "//comment");
}

#[test]
fn tab_completes_the_slash_command_in_place() {
    let mut model = UiModel::detached();
    model.tab = Tab::Chat;
    let mut tree = ui::build_tree(&model);
    type_text(&mut tree, "/com", &mut model);

    handle_key(
        &mut tree,
        KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
        &mut None,
        &mut None,
        &mut model,
        None,
    );

    assert_eq!(
        tree.find::<Composer>("composer").expect("composer").text(),
        "/compact"
    );
}

#[test]
fn new_command_defers_the_selected_model_until_first_message() {
    let mut model = UiModel::detached();
    model.tab = Tab::Chat;
    model.models = vec![norte_code_wire::ModelInfo {
        provider: "anthropic".to_owned(),
        model: "sonnet".to_owned(),
        name: "Claude Sonnet".to_owned(),
        description: None,
        max_context: None,
        max_output: None,
        tools: false,
        input: vec![norte_code_wire::Modality::Text],
        output: vec![norte_code_wire::Modality::Text],
        reasoning: norte_code_wire::ReasoningInfo::default(),
        deprecated: false,
    }];
    let mut tree = ui::build_tree(&model);
    let (sender, mut receiver) = mpsc::channel(4);
    let mut commands = Some(sender);
    let mut events = None;
    type_text(&mut tree, "/new anthropic sonnet", &mut model);

    handle_key(
        &mut tree,
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &mut commands,
        &mut events,
        &mut model,
        None,
    );

    assert!(matches!(
        receiver.try_recv(),
        Ok(UiCommand::NewDraft {
            model: Some(crate::client::NewSessionModel { provider, model })
        }) if provider == "anthropic" && model == "sonnet"
    ));
}

#[test]
fn selecting_a_model_for_an_open_session_updates_the_rail_and_selector_immediately() {
    let key = SessionKey::new("session_model");
    let mut model = UiModel::detached();
    model.tab = Tab::Models;
    model.focus_session(&key);
    model.session_mut().model = Some(norte_code_wire::AgentRef {
        id: "old-model".to_owned(),
        version: String::new(),
    });
    model.session_mut().provider = Some("codex".to_owned());
    model.models = vec![crate::test_support::model_info("codex", "new-model")];
    let mut tree = ui::build_tree(&model);
    let (sender, mut receiver) = mpsc::channel(4);
    let mut commands = Some(sender);

    super::input::set_selected_model(&mut tree, &mut commands, &mut model, "codex", "new-model");
    sync_chrome(&mut tree, &model);
    // A stale list refresh must not clear the optimistic selected model.
    let (events_tx, events_rx) = mpsc::channel(2);
    events_tx
        .try_send(ClientEvent::Sessions(vec![
            norte_code_wire::SessionSummary {
                session_id: key.to_string(),
                model: Some(norte_code_wire::AgentRef {
                    id: "old-model".to_owned(),
                    version: String::new(),
                }),
                provider: Some("codex".to_owned()),
                ..Default::default()
            },
        ]))
        .expect("stale sessions event");
    let mut events = Some(events_rx);
    super::event_fold::drain_server_events(&mut events, &mut commands, &mut tree, &mut model);
    sync_chrome(&mut tree, &model);

    assert_eq!(
        model.effective_model_selection(),
        Some(("codex", "new-model"))
    );
    let rail = tree.find::<ui::Rail>("rail").expect("rail");
    assert_eq!(rail.provider.as_deref(), Some("codex"));
    assert_eq!(rail.model.as_deref(), Some("new-model"));
    assert!(matches!(
        receiver.try_recv(),
        Ok(UiCommand::SetModel { session, provider, model })
            if session == key && provider == "codex" && model == "new-model"
    ));
}

#[test]
fn starting_a_draft_preserves_the_open_session() {
    let key = SessionKey::new("session_before_draft");
    let mut model = UiModel::detached();
    model.focus_session(&key);
    model.session_mut().model = Some(norte_code_wire::AgentRef {
        id: "existing-model".to_owned(),
        version: String::new(),
    });
    model.session_mut().provider = Some("codex".to_owned());
    let mut tree = ui::build_tree(&model);
    tree.find_mut::<ui::Transcript>("stream")
        .expect("transcript")
        .push(ui::Item::Notice {
            text: "saved session transcript marker".to_owned(),
            tone: ui::Tone::Neutral,
        });
    let (sender, receiver) = mpsc::channel(2);
    sender
        .try_send(ClientEvent::DraftStarted {
            model: Some(crate::client::NewSessionModel {
                provider: "codex".to_owned(),
                model: "new-model".to_owned(),
            }),
        })
        .expect("draft event");
    let mut events = Some(receiver);
    let mut commands = None;

    drain_server_events(&mut events, &mut commands, &mut tree, &mut model);

    assert_eq!(model.session().key, None);
    assert_eq!(
        model
            .session()
            .pending_model
            .as_ref()
            .map(|selection| selection.model.as_str()),
        Some("new-model")
    );
    let previous = model.session_state_of(&key).expect("preserved session");
    assert_eq!(previous.key.as_ref(), Some(&key));
    assert_eq!(
        previous.model.as_ref().map(|agent| agent.id.as_str()),
        Some("existing-model")
    );
    assert_eq!(
        model.open_session_tabs().first().map(|tab| tab.id.as_str()),
        Some(crate::ui_model::DRAFT_TAB_ID)
    );

    model.focus_session(&key);
    super::swap_session_workspace(&mut tree, &mut model, None);
    let rendered = crate::test_support::rendered_in(
        &mut tree,
        ratatui::layout::Rect::new(0, 0, 100, 30),
        &Theme::default(),
    );
    assert!(
        rendered.contains("saved session transcript marker"),
        "{rendered}"
    );
}

#[test]
fn models_tab_selection_without_a_session_applies_to_the_next_message() {
    let (mut model, mut tree) = model_selection_tree();
    let (sender, mut receiver) = mpsc::channel(4);
    let mut commands = Some(sender);
    for key in [KeyCode::Enter, KeyCode::Down, KeyCode::Enter] {
        press_app_key(&mut tree, key, &mut commands, &mut model);
    }

    assert_eq!(
        model.session().pending_model,
        Some(crate::client::NewSessionModel {
            provider: "codex".to_owned(),
            model: "gpt-6-luna".to_owned(),
        })
    );
    assert!(receiver.try_recv().is_err());

    let area = ratatui::layout::Rect::new(0, 0, 100, 24);
    let mut buffer = ratatui::buffer::Buffer::empty(area);
    tree.render(area, &mut buffer, &Theme::default());
    assert!(
        buffer.content().iter().any(|cell| cell.symbol() == "●"),
        "the selected draft model must be marked before the session starts"
    );

    for _ in 0..2 {
        press_app_key(&mut tree, KeyCode::BackTab, &mut commands, &mut model);
    }
    assert_eq!(tree.focused_id(), Some("composer"));
    type_text(&mut tree, "hello", &mut model);
    assert_eq!(
        tree.find::<Composer>("composer")
            .expect("composer")
            .expanded_text(),
        "hello"
    );
    press_app_key(&mut tree, KeyCode::Enter, &mut commands, &mut model);

    let command = receiver.try_recv();
    match command {
        Ok(UiCommand::Send {
            session: None,
            new_session_model: Some(selection),
            ..
        }) => {
            assert_eq!(selection.provider, "codex");
            assert_eq!(selection.model, "gpt-6-luna");
        }
        other => panic!("unexpected command: {other:?}"),
    }
}

#[test]
fn open_command_completes_recent_sessions_and_arrow_selection_is_scrollable() {
    let mut model = UiModel::detached();
    model.tab = Tab::Chat;
    model.sessions = (0..7)
        .map(|index| norte_code_wire::SessionSummary {
            session_id: format!("session-{index:02}"),
            title: Some(format!("Session {index}")),
            updated_at: Some(i64::from(index)),
            ..norte_code_wire::SessionSummary::default()
        })
        .collect();
    let mut tree = ui::build_tree(&model);
    let (sender, mut receiver) = mpsc::channel(4);
    let mut commands = Some(sender);
    let mut events = None;
    type_text(&mut tree, "/open ", &mut model);

    for _ in 0..6 {
        handle_key(
            &mut tree,
            KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
            &mut commands,
            &mut events,
            &mut model,
            None,
        );
    }
    handle_key(
        &mut tree,
        KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
        &mut commands,
        &mut events,
        &mut model,
        None,
    );
    assert_eq!(
        tree.find::<Composer>("composer").expect("composer").text(),
        "/open session-00"
    );

    handle_key(
        &mut tree,
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &mut commands,
        &mut events,
        &mut model,
        None,
    );
    assert!(matches!(
        receiver.try_recv(),
        Ok(UiCommand::OpenSession { session }) if session.session_id == "session-00"
    ));
}

#[test]
fn slash_commands_scroll_with_arrows_and_enter_completes_without_running_them() {
    let mut model = UiModel::detached();
    model.tab = Tab::Chat;
    let mut tree = ui::build_tree(&model);
    let (sender, mut receiver) = mpsc::channel(4);
    let mut commands = Some(sender);
    let mut events = None;
    type_text(&mut tree, "/", &mut model);

    let first = tree
        .find::<ui::CommandSuggestions>("command_suggestions")
        .and_then(ui::CommandSuggestions::selected)
        .expect("first command suggestion")
        .to_owned();
    handle_key(
        &mut tree,
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &mut commands,
        &mut events,
        &mut model,
        None,
    );
    let selected = tree
        .find::<ui::CommandSuggestions>("command_suggestions")
        .and_then(ui::CommandSuggestions::selected)
        .expect("selected command suggestion")
        .to_owned();
    assert_ne!(selected, first);

    handle_key(
        &mut tree,
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &mut commands,
        &mut events,
        &mut model,
        None,
    );

    assert_eq!(
        tree.find::<Composer>("composer")
            .expect("composer")
            .expanded_text(),
        selected
    );
    assert!(receiver.try_recv().is_err());
}

#[test]
fn deleting_an_unknown_command_reopens_completion_and_arrows_select_an_argument() {
    let mut model = UiModel::detached();
    let mut tree = ui::build_tree(&model);
    type_text(&mut tree, "/queuex", &mut model);
    handle_key(
        &mut tree,
        KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE),
        &mut None,
        &mut None,
        &mut model,
        None,
    );
    let suggestions = tree
        .find::<ui::CommandSuggestions>("command_suggestions")
        .expect("suggestions");
    let first = suggestions.selected().expect("queue suggestion").to_owned();
    handle_key(
        &mut tree,
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &mut None,
        &mut None,
        &mut model,
        None,
    );
    let selected = tree
        .find::<ui::CommandSuggestions>("command_suggestions")
        .and_then(ui::CommandSuggestions::selected)
        .expect("selected suggestion")
        .to_owned();
    assert_ne!(first, selected);
    handle_key(
        &mut tree,
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &mut None,
        &mut None,
        &mut model,
        None,
    );
    assert_eq!(
        tree.find::<Composer>("composer")
            .expect("composer")
            .expanded_text(),
        selected
    );
}

#[test]
fn reasoning_before_the_first_session_uses_the_default_agents_model() {
    let mut model = UiModel::detached();
    model.tab = Tab::Chat;
    model.server_info = Some(norte_code_client::ServerInfo {
        default_agent: "norte-code".to_owned(),
        ..norte_code_client::ServerInfo::default()
    });
    model.agents = vec![norte_code_wire::AgentSummary {
        id: "norte-code".to_owned(),
        provider: Some(norte_code_wire::AgentRef {
            id: "openrouter".to_owned(),
            version: String::new(),
        }),
        model: Some(norte_code_wire::AgentRef {
            id: "deepseek-v4".to_owned(),
            version: String::new(),
        }),
        ..norte_code_wire::AgentSummary::default()
    }];
    model.models = vec![norte_code_wire::ModelInfo {
        provider: "openrouter".to_owned(),
        model: "deepseek-v4".to_owned(),
        name: "DeepSeek V4".to_owned(),
        description: None,
        max_context: Some(128_000),
        max_output: None,
        tools: true,
        input: Vec::new(),
        output: Vec::new(),
        reasoning: norte_code_wire::ReasoningInfo {
            supported: true,
            can_disable: false,
            efforts: vec!["low".to_owned(), "high".to_owned()],
            supports_budget: false,
            max_budget: None,
        },
        deprecated: false,
    }];
    let mut tree = ui::build_tree(&model);
    type_text(&mut tree, "/reasoning high", &mut model);

    handle_key(
        &mut tree,
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &mut None,
        &mut None,
        &mut model,
        None,
    );

    assert_eq!(
        model.effective_model_selection(),
        Some(("openrouter", "deepseek-v4"))
    );
    assert_eq!(
        model.session().pending_reasoning,
        Some(norte_code_wire::Reasoning::Effort {
            effort: "high".to_owned()
        })
    );
    assert_eq!(
        tree.find::<Composer>("composer")
            .expect("composer")
            .expanded_text(),
        ""
    );
}

#[test]
fn queue_command_changes_the_local_send_mode_without_a_service() {
    let mut model = UiModel::detached();
    let mut tree = ui::build_tree(&model);
    type_text(&mut tree, "/queue interrupt", &mut model);

    handle_key(
        &mut tree,
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &mut None,
        &mut None,
        &mut model,
        None,
    );

    assert_eq!(
        model.preferences.send_mode,
        crate::ui_model::SendMode::Interrupt
    );
    assert_eq!(
        tree.find::<Composer>("composer")
            .expect("composer")
            .expanded_text(),
        ""
    );
}

#[test]
fn debug_command_is_a_runtime_toggle_and_does_not_change_preferences() {
    let mut model = UiModel::detached();
    let configured = model.preferences.debug;
    let mut tree = ui::build_tree(&model);
    type_text(&mut tree, "/debug", &mut model);

    handle_key(
        &mut tree,
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &mut None,
        &mut None,
        &mut model,
        None,
    );

    assert_eq!(model.preferences.debug, configured);
    assert_eq!(
        model.effective_debug_overlay(),
        crate::ui_model::DebugOverlayMode::On
    );
}

#[test]
fn attaching_a_new_session_keeps_the_optimistic_first_message() {
    let mut model = UiModel::detached();
    model.tab = Tab::Chat;
    model.session_mut().active_turn = Some(ActiveTurn {
        id: "old-turn".to_owned(),
    });
    model.session_mut().turn = TurnState::Streaming;
    let mut tree = ui::build_tree(&model);
    tree.find_mut::<ui::Transcript>("stream")
        .expect("transcript")
        .push(ui::Item::User {
            text: "first message".to_owned(),
            turn: None,
        });
    tree.find_mut::<ui::Transcript>("stream")
        .expect("transcript")
        .start_thinking();
    let (sender, receiver) = mpsc::channel(4);
    sender
        .try_send(ClientEvent::Attached {
            session: norte_code_wire::SessionSummary {
                session_id: "new-session".to_owned(),
                ..norte_code_wire::SessionSummary::default()
            },
            preserve_transcript: true,
        })
        .expect("attached event");
    let mut events = Some(receiver);
    let mut commands = None;

    drain_server_events(&mut events, &mut commands, &mut tree, &mut model);

    let painted = painted_text(&mut tree, &model);
    assert!(painted.contains("first message"));
    assert_eq!(painted.matches("thinking 0s").count(), 1, "{painted}");
    assert_eq!(model.session().turn, TurnState::Idle);
    assert!(model.session().active_turn.is_none());
    assert_eq!(
        model.session().attachment,
        SessionAttachmentState::Connecting
    );
    assert_eq!(
        model
            .session()
            .key
            .as_ref()
            .map(norte_code_wire::SessionKey::as_str),
        Some("new-session")
    );
}

#[test]
fn attaching_to_a_subagent_keeps_its_history_and_marks_it() {
    let mut model = UiModel::detached();
    model.tab = Tab::Chat;
    let mut tree = ui::build_tree(&model);
    let (sender, receiver) = mpsc::channel(8);
    sender
        .try_send(ClientEvent::Attached {
            session: norte_code_wire::SessionSummary {
                session_id: "child".to_owned(),
                parent_session_id: Some("parent".to_owned()),
                ..norte_code_wire::SessionSummary::default()
            },
            preserve_transcript: false,
        })
        .expect("attached event");
    sender
        .try_send(ClientEvent::History(vec![norte_code_wire::HistoryItem {
            id: "item-1".to_owned(),
            kind: norte_code_wire::HistoryItemKind::User,
            content: "do the task".to_owned(),
            created_at: 0,
            turn_id: None,
            role: norte_code_wire::MessageRole::User,
            provenance: None,
        }]))
        .expect("history event");
    let mut events = Some(receiver);
    let mut commands = None;

    drain_server_events(&mut events, &mut commands, &mut tree, &mut model);

    let painted = painted_text(&mut tree, &model);
    assert!(painted.contains("do the task"), "{painted}");
    assert!(model.session().is_subagent);
}

#[test]
fn moving_the_composer_cursor_keeps_up_and_down_for_text_navigation() {
    let mut model = UiModel::detached();
    model.tab = Tab::Chat;
    model.sessions = (0..2)
        .map(|index| norte_code_wire::SessionSummary {
            session_id: format!("session-{index}"),
            updated_at: Some(i64::from(index)),
            ..norte_code_wire::SessionSummary::default()
        })
        .collect();
    let mut tree = ui::build_tree(&model);
    type_text(&mut tree, "/open ", &mut model);
    handle_key(
        &mut tree,
        KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
        &mut None,
        &mut None,
        &mut model,
        None,
    );
    let first = tree
        .find::<ui::CommandSuggestions>("command_suggestions")
        .and_then(ui::CommandSuggestions::selected)
        .expect("first session suggestion")
        .to_owned();

    handle_key(
        &mut tree,
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &mut None,
        &mut None,
        &mut model,
        None,
    );

    let after_down = tree
        .find::<ui::CommandSuggestions>("command_suggestions")
        .and_then(ui::CommandSuggestions::selected)
        .expect("session suggestion remains open");
    assert_eq!(after_down, first);
}

#[test]
fn escape_closing_an_overlay_does_not_cancel_the_turn() {
    let mut model = model_with_active_turn();
    let mut tree = ui::build_tree(&model);
    tree.find_mut::<ui::KeyPrompt>("key_prompt")
        .expect("key prompt")
        .open("provider", &[]);
    ui::sync_views(&mut tree, &model);
    let (commands_tx, mut commands_rx) = mpsc::channel(4);
    let mut commands = Some(commands_tx);

    assert!(!handle_key(
        &mut tree,
        escape(),
        &mut commands,
        &mut None,
        &mut model,
        None
    ));
    assert!(commands_rx.try_recv().is_err());
    assert_eq!(model.session().turn, TurnState::Thinking);
    assert!(model.session().active_turn.is_some());
    assert!(
        !tree
            .find::<ui::KeyPrompt>("key_prompt")
            .expect("key prompt")
            .is_open()
    );
}

#[test]
fn ctrl_q_quits_without_cancelling_the_turn() {
    let mut tree = composer_tree(Arc::new(FakeClipboard::default()));
    let (commands_tx, mut commands_rx) = mpsc::channel(4);
    let mut commands = Some(commands_tx);
    let mut model = model_with_active_turn();

    assert!(handle_key(
        &mut tree,
        ctrl_q(),
        &mut commands,
        &mut None,
        &mut model,
        None
    ));
    assert!(commands_rx.try_recv().is_err());
    assert_eq!(model.session().turn, TurnState::Thinking);
    assert!(model.session().active_turn.is_some());
}

#[test]
fn an_uploaded_image_gets_its_chip_and_wire_part() {
    let mut tree = composer_tree(Arc::new(FakeClipboard::default()));
    assert!(fold_upload_event(&image_event(), &mut tree));
    let composer = tree.find::<Composer>("composer").expect("composer");
    assert_eq!(composer.expanded_text(), "[Image #1]");
    assert_eq!(composer.wire_parts().len(), 1);
}

#[test]
fn a_failed_upload_leaves_no_chip() {
    let mut tree = composer_tree(Arc::new(FakeClipboard::default()));
    let event = ClientEvent::UploadFailed {
        reason: crate::client_error::ClientError::upload("host refused the bytes"),
    };
    assert!(fold_upload_event(&event, &mut tree));
    let composer = tree.find::<Composer>("composer").expect("composer");
    assert_eq!(composer.expanded_text(), "");
    assert_eq!(composer.wire_parts(), []);
}

fn turn_finished() -> norte_code_wire::ServerEvent {
    norte_code_wire::ServerEvent {
        request_id: 1,
        session: Some(SessionKey::new("session_1")),
        kind: norte_code_wire::ServerEventKind::TurnFinished(TurnFinished {
            turn: 1,
            phase: norte_code_wire::Phase::Idle,
            committed: true,
            output_schema_valid: None,
        }),
    }
}

#[test]
fn turn_finish_refreshes_the_rail() {
    let mut tree = ui::build_tree(&UiModel::detached());
    let mut model = UiModel::detached();
    let session = SessionKey::new("session_1");
    model.focus_session(&session);
    let (commands_tx, mut commands_rx) = mpsc::channel(4);
    let mut commands = Some(commands_tx);

    fold(&turn_finished(), &mut tree, &mut model, &mut commands);

    assert!(matches!(commands_rx.try_recv(), Ok(UiCommand::RefreshRail(key)) if key == session));
}

#[test]
fn a_started_job_appears_in_the_rail_model() {
    let mut tree = ui::build_tree(&UiModel::detached());
    let mut model = UiModel::detached();
    let mut commands = None;
    let event = norte_code_wire::ServerEvent {
        request_id: 1,
        session: Some(SessionKey::new("session_1")),
        kind: norte_code_wire::ServerEventKind::JobStarted(JobStartedEvent {
            job_id: "job_1".to_owned(),
            tool_call_id: "call_1".to_owned(),
            command: "echo hello".to_owned(),
            started_at: 0,
            limits: norte_code_wire::JobLimits::default(),
        }),
    };

    fold(&event, &mut tree, &mut model, &mut commands);

    assert_eq!(model.session().jobs.len(), 1);
    assert_eq!(model.session().jobs[0].job_id, "job_1");
    assert_eq!(model.session().jobs[0].command, "echo hello");
}

#[test]
fn a_model_changed_event_refreshes_the_rail_window() {
    use norte_code_wire::{AgentRef, ModelInfo};

    let mut tree = ui::build_tree(&UiModel::detached());
    let mut model = UiModel::detached();
    let session = SessionKey::new("session_1");
    model.focus_session(&session);
    model.session_mut().context.used = 64_000;
    model.session_mut().context.window = Some(272_000);
    model.models = vec![ModelInfo {
        provider: "nvidia".to_owned(),
        model: "savant".to_owned(),
        name: "savant".to_owned(),
        description: None,
        max_context: Some(4_000_000),
        max_output: None,
        tools: true,
        input: Vec::new(),
        output: Vec::new(),
        reasoning: norte_code_wire::ReasoningInfo::default(),
        deprecated: false,
    }];
    model.session_mut().model = Some(AgentRef {
        id: "old".to_owned(),
        version: String::new(),
    });
    let mut commands = None;
    let event = norte_code_wire::ServerEvent {
        request_id: 1,
        session: Some(session),
        kind: ServerEventKind::ModelChanged(ModelChanged {
            provider: "nvidia".to_owned(),
            model: "savant".to_owned(),
        }),
    };

    fold(&event, &mut tree, &mut model, &mut commands);

    assert_eq!(
        model.session().model.as_ref().map(|m| m.id.as_str()),
        Some("savant")
    );
    assert_eq!(model.effective_context().window, Some(4_000_000));
    assert_eq!(model.effective_context().used, 64_000);
}

#[test]
fn a_session_todos_event_updates_the_rail_model() {
    use norte_code_wire::{TodoInfo, TodoStatus};

    let mut tree = ui::build_tree(&UiModel::detached());
    let mut model = UiModel::detached();
    let mut commands = None;
    let event = norte_code_wire::ServerEvent {
        request_id: 1,
        session: Some(SessionKey::new("session_1")),
        kind: norte_code_wire::ServerEventKind::SessionTodos(SessionTodosEvent {
            todos: vec![TodoInfo {
                content: "write tests".to_owned(),
                status: TodoStatus::InProgress,
            }],
        }),
    };

    fold(&event, &mut tree, &mut model, &mut commands);

    assert_eq!(model.session().todos.len(), 1);
    assert_eq!(model.session().todos[0].content, "write tests");
    assert_eq!(model.session().todos[0].status, TodoStatus::InProgress);
}

#[test]
fn a_plugin_message_event_is_drawn_in_the_transcript() {
    let mut tree = ui::build_tree(&UiModel::detached());
    let mut model = UiModel::detached();
    let mut commands = None;
    let event = norte_code_wire::ServerEvent {
        request_id: 1,
        session: Some(SessionKey::new("session_1")),
        kind: ServerEventKind::PluginMessageInjected(PluginMessageInjected {
            plugin_id: PluginId::new("browser"),
            call_id: "call_1".to_owned(),
            parts: 2,
        }),
    };

    fold(&event, &mut tree, &mut model, &mut commands);

    let transcript = tree.find::<ui::Transcript>("stream").expect("stream");
    let snapshot = serde_json::to_string(transcript).expect("transcript snapshot");
    assert!(snapshot.contains("plugin browser added a message with 2 part(s)"));
}

#[test]
fn a_plugin_message_rejection_is_drawn_as_a_warning() {
    let mut tree = ui::build_tree(&UiModel::detached());
    let mut model = UiModel::detached();
    let mut commands = None;
    let event = norte_code_wire::ServerEvent {
        request_id: 1,
        session: Some(SessionKey::new("session_1")),
        kind: ServerEventKind::PluginMessageRejected(PluginMessageRejected {
            plugin_id: PluginId::new("browser"),
            call_id: "call_1".to_owned(),
            reason: norte_code_wire::PluginMessageRejection::MediaNotAllowed,
        }),
    };

    fold(&event, &mut tree, &mut model, &mut commands);

    let transcript = tree.find::<ui::Transcript>("stream").expect("stream");
    let snapshot = serde_json::to_string(transcript).expect("transcript snapshot");
    assert!(snapshot.contains("media is not allowed in plugin messages"));
    assert!(snapshot.contains("warn"));
}

#[test]
fn the_new_session_button_sends_the_command() {
    let mut model = UiModel::detached();
    model.tab = crate::ui_model::Tab::Sessions;
    let mut tree = ui::build_tree(&model);
    ui::sync_views(&mut tree, &model);
    tree.find_mut::<ui::SessionsPage>("sessions")
        .expect("sessions")
        .set_data(Vec::new(), None, Arc::default());
    let theme = model.preferences.catalog.theme(&model.preferences.theme);
    let area = ratatui::layout::Rect::new(0, 0, 100, 24);
    let mut buf = ratatui::buffer::Buffer::empty(area);
    tree.render(area, &mut buf, &theme);

    press_button(&mut tree, "new_session");

    let (commands_tx, mut commands_rx) = mpsc::channel(4);
    let mut commands = Some(commands_tx);
    drain_sessions_actions(&mut tree, &mut commands, &mut model);
    assert!(matches!(
        commands_rx.try_recv(),
        Ok(UiCommand::NewDraft { model: None })
    ));
}

#[test]
fn creating_a_session_switches_to_chat_and_sends_the_command() {
    let mut model = UiModel::detached();
    model.tab = crate::ui_model::Tab::Sessions;
    let mut tree = ui::build_tree(&model);
    let (commands_tx, mut commands_rx) = mpsc::channel(4);
    let mut commands = Some(commands_tx);
    tree.find_mut::<ui::SessionsPage>("sessions")
        .expect("sessions")
        .set_data(Vec::new(), None, Arc::default());
    ui::sync_views(&mut tree, &model);
    let new_key = KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE);
    let _ = tree.handle_event(&InputEvent::Key(new_key));

    drain_sessions_actions(&mut tree, &mut commands, &mut model);

    assert!(matches!(
        commands_rx.try_recv(),
        Ok(UiCommand::NewDraft { model: None })
    ));
    assert_eq!(model.tab, crate::ui_model::Tab::Chat);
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

#[test]
fn a_refused_prompt_clears_the_loading_row() {
    let mut model = UiModel::detached();
    let mut tree = ui::build_tree(&model);
    tree.find_mut::<ui::Transcript>("stream")
        .expect("stream")
        .start_thinking();
    assert!(painted_text(&mut tree, &model).matches("thinking").count() > 1);

    let (send, receive) = mpsc::channel(4);
    send.try_send(ClientEvent::SendFailed {
        reason: crate::client_error::ClientError::send_prompt("session busy"),
    })
    .expect("queued failure");
    let mut events = Some(receive);
    let mut commands = None;

    let outcome = drain_server_events(&mut events, &mut commands, &mut tree, &mut model);

    assert_eq!(outcome.events, 1);
    let painted = painted_text(&mut tree, &model);
    assert_eq!(painted.matches("thinking").count(), 1, "{painted}");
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

#[test]
fn closing_rename_returns_focus_to_the_sessions_page() {
    let mut model = UiModel::detached();
    model.tab = Tab::Sessions;
    let mut tree = ui::build_tree(&model);
    tree.find_mut::<ui::SessionsPage>("sessions")
        .expect("sessions page")
        .set_data(
            vec![norte_code_wire::SessionSummary {
                session_id: "session_1".to_owned(),
                title: Some("original name".to_owned()),
                ..Default::default()
            }],
            None,
            crate::session_stats::SharedUsage::default(),
        );
    ui::sync_views(&mut tree, &model);
    assert!(tree.focus("sessions"));
    let mut commands = None;
    let mut events = None;

    let rename = KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE);
    handle_key(
        &mut tree,
        rename,
        &mut commands,
        &mut events,
        &mut model,
        None,
    );
    assert_eq!(tree.focused_id(), Some("title:input"));

    let confirm = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    handle_key(
        &mut tree,
        confirm,
        &mut commands,
        &mut events,
        &mut model,
        None,
    );
    assert_eq!(tree.focused_id(), Some("sessions"));
}

#[test]
fn background_jobs_are_not_shown_in_the_rail() {
    let mut model = UiModel::detached();
    model.session_mut().jobs = vec![norte_code_wire::JobSummary {
        job_id: "job_1".to_owned(),
        command: "echo hello".to_owned(),
        ..Default::default()
    }];
    let mut tree = ui::build_tree(&model);
    sync_chrome(&mut tree, &model);
    let theme = model.preferences.catalog.theme(&model.preferences.theme);
    let area = ratatui::layout::Rect::new(0, 0, 100, 40);
    let mut buf = ratatui::buffer::Buffer::empty(area);

    tree.render(area, &mut buf, &theme);

    let sheet = &buf;
    let painted: String = (0..area.height)
        .flat_map(|y| (0..28).map(move |x| sheet[(x, y)].symbol().to_string()))
        .collect();
    assert!(!painted.contains("JOBS"), "{painted}");
    assert!(!painted.contains("echo hello"), "{painted}");
}

#[test]
fn plans_command_opens_the_selected_plan_and_returns_to_the_list() {
    let mut model = UiModel::detached();
    for index in 0..4 {
        model
            .session_mut()
            .plans
            .push(plan(&format!("plan_{index}")));
    }
    let mut tree = rendered_tree(&model, 24);

    type_text(&mut tree, "/plans", &mut model);
    let mut commands = None;
    press_app_key(&mut tree, KeyCode::Enter, &mut commands, &mut model);
    for _ in 0..3 {
        press_app_key(&mut tree, KeyCode::Down, &mut commands, &mut model);
    }
    press_app_key(&mut tree, KeyCode::Enter, &mut commands, &mut model);

    let overlay = tree
        .find::<ui::PlanOverlay>("plan_overlay")
        .expect("plan overlay");
    assert_eq!(overlay.plan().map(|plan| plan.id.as_str()), Some("plan_3"));
    press_app_key(&mut tree, KeyCode::Esc, &mut commands, &mut model);
    let overlay = tree.find::<ui::PlanOverlay>("plan_overlay").unwrap();
    assert!(overlay.is_open());
    assert!(overlay.plan().is_none());
    press_app_key(&mut tree, KeyCode::Esc, &mut commands, &mut model);
    assert!(
        !tree
            .find::<ui::PlanOverlay>("plan_overlay")
            .unwrap()
            .is_open()
    );
}

#[test]
fn tab_in_chat_keeps_focus_on_the_composer() {
    let mut model = UiModel::detached();
    let mut tree = ui::build_tree(&model);
    ui::sync_views(&mut tree, &model);
    let mut commands = None;
    press_app_key(&mut tree, KeyCode::Tab, &mut commands, &mut model);
    assert_eq!(tree.focused_id(), Some("composer"));
}

#[test]
fn host_command_shows_information_and_escape_returns_to_chat() {
    let mut model = UiModel::detached();
    model.service_url = "http://127.0.0.1:8787".to_owned();
    let mut tree = ui::build_tree(&model);
    let (sender, mut receiver) = mpsc::channel(4);
    let mut commands = Some(sender);
    type_text(&mut tree, "/host", &mut model);
    press_app_key(&mut tree, KeyCode::Enter, &mut commands, &mut model);
    assert!(
        tree.find::<ui::HostOverlay>("host_overlay")
            .unwrap()
            .is_open()
    );
    assert!(matches!(receiver.try_recv(), Ok(UiCommand::RefreshViews)));
    let area = ratatui::layout::Rect::new(0, 0, 100, 24);
    let text = crate::test_support::rendered_in(&mut tree, area, &Theme::default());
    assert!(
        text.contains("HOST") && text.contains("127.0.0.1:8787"),
        "{text}"
    );
    assert!(
        text.contains("1 Chat"),
        "the chat header remains visible: {text}"
    );
    press_app_key(&mut tree, KeyCode::Esc, &mut commands, &mut model);
    assert!(
        !tree
            .find::<ui::HostOverlay>("host_overlay")
            .unwrap()
            .is_open()
    );
    assert_eq!(tree.focused_id(), Some("composer"));
}

#[test]
fn plugin_install_command_queues_all_requested_packages() {
    let mut model = UiModel::detached();
    let mut tree = ui::build_tree(&model);
    let (sender, mut receiver) = mpsc::channel(4);
    let mut commands = Some(sender);
    type_text(
        &mut tree,
        "/plugin install https://example.test/repo one,two",
        &mut model,
    );
    press_app_key(&mut tree, KeyCode::Enter, &mut commands, &mut model);
    assert!(
        matches!(receiver.try_recv(), Ok(UiCommand::Plugin(crate::client::PluginOp::InstallMany { url, packages })) if url == "https://example.test/repo" && packages == ["one", "two"])
    );
}

#[test]
fn clear_data_command_requires_confirmation() {
    let mut model = UiModel::detached();
    let mut tree = ui::build_tree(&model);
    let (sender, mut receiver) = mpsc::channel(4);
    let mut commands = Some(sender);
    type_text(&mut tree, "/clear-data", &mut model);
    press_app_key(&mut tree, KeyCode::Enter, &mut commands, &mut model);
    assert_eq!(model.tab, Tab::Chat);
    assert!(
        tree.find::<ui::ClearDataOverlay>("clear_data_overlay")
            .unwrap()
            .is_open()
    );
    assert!(receiver.try_recv().is_err());
    press_app_key(&mut tree, KeyCode::Enter, &mut commands, &mut model);
    assert!(receiver.try_recv().is_err());
    assert!(
        !tree
            .find::<ui::ClearDataOverlay>("clear_data_overlay")
            .unwrap()
            .is_open()
    );
    type_text(&mut tree, "/clear-data", &mut model);
    press_app_key(&mut tree, KeyCode::Enter, &mut commands, &mut model);
    press_app_key(&mut tree, KeyCode::Esc, &mut commands, &mut model);
    assert!(receiver.try_recv().is_err());
    assert!(
        !tree
            .find::<ui::ClearDataOverlay>("clear_data_overlay")
            .unwrap()
            .is_open()
    );
    type_text(&mut tree, "/clear-data", &mut model);
    press_app_key(&mut tree, KeyCode::Enter, &mut commands, &mut model);
    press_app_key(&mut tree, KeyCode::Right, &mut commands, &mut model);
    press_app_key(&mut tree, KeyCode::Enter, &mut commands, &mut model);
    assert_eq!(model.tab, Tab::Chat);
    assert!(matches!(receiver.try_recv(), Ok(UiCommand::ClearData)));
}

#[test]
fn clear_data_confirmation_stays_open_when_service_is_disconnected() {
    let mut model = UiModel::detached();
    let mut tree = ui::build_tree(&model);
    let mut commands = None;
    type_text(&mut tree, "/clear-data", &mut model);
    press_app_key(&mut tree, KeyCode::Enter, &mut commands, &mut model);
    press_app_key(&mut tree, KeyCode::Right, &mut commands, &mut model);
    press_app_key(&mut tree, KeyCode::Enter, &mut commands, &mut model);
    assert!(
        tree.find::<ui::ClearDataOverlay>("clear_data_overlay")
            .unwrap()
            .is_open()
    );
    assert_eq!(model.tab, Tab::Chat);
}

#[test]
fn settings_clear_button_uses_the_shared_confirmation_without_erasing_immediately() {
    let mut model = UiModel::detached();
    model.tab = Tab::Settings;
    let mut tree = rendered_tree(&model, 80);
    tree.focus("settings");
    let (sender, mut receiver) = mpsc::channel(4);
    let mut commands = Some(sender);
    for _ in 0..12 {
        press_app_key(&mut tree, KeyCode::Down, &mut commands, &mut model);
    }
    press_app_key(&mut tree, KeyCode::Enter, &mut commands, &mut model);
    assert!(
        tree.find::<ui::ClearDataOverlay>("clear_data_overlay")
            .unwrap()
            .is_open()
    );
    assert!(receiver.try_recv().is_err());
    press_app_key(&mut tree, KeyCode::Right, &mut commands, &mut model);
    press_app_key(&mut tree, KeyCode::Enter, &mut commands, &mut model);
    assert!(matches!(receiver.try_recv(), Ok(UiCommand::ClearData)));
    assert_eq!(model.tab, Tab::Settings);
}

#[test]
fn preference_commands_apply_in_chat_and_keep_invalid_drafts() {
    let mut model = UiModel::detached();
    let mut tree = ui::build_tree(&model);
    let mut commands = None;
    type_text(&mut tree, "/diff split", &mut model);
    press_app_key(&mut tree, KeyCode::Enter, &mut commands, &mut model);
    assert_eq!(model.preferences.diff_mode, crate::diff::DiffMode::Split);
    assert_eq!(
        tree.find::<Composer>("composer").unwrap().expanded_text(),
        ""
    );

    type_text(&mut tree, "/charts-density 7", &mut model);
    press_app_key(&mut tree, KeyCode::Enter, &mut commands, &mut model);
    assert_eq!(model.preferences.chart_density, 4);
    assert_eq!(
        tree.find::<Composer>("composer").unwrap().expanded_text(),
        "/charts-density 7"
    );
}

#[test]
fn control_shift_enter_adds_a_newline_without_sending() {
    let mut model = UiModel::detached();
    let mut tree = ui::build_tree(&model);
    let (sender, mut receiver) = mpsc::channel(4);
    let mut commands = Some(sender);
    type_text(&mut tree, "first", &mut model);
    handle_key(
        &mut tree,
        KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL | KeyModifiers::SHIFT),
        &mut commands,
        &mut None,
        &mut model,
        None,
    );
    assert_eq!(
        tree.find::<Composer>("composer").unwrap().expanded_text(),
        "first\n"
    );
    assert!(receiver.try_recv().is_err());
}

fn tool_finished(tool: &str, is_error: bool) -> norte_code_wire::ServerEvent {
    norte_code_wire::ServerEvent {
        request_id: 1,
        session: Some(SessionKey::new("session_1")),
        kind: ServerEventKind::ToolFinished(ToolFinishedEvent {
            turn: 1,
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
}

#[test]
fn escape_closing_the_plan_preview_does_not_cancel_the_turn() {
    let mut model = model_with_active_turn();
    for index in 0..4 {
        model
            .session_mut()
            .plans
            .push(plan(&format!("plan_{index}")));
    }
    let mut tree = rendered_tree(&model, 24);
    tree.find_mut::<ui::PlanOverlay>("plan_overlay")
        .unwrap()
        .open(model.session().plans[3].clone());
    ui::sync_views(&mut tree, &model);
    assert!(
        tree.find::<ui::PlanOverlay>("plan_overlay")
            .expect("plan overlay")
            .is_open()
    );
    let (commands_tx, mut commands_rx) = mpsc::channel(4);
    let mut commands = Some(commands_tx);

    assert!(!handle_key(
        &mut tree,
        escape(),
        &mut commands,
        &mut None,
        &mut model,
        None
    ));
    let queued = commands_rx.try_recv();
    assert!(queued.is_err(), "queued command: {queued:?}");
    assert_eq!(model.session().turn, TurnState::Thinking);
    assert!(model.session().active_turn.is_some());
    assert!(
        !tree
            .find::<ui::PlanOverlay>("plan_overlay")
            .expect("plan overlay")
            .is_open()
    );
}

#[test]
fn a_finished_plan_tool_refreshes_the_rail_immediately() {
    let mut tree = ui::build_tree(&UiModel::detached());
    let mut model = UiModel::detached();
    let session = SessionKey::new("session_1");
    model.focus_session(&session);
    let (commands_tx, mut commands_rx) = mpsc::channel(4);
    let mut commands = Some(commands_tx);

    fold(
        &tool_finished("plan", false),
        &mut tree,
        &mut model,
        &mut commands,
    );

    assert!(matches!(commands_rx.try_recv(), Ok(UiCommand::RefreshRail(key)) if key == session));
}

#[test]
fn a_failed_plan_tool_does_not_refresh_the_rail() {
    let mut tree = ui::build_tree(&UiModel::detached());
    let mut model = UiModel::detached();
    let (commands_tx, mut commands_rx) = mpsc::channel(4);
    let mut commands = Some(commands_tx);

    fold(
        &tool_finished("plan", true),
        &mut tree,
        &mut model,
        &mut commands,
    );

    assert!(commands_rx.try_recv().is_err());
}

#[test]
fn an_unrelated_finished_tool_does_not_refresh_the_rail() {
    let mut tree = ui::build_tree(&UiModel::detached());
    let mut model = UiModel::detached();
    let (commands_tx, mut commands_rx) = mpsc::channel(4);
    let mut commands = Some(commands_tx);

    fold(
        &tool_finished("shell", false),
        &mut tree,
        &mut model,
        &mut commands,
    );

    assert!(commands_rx.try_recv().is_err());
}

#[test]
fn ctrl_d_opens_and_enter_confirms_the_delete_dialog() {
    use std::collections::HashMap;

    let mut model = UiModel::detached();
    model.tab = Tab::Models;
    let mut tree = ui::build_tree(&model);
    ui::sync_views(&mut tree, &model);
    let page = tree.find_mut::<ui::ModelsPage>("models").expect("models");
    page.set_data(ui::ModelsData {
        models: vec![crate::test_support::model_info("openrouter", "one")],
        key_status: HashMap::from([(
            "openrouter".to_owned(),
            crate::test_support::provider_key_status(norte_code_wire::ProviderKeySource::File, &[]),
        )]),
        active: None,
    });
    assert!(tree.focus("models"));

    let (send, mut commands_rx) = mpsc::channel(4);
    let mut commands = Some(send);
    let mut events: Option<mpsc::Receiver<ClientEvent>> = None;
    let ctrl_d = KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL);
    handle_key(
        &mut tree,
        ctrl_d,
        &mut commands,
        &mut events,
        &mut model,
        None,
    );
    assert_eq!(
        tree.focused_id(),
        Some("delete_key_confirm"),
        "{}",
        tree.inspect_outline()
    );

    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    handle_key(
        &mut tree,
        enter,
        &mut commands,
        &mut events,
        &mut model,
        None,
    );
    match commands_rx.try_recv() {
        Ok(UiCommand::DeleteSecret { provider }) => assert_eq!(provider, "openrouter"),
        other => panic!("unexpected command: {other:?}"),
    }
    assert!(
        !tree
            .find::<ui::ModelsPage>("models")
            .expect("models")
            .confirming_delete()
    );
}

#[test]
fn tab_and_arrows_navigate_the_delete_dialog_before_enter() {
    use std::collections::HashMap;

    let mut model = UiModel::detached();
    model.tab = Tab::Models;
    let mut tree = ui::build_tree(&model);
    ui::sync_views(&mut tree, &model);
    tree.find_mut::<ui::ModelsPage>("models")
        .expect("models")
        .set_data(ui::ModelsData {
            models: vec![crate::test_support::model_info("openrouter", "one")],
            key_status: HashMap::from([(
                "openrouter".to_owned(),
                crate::test_support::provider_key_status(
                    norte_code_wire::ProviderKeySource::File,
                    &[],
                ),
            )]),
            active: None,
        });

    let (send, mut commands_rx) = mpsc::channel(4);
    let mut commands = Some(send);
    let mut events: Option<mpsc::Receiver<ClientEvent>> = None;
    let mut press = |tree: &mut Tree, key: KeyEvent| {
        handle_key(tree, key, &mut commands, &mut events, &mut model, None);
    };

    press(
        &mut tree,
        KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL),
    );
    assert_eq!(
        tree.find::<ui::ModelsPage>("models")
            .expect("models")
            .focus_id(),
        Some("delete_key_confirm")
    );

    press(&mut tree, KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
    assert_eq!(
        tree.find::<ui::ModelsPage>("models")
            .expect("models")
            .focus_id(),
        Some("delete_key_cancel")
    );
    press(&mut tree, KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
    assert_eq!(
        tree.find::<ui::ModelsPage>("models")
            .expect("models")
            .focus_id(),
        Some("delete_key_confirm")
    );
    press(&mut tree, KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
    press(&mut tree, KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(commands_rx.try_recv().is_err());
    assert!(
        !tree
            .find::<ui::ModelsPage>("models")
            .expect("models")
            .confirming_delete()
    );
}

#[test]
fn deleting_an_environment_key_shows_a_toast() {
    use std::collections::HashMap;

    let mut model = UiModel::detached();
    model.tab = Tab::Models;
    let mut tree = ui::build_tree(&model);
    ui::sync_views(&mut tree, &model);
    tree.find_mut::<ui::ModelsPage>("models")
        .expect("models")
        .set_data(ui::ModelsData {
            models: vec![crate::test_support::model_info("openrouter", "one")],
            key_status: HashMap::from([(
                "openrouter".to_owned(),
                crate::test_support::provider_key_status(
                    norte_code_wire::ProviderKeySource::Environment,
                    &["OPENROUTER_API_KEY"],
                ),
            )]),
            active: None,
        });
    assert!(tree.focus("models"));

    let (send, mut commands_rx) = mpsc::channel(4);
    let mut commands = Some(send);
    let mut events: Option<mpsc::Receiver<ClientEvent>> = None;
    handle_key(
        &mut tree,
        KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL),
        &mut commands,
        &mut events,
        &mut model,
        None,
    );

    assert!(
        tree.find::<ui::ToastHost>("toast")
            .expect("toast")
            .is_active()
    );
    let painted = crate::test_support::rendered(&mut tree);
    assert!(painted.contains("only saved keys can be removed"));
    assert!(
        !tree
            .find::<ui::ModelsPage>("models")
            .expect("models")
            .confirming_delete()
    );
    assert!(commands_rx.try_recv().is_err());
}

#[test]
fn enter_confirms_delete_and_closes_the_overlay() {
    let mut model = UiModel::detached();
    model.tab = Tab::Sessions;
    let mut tree = ui::build_tree(&model);
    tree.find_mut::<ui::SessionsPage>("sessions")
        .expect("sessions page")
        .set_data(
            vec![norte_code_wire::SessionSummary {
                session_id: "doomed".to_owned(),
                ..Default::default()
            }],
            None,
            crate::session_stats::SharedUsage::default(),
        );
    ui::sync_views(&mut tree, &model);
    assert!(tree.focus("sessions"));
    let mut commands = None;
    let mut events = None;

    handle_key(
        &mut tree,
        KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE),
        &mut commands,
        &mut events,
        &mut model,
        None,
    );
    assert_eq!(tree.focused_id(), Some("delete_confirm"));

    handle_key(
        &mut tree,
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &mut commands,
        &mut events,
        &mut model,
        None,
    );

    assert_eq!(
        tree.focused_id(),
        Some("sessions"),
        "confirm must close the delete overlay and return focus"
    );
}

#[test]
fn a_parked_session_folds_its_live_text_and_finishes_independently() {
    let first = SessionKey::new("first");
    let second = SessionKey::new("second");
    let mut model = UiModel::detached();
    model.focus_session(&second);
    model.focus_session(&first);
    let mut tree = ui::build_tree(&model);
    let (sender, receiver) = mpsc::channel(8);
    let delta = |text: &str| {
        ServerEventKind::Delta(DeltaEvent {
            turn: 3,
            delta: norte_code_wire::Delta::Text {
                index: 0,
                text: text.to_owned(),
            },
        })
    };
    for (key, kind) in [
        (&first, delta("First tab response")),
        (
            &second,
            ServerEventKind::TurnStarted(TurnStarted { turn: 3 }),
        ),
        (&second, delta("Second tab response")),
        (
            &second,
            ServerEventKind::TurnFinished(TurnFinished {
                turn: 3,
                phase: norte_code_wire::Phase::Idle,
                committed: true,
                output_schema_valid: None,
            }),
        ),
    ] {
        let event = ServerEvent::new(0, Some(key.clone()), kind);
        sender
            .try_send(ClientEvent::Server(Box::new(event)).for_session(key))
            .expect("queued");
    }
    let mut events = Some(receiver);
    let (commands, mut sent) = mpsc::channel(4);
    drain_server_events(&mut events, &mut Some(commands), &mut tree, &mut model);

    assert_eq!(model.session().key.as_ref(), Some(&first));
    assert_eq!(model.session().turn, TurnState::Streaming);
    assert!(!painted_text(&mut tree, &model).contains("Second tab response"));
    assert!(matches!(sent.try_recv(), Ok(UiCommand::RefreshRail(key)) if key == second));

    model.focus_session(&second);
    super::swap_session_workspace(&mut tree, &mut model, Some(&first));
    let painted = painted_text(&mut tree, &model);
    assert!(painted.contains("Second tab response"), "{painted}");
    assert!(!painted.contains("First tab response"), "{painted}");
    assert_eq!(model.session().turn, TurnState::Idle);
}
