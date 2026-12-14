//! Submitted inputs have one generation. Local turns can still send a refusal
//! back to the model. Both paths use the same profile and real store.
use super::*;
use crate::runtime::{Commit, Node};
use norte::{MediaKind, MediaPart, MediaSource, MimeType, Part, StreamEvent, ToolCallPart};
use norte_testing::files_server::{Answer, Server};

const UNAVAILABLE: &str = "fixture_unavailable";

fn streamed_call() -> Vec<StreamEvent> {
    let call_id = CallId::new();
    vec![
        StreamEvent::ToolCallStart {
            index: 0,
            call_id,
            name: UNAVAILABLE.into(),
        },
        StreamEvent::ToolCallDelta {
            index: 0,
            call_id,
            name: None,
            arguments: "{}".into(),
        },
        StreamEvent::ToolCallDone { index: 0 },
        StreamEvent::Finish(FinishReason::ToolCalls),
    ]
}

fn scripted_output(events: Vec<StreamEvent>) -> Arc<ScriptedModel> {
    let mut turn = vec![StreamEvent::Usage(usage(120, 30, Some(0.125)))];
    turn.extend(events);
    Arc::new(
        ScriptedModel::new(scripted_model().reference().clone())
            .turn(turn)
            .turn_text("second generation"),
    )
}

#[tokio::test]
async fn local_can_continue_after_a_refused_call() {
    let store = Arc::new(SqliteStore::in_memory().await.unwrap());
    let model = scripted_output(streamed_call());
    let service = Arc::new(fixture(&store, &model).await);
    let key = service.start_session(Some("named".into())).await.unwrap();
    timeout(WAIT, send(&service, &key, "same")).await.unwrap();
    let requests = model.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].tools.len(), 0);
    assert!(requests[1].messages.iter().any(|m| m.role == Role::Tool));
    service.shutdown().await.unwrap();
}

#[tokio::test]
async fn submitted_rejects_streamed_and_complete_calls_before_dispatch() {
    let part = Part::ToolCall(ToolCallPart {
        call_id: CallId::new(),
        name: ToolName::new(UNAVAILABLE).unwrap(),
        arguments: serde_json::json!({}),
        continuity: None,
    });
    let finish = StreamEvent::Finish(FinishReason::ToolCalls);
    for events in [
        streamed_call(),
        vec![StreamEvent::Part { index: 0, part }, finish.clone()],
        vec![finish],
    ] {
        timeout(WAIT, rejected_output(scripted_output(events), None))
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn submitted_neither_ingests_output_urls_nor_sends_media_history() {
    let server = Server::start(vec![Answer::status("200 OK")]);
    let part = Part::Media(MediaPart::new(
        MediaKind::Image,
        MediaSource::Url(format!("{}/local-image", server.base)),
        MimeType::new("image/png").unwrap(),
    ));
    let output = scripted_output(vec![
        StreamEvent::Part {
            index: 0,
            part: part.clone(),
        },
        StreamEvent::Finish(FinishReason::Stop),
    ]);
    timeout(WAIT, rejected_output(output, None)).await.unwrap();
    let history = Message::new(Role::User, vec![part]);
    let unused = scripted_output(streamed_call());
    timeout(WAIT, rejected_output(unused, Some(history)))
        .await
        .unwrap();
    assert!(server.recorded().is_empty());
}

async fn rejected_output(model: Arc<ScriptedModel>, history: Option<Message>) {
    let store = Arc::new(SqliteStore::in_memory().await.unwrap());
    let mut service = fixture(&store, &model).await;
    let key = service.start_session(Some("named".into())).await.unwrap();
    let nid = store.sessions().await.unwrap().pop().unwrap().norte;
    let builds = factory::BuildProbe::install(&mut service);
    let service = Arc::new(service);
    let expected = if let Some(message) = history {
        let current = service.store.load(nid).await.unwrap();
        let node = Node::message(message, current.head);
        service
            .store
            .commit(Commit {
                session_id: nid,
                expected_version: Some(current.version),
                head: Some(node.id),
                nodes: vec![node],
                phase: current.phase,
                turn: current.turn,
                metadata: None,
            })
            .await
            .unwrap();
        ErrorCode::InvalidRequest
    } else {
        ErrorCode::Provider
    };
    let (sender, receiver) = oneshot::channel();
    let execution = service
        .submit_text_input(key.clone(), "same".into(), identity(), move |id, reader| {
            assert!(sender.send((id, reader)).is_ok());
        })
        .await
        .unwrap();
    let (retained, reader) = receiver.await.unwrap();
    assert_eq!(retained, execution);
    assert_failed_input(&reader, expected).await;
    assert_eq!(retry(&service, &key).await.unwrap(), execution);
    assert!(matches!(
        receipt(&store, &key).await,
        InputAdmission::Accepted { execution: id, turn } if id == execution && turn.get() == 1
    ));
    assert_eq!(builds.count(), 1);
    let session = service.store.load(nid).await.unwrap();
    assert!(session.is_idle());
    let messages = service.store.history(session.head).await.unwrap();
    assert!(
        messages
            .iter()
            .all(|m| !matches!(m.role, Role::Assistant | Role::Tool))
    );
    assert_eq!(
        service.telemetry.counters().snapshot()["tool_calls"].as_u64(),
        Some(0)
    );
    let requests = model.requests();
    let rows = store.requests(None).await.unwrap();
    assert_eq!(requests.len(), usize::from(expected == ErrorCode::Provider));
    assert_eq!(rows.len(), requests.len());
    if let [row] = rows.as_slice() {
        assert_eq!(requests[0].tools.len(), 0);
        // Usage before rejection must survive. A guard outside telemetry
        // would drop the inner stream and record Cancelled here.
        assert_eq!(row.status, RequestStatus::Error);
        assert_eq!((row.input_tokens, row.output_tokens), (Some(120), Some(30)));
    }
    service.shutdown().await.unwrap();
    drop(service);
    let reopened = Arc::new(fixture(&store, &model).await);
    assert_eq!(retry(&reopened, &key).await.unwrap(), execution);
    assert_eq!(model.request_count(), requests.len());
    reopened.shutdown().await.unwrap();
}

async fn assert_failed_input(reader: &ObservedTurn, expected: ErrorCode) {
    let (mut cursor, first) = reader.next(None).await.unwrap().unwrap();
    assert!(matches!(first, TurnFact::Started(1)));
    loop {
        let (next, fact) = reader.next(Some(cursor)).await.unwrap().unwrap();
        cursor = next;
        match fact {
            TurnFact::Phase(_) => {}
            TurnFact::Finished {
                phase: norte_code_wire::Phase::Idle,
                error: Some(code),
                committed: false,
                cancelled: false,
                ..
            } => {
                assert_eq!(code, expected);
                assert!(reader.next(Some(cursor)).await.unwrap().is_none());
                return;
            }
            _ => panic!("expected one failure and no committed output"),
        }
    }
}
