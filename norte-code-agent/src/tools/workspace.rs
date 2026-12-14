//! Where a tool may read and write: a workspace root, and whether it is enforced.
//!
//! A path is resolved before it is compared with the root, because a repository
//! can carry `link -> /etc` and the OS follows it after the check. A dangling
//! symlink is refused rather than followed: its target could be outside and
//! would be created there.
//!
//! With the root not enforced, a path is handed through as the caller wrote it,
//! so a host working across repositories can name any file. What stays either
//! way is the special-file refusal: opening a FIFO with no writer blocks a call
//! forever, and that protects the tool, not the filesystem.
//!
//! This is a gate on the paths a tool names, not a sandbox: the `shell` tool can
//! still reach outside the workspace.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

/// What a path names, as far as a tool cares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathKind {
    /// A regular file.
    File,
    /// A directory.
    Directory,
    /// Either a regular file or a directory.
    Any,
}

impl PathKind {
    /// Whether `file_type` is something a tool of this kind can handle.
    fn accepts(self, file_type: std::fs::FileType) -> bool {
        match self {
            Self::File => file_type.is_file(),
            Self::Directory => file_type.is_dir(),
            Self::Any => file_type.is_file() || file_type.is_dir(),
        }
    }

    /// What the model is told it needed.
    fn expected(self) -> &'static str {
        match self {
            Self::File => "regular file",
            Self::Directory => "directory",
            Self::Any => "regular file or directory",
        }
    }
}

/// The confines a path argument meets.
#[derive(Clone, Debug)]
pub struct Workspace {
    root: PathBuf,
    enforce_root: bool,
}

impl Workspace {
    /// A workspace at `root`, which is enforced when `enforce_root` is set.
    #[must_use]
    pub fn new(root: impl Into<PathBuf>, enforce_root: bool) -> Self {
        Self {
            root: root.into(),
            enforce_root,
        }
    }

    /// The root every path lands under.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Where `path` lands, refusing an escape when the root is enforced.
    ///
    /// # Errors
    ///
    /// Returns the reason the model reads when the path escapes the workspace
    /// or cannot be resolved.
    pub fn resolve(&self, path: &Path) -> Result<PathBuf, String> {
        if !self.enforce_root {
            return Ok(path.to_path_buf());
        }
        let joined = if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.root.join(path)
        };
        resolve_inside(&self.root, &joined)
    }

    /// Resolves `path`, then refuses it if it exists and is not `kind`.
    ///
    /// # Errors
    ///
    /// Returns the reason the model reads when the path escapes the workspace
    /// or names a special file.
    pub fn check(&self, path: &Path, kind: PathKind) -> Result<PathBuf, String> {
        let resolved = self.resolve(path)?;
        check_kind(&resolved, kind)?;
        Ok(resolved)
    }
}

/// Refuses a path that exists and is not the kind a tool can handle.
///
/// The check follows symlinks, which the resolution has already confined. Its
/// main job is a FIFO: `read` opens it synchronously, and opening one with no
/// writer blocks forever.
///
/// # Errors
///
/// Returns the reason the model reads when the path is a special file.
pub fn check_kind(path: &Path, kind: PathKind) -> Result<(), String> {
    let metadata = match std::fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("`{}`: {error}", path.display())),
    };
    if kind.accepts(metadata.file_type()) {
        return Ok(());
    }
    Err(format!(
        "`{}` is not a {}; special files such as FIFOs, sockets and devices are refused \
         because they can block a tool indefinitely",
        path.display(),
        kind.expected()
    ))
}

/// Resolves symlinks in the part of `path` that exists, and checks the result
/// against the canonical workspace root.
///
/// A lexical check is not enough: canonicalizing the deepest existing ancestor
/// catches a link that leaves the root, while leaving a not-yet-created file
/// name for a write to create.
///
/// # Errors
///
/// Returns the reason the model reads when the path escapes or cannot be
/// resolved.
pub fn resolve_inside(root: &Path, path: &Path) -> Result<PathBuf, String> {
    let canonical =
        resolve_existing_prefix(path).map_err(|error| format!("`{}`: {error}", path.display()))?;
    if !canonical.starts_with(root) {
        return Err(format!(
            "is outside the workspace root `{}`; use a path inside it",
            root.display()
        ));
    }
    Ok(canonical)
}

/// Canonicalizes the longest existing prefix of `path` and reattaches the
/// missing tail. A dangling symlink is refused rather than followed, because its
/// target could be outside the workspace and would be created there.
fn resolve_existing_prefix(path: &Path) -> io::Result<PathBuf> {
    let mut cursor = path;
    let mut missing: Vec<OsString> = Vec::new();
    loop {
        match std::fs::canonicalize(cursor) {
            Ok(mut canonical) => {
                for component in missing.iter().rev() {
                    canonical.push(component);
                }
                return Ok(canonical);
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                match std::fs::symlink_metadata(cursor) {
                    Ok(metadata) if metadata.file_type().is_symlink() => {
                        return Err(io::Error::other(format!(
                            "{} is a symbolic link whose target does not exist",
                            cursor.display()
                        )));
                    }
                    Ok(_) => {}
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error),
                }
                let Some(name) = cursor.file_name() else {
                    return Err(error);
                };
                missing.push(name.to_os_string());
                let Some(parent) = cursor.parent() else {
                    return Err(error);
                };
                cursor = parent;
            }
            Err(error) => return Err(error),
        }
    }
}
