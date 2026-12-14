use std::path::PathBuf;

use super::*;

fn scratch() -> PathBuf {
    let base = std::env::temp_dir().join(format!(
        "norte-workspace-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir_all(&base).expect("base");
    std::fs::canonicalize(&base).expect("canonical base")
}

#[test]
fn a_relative_path_is_rerooted_and_an_escape_is_refused() {
    let root = scratch();
    let workspace = Workspace::new(&root, true);
    assert_eq!(
        workspace
            .resolve(Path::new("src/lib.rs"))
            .expect("relative path"),
        root.join("src/lib.rs")
    );
    for escape in ["../../etc/passwd", "/etc/passwd"] {
        let error = workspace
            .resolve(Path::new(escape))
            .expect_err("an escape must be refused");
        assert!(error.contains("outside the workspace root"), "{error}");
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn an_open_gate_hands_the_path_through_untouched() {
    let workspace = Workspace::new("/tmp/norte-workspace", false);
    assert_eq!(
        workspace
            .resolve(Path::new("/etc/hosts"))
            .expect("an open gate"),
        PathBuf::from("/etc/hosts")
    );
}

#[cfg(unix)]
#[test]
fn a_symlink_inside_the_workspace_cannot_reach_outside_it() {
    let base = scratch();
    let root = base.join("root");
    let outside = base.join("outside");
    std::fs::create_dir_all(&root).expect("root");
    std::fs::create_dir_all(&outside).expect("outside");
    std::fs::write(outside.join("secret"), "do not read").expect("secret");
    let root = std::fs::canonicalize(&root).expect("canonical root");
    std::os::unix::fs::symlink(&outside, root.join("link")).expect("symlink");

    let workspace = Workspace::new(&root, true);
    let error = workspace
        .resolve(Path::new("link/secret"))
        .expect_err("a symlink escape must be refused");
    assert!(error.contains("outside the workspace root"), "{error}");
    let _ = std::fs::remove_dir_all(&base);
}

#[cfg(unix)]
#[test]
fn a_dangling_symlink_is_refused_instead_of_followed() {
    let base = scratch();
    let root = base.join("root");
    std::fs::create_dir_all(&root).expect("root");
    let root = std::fs::canonicalize(&root).expect("canonical root");
    std::os::unix::fs::symlink(root.join("missing"), root.join("dangling")).expect("symlink");

    let workspace = Workspace::new(&root, true);
    let error = workspace
        .resolve(Path::new("dangling"))
        .expect_err("a dangling symlink must be refused");
    assert!(error.contains("target does not exist"), "{error}");
    let _ = std::fs::remove_dir_all(&base);
}

#[cfg(unix)]
#[test]
fn a_symlink_that_stays_inside_the_workspace_is_followed() {
    let base = scratch();
    let root = base.join("root");
    std::fs::create_dir_all(&root).expect("root");
    std::fs::write(root.join("target"), "inside").expect("target");
    let root = std::fs::canonicalize(&root).expect("canonical root");
    std::os::unix::fs::symlink(root.join("target"), root.join("link")).expect("symlink");

    let workspace = Workspace::new(&root, true);
    assert_eq!(
        workspace
            .resolve(Path::new("link"))
            .expect("inside symlink"),
        root.join("target")
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[cfg(unix)]
#[test]
fn a_fifo_is_refused_before_a_tool_can_block_on_it() {
    let root = scratch();
    let fifo = root.join("pipe");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .expect("mkfifo")
            .success()
    );
    let error = check_kind(&fifo, PathKind::File).expect_err("a FIFO must be refused");
    assert!(error.contains("not a regular file"), "{error}");
    assert!(check_kind(&fifo, PathKind::Directory).is_err());
    // A directory is a fine answer to a search root, and a file to a read.
    assert!(check_kind(&root, PathKind::Any).is_ok());
    assert!(check_kind(&root, PathKind::Directory).is_ok());
    assert!(check_kind(&root, PathKind::File).is_err());
    let _ = std::fs::remove_dir_all(&root);
}
