//! One-shot provisioning. The operator owns stable, private directories.
//! Never resume or clean up a partially created deployment by name.
use super::{Ready, snapshot};
use norte_code_config::Agent;
use norte_code_raep::local::{self, LocalServer, ProvisionConfig, Provisioned};
use norte_code_wire::catalog::{Models, Providers};
use raep_types_v2::SubjectId;
use serde::Deserialize;
use std::{
    env, io,
    net::{Ipv4Addr, SocketAddr},
    os::unix::fs::MetadataExt,
    path::{Component, Path, PathBuf},
    sync::Arc,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Seed {
    workspace: PathBuf,
    owner: SubjectId,
    profile: Agent,
    providers: Providers,
    models: Models,
}

const INVALID: io::ErrorKind = io::ErrorKind::InvalidInput;

// Check even missing destinations: a dangling managed symlink may become
// live once provisioning creates the child. Never call data_root here.
fn separate(default: &Path, base: &Path, ready: &Path) -> io::Result<()> {
    let target = default.join("norte-code");
    let child = base.join("norte-code");
    if !default.is_absolute()
        || default.components().any(|p| p == Component::ParentDir)
        || base == default
        || base.starts_with(&target)
        || target.starts_with(&child)
        || ready.starts_with(&target)
        || target.starts_with(ready)
    {
        return Err(INVALID.into());
    }
    let mut prefix = PathBuf::new();
    for component in target.components() {
        prefix.push(component);
        match prefix.symlink_metadata() {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => return Err(INVALID.into()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => break,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn dedicated(base: &Path, ready: &Path) -> io::Result<()> {
    snapshot::private_dir(base)?;
    if base.canonicalize()?.as_os_str() != base.as_os_str() || base.read_dir()?.next().is_some() {
        return Err(INVALID.into());
    }
    let home = env::var_os("HOME").map(PathBuf::from);
    if home.as_deref() == Some(base) {
        return Err(INVALID.into());
    }
    for default in [
        env::var_os("XDG_DATA_HOME").map(PathBuf::from),
        home.map(|h| h.join(".local/share")),
        env::var_os("APPDATA").map(PathBuf::from),
    ]
    .into_iter()
    .flatten()
    {
        separate(&default, base, ready)?;
    }
    Ok(())
}

fn load(
    path: &Path,
    base: &Path,
    bind: SocketAddr,
    ready: &Ready,
) -> io::Result<(ProvisionConfig, PathBuf)> {
    if bind.ip() != Ipv4Addr::LOCALHOST {
        return Err(INVALID.into());
    }
    dedicated(base, &ready.path)?;
    let base_meta = base.metadata()?;
    let ready_meta = ready.dir.metadata()?;
    if base_meta.dev() == ready_meta.dev() && base_meta.ino() == ready_meta.ino() {
        return Err(INVALID.into());
    }
    let seed = snapshot::strict(&snapshot::read_bytes(path)?, |s: &Seed| &s.profile)?;
    snapshot::workspace(&seed.workspace)?;
    if seed.workspace == base {
        return Err(INVALID.into());
    }
    let catalog = snapshot::catalog(seed.providers, seed.models, &seed.profile)?;
    Ok((
        ProvisionConfig {
            bind,
            base: base.to_owned(),
            owner: seed.owner,
            profile: seed.profile,
            catalog: Arc::new(catalog),
        },
        seed.workspace,
    ))
}

pub(super) async fn start(
    path: &Path,
    base: &Path,
    bind: SocketAddr,
    ready: Ready,
) -> super::Result<LocalServer> {
    let (config, workspace) =
        load(path, base, bind, &ready).map_err(|_| "invalid isolated provisioning inputs")?;
    let provisioned = local::provision(config)
        .await
        .map_err(|_| "local provisioning failed")?;
    if publish(base, &workspace, &provisioned, ready).is_err() {
        let _ = provisioned.server.shutdown().await;
        return Err("cannot publish isolated client; do not reuse this deployment");
    }
    Ok(provisioned.server)
}

#[derive(serde::Serialize)]
struct Client<'a> {
    workspace: &'a Path,
    endpoint: &'a str,
    session: &'a raep_types_v2::SessionId,
    service_auth: &'a str,
}

fn publish(base: &Path, workspace: &Path, output: &Provisioned, ready: Ready) -> io::Result<()> {
    let addr = output.server.local_addr()?;
    let endpoint = format!("http://{addr}");
    snapshot::endpoint(&endpoint)?;
    let bytes = serde_json::to_vec(&Client {
        workspace,
        endpoint: &endpoint,
        session: &output.session,
        service_auth: output.bearer.expose(),
    })
    .map_err(|_| INVALID)?;
    let path = base.join("norte-code/client.json");
    Ready::new(&path)?.publish_bytes(&bytes)?;
    // Recheck as the client would, including the single-link invariant.
    if snapshot::read_bytes(&path)? != bytes {
        return Err(INVALID.into());
    }
    ready.publish(addr)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_ambiguous_managed_paths_before_creating_any_child() -> io::Result<()> {
        let root = env::temp_dir()
            .canonicalize()?
            .join(format!("nc-provision-{}", std::process::id()));
        std::fs::create_dir(&root)?;
        let managed = root.join("data");
        let base = root.join("operator");
        let ready = root.join("ready");
        separate(&managed, &base, &ready)?;
        assert!(separate(&managed, &base, &managed.join("norte-code/ready")).is_err());
        assert!(separate(&managed.join("../other"), &base, &ready).is_err());
        std::fs::create_dir(&managed)?;
        std::os::unix::fs::symlink(base.join("norte-code"), managed.join("norte-code"))?;
        assert!(separate(&managed, &base, &ready).is_err());
        assert!(!base.try_exists()?);
        std::fs::remove_dir_all(root)
    }

    #[test]
    fn provisioning_seed_cannot_supply_credentials_or_session() {
        let mut raw = serde_json::json!({
            "workspace":"/private/work","owner":"test-owner","profile":Agent::default(),
            "providers":{"providers":{}},"models":{"models":[]}
        });
        let accepts = |v: &serde_json::Value| {
            snapshot::strict(&serde_json::to_vec(v).expect("fixture"), |s: &Seed| {
                &s.profile
            })
            .is_ok()
        };
        assert!(accepts(&raw));
        for key in ["session", "service_auth", "endpoint"] {
            raw[key] = serde_json::json!("forbidden");
            assert!(!accepts(&raw));
            raw.as_object_mut().expect("seed").remove(key);
        }
    }
}
