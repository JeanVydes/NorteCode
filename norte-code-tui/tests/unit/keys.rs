use super::*;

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
    // The request goes out, and the state waits for the host: it is the
    // host's `TurnStopped` that ends the turn, so nothing is claimed early.
    assert!(
        matches!(commands_rx.try_recv(), Ok(UiCommand::CancelTurn { turn_id, .. }) if turn_id == "turn_1")
    );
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
fn a_closed_client_keeps_the_draft_without_showing_a_turn() {
    let mut model = UiModel::detached();
    model.tab = Tab::Chat;
    model.session_mut().attachment = SessionAttachmentState::Ready;
    let mut tree = ui::build_tree(&model);
    let (sender, receiver) = mpsc::channel(1);
    drop(receiver);
    let mut commands = Some(sender);
    let mut events = None;
    type_text(&mut tree, "keep this draft", &mut model);

    handle_key(
        &mut tree,
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &mut commands,
        &mut events,
        &mut model,
        None,
    );

    assert_eq!(model.session().turn, TurnState::Idle);
    assert_eq!(
        tree.find::<Composer>("composer")
            .expect("composer")
            .expanded_text(),
        "keep this draft"
    );
    assert!(
        tree.find::<ui::Transcript>("stream")
            .expect("stream")
            .items()
            .iter()
            .all(|item| !matches!(item, ui::Item::User { .. }))
    );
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
fn observer_can_request_control_once_but_cannot_cancel_or_detach_the_hosts_turn() {
    let mut model = model_with_active_turn();
    model.session_mut().control_mode = Some(raep_types::AttachMode::Observer);
    let mut tree = ui::build_tree(&model);
    ui::sync_views(&mut tree, &model);
    let (tx, mut rx) = mpsc::channel(4);
    let mut commands = Some(tx);
    for (code, mods) in [
        (KeyCode::Esc, KeyModifiers::NONE),
        (KeyCode::Char('g'), KeyModifiers::CONTROL),
    ] {
        handle_key(
            &mut tree,
            KeyEvent::new(code, mods),
            &mut commands,
            &mut None,
            &mut model,
            None,
        );
    }
    assert!(rx.try_recv().is_err());
    for _ in 0..2 {
        handle_key(
            &mut tree,
            KeyEvent::new(KeyCode::Char('c'), KeyModifiers::ALT),
            &mut commands,
            &mut None,
            &mut model,
            None,
        );
    }
    assert!(matches!(rx.try_recv(), Ok(UiCommand::TakeControl(_))));
    assert!(rx.try_recv().is_err());
    assert!(model.session().takeover_pending);
    assert!(!model.session().can_write());
}

#[test]
fn pending_takeover_keeps_shifted_first_letter_without_replaying_enter() {
    let mut model = model_with_active_turn();
    model.session_mut().control_mode = Some(raep_types::AttachMode::Observer);
    let mut tree = ui::build_tree(&model);
    ui::sync_views(&mut tree, &model);
    let (tx, mut rx) = mpsc::channel(8);
    let mut commands = Some(tx);
    let mut press = |tree: &mut terminalui::Tree, model: &mut UiModel, code, mods| {
        handle_key(
            tree,
            KeyEvent::new(code, mods),
            &mut commands,
            &mut None,
            model,
            None,
        );
    };
    press(&mut tree, &mut model, KeyCode::Char('c'), KeyModifiers::ALT);
    assert!(matches!(rx.try_recv(), Ok(UiCommand::TakeControl(_))));
    for (code, mods) in [
        (KeyCode::Char('R'), KeyModifiers::SHIFT),
        (KeyCode::Char('é'), KeyModifiers::NONE),
        (KeyCode::Enter, KeyModifiers::NONE),
    ] {
        press(&mut tree, &mut model, code, mods);
    }
    assert!(rx.try_recv().is_err());
    // The transfer was refused: observer keystrokes do not alter the retained draft.
    model.session_mut().takeover_pending = false;
    ui::sync_views(&mut tree, &model);
    press(
        &mut tree,
        &mut model,
        KeyCode::Char('x'),
        KeyModifiers::NONE,
    );
    assert_eq!(
        tree.find::<ui::Composer>("composer")
            .unwrap()
            .expanded_text(),
        "Ré"
    );
    assert!(rx.try_recv().is_err());
}
