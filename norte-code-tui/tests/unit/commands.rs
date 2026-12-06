use super::*;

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
