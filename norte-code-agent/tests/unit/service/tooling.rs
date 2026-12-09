use std::sync::Arc;

use norte_tools::files::LocalFileSystem;

use super::EditSource;
use crate::service::confined_files::ConfinedFileSystem;

#[tokio::test]
async fn the_edit_preview_reads_only_regular_files_inside_the_workspace() {
    let base = std::env::temp_dir().join(format!("norte-edit-source-{}", uuid::Uuid::new_v4()));
    let root = base.join("root");
    std::fs::create_dir_all(&root).expect("temp root");
    let root = std::fs::canonicalize(&root).expect("canonical root");
    std::fs::write(root.join("note.txt"), "one\ntwo\n").expect("temp file");
    let files = ConfinedFileSystem::new(Arc::new(LocalFileSystem), root.clone(), true);

    let arguments = serde_json::json!({"path": "note.txt"});
    let source = EditSource::from_arguments(&arguments).expect("a path");
    assert_eq!(
        source.read(&files).await.as_deref(),
        Some("one\ntwo\n"),
        "a relative path is read under the root"
    );

    let outside = base.join("outside.txt");
    std::fs::write(&outside, "secret").expect("outside file");
    let arguments = serde_json::json!({"path": outside});
    let source = EditSource::from_arguments(&arguments).expect("a path");
    assert!(
        source.read(&files).await.is_none(),
        "a path outside the workspace has no preview"
    );

    let arguments = serde_json::json!({"path": ".."});
    let source = EditSource::from_arguments(&arguments).expect("a path");
    assert!(source.read(&files).await.is_none(), "a directory has none");

    let arguments = serde_json::json!({"content": "no path"});
    assert!(EditSource::from_arguments(&arguments).is_none());

    std::fs::remove_dir_all(&base).ok();
}
