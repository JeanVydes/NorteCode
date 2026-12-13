//! A retained message names a committed assistant, never a speculative attempt.
use super::*;
use crate::runtime::{ConsultationPoint, Node};
use norte::domain::part::{Part, ReasoningPart, ReasoningVisibility, RefusalPart};

#[derive(Default)]
struct AfterCommit {
    arrived: tokio::sync::Notify,
    resume: tokio::sync::Notify,
}

#[async_trait]
impl TurnInterceptor for AfterCommit {
    fn name(&self) -> &'static str {
        "pause-after-commit"
    }

    async fn intercept(&self, context: &InterceptionContext<'_>) -> norte::Result<Interception> {
        if context.point == ConsultationPoint::EndOfTurn {
            self.arrived.notify_one();
            self.resume.notified().await;
        }
        Ok(Interception::Continue)
    }
}

#[tokio::test]
async fn complete_message_is_visible_before_terminal_and_names_the_immutable_node() {
    let pause = Arc::new(AfterCommit::default());
    let service = Arc::new(
        Arc::into_inner(service())
            .expect("unique service")
            .with_interceptor(pause.clone()),
    );
    let key = service
        .start_session(Some("paused".into()))
        .await
        .expect("session");
    let turn = service
        .observe_text_turn(key.clone(), "hello".into())
        .await
        .expect("admit");
    let (id, closed) = tokio::time::timeout(Duration::from_secs(5), async {
        pause.arrived.notified().await;
        let mut cursor = None;
        loop {
            let (next, fact) = turn.next(cursor).await.expect("read").expect("message");
            if let TurnFact::Opened(id) = fact {
                let (part, fact) = turn.next(Some(next)).await.expect("read").expect("text");
                assert!(matches!(fact, TurnFact::Text {message, index:0,text} if message == id && &*text == "Hello"));
                let (end, close) = turn.next(Some(part)).await.expect("read").expect("close");
                assert!(close == TurnFact::Closed(id));
                break (id, end);
            }
            assert!(!matches!(fact, TurnFact::Text {..} | TurnFact::Finished {..}));
            cursor = Some(next);
        }
    }).await.expect("observable before releasing the runner");
    assert!(service.turn_busy(&key));
    assert!(turn.next(Some(closed)).now_or_never().is_none());
    let node = service.store.node(id).await.expect("durable");
    assert_eq!(node.message.role, Role::Assistant);
    assert_eq!(node.message.text(), "Hello");
    pause.resume.notify_one();
    let facts = read_all(&turn).await;
    assert!(matches!(
        facts.last(),
        Some(TurnFact::Finished {
            committed: true,
            ..
        })
    ));
    assert_eq!(
        facts
            .iter()
            .filter(|f| matches!(f, TurnFact::Opened(_)))
            .count(),
        1
    );
}

#[tokio::test]
async fn stable_checkpoints_are_canonical_and_scoped_to_the_published_prefix() {
    let service = service();
    let reserve = || ObservedTurn(service.turns.windows.reserve().expect("slot"));
    let turn = reserve();
    let foreign = reserve();
    let msg = Node::message(Message::assistant("test"), None);
    turn.0.committed(msg.id, Some(&msg));
    foreign.0.committed(msg.id, Some(&msg));
    let (first, _) = turn.next(None).await.expect("read").expect("open");
    let token = first.checkpoint();
    let restored = turn.parse_checkpoint(&token).expect("valid");
    assert!(first == restored);
    assert!(turn.next(Some(first)).await == turn.next(Some(restored)).await);
    assert!(foreign.parse_checkpoint(&token).is_err());
    for suffix in [
        "",
        "0",
        "01",
        "+1",
        "4",
        "1.0",
        "1 ",
        "18446744073709551616",
    ] {
        let invalid = format!("{}.{suffix}", turn.id().simple());
        assert!(matches!(
            turn.parse_checkpoint(&invalid),
            Err(TurnReadError::InvalidCursor)
        ));
    }
}

#[tokio::test]
async fn speculative_text_is_not_published_and_visible_parts_restart_per_generation() {
    let service = service();
    let turn = ObservedTurn(service.turns.windows.reserve().expect("slot"));
    turn.0.record(ServerEventKind::Delta(DeltaEvent {
        turn: 1,
        delta: Delta::Text {
            index: 0,
            text: "discarded attempt".into(),
        },
    }));
    assert!(turn.next(None).now_or_never().is_none());
    let hidden = Part::Reasoning(ReasoningPart {
        visibility: ReasoningVisibility::Full,
        text: "not public".into(),
        continuity: None,
    });
    let mut cursor = None;
    for answer in ["one", "two"] {
        let node = Node::message(
            Message::new(
                Role::Assistant,
                vec![Part::text(answer), hidden.clone(), Part::text("é")],
            ),
            None,
        );
        let id = node.id;
        turn.0.committed(id, Some(&node));
        for expected in [
            TurnFact::Opened(id),
            TurnFact::Text {
                message: id,
                index: 0,
                text: answer.into(),
            },
            TurnFact::Text {
                message: id,
                index: 1,
                text: "é".into(),
            },
            TurnFact::Closed(id),
        ] {
            let (next, fact) = turn.next(cursor).await.expect("read").expect("part");
            assert!(fact == expected);
            cursor = Some(next);
        }
    }
}

#[tokio::test]
async fn invalid_or_oversize_commit_never_leaves_a_partial_open() {
    let service = service();
    let valid = Node::message(Message::assistant("visible"), None);
    let user = Node::message(Message::user("private"), None);
    let mixed = Node::message(
        Message::new(
            Role::Assistant,
            vec![
                Part::text("prefix"),
                Part::Refusal(RefusalPart {
                    text: "unsupported".into(),
                }),
            ],
        ),
        None,
    );
    let big = Node::message(
        Message::new(
            Role::Assistant,
            vec![Part::text("prefix"), Part::text("a".repeat(MAX_TEXT_BYTES))],
        ),
        None,
    );
    let many = Node::message(
        Message::new(Role::Assistant, vec![Part::text(""); MAX_FACTS - 2]),
        None,
    );
    for (id, node, error) in [
        (valid.id, None, TurnReadError::Indeterminate),
        (user.id, Some(&valid), TurnReadError::Indeterminate),
        (user.id, Some(&user), TurnReadError::Indeterminate),
        (mixed.id, Some(&mixed), TurnReadError::Indeterminate),
        (big.id, Some(&big), TurnReadError::Gap),
        (many.id, Some(&many), TurnReadError::Gap),
    ] {
        let turn = ObservedTurn(service.turns.windows.reserve().expect("slot"));
        turn.0.committed(id, node);
        turn.0.committed(valid.id, Some(&valid));
        assert!(turn.next(None).await == Err(error));
    }
}
