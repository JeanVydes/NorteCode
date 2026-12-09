//! The optional OS sandbox for the `shell` tool.
//!
//! The sandbox is a [`CommandRunner`] decorator: the tool owns the policy of a
//! call (limits, redaction, audit) and the runner owns where the process runs.
//! Wrapping the runner rather than the executor keeps the audit and the approval
//! on the original command: only the process invocation gains the sandbox.

use std::path::{Path, PathBuf};

#[cfg(any(target_os = "macos", test))]
use std::fmt::Write as _;

use async_trait::async_trait;
use norte_code_protocol::config::SandboxConfig;
use norte_tools::{CommandRunner, LocalRunner, ShellRequest, Spawned};
use tokio::process::Command;

/// Runs a command inside the platform sandbox.
///
/// The inner runner is the local one: a sandboxed command is still a process on
/// this host, it is just started through the sandbox launcher. The terminator is
/// the inner one's, so the process group is ended the same way whether the call
/// was sandboxed or not.
pub(super) struct SandboxRunner {
    inner: LocalRunner,
    workspace: PathBuf,
    network: bool,
    writable: Vec<PathBuf>,
}

impl SandboxRunner {
    /// A runner that sandboxes every command under `workspace`.
    pub(super) fn new(workspace: &Path, config: &SandboxConfig) -> Self {
        let writable = config
            .writable
            .iter()
            .filter_map(|path| {
                let path = if path.is_absolute() {
                    path.clone()
                } else {
                    workspace.join(path)
                };
                std::fs::canonicalize(path).ok()
            })
            .collect();
        Self {
            inner: LocalRunner,
            workspace: workspace.to_path_buf(),
            network: config.network,
            writable,
        }
    }
}

#[async_trait]
impl CommandRunner for SandboxRunner {
    async fn spawn(&self, request: &ShellRequest, command: Command) -> norte::Result<Spawned> {
        // The sandbox is applied to the command the tool built, not rebuilt from
        // the request: the interpreter, the script, the environment and the
        // working directory are the ones the policy already decided on, so the
        // process the sandbox starts is the process an unsandboxed call would
        // have started.
        let sandboxed = sandbox_command(&command, &self.workspace, self.network, &self.writable)
            .map_err(norte::Error::InvalidInput)?;
        self.inner.spawn(request, sandboxed).await
    }
}

/// Rewrites one command so the sandbox launcher runs it.
///
/// The command's program and arguments become the launcher's own arguments, so
/// what runs inside the sandbox is exactly what would have run outside it. The
/// environment and the working directory are the command's too.
pub(super) fn sandbox_command(
    command: &Command,
    workspace: &Path,
    network: bool,
    writable: &[PathBuf],
) -> std::result::Result<Command, String> {
    let original = command.as_std();
    let program = original.get_program().to_string_lossy().into_owned();
    let args = original
        .get_args()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let (launcher, launcher_args) = wrap_command(
        program,
        args,
        original.get_current_dir(),
        workspace,
        network,
        writable,
    )?;
    let mut sandboxed = Command::new(launcher);
    sandboxed.args(launcher_args);
    sandboxed.env_clear();
    for (key, value) in original.get_envs() {
        if let Some(value) = value {
            sandboxed.env(key, value);
        }
    }
    if let Some(directory) = original.get_current_dir() {
        sandboxed.current_dir(directory);
    }
    Ok(sandboxed)
}

/// Wraps a command in the launcher of the platform's sandbox.
fn wrap_command(
    program: String,
    args: Vec<String>,
    cwd: Option<&Path>,
    workspace: &Path,
    network: bool,
    writable: &[PathBuf],
) -> std::result::Result<(String, Vec<String>), String> {
    #[cfg(target_os = "linux")]
    {
        linux_wrap(program, args, cwd, workspace, network, writable)
    }
    #[cfg(target_os = "macos")]
    {
        macos_wrap(program, args, cwd, workspace, network, writable)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = (program, args, cwd, workspace, network, writable);
        Err("the command sandbox needs bubblewrap (Linux) or sandbox-exec (macOS)".to_owned())
    }
}

/// Bubblewrap: a new user/mount/pid/net/ipc/uts/cgroup namespace, a read-only
/// host root, and explicit read-write binds for the workspace and extras.
#[cfg(target_os = "linux")]
fn linux_wrap(
    program: String,
    args: Vec<String>,
    cwd: Option<&Path>,
    workspace: &Path,
    network: bool,
    writable: &[PathBuf],
) -> std::result::Result<(String, Vec<String>), String> {
    let workspace = workspace
        .to_str()
        .ok_or_else(|| "the workspace path is not UTF-8".to_owned())?;
    let mut wrapped = vec![
        "--die-with-parent".to_owned(),
        "--new-session".to_owned(),
        "--unshare-all".to_owned(),
        "--cap-drop".to_owned(),
        "ALL".to_owned(),
        "--ro-bind".to_owned(),
        "/".to_owned(),
        "/".to_owned(),
        "--dev".to_owned(),
        "/dev".to_owned(),
        "--proc".to_owned(),
        "/proc".to_owned(),
        "--tmpfs".to_owned(),
        "/tmp".to_owned(),
        "--bind".to_owned(),
        workspace.to_owned(),
        workspace.to_owned(),
    ];
    if network {
        wrapped.push("--share-net".to_owned());
    }
    for path in writable {
        let path = path
            .to_str()
            .ok_or_else(|| "a writable sandbox path is not UTF-8".to_owned())?;
        if path != workspace {
            wrapped.extend(["--bind".to_owned(), path.to_owned(), path.to_owned()]);
        }
    }
    let cwd = match cwd {
        Some(path) => path
            .to_str()
            .ok_or_else(|| "the command working directory is not UTF-8".to_owned())?,
        None => workspace,
    };
    wrapped.extend(["--chdir".to_owned(), cwd.to_owned(), "--".to_owned()]);
    wrapped.push(program);
    wrapped.extend(args);
    Ok(("bwrap".to_owned(), wrapped))
}

/// The seatbelt policy for macOS: reads stay open, writes are limited to the
/// workspace, the configured extras and the temporary roots, and the network is
/// denied unless it was enabled.
#[cfg(any(target_os = "macos", test))]
pub(super) fn macos_profile(
    workspace: &Path,
    network: bool,
    writable: &[PathBuf],
) -> std::result::Result<String, String> {
    let mut profile = String::from("(version 1)\n(allow default)\n");
    if !network {
        profile.push_str("(deny network*)\n");
    }
    profile.push_str("(deny file-write*)\n(allow file-write*\n");
    let mut roots: Vec<&Path> = vec![workspace];
    roots.extend(writable.iter().map(PathBuf::as_path));
    roots.push(Path::new("/tmp"));
    roots.push(Path::new("/private/tmp"));
    roots.push(Path::new("/dev"));
    for root in roots {
        let path = root
            .to_str()
            .ok_or_else(|| "a sandbox path is not UTF-8".to_owned())?;
        if path.chars().any(char::is_control) {
            return Err("a sandbox path contains a control character".to_owned());
        }
        let escaped = path.replace('\\', "\\\\").replace('"', "\\\"");
        let _ = writeln!(profile, "  (subpath \"{escaped}\")");
    }
    profile.push_str(")\n");
    Ok(profile)
}

/// macOS seatbelt: wraps the command in `sandbox-exec` with [`macos_profile`].
#[cfg(target_os = "macos")]
fn macos_wrap(
    program: String,
    args: Vec<String>,
    cwd: Option<&Path>,
    workspace: &Path,
    network: bool,
    writable: &[PathBuf],
) -> std::result::Result<(String, Vec<String>), String> {
    let _ = cwd;
    let mut wrapped = vec![
        "-p".to_owned(),
        macos_profile(workspace, network, writable)?,
        "--".to_owned(),
        program,
    ];
    wrapped.extend(args);
    Ok(("sandbox-exec".to_owned(), wrapped))
}
