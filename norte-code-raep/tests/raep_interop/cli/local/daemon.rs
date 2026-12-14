//! Both processes use the exact same opt-in executable. Never use service
//! discovery, pidfiles, inherited credentials or a background service.
use super::{
    super::super::local::{check_gate, provider_answer},
    Home, PROMPT, REPLY, Result, WAIT, artifact, check_dialogue, check_output, finish,
    local_config, loopback, new_private, prepare, ready,
};
use norte_testing::files_server::Server;
use std::{fs, io::Write, os::unix::fs::PermissionsExt, path::Path, process::Stdio};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

mod operator;

const FOLLOW_UP: (&str, &str) = ("Now name a cold drink.", "Iced hibiscus.");
const READY: &str = "state/ready";
const SNAPSHOT: &str = "config/norte-code/snapshot.json";

#[tokio::test]
#[ignore = "requires the verified local-raep2 norte executable in NORTE_TEST_CLI_BIN"]
async fn real_service_serve_and_prompt_share_one_root() -> Result<()> {
    serve_one(Frontend::Prompt).await
}

#[tokio::test]
#[ignore = "requires /usr/bin/python3 and the local-raep2 executable in NORTE_TEST_CLI_BIN"]
async fn real_service_serve_and_tui_share_one_root() -> Result<()> {
    serve_one(Frontend::Tui).await
}

#[tokio::test]
#[ignore = "requires /usr/bin/python3 and the local-raep2 executable in NORTE_TEST_CLI_BIN"]
async fn real_service_serve_and_tui_continue_one_session() -> Result<()> {
    serve_one(Frontend::Dialogue).await
}

#[derive(Clone, Copy)]
enum Frontend {
    Prompt,
    Tui,
    Dialogue,
}

async fn serve_one(frontend: Frontend) -> Result<()> {
    let binary = artifact("NORTE_TEST_CLI_BIN")?;
    let home = Home::private()?;
    let mut turns = vec![(PROMPT, REPLY)];
    if matches!(frontend, Frontend::Dialogue) {
        turns.push(FOLLOW_UP);
    }
    let model = scripted(&turns);
    let session = prepare(&home, &model.base).await?;
    let snapshot = snapshot(&home)?;
    match frontend {
        Frontend::Prompt => denied_starts(&home, &binary, &snapshot).await?,
        Frontend::Tui | Frontend::Dialogue => {
            serde_json::to_writer(new_private(&home.0.join(SNAPSHOT))?, &snapshot)?;
        }
    }
    assert!(model.recorded().is_empty());

    let mut host = command(&home, &binary, "sqlite").spawn()?;
    let prompt = async {
        let path = timeout(WAIT, ready(&home, &mut host)).await??;
        let origin = loopback(fs::read_to_string(&path)?.trim_end())?;
        assert_eq!(path.symlink_metadata()?.permissions().mode() & 0o777, 0o600);
        timeout(WAIT, check_gate(&origin)).await??;
        assert!(model.recorded().is_empty());
        match frontend {
            Frontend::Prompt => {
                home.configure(&origin)?;
                home.submit(&binary, &session).await
            }
            Frontend::Tui | Frontend::Dialogue => {
                super::super::pty::drive_local(
                    &home,
                    &binary,
                    &session,
                    &origin,
                    turns.get(1).copied(),
                )
                .await?;
                // Ctrl-Q leaves the separately owned, authenticated service live.
                timeout(WAIT, check_gate(&origin)).await?
            }
        }
    }
    .await;
    if host.try_wait()?.is_some() {
        let output = timeout(WAIT, host.wait_with_output()).await??;
        check_output(&output)?;
        let reason = [
            "invalid private local RAEP 2 configuration",
            "invalid private readiness path",
            "local RAEP 2 requires an isolated environment",
            "local RAEP 2 host refused startup",
            "cannot announce local RAEP 2 listener",
            "local RAEP 2 host failed",
        ]
        .into_iter()
        .find(|reason| {
            output
                .stderr
                .windows(reason.len())
                .any(|part| part == reason.as_bytes())
        })
        .unwrap_or("unclassified failure");
        return Err(format!("foreground host exited early: {reason} ({})", output.status).into());
    }
    terminate(&mut host)?;
    finish(host).await?;
    let posts = model.recorded();
    prompt.map_err(|error| format!("{error} ({} fixture provider requests)", posts.len()))?;
    check_dialogue(&home, &session, &posts, &turns).await
}

fn scripted(turns: &[(&str, &str)]) -> Server {
    Server::start(
        turns
            .iter()
            .map(|&(_, reply)| provider_answer(reply))
            .collect(),
    )
}

fn snapshot(home: &Home) -> Result<serde_json::Value> {
    let input = local_config(&home.0)?;
    Ok(serde_json::json!({
        "workspace":home.0.join("work"),
        "session": input.session,
        "owner": input.owner,
        "service_auth": input.bearer.expose(),
        "profile": input.profile,
        "providers":{"providers":input.catalog.providers()},
        "models":{"models":input.catalog.all_models()}
    }))
}

fn command(home: &Home, binary: &Path, backend: &str) -> Command {
    serve(home, binary, backend, &home.0.join("data"))
}

fn serve(home: &Home, binary: &Path, backend: &str, base: &Path) -> Command {
    let mut child = home.command(binary, &home.0.join("config"));
    child
        .args(["service", "serve", "--local-raep2"])
        .arg(home.0.join(SNAPSHOT))
        .args(["--bind", "127.0.0.1:0", "--backend", backend, "--data-dir"])
        .arg(base)
        .env("NORTE_CODE_READY_FILE", home.0.join(READY))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    child
}

async fn refused(mut child: Command, home: &Home) -> Result<()> {
    let output = timeout(WAIT, child.output()).await??;
    check_output(&output)?;
    if output.status.code() != Some(1) || home.0.join(READY).try_exists()? {
        return Err("invalid host invocation was not cleanly refused before READY".into());
    }
    Ok(())
}

async fn denied_starts(home: &Home, binary: &Path, valid: &serde_json::Value) -> Result<()> {
    let file = home.0.join(SNAPSHOT);
    let mut wrong_owner = valid.clone();
    *wrong_owner.get_mut("owner").ok_or("missing owner")? = serde_json::json!("unrelated");
    let mut headers = valid.clone();
    headers
        .pointer_mut("/providers/providers/test/wires/0")
        .and_then(serde_json::Value::as_object_mut)
        .ok_or("missing provider wire")?
        .insert(
            "headers".into(),
            serde_json::json!({"x-invalid":"unexpected"}),
        );
    for changed in [wrong_owner, headers] {
        serde_json::to_writer(new_private(&file)?, &changed)?;
        refused(command(home, binary, "sqlite"), home).await?;
        fs::remove_file(&file)?;
    }
    serde_json::to_writer(new_private(&file)?, valid)?;
    let mut wrong_cwd = command(home, binary, "sqlite");
    wrong_cwd.current_dir(home.0.join("work-other"));
    refused(wrong_cwd, home).await?;
    refused(command(home, binary, "memory"), home).await?;
    // Parent directory remains 0700, and the credential is synthetic.
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644))?;
    refused(command(home, binary, "sqlite"), home).await?;
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600))?;
    let ready = home.0.join(READY);
    new_private(&ready)?.write_all(b"occupied")?;
    let result = timeout(WAIT, command(home, binary, "sqlite").output()).await??;
    check_output(&result)?;
    assert_eq!(result.status.code(), Some(1));
    assert_eq!(fs::read(&ready)?, b"occupied");
    fs::remove_file(ready)?;
    Ok(())
}

fn terminate(host: &mut Child) -> Result<()> {
    // Keep the direct child handle unreaped throughout signal delivery.
    // No PID read from application output or from a file is ever trusted.
    if host.try_wait()?.is_some() {
        return Err("host exited before SIGTERM".into());
    }
    let pid = host
        .id()
        .filter(|pid| *pid > 1)
        .ok_or("missing live child")?;
    let status = std::process::Command::new("/bin/kill")
        .env_clear()
        .arg("-TERM")
        .arg(pid.to_string())
        .status()?;
    if !status.success() {
        return Err("could not stop the test child".into());
    }
    Ok(())
}
