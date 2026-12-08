//! One invariant of one module, against the JSON Lines adapter.

use norte_code_protocol::directory::{SessionDirectory, StoredSession};
use norte_code_protocol::request_record::{RequestRecord, RequestStatus};
use norte_code_store_jsonl::JsonlDirectory;
use norte_code_wire::Phase;

fn directory(name: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("norte-jsonl-{name}-{}", std::process::id()))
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
        stats: serde_json::Value::Null,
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
    let mut record = RequestRecord {
        id: "request-1".to_owned(),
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
    };
    store.record_request(&record).await.expect("record");
    record.status = RequestStatus::Error;
    store.record_request(&record).await.expect("replace");
    let rows = store.requests(Some("session-a")).await.expect("requests");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].status, RequestStatus::Error);
    assert_eq!(store.requests(Some("other")).await.expect("other").len(), 0);
    let _ = std::fs::remove_dir_all(root);
}
