//! The tools whose display the interface specialises.

/// None of a private call's payload is available to synthesize a path, target or diff.
pub(crate) fn private_note(arguments: Option<&serde_json::Value>) -> Option<String> {
    arguments
        .is_none_or(serde_json::Value::is_null)
        .then(|| "arguments private".into())
}

/// A tool the transcript renders in a way of its own.
///
/// The interface matched the tool's name in several places (`"edit"`,
/// `"shell" | "bash"`); this is the one place that decides which name is
/// which, so a tool renamed on the host is renamed here once.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ToolKind {
    /// A file edit, shown as a diff.
    Edit,
    /// A command, shown with its console.
    Shell,
    /// Anything else, shown as it comes.
    Other,
}

impl ToolKind {
    /// The kind a tool name names.
    #[must_use]
    pub(crate) fn of(name: &str) -> Self {
        match name {
            "edit" => Self::Edit,
            "shell" | "bash" => Self::Shell,
            _ => Self::Other,
        }
    }

    /// Whether the tool is a command with a console.
    #[must_use]
    pub(crate) fn is_shell(self) -> bool {
        self == Self::Shell
    }

    /// Whether the tool changes a file, so its result may be a diff.
    #[must_use]
    pub(crate) fn is_edit(self) -> bool {
        self == Self::Edit
    }
}

#[cfg(test)]
#[path = "../tests/unit/tool_kind.rs"]
mod tests;
