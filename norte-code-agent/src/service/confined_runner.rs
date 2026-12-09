//! Workspace confinement for the shell's working directory.
//!
//! The shell's `cwd` is the one path argument it carries, and the tool decides
//! where the process runs through its [`CommandRunner`]. This decorator is that
//! confine on the port: the command's working directory is re-rooted and
//! checked before the process starts, and the sandbox (when it is enabled) is
//! the inner runner, so the two compose in one order and a call meets both.
//!
//! It is a gate on the path the call names, not a sandbox: a script can still
//! `cd` anywhere once it runs.

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use norte_code_protocol::tools::{PathKind, Workspace};
use norte_tools::{CommandRunner, ShellRequest, Spawned};
use tokio::process::Command;

/// Runs a command only when its working directory is inside the workspace.
pub(super) struct ConfinedRunner {
    inner: Arc<dyn CommandRunner>,
    workspace: Workspace,
}

impl ConfinedRunner {
    /// A runner that confines the working directory to `root`, over `inner`.
    pub(super) fn new(inner: Arc<dyn CommandRunner>, root: PathBuf, enforce_root: bool) -> Self {
        Self {
            inner,
            workspace: Workspace::new(root, enforce_root),
        }
    }
}

#[async_trait]
impl CommandRunner for ConfinedRunner {
    async fn spawn(&self, request: &ShellRequest, mut command: Command) -> norte::Result<Spawned> {
        if let Some(cwd) = request.cwd.as_deref() {
            let resolved = self
                .workspace
                .check(cwd, PathKind::Directory)
                .map_err(norte::Error::InvalidInput)?;
            command.current_dir(resolved);
        }
        self.inner.spawn(request, command).await
    }
}
