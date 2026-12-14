//! The editor remains visible when read-only, and renders no stale box when hidden.
use ratatui::{buffer::Buffer, layout::Rect, style::Style};
use terminalui::Theme;
pub(super) fn readonly(area: Rect, buf: &mut Buffer, theme: &Theme) {
    if area.width <= 2 || area.height <= 1 {
        return;
    }
    let label = if area.width < 48 {
        " Read-only · Alt+C "
    } else {
        " Read-only · Alt+C to request control "
    };
    buf.set_stringn(
        area.x.saturating_add(1),
        area.y,
        label,
        usize::from(area.width.saturating_sub(2)),
        Style::default().bg(theme.secondary).fg(theme.warning),
    );
}
pub(super) fn erase(area: Rect, buf: &mut Buffer, theme: &Theme) {
    buf.set_style(area, Style::default().bg(theme.background));
    for y in area.y..area.bottom() {
        buf.set_stringn(area.x, y, "", 0, Style::default());
        for x in area.x..area.right() {
            if let Some(cell) = buf.cell_mut(ratatui::layout::Position::new(x, y)) {
                cell.set_symbol(" ");
                cell.set_style(Style::default().bg(theme.background));
            }
        }
    }
}
