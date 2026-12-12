//! Freezes what the store does to a database before the `SeaORM` migration.
//!
//! The test opens a database, runs every read the store offers and then dumps
//! each table again: a read that rewrites, loses or reorders a row shows up as
//! a different dump. The same dump can be taken before and after a migration
//! phase by checking out each side and comparing the printed digest.
//!
//! It runs against a seeded fixture by default. Point
//! `NORTE_CODE_ROUND_TRIP_DB` at a real `sessions.db` to run it against a copy
//! of that file instead; the copy is taken file by file, so a database the
//! service is writing to can be copied mid-transaction.

use super::*;
use norte::{CallId, Message};
use norte_code_core::costs::CostRecord;
use norte_code_wire::{Phase as NortePhase, SessionTitleSource};
use sea_orm::ConnectionTrait;

/// Every dumped table, its columns and the order its rows are read in.
///
/// This list is the schema: a table or column that exists in `SCHEMA` (or in
/// the assets schema) and is missing here is a row the dump does not watch.
const DUMPED: &[(&str, &str, &str)] = &[
    ("sessions", "id, version, data", "id"),
    ("nodes", "seq, id, parent, data", "seq"),
    ("blobs", "id, bytes", "id"),
    (
        "logical_sessions",
        "key, norte, title, provider, model, created_at, phase, stats, data",
        "key",
    ),
    ("settings", "key, value", "key"),
    (
        "effects",
        "session, call_id, tool, status, epoch, is_error, updated_at",
        "session, call_id",
    ),
    (
        "costs",
        "session, request_index, turn, model, input_tokens, output_tokens, reasoning_tokens, \
         cache_read_tokens, cache_write_tokens, cost_usd, recorded_at",
        "session, request_index",
    ),
    (
        "requests",
        "id, session, norte_session, turn, provider, model, endpoint, started_at, duration_ms, \
         first_token_ms, first_text_ms, last_token_ms, http_status, retry_count, \
         stream_chunk_count, max_inter_chunk_gap_ms, resolved_model, input_tokens, output_tokens, \
         reasoning_tokens, cache_read_tokens, cache_write_tokens, estimated_input_tokens, \
         cache_hit, tool_calls, reasoning, params, extensions, metadata, cost_usd, finish_reason, \
         status, error, error_kind, retry_after_ms, sandbox, sandbox_network",
        "id",
    ),
    (
        "raep_uploads",
        "upload_id, session_id, owner, blob_id, mime_type, bytes, sha256, expires_at, referenced, \
         details",
        "upload_id",
    ),
    ("raep_global_artifacts", "blob_id, owner", "blob_id, owner"),
    ("raep_asset_migration", "id", "id"),
    ("raep_session_owners", "session_id, owner", "session_id"),
    (
        "session_node_owners",
        "session_id, node_id",
        "session_id, node_id",
    ),
    (
        "session_compactions",
        "session_id, previous_session_id",
        "session_id",
    ),
];

/// Row counts per table and a digest of every value, in dump order.
#[derive(Debug, PartialEq, Eq)]
struct Dump {
    counts: Vec<(&'static str, u64)>,
    digest: u64,
}

/// Reads every dumped table and folds each value into a digest.
async fn dump(store: &SqliteStore) -> Dump {
    use std::hash::{Hash, Hasher};

    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    let mut counts = Vec::new();
    for (table, columns, order) in DUMPED {
        let table: &'static str = table;
        table.hash(&mut hasher);
        let rows = store
            .query_text(&format!("SELECT {columns} FROM {table} ORDER BY {order}"))
            .await;
        counts.push((table, u64::try_from(rows.len()).unwrap_or(u64::MAX)));
        for row in rows {
            for (index, value) in row.into_iter().enumerate() {
                index.hash(&mut hasher);
                value.hash(&mut hasher);
            }
        }
    }
    Dump {
        counts,
        digest: hasher.finish(),
    }
}

/// Copies a database and its side files, so a WAL that has not been
/// checkpointed is not lost.
fn copy_db(source: &Path, target: &Path) {
    for suffix in ["", "-wal", "-shm"] {
        let from = format!("{}{suffix}", source.display());
        let to = format!("{}{suffix}", target.display());
        if std::path::Path::new(&from).is_file() {
            std::fs::copy(&from, &to).expect("copy database file");
        }
    }
}

/// Seeds one row in each table a read can touch.
#[allow(clippy::too_many_lines)]
async fn seed(path: &Path) {
    // The uploads index is migrated from an old file beside the database, so
    // that migration, and the bookkeeping it writes, runs here too.
    {
        // The old index is a plain `SQLite` file, written here without the
        // store so the migration finds it as an older build left it.
        let old = SqliteStore::open(path.with_extension("uploads.db"))
            .await
            .expect("old");
        old.db()
            .execute_unprepared(
                "DROP TABLE IF EXISTS raep_uploads;
                 CREATE TABLE raep_uploads (upload_id TEXT PRIMARY KEY, session_id TEXT NOT NULL,
                     owner TEXT, blob_id TEXT NOT NULL, mime_type TEXT NOT NULL,
                     bytes INTEGER NOT NULL, sha256 TEXT NOT NULL, expires_at INTEGER NOT NULL,
                     referenced INTEGER NOT NULL DEFAULT 0, details TEXT);
                 INSERT INTO raep_uploads VALUES
                     ('upl_old', 'seeded', 'owner-one', 'blob-old', 'image/png', 3, 'sha', 0, 0,
                      NULL);",
            )
            .await
            .expect("seed old uploads");
    }
    let store = SqliteStore::open(path).await.expect("open");

    let norte = SessionId::new();
    store
        .save_session(&StoredSession {
            key: "seeded".to_owned(),
            norte,
            title: Some("seeded".to_owned()),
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
            compacted_from: Some(SessionId::new()),
            workdir: Some("/home/someone/src/thing".to_owned()),
        })
        .await
        .expect("save session");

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
        .expect("create session");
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
        .expect("append node");

    store
        .record_cost(&CostRecord {
            session: "seeded".to_owned(),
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
            id: "request-seeded".to_owned(),
            session: "seeded".to_owned(),
            norte_session: norte.to_string(),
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
            cache_hit: true,
            tool_calls: vec!["command".to_owned()],
            reasoning: None,
            sandbox: true,
            sandbox_network: true,
            params: serde_json::json!({"temperature": 0.2}),
            extensions: serde_json::Value::Null,
            metadata: serde_json::json!({"region": "local"}),
            cost_usd: Some(0.02),
            finish_reason: Some(norte_code_wire::FinishReason::Stop),
            status: RequestStatus::Ok,
            error: None,
            error_kind: None,
            retry_after_ms: Some(500),
        })
        .await
        .expect("request");

    let call = CallId::new();
    store
        .effect_started(norte, call, "write", "epoch-one")
        .await
        .expect("effect");
    store
        .effect_finished(norte, call, false)
        .await
        .expect("finished");
    store
        .effect_started(norte, CallId::new(), "command", "epoch-two")
        .await
        .expect("effect");

    let blob = store.put(b"attachment bytes").await.expect("blob");
    store
        .execute(
            "INSERT INTO settings (key, value) VALUES ('service', '{\"port\": 8787}')",
            Vec::new(),
        )
        .await
        .expect("settings");
    store
        .execute(
            "INSERT INTO raep_uploads (upload_id, session_id, blob_id, mime_type, bytes, sha256, \
             expires_at)
             VALUES ('upl_seeded', 'seeded', ?1, 'image/png', 6, ?1, 0)",
            vec![blob.to_string().into()],
        )
        .await
        .expect("upload");
    // Nothing in this crate writes a global artifact: RAEP registers them
    // when a file is shared across sessions.
    store
        .execute(
            "INSERT INTO raep_global_artifacts (blob_id, owner) VALUES (?1, 'owner-one')",
            vec![blob.to_string().into()],
        )
        .await
        .expect("global artifact");
}

/// Runs every read the store offers over whatever the database holds.
///
/// Each read is capped: the point is to exercise every query, not to load a
/// whole production database into memory.
async fn read_everything(store: &SqliteStore) {
    use norte_code_wire::request_query::RequestQuery;

    let sessions = store.sessions().await.expect("sessions");
    for session in sessions.iter().take(20) {
        if let Ok(loaded) = store.load(session.norte).await {
            let _ = store.history(loaded.head).await;
            if let Some(head) = loaded.head {
                let _ = store.children(head).await;
            }
        }
    }
    let newest = sessions.first().map(|session| session.key.clone());
    let _ = store.costs(newest.as_deref()).await.expect("costs");
    let requests = store.requests(newest.as_deref()).await.expect("requests");
    let _ = store
        .requests_since(Some("2026-01-01T00:00:00Z"))
        .await
        .expect("requests since");
    let _ = store
        .requests_query(&RequestQuery {
            filters: Vec::new(),
            order: Vec::new(),
            limit: Some(100),
            offset: None,
        })
        .await
        .expect("requests query");
    let _ = store.unfinished_effects().await.expect("effects");
    for request in &requests {
        let _ = store
            .requests(Some(request.session.as_str()))
            .await
            .expect("requests of one session");
    }
    let ids: Vec<String> = store
        .query_text("SELECT id FROM blobs ORDER BY id LIMIT 5")
        .await
        .into_iter()
        .filter_map(|row| row.into_iter().next())
        .collect();
    for id in ids {
        let id: BlobId = id.parse().expect("blob id");
        let _ = store.contains(id).await.expect("blob contains");
    }
}

#[tokio::test]
async fn reading_an_existing_database_leaves_it_unchanged() {
    let directory = std::env::temp_dir().join(format!(
        "norte-code-round-trip-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir_all(&directory).expect("directory");
    let path = directory.join("sessions.db");

    match std::env::var("NORTE_CODE_ROUND_TRIP_DB") {
        Ok(source) => copy_db(Path::new(&source), &path),
        Err(_) => seed(&path).await,
    }

    let store = SqliteStore::open(&path).await.expect("open");
    let before = dump(&store).await;
    // On the fixture the counts are asserted as well, so a table that stops
    // being seeded cannot pass by dumping nothing. A copied database is what
    // it is, and only its stability is checked.
    let seeded = std::env::var("NORTE_CODE_ROUND_TRIP_DB").is_err();
    if seeded {
        assert!(
            before.counts.iter().all(|(_, count)| *count > 0),
            "every table was seeded: {:?}",
            before.counts
        );
    }
    read_everything(&store).await;
    let after = dump(&store).await;

    assert_eq!(before.counts, after.counts, "no table lost or gained a row");
    assert_eq!(before.digest, after.digest, "no value changed");

    let _ = std::fs::remove_dir_all(directory);
}
