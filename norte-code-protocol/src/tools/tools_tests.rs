use super::*;
use std::path::PathBuf;
use std::sync::Arc;

use norte::FnExecutor;

fn temp_root(tag: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("norte-code-tools-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("src")).expect("src");
    std::fs::write(root.join("src/lib.rs"), "fn one() {}\nfn two() {}\n").expect("lib");
    std::fs::write(root.join("README.md"), "# readme\n").expect("readme");
    root
}

#[tokio::test]
async fn grep_reports_path_and_line() {
    let root = temp_root("grep");
    let tool = GrepTool::new(&root);
    let output = tool
        .call(GrepArgs {
            pattern: "fn ".to_owned(),
            path: None,
            glob: Some("**/*.rs".to_owned()),
            ignore_case: false,
            max_matches: Some(1),
            offset: Some(1),
        })
        .await
        .expect("grep");
    let text = format!("{:?}", output.parts);
    assert!(text.contains("src/lib.rs"));
    assert!(text.contains("fn two"));
    assert!(!text.contains("fn one"));
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn grep_skips_hidden_paths_and_honors_gitignore_without_git() {
    let root = temp_root("grep-ignore");
    std::fs::write(root.join(".gitignore"), "ignored.txt\n").expect("gitignore");
    std::fs::write(root.join("ignored.txt"), "needle\n").expect("ignored");
    std::fs::write(root.join("visible.txt"), "needle\n").expect("visible");
    std::fs::create_dir_all(root.join(".hidden")).expect("hidden dir");
    std::fs::write(root.join(".hidden/secret.txt"), "needle\n").expect("secret");
    assert!(!root.join(".git").exists());

    let tool = GrepTool::new(&root);
    let output = tool
        .call(GrepArgs {
            pattern: "needle".to_owned(),
            path: None,
            glob: Some("**/*.txt".to_owned()),
            ignore_case: false,
            max_matches: None,
            offset: None,
        })
        .await
        .expect("grep");
    let text = format!("{:?}", output.parts);
    assert!(text.contains("visible.txt"), "{text}");
    assert!(!text.contains("ignored.txt"), "{text}");
    assert!(!text.contains("secret.txt"), "{text}");
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn todo_replaces_the_list() {
    let state = Arc::new(TodoState::default());
    let tool = TodoTool::new(Arc::clone(&state));
    let output = tool
        .call(TodoArgs {
            todos: vec![
                TodoItem {
                    content: "read".to_owned(),
                    status: TodoStatus::Completed,
                },
                TodoItem {
                    content: "write".to_owned(),
                    status: TodoStatus::Pending,
                },
            ],
        })
        .await
        .expect("todo");
    let text = format!("{:?}", output.parts);
    assert!(text.contains("1/2 done"));
    assert_eq!(state.list(None).len(), 2);
}

#[test]
fn escape_hides_bidi_overrides() {
    let text = "safe\u{202e}txet_dexe\u{2066}safe\u{061c}\u{200b}hidden\u{feff}bom";
    let escaped = escape(text);
    assert!(!escaped.chars().any(crate::skills::validation::is_bidi));
    assert!(escaped.contains("\\u{202e}"));
    assert!(escaped.contains("\\u{2066}"));
    assert!(escaped.contains("\\u{61c}"));
    assert!(escaped.contains("\\u{200b}"));
    assert!(escaped.contains("\\u{feff}"));
}

#[test]
fn clip_line_counts_characters_not_bytes() {
    let exact = "ñ".repeat(MAX_LINE_WIDTH);
    assert_eq!(clip_line(&exact), exact);

    let long = "ñ".repeat(MAX_LINE_WIDTH + 1);
    let clipped = clip_line(&long);
    assert!(clipped.ends_with('…'));
    assert_eq!(clipped.chars().count(), MAX_LINE_WIDTH + 1);
}
