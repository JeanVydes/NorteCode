//! The confined file system: what the file tools may name, and what they may not.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use norte::Error;
use norte_tools::files::{FileKind, FileSystem, LocalFileSystem};

use crate::service::confined_files::ConfinedFileSystem;

/// A scratch directory, canonicalized: the confinement compares against the
/// root as the OS resolves it, and a temporary directory is often a symlink.
fn scratch() -> PathBuf {
    let base = std::env::temp_dir().join(format!(
        "norte-confined-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir_all(&base).expect("base");
    std::fs::canonicalize(&base).expect("canonical base")
}

fn confined(root: &Path, enforce_root: bool) -> ConfinedFileSystem {
    ConfinedFileSystem::new(Arc::new(LocalFileSystem), root.to_path_buf(), enforce_root)
}

#[tokio::test]
async fn a_relative_path_is_read_under_the_root() {
    let root = scratch();
    std::fs::write(root.join("note.txt"), "hello").expect("file");
    let files = confined(&root, true);
    let bytes = files.read(Path::new("note.txt"), 1024).await.expect("read");
    assert_eq!(bytes, b"hello");
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn an_escape_is_refused_before_anything_is_opened() {
    let root = scratch();
    let files = confined(&root, true);
    for path in ["../outside.txt", "/etc/hosts"] {
        let error = files
            .read(Path::new(path), 1024)
            .await
            .expect_err("an escape must be refused");
        assert!(matches!(error, Error::InvalidInput(_)), "{error:?}");
        assert!(
            error.to_string().contains("outside the workspace root"),
            "{error}"
        );
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[tokio::test]
async fn a_symlink_that_leaves_the_root_is_refused() {
    let root = scratch();
    let outside = scratch();
    std::fs::write(outside.join("secret"), "do not read").expect("secret");
    std::os::unix::fs::symlink(&outside, root.join("link")).expect("symlink");
    let files = confined(&root, true);
    let error = files
        .read(Path::new("link/secret"), 1024)
        .await
        .expect_err("a symlink escape must be refused");
    assert!(
        error.to_string().contains("outside the workspace root"),
        "{error}"
    );
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&outside);
}

#[cfg(unix)]
#[tokio::test]
async fn a_dangling_symlink_is_refused_instead_of_followed() {
    let root = scratch();
    std::os::unix::fs::symlink(root.join("missing"), root.join("dangling")).expect("symlink");
    let files = confined(&root, true);
    let error = files
        .write(Path::new("dangling"), b"x")
        .await
        .expect_err("a dangling symlink must be refused");
    assert!(
        error.to_string().contains("target does not exist"),
        "{error}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[tokio::test]
async fn a_fifo_is_refused_before_a_tool_can_block_on_it() {
    let root = scratch();
    let fifo = root.join("pipe");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .expect("mkfifo")
            .success()
    );
    let files = confined(&root, true);
    let error = files
        .read(&fifo, 1024)
        .await
        .expect_err("a FIFO must be refused");
    assert!(error.to_string().contains("not a regular file"), "{error}");
    // The gate on the root does not decide this: a FIFO is refused either way,
    // because the check protects the tool from blocking, not the filesystem.
    let files = confined(&root, false);
    let error = files
        .read(&fifo, 1024)
        .await
        .expect_err("a FIFO must be refused with the gate open too");
    assert!(error.to_string().contains("not a regular file"), "{error}");
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn an_open_gate_hands_the_path_through() {
    let root = scratch();
    let outside = scratch();
    std::fs::write(outside.join("note.txt"), "hello").expect("file");
    let files = confined(&root, false);
    let bytes = files
        .read(&outside.join("note.txt"), 1024)
        .await
        .expect("an open gate reads outside the root");
    assert_eq!(bytes, b"hello");
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&outside);
}

#[tokio::test]
async fn a_missing_file_is_writable_and_a_directory_is_not() {
    let root = scratch();
    let files = confined(&root, true);
    assert_eq!(
        files.kind(Path::new("new.txt")).await.expect("kind"),
        FileKind::Missing
    );
    files
        .write(Path::new("new.txt"), b"content")
        .await
        .expect("a write creates the file");
    assert_eq!(
        std::fs::read_to_string(root.join("new.txt")).expect("read"),
        "content"
    );
    std::fs::create_dir_all(root.join("dir")).expect("dir");
    let error = files
        .write(Path::new("dir"), b"x")
        .await
        .expect_err("a directory is not a file");
    assert!(matches!(error, Error::InvalidInput(_)), "{error:?}");
    let _ = std::fs::remove_dir_all(&root);
}
