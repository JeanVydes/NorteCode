//! Drives the real offline CLI without loading the user's settings or contacting a service.
use std::{fs, io, path::Path, process::Command};

fn validate(home: &Path, workspace: &Path) -> io::Result<(bool, String)> {
    let output = Command::new(env!("CARGO_BIN_EXE_norte"))
        .env_clear()
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .current_dir(workspace)
        .args(["service", "config", "validate"])
        .output()?;
    Ok((
        output.status.success(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ),
    ))
}

#[test]
fn check_effective_startup_sources_without_writing_files_or_disclosing_configuration()
-> io::Result<()> {
    let root = std::env::temp_dir().join(format!(
        "norte-config-startup-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ));
    fs::create_dir(&root).expect("exclusive fixture");
    let workspace = root.join("project");
    let overlay = workspace.join(".norte-code");
    let directory = root.join("config/norte-code");
    fs::create_dir_all(&overlay).expect("overlay");
    let (ok, first) = validate(&root, &workspace)?;
    assert!(ok && !directory.exists(), "{first}");
    let entries: Vec<_> = fs::read_dir(&root)
        .expect("untouched home")
        .map(|entry| entry.expect("fixture").path())
        .collect();
    assert_eq!(
        entries.as_slice(),
        std::slice::from_ref(&workspace),
        "offline validation must not install a skill, create configuration or write cache files"
    );
    fs::create_dir_all(&directory).expect("sources");
    fs::write(
        directory.join("service.json"),
        r#"{"default_agent":"old","agents":[{"id":"old"}]}"#,
    )
    .expect("host");
    fs::write(overlay.join("service.json"),r#"{"default_agent":"renamed","agents":[{"id":"renamed","system_prompt":"PRIVATE_PROMPT","retry":{"max_attempts":10}}]}"#).expect("project");
    fs::write(
        directory.join("providers.json"),
        r#"{"providers":{"p":{"wires":[{"schema":"openai","api":"https://fixture.invalid"}]}}}"#,
    )
    .expect("providers");
    let models = directory.join("models.json");
    let legacy =
        r#"{"models":[{"id":"m","provider_id":"p","supported_params":["max_tokens","stop"]}]}"#;
    fs::write(&models, legacy).expect("models");
    let (ok, text) = validate(&root, &workspace)?;
    assert!(
        ok && text.contains("renamed")
            && text.contains("catalogue models")
            && !text.contains("PRIVATE_PROMPT"),
        "{text}"
    );
    assert_eq!(fs::read_to_string(&models).expect("unchanged"), legacy);
    fs::write(
        overlay.join("service.json"),
        r#"{"agents":[{"name":"PRIVATE_LABEL"}]}"#,
    )
    .expect("invalid profile");
    let invalid = legacy.replace("max_tokens", "PRIVATE_VALUE");
    fs::write(&models, &invalid).expect("invalid catalogue");
    let (ok, text) = validate(&root, &workspace)?;
    assert!(
        !ok && text.contains("agents[0].id")
            && text.contains("models[0].supported_params[0]")
            && !text.contains("PRIVATE"),
        "{text}"
    );
    assert_eq!(fs::read_to_string(&models).expect("unchanged"), invalid);
    fs::remove_dir_all(root)
}
