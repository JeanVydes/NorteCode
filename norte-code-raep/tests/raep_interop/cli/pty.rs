//! Drive the opt-in TUI libtest and executable on isolated HTTP/SSE hosts.
use super::{
    Binding, Home, OpenOptions, OpenOptionsExt, PROMPT, Path, REPLY, Result, SessionId, Tap, run_at,
};
use std::{io::Write, process::Stdio, time::Duration};
use tokio::{io::AsyncWriteExt, process::Child, time::timeout};

#[tokio::test]
#[ignore = "requires /usr/bin/python3 and the verified TUI libtest artifact in NORTE_TEST_TUI_BIN"]
async fn terminal_prompt_survives_one_http_resume() -> Result<()> {
    let binary = super::artifact("NORTE_TEST_TUI_BIN")?;
    let tap = Tap::default();
    run_at(
        Binding::HttpSse,
        async |origin, session| {
            let home = Home::create(origin)?;
            drive(&home, &binary, session, &tap).await?;
            // Check again after the child exited: no late submit or REST fallback.
            let (_, message) = tap.observed(session)?;
            Ok(message)
        },
        |app| tap.install(app),
    )
    .await
}

async fn drive(home: &Home, binary: &Path, session: &SessionId, tap: &Tap) -> Result<()> {
    let config = home.0.join("config");
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(config.join("norte-code/session"))?
        .write_all(session.as_str().as_bytes())?;
    let mut driver = driver(home, binary).stdin(Stdio::piped()).spawn()?;
    // The driver owns the PTY and a shorter deadline to kill and reap libtest.
    if let Ok(result) = timeout(
        Duration::from_secs(23),
        supervise(&mut driver, tap, session),
    )
    .await
    {
        result
    } else {
        driver.kill().await?;
        Err("PTY driver timed out".into())
    }
}

async fn supervise(driver: &mut Child, tap: &Tap, session: &SessionId) -> Result<()> {
    let mut control = driver.stdin.take().ok_or("no PTY control pipe")?;
    let release = tokio::select! {
        status = driver.wait() => {
            return Err(format!("PTY driver stopped before terminal release: {}", status?).into());
        }
        result = tap.wait_for_release() => result,
    };
    let verified = release.and_then(|()| tap.observed(session));
    let requests = tap.requests();
    // Do not permit Ctrl-Q until the terminal ACK and both DELETEs were seen.
    let signal = if verified.is_ok() {
        control.write_all(b"Q").await
    } else {
        Ok(())
    };
    drop(control);
    let status = driver.wait().await?;
    verified?;
    signal?;
    assert_eq!(tap.requests(), requests);
    if !status.success() {
        return Err(format!("PTY driver failed: {status}").into());
    }
    Ok(())
}

fn driver(home: &Home, binary: &Path) -> tokio::process::Command {
    let config = home.0.join("config");
    let mut command = home.command(Path::new("/usr/bin/python3"), &config);
    command
        .env("TERM", "xterm-256color")
        .args(["-I", "-B", "-S", "-X", "utf8", "-c", include_str!("pty.py")])
        .arg(binary)
        .args([PROMPT, REPLY])
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}

/// No fault injection or Tap here. A visible answer proves rendering, not ACK.
pub(super) async fn drive_local(
    home: &Home,
    binary: &Path,
    session: &SessionId,
    origin: &str,
    follow_up: Option<(&str, &str)>,
) -> Result<()> {
    let snapshot = home.0.join("config/norte-code/tui.json");
    serde_json::to_writer(
        super::new_private(&snapshot)?,
        &serde_json::json!({
            "workspace": home.0.join("work"),
            "endpoint": origin,
            "session": session.as_str(),
            "service_auth": super::TOKEN,
        }),
    )?;
    drive_snapshot(home, binary, &snapshot, follow_up).await
}

pub(super) async fn drive_snapshot(
    home: &Home,
    binary: &Path,
    snapshot: &Path,
    follow_up: Option<(&str, &str)>,
) -> Result<()> {
    let mut command = driver(home, binary);
    command.arg(snapshot);
    if let Some((prompt, reply)) = follow_up {
        command.args([prompt, reply]);
    }
    let mut child = command
        .stdin(Stdio::null())
        .stderr(Stdio::inherit())
        .spawn()?;
    let Ok(status) = timeout(Duration::from_secs(23), child.wait()).await else {
        child.kill().await?;
        return Err("local TUI driver timed out".into());
    };
    let status = status?;
    if !status.success() {
        return Err(format!("local TUI driver failed: {status}").into());
    }
    Ok(())
}
