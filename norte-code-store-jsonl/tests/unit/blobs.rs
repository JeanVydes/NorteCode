//! The JSON Lines blob store: durable bytes, and a memory cost that is not
//! the size of what it stores.

use super::JsonlBlobStore;
use norte::BlobStore;

fn path() -> std::path::PathBuf {
    std::env::temp_dir()
        .join(format!("norte-code-blobs-{}", uuid::Uuid::new_v4()))
        .join("blobs.jsonl")
}

#[tokio::test]
async fn a_stored_blob_is_read_back_after_a_reopen() {
    let path = path();
    let store = JsonlBlobStore::open(&path).expect("open");
    let id = store.put(b"hello").await.expect("put");
    assert!(store.contains(id).await.expect("contains"));
    drop(store);
    let reopened = JsonlBlobStore::open(&path).expect("reopen");
    assert_eq!(reopened.get(id).await.expect("get"), b"hello");
    assert!(reopened.contains(id).await.expect("contains"));
    let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
}

#[tokio::test]
async fn a_missing_blob_is_not_found_and_not_an_empty_one() {
    let path = path();
    let store = JsonlBlobStore::open(&path).expect("open");
    let id = store.put(b"hello").await.expect("put");
    drop(store);
    let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    let reopened = JsonlBlobStore::open(&path).expect("reopen");
    assert!(reopened.get(id).await.is_err(), "a lost blob is an error");
}
