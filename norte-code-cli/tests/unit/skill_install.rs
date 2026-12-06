use std::fs;

use super::{DIRECTORY, MARKER, sync_at};

fn root(name: &str) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!("norte-skill-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    root
}

#[test]
fn managed_skill_is_created_preserved_and_removed() {
    let root = root("managed");
    sync_at(&root, true).expect("install");
    let dir = root.join(DIRECTORY);
    assert!(dir.join(MARKER).is_file());
    for file in [
        "SKILL.md",
        "service-json.md",
        "providers-models.md",
        "cli-json.md",
    ] {
        assert!(dir.join(file).is_file(), "{file}");
    }
    let registry = norte_code_protocol::skills::SkillRegistry::discover(
        std::slice::from_ref(&root),
        10,
        norte_code_protocol::config::SkillLimitsConfig::default(),
    );
    assert!(
        registry.get("norte-code").is_some(),
        "{:?}",
        registry.warnings()
    );
    fs::write(dir.join("SKILL.md"), "customized").expect("edit");
    sync_at(&root, true).expect("keep existing");
    assert_eq!(
        fs::read_to_string(dir.join("SKILL.md")).expect("read"),
        "customized"
    );
    sync_at(&root, false).expect("remove");
    assert!(!dir.exists());
    fs::create_dir_all(&dir).expect("foreign directory");
    fs::write(dir.join("SKILL.md"), "foreign").expect("foreign skill");
    sync_at(&root, false).expect("leave foreign skill");
    assert!(dir.join("SKILL.md").exists());
    fs::remove_dir_all(root).expect("cleanup");
}

#[test]
fn an_unedited_skill_is_refreshed_after_an_upgrade() {
    let root = root("refresh");
    sync_at(&root, true).expect("install");
    let dir = root.join(DIRECTORY);
    let bundled = fs::read_to_string(dir.join("SKILL.md")).expect("read");
    // What an older release left behind: the marker records this file's hash,
    // and the file itself is the old text, so it is stale rather than edited.
    let stale = "---\nname: norte-code\ndescription: old\n---\n";
    fs::write(dir.join("SKILL.md"), stale).expect("stale");
    let marker = fs::read_to_string(dir.join(MARKER)).expect("marker");
    let refreshed: String = marker
        .lines()
        .map(|line| match line.split_once(' ') {
            Some(("SKILL.md", _)) => format!("SKILL.md {}", super::digest(stale)),
            _ => line.to_owned(),
        })
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(dir.join(MARKER), refreshed).expect("marker");

    sync_at(&root, true).expect("refresh");

    assert_eq!(
        fs::read_to_string(dir.join("SKILL.md")).expect("read"),
        bundled
    );
    fs::remove_dir_all(root).expect("cleanup");
}

#[test]
fn a_file_without_a_recorded_hash_is_kept() {
    let root = root("unrecorded");
    sync_at(&root, true).expect("install");
    let dir = root.join(DIRECTORY);
    let marker = fs::read_to_string(dir.join(MARKER)).expect("marker");
    let without: String = marker
        .lines()
        .filter(|line| !line.starts_with("SKILL.md "))
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(dir.join(MARKER), without).expect("marker");
    fs::write(dir.join("SKILL.md"), "mine").expect("edit");

    sync_at(&root, true).expect("keep");

    assert_eq!(
        fs::read_to_string(dir.join("SKILL.md")).expect("read"),
        "mine"
    );
    fs::remove_dir_all(root).expect("cleanup");
}
