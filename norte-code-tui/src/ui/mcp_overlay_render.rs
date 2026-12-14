//! Painting the MCP overlay: a server list and the selected server's detail.

use crate::ui::inventory_layout::inventory_frame;
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Modifier, Style},
};
use terminalui::Theme;

use super::McpOverlay;

pub(super) fn paint(overlay: &mut McpOverlay, area: Rect, buf: &mut Buffer, theme: &Theme) {
    if !overlay.open {
        return;
    }
    let area = area.intersection(buf.area);
    overlay.area = area;
    overlay.list_area = Rect::default();
    let Some(inner) = inventory_frame(
        area,
        buf,
        theme,
        overlay.elapsed,
        (104, 30),
        "MCP · Esc close",
    ) else {
        return;
    };
    let title = if overlay.error.is_some() {
        "MCP · refresh failed".to_owned()
    } else if overlay.loading {
        " MCP | refreshing ".to_owned()
    } else {
        format!(" MCP | {} server(s) ", overlay.catalog.servers.len())
    };
    buf.set_stringn(
        inner.x,
        inner.y,
        &title,
        usize::from(inner.width),
        Style::default()
            .fg(theme.accent)
            .add_modifier(Modifier::BOLD),
    );
    let body_y = inner.y.saturating_add(2);
    let body_height = inner.height.saturating_sub(4);
    let list_width = if inner.width < 54 {
        inner.width
    } else {
        (inner.width.saturating_mul(40) / 100)
            .clamp(20, 40)
            .min(inner.width.saturating_sub(16))
    };
    overlay.list_area = Rect::new(inner.x, body_y, list_width, body_height);
    paint_list(overlay, buf, theme);
    if list_width < inner.width {
        paint_detail(overlay, buf, theme, inner, list_width, body_y, body_height);
    }
    let hint = if list_width == inner.width {
        "Esc close · Enter toggle"
    } else {
        " enter toggle · d remove · j/k move · esc close "
    };
    buf.set_stringn(
        inner.x,
        inner.y.saturating_add(inner.height.saturating_sub(1)),
        hint,
        usize::from(inner.width),
        Style::default().fg(theme.muted),
    );
}

fn paint_list(overlay: &mut McpOverlay, buf: &mut Buffer, theme: &Theme) {
    let area = overlay.list_area;
    if overlay.catalog.servers.is_empty() {
        buf.set_stringn(
            area.x,
            area.y,
            if overlay.loading {
                " loading…"
            } else if overlay.error.is_some() {
                " MCP inventory unavailable"
            } else {
                " no MCP servers configured"
            },
            usize::from(area.width),
            Style::default().fg(theme.muted),
        );
        return;
    }
    let visible = usize::from(area.height) / 2;
    if overlay.selected < overlay.offset {
        overlay.offset = overlay.selected;
    } else if visible > 0 && overlay.selected >= overlay.offset.saturating_add(visible) {
        overlay.offset = overlay.selected.saturating_add(1).saturating_sub(visible);
    }
    for (row, server) in overlay
        .catalog
        .servers
        .iter()
        .skip(overlay.offset)
        .take(visible)
        .enumerate()
    {
        let index = overlay.offset.saturating_add(row);
        let y = area
            .y
            .saturating_add(u16::try_from(row.saturating_mul(2)).unwrap_or(u16::MAX));
        let selected = index == overlay.selected;
        let marker = if selected { "›" } else { " " };
        let state = if server.active { "●" } else { "○" };
        let state_color = if server.active {
            theme.success
        } else {
            theme.muted
        };
        let name_style = if selected {
            Style::default()
                .fg(theme.foreground)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.foreground)
        };
        buf.set_stringn(area.x, y, marker, 1, Style::default().fg(theme.accent));
        buf.set_stringn(
            area.x.saturating_add(2),
            y,
            state,
            1,
            Style::default().fg(state_color),
        );
        buf.set_stringn(
            area.x.saturating_add(4),
            y,
            &server.name,
            usize::from(area.width.saturating_sub(4)),
            name_style,
        );
        buf.set_stringn(
            area.x.saturating_add(4),
            y.saturating_add(1),
            &server.command,
            usize::from(area.width.saturating_sub(4)),
            Style::default().fg(theme.muted),
        );
    }
}

fn paint_detail(
    overlay: &McpOverlay,
    buf: &mut Buffer,
    theme: &Theme,
    inner: Rect,
    list_width: u16,
    body_y: u16,
    body_height: u16,
) {
    let detail_x = inner.x.saturating_add(list_width).saturating_add(2);
    let detail = Rect::new(
        detail_x,
        body_y,
        inner.right().saturating_sub(detail_x),
        body_height,
    );
    if detail.is_empty() {
        return;
    }
    let Some(server) = overlay.catalog.servers.get(overlay.selected) else {
        return;
    };
    let label = Style::default().fg(theme.muted);
    let value = Style::default().fg(theme.foreground);
    let rows = [
        ("name", server.name.clone()),
        ("command", server.command.clone()),
        (
            "state",
            if server.active { "enabled" } else { "disabled" }.to_owned(),
        ),
        ("tools", server.tools.join(", ")),
        (
            "filtered",
            if server.filtered.is_empty() {
                "none".to_owned()
            } else {
                server.filtered.join(", ")
            },
        ),
    ];
    for (index, (key, text)) in rows.iter().enumerate() {
        let y = detail
            .y
            .saturating_add(u16::try_from(index.saturating_mul(2)).unwrap_or(u16::MAX));
        if y >= detail.bottom() {
            break;
        }
        buf.set_stringn(detail.x, y, key, usize::from(detail.width), label);
        if y.saturating_add(1) >= detail.bottom() {
            break;
        }
        buf.set_stringn(
            detail.x,
            y.saturating_add(1),
            text,
            usize::from(detail.width),
            value,
        );
    }
    if let Some(error) = &overlay.error {
        let y = detail.y.saturating_add(detail.height.saturating_sub(2));
        buf.set_stringn(
            detail.x,
            y,
            error,
            usize::from(detail.width),
            Style::default().fg(theme.destructive),
        );
    }
    let failures = overlay
        .catalog
        .failures
        .iter()
        .map(|failure| &failure.name)
        .collect::<Vec<_>>();
    if !failures.is_empty() {
        let y = detail.y.saturating_add(detail.height.saturating_sub(4));
        let text = format!(
            "{} server(s) failed to start: {}",
            failures.len(),
            failures
                .iter()
                .map(|name| name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        );
        buf.set_stringn(
            detail.x,
            y,
            &text,
            usize::from(detail.width),
            Style::default().fg(theme.warning),
        );
    }
}
