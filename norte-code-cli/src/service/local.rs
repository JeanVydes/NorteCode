//! Foreground local HTTP/SSE. No daemon discovery, environment defaults,
//! project configuration, logging setup or alternate serving path.
pub(super) mod client;
mod provision;
mod snapshot;

use super::ServeArgs;
use norte_code_raep::{local, storage::Backend};
use rustix::fs::{self, AtFlags, Mode, OFlags};
use std::{
    env,
    ffi::OsString,
    fs::File,
    io::{self, Write},
    net::SocketAddr,
    os::unix::fs::MetadataExt,
    path::Path,
};
use tokio::signal::unix::{SignalKind, signal};

type Result<T> = std::result::Result<T, &'static str>;

fn isolated() -> Result<()> {
    // The native model transport can honor system proxy settings. Keep the
    // loopback-only profile closed rather than inheriting an outbound proxy.
    if [
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "http_proxy",
        "https_proxy",
        "all_proxy",
        "NORTE_CODE_BIND",
    ]
    .iter()
    .any(|key| env::var_os(key).is_some())
    {
        return Err("local RAEP 2 requires an isolated environment");
    }
    Ok(())
}

/// Admit a single explicitly configured root. Never forward diagnostics
/// from the parser, transport or host (they can contain private values).
pub(super) async fn run(path: &Path, args: &ServeArgs) -> Result<()> {
    let (Some(bind), Some(Backend::Sqlite), Some(base)) =
        (args.bind, args.backend, args.data_dir.as_deref())
    else {
        return Err("local RAEP 2 requires --bind, --backend sqlite and --data-dir");
    };
    if !bind.ip().is_loopback() || !base.is_absolute() || !path.is_absolute() {
        return Err("expected explicit loopback bind and absolute paths");
    }
    isolated()?;
    let ready = match env::var_os("NORTE_CODE_READY_FILE") {
        Some(target) => {
            Some(Ready::new(Path::new(&target)).map_err(|_| "invalid private readiness path")?)
        }
        None if bind.port() == 0 => return Err("ephemeral bind requires a readiness path"),
        None => None,
    };
    let mut terminate = signal(SignalKind::terminate()).map_err(|_| "cannot receive SIGTERM")?;
    let mut interrupt = signal(SignalKind::interrupt()).map_err(|_| "cannot receive SIGINT")?;
    let server = if args.provision {
        let ready = ready.ok_or("provision requires a private readiness path")?;
        provision::start(path, base, bind, ready).await?
    } else {
        let config = snapshot::load(path, base, bind)
            .map_err(|_| "invalid private local RAEP 2 configuration")?;
        let server = local::open(config)
            .await
            .map_err(|_| "local RAEP 2 host refused startup")?;
        if let Some(ready) = ready
            && server
                .local_addr()
                .and_then(|address| ready.publish(address))
                .is_err()
        {
            let _ = server.shutdown().await;
            return Err("cannot announce local RAEP 2 listener");
        }
        server
    };
    server
        .serve_until(async move {
            tokio::select! {
                _ = terminate.recv() => {}
                _ = interrupt.recv() => {}
            }
        })
        .await
        .map_err(|_| "local RAEP 2 host failed")
}

// The harness supplies a fresh private path for each launch. Publish the
// bound address only, atomically, without replacing even a dangling symlink.
struct Ready {
    path: std::path::PathBuf,
    dir: File,
    name: OsString,
}

impl Ready {
    fn new(path: &Path) -> io::Result<Self> {
        let (dir, name) = snapshot::parent(path)?;
        if !matches!(
            fs::statat(&dir, name, AtFlags::SYMLINK_NOFOLLOW),
            Err(rustix::io::Errno::NOENT)
        ) {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        Ok(Self {
            path: path.to_owned(),
            dir,
            name: name.to_owned(),
        })
    }

    fn publish(self, address: SocketAddr) -> io::Result<()> {
        self.publish_bytes(address.to_string().as_bytes())
    }

    fn publish_bytes(self, bytes: &[u8]) -> io::Result<()> {
        let temp = format!(".norte-ready-{}", std::process::id());
        if self.name == temp.as_str() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut file = File::from(fs::openat(
            &self.dir,
            temp.as_str(),
            OFlags::WRONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::CREATE | OFlags::EXCL,
            Mode::RUSR | Mode::WUSR,
        )?);
        let meta = file.metadata()?;
        if meta.mode() & 0o7777 != 0o600 || meta.nlink() != 1 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        file.write_all(bytes)?;
        file.sync_all()?;
        // The directory must remain private and stable. Never remove a
        // preexisting or substituted entry; no recovery by pathname.
        let held = fs::fstat(&file)?;
        let verify = |name: &std::ffi::OsStr| -> io::Result<()> {
            let named = fs::statat(&self.dir, name, AtFlags::SYMLINK_NOFOLLOW)?;
            if (held.st_dev, held.st_ino) != (named.st_dev, named.st_ino) {
                return Err(io::ErrorKind::InvalidData.into());
            }
            Ok(())
        };
        verify(temp.as_ref())?;
        let linked = fs::linkat(
            &self.dir,
            temp.as_str(),
            &self.dir,
            self.name.as_os_str(),
            AtFlags::empty(),
        );
        verify(temp.as_ref())?;
        fs::unlinkat(&self.dir, temp.as_str(), AtFlags::empty())?;
        linked?;
        verify(&self.name)?;
        if file.metadata()?.nlink() != 1 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        self.dir.sync_all()
    }
}
