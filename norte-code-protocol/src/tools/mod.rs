//! The tools that Norte does not ship.
//!
//! `glob` / `list_dir`, `grep`, `todo` and `subagent`. Each tool has its own
//! file; what they share — the output
//! bounds, the escaping every tool result goes through, and the workspace
//! walk — lives here.
//!
//! They follow Norte's conventions: strict arguments, bounded output, failures
//! returned as an error tool result rather than an engine error, and no path may
//! silently escape the workspace through `..`.

#![forbid(unsafe_code)]

mod grep;
mod todo;
mod workspace;

pub use grep::{GrepArgs, GrepTool};
pub use todo::{TodoArgs, TodoItem, TodoState, TodoStatus, TodoTool};
pub use workspace::{PathKind, Workspace, check_kind, resolve_inside};

use std::path::Path;

use crate::skills::validation::escape;

use ignore::{Walk, WalkBuilder};

/// Default cap on search results.
pub const DEFAULT_MAX_RESULTS: usize = 500;
/// Hard cap on search results, whatever the request asks for.
pub const MAX_RESULTS: usize = 2000;
/// Largest file `grep` reads.
pub const MAX_GREP_FILE_BYTES: u64 = 4 * 1024 * 1024;
/// Longest line shown by `grep`.
pub const MAX_LINE_WIDTH: usize = 500;
/// Converts a request cap into a bounded one.
fn cap(requested: Option<usize>, default: usize, ceiling: usize) -> usize {
    requested.unwrap_or(default).clamp(1, ceiling)
}

fn clip_line(line: &str) -> String {
    match line.char_indices().nth(MAX_LINE_WIDTH) {
        Some((end, _)) => format!("{}…", escape(&line[..end])),
        None => escape(line),
    }
}

fn relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .display()
        .to_string()
}

/// Walks `root` with the semantics both search tools document: `.gitignore`
/// applies even when the workspace is not inside a git repository, and hidden
/// files and directories are skipped.
fn walk(root: &Path) -> Walk {
    let mut builder = WalkBuilder::new(root);
    builder.hidden(true).require_git(false);
    builder.build()
}

#[cfg(test)]
#[path = "../../tests/unit/tools/tools.rs"]
mod tests;

#[cfg(test)]
#[path = "../../tests/unit/tools/workspace.rs"]
mod workspace_tests;
