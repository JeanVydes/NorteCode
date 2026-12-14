use super::{Cli, FailureKind, PromptError, Route, failure, load, select};
use clap::Parser;

const PILOT: &str = r#"{"prompt_protocol":"raep2_http_sse_local","service_url":"http://127.0.0.1:18945","service_auth":"test-bearer"}"#;

fn cli(extra: &[&str]) -> Result<Cli, clap::Error> {
    Cli::try_parse_from(
        ["norte", "-p", "hello"]
            .into_iter()
            .chain(extra.iter().copied()),
    )
}

#[test]
fn legacy_tolerates_unrelated_fields_without_guessing_the_binding() -> Result<(), clap::Error> {
    let args = cli(&["--stream"])?;
    for raw in ["{}", r#"{"service_url":0,"service_auth":false}"#] {
        assert!(
            matches!(select(&args, raw), Ok(Route::Legacy { url, token })
            if url == "http://127.0.0.1:8787" && token.is_empty())
        );
    }
    for raw in [
        r#"{"service_url":"http://127.0.0.1:8787","service_auth":"test","diff_style":"unknown"}"#,
        r#"{"prompt_protocol":"legacy","service_auth":"test"}"#,
    ] {
        assert!(matches!(select(&args, raw), Ok(Route::Legacy { token, .. }) if token == "test"));
    }
    Ok(())
}

#[test]
fn user_pilot_pins_a_loopback_endpoint_without_fallback() -> Result<(), clap::Error> {
    let args = cli(&["--session-id", "session_1"])?;
    for url in ["http://127.0.0.1:18945", "http://[::1]:123/"] {
        assert!(
            matches!(select(&args, &PILOT.replace("http://127.0.0.1:18945", url)),
            Ok(Route::Local { session, .. }) if session.as_str() == "session_1")
        );
    }
    for url in [
        "http://127.0.0.1",
        "http://localhost:123",
        "http://127.0.0.1:0",
        "https://127.0.0.1:123",
        "http://192.0.2.1:123",
        "http://127.0.0.1:123/path",
        "http://principal@127.0.0.1:123",
        "http://127.0.0.1:123?token",
    ] {
        let result = select(&args, &PILOT.replace("http://127.0.0.1:18945", url));
        assert!(
            matches!(result, Err(reason) if !reason.contains("test-bearer") && !reason.contains(url))
        );
    }
    for raw in [
        PILOT.replace("raep2_http_sse_local", "auto"),
        PILOT.replace(r#""raep2_http_sse_local""#, "null"),
        PILOT.replace(r#""raep2_http_sse_local""#, r#"{"legacy":null}"#),
        PILOT.replace(
            r#""raep2_http_sse_local""#,
            r#"{"raep2_http_sse_local":null}"#,
        ),
        PILOT.replace("test-bearer", ""),
        PILOT.replace("test-bearer", "bad token"),
        PILOT.replace("service_auth", "unknown"),
        PILOT.replace("service_url", "unknown"),
        PILOT.replace("service_url", r#"service_url":"bad","service_url"#),
        PILOT.replace(
            "prompt_protocol",
            r#"prompt_protocol":"legacy","prompt_protocol"#,
        ),
    ] {
        assert!(select(&args, &raw).is_err());
    }
    Ok(())
}

#[test]
fn pilot_rejects_incompatible_flags_before_any_io() -> Result<(), clap::Error> {
    assert!(select(&cli(&[])?, PILOT).is_err());
    assert!(select(&cli(&["--session-id", ""])?, PILOT).is_err());
    for flags in [
        &["--stream"][..],
        &["--raw"],
        &["--transcript"],
        &["--persists"],
        &["--timeout", "0"],
        &["--agent", "other"],
        &["--review-tools"],
        &["--provider", "provider", "--model", "model"],
        &["--thinking", "auto"],
        &["--force"],
    ] {
        let args = cli(&[&["--session-id", "session_1"][..], flags].concat())?;
        assert!(select(&args, PILOT).is_err());
    }
    assert!(select(&cli(&["--agent-file", "nonexistent"])?, PILOT).is_err());
    Ok(())
}

#[test]
fn ambiguous_submission_is_neither_a_rejection_nor_a_cancellation() {
    let error = failure(PromptError::OutcomeUnknown);
    assert_eq!(error.kind, FailureKind::OutcomeUnknown);
    assert!(error.to_json().contains("outcome_unknown"));
}

#[test]
fn only_missing_user_settings_can_default_to_legacy() -> Result<(), Box<dyn std::error::Error>> {
    use std::{fs, path::Path};
    let args = cli(&["--session-id", "session_1"])?;
    for root in ["", "relative", "."] {
        let path = Path::new(root).join("norte-code").join("cli.json");
        assert!(load(&args, Some(&path)).is_err());
    }
    assert!(matches!(load(&args, None), Ok(Route::Legacy { .. })));
    let dir = std::env::temp_dir()
        .canonicalize()?
        .join(format!("nc-cli-settings-{}", std::process::id()));
    fs::create_dir(&dir)?;
    let path = dir.join("cli.json");
    assert!(matches!(load(&args, Some(&path)), Ok(Route::Legacy { .. })));
    assert!(load(&args, Some(&dir)).is_err());
    for raw in [
        "",
        "{",
        "null",
        "[]",
        r#"{"prompt_protocol":"raep2_http_sse_local","#,
    ] {
        fs::write(&path, raw)?;
        assert!(load(&args, Some(&path)).is_err());
    }
    fs::write(&path, [255])?;
    assert!(load(&args, Some(&path)).is_err());
    fs::write(&path, PILOT)?;
    assert!(matches!(load(&args, Some(&path)), Ok(Route::Local { .. })));
    fs::remove_file(path)?;
    fs::remove_dir(dir)?;
    Ok(())
}
