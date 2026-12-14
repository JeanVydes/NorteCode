//! The actual foreground daemon and CLI under a fresh, private HOME.
use super::Result;
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::Read,
    net::SocketAddr,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::PathBuf,
    process::Stdio,
    time::Duration,
};
use tokio::{
    process::{Child, Command},
    time::{sleep, timeout},
};

// Open the real CLI receipt at the fixture root without changing global env.
#[path = "../../src/checkpoint.rs"]
#[allow(dead_code)]
mod checkpoint;

pub(super) struct Home(PathBuf);
impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn random() -> Result<String> {
    let mut bytes = [0u8; 32];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes
        .into_iter()
        .map(|n| char::from(b'a'.saturating_add(n % 26)))
        .collect())
}
impl Home {
    pub(super) fn new(provider: SocketAddr, config: &Value) -> Result<Self> {
        assert!(provider.ip().is_loopback());
        let root = std::env::temp_dir()
            .canonicalize()?
            .join(format!("nc-review-{}", random()?));
        fs::DirBuilder::new().mode(0o700).create(&root)?;
        let home = Self(root);
        for dir in ["work", "config/norte-code", "data", "state", "cache"] {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(home.0.join(dir))?;
        }
        home.save("service", config)?;
        home.save("providers",&json!({"providers":{"fixture":{"name":"Fixture","environment_keys":[],
            "wires":[{"api":format!("http://{provider}/v1"),"schema":"openai","auth":"disabled"}]}}}))?;
        home.save("models",&json!({"models":[{"id":"replayed","provider_id":"fixture","name":"Replay",
            "limit":{"context":32000,"output":2048},"modalities":{"input":["text"],"output":["text"]},
            "supported_params":["tools","max_output_tokens"]}]}))?;
        Ok(home)
    }
    pub(super) fn work(&self) -> PathBuf {
        self.0.join("work")
    }
    pub(super) fn plugin_dir(&self) -> PathBuf {
        self.0.join(".config/norte-code/plugins")
    }

    fn save(&self, name: &str, value: &Value) -> Result<()> {
        let file = File::options()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(self.0.join(format!("config/norte-code/{name}.json")))?;
        serde_json::to_writer(file, value)?;
        Ok(())
    }
    pub(super) fn command(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_norte"));
        cmd.env_clear()
            .current_dir(self.work())
            .env("HOME", &self.0)
            .env("PATH", "/usr/bin:/bin")
            .env("NO_PROXY", "127.0.0.1")
            .env("TOKIO_WORKER_THREADS", "2")
            .kill_on_drop(true)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        for name in ["config", "data", "state", "cache"] {
            cmd.env(
                format!("XDG_{}_HOME", name.to_uppercase()),
                self.0.join(name),
            );
        }
        cmd
    }
    pub(super) async fn start(&self) -> Result<Child> {
        let ready = self.0.join("state/ready");
        let token = random()?;
        let mut daemon = self
            .command()
            .args([
                "service",
                "serve",
                "--bind",
                "127.0.0.1:0",
                "--backend",
                "sqlite",
                "--data-dir",
            ])
            .arg(self.0.join("data"))
            .env("NORTE_CODE_AUTH_TOKEN", &token)
            .env("NORTE_CODE_READY_FILE", &ready)
            .spawn()?;
        while !ready.try_exists()? {
            if daemon.try_wait()?.is_some() {
                return Err("managed daemon exited before ready".into());
            }
            sleep(Duration::from_millis(20)).await;
        }
        let addr: SocketAddr = fs::read_to_string(ready)?.trim().parse()?;
        assert!(addr.ip().is_loopback() && addr.port() != 0);
        self.save(
            "cli",
            &json!({"service_url":format!("http://{addr}"),"service_auth":token,
            "agent_id":"norte-code","service_type":"remote"}),
        )?;
        Ok(daemon)
    }
    pub(super) fn endpoint(&self) -> Result<raep_net::Endpoint> {
        let settings: Value =
            serde_json::from_reader(File::open(self.0.join("config/norte-code/cli.json"))?)?;
        raep_net::Endpoint::new(
            settings["service_url"]
                .as_str()
                .ok_or("missing fixture origin")?,
            settings["service_auth"]
                .as_str()
                .ok_or("missing fixture bearer")?,
        )
        .map_err(|_| "invalid fixture endpoint".into())
    }

    pub(super) fn confirmed_position(
        &self,
        session: &raep_types_v2::SessionId,
    ) -> Result<raep_types_v2::StreamPosition> {
        let path = self.0.join("config/norte-code/cli.json");
        let settings = norte_code_config::CliConfig::load(Some(&path), None)?.config;
        let checkpoint =
            checkpoint::Checkpoint::open_at(&self.0.join("state"), &settings, session)?;
        checkpoint
            .position()
            .ok_or_else(|| "no confirmed CLI checkpoint".into())
    }

    // Same authenticated principal and daemon, but no copied state, data or cache.
    pub(super) async fn expect_replay_gap(&self, fresh: &Self, session: &str) -> Result<()> {
        let settings: Value =
            serde_json::from_reader(File::open(self.0.join("config/norte-code/cli.json"))?)?;
        fresh.save("cli", &settings)?;
        let mut rejected = fresh.command();
        rejected
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .args([
                "--session-id",
                session,
                "-a",
                "norte-code",
                "--timeout",
                "12",
                "-p",
                "must not resubmit",
            ]);
        let out = timeout(Duration::from_secs(18), rejected.output()).await??;
        assert!(!out.status.success() && out.stdout.is_empty());
        let failure: Value = serde_json::from_slice(&out.stderr)?;
        assert_eq!(failure["kind"], "replay_unavailable");
        assert_eq!(failure["session"], session);
        Ok(())
    }

    pub(super) async fn resume_prompt(
        &self,
        session: &str,
        input: &str,
        expected: &str,
    ) -> Result<()> {
        // Neither a cross-profile request nor an absent session may submit.
        // The model witness rejects any additional interactive request.
        for (agent, key, expected_error) in [
            ("another-profile", session, "agent_mismatch"),
            ("norte-code", "missing-session", "attach"),
        ] {
            let mut rejected = self.command();
            rejected
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .args([
                    "--session-id",
                    key,
                    "-a",
                    agent,
                    "--timeout",
                    "12",
                    "-p",
                    "must not submit",
                ]);
            let out = timeout(Duration::from_secs(18), rejected.output()).await??;
            assert!(!out.status.success() && out.stdout.is_empty());
            let failure: Value = serde_json::from_slice(&out.stderr)?;
            assert_eq!(failure["kind"], expected_error);
        }
        let mut cmd = self.command();
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).args([
            "--session-id",
            session,
            "-a",
            "norte-code",
            "--timeout",
            "12",
            "-p",
            input,
        ]);
        let out = timeout(Duration::from_secs(18), cmd.output()).await??;
        assert!(
            out.status.success(),
            "CLI resume failed: {}: {}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(std::str::from_utf8(&out.stdout)?.trim_end(), expected);
        for line in std::str::from_utf8(&out.stderr)?.lines() {
            if let Ok(row) = serde_json::from_str::<Value>(line) {
                assert!(
                    row.get("session").is_none(),
                    "unexpected new session receipt"
                );
            }
        }
        Ok(())
    }

    pub(super) async fn prompt(&self, agent: &str, input: &str, expected: &str) -> Result<String> {
        let mut cmd = self.command();
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).args([
            "--persists",
            "-a",
            agent,
            "--timeout",
            "12",
            "-p",
            input,
        ]);
        let out = timeout(Duration::from_secs(18), cmd.output()).await??;
        assert!(
            out.status.success(),
            "CLI failed for {agent}: {}",
            out.status
        );
        assert_eq!(std::str::from_utf8(&out.stdout)?.trim_end(), expected);
        let session = std::str::from_utf8(&out.stderr)?
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter_map(|row| row.get("session")?.as_str().map(str::to_owned))
            .collect::<Vec<_>>();
        let [key] = session.as_slice() else {
            return Err("expected a single creation receipt".into());
        };
        assert_ne!(key, "");
        Ok(key.clone())
    }
}
pub(super) async fn stop(mut daemon: Child) -> Result<()> {
    let id = daemon.id().ok_or("daemon exited unexpectedly")?;
    let sent = Command::new("/bin/kill")
        .env_clear()
        .arg("-TERM")
        .arg(id.to_string())
        .status()
        .await?;
    assert!(
        sent.success()
            && timeout(Duration::from_secs(12), daemon.wait())
                .await??
                .success()
    );
    Ok(())
}
