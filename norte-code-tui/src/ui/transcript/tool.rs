//! How one tool row is sized and painted: header cells, body rows, affordances.
//!
//! Height and paint both read the same [`ToolLayout`], so what the transcript
//! measures is exactly what it draws and what the mouse hit-tests.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use terminalui::Theme;
use terminalui::components::console::Console;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use super::{SPINNER_FRAMES, ToolState};

/// Columns a tool header gives up before its name and status glyph.
const HEADER_LEAD: u16 = 2;
/// Gap between the name and whatever follows it.
const NAME_GAP: u16 = 2;
/// Narrowest target worth a column of its own.
const MIN_TARGET: u16 = 6;
/// A tab advances to the next stop of this many columns.
const TAB_STOP: usize = 4;
/// The hint a running, backgroundable call shows: how to let it go.
const DETACH_HINT: &str = "^G background";

/// What a tool header shows, independent of where it is painted.
pub(super) struct ToolHeader<'a> {
    pub(super) name: &'a str,
    pub(super) target: Option<&'a str>,
    pub(super) state: ToolState,
    /// Counts or cost, shown only while the details are closed.
    pub(super) meta: Option<&'a str>,
    /// Whether the body is open.
    pub(super) expanded: bool,
    /// Whether the row has anything to open.
    pub(super) useful: bool,
    /// Whether Ctrl-G can still let this call go, so the row says how.
    pub(super) backgroundable: bool,
    /// Animation frame for a running spinner.
    pub(super) frame: usize,
}

/// The body a tool row paints under its header: an edit's diff and the text
/// the call returned. Output and error stay separate so a failure keeps both
/// inspectable, each in its own colour.
#[derive(Default)]
pub(super) struct ToolBody<'a> {
    pub(super) diff: Option<&'a crate::diff::Diff>,
    pub(super) output: Option<String>,
    pub(super) error: Option<String>,
}

impl ToolBody<'_> {
    pub(super) fn is_empty(&self) -> bool {
        self.diff.is_none() && self.output.is_none() && self.error.is_none()
    }
}

/// Whether a tool row has anything to open, whether or not it is open now.
pub(super) fn has_body(
    diff: Option<&crate::diff::Diff>,
    output: Option<&str>,
    error: Option<&str>,
    console: Option<&Console>,
) -> bool {
    diff.is_some() || output.is_some() || error.is_some() || console.is_some()
}

/// What an open tool row shows under its header. A closed row shows nothing;
/// an open one shows its diff and every text it returned, error included.
pub(super) fn tool_body<'a>(
    diff: Option<&'a crate::diff::Diff>,
    output: Option<&str>,
    error: Option<&str>,
    expanded: bool,
) -> ToolBody<'a> {
    if !expanded {
        return ToolBody::default();
    }
    ToolBody {
        diff,
        output: output.map(str::to_owned),
        error: error.map(str::to_owned),
    }
}

/// One tool row's cell budget and body rows, shared by height and paint.
pub(super) struct ToolLayout {
    marker: Option<&'static str>,
    target_width: u16,
    meta_width: u16,
    command_rows: u16,
    diff_rows: u16,
    output_rows: u16,
    error_rows: u16,
}

impl ToolLayout {
    pub(super) fn new(
        width: u16,
        header: &ToolHeader<'_>,
        body: &ToolBody<'_>,
        command: Option<&str>,
        diff_mode: crate::diff::DiffMode,
    ) -> Self {
        let marker = header
            .useful
            .then_some(if header.expanded { "[-]" } else { "[+]" });
        let marker_width = marker.map_or(0, |_| HeaderCells::MARKER);
        // The meta column yields first: it is the least important cell.
        let meta = header.meta.filter(|_| !header.expanded).unwrap_or_default();
        let meta_width = if meta.is_empty() {
            0
        } else {
            cell_width(meta).saturating_add(HeaderCells::GAP)
        };
        let name_width = cell_width(header.name);
        let inner = width.saturating_sub(HEADER_LEAD);
        let spare = inner
            .saturating_sub(name_width)
            .saturating_sub(marker_width)
            .saturating_sub(NAME_GAP);
        let meta_width = meta_width.min(spare);
        let target_width =
            if header.target.is_some() && spare.saturating_sub(meta_width) >= MIN_TARGET {
                spare.saturating_sub(meta_width)
            } else {
                0
            };
        let text_width = usize::from(width.saturating_sub(4).max(1));
        let rows =
            |text: &str| u16::try_from(wrap_preserving(text, text_width).len()).unwrap_or(u16::MAX);
        Self {
            marker,
            target_width,
            meta_width,
            command_rows: command.map_or(0, |command| rows(&command_line(command))),
            diff_rows: body.diff.map_or(0, |diff| {
                u16::try_from(diff.rows(diff_mode) + 2).unwrap_or(u16::MAX)
            }),
            output_rows: body.output.as_deref().map_or(0, rows),
            error_rows: body.error.as_deref().map_or(0, rows),
        }
    }

    /// Rows spent on the body, command line included.
    pub(super) fn body_rows(&self) -> u16 {
        self.command_rows
            .saturating_add(self.diff_rows)
            .saturating_add(self.output_rows)
            .saturating_add(self.error_rows)
    }

    /// Rows from the header down, plus the closing gap.
    pub(super) fn height(&self) -> u16 {
        self.body_rows().saturating_add(2)
    }

    fn cells(&self) -> HeaderCells {
        HeaderCells {
            marker: self.marker.map_or(0, |_| HeaderCells::MARKER),
            meta: self.meta_width,
            target: self.target_width,
        }
    }
}

fn cell_width(text: &str) -> u16 {
    u16::try_from(UnicodeWidthStr::width(text)).unwrap_or(u16::MAX)
}

/// The command line a shell tool shows in its body. Layout and paint must
/// agree on it, prefix included, or heights drift from what is drawn.
fn command_line(command: &str) -> String {
    format!("$ {command}")
}

/// Where a tool row is painted and with what: the shared context every part
/// of the row needs.
pub(super) struct ToolPaint<'a> {
    pub(super) clip: u16,
    pub(super) diff_mode: crate::diff::DiffMode,
    /// Path shown on a diff's frame.
    pub(super) diff_path: &'a str,
    pub(super) theme: &'a Theme,
}

pub(super) fn paint_tool(
    buf: &mut Buffer,
    area: Rect,
    header: &ToolHeader<'_>,
    body: &ToolBody<'_>,
    command: Option<&str>,
    layout: &ToolLayout,
    paint: &ToolPaint<'_>,
) {
    let ToolPaint {
        clip,
        diff_mode,
        diff_path,
        theme,
    } = *paint;
    let (mark, mark_color) = match header.state {
        ToolState::Done => ("✓", theme.success),
        ToolState::Running => (
            SPINNER_FRAMES[header.frame % SPINNER_FRAMES.len()],
            theme.accent,
        ),
        ToolState::Failed => ("!", theme.destructive),
        ToolState::Interrupted => ("-", theme.muted),
        ToolState::Detached => ("…", theme.accent),
    };
    paint_header(buf, area, (mark, mark_color), header, layout, clip, theme);
    let mut y = area.y.saturating_add(1);
    let body_area = Rect {
        x: area.x.saturating_add(2),
        width: area.width.saturating_sub(4),
        height: 0,
        ..area
    };
    if let Some(command) = command {
        paint_wrapped(
            buf,
            Rect {
                y,
                height: layout.command_rows,
                ..body_area
            },
            &command_line(command),
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
            clip,
        );
        y = y.saturating_add(layout.command_rows);
    }
    if let Some(diff) = body.diff {
        // The frame owns the whole row width; only its top edge moves below
        // a command line.
        let framed = Rect {
            y,
            height: layout
                .diff_rows
                .min(area.height.saturating_sub(y.saturating_sub(area.y))),
            ..area
        };
        super::paint_diff(buf, framed, diff, diff_mode, diff_path, clip, theme);
        y = y.saturating_add(layout.diff_rows);
    }
    if let Some(text) = body.output.as_deref() {
        paint_wrapped(
            buf,
            Rect {
                y,
                height: layout.output_rows,
                ..body_area
            },
            text,
            Style::default().fg(theme.foreground),
            clip,
        );
        y = y.saturating_add(layout.output_rows);
    }
    if let Some(text) = body.error.as_deref() {
        paint_wrapped(
            buf,
            Rect {
                y,
                height: layout.error_rows,
                ..body_area
            },
            text,
            Style::default().fg(theme.destructive),
            clip,
        );
    }
}

/// Soft-wrap keeping each logical line's leading indentation, inner runs of
/// spaces and tabs. A tab expands to the next [`TAB_STOP`] column.
pub(super) fn wrap_preserving(text: &str, width: usize) -> Vec<String> {
    if width == 0 {
        return Vec::new();
    }
    let mut lines = Vec::new();
    for logical in text.split('\n') {
        let logical = logical.strip_suffix('\r').unwrap_or(logical);
        let mut current = String::new();
        let mut cells = 0_usize;
        for character in logical.chars() {
            let size = if character == '\t' {
                TAB_STOP - cells % TAB_STOP
            } else {
                UnicodeWidthChar::width(character).unwrap_or(0)
            };
            if cells + size > width && !current.is_empty() {
                lines.push(std::mem::take(&mut current));
                cells = 0;
            }
            if character == '\t' {
                let size = TAB_STOP - cells % TAB_STOP;
                current.push(' ');
                cells += 1;
                for _ in 1..size {
                    if cells >= width {
                        break;
                    }
                    current.push(' ');
                    cells += 1;
                }
            } else {
                current.push(character);
                cells += size;
            }
        }
        lines.push(current);
    }
    lines
}

fn paint_wrapped(buf: &mut Buffer, area: Rect, text: &str, style: Style, clip: u16) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    for (index, line) in wrap_preserving(text, usize::from(area.width))
        .iter()
        .enumerate()
    {
        let y = area
            .y
            .saturating_add(u16::try_from(index).unwrap_or(u16::MAX));
        if y >= clip || y >= area.y.saturating_add(area.height) {
            break;
        }
        buf.set_stringn(area.x, y, line, usize::from(area.width), style);
    }
}

impl ToolState {
    fn color(self, theme: &Theme) -> Color {
        match self {
            Self::Done => theme.success,
            Self::Running | Self::Detached => theme.accent,
            Self::Failed => theme.destructive,
            Self::Interrupted => theme.muted,
        }
    }
}

/// The cells a header reserves, already bounded to the row it paints in.
#[derive(Clone, Copy, Default)]
pub(super) struct HeaderCells {
    /// Width of the expansion affordance, zero when the row has nothing to open.
    pub(super) marker: u16,
    /// Width reserved for the meta column, gap included.
    pub(super) meta: u16,
    /// Width left for the target after the name, marker and meta.
    pub(super) target: u16,
}

impl HeaderCells {
    /// Cells the `[+]`/`[-]` affordance takes.
    pub(super) const MARKER: u16 = 4;
    /// Gap before the meta column.
    pub(super) const GAP: u16 = 1;
}

/// Paint one header row: status glyph, name, target, meta, affordance.
///
/// The name gets the row first, then the affordance, then the meta column;
/// the target takes whatever is left. Nothing is painted past `area`.
#[allow(clippy::too_many_arguments)]
pub(super) fn paint_header(
    buf: &mut Buffer,
    area: Rect,
    mark: (&str, Color),
    header: &ToolHeader<'_>,
    layout: &ToolLayout,
    clip: u16,
    theme: &Theme,
) {
    if area.y >= clip || area.width < HEADER_LEAD {
        return;
    }
    let (mark, mark_color) = mark;
    let ToolHeader {
        name,
        target,
        meta,
        expanded,
        ..
    } = *header;
    let marker = layout.marker;
    let cells = layout.cells();
    let meta_color = header.state.color(theme);
    let target = target.filter(|_| !expanded);
    buf.set_stringn(area.x, area.y, mark, 1, Style::default().fg(mark_color));
    let name_x = area.x.saturating_add(HEADER_LEAD);
    let room = area.width.saturating_sub(HEADER_LEAD);
    let name_room = cell_width(name).min(room);
    buf.set_stringn(
        name_x,
        area.y,
        name,
        usize::from(name_room),
        Style::default()
            .fg(theme.foreground)
            .add_modifier(Modifier::BOLD),
    );
    let marker_width = if marker.is_some() { cells.marker } else { 0 };
    let marker_x = area
        .x
        .saturating_add(area.width)
        .saturating_sub(marker_width);
    if let Some(marker) = marker {
        buf.set_stringn(
            marker_x,
            area.y,
            marker,
            usize::from(marker_width),
            Style::default().fg(if expanded { theme.accent } else { theme.muted }),
        );
    }
    // The hint sits at the right, where the reader looks for a key, and only
    // while the call runs and no marker owns that edge.
    let hint_width = if header.backgroundable && marker.is_none() {
        cell_width(DETACH_HINT).min(area.width.saturating_sub(HEADER_LEAD + name_room))
    } else {
        0
    };
    let hint_x = marker_x.saturating_sub(hint_width);
    if hint_width > 0 {
        buf.set_stringn(
            hint_x,
            area.y,
            DETACH_HINT,
            usize::from(hint_width),
            Style::default().fg(theme.muted),
        );
    }
    let meta_room = cells
        .meta
        .min(hint_x.saturating_sub(name_x))
        .min(marker_x.saturating_sub(name_x));
    // The target starts right after the name and ends before the meta column;
    // the meta never pushes it out of its own slot.
    let target_x = name_x.saturating_add(name_room).saturating_add(NAME_GAP);
    if let Some(meta) = meta.filter(|_| meta_room > HeaderCells::GAP) {
        let width = meta_room.saturating_sub(HeaderCells::GAP);
        let meta_x = hint_x.saturating_sub(meta_room);
        let clipped = super::clip_cells(meta, usize::from(width));
        buf.set_stringn(
            meta_x,
            area.y,
            &clipped,
            usize::from(width),
            Style::default().fg(meta_color),
        );
    }
    if let Some(target) = target.filter(|_| cells.target > 0) {
        let end = hint_x
            .saturating_sub(meta_room)
            .min(target_x.saturating_add(cells.target));
        let width = end.saturating_sub(target_x);
        if width > 0 {
            let clipped = super::clip_cells(target, usize::from(width));
            buf.set_stringn(
                target_x,
                area.y,
                &clipped,
                usize::from(width),
                Style::default().fg(theme.muted),
            );
        }
    }
}
