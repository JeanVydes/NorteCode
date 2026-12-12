//! Painted message slices. A partial Markdown message reads the cached lines
//! directly; scrolling near the end never allocates a buffer for preceding rows.
use super::super::markdown::Markdown;
use super::{Buffer, Duration, Modifier, Rect, Style, Theme};
use unicode_width::UnicodeWidthStr;
pub(super) fn paint_user(
    buf: &mut Buffer,
    area: Rect,
    doc: Option<&Markdown>,
    clip: u16,
    offset: usize,
    theme: &Theme,
) {
    let text = Rect {
        x: area.x.saturating_add(1),
        width: area.width.saturating_sub(2),
        ..area
    };
    buf.set_style(text, Style::default().bg(theme.secondary));
    doc_from(buf, text, doc, clip, offset);
    for y in area.y..area.bottom().min(clip) {
        buf.set_stringn(
            area.x,
            y,
            "▌",
            1,
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        );
    }
}

pub(super) fn paint_assistant(
    buf: &mut Buffer,
    area: Rect,
    doc: Option<&Markdown>,
    clip: u16,
    streaming: Option<Duration>,
    offset: usize,
    theme: &Theme,
) {
    doc_from(buf, area, doc, clip, offset);
    let Some(elapsed) = streaming else {
        return;
    };
    let Some(line) = doc.and_then(|doc| doc.lines.iter().rev().find(|line| !line.spans.is_empty()))
    else {
        return;
    };
    let row = doc
        .and_then(|doc| doc.lines.iter().rposition(|line| !line.spans.is_empty()))
        .unwrap_or(0);
    let Some(y) = row
        .checked_sub(offset)
        .and_then(|r| u16::try_from(r).ok())
        .and_then(|r| area.y.checked_add(r))
    else {
        return;
    };
    if y >= clip || y >= area.y.saturating_add(area.height) {
        return;
    }
    let width = line
        .spans
        .iter()
        .map(|span| UnicodeWidthStr::width(span.content.as_ref()))
        .sum::<usize>();
    if width >= usize::from(area.width) {
        return;
    }
    let x = area
        .x
        .saturating_add(u16::try_from(width).unwrap_or(u16::MAX));
    let color = if elapsed.as_millis() / 450 % 2 == 0 {
        theme.accent
    } else {
        theme.muted
    };
    buf.set_stringn(
        x,
        y,
        "▍",
        1,
        Style::default().fg(color).add_modifier(Modifier::BOLD),
    );
}

pub(super) fn paint_doc(buf: &mut Buffer, area: Rect, doc: Option<&Markdown>, clip: u16) {
    doc_from(buf, area, doc, clip, 0);
}

fn doc_from(buf: &mut Buffer, area: Rect, doc: Option<&Markdown>, clip: u16, offset: usize) {
    let Some(doc) = doc else {
        return;
    };
    for (row, line) in doc
        .lines
        .get(offset..)
        .unwrap_or_default()
        .iter()
        .enumerate()
    {
        let y = area
            .y
            .saturating_add(u16::try_from(row).unwrap_or(u16::MAX));
        if y >= clip || y >= area.y.saturating_add(area.height) {
            break;
        }
        let mut column = 0u16;
        for span in &line.spans {
            if column >= area.width {
                break;
            }
            buf.set_stringn(
                area.x.saturating_add(column),
                y,
                span.content.as_ref(),
                usize::from(area.width.saturating_sub(column)),
                span.style,
            );
            column = column.saturating_add(u16::try_from(span.content.width()).unwrap_or(u16::MAX));
        }
    }
}
