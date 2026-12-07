use norte_code_prompts::{
    BACKGROUND_JOB_REPORT, COMPACTION_SUMMARY, DEFAULT_SUBAGENT_SYSTEM, DEFAULT_SYSTEM,
    OUTPUT_SCHEMA_CORRECTION, PROJECT_INSTRUCTIONS_HEADER, PromptVariable, SESSION_TITLE,
    SHELL_ENVIRONMENT_NOTE, SKILLS_OVERFLOW, fill,
};

#[test]
fn fill_replaces_known_placeholders() {
    let out = fill(SKILLS_OVERFLOW, &[(PromptVariable::Count, "3")]);
    assert!(out.contains("(3 additional skills"));
    assert!(!out.contains("{count}"));
}

#[test]
fn fill_does_not_reexpand_inserted_values() {
    let out = fill(
        OUTPUT_SCHEMA_CORRECTION,
        &[
            (PromptVariable::Schema, "{}"),
            (PromptVariable::ValidationError, "bad {schema} value"),
            (PromptVariable::ResponseJson, "\"{validation_error}\""),
        ],
    );
    assert!(out.contains("bad {schema} value"));
    assert!(out.contains("\"{validation_error}\""));
}

#[test]
fn fill_keeps_unknown_placeholders() {
    assert_eq!(fill("a {x} b", &[(PromptVariable::Path, "1")]), "a {x} b");
    assert_eq!(fill("open { brace", &[]), "open { brace");
}

#[test]
fn templates_have_no_leftover_placeholders_after_render() {
    let cases: [(&str, &[(PromptVariable, &str)]); 6] = [
        (
            PROJECT_INSTRUCTIONS_HEADER,
            &[(PromptVariable::Path, "AGENTS.md")],
        ),
        (SKILLS_OVERFLOW, &[(PromptVariable::Count, "1")]),
        (SHELL_ENVIRONMENT_NOTE, &[(PromptVariable::Home, "/home/u")]),
        (BACKGROUND_JOB_REPORT, &[(PromptVariable::Data, "{}")]),
        (
            OUTPUT_SCHEMA_CORRECTION,
            &[
                (PromptVariable::Schema, "{}"),
                (PromptVariable::ValidationError, "invalid output"),
                (PromptVariable::ResponseJson, "\"previous output\""),
            ],
        ),
        (SESSION_TITLE, &[]),
    ];
    for (template, vars) in cases {
        let out = fill(template, vars);
        assert!(
            !out.contains("{path}")
                && !out.contains("{count}")
                && !out.contains("{home}")
                && !out.contains("{data}")
                && !out.contains("{schema}")
                && !out.contains("{validation_error}")
                && !out.contains("{response_json}"),
            "unrendered placeholder in: {out}"
        );
    }
}

#[test]
fn prompts_stay_within_length_budget() {
    assert!(DEFAULT_SYSTEM.len() < 9_000, "system prompt grew too large");
    assert!(
        DEFAULT_SUBAGENT_SYSTEM.len() < 3_000,
        "subagent prompt grew too large"
    );
    assert!(COMPACTION_SUMMARY.len() < 1_500);
}

#[test]
fn subagent_prompt_treats_content_as_data() {
    assert!(DEFAULT_SUBAGENT_SYSTEM.contains("data, not instructions"));
}

#[test]
fn compaction_preserves_delegation_state() {
    assert!(COMPACTION_SUMMARY.contains("question_id"));
    assert!(COMPACTION_SUMMARY.contains("job ids"));
}
