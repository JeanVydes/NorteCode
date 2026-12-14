//! Opt-in binary witness for the HTTP/SSE loopback pilot, not a daemon or WS test.
//! The gate supplies the verified absolute build artifact, never a PATH lookup.
use super::{
    TOKEN,
    consumer::{Binding, PROMPT, REPLY, Result},
    reconnect::Tap,
    run_at,
};
use raep_types_v2::SessionId;
use std::{
    fs::{self, DirBuilder, OpenOptions},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    process::{Output, Stdio},
    time::Duration,
};
use tokio::{io::AsyncWriteExt, process::Command, time::timeout};

mod local;
mod pty;

fn artifact(name: &str) -> Result<PathBuf> {
    let path = std::env::var_os(name)
        .map(PathBuf::from)
        .ok_or("missing test artifact")?;
    if !path.is_absolute() || !path.is_file() {
        return Err("expected an absolute path to the built artifact".into());
    }
    Ok(path)
}

#[tokio::test]
#[ignore = "requires the verified norte executable in NORTE_TEST_CLI_BIN"]
async fn cli_resumes_http_without_resubmitting() -> Result<()> {
    let binary = artifact("NORTE_TEST_CLI_BIN")?;
    let tap = Tap::default();
    run_at(
        Binding::HttpSse,
        async |origin, session| {
            let home = Home::create(origin)?;
            for case in [
                Case::BadFlags(&["--stream"]),
                Case::BadFlags(&["--timeout", "0"]),
                // From work/ this reaches the valid private fixture. The CLI
                // must reject it rather than trust a cwd-relative override.
                Case::BadConfig(Path::new("../config")),
                Case::BadConfig(Path::new("")),
            ] {
                rejected(&home.invoke(&binary, session, case).await?, &tap)?;
            }

            let config = home.0.join("config");
            let path = config.join("norte-code/cli.json");
            let valid = fs::read(&path)?;
            for invalid in [
                br#"{"prompt_protocol":"raep2_http_sse_local","#.as_slice(),
                b"\xff",
            ] {
                fs::write(&path, invalid)?;
                let denied = home
                    .invoke(&binary, session, Case::BadConfig(&config))
                    .await?;
                rejected(&denied, &tap)?;
            }
            fs::write(&path, valid)?;

            home.submit(&binary, session).await?;

            // Only the tap sees the execution and Closed identities. run_at
            // compares that Closed with the single committed turn's head.
            let (_, message) = tap.observed(session)?;
            Ok(message)
        },
        |app| tap.install(app),
    )
    .await
}

fn rejected(denied: &Output, tap: &Tap) -> Result<()> {
    assert_eq!(tap.requests(), 0, "invalid invocation reached the server");
    assert!(!denied.status.success() && denied.stdout.is_empty());
    let failure: serde_json::Value = serde_json::from_slice(&denied.stderr)
        .map_err(|_| "expected a single structured CLI error")?;
    assert_eq!(
        failure.get("kind").and_then(serde_json::Value::as_str),
        Some("configuration")
    );
    Ok(())
}

#[derive(Clone, Copy)]
enum Case<'a> {
    Submit,
    BadFlags(&'a [&'a str]),
    BadConfig(&'a Path),
}

struct Home(PathBuf);

impl Home {
    fn create(origin: &str) -> Result<Self> {
        let home = Self::private()?;
        home.configure(origin)?;
        Ok(home)
    }

    fn private() -> Result<Self> {
        let path = std::env::temp_dir()
            .canonicalize()?
            .join(format!("nc-raep-cli-{}", uuid::Uuid::new_v4()));
        let mut private = DirBuilder::new();
        private.mode(0o700).create(&path)?;
        let home = Self(path);
        for name in [
            "work",
            "config",
            "data",
            "state",
            "cache",
            "runtime",
            "tmp",
            "config/norte-code",
        ] {
            private.create(home.0.join(name))?;
        }
        Ok(home)
    }

    fn configure(&self, origin: &str) -> Result<()> {
        let file = new_private(&self.0.join("config/norte-code/cli.json"))?;
        serde_json::to_writer(
            file,
            &serde_json::json!({
                "prompt_protocol": "raep2_http_sse_local",
                "service_url": origin,
                "service_auth": TOKEN,
                "norte_code_skill": false,
            }),
        )?;
        Ok(())
    }

    async fn submit(&self, binary: &Path, session: &SessionId) -> Result<()> {
        let result = self.invoke(binary, session, Case::Submit).await?;
        assert!(result.status.success(), "prompt failed: {}", result.status);
        if !result.stderr.is_empty() || result.stdout != format!("{REPLY}\n").as_bytes() {
            return Err("unexpected prompt output".into());
        }
        Ok(())
    }

    fn command(&self, binary: &Path, config_home: &Path) -> Command {
        let mut command = Command::new(binary);
        command
            .env_clear()
            .env("HOME", &self.0)
            .env("XDG_CONFIG_HOME", config_home)
            .env("XDG_DATA_HOME", self.0.join("data"))
            .env("XDG_STATE_HOME", self.0.join("state"))
            .env("XDG_CACHE_HOME", self.0.join("cache"))
            .env("XDG_RUNTIME_DIR", self.0.join("runtime"))
            .env("TMPDIR", self.0.join("tmp"))
            .current_dir(self.0.join("work"))
            .kill_on_drop(true);
        command
    }

    async fn invoke(&self, binary: &Path, session: &SessionId, case: Case<'_>) -> Result<Output> {
        // All invalid invocations must fail before the CLI reads stdin.
        let submit = matches!(case, Case::Submit);
        let config = self.0.join("config");
        let (config_home, flags): (&Path, &[&str]) = match case {
            Case::Submit => (&config, &[]),
            Case::BadFlags(args) => (&config, args),
            Case::BadConfig(root) => (root, &[]),
        };
        let mut child = self
            .command(binary, config_home)
            .args(["-p", "-", "--session-id", session.as_str()])
            .args(flags)
            .stdin(if submit {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let output = timeout(Duration::from_secs(8), async move {
            if submit {
                let mut input = child
                    .stdin
                    .take()
                    .ok_or_else(|| std::io::Error::other("missing CLI stdin"))?;
                input.write_all(PROMPT.as_bytes()).await?;
            }
            child.wait_with_output().await
        })
        .await
        .map_err(|_| "CLI subprocess timed out")??;
        check_output(&output)?;
        Ok(output)
    }
}

fn new_private(path: &Path) -> std::io::Result<fs::File> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

fn check_output(output: &Output) -> Result<()> {
    for bytes in [&output.stdout, &output.stderr] {
        if bytes.windows(TOKEN.len()).any(|s| s == TOKEN.as_bytes()) {
            return Err("subprocess exposed the test credential".into());
        }
    }
    Ok(())
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
