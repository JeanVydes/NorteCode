//! Public item-page contract over each real storage backend. Never calls a provider.
use super::*;
use norte_code_wire::{
    HistoryContentPayload, HistoryItemPayload, HistoryWindowCursor as Cursor,
    HistoryWindowOutcome as Outcome, HistoryWindowRequest, HistoryWindowVersion, ImportedFrom,
    TextRole,
};
use std::time::Instant;

mod sealed;

type Graph = Arc<dyn crate::runtime::Store>;

async fn backend(name: &str, root: &Path) -> (Arc<Service>, Graph) {
    backend_with_model(name, root, scripted_model()).await
}

pub(super) async fn backend_with_model(
    name: &str,
    root: &Path,
    model: Arc<dyn Model>,
) -> (Arc<Service>, Graph) {
    let (graph, directory): (Graph, Arc<dyn DirectoryBackend>) = match name {
        "memory" => (
            Arc::new(InMemoryStore::new()),
            Arc::new(norte_code_store_memory::InMemoryDirectory::new()),
        ),
        "jsonl" => (
            Arc::new(
                norte_code_store_jsonl::JsonlStore::open(root.join("graph.jsonl")).expect("JSONL"),
            ),
            Arc::new(
                norte_code_store_jsonl::JsonlDirectory::open(root.join("directory"))
                    .expect("directory"),
            ),
        ),
        "sqlite" => {
            let store = Arc::new(
                SqliteStore::open(root.join("graph.sqlite"))
                    .await
                    .expect("SQLite"),
            );
            (store.clone(), store)
        }
        _ => panic!("unknown fixture backend"),
    };
    let service = Service::with_directory(
        config(),
        catalog(),
        Some(spec("scripted")),
        Arc::new(ScriptedFactory { model }),
        graph.clone(),
        Arc::new(InMemoryBlobStore::new()),
        directory,
        "system",
    )
    .await
    .expect("service");
    (Arc::new(service), graph)
}

fn request(limit: u64, cursor: Option<Cursor>) -> HistoryWindowRequest {
    HistoryWindowRequest {
        pagination: HistoryWindowVersion::ItemsV2,
        cursor,
        limit,
        include_rewound: false,
    }
}

async fn window(
    service: &Service,
    key: &SessionKey,
    limit: u64,
    cursor: Option<Cursor>,
) -> (Vec<HistoryItemPayload>, Option<Cursor>) {
    let reply = service
        .transcript_window(key, request(limit, cursor))
        .await
        .expect("page");
    assert!(
        serde_json::to_vec(&reply).expect("serialized").len()
            <= norte_code_wire::HISTORY_WINDOW_BYTES
    );
    let Outcome::Page { items, next } = reply.outcome else {
        panic!("expected items")
    };
    assert!(items.len() as u64 <= limit);
    (items, next)
}

async fn append(graph: &Graph, service: &Service, key: &SessionKey, message: Message) {
    let (id, _, _) = service.require_record(key).expect("session");
    let state = graph.load(id).await.expect("state");
    let node = crate::runtime::Node::message(message, state.head);
    graph
        .commit(crate::runtime::Commit {
            session_id: id,
            expected_version: Some(state.version),
            head: Some(node.id),
            nodes: vec![node],
            phase: crate::runtime::Phase::Idle,
            turn: state.turn,
            metadata: None,
        })
        .await
        .expect("append");
}

fn content(row: HistoryItemPayload) -> String {
    match row.content {
        HistoryContentPayload::Text(s) => s,
        HistoryContentPayload::Structured(s) => s.content,
    }
}

async fn imported(service: &Service, lines: &[String], per_turn: usize) -> SessionKey {
    let items = lines
        .iter()
        .enumerate()
        .map(|(i, line)| ImportedHistoryItem {
            role: TextRole::User,
            content: line.clone(),
            turn_id: Some(format!("source-{}", i.checked_div(per_turn).unwrap_or(0))),
            timestamp: None,
            origin: None,
        })
        .collect();
    service
        .import_plain_history(
            config().name,
            None,
            items,
            ImportedFrom {
                exporter: None,
                session_id: "fixture".into(),
                exported_at: 0,
            },
            None,
        )
        .await
        .expect("import")
}

#[tokio::test]
async fn v2_history_window_stores_traverse_one_large_imported_turn_without_loss() {
    let expected: Vec<_> = (0..1024)
        .map(|i| format!("{i:04}:{}", "x".repeat(507)))
        .collect();
    for name in ["memory", "jsonl", "sqlite"] {
        let root = std::env::temp_dir().join(format!("norte-window-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).expect("tempdir");
        let (service, graph) = backend(name, &root).await;
        let key = imported(&service, &expected, 1024).await;
        let t = Instant::now();
        let (first, mut next) = window(&service, &key, 16, None).await;
        let first_us = t.elapsed().as_micros();
        assert_eq!(first.len(), 16);
        let mut pages = vec![first];
        let other = service.create_session(None).await.expect("other session");
        assert!(matches!(
            service
                .transcript_window(&other, request(16, next.clone()))
                .await
                .expect("scoped")
                .outcome,
            Outcome::StaleCursor
        ));
        append(
            &graph,
            &service,
            &key,
            Message::assistant("newer than snapshot"),
        )
        .await;
        while let Some(cursor) = next {
            assert!(pages.len() <= expected.len() / 16);
            let (page, continuation) = window(&service, &key, 16, Some(cursor)).await;
            assert_eq!(page.len(), 16);
            pages.push(page);
            next = continuation;
        }
        assert_eq!(pages.len(), 64);
        let elapsed = t.elapsed().as_micros();
        let actual: Vec<_> = pages.into_iter().rev().flatten().map(content).collect();
        assert_eq!(actual, expected);
        println!(
            "backend={name} items=1024 target=16 pages=64 max_items=16 first_us={first_us} walk_including_append_us={elapsed}"
        );
        drop(service);
        drop(graph);
        std::fs::remove_dir_all(root).expect("remove tempdir");
    }
}

#[tokio::test]
async fn v2_history_window_multipart_bytes_and_branch_invalidation() {
    let (service, graph) = backend("memory", Path::new(".")).await;
    let key = imported(
        &service,
        &["first".into(), "second".into(), "third".into()],
        1,
    )
    .await;
    append(
        &graph,
        &service,
        &key,
        Message::new(
            norte::Role::Assistant,
            vec![
                norte::Part::text("part-a"),
                norte::Part::text("part-b"),
                norte::Part::text("part-c"),
            ],
        ),
    )
    .await;
    let (latest, mid) = window(&service, &key, 1, None).await;
    assert_eq!(content(latest.into_iter().next().expect("item")), "part-c");
    let (older, _) = window(&service, &key, 2, mid.clone()).await;
    assert_eq!(
        older.into_iter().map(content).collect::<Vec<_>>(),
        ["part-a", "part-b"]
    );
    let mut archived = request(4, None);
    archived.include_rewound = true;
    assert!(matches!(
        service
            .transcript_window(&key, archived)
            .await
            .expect("archive option")
            .outcome,
        Outcome::ArchivedHistoryUnsupported
    ));
    service
        .rewind_session(&key, "turn_2", false, false, false)
        .await
        .expect("rewind");
    assert!(matches!(
        service
            .transcript_window(&key, request(1, mid))
            .await
            .expect("rewound")
            .outcome,
        Outcome::StaleCursor
    ));
    let (kept, _) = window(&service, &key, 8, None).await;
    assert_eq!(
        kept.into_iter().map(content).collect::<Vec<_>>(),
        ["first", "second"]
    );
    append(
        &graph,
        &service,
        &key,
        Message::assistant("\n".repeat(norte_code_wire::HISTORY_WINDOW_BYTES) + "z"),
    )
    .await;
    assert!(matches!(
        service
            .transcript_window(&key, request(4, None))
            .await
            .expect("oversized")
            .outcome,
        Outcome::ItemTooLarge
    ));
}

#[tokio::test]
async fn v2_history_window_compaction_invalidates_cursor_and_fresh_read_retains_history() {
    let model = Arc::new(
        ScriptedModel::new("test/scripted".parse().expect("fixture")).turn_text("retained summary"),
    );
    let mut config = config();
    config.compaction.keep_recent = 1;
    config.compaction.threshold = 1.0;
    let (service, _store) = persistent_service_with_config(config, model).await;
    let key = imported(
        &service,
        &["first question".into(), "second question".into()],
        1,
    )
    .await;
    let (_, before) = window(&service, &key, 1, None).await;
    assert!(before.is_some());
    let events = drain(
        &service,
        ClientRequestKind::Compact {
            session: key.clone(),
        },
    )
    .await;
    assert!(
        events
            .iter()
            .any(|e| matches!(&e.kind,ServerEventKind::CompactionFinished(done) if done.compacted)),
        "manual compaction must replace the graph: {events:?}"
    );
    assert!(matches!(
        service
            .transcript_window(&key, request(1, before))
            .await
            .expect("stale")
            .outcome,
        Outcome::StaleCursor
    ));
    let (fresh, _) = window(&service, &key, 100, None).await;
    assert!(
        fresh
            .into_iter()
            .map(content)
            .any(|s| s == "first question")
    );
}

#[tokio::test]
async fn v2_history_window_escaped_bytes_bound_pages_and_preserve_rows() {
    let (service, _) = backend("memory", Path::new(".")).await;
    let empty = service.create_session(None).await.expect("empty session");
    let (items, next) = window(&service, &empty, 2, None).await;
    assert!(items.is_empty() && next.is_none());
    let rows: Vec<_> = (0..3)
        .map(|i| format!("{i}{}z", "\n".repeat(70_000)))
        .collect();
    let key = imported(&service, &rows, 3).await;
    let mut cursor = None;
    for (index, expected) in rows.iter().rev().enumerate() {
        let (items, next) = window(&service, &key, 100, cursor).await;
        assert_eq!(items.len(), 1, "byte budget must bind before row budget");
        assert_eq!(
            content(items.into_iter().next().expect("one item")),
            *expected
        );
        assert_eq!(next.is_some(), index + 1 < rows.len());
        cursor = next;
    }
    let malformed: Cursor = serde_json::from_str(r#""not-a-position""#).expect("opaque cursor");
    assert!(matches!(
        service
            .transcript_window(&key, request(1, Some(malformed)))
            .await
            .expect("typed reply")
            .outcome,
        Outcome::StaleCursor
    ));
}
