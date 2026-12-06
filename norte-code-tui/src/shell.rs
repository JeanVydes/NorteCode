//! The arguments a shell call carries, decoded at the wire boundary.

use serde::Deserialize;

/// What a `shell` or `bash` call was asked to run.
#[derive(Clone, Debug, Default, Deserialize)]
#[cfg_attr(test, derive(serde::Serialize))]
pub(crate) struct ShellArgs {
    /// The script, as named by the shell executor.
    pub(crate) script: Option<String>,
    /// A command under either of the common argument names.
    pub(crate) command: Option<String>,
    /// The third spelling some calls use.
    pub(crate) cmd: Option<String>,
}

impl ShellArgs {
    /// The command to show above the console, when the call carries one.
    pub(crate) fn command(&self) -> Option<&str> {
        [&self.script, &self.command, &self.cmd]
            .into_iter()
            .filter_map(Option::as_deref)
            .find(|command| !command.trim().is_empty())
    }
}

#[cfg(test)]
#[path = "../tests/unit/shell.rs"]
mod tests;
