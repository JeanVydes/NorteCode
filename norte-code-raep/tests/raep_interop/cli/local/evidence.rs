use super::{Home, Result, SessionId, TOKEN};
use crate::local::JOURNAL;
use norte_code_core::{
    Store,
    directory::{RequestLedger, SessionDirectory},
    request_record::RequestStatus,
    uploads::UploadIndex,
};
use norte_code_store_sqlite::SqliteStore;
use norte_testing::files_server::Recorded;
use std::path::Path;

pub(super) async fn check_dialogue(
    home: &Home,
    session: &SessionId,
    requests: &[Recorded],
    turns: &[(&str, &str)],
) -> Result<()> {
    check_at(&home.0.join("data"), session, requests, turns, TOKEN).await
}

pub(super) async fn check_at(
    data_dir: &Path,
    session: &SessionId,
    requests: &[Recorded],
    turns: &[(&str, &str)],
    credential: &str,
) -> Result<()> {
    assert_eq!(
        requests.len(),
        turns.len(),
        "unexpected provider request count"
    );
    let mut expected = Vec::new();
    for (post, &(prompt, reply)) in requests.iter().zip(turns) {
        expected.push(("user", prompt));
        check_request(post, &expected, credential)?;
        expected.push(("assistant", reply));
    }
    check_store(data_dir, session, turns).await
}

fn check_request(post: &Recorded, expected: &[(&str, &str)], credential: &str) -> Result<()> {
    assert!(post.method() == "POST" && post.path() == "/chat/completions");
    assert!(post.header("authorization").is_none());
    assert!(!post.headers.iter().any(|(_, v)| v.contains(credential)));
    assert!(!post.body_text().contains(credential));
    let body: serde_json::Value = serde_json::from_slice(&post.body)?;
    assert!(body.get("model").is_some_and(|v| v == "initial"));
    assert!(
        body.get("tools")
            .is_none_or(|tools| tools.as_array().is_some_and(Vec::is_empty))
    );
    let messages = body
        .get("messages")
        .and_then(serde_json::Value::as_array)
        .ok_or("missing messages")?;
    let mut dialogue = messages
        .iter()
        .skip_while(|m| matches!(m["role"].as_str(), Some("system" | "developer")));
    for &(role, value) in expected {
        let message = dialogue.next().ok_or("missing dialogue message")?;
        assert_eq!(message["role"], role);
        let content = &message["content"];
        let text = match content.as_array().map(Vec::as_slice) {
            Some([part]) if part["type"] == "text" => &part["text"],
            _ => content,
        };
        assert!(text == value, "unexpected conversation content");
    }
    assert!(dialogue.next().is_none(), "duplicate or trailing message");
    Ok(())
}

async fn check_store(data_dir: &Path, session: &SessionId, turns: &[(&str, &str)]) -> Result<()> {
    let Err(error) = crate::storage::open(crate::storage::Backend::Sqlite, Some(data_dir)).await
    else {
        return Err("ordinary host opened a reserved journal".into());
    };
    if !error
        .to_string()
        .contains("session journal requires a dedicated host")
    {
        return Err(error);
    }
    let store = SqliteStore::reopen_for_host(&data_dir.join("norte-code/sessions.db")).await?;
    store.open_session_journal(JOURNAL).await?;
    assert!(!store.session_journal_requires_reconciliation().await?);
    let owner = store.uploads().session_owner(session.as_str()).await?;
    assert_eq!(owner.as_deref(), Some("test-owner"));
    let rows = store.sessions().await?;
    let [row] = rows.as_slice() else {
        return Err("expected a single root".into());
    };
    assert_eq!(row.key, session.as_str());
    let stats = row.stats.as_ref().ok_or("missing stored session stats")?;
    assert!(!stats.input_receipts.is_empty());
    assert_eq!(stats.pending_terminal_turn, None);
    assert_eq!(stats.turn_boundaries.len(), turns.len());
    for (boundary, &(_, expected)) in stats.turn_boundaries.iter().zip(turns) {
        assert_eq!(boundary.session, row.norte);
        let head = boundary.head.ok_or("missing committed assistant node")?;
        let reply = store.node(head).await?.message;
        assert_eq!(reply.role, norte::Role::Assistant);
        if reply.text() != expected {
            return Err("unexpected committed reply".into());
        }
    }
    let latest = stats.turn_boundaries.last().ok_or("missing turn")?;
    assert_eq!(store.load(row.norte).await?.head, latest.head);
    let ledger = store.requests(None).await?;
    assert_eq!(ledger.len(), turns.len());
    for record in &ledger {
        assert_eq!(record.session, session.as_str());
        assert_eq!(record.norte_session, row.norte.to_string());
        assert_eq!(record.status, RequestStatus::Ok);
        assert!(record.provider == "test" && record.model == "initial");
    }
    Ok(())
}
