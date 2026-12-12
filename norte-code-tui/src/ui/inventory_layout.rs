//! Shared responsive geometry and chrome for session, model and inventory browsers.
use ratatui::{buffer::Buffer, layout::Rect, style::Style};
use std::time::Duration;
use terminalui::{
    Theme,
    components::chrome::{Border, BorderSet, Chrome, Padding, Radius, draw_box},
};
/// Keep the master list readable; only allocate the divider when both panes fit.
pub(super) fn master_detail_widths(width: u16, minimum: u16, max_detail: u16) -> (u16, u16) {
    if width < minimum.saturating_mul(2).saturating_add(1) {
        return (width, 0);
    }
    let detail = (width / 2).min(max_detail);
    (width.saturating_sub(detail).saturating_sub(1), detail)
}

pub(super) fn compact(area: Rect, buf: &mut Buffer, theme: &Theme, label: &str) -> bool {
    if area.is_empty() {
        return true;
    }
    if area.height >= 3 && area.width >= 8 {
        return false;
    }
    buf.set_stringn(
        area.x,
        area.y,
        label,
        usize::from(area.width),
        Style::default().fg(theme.muted),
    );
    true
}
pub(super) fn inventory_frame(
    area: Rect,
    buf: &mut Buffer,
    theme: &Theme,
    elapsed: Duration,
    max: (u16, u16),
    label: &str,
) -> Option<Rect> {
    if area.is_empty() {
        return None;
    }
    let w = area.width.saturating_sub(4).min(max.0);
    let h = area.height.saturating_sub(2).min(max.1);
    if w < 20 || h < 7 {
        buf.set_stringn(
            area.x,
            area.y,
            label,
            usize::from(area.width),
            Style::default().fg(theme.accent),
        );
        return None;
    }
    let rect = Rect::new(
        area.x.saturating_add(area.width.saturating_sub(w) / 2),
        area.y.saturating_add(area.height.saturating_sub(h) / 2),
        w,
        h,
    );
    let pulse = (elapsed.as_secs_f64() * 1.5).sin().mul_add(0.12, 0.12);
    let chrome = Chrome {
        border: Some(Border {
            set: BorderSet::Rounded,
            color: Some(terminalui::lerp_color(theme.border, theme.accent, pulse)),
            radius: Radius::Small,
        }),
        background: Some(theme.secondary),
        radius: Radius::Small,
        padding: Padding {
            horizontal: 1,
            vertical: 0,
        },
        border_gradient: None,
        fill_gradient: None,
    };
    Some(draw_box(buf, rect, &chrome, theme))
}
pub(super) fn page_delta(height: u16, down: bool) -> isize {
    let page = isize::try_from((height / 2).max(1)).unwrap_or(isize::MAX);
    if down { page } else { page.saturating_neg() }
}
