//! The diff an edit made, in whichever layout the user prefers.
//!
//! The rows and both layouts come from
//! [`terminalui::components::diff`](terminalui::components::diff); this module
//! keeps only what is specific to Norte Code: decoding the `edit` tool call
//! and turning it into a diff, plus the choice of layout persisted in the
//! config.

use serde::Deserialize;

mod source;

pub(crate) use terminalui::components::diff::{Diff, DiffMode, Line, LineKind};

/// The arguments an `edit` call carries, decoded at the wire boundary.
#[derive(Clone, Debug, Default, Deserialize)]
pub(crate) struct EditArgs {
    /// The file the call touched.
    pub(crate) path: Option<String>,
    /// The replacements to apply.
    pub(crate) edits: Option<Vec<EditReplacement>>,
    /// A direct replacement, when the call did not use `edits`.
    pub(crate) old_string: Option<String>,
    /// The text replacing `old_string`.
    pub(crate) new_string: Option<String>,
}

/// One replacement inside an `edit` call.
#[derive(Clone, Debug, Default, Deserialize)]
pub(crate) struct EditReplacement {
    /// The text before the change.
    pub(crate) search: Option<String>,
    /// The text after the change.
    pub(crate) replace: Option<String>,
    /// Which occurrence to replace, one-based, when the search is repeated.
    pub(crate) occurrence: Option<usize>,
}

impl EditArgs {
    fn replacements(&self) -> impl Iterator<Item = (Option<&str>, Option<&str>, Option<usize>)> {
        let edits = self.edits.iter().flatten().map(|edit| {
            (
                edit.search.as_deref(),
                edit.replace.as_deref(),
                edit.occurrence,
            )
        });
        edits.chain(self.edits.is_none().then_some((
            self.old_string.as_deref(),
            self.new_string.as_deref(),
            None,
        )))
    }
}

/// Row budget for one edit preview.
const MAX_LINES: usize = 400;

/// Build the preview for an `edit` call. When the host sent the file before
/// the change, the rows carry real line numbers and context; otherwise the
/// requested fragments are shown without guessing where they land.
pub(crate) fn preview(source: Option<&str>, arguments: &EditArgs) -> Option<Diff> {
    if let Some(before) = source {
        let after = source::apply(before, arguments);
        if let Some(after) = after {
            let diff = Diff::between(before, &after, 3, MAX_LINES);
            if !diff.is_empty() || diff.truncated {
                return Some(diff);
            }
        }
    }
    fragment(arguments)
}

/// The requested replacements as rows, without locations.
fn fragment(arguments: &EditArgs) -> Option<Diff> {
    let mut lines = Vec::new();
    for (old, new, _) in arguments.replacements() {
        let (Some(old), Some(new)) = (old, new) else {
            continue;
        };
        if old == new {
            continue;
        }
        if !lines.is_empty() {
            lines.push(Line::marker("⋯ next replacement ⋯"));
        }
        for (text, kind) in [(old, LineKind::Removed), (new, LineKind::Added)] {
            lines.extend(
                text.lines()
                    .take((MAX_LINES + 1).saturating_sub(lines.len()))
                    .map(|line| Line {
                        kind,
                        text: line.to_owned(),
                        old_number: None,
                        new_number: None,
                        changed: Vec::new(),
                    }),
            );
        }
    }
    if lines.is_empty() {
        return None;
    }
    Some(Diff::from_lines(lines, MAX_LINES))
}
#[cfg(test)]
#[path = "diff_tests.rs"]
mod tests;
