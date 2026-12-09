//! Workspace confinement for the file tools: re-root a path and refuse an escape.
//!
//! Norte's file tools take their bytes from a [`FileSystem`], so where a path
//! lands is a decision of the port and not of the executor. This is the
//! implementation this host hands them, and it keeps the gate the tools met
//! before the port existed:
//!
//! - A relative path is joined to the workspace root, and a path that resolves
//!   outside it is refused.
//! - The whole path is resolved before it is compared, because a repository can
//!   carry `link -> /etc` and the OS follows it after the check. A dangling
//!   symlink is refused rather than followed: its target could be outside and
//!   would be created there.
//! - A FIFO, socket or device is refused by type before anything is opened:
//!   opening a FIFO with no writer blocks forever, so a tool call could wedge
//!   the turn.
//!
//! It is a gate on the paths a file tool names, not a sandbox: the `shell` tool
//! can still reach outside the workspace.
//!
//! With `tools.confinement.workspace_only` off the path is handed through as
//! the caller wrote it, so a host working across repositories can name any file.
//! The special-file check stays either way: it protects the tool from blocking,
//! not the filesystem from the model.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use norte::{Error, Result};
use norte_tools::files::{FileKind, FileSystem, LocalFileSystem};

use super::workspace::resolve_inside;

/// The file system the file tools of this host read and write through.
pub(super) struct ConfinedFileSystem {
    inner: Arc<dyn FileSystem>,
    root: PathBuf,
    enforce_root: bool,
}

impl ConfinedFileSystem {
    /// Wraps `inner` so every path lands under `root`.
    pub(super) fn new(inner: Arc<dyn FileSystem>, root: PathBuf, enforce_root: bool) -> Self {
        Self {
            inner,
            root,
            enforce_root,
        }
    }

    /// The file system of this host, confined to `root`.
    pub(super) fn local(root: PathBuf, enforce_root: bool) -> Self {
        Self::new(Arc::new(LocalFileSystem), root, enforce_root)
    }

    /// Where `path` lands, if it may be named at all.
    pub(super) fn resolve(&self, path: &Path) -> Result<PathBuf> {
        if !self.enforce_root {
            return Ok(path.to_path_buf());
        }
        let joined = if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.root.join(path)
        };
        resolve_inside(&self.root, &joined).map_err(|reason| {
            Error::InvalidInput(format!("`{}` cannot be used: {reason}", path.display()))
        })
    }

    /// Where `path` lands, if it may be read or written: the resolved path must
    /// be a regular file, or one that does not exist yet.
    async fn checked(&self, path: &Path) -> Result<PathBuf> {
        let path = self.resolve(path)?;
        match self.inner.kind(&path).await? {
            FileKind::File | FileKind::Missing => Ok(path),
            FileKind::Directory => Err(Error::InvalidInput(format!(
                "`{}` is a directory; this tool reads and writes files",
                path.display()
            ))),
            FileKind::Other => Err(Error::InvalidInput(format!(
                "`{}` is not a regular file; special files such as FIFOs, sockets and devices are \
                 refused because they can block a tool indefinitely",
                path.display()
            ))),
        }
    }
}

impl std::fmt::Debug for ConfinedFileSystem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConfinedFileSystem")
            .field("root", &self.root)
            .field("enforce_root", &self.enforce_root)
            .finish_non_exhaustive()
    }
}

#[async_trait]
impl FileSystem for ConfinedFileSystem {
    async fn kind(&self, path: &Path) -> Result<FileKind> {
        self.inner.kind(&self.resolve(path)?).await
    }

    async fn read(&self, path: &Path, max_bytes: usize) -> Result<Vec<u8>> {
        let path = self.checked(path).await?;
        self.inner.read(&path, max_bytes).await
    }

    async fn write(&self, path: &Path, bytes: &[u8]) -> Result<()> {
        let path = self.checked(path).await?;
        self.inner.write(&path, bytes).await
    }

    async fn create(&self, path: &Path, bytes: &[u8]) -> Result<bool> {
        let path = self.checked(path).await?;
        self.inner.create(&path, bytes).await
    }

    async fn missing_parents(&self, path: &Path) -> Result<Vec<PathBuf>> {
        self.inner.missing_parents(&self.resolve(path)?).await
    }
}
