use super::super::*;
use super::*;

#[test]
fn sealed_history_frontier_is_visible_without_stopping_the_active_turn() {
    let key = SessionKey::new("sealed-history-test");
    let mut model = UiModel::detached();
    model.tab = Tab::Chat;
    model.focus_session(&key);
    model.session_mut().active_turn = Some(ActiveTurn { id: "live".into() });
    model.session_mut().turn = TurnState::Streaming;
    let mut tree = ui::build_tree(&model);
    fold(
        &ServerEvent {
            request_id: 1,
            session: Some(key),
            kind: ServerEventKind::HistoryPage(norte_code_wire::HistoryPage {
                earlier_history_unavailable: true,
                has_more: false,
                next: None,
                items: vec![],
            }),
        }
        .into(),
        &mut tree,
        &mut model,
        &mut None,
    );
    assert_eq!(
        model
            .session()
            .active_turn
            .as_ref()
            .expect("turn still active")
            .id,
        "live"
    );
    assert_eq!(model.session().turn, TurnState::Streaming);
    assert!(
        painted_text(&mut tree, &model).contains("Earlier history"),
        "reader should see the frontier"
    );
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
        }
        .into(),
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
        }
        .into(),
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

    super::super::input::set_selected_model(
        &mut tree,
        &mut commands,
        &mut model,
        "codex",
        "new-model",
    );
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
    super::super::event_fold::drain_server_events(
        &mut events,
        &mut commands,
        &mut tree,
        &mut model,
    );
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
    swap_session_workspace(&mut tree, &mut model, None);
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
            request: None,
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
        .try_send(ClientEvent::History(norte_code_wire::HistoryPage {
            earlier_history_unavailable: false,
            next: None,
            items: vec![norte_code_wire::HistoryItem {
                id: "item-1".to_owned(),
                kind: norte_code_wire::HistoryItemKind::User,
                content: "do the task".to_owned(),
                created_at: 0,
                turn_id: None,
                role: norte_code_wire::MessageRole::User,
                provenance: None,
                call_id: None,
            }],
            has_more: false,
        }))
        .expect("history event");
    let mut events = Some(receiver);
    let mut commands = None;

    drain_server_events(&mut events, &mut commands, &mut tree, &mut model);

    let painted = painted_text(&mut tree, &model);
    assert!(painted.contains("do the task"), "{painted}");
    assert!(model.session().is_subagent);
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
        kind: norte_code_wire::ServerEventKind::JobStarted(norte_code_wire::JobInfo {
            id: "job_1".to_owned(),
            label: "echo hello".to_owned(),
            tool_call_id: "call_1".to_owned(),
            started_at: 0,
            limits: None,
            state: norte_code_wire::JobState::Running,
            exit_code: None,
            timed_out: false,
            elapsed_ms: 0,
            output: String::new(),
            dropped: false,
            output_bytes_total: 0,
        }),
    };

    fold(&event.into(), &mut tree, &mut model, &mut commands);

    assert_eq!(model.session().jobs.len(), 1);
    assert_eq!(model.session().jobs[0].id, "job_1");
    assert_eq!(model.session().jobs[0].label, "echo hello");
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

    fold(&event.into(), &mut tree, &mut model, &mut commands);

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

    fold(&event.into(), &mut tree, &mut model, &mut commands);

    assert_eq!(model.session().todos.len(), 1);
    assert_eq!(model.session().todos[0].content, "write tests");
    assert_eq!(model.session().todos[0].status, TodoStatus::InProgress);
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
    model.session_mut().jobs = vec![norte_code_wire::JobInfo {
        id: "job_1".to_owned(),
        label: "echo hello".to_owned(),
        state: norte_code_wire::JobState::Running,
        exit_code: None,
        timed_out: false,
        output: String::new(),
        output_bytes_total: 0,
        dropped: false,
        elapsed_ms: 0,
        tool_call_id: String::new(),
        started_at: 0,
        limits: None,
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
            turn: Some(3),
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
            ServerEventKind::TurnStarted(TurnStarted { turn: Some(3) }),
        ),
        (&second, delta("Second tab response")),
        (
            &second,
            ServerEventKind::TurnFinished(TurnFinished {
                policy_stop: None,
                error: None,
                cancelled: false,
                turn: Some(3),
                phase: norte_code_wire::Phase::Idle,
                committed: true,
                output_schema_valid: None,
            }),
        ),
        (&second, delta("stale after finish")),
        (
            &second,
            ServerEventKind::InputAccepted(norte_code_wire::InputAccepted {
                turn_id: "turn_3".into(),
                queued: false,
            }),
        ),
    ] {
        let mut event: norte_code_client::DecodedEvent = ServerEvent {
            request_id: 0,
            session: Some(key.clone()),
            kind,
        }
        .into();
        event.turn_id = raep_types::TurnId::new("turn_3").ok();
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
    swap_session_workspace(&mut tree, &mut model, Some(&first));
    let painted = painted_text(&mut tree, &model);
    assert!(painted.contains("Second tab response"), "{painted}");
    assert!(!painted.contains("stale after finish"));
    assert!(!painted.contains("First tab response"), "{painted}");
    assert_eq!(model.session().turn, TurnState::Idle);
}
