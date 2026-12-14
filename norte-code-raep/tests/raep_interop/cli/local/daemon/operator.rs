//! Operator path: no test-only provisioning subprocess or hand-made client file.
use super::{
    super::{super::pty::drive_snapshot, SessionId, TOKEN, config, evidence::check_at},
    FOLLOW_UP, Home, PROMPT, REPLY, Result, SNAPSHOT, WAIT, artifact, check_output, loopback,
    new_private, ready, refused, scripted, serve, terminate,
};
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
};
use tokio::time::timeout;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Client {
    workspace: PathBuf,
    endpoint: String,
    session: SessionId,
    service_auth: String,
}

#[tokio::test]
#[ignore = "requires /usr/bin/python3 and the local-raep2 executable in NORTE_TEST_CLI_BIN"]
async fn real_service_serve_provisions_tui_dialogue() -> Result<()> {
    let binary = artifact("NORTE_TEST_CLI_BIN")?;
    let home = Home::private()?;
    let base = home.0.join("operator");
    fs::DirBuilder::new().mode(0o700).create(&base)?;
    let turns = [(PROMPT, REPLY), FOLLOW_UP];
    let model = scripted(&turns);
    seed(&home, &binary, &base, &model.base).await?;
    assert!(model.recorded().is_empty());
    let mut host = serve(&home, &binary, "sqlite", &base)
        .arg("--provision")
        .spawn()?;
    let ready_path = timeout(WAIT, ready(&home, &mut host)).await??;
    let path = base.join("norte-code/client.json");
    let client = issued(&home, &path, &ready_path)?;
    assert!(model.recorded().is_empty());
    let dialogue = drive_snapshot(&home, &binary, &path, Some(FOLLOW_UP)).await;
    terminate(&mut host)?;
    let output = timeout(WAIT, host.wait_with_output()).await??;
    check_output(&output)?;
    let key = client.service_auth.as_bytes();
    for stream in [&output.stdout, &output.stderr] {
        assert!(!stream.windows(key.len()).any(|part| part == key));
    }
    assert!(output.status.success());
    dialogue?;
    assert!(!home.0.join("data/norte-code").try_exists()?);
    check_at(
        &base,
        &client.session,
        &model.recorded(),
        &turns,
        &client.service_auth,
    )
    .await
}

async fn seed(home: &Home, binary: &Path, base: &Path, endpoint: &str) -> Result<()> {
    let input = config(
        &base.join("norte-code/sessions.db"),
        endpoint,
        SessionId::new("unbound")?,
    )?;
    let valid = serde_json::json!({
        "workspace": home.0.join("work"),
        "owner": input.owner,
        "profile": input.profile,
        "providers": {"providers": input.catalog.providers()},
        "models": {"models": input.catalog.all_models()}
    });
    let file = home.0.join(SNAPSHOT);
    let mut invalid = valid.clone();
    invalid["session"] = serde_json::json!("caller-selected");
    serde_json::to_writer(new_private(&file)?, &invalid)?;
    let mut denied = serve(home, binary, "sqlite", base);
    denied.arg("--provision");
    refused(denied, home).await?;
    assert!(base.read_dir()?.next().is_none());
    fs::remove_file(&file)?;
    serde_json::to_writer(new_private(&file)?, &valid)?;
    Ok(())
}

fn issued(home: &Home, path: &Path, ready_path: &Path) -> Result<Client> {
    let parent = path
        .parent()
        .ok_or("missing private directory")?
        .symlink_metadata()?;
    assert!(parent.is_dir() && parent.mode() & 0o777 == 0o700);
    for file in [path, ready_path] {
        let meta = file.symlink_metadata()?;
        assert!(meta.is_file() && meta.mode() & 0o777 == 0o600 && meta.nlink() == 1);
        assert_eq!(meta.uid(), home.0.metadata()?.uid());
    }
    let origin = loopback(fs::read_to_string(ready_path)?.trim_end())?;
    let client: Client = serde_json::from_slice(&fs::read(path)?)
        .map_err(|_| "invalid provisioned client snapshot")?;
    assert!(client.workspace == home.0.join("work") && client.endpoint == origin);
    assert!(!client.service_auth.trim().is_empty() && client.service_auth != TOKEN);
    assert!(client.session.as_str() != "unbound");
    Ok(client)
}
