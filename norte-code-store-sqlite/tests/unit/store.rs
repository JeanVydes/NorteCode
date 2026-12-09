use super::*;
use norte::{CallId, Message};
use norte_code_wire::{Phase as NortePhase, SessionTitleSource};
use sea_orm::ConnectionTrait as _;

#[tokio::test]
async fn costs_round_trip_and_replace_by_request_index() {
    use norte_code_core::costs::CostRecord;

    let store = SqliteStore::in_memory().await.expect("open");
    let record = CostRecord {
        session: "session".to_owned(),
        turn: 2,
        index: 7,
        model: "provider/model".to_owned(),
        input_tokens: Some(100),
        output_tokens: Some(20),
        reasoning_tokens: Some(5),
        cache_read_tokens: None,
        cache_write_tokens: None,
        cost_usd: Some(0.0125),
        recorded_at: Utc::now(),
    };
    store.record_cost(&record).await.expect("record");
    let mut replacement = record.clone();
    replacement.cost_usd = None;
    replacement.output_tokens = Some(25);
    store.record_cost(&replacement).await.expect("replace");
    let costs = store.costs(Some("session")).await.expect("costs");
    assert_eq!(costs.len(), 1);
    assert_eq!(costs[0].output_tokens, Some(25));
    assert!(costs[0].cost_usd.is_none());
    assert!(
        store.costs(Some("other")).await.expect("costs").is_empty(),
        "another session reports no cost"
    );
}

#[tokio::test]
async fn request_rows_keep_the_sandbox_flags() {
    let store = SqliteStore::in_memory().await.expect("open");
    let record = RequestRecord {
        id: "request".to_owned(),
        session: "session".to_owned(),
        norte_session: SessionId::new().to_string(),
        turn: 1,
        provider: "provider".to_owned(),
        model: "model".to_owned(),
        endpoint: Some("https://example.invalid/v1".to_owned()),
        started_at: Utc::now(),
        duration_ms: 10,
        first_token_ms: Some(1),
        first_text_ms: Some(3),
        last_token_ms: Some(9),
        http_status: Some(200),
        retry_count: Some(1),
        stream_chunk_count: Some(4),
        max_inter_chunk_gap_ms: Some(7),
        resolved_model: Some("model-revision".to_owned()),
        input_tokens: Some(10),
        output_tokens: Some(2),
        reasoning_tokens: None,
        cache_read_tokens: None,
        cache_write_tokens: None,
        estimated_input_tokens: None,
        cache_hit: false,
        tool_calls: vec!["command".to_owned()],
        reasoning: None,
        sandbox: true,
        sandbox_network: true,
        params: serde_json::Value::Null,
        extensions: serde_json::Value::Null,
        metadata: serde_json::Value::Null,
        cost_usd: None,
        finish_reason: None,
        status: RequestStatus::Ok,
        error: None,
        error_kind: None,
        retry_after_ms: None,
    };
    store.record_request(&record).await.expect("record");
    let rows = store.requests(Some("session")).await.expect("requests");
    assert_eq!(rows.len(), 1);
    assert!(rows[0].sandbox);
    assert!(rows[0].sandbox_network);
    assert_eq!(rows[0].tool_calls, ["command"]);
    assert_eq!(rows[0].first_token_ms, Some(1));
    assert_eq!(rows[0].first_text_ms, Some(3));
    assert_eq!(rows[0].http_status, Some(200));
    assert_eq!(rows[0].retry_count, Some(1));
    assert_eq!(rows[0].stream_chunk_count, Some(4));
    assert_eq!(rows[0].max_inter_chunk_gap_ms, Some(7));
    assert_eq!(rows[0].resolved_model.as_deref(), Some("model-revision"));
}

#[tokio::test]
async fn interrupted_streaming_sessions_become_idle() {
    let store = SqliteStore::in_memory().await.expect("open");
    store
        .save_session(&StoredSession {
            key: "session".to_owned(),
            norte: SessionId::new(),
            title: None,
            title_source: SessionTitleSource::User,
            provider: "provider".to_owned(),
            model: "model".to_owned(),
            created_at: Utc::now(),
            phase: NortePhase::Running,
            stats: Some(norte_code_core::session_stats::StoredStats::default()),
            denied_tools: Vec::new(),
            allowed_tools: Vec::new(),
            compacted_from: None,
            workdir: None,
        })
        .await
        .expect("save");
    assert_eq!(store.repair_interrupted().await.expect("repair"), 1);
    let sessions = store.sessions().await.expect("sessions");
    assert_eq!(sessions[0].phase, NortePhase::Idle);
    assert_eq!(store.repair_interrupted().await.expect("repair"), 0);
}

#[tokio::test]
async fn history_walks_the_chain_in_order_and_refuses_a_broken_one() {
    let store = SqliteStore::in_memory().await.expect("open");
    let session_id = SessionId::new();
    store
        .commit(Commit {
            session_id,
            expected_version: None,
            nodes: Vec::new(),
            head: None,
            phase: NortePhase::Idle,
            turn: 0,
            metadata: None,
        })
        .await
        .expect("create");
    let mut head = None;
    let mut version = 1;
    for word in ["one", "two", "three"] {
        let node = Node::message(Message::user(word), head);
        let committed = store
            .commit(Commit {
                session_id,
                expected_version: Some(version),
                nodes: vec![node.clone()],
                head: Some(node.id),
                phase: NortePhase::Idle,
                turn: 0,
                metadata: None,
            })
            .await
            .expect("append");
        head = committed.head;
        version = committed.version;
    }
    let history = store.history(head).await.expect("history");
    let words: Vec<String> = history.iter().map(norte::Message::text).collect();
    assert_eq!(words, ["one", "two", "three"], "oldest first");
    assert_eq!(store.history(None).await.expect("empty"), Vec::new());

    // A node whose parent is not stored is a broken chain, not a root. The
    // commit refuses it, so it is written behind its back: the row is what an
    // older build could have left.
    let orphan = Node::message(Message::user("orphan"), Some(NodeId::new()));
    store
        .execute(
            "INSERT INTO nodes (id, parent, data) VALUES (?1, ?2, ?3)",
            vec![
                orphan.id.to_string().into(),
                orphan.parent.map(|parent| parent.to_string()).into(),
                serde_json::to_string(&orphan).expect("node").into(),
            ],
        )
        .await
        .expect("insert the orphan");
    let error = store
        .history(Some(orphan.id))
        .await
        .expect_err("a missing parent is an error");
    assert!(matches!(error, StoreError::NodeNotFound(_)), "{error:?}");
}

#[tokio::test]
async fn a_cycle_in_a_stored_graph_is_reported_as_one() {
    let store = SqliteStore::in_memory().await.expect("open");
    let session_id = SessionId::new();
    store
        .commit(Commit {
            session_id,
            expected_version: None,
            nodes: Vec::new(),
            head: None,
            phase: NortePhase::Idle,
            turn: 0,
            metadata: None,
        })
        .await
        .expect("create");
    let root = Node::message(Message::user("root"), None);
    let child = Node::message(Message::user("child"), Some(root.id));
    store
        .commit(Commit {
            session_id,
            expected_version: Some(1),
            head: Some(child.id),
            nodes: vec![root.clone(), child.clone()],
            phase: NortePhase::Idle,
            turn: 0,
            metadata: None,
        })
        .await
        .expect("append");
    // A cycle written behind the commit's back: the root now points at its own
    // child. The walk ends on the path check, and the error says cycle, not a
    // missing node: both rows exist.
    store
        .execute(
            "UPDATE nodes SET parent = ?1 WHERE id = ?2",
            vec![child.id.to_string().into(), root.id.to_string().into()],
        )
        .await
        .expect("rewrite the parent");
    let error = store
        .history(Some(child.id))
        .await
        .expect_err("a cycle is an error");
    assert!(
        matches!(error, StoreError::InvalidInput(_)),
        "a cycle is not a missing node: {error:?}"
    );
    assert!(error.to_string().contains("cycle"), "{error}");
}

#[tokio::test]
async fn the_effect_journal_tracks_intents_until_they_finish() {
    let store = SqliteStore::in_memory().await.expect("open");
    let session = SessionId::new();
    let call = CallId::new();
    store
        .effect_started(session, call, "write", "epoch-one")
        .await
        .expect("effect");
    let pending = store.unfinished_effects().await.expect("pending");
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].session, session);
    assert_eq!(pending[0].call_id, call);
    assert_eq!(pending[0].tool, "write");

    store
        .effect_finished(session, call, false)
        .await
        .expect("finished");
    assert!(
        store
            .unfinished_effects()
            .await
            .expect("pending")
            .is_empty(),
        "a finished effect is no longer pending"
    );
}

#[tokio::test]
async fn a_message_with_an_image_is_stored_and_comes_back() {
    // The node's message is written to a JSON column, so a media part has to
    // survive `serde_json`. It did not: an internally tagged `MediaSource`
    // cannot serialize a `Blob`, so the commit failed with "cannot serialize
    // tagged newtype variant" and the message that carried a pasted image was
    // never stored. This is the store that does the encoding, so this is
    // where the failure was visible.
    use norte::{MediaKind, MediaPart, MediaSource, MimeType};

    let store = SqliteStore::in_memory().await.expect("open");
    let session_id = SessionId::new();
    store
        .commit(Commit {
            session_id,
            expected_version: None,
            nodes: Vec::new(),
            head: None,
            phase: NortePhase::Idle,
            turn: 0,
            metadata: None,
        })
        .await
        .expect("create");

    let mime = MimeType::new("image/png").expect("mime");
    let blob = store.put(b"\x89PNG\r\n\x1a\n").await.expect("blob");
    let message = Message::new(
        norte::Role::User,
        vec![
            norte::Part::text("what is this?"),
            norte::Part::Media(MediaPart::new(
                MediaKind::Image,
                MediaSource::Blob(blob),
                mime,
            )),
        ],
    );
    let node = Node::message(message.clone(), None);
    store
        .commit(Commit {
            session_id,
            expected_version: Some(1),
            nodes: vec![node.clone()],
            head: Some(node.id),
            phase: NortePhase::Idle,
            turn: 1,
            metadata: None,
        })
        .await
        .expect("a node carrying an image is committed");

    let read_back = store.node(node.id).await.expect("node");
    assert_eq!(read_back.message, message, "the media part came back whole");
}

#[tokio::test]
async fn oversized_nodes_are_not_deserialized() {
    let store = SqliteStore::in_memory().await.expect("open");
    let session_id = SessionId::new();
    store
        .commit(Commit {
            session_id,
            expected_version: None,
            nodes: Vec::new(),
            head: None,
            phase: NortePhase::Idle,
            turn: 0,
            metadata: None,
        })
        .await
        .expect("create session");
    let node = Node::message(Message::user("x".repeat(1_100_000)), None);
    store
        .commit(Commit {
            session_id,
            expected_version: Some(1),
            nodes: vec![node.clone()],
            head: Some(node.id),
            phase: NortePhase::Idle,
            turn: 1,
            metadata: None,
        })
        .await
        .expect_err("the commit of an oversized node is refused");

    assert!(
        store.node(node.id).await.is_err(),
        "the oversized node never reached the store"
    );
}

#[tokio::test]
async fn reopens_the_same_database() {
    let directory = std::env::temp_dir().join(format!(
        "norte-code-sqlite-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir_all(&directory).expect("directory");
    let path = directory.join("sessions.db");

    let session_id = SessionId::new();
    {
        let store = SqliteStore::open(&path).await.expect("open");
        store
            .commit(Commit {
                session_id,
                expected_version: None,
                nodes: Vec::new(),
                head: None,
                phase: NortePhase::Idle,
                turn: 0,
                metadata: None,
            })
            .await
            .expect("create");
        let node = Node::message(Message::user("persisted"), None);
        store
            .commit(Commit {
                session_id,
                expected_version: Some(1),
                nodes: vec![node.clone()],
                head: Some(node.id),
                phase: NortePhase::Idle,
                turn: 1,
                metadata: None,
            })
            .await
            .expect("append");
    }

    let store = SqliteStore::open(&path).await.expect("reopen");
    let session = store.load(session_id).await.expect("load");
    assert_eq!(session.version, 2);
    let history = store.history(session.head).await.expect("history");
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].text(), "persisted");

    let _ = std::fs::remove_dir_all(directory);
}

#[tokio::test]
async fn the_directory_round_trips_sessions() {
    let store = SqliteStore::in_memory().await.expect("open");
    let session = StoredSession {
        key: "abc".to_owned(),
        norte: SessionId::new(),
        title: Some("first".to_owned()),
        title_source: SessionTitleSource::User,
        provider: "openai".to_owned(),
        model: "gpt".to_owned(),
        created_at: Utc::now(),
        phase: NortePhase::Idle,
        stats: Some(norte_code_core::session_stats::StoredStats {
            cost: 0.5,
            ..Default::default()
        }),
        denied_tools: vec!["command".to_owned()],
        allowed_tools: vec!["write".to_owned()],
        compacted_from: None,
        workdir: Some("/home/someone/src/thing".to_owned()),
    };
    store.save_session(&session).await.expect("save");
    assert_eq!(store.sessions().await.expect("list"), vec![session.clone()]);

    // A corrupt scalar in the stats column is not an empty snapshot, and
    // reading it must leave the durable session untouched.
    store
        .db
        .execute_unprepared(
            r#"UPDATE logical_sessions SET stats = '{"requests":"bad"}' WHERE key = 'abc'"#,
        )
        .await
        .expect("seed corruption");
    assert!(store.sessions().await.is_err());
    assert_eq!(
        store
            .query_text("SELECT stats FROM logical_sessions WHERE key = 'abc'")
            .await
            .first()
            .and_then(|row| row.first())
            .map(String::as_str),
        Some(r#"{"requests":"bad"}"#)
    );
    store
        .save_session(&session)
        .await
        .expect("restore valid snapshot");
    store.delete_session("abc").await.expect("delete");
    assert!(
        store.sessions().await.expect("list").is_empty(),
        "nothing is left after the delete"
    );
}

/// Counts the rows the database holds for one session: everything a delete
/// has to reach. `heads` are the node ids the session's tree is made of,
/// which is how nodes are found: they carry no session of their own.
async fn rows_for(
    store: &SqliteStore,
    key: &str,
    norte: SessionId,
    heads: &[NodeId],
) -> Vec<(&'static str, i64)> {
    async fn count(store: &SqliteStore, sql: &str, value: &str) -> i64 {
        let query = sql.replace("?1", &format!("'{value}'"));
        store
            .query_text(&query)
            .await
            .first()
            .and_then(|row| row.first())
            .and_then(|value| value.parse().ok())
            .unwrap_or_default()
    }
    let norte = norte.to_string();
    let mut nodes = 0_i64;
    for head in heads {
        nodes = nodes.saturating_add(
            count(
                store,
                "SELECT count(*) FROM nodes WHERE id = ?1",
                &head.to_string(),
            )
            .await,
        );
    }
    vec![
        (
            "sessions",
            count(store, "SELECT count(*) FROM sessions WHERE id = ?1", &norte).await,
        ),
        ("nodes", nodes),
        (
            "costs",
            count(store, "SELECT count(*) FROM costs WHERE session = ?1", key).await,
        ),
        (
            "requests",
            count(
                store,
                "SELECT count(*) FROM requests WHERE session = ?1",
                key,
            )
            .await,
        ),
        (
            "effects",
            count(
                store,
                "SELECT count(*) FROM effects WHERE session = ?1",
                &norte,
            )
            .await,
        ),
    ]
}

/// Seeds a session's logical row and a two-node conversation under it,
/// returning the node ids: the chain a delete walks back from the head.
async fn seed_conversation(store: &SqliteStore, key: &str, norte: SessionId) -> Vec<NodeId> {
    store
        .save_session(&StoredSession {
            key: key.to_owned(),
            norte,
            title: Some(key.to_owned()),
            title_source: SessionTitleSource::User,
            provider: "openai".to_owned(),
            model: "gpt".to_owned(),
            created_at: Utc::now(),
            phase: NortePhase::Idle,
            stats: Some(norte_code_core::session_stats::StoredStats::default()),
            denied_tools: Vec::new(),
            allowed_tools: Vec::new(),
            compacted_from: None,
            workdir: None,
        })
        .await
        .expect("save");

    store
        .commit(Commit {
            session_id: norte,
            expected_version: None,
            nodes: Vec::new(),
            head: None,
            phase: NortePhase::Idle,
            turn: 0,
            metadata: None,
        })
        .await
        .expect("create");
    let first = Node::message(Message::user("hello"), None);
    store
        .commit(Commit {
            session_id: norte,
            expected_version: Some(1),
            nodes: vec![first.clone()],
            head: Some(first.id),
            phase: NortePhase::Idle,
            turn: 1,
            metadata: None,
        })
        .await
        .expect("append");
    let second = Node::message(Message::assistant("hi"), Some(first.id));
    store
        .commit(Commit {
            session_id: norte,
            expected_version: Some(2),
            nodes: vec![second.clone()],
            head: Some(second.id),
            phase: NortePhase::Idle,
            turn: 2,
            metadata: None,
        })
        .await
        .expect("append");
    vec![first.id, second.id]
}

/// Seeds one row in each table that outlives a session: the ledger, the
/// telemetry row, the effect and the question. Some keyed by the logical
/// key and some by the session id, which is the point.
async fn seed_rows(store: &SqliteStore, key: &str, norte: SessionId) {
    use norte_code_core::costs::CostRecord;

    store
        .record_cost(&CostRecord {
            session: key.to_owned(),
            turn: 1,
            index: 0,
            model: "openai/gpt".to_owned(),
            input_tokens: Some(1),
            output_tokens: Some(1),
            reasoning_tokens: None,
            cache_read_tokens: None,
            cache_write_tokens: None,
            cost_usd: Some(0.01),
            recorded_at: Utc::now(),
        })
        .await
        .expect("cost");
    store
        .record_request(&RequestRecord {
            id: format!("request-{key}"),
            session: key.to_owned(),
            norte_session: norte.to_string(),
            turn: 1,
            provider: "provider".to_owned(),
            model: "model".to_owned(),
            endpoint: None,
            started_at: Utc::now(),
            duration_ms: 10,
            first_token_ms: Some(1),
            first_text_ms: None,
            last_token_ms: Some(9),
            http_status: None,
            retry_count: None,
            stream_chunk_count: None,
            max_inter_chunk_gap_ms: None,
            resolved_model: None,
            input_tokens: Some(10),
            output_tokens: Some(2),
            reasoning_tokens: None,
            cache_read_tokens: None,
            cache_write_tokens: None,
            estimated_input_tokens: None,
            cache_hit: false,
            tool_calls: Vec::new(),
            reasoning: None,
            sandbox: false,
            sandbox_network: false,
            params: serde_json::Value::Null,
            extensions: serde_json::Value::Null,
            metadata: serde_json::Value::Null,
            cost_usd: None,
            finish_reason: None,
            status: RequestStatus::Ok,
            error: None,
            error_kind: None,
            retry_after_ms: None,
        })
        .await
        .expect("request");
    store
        .effect_started(norte, CallId::new(), "write", "epoch")
        .await
        .expect("effect");
}

#[tokio::test]
async fn deleting_a_session_takes_every_row_it_left_behind() {
    // A delete that cleared only `logical_sessions` left the Norte session,
    // its node tree and its cost, telemetry, and effect rows
    // behind: a session that vanished from the list but kept growing the
    // database. The key names the logical row, the id names the rest, and
    // both spellings live in the `session` column of different tables, so
    // this seeds a row for each and checks that all of them are gone.
    let store = SqliteStore::in_memory().await.expect("open");
    let norte = SessionId::new();
    let nodes = seed_conversation(&store, "doomed", norte).await;
    seed_rows(&store, "doomed", norte).await;
    let before = rows_for(&store, "doomed", norte, &nodes).await;
    assert!(
        before.iter().all(|(_, count)| *count > 0),
        "every table was seeded: {before:?}"
    );

    // A second session, so the delete can be shown to be scoped: a delete
    // that emptied the tables outright would pass the checks above too.
    let keeper = SessionId::new();
    let keeper_nodes = seed_conversation(&store, "keeper", keeper).await;
    seed_rows(&store, "keeper", keeper).await;
    let before_keeper = rows_for(&store, "keeper", keeper, &keeper_nodes).await;

    store.delete_session("doomed").await.expect("delete");

    let gone = store.sessions().await.expect("list");
    assert!(
        gone.iter().all(|session| session.key != "doomed"),
        "the deleted session is not in the list"
    );
    let after = rows_for(&store, "doomed", norte, &nodes).await;
    assert!(
        after.iter().all(|(_, count)| *count == 0),
        "no table kept a row for it: {after:?}"
    );
    assert_eq!(
        rows_for(&store, "keeper", keeper, &keeper_nodes).await,
        before_keeper,
        "the other session is untouched"
    );
}

#[tokio::test]
async fn clear_data_removes_sessions_metrics_and_blobs() {
    let store = SqliteStore::in_memory().await.expect("open");
    let norte = SessionId::new();
    seed_conversation(&store, "first", norte).await;
    seed_rows(&store, "first", norte).await;
    let blob = store.put(b"attachment bytes").await.expect("store blob");

    store.clear_data().await.expect("clear all data");

    assert_eq!(store.sessions().await.expect("sessions").len(), 0);
    assert_eq!(store.costs(None).await.expect("costs").len(), 0);
    assert_eq!(store.requests(None).await.expect("requests").len(), 0);
    assert!(!store.contains(blob).await.expect("blob lookup"));
}

#[tokio::test]
async fn a_session_stored_before_the_directory_field_still_loads() {
    // The field is in the blob and not in a column, which is what makes it
    // optional: a row written before it existed decodes to `None` and the
    // session opens wherever the command was typed, which is what `resume`
    // did before there was anything to remember.
    let store = SqliteStore::in_memory().await.expect("open");
    let older = StoredSession {
        key: "older".to_owned(),
        norte: SessionId::new(),
        title: None,
        title_source: SessionTitleSource::User,
        provider: "openai".to_owned(),
        model: "gpt".to_owned(),
        created_at: Utc::now(),
        phase: NortePhase::Idle,
        stats: Some(norte_code_core::session_stats::StoredStats::default()),
        denied_tools: Vec::new(),
        allowed_tools: Vec::new(),
        compacted_from: None,
        workdir: None,
    };
    store.save_session(&older).await.expect("save");
    let loaded = store.sessions().await.expect("list");
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].workdir, None, "no directory was ever recorded");
    assert_eq!(loaded[0].key, "older");
}

#[tokio::test]
async fn a_session_stored_in_a_legacy_grant_envelope_still_loads() {
    let store = SqliteStore::in_memory().await.expect("open");
    let id = SessionId::new();
    let raw = format!(
        r#"{{"session":{{"id":"{id}","phase":"idle","version":1,"turn":0,"created_at":"2026-10-30T00:00:00Z","updated_at":"2026-10-30T00:00:00Z"}},"grants":[]}}"#
    );
    store
        .execute(
            "INSERT INTO sessions (id, version, data) VALUES (?1, 1, ?2)",
            vec![id.to_string().into(), raw.into()],
        )
        .await
        .expect("insert");
    let session = store.load(id).await.expect("load");
    assert_eq!(session.id, id);
    assert_eq!(session.version, 1);
}

#[tokio::test]
async fn deleting_one_session_collects_its_exclusive_and_rewound_blobs() {
    use norte::domain::part::Part;
    use norte::{MediaKind, MediaPart, MediaSource, MimeType};

    let store = SqliteStore::in_memory().await.expect("open");
    let removed = SessionId::new();
    let kept = SessionId::new();
    let old = seed_conversation(&store, "removed", removed).await;
    let live = seed_conversation(&store, "kept", kept).await;

    let shared = store.put(b"shared").await.expect("store shared bytes");
    let exclusive = store
        .put(b"exclusive")
        .await
        .expect("store exclusive bytes");
    let staged = store.put(b"staged").await.expect("store staged bytes");
    for (session, parent, blobs) in [
        (removed, old.last().copied(), vec![shared, exclusive]),
        (kept, live.last().copied(), vec![shared]),
    ] {
        let message = Message::new(
            norte::Role::User,
            blobs
                .into_iter()
                .map(|blob| {
                    Part::Media(MediaPart::new(
                        MediaKind::Image,
                        MediaSource::Blob(blob),
                        MimeType::new("image/png").expect("mime"),
                    ))
                })
                .collect(),
        );
        let node = Node::message(message, parent);
        store
            .commit(Commit {
                session_id: session,
                expected_version: Some(3),
                head: Some(node.id),
                nodes: vec![node],
                phase: NortePhase::Idle,
                turn: 3,
                metadata: None,
            })
            .await
            .expect("append media");
    }
    let rewound = Node::message(Message::user("rewound"), old.first().copied());
    store
        .commit(Commit {
            session_id: removed,
            expected_version: Some(4),
            head: Some(rewound.id),
            nodes: vec![rewound],
            phase: NortePhase::Idle,
            turn: 2,
            metadata: None,
        })
        .await
        .expect("rewind");
    store
        .execute(
            "INSERT INTO raep_global_artifacts (blob_id, owner) VALUES (?1, 'owner-one')",
            vec![staged.to_string().into()],
        )
        .await
        .expect("keep staged blob referenced by a global artifact");

    store
        .delete_session("removed")
        .await
        .expect("delete first session");
    assert!(!store.contains(exclusive).await.expect("exclusive blob"));
    assert!(
        store.contains(staged).await.expect("staged blob"),
        "a global artifact still references it"
    );
    assert!(store.contains(shared).await.expect("shared blob"));
    store
        .delete_session("kept")
        .await
        .expect("delete second session");
    assert!(!store.contains(shared).await.expect("unreferenced blob"));
}

/// One stored request, with only what a query test reads set.
fn request(id: &str, provider: &str, duration_ms: u64, status: RequestStatus) -> RequestRecord {
    RequestRecord {
        id: id.to_owned(),
        session: "session".to_owned(),
        norte_session: SessionId::new().to_string(),
        turn: duration_ms,
        provider: provider.to_owned(),
        model: "model".to_owned(),
        endpoint: None,
        started_at: Utc::now(),
        duration_ms,
        first_token_ms: None,
        first_text_ms: None,
        last_token_ms: None,
        http_status: None,
        retry_count: None,
        stream_chunk_count: None,
        max_inter_chunk_gap_ms: None,
        resolved_model: None,
        input_tokens: None,
        output_tokens: None,
        reasoning_tokens: None,
        cache_read_tokens: None,
        cache_write_tokens: None,
        estimated_input_tokens: None,
        cache_hit: false,
        tool_calls: Vec::new(),
        reasoning: None,
        sandbox: false,
        sandbox_network: false,
        params: serde_json::Value::Null,
        extensions: serde_json::Value::Null,
        metadata: serde_json::Value::Null,
        cost_usd: None,
        finish_reason: None,
        status,
        error: None,
        error_kind: None,
        retry_after_ms: None,
    }
}

fn query(
    filters: &[(&str, &str)],
    order: &[&str],
    limit: Option<u64>,
    offset: Option<u64>,
) -> norte_code_wire::request_query::RequestQuery {
    use norte_code_wire::request_query::{Filter, Match, Order, RequestQuery};
    RequestQuery {
        filters: filters
            .iter()
            .map(|(column, value)| Filter {
                column: column.parse().expect("column"),
                match_: Match::parse(value),
            })
            .collect(),
        order: order
            .iter()
            .map(|word| Order::parse(word).expect("column"))
            .collect(),
        limit,
        offset,
    }
}

#[tokio::test]
async fn a_query_filters_orders_and_pages_the_ledger() {
    let store = SqliteStore::in_memory().await.expect("open");
    for (id, provider, duration, status) in [
        ("a", "subq", 10, RequestStatus::Ok),
        ("b", "subq", 30, RequestStatus::Error),
        ("c", "codex", 20, RequestStatus::Ok),
        ("d", "subq", 5, RequestStatus::Ok),
    ] {
        store
            .record_request(&request(id, provider, duration, status))
            .await
            .expect("record");
    }

    let all = store
        .requests_query(&query(&[], &[], None, None))
        .await
        .expect("query");
    assert_eq!(all.len(), 4);

    let subq = store
        .requests_query(&query(&[("provider", "subq")], &[], None, None))
        .await
        .expect("query");
    assert_eq!(subq.len(), 3);

    let errors = store
        .requests_query(&query(&[("status", "error")], &[], None, None))
        .await
        .expect("query");
    assert_eq!(errors.len(), 1);

    let slow = store
        .requests_query(&query(&[("duration_ms", ">=20")], &[], None, None))
        .await
        .expect("query");
    assert_eq!(slow.len(), 2);

    let ordered = store
        .requests_query(&query(&[], &["-duration_ms"], None, None))
        .await
        .expect("query");
    let durations: Vec<u64> = ordered.iter().map(|row| row.duration_ms).collect();
    assert_eq!(durations, [30, 20, 10, 5]);

    let page = store
        .requests_query(&query(&[], &["-duration_ms"], Some(2), Some(1)))
        .await
        .expect("query");
    let ids: Vec<&str> = page.iter().map(|row| row.id.as_str()).collect();
    assert_eq!(ids, ["c", "a"]);

    let capped = store
        .requests_query(&query(&[], &[], Some(u64::MAX), None))
        .await
        .expect("query");
    assert_eq!(capped.len(), 4);
}
