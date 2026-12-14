use super::*;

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

    fold(&event.into(), &mut tree, &mut model, &mut None);

    let active = model
        .session()
        .active_turn
        .as_ref()
        .expect("the turn is back");
    assert_eq!(active.id, "turn_9");
    assert_eq!(model.session().turn, TurnState::RunningTool);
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

    fold(&event.into(), &mut tree, &mut model, &mut commands);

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

    fold(&event.into(), &mut tree, &mut model, &mut commands);

    let transcript = tree.find::<ui::Transcript>("stream").expect("stream");
    let snapshot = serde_json::to_string(transcript).expect("transcript snapshot");
    assert!(snapshot.contains("media is not allowed in plugin messages"));
    assert!(snapshot.contains("warn"));
}
#[test]

fn a_refused_prompt_clears_the_loading_row() {
    let mut model = UiModel::detached();
    let mut tree = ui::build_tree(&model);
    tree.find_mut::<ui::Transcript>("stream")
        .expect("stream")
        .start_thinking();
    // The footer names the turn's state, and the activity header says thinking:
    // both are the loading row.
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

#[test]
fn a_session_phase_frame_for_the_active_turn_is_kept() {
    let mut tree = composer_tree(Arc::new(FakeClipboard::default()));
    let mut model = UiModel::detached();
    model.session_mut().active_turn = Some(crate::ui_model::ActiveTurn {
        id: "opaque-seven".to_owned(),
    });
    model.session_mut().active_runtime_turn = Some(7);
    let phase = |turn: Option<u64>| ServerEvent {
        request_id: 0,
        session: Some(SessionKey::new("session_1")),
        kind: ServerEventKind::SessionPhaseChanged(norte_code_wire::events::SessionPhaseChanged {
            turn,
            phase: norte_code_wire::Phase::AwaitingTool,
        }),
    };

    fold(&phase(Some(7)).into(), &mut tree, &mut model, &mut None);
    assert_eq!(
        model.session().session_phase,
        Some(norte_code_wire::Phase::AwaitingTool)
    );
    // A frame for a turn that is no longer active is late, not news.
    model.session_mut().session_phase = None;
    fold(&phase(Some(3)).into(), &mut tree, &mut model, &mut None);
    assert_eq!(model.session().session_phase, None);
}

#[test]
fn an_unscoped_idle_phase_does_not_hide_an_active_turn() {
    let mut tree = composer_tree(Arc::new(FakeClipboard::default()));
    let mut model = UiModel::detached();
    model.session_mut().active_turn = Some(crate::ui_model::ActiveTurn {
        id: "opaque-seven".to_owned(),
    });
    model.session_mut().active_runtime_turn = Some(7);
    model.session_mut().turn = TurnState::Connecting;
    let event = ServerEvent {
        request_id: 0,
        session: Some(SessionKey::new("session_1")),
        kind: ServerEventKind::SessionPhaseChanged(norte_code_wire::events::SessionPhaseChanged {
            turn: None,
            phase: norte_code_wire::Phase::Idle,
        }),
    };

    fold(&event.into(), &mut tree, &mut model, &mut None);

    assert_eq!(model.session().session_phase, None);
    assert_eq!(model.session().turn, TurnState::Connecting);
}

#[test]
fn opaque_turns_reach_the_transcript_without_an_ordinal() {
    use norte_code_client::{DecodedEvent, ReceivedKind};
    use norte_code_wire::{Delta, PublicTurnId, TurnPhaseName};
    fn received(id: &PublicTurnId, kind: ReceivedKind) -> DecodedEvent {
        let mut event: DecodedEvent = ServerEvent {
            request_id: 0,
            session: Some(SessionKey::new("session_1")),
            kind,
        }
        .into();
        event.turn_id = Some(id.clone());
        event
    }
    let mut model = UiModel::detached();
    let mut tree = ui::build_tree(&model);
    let mut commands = None;
    let a = PublicTurnId::new("distinct-parent-a").expect("opaque ID");
    let b = PublicTurnId::new("17").expect("numeric-looking opaque ID");
    let phase = |id: &PublicTurnId, phase: TurnPhaseName| {
        received(id, ReceivedKind::TurnPhase(TurnPhase { turn: None, phase }))
    };
    let finished = |id: &PublicTurnId| {
        let mut event = turn_finished();
        event.turn_id = Some(id.clone());
        if let ReceivedKind::TurnFinished(data) = &mut event.event.kind {
            data.turn = None;
        }
        event
    };
    let delta = |id: &PublicTurnId, text: &str| {
        received(
            id,
            ReceivedKind::Delta(DeltaEvent {
                turn: None,
                delta: Delta::Text {
                    index: 0,
                    text: text.to_owned(),
                },
            }),
        )
    };
    fold(
        &phase(&a, TurnPhaseName::Started),
        &mut tree,
        &mut model,
        &mut commands,
    );
    fold(&delta(&a, "first"), &mut tree, &mut model, &mut commands);
    fold(
        &phase(&b, TurnPhaseName::Queued),
        &mut tree,
        &mut model,
        &mut commands,
    );
    assert_eq!(
        model.session().active_turn.as_ref().map(|t| t.id.as_str()),
        Some(a.as_str())
    );
    fold(&finished(&a), &mut tree, &mut model, &mut commands);
    fold(
        &phase(&b, TurnPhaseName::Started),
        &mut tree,
        &mut model,
        &mut commands,
    );
    fold(&delta(&a, "stale"), &mut tree, &mut model, &mut commands);
    fold(&finished(&a), &mut tree, &mut model, &mut commands);
    fold(&delta(&b, "second"), &mut tree, &mut model, &mut commands);
    assert_eq!(
        model.session().active_turn.as_ref().map(|t| t.id.as_str()),
        Some(b.as_str())
    );
    assert_eq!(model.session().active_runtime_turn, None);
    let rows: Vec<_> = tree
        .find::<ui::Transcript>("stream")
        .expect("transcript")
        .items()
        .iter()
        .filter_map(|item| {
            if let ui::Item::Assistant { text, turn } = item {
                Some((text.as_str(), turn.as_ref().map(PublicTurnId::as_str)))
            } else {
                None
            }
        })
        .collect();
    assert_eq!(
        rows,
        [("first", Some(a.as_str())), ("second", Some(b.as_str()))]
    );
}
