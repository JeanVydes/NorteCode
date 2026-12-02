//! The diff an edit made, in whichever layout the user prefers.

use serde::Deserialize;

mod source;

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

/// How a code change is drawn.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum DiffMode {
    /// Changed lines one after another, with context.
    #[default]
    Unified,
    /// Removed and added lines side by side, with context.
    Split,
}

impl DiffMode {
    /// The label shown in the config page.
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Unified => "unified",
            Self::Split => "split",
        }
    }

    /// Read the label the settings page reports.
    pub(crate) fn from_label(label: &str) -> Option<Self> {
        match label {
            "unified" => Some(Self::Unified),
            "split" => Some(Self::Split),
            _ => None,
        }
    }

    /// The next mode in the cycle.
    pub(crate) fn next(self) -> Self {
        match self {
            Self::Unified => Self::Split,
            Self::Split => Self::Unified,
        }
    }
}

/// What one row of the diff contains.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
pub(crate) enum LineKind {
    /// A line around the change.
    Context,
    /// A line before the edit.
    Removed,
    /// A line after the edit.
    Added,
}

/// One row of the diff.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
pub(crate) struct Line {
    /// Whether this line is context, removed or added.
    pub(crate) kind: LineKind,
    /// The text of the line.
    pub(crate) text: String,
    pub(crate) old_number: Option<usize>,
    pub(crate) new_number: Option<usize>,
}

impl Line {
    pub(crate) fn marker(text: &str) -> Self {
        Self::numbered(LineKind::Context, text, None, None)
    }

    fn numbered(
        kind: LineKind,
        text: &str,
        old_number: Option<usize>,
        new_number: Option<usize>,
    ) -> Self {
        let text = if let Some(line) = text.strip_suffix('\n') {
            line.strip_suffix('\r').unwrap_or(line).to_owned()
        } else if kind != LineKind::Context && (old_number.is_some() || new_number.is_some()) {
            format!("{text} ⟨no final newline⟩")
        } else {
            text.to_owned()
        };
        Self {
            kind,
            text,
            old_number,
            new_number,
        }
    }
}

/// The change an edit made, with context when the host sent the source.
#[derive(Clone, Debug, Default, Eq, PartialEq, serde::Serialize)]
pub(crate) struct Diff {
    /// Lines in display order.
    pub(crate) lines: Vec<Line>,
}

const MAX_LINES: usize = 400;

impl Diff {
    /// Build a numbered preview from the host's snapshot. When it cannot be
    /// reconstructed, show the requested fragments without guessing locations.
    pub(crate) fn from_call(source: Option<&str>, arguments: &EditArgs) -> Option<Self> {
        if let Some(lines) = source.and_then(|text| source::preview(text, arguments, MAX_LINES + 1))
        {
            return Self::bounded(lines);
        }
        let mut lines = Vec::new();
        for (old, new, _) in arguments.replacements() {
            let (Some(old), Some(new)) = (old, new) else {
                continue;
            };
            if old == new {
                continue;
            }
            if !lines.is_empty() {
                lines.push(Line::marker("... next replacement ..."));
            }
            for (text, kind) in [(old, LineKind::Removed), (new, LineKind::Added)] {
                lines.extend(
                    text.lines()
                        .take((MAX_LINES + 1).saturating_sub(lines.len()))
                        .map(|line| Line::numbered(kind, line, None, None)),
                );
            }
            if lines.len() > MAX_LINES {
                break;
            }
        }
        Self::bounded(lines)
    }

    fn bounded(mut lines: Vec<Line>) -> Option<Self> {
        if lines.is_empty() {
            return None;
        }
        if lines.len() > MAX_LINES {
            lines.truncate(MAX_LINES - 1);
            lines.push(Line::marker("... diff truncated"));
        }
        Some(Self { lines })
    }

    /// Rows needed inside the code box for a layout.
    pub(crate) fn rows(&self, mode: DiffMode) -> usize {
        match mode {
            DiffMode::Unified => self.lines.len(),
            DiffMode::Split => {
                let mut rows = 0usize;
                let mut index = 0usize;
                while index < self.lines.len() {
                    if self.lines[index].kind == LineKind::Context {
                        rows += 1;
                        index += 1;
                    } else {
                        let start = index;
                        while index < self.lines.len()
                            && self.lines[index].kind != LineKind::Context
                        {
                            index += 1;
                        }
                        let removed = self.lines[start..index]
                            .iter()
                            .filter(|line| line.kind == LineKind::Removed)
                            .count();
                        let added = self.lines[start..index]
                            .iter()
                            .filter(|line| line.kind == LineKind::Added)
                            .count();
                        rows += removed.max(added);
                    }
                }
                rows
            }
        }
    }

    pub(crate) fn number_width(&self) -> usize {
        self.lines
            .iter()
            .flat_map(|line| [line.old_number, line.new_number])
            .flatten()
            .max()
            .map_or(0, |n| n.ilog10() as usize + 1)
    }

    /// The count shown in the box title.
    pub(crate) fn counts(&self) -> (usize, usize) {
        (
            self.lines
                .iter()
                .filter(|line| line.kind == LineKind::Removed)
                .count(),
            self.lines
                .iter()
                .filter(|line| line.kind == LineKind::Added)
                .count(),
        )
    }
}

#[cfg(test)]
#[path = "diff_tests.rs"]
mod tests;
