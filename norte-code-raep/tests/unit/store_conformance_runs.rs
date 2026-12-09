//! The shared store conformance suite, run against each adapter.

use std::sync::Arc;

use super::conformance::conformance;

#[tokio::test]
async fn the_in_memory_store_passes() {
    conformance(Arc::new(norte_code_store_memory::InMemoryStore::new())).await;
}

#[tokio::test]
async fn the_jsonl_store_passes() {
    let path = std::env::temp_dir().join(format!(
        "norte-conformance-{}-{}.jsonl",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or_default()
    ));
    let store = norte_code_store_jsonl::JsonlStore::open(&path).expect("open");
    conformance(Arc::new(store)).await;
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn the_sqlite_store_passes() {
    let store = norte_code_store_sqlite::SqliteStore::in_memory()
        .await
        .expect("open");
    conformance(Arc::new(store)).await;
}
