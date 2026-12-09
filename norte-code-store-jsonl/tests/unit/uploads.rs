//! The JSON Lines upload index: what it keeps, and what it keeps across a reopen.

use super::JsonlUploadIndex;
use norte_code_core::uploads::{UploadIndex, UploadRecord};

fn record(id: &str, session: &str) -> UploadRecord {
    UploadRecord {
        id: id.to_owned(),
        session_id: session.to_owned(),
        owner: None,
        blob_id: format!("blob-{id}"),
        mime_type: "text/plain".to_owned(),
        bytes: 3,
        sha256: "0".repeat(64),
        expires_at: i64::MAX,
        referenced: false,
        details: None,
    }
}

fn path(name: &str) -> std::path::PathBuf {
    std::env::temp_dir()
        .join(format!("norte-code-uploads-{}", uuid::Uuid::new_v4()))
        .join(name)
}

#[tokio::test]
async fn what_was_inserted_is_there_after_a_reopen() {
    let path = path("uploads.jsonl");
    {
        let index = JsonlUploadIndex::open(&path).expect("open");
        index.insert(record("one", "s")).await.expect("insert");
        index.insert(record("two", "s")).await.expect("insert");
    }
    let reopened = JsonlUploadIndex::open(&path).expect("reopen");
    assert_eq!(
        reopened.get("one").await.expect("get").map(|row| row.id),
        Some("one".to_owned())
    );
    assert_eq!(
        reopened
            .for_session("s", None)
            .await
            .expect("session")
            .len(),
        2
    );
    let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
}

#[tokio::test]
async fn a_cleared_index_keeps_nothing_after_a_reopen() {
    let path = path("uploads.jsonl");
    let index = JsonlUploadIndex::open(&path).expect("open");
    index.insert(record("one", "s")).await.expect("insert");
    index.clear().await.expect("clear");
    drop(index);
    let reopened = JsonlUploadIndex::open(&path).expect("reopen");
    assert!(reopened.get("one").await.expect("get").is_none());
}

#[tokio::test]
async fn a_marked_upload_stays_referenced_across_a_reopen() {
    let path = path("uploads.jsonl");
    {
        let index = JsonlUploadIndex::open(&path).expect("open");
        index.insert(record("one", "s")).await.expect("insert");
        index
            .mark_referenced("s", None, &["one".to_owned()])
            .await
            .expect("mark");
    }
    let reopened = JsonlUploadIndex::open(&path).expect("reopen");
    assert!(
        reopened
            .get("one")
            .await
            .expect("get")
            .is_some_and(|row| row.referenced)
    );
    let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
}
