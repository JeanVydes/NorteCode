//! The JSON Lines upload index: what it keeps, and what it keeps across a reopen.

use super::JsonlUploadIndex;
use norte_code_core::uploads::{UploadError, UploadIndex, UploadRecord};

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

fn open(path: &std::path::Path) -> JsonlUploadIndex {
    let blobs = crate::JsonlBlobStore::open(path.with_extension("blobs")).unwrap();
    JsonlUploadIndex::open(path, std::sync::Arc::new(blobs)).unwrap()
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
        let index = open(&path);
        index.insert(record("one", "s")).await.expect("insert");
        index.insert(record("two", "s")).await.expect("insert");
    }
    let reopened = open(&path);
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
    let index = open(&path);
    index.insert(record("one", "s")).await.expect("insert");
    index.clear().await.expect("clear");
    drop(index);
    let reopened = open(&path);
    assert!(reopened.get("one").await.expect("get").is_none());
}

#[tokio::test]
async fn a_marked_upload_stays_referenced_across_a_reopen() {
    let path = path("uploads.jsonl");
    {
        let index = open(&path);
        index.insert(record("one", "s")).await.expect("insert");
        index
            .mark_referenced("s", None, &["one".to_owned()])
            .await
            .expect("mark");
    }
    let reopened = open(&path);
    assert!(
        reopened
            .get("one")
            .await
            .expect("get")
            .is_some_and(|row| row.referenced)
    );
    let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
}

#[tokio::test]
async fn global_uploads_keep_the_bytes_and_each_uploading_owner_after_reopen() {
    use norte::BlobStore as _;
    let path = path("uploads.jsonl");
    let index = open(&path);
    for owner in ["owner-a", "owner-b"] {
        index
            .store_global("text/plain", b"shared content", owner)
            .await
            .unwrap()
            .unwrap();
    }
    let index = open(&path);
    let id = norte::BlobId::of(b"shared content");
    assert!(index.owns_global(&id.to_string(), "owner-a").await.unwrap());
    assert!(index.owns_global(&id.to_string(), "owner-b").await.unwrap());
    assert!(!index.owns_global(&id.to_string(), "other").await.unwrap());
    let blobs = crate::JsonlBlobStore::open(path.with_extension("blobs")).unwrap();
    assert_eq!(blobs.get(id).await.unwrap(), b"shared content");
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[tokio::test]
async fn session_owner_checks_only_the_matching_claim_and_replayed_binding() {
    let path = path("uploads.jsonl");
    let claims = path.with_extension("owners");
    let index = open(&path);
    assert_eq!(index.session_owner("s").await.unwrap(), None);
    assert!(!claims.exists());
    index.claim_session("s", "first").await.unwrap();
    let claim = std::fs::read_dir(&claims)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    std::fs::write(&path, r#"{"kind":"owner","session":"s","owner":"second"}"#).unwrap();
    let reopened = open(&path);
    assert!(matches!(
        reopened.session_owner("s").await,
        Err(UploadError::ClaimRejected)
    ));
    std::fs::write(&claim, r#"{"session":"other","owner":"second"}"#).unwrap();
    assert!(matches!(
        reopened.session_owner("s").await,
        Err(UploadError::ClaimRejected)
    ));
    std::fs::write(&claim, b"{").unwrap();
    assert!(matches!(
        reopened.session_owner("s").await,
        Err(UploadError::Index(_))
    ));
    assert_eq!(reopened.session_owner("other").await.unwrap(), None);
    std::fs::remove_file(claim).unwrap();
    assert_eq!(
        reopened.session_owner("s").await.unwrap().as_deref(),
        Some("second")
    );
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}
