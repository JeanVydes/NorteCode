//! Coordination of local terminal clients and service lifecycle.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

#[cfg(unix)]
use rustix::fs::{FlockOperation, flock};

fn state_dir() -> io::Result<PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state")))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no state directory"))?;
    Ok(base.join("norte-code"))
}

fn open_lock(dir: &Path, name: &str) -> io::Result<File> {
    fs::create_dir_all(dir)?;
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join(name))
}

#[cfg(unix)]
fn exclusive(file: &File) -> io::Result<()> {
    flock(file, FlockOperation::LockExclusive).map_err(Into::into)
}

#[cfg(unix)]
fn shared(file: &File) -> io::Result<()> {
    flock(file, FlockOperation::LockShared).map_err(Into::into)
}

#[cfg(unix)]
fn unlock(file: &File) -> io::Result<()> {
    flock(file, FlockOperation::Unlock).map_err(Into::into)
}

#[cfg(unix)]
fn any_clients(file: &File) -> io::Result<bool> {
    match flock(file, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => {
            flock(file, FlockOperation::Unlock)?;
            Ok(false)
        }
        Err(rustix::io::Errno::AGAIN) => Ok(true),
        Err(error) => Err(error.into()),
    }
}

/// One terminal client holds the lock for as long as it runs.
#[cfg(windows)]
fn shared(file: &File) -> io::Result<()> {
    lock(file, true)
}

/// A client that finds the lock free is the only one running.
#[cfg(windows)]
fn any_clients(file: &File) -> io::Result<bool> {
    match lock(file, true) {
        Ok(()) => {
            unlock(file)?;
            Ok(false)
        }
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(true),
        Err(error) => Err(error),
    }
}

/// Takes the gate for the whole startup and shutdown decision.
#[cfg(windows)]
fn exclusive(file: &File) -> io::Result<()> {
    lock(file, false)
}

#[cfg(windows)]
fn unlock(file: &File) -> io::Result<()> {
    lock(file, false)
}

/// Locks one byte of the file, shared or exclusive, waiting when asked.
#[cfg(windows)]
fn lock(file: &File, shared: bool) -> io::Result<()> {
    use std::os::windows::io::AsRawHandle;
    // Overlapped I/O is what lets LockFileEx name a byte range.
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::Storage::FileSystem::{
        LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY, LockFileEx,
    };
    use windows_sys::Win32::System::IO::OVERLAPPED;

    let handle = HANDLE::from(file.as_raw_handle());
    let mut overlapped = OVERLAPPED::default();
    let mut flags = 0;
    if !shared {
        flags |= LOCKFILE_EXCLUSIVE_LOCK;
    }
    if shared {
        flags |= LOCKFILE_FAIL_IMMEDIATELY;
    }
    // SAFETY: the handle is a valid open file for the call's duration, and
    // the overlapped structure outlives it.
    let locked = unsafe { LockFileEx(handle, flags, 0, 1, 0, &mut overlapped) };
    if locked == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Serializes startup and shutdown decisions across local TUI processes.
///
/// # Errors
/// Returns an error if coordination, the terminal, or a lifecycle action fails.
pub fn run_with_lifecycle<P, S>(prepare: P, stop: S) -> io::Result<()>
where
    P: FnOnce(bool) -> io::Result<()>,
    S: FnOnce() -> io::Result<()>,
{
    let path = norte_code_protocol::config::user_cli_path();
    let config = norte_code_protocol::config::CliConfig::load(path.as_deref(), None)
        .map_err(io::Error::other)?
        .config;
    if config.service_type == norte_code_protocol::config::ServiceType::Remote {
        prepare(false)?;
        return crate::app::run().map_err(io::Error::other);
    }
    run_at(
        &state_dir()?,
        prepare,
        || crate::app::run().map_err(io::Error::other),
        stop,
    )
}

fn run_at<P, R, S>(dir: &Path, prepare: P, run: R, stop: S) -> io::Result<()>
where
    P: FnOnce(bool) -> io::Result<()>,
    R: FnOnce() -> io::Result<()>,
    S: FnOnce() -> io::Result<()>,
{
    let gate = open_lock(dir, "tui-lifecycle.lock")?;
    exclusive(&gate)?;
    let clients = open_lock(dir, "tui-clients.lock")?;
    let active = any_clients(&clients)?;
    prepare(active)?;
    shared(&clients)?;
    unlock(&gate)?;
    let result = run();
    exclusive(&gate)?;
    unlock(&clients)?;
    let remaining = any_clients(&clients)?;
    let stopped = if remaining { Ok(()) } else { stop() };
    unlock(&gate)?;
    result.and(stopped)
}

#[cfg(test)]
#[path = "../tests/unit/lifecycle.rs"]
mod tests;
