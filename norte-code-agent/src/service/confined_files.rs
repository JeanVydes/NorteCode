//! Workspace confinement for the file tools: re-root a path and refuse an escape.
//!
//! Norte's file tools take their bytes from a [`FileSystem`], so where a path
//! lands is a decision of the port and not of the executor. This is the
//! implementation this host hands them, over the [`Workspace`] the protocol
//! tools share: a relative path is joined to the root, an escape is refused
//! after the whole path is resolved, and a FIFO, socket or device is refused by
//! type before anything is opened.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use norte::{Error, Result};
use norte_code_protocol::tools::Workspace;
use norte_tools::files::{FileKind, FileSystem, LocalFileSystem};

/// The file system the file tools of this host read and write through.
pub(super) struct ConfinedFileSystem {
    inner: Arc<dyn FileSystem>,
    workspace: Workspace,
}

impl ConfinedFileSystem {
    /// Wraps `inner` so every path lands under `root`.
    pub(super) fn new(inner: Arc<dyn FileSystem>, root: PathBuf, enforce_root: bool) -> Self {
        Self {
            inner,
            workspace: Workspace::new(root, enforce_root),
        }
    }

    /// The file system of this host, confined to `root`.
    pub(super) fn local(root: PathBuf, enforce_root: bool) -> Self {
        Self::new(Arc::new(LocalFileSystem), root, enforce_root)
    }

    /// Where `path` lands, if it may be named at all.
    fn resolve(&self, path: &Path) -> Result<PathBuf> {
        self.workspace.resolve(path).map_err(|reason| {
            Error::InvalidInput(format!("`{}` cannot be used: {reason}", path.display()))
        })
    }

    /// Where `path` lands, if it may be read or written: a regular file, or one
    /// that does not exist yet.
    ///
    /// The kind is asked of the same file system the bytes come from, so a host
    /// that keeps its files elsewhere is checked against its own tree. What
    /// this cannot promise is that the path still names the same file when the
    /// executor opens it: the resolution and the open are two steps, and a
    /// concurrent change of the tree lands between them. It is a gate on the
    /// paths a tool names, not a sandbox.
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
            .field("root", &self.workspace.root())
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
