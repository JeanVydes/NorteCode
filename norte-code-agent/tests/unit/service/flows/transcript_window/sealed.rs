//! Exercise the public projection with genuine compaction, restart, and old-style data.
use super::*;
use crate::runtime::session::compaction::{SeedAnchor, Segment};

mod failure;

fn model() -> Arc<dyn Model> {
    Arc::new(
        ScriptedModel::new("test/scripted".parse().expect("fixture"))
            .turn_text("private first summary")
            .turn_text("private second summary"),
    )
}

async fn compact(service: &Arc<Service>, key: &SessionKey) {
    let events = drain(
        service,
        ClientRequestKind::Compact {
            session: key.clone(),
        },
    )
    .await;
    assert!(
        events.iter().any(
            |event| matches!(&event.kind, ServerEventKind::CompactionFinished(c) if c.compacted)
        ),
        "{events:?}"
    );
}

type Visible = (String, Option<String>, String);

async fn public_items(service: &Service, key: &SessionKey) -> Vec<Visible> {
    let mut all = Vec::new();
    let mut cursor = None;
    for _ in 0..32 {
        let (items, next) = window(service, key, 1, cursor).await;
        all.extend(items.into_iter().map(|row| {
            (
                row.id.clone().expect("node identity"),
                row.turn_id.clone(),
                content(row),
            )
        }));
        if next.is_none() {
            all.reverse();
            return all;
        }
        cursor = next;
    }
    panic!("cursor never reached its end");
}

#[tokio::test]
async fn sealed_transcript_original_nodes_survive_two_manual_compactions_in_every_store() {
    for name in ["memory", "jsonl", "sqlite"] {
        let tmp = std::env::temp_dir().join(format!("norte-sealed-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&tmp).expect("fixture");
        let (service, graph) = backend_with_model(name, &tmp, model()).await;
        let key = imported(
            &service,
            &["repeat".into(), "repeat".into(), "first".into()],
            1,
        )
        .await;
        let mut expected = public_items(&service, &key).await;
        assert_eq!(expected.len(), 3);
        assert_ne!(expected[0].0, expected[1].0, "same content, different IDs");
        for text in ["middle", "end"] {
            compact(&service, &key).await;
            assert_eq!(public_items(&service, &key).await, expected);
            append(&graph, &service, &key, Message::user(text)).await;
            let last = window(&service, &key, 1, None)
                .await
                .0
                .pop()
                .expect("latest");
            assert!(
                last.turn_id.is_none(),
                "out-of-turn insertion is not reassigned"
            );
            expected.push((last.id.expect("identity"), None, text.into()));
        }
        assert_eq!(public_items(&service, &key).await, expected);
        let (events, gap) = service
            .retained_replay(1, &key)
            .await
            .expect("canonical replay");
        assert!(!gap);
        let texts: Vec<_> = events
            .into_iter()
            .filter_map(|e| match e.kind {
                ServerEventKind::MessageReplayed(m) => Some(m.text),
                _ => None,
            })
            .collect();
        assert_eq!(
            texts,
            expected.iter().map(|row| row.2.clone()).collect::<Vec<_>>()
        );
        service.shutdown().await.expect("stop");
        drop((service, graph));
        if name != "memory" {
            let (reopened, _) = backend(name, &tmp).await;
            assert_eq!(public_items(&reopened, &key).await, expected);
        }
        std::fs::remove_dir_all(tmp).expect("remove temporary fixture");
    }
}

async fn old_style(service: &Service, key: &SessionKey) {
    let (old, spec, _) = service.require_record(key).expect("bound");
    let engine = service
        .engine(&spec.expect("fixture model"), Some(key))
        .expect("engine");
    let fresh = engine.create().await.expect("unsealed graph");
    engine
        .append_history(fresh.id, vec![Message::user("old private seed")])
        .await
        .expect("legacy seed");
    service
        .sessions
        .replace_conversation(key, old, fresh.id, |r| {
            r.durable.compacted_from = Some(old);
            r.durable.compaction_baseline = 1;
        })
        .expect("old-style binding");
    service.persist(key).await.expect("save fixture only");
}

#[tokio::test]
async fn sealed_transcript_incomplete_replay_is_informational_during_a_real_turn() {
    let (service, graph) = backend_with_model("memory", Path::new("."), model()).await;
    let key = imported(&service, &["untraceable".into()], 1).await;
    old_style(&service, &key).await;
    append(&graph, &service, &key, Message::user("verified tail")).await;
    let mut request = send_message(Some(key), "new actual user request");
    if let ClientRequestKind::SendMessage { replay, .. } = &mut request {
        *replay = true;
    }
    let stream = drain(&service, request).await;
    let gap=stream.iter().position(|event|matches!(&event.kind,ServerEventKind::HistoryPage(page) if page.earlier_history_unavailable)).expect("nonterminal frontier");
    let end = stream
        .iter()
        .position(
            |event| matches!(&event.kind,ServerEventKind::TurnFinished(turn) if turn.committed),
        )
        .expect("real terminal");
    assert!(gap < end);
    assert!(
        !stream
            .iter()
            .any(|e| matches!(&e.kind, ServerEventKind::Error(_))),
        "{stream:?}"
    );
}

#[tokio::test]
async fn sealed_transcript_legacy_tail_and_mixed_chain_have_an_explicit_frontier_without_migration()
{
    let root = std::env::temp_dir().join(format!("norte-old-seal-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).expect("fixture");
    let (first, _) = backend("sqlite", &root).await;
    let key = imported(&first, &["unknown prefix".into()], 1).await;
    old_style(&first, &key).await;
    first.shutdown().await.expect("stop");
    drop(first);
    let (service, graph) = backend_with_model("sqlite", &root, model()).await;
    assert!(matches!(
        service
            .transcript_window(&key, request(1, None))
            .await
            .expect("blank tail")
            .outcome,
        Outcome::EarlierHistoryUnavailable
    ));
    for tag in ["known A", "known B", "known C", "known D"] {
        append(&graph, &service, &key, Message::user(tag)).await;
    }
    let graph_id = service.require_record(&key).expect("current").0;
    let head = graph.load(graph_id).await.expect("durable").head;
    service
        .sessions
        .require_mut(&key, |r| {
            r.durable
                .turn_boundaries
                .push(crate::service::session_record::TurnBoundary {
                    public_id: None,
                    turn: 2,
                    session: graph_id,
                    head,
                });
        })
        .expect("one indivisible group");
    service.persist(&key).await.expect("save fixture");
    let before =
        serde_json::to_value(service.directory.sessions().await.expect("rows")).expect("serialize");
    for pass in [0, 1] {
        let (items, next) = window(&service, &key, 16, None).await;
        assert_eq!(
            items.into_iter().map(content).collect::<Vec<_>>(),
            ["known A", "known B", "known C", "known D"]
        );
        assert!(matches!(
            service
                .transcript_window(&key, request(16, Some(next.expect("explicit frontier"))))
                .await
                .expect("marker")
                .outcome,
            Outcome::EarlierHistoryUnavailable
        ));
        let (whole, _, frontier) = service
            .transcript_page_candidates(&key, None, 1)
            .await
            .expect("whole last turn");
        assert!(frontier);
        assert_eq!(whole.len(), 4);
        if pass == 0 {
            assert_eq!(
                before,
                serde_json::to_value(service.directory.sessions().await.expect("rows after read"))
                    .expect("serialize"),
                "reading a legacy session must not migrate it"
            );
            compact(&service, &key).await;
        }
    }
    service.shutdown().await.expect("stop");
    drop((service, graph));
    std::fs::remove_dir_all(root).expect("remove temporary fixture");
}
