//! One invariant of one module, against the JSON Lines adapter.

use norte_code_core::directory::{EffectLog, RequestLedger, SessionDirectory, StoredSession};
use norte_code_core::request_record::{RequestRecord, RequestStatus};
use norte_code_store_jsonl::JsonlDirectory;
use norte_code_wire::Phase;

fn directory(name: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("norte-jsonl-{name}-{}", std::process::id()))
}

fn request(id: &str) -> RequestRecord {
    RequestRecord {
        id: id.to_owned(),
        session: "session-a".to_owned(),
        norte_session: "norte".to_owned(),
        turn: 1,
        provider: "provider".to_owned(),
        model: "model".to_owned(),
        endpoint: None,
        started_at: chrono::Utc::now(),
        duration_ms: 10,
        first_token_ms: None,
        first_text_ms: None,
        last_token_ms: None,
        http_status: Some(200),
        retry_count: None,
        stream_chunk_count: None,
        max_inter_chunk_gap_ms: None,
        resolved_model: None,
        input_tokens: Some(1),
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
    }
}

fn session(key: &str) -> StoredSession {
    StoredSession {
        key: key.to_owned(),
        norte: norte::SessionId::new(),
        title: Some("a session".to_owned()),
        title_source: norte_code_wire::SessionTitleSource::User,
        provider: "provider".to_owned(),
        model: "model".to_owned(),
        created_at: chrono::Utc::now(),
        phase: Phase::Idle,
        stats: None,
        denied_tools: Vec::new(),
        allowed_tools: Vec::new(),
        compacted_from: None,
        workdir: None,
    }
}

#[tokio::test]
async fn a_session_survives_a_reopen() {
    let root = directory("session");
    {
        let store = JsonlDirectory::open(&root).expect("open");
        store
            .save_session(&session("session-a"))
            .await
            .expect("save");
    }
    let store = JsonlDirectory::open(&root).expect("reopen");
    let sessions = store.sessions().await.expect("sessions");
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].key, "session-a");
    store.delete_session("session-a").await.expect("delete");
    assert_eq!(store.sessions().await.expect("sessions").len(), 0);
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn a_request_is_replaced_by_its_id_and_filtered_by_session() {
    let root = directory("requests");
    let store = JsonlDirectory::open(&root).expect("open");
    let mut record = request("request-1");
    store.record_request(&record).await.expect("record");
    record.status = RequestStatus::Error;
    store.record_request(&record).await.expect("replace");
    let rows = store.requests(Some("session-a")).await.expect("requests");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].status, RequestStatus::Error);
    assert_eq!(store.requests(Some("other")).await.expect("other").len(), 0);
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn a_rewritten_ledger_can_still_be_appended_to() {
    // A rewrite used to join its rows without a trailing newline, so the next
    // append glued a record onto the previous one and the ledger stopped
    // parsing. Deleting a session rewrites the request ledger, so that is the
    // sequence that reproduced it.
    let root = directory("rewrite");
    let store = JsonlDirectory::open(&root).expect("open");
    store
        .save_session(&session("session-a"))
        .await
        .expect("save a");
    store
        .save_session(&session("session-b"))
        .await
        .expect("save b");
    let mut first = request("request-1");
    first.session = "session-a".to_owned();
    store.record_request(&first).await.expect("record a");
    let mut kept = request("request-2");
    kept.session = "session-b".to_owned();
    store.record_request(&kept).await.expect("record b");

    // The delete rewrites the ledger with the rows of the other session.
    store.delete_session("session-a").await.expect("delete");
    store
        .record_request(&request("request-3"))
        .await
        .expect("record after the rewrite");

    let rows = store.requests(None).await.expect("the ledger still parses");
    assert_eq!(rows.len(), 2, "the kept row and the new one");
    let reopened = JsonlDirectory::open(&root).expect("reopen");
    assert_eq!(
        reopened.requests(None).await.expect("reopen reads").len(),
        2
    );
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn a_finished_effect_leaves_the_ledger_readable() {
    let root = directory("effects");
    let store = JsonlDirectory::open(&root).expect("open");
    let session = norte::SessionId::new();
    let first = norte::CallId::new();
    store
        .effect_started(session, first, "write", "epoch")
        .await
        .expect("started");
    store
        .effect_finished(session, first, false)
        .await
        .expect("finished");
    let second = norte::CallId::new();
    store
        .effect_started(session, second, "read", "epoch")
        .await
        .expect("started again");
    let pending = store
        .unfinished_effects()
        .await
        .expect("the effects ledger still parses");
    assert_eq!(pending.len(), 1, "only the second is unfinished");
    assert_eq!(pending[0].call_id, second);
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn a_corrupt_ledger_is_an_error_not_an_empty_one() {
    let root = directory("corrupt");
    let store = JsonlDirectory::open(&root).expect("open");
    store
        .record_request(&request("request-1"))
        .await
        .expect("record");
    let ledger = root.join("requests.jsonl");
    let mut text = std::fs::read_to_string(&ledger).expect("read");
    text.push_str("{not json\n");
    std::fs::write(&ledger, text).expect("write");

    assert!(
        store.requests(None).await.is_err(),
        "a line that cannot be read must not read as an empty ledger"
    );
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn a_saved_row_wins_over_its_earlier_line() {
    let root = directory("append");
    let store = JsonlDirectory::open(&root).expect("open");
    store
        .record_request(&request("request-1"))
        .await
        .expect("record");
    let mut failed = request("request-1");
    failed.status = RequestStatus::Error;
    store.record_request(&failed).await.expect("record again");

    let rows = store.requests(None).await.expect("requests");
    assert_eq!(rows.len(), 1, "one row per id, not one per line");
    assert_eq!(rows[0].status, RequestStatus::Error);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn cancelling_a_blob_put_does_not_lose_publication_after_the_write() {
    use norte::{BlobId, BlobStore};
    use norte_code_store_jsonl::JsonlBlobStore;

    let runtime = tokio::runtime::Builder::new_current_thread()
        .max_blocking_threads(1)
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let root = directory("cancelled-put");
        let store = JsonlBlobStore::open(root.join("blobs")).unwrap();
        let (release, wait) = std::sync::mpsc::channel::<()>();
        let occupied = tokio::task::spawn_blocking(move || wait.recv().unwrap());
        // The blocking pool is occupied. Polling put queues the complete effect but
        // cannot finish it. Dropping the waiting future loses only its receipt.
        tokio::select! {
            biased;
            result = store.put(b"cancelled-wait") => panic!("unexpected early result: {result:?}"),
            () = std::future::ready(()) => {},
        }
        release.send(()).unwrap();
        occupied.await.unwrap();
        let id = BlobId::of(b"cancelled-wait");
        assert!(store.contains(id).await.unwrap());
        assert_eq!(store.get(id).await.unwrap(), b"cancelled-wait");
        assert!(
            JsonlBlobStore::open(root.join("blobs"))
                .unwrap()
                .contains(id)
                .await
                .unwrap()
        );
        std::fs::remove_dir_all(root).unwrap();
    });
}

#[tokio::test]
async fn a_pending_directory_deletion_is_completed_before_a_reader_sees_rows() {
    let root = directory("deletion-intent");
    let store = JsonlDirectory::open(&root).unwrap();
    store.save_session(&session("session-a")).await.unwrap();
    store.record_request(&request("old")).await.unwrap();
    store.save_session(&session("keep")).await.unwrap();
    // Crash boundary: the cleanup decision reached disk but the data files did not.
    std::fs::write(
        root.join("directory-cleanup.json"),
        r#"{"Delete":"session-a"}"#,
    )
    .unwrap();
    let reopened = JsonlDirectory::open(&root).unwrap();
    assert_eq!(
        reopened.requests(None).await.unwrap(),
        Vec::<RequestRecord>::new()
    );
    let rows = reopened.sessions().await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].key, "keep");
    assert!(!root.join("directory-cleanup.json").exists());
    std::fs::remove_dir_all(root).unwrap();
}
