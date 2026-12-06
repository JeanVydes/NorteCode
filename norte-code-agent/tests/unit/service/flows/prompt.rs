use super::super::*;

#[test]

fn the_skills_block_is_bounded_and_says_what_it_left_out() {
    // Only names go in now, so the block only overflows when there are genuinely
    // many skills: each line is about twenty characters, and the budget is 4 KB.
    let skills: Vec<String> = (0..400).map(|n| format!("skill-number-{n:03}")).collect();

    let block = skills_block(&skills);
    assert!(
        block.chars().count() <= MAX_SKILLS_BLOCK_CHARS,
        "the block is bounded: {} chars",
        block.chars().count()
    );
    assert!(
        block.contains("additional skills are not shown"),
        "the skills that did not fit are counted, not dropped in silence: {block}"
    );
    assert!(block.contains("`skill-number-000`"), "{block}");
    // The name, and nothing that has to be read for every request.
    let line = block
        .lines()
        .find(|line| line.starts_with("- `skill-number-000`"))
        .expect("the first skill is listed");
    assert_eq!(
        line.trim(),
        "- `skill-number-000`",
        "the name alone: {line}"
    );
}
#[test]

fn the_names_go_in_and_the_descriptions_do_not() {
    // A description is long: the AWS set alone is nineteen thousand characters -
    // and `skill(action: list)` hands the same text back when it is asked for.
    // The prompt carries what a model needs to know a skill exists.
    let skills = vec!["tiny".to_owned()];
    let block = skills_block(&skills);
    assert!(block.contains("- `tiny`"), "{block}");
    assert!(
        !block.contains("Does one thing."),
        "no description is paid for per request: {block}"
    );
    assert!(
        !block.contains("more not listed"),
        "nothing was left out: {block}"
    );
}
#[test]

fn the_skills_block_names_every_installed_skill() {
    // A model cannot activate a skill it has no way of knowing about, so the
    // names go into the prompt. Neither the description nor the body does: one
    // is a listing request and the other is what `skill(activate)` returns.
    let skills = vec!["pdf-extract".to_owned(), "commit-style".to_owned()];
    let prompt = compose_system_prompt("base", None, &skills);
    assert!(prompt.contains("# Skills"), "{prompt}");
    assert!(prompt.contains("`pdf-extract`"), "{prompt}");
    assert!(prompt.contains("`commit-style`"), "{prompt}");
    assert!(prompt.contains("activate"), "the prompt says how: {prompt}");
    assert!(
        prompt.contains("action: list"),
        "and how to see what each is for: {prompt}"
    );
    assert!(prompt.starts_with("base"), "the base prompt comes first");

    // No skills, no block: a session that has none pays nothing for it.
    assert_eq!(compose_system_prompt("base", None, &[]), "base");
    // And with no base prompt either, the block is still well formed.
    let only_skills = compose_system_prompt("", None, &skills);
    assert!(only_skills.starts_with("# Skills"), "{only_skills}");
    assert!(!only_skills.starts_with('\n'), "{only_skills}");
    assert_eq!(skills_block(&[]), "");
}
#[test]

fn project_instructions_are_bounded_and_appended_to_the_prompt() {
    let dir = std::env::temp_dir().join(format!("norte-instructions-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    assert!(load_project_instructions(&dir).is_none());

    std::fs::write(dir.join(PROJECT_INSTRUCTIONS_FILE), "   \n").expect("write");
    assert!(load_project_instructions(&dir).is_none());

    std::fs::write(dir.join(PROJECT_INSTRUCTIONS_FILE), "Use tabs.\n").expect("write");
    let loaded = load_project_instructions(&dir).expect("instructions");
    assert_eq!(loaded.text, "Use tabs.\n");
    let prompt = compose_system_prompt("base", Some(&loaded), &[]);
    assert!(prompt.starts_with("base\n\n# Project instructions"));
    assert!(prompt.contains("Use tabs."));
    assert_eq!(compose_system_prompt("base", None, &[]), "base");
    assert!(!compose_system_prompt("", Some(&loaded), &[]).starts_with('\n'));

    // A socket is not a regular file, so it is refused instead of read.
    let socket = dir.join("socket");
    let _listener = std::os::unix::net::UnixListener::bind(&socket).expect("socket");
    std::fs::remove_file(dir.join(PROJECT_INSTRUCTIONS_FILE)).expect("remove");
    std::os::unix::fs::symlink(&socket, dir.join(PROJECT_INSTRUCTIONS_FILE)).expect("link");
    assert!(load_project_instructions(&dir).is_none());
    std::fs::remove_file(dir.join(PROJECT_INSTRUCTIONS_FILE)).expect("unlink");

    std::fs::write(
        dir.join(PROJECT_INSTRUCTIONS_FILE),
        "a".repeat(MAX_PROJECT_INSTRUCTIONS_BYTES + 100),
    )
    .expect("write");
    let loaded = load_project_instructions(&dir).expect("instructions");
    assert!(
        loaded
            .text
            .ends_with("[project instructions truncated at 64 KiB]")
    );
    std::fs::remove_dir_all(dir).expect("cleanup");
}
