use super::{CliConfig, PromptProtocol};
use std::fs;

#[test]
fn protocol_defaults_to_legacy_and_unknown_values_are_invalid() -> Result<(), super::ConfigError> {
    assert_eq!(CliConfig::default().prompt_protocol, PromptProtocol::Legacy);
    assert_eq!(
        CliConfig::from_json("{}")?.config.prompt_protocol,
        PromptProtocol::Legacy
    );
    for value in [
        r#"{"prompt_protocol":"auto"}"#,
        r#"{"prompt_protocol":null}"#,
        r#"{"prompt_protocol":{"legacy":null}}"#,
        r#"{"prompt_protocol":{"raep2_http_sse_local":null}}"#,
    ] {
        assert!(CliConfig::from_json(value).is_err());
    }
    Ok(())
}

#[test]
fn workspace_cannot_select_or_downgrade_the_users_protocol()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
    fs::create_dir(&dir)?;
    let project = dir.join("project.json");
    let user = dir.join("user.json");
    let pilot = r#"{"prompt_protocol":"raep2_http_sse_local"}"#;
    fs::write(&project, pilot)?;
    let loaded = CliConfig::load(None, Some(&project))?;
    assert_eq!(loaded.config.prompt_protocol, PromptProtocol::Legacy);
    assert_eq!(loaded.warnings, ["prompt_protocol"]);
    fs::write(&user, pilot)?;
    fs::write(
        &project,
        r#"{"prompt_protocol":"legacy","queue_mode":"reject"}"#,
    )?;
    let loaded = CliConfig::load(Some(&user), Some(&project))?;
    assert_eq!(
        loaded.config.prompt_protocol,
        PromptProtocol::Raep2HttpSseLocal
    );
    assert_eq!(loaded.config.queue_mode, "reject");
    assert_eq!(loaded.warnings, ["prompt_protocol"]);
    for replacement in ["[]", "null", r#"[false,true,"legacy"]"#] {
        fs::write(&project, replacement)?;
        assert!(CliConfig::load(Some(&user), Some(&project)).is_err());
    }
    fs::remove_dir_all(dir)?;
    Ok(())
}
