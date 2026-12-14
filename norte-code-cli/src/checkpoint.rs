//! Private, same-device progress for settled HTTP/SSE sessions only.
//! A pending submission is never evidence that the host did not run it.
use hmac::{Hmac, KeyInit, Mac};
use norte_code_config::CliConfig;
use raep_types_v2::{SessionId, StreamPosition};
use sha2::Sha256;
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

const BAD: &str = "unavailable or invalid private session checkpoint";
const PENDING: &str = "prior submission is unsettled; reconcile before continuing";
const LIMIT: usize = 4096;

pub(crate) struct Checkpoint {
    _lock: File,
    file: PathBuf,
    key: Hmac<Sha256>,
    position: Option<StreamPosition>,
    pending: bool,
}

impl Checkpoint {
    pub(crate) fn open(settings: &CliConfig, session: &SessionId) -> Result<Self, &'static str> {
        let base = std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| {
                std::env::var_os("HOME")
                    .map(PathBuf::from)
                    .filter(|p| p.is_absolute())
                    .map(|p| p.join(".local/state"))
            })
            .ok_or(BAD)?;
        Self::open_at(&base, settings, session)
    }

    pub(crate) fn open_at(
        base: &Path,
        settings: &CliConfig,
        session: &SessionId,
    ) -> Result<Self, &'static str> {
        let secret = settings
            .service_auth
            .as_deref()
            .filter(|s| !s.is_empty())
            .ok_or(BAD)?;
        let mut key = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).map_err(|_| BAD)?;
        key.update(b"norte-code/http-sse/checkpoint/v1\0");
        for field in [settings.service_url.as_str(), session.as_str()] {
            key.update(&(field.len() as u64).to_be_bytes());
            key.update(field.as_bytes());
        }
        let name: String = key
            .clone()
            .finalize()
            .into_bytes()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let dir = base.join("norte-code/client-v1");
        let lock = private_lock(&dir, &name)?;
        let file = dir.join(name);
        let mut this = Self {
            _lock: lock,
            file,
            key,
            position: None,
            pending: false,
        };
        if !regular(&this.file)? {
            return Ok(this);
        }
        let mut raw = Vec::new();
        File::open(&this.file)
            .map_err(|_| BAD)?
            .take((LIMIT + 1) as u64)
            .read_to_end(&mut raw)
            .map_err(|_| BAD)?;
        if raw.len() > LIMIT {
            return Err(BAD);
        }
        let (tag, bytes) = raw.split_at_checked(32).ok_or(BAD)?;
        let mut mac = this.key.clone();
        mac.update(bytes);
        mac.verify_slice(tag).map_err(|_| BAD)?;
        this.position = serde_json::from_slice(bytes).map_err(|_| BAD)?;
        if this.position.is_none() {
            return Err(PENDING);
        }
        Ok(this)
    }

    pub(crate) fn position(&self) -> Option<StreamPosition> {
        self.position.clone()
    }

    pub(crate) fn begin(&mut self) -> Result<(), &'static str> {
        if self.pending {
            return Err(PENDING);
        }
        self.persist(None)?;
        self.pending = true;
        Ok(())
    }

    pub(crate) fn save(&mut self, pos: &StreamPosition) -> Result<(), &'static str> {
        if !self.pending
            || self
                .position
                .as_ref()
                .is_some_and(|prev| prev.stream != pos.stream || prev.sequence >= pos.sequence)
        {
            return Err(BAD);
        }
        self.persist(Some(pos))?;
        self.position = Some(pos.clone());
        self.pending = false;
        Ok(())
    }

    fn persist(&self, pos: Option<&StreamPosition>) -> Result<(), &'static str> {
        regular(&self.file)?;
        let bytes = serde_json::to_vec(&pos).map_err(|_| BAD)?;
        let mut mac = self.key.clone();
        mac.update(&bytes);
        let mut sealed = mac.finalize().into_bytes().to_vec();
        sealed.extend_from_slice(&bytes);
        if sealed.len() > LIMIT {
            return Err(BAD);
        }
        norte_code_config::atomic_write_with(&self.file, &sealed, true).map_err(|_| BAD)?;
        #[cfg(unix)]
        File::open(self.file.parent().ok_or(BAD)?)
            .and_then(|d| d.sync_all())
            .map_err(|_| BAD)?;
        Ok(())
    }
}

#[cfg(unix)]
fn private_lock(dir: &Path, name: &str) -> Result<File, &'static str> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
    std::fs::DirBuilder::new()
        .mode(0o700)
        .recursive(true)
        .create(dir)
        .map_err(|_| BAD)?;
    for entry in [dir.parent().ok_or(BAD)?, dir] {
        let meta = std::fs::symlink_metadata(entry).map_err(|_| BAD)?;
        if !meta.is_dir()
            || meta.uid() != rustix::process::geteuid().as_raw()
            || meta.mode() & (if entry == dir { 0o077 } else { 0o022 }) != 0
        {
            return Err(BAD);
        }
    }
    let path = dir.join(format!("{name}.lock"));
    regular(&path)?;
    let lock = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .map_err(|_| BAD)?;
    lock.try_lock().map_err(|_| "session checkpoint is busy")?;
    Ok(lock)
}

#[cfg(not(unix))]
fn private_lock(_: &Path, _: &str) -> Result<File, &'static str> {
    Err("private session checkpoint storage unavailable on this platform")
}

fn regular(path: &Path) -> Result<bool, &'static str> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(_) => return Err(BAD),
    };
    if !meta.is_file() {
        return Err(BAD);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.uid() != rustix::process::geteuid().as_raw()
            || meta.mode() & 0o077 != 0
            || meta.nlink() != 1
        {
            return Err(BAD);
        }
    }
    Ok(true)
}
