//! The CLI and the opt-in host run in different processes. Even the initial
//! root is provisioned in the private cwd: Service reads workspace instructions.
use super::{
    super::local::{config, provider, provision},
    Home, PROMPT, REPLY, Result, SessionId, TOKEN, artifact, check_output, new_private,
};
use crate::local::open;
use std::{
    env, fs,
    io::Write,
    net::{Ipv4Addr, SocketAddrV4},
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    process::Child,
    time::{sleep, timeout},
};

mod daemon;
mod evidence;
use evidence::check_dialogue;

const MODE: &str = "NC_RAEP_LOCAL_FIXTURE";
const DB: &str = "data/norte-code/sessions.db";
const WAIT: Duration = Duration::from_secs(8);
const POLL: Duration = Duration::from_millis(20);

#[tokio::test]
#[ignore = "requires the verified norte executable in NORTE_TEST_CLI_BIN"]
async fn real_cli_reaches_reopened_local_host() -> Result<()> {
    let binary = artifact("NORTE_TEST_CLI_BIN")?;
    let home = Home::private()?;
    let model = provider();
    let session = prepare(&home, &model.base).await?;
    finish(launch(&home, "mismatch_fixture")?).await?;
    assert!(home.0.join("state/mismatch").try_exists()?);
    assert!(!home.0.join("state/ready").try_exists()?);
    assert!(model.recorded().is_empty());
    let mut host = launch(&home, "serve_fixture")?;
    let prompt = async {
        let origin = origin(&timeout(WAIT, ready(&home, &mut host)).await??)?;
        home.configure(&origin)?;
        assert!(model.recorded().is_empty());
        home.submit(&binary, &session).await
    }
    .await;
    new_private(&home.0.join("state/stop"))?;
    finish(host).await?;
    prompt?;
    check_dialogue(&home, &session, &model.recorded(), &[(PROMPT, REPLY)]).await
}

async fn prepare(home: &Home, endpoint: &str) -> Result<SessionId> {
    new_private(&home.0.join("state/provider"))?.write_all(endpoint.as_bytes())?;
    for name in ["work-other", "data/norte-code"] {
        fs::DirBuilder::new()
            .mode(0o700)
            .create(home.0.join(name))?;
    }
    finish(launch(home, "provision_fixture")?).await?;
    for suffix in ["", ".host.lock"] {
        fs::set_permissions(
            home.0.join(format!("{DB}{suffix}")),
            fs::Permissions::from_mode(0o600),
        )?;
    }
    session_id(&home.0)
}

fn workdir(stage: &str) -> &'static str {
    if stage == "mismatch_fixture" {
        "work-other"
    } else {
        "work"
    }
}

fn launch(home: &Home, stage: &str) -> Result<Child> {
    let (_, module) = module_path!()
        .split_once("::")
        .ok_or("missing test module")?;
    Ok(home
        .command(&env::current_exe()?, &home.0.join("config"))
        .args(["--ignored", "--exact"])
        .arg(format!("{module}::{stage}"))
        .arg("--test-threads=1")
        .env(MODE, stage)
        .current_dir(home.0.join(workdir(stage)))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?)
}

async fn finish(child: Child) -> Result<()> {
    let output = timeout(Duration::from_secs(13), child.wait_with_output()).await??;
    check_output(&output)?;
    assert!(output.status.success(), "fixture failed: {}", output.status);
    Ok(())
}

async fn ready(home: &Home, host: &mut Child) -> Result<PathBuf> {
    let path = home.0.join("state/ready");
    while !path.try_exists()? {
        if let Some(status) = host.try_wait()? {
            return Err(format!("host exited before binding: {status}").into());
        }
        sleep(POLL).await;
    }
    Ok(path)
}

fn origin(path: &Path) -> Result<String> {
    let value = fs::read_to_string(path)?;
    loopback(
        value
            .strip_prefix("http://")
            .ok_or("missing local origin")?,
    )
}

fn loopback(value: &str) -> Result<String> {
    let addr: SocketAddrV4 = value.parse()?;
    if *addr.ip() != Ipv4Addr::LOCALHOST || addr.port() == 0 {
        return Err("expected a bound loopback origin".into());
    }
    Ok(format!("http://{addr}"))
}

fn session_id(root: &Path) -> Result<SessionId> {
    Ok(SessionId::new(fs::read_to_string(
        root.join("state/session"),
    )?)?)
}

fn private_root(stage: &str) -> Result<PathBuf> {
    if env::var(MODE).as_deref() != Ok(stage) {
        return Err("launch via the isolated CLI test".into());
    }
    let root = PathBuf::from(env::var_os("HOME").ok_or("missing private home")?);
    let name = root
        .file_name()
        .and_then(|n| n.to_str())
        .and_then(|n| n.strip_prefix("nc-raep-cli-"))
        .ok_or("wrong test home")?;
    uuid::Uuid::parse_str(name)?;
    let meta = root.symlink_metadata()?;
    if !meta.is_dir()
        || meta.permissions().mode() & 0o077 != 0
        || env::current_dir()? != root.join(workdir(stage))
        || env::var_os("XDG_CONFIG_HOME").as_deref() != Some(root.join("config").as_os_str())
    {
        return Err("unisolated child process".into());
    }
    Ok(root)
}

#[tokio::test]
#[ignore = "isolated provisioning subprocess"]
async fn provision_fixture() -> Result<()> {
    if env::var_os(MODE).is_none() {
        return Ok(());
    }
    let root = private_root("provision_fixture")?;
    let db = root.join(DB);
    assert!(!db.try_exists()?);
    let input = Box::pin(provision(&db, &origin(&root.join("state/provider"))?)).await?;
    new_private(&root.join("state/session"))?.write_all(input.session.as_str().as_bytes())?;
    Ok(())
}

fn local_config(root: &Path) -> Result<crate::local::LocalConfig> {
    config(
        &root.join(DB),
        &origin(&root.join("state/provider"))?,
        session_id(root)?,
    )
}

#[tokio::test]
#[ignore = "same root and owner but a different isolated cwd"]
async fn mismatch_fixture() -> Result<()> {
    if env::var_os(MODE).is_none() {
        return Ok(());
    }
    let root = private_root("mismatch_fixture")?;
    let input = local_config(&root)?;
    match Box::pin(open(input)).await {
        Err(error) if error.to_string() == "local workspace mismatch" => {
            new_private(&root.join("state/mismatch"))?;
            Ok(())
        }
        _ => Err("expected a workspace mismatch before serving".into()),
    }
}

#[tokio::test]
#[ignore = "reopen-only local host subprocess"]
async fn serve_fixture() -> Result<()> {
    if env::var_os(MODE).is_none() {
        return Ok(());
    }
    let root = private_root("serve_fixture")?;
    let input = local_config(&root)?;
    let server = Box::pin(open(input)).await?;
    let tmp = root.join("state/writing");
    new_private(&tmp)?.write_all(format!("http://{}", server.local_addr()?).as_bytes())?;
    fs::rename(tmp, root.join("state/ready"))?;
    let stop = root.join("state/stop");
    timeout(
        Duration::from_secs(24),
        server.serve_until(async move {
            while !stop.exists() {
                sleep(POLL).await;
            }
        }),
    )
    .await?
}
