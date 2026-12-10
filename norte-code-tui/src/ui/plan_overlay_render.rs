//! Painting for the plans list and document preview.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use terminalui::Theme;
use terminalui::components::chrome::{Border, BorderSet, Chrome, Padding, Radius, draw_box};

use super::PlanOverlay;
use super::document::{self, DocumentState};

impl PlanOverlay {
    pub(super) fn paint(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        if self.plan.is_none() && self.plans.is_none() {
            return;
        }
        let area = area.intersection(buf.area);
        self.list_body = Rect::default();
        self.body = Rect::default();
        if area.height < 8 || area.width < 12 {
            self.area = area;
            if !area.is_empty() {
                buf.set_stringn(
                    area.x,
                    area.y,
                    "Plans · Esc back",
                    usize::from(area.width),
                    Style::default().fg(theme.accent),
                );
            }
            return;
        }
        if self.plan.is_none() && self.plans.is_some() {
            self.paint_list(area, buf, theme);
            return;
        }
        let Some(plan) = &self.plan else {
            return;
        };
        self.area = dialog(area);
        let inner = draw_box(buf, self.area, &self.animated_chrome(theme), theme);
        let title = format!(" {} ", plan.title.as_deref().unwrap_or(&plan.id));
        paint_title(buf, inner, theme, &title);

        let mut state = DocumentState {
            doc: &mut self.doc,
            width: &mut self.width,
            theme: &mut self.doc_theme,
            scroll: &mut self.scroll,
            body: &mut self.body,
        };
        let layout = document::layout(inner, &plan.content, theme, &mut state);
        paint_header(buf, inner, theme, plan);
        document::paint(buf, inner, theme, &self.doc, &layout, self.scroll);
        let footer = layout.footer;
        if footer < inner.bottom() {
            buf.set_stringn(
                inner.x.saturating_add(1),
                footer,
                "j/k scroll  ·  g/G top or bottom  ·  Esc back",
                usize::from(inner.width.saturating_sub(2)),
                Style::default().fg(theme.muted),
            );
        }
    }

    fn paint_list(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        self.area = dialog(area);
        let inner = draw_box(buf, self.area, &self.animated_chrome(theme), theme);
        paint_title(buf, inner, theme, " Plans ");
        if inner.height < 4 || inner.width < 4 {
            return;
        }
        let body = Rect::new(
            inner.x.saturating_add(1),
            inner.y.saturating_add(2),
            inner.width.saturating_sub(2),
            inner.height.saturating_sub(4),
        );
        self.list_body = body;
        let plans = self.plans.as_deref().unwrap_or_default();
        let visible = usize::from(body.height).max(1);
        if self.list_selected < self.list_offset {
            self.list_offset = self.list_selected;
        } else if self.list_selected >= self.list_offset.saturating_add(visible) {
            self.list_offset = self.list_selected.saturating_add(1).saturating_sub(visible);
        }
        if plans.is_empty() {
            buf.set_stringn(
                body.x,
                body.y,
                "No plans in this session",
                usize::from(body.width),
                Style::default().fg(theme.muted),
            );
        }
        for (row, plan) in plans
            .iter()
            .enumerate()
            .skip(self.list_offset)
            .take(usize::from(body.height))
        {
            let selected = row == self.list_selected;
            let text = format!(
                "{}  {}  ·  {}  ·  {}  ·  rev {}  ·  {}",
                if selected { "›" } else { " " },
                plan.title.as_deref().unwrap_or(&plan.id),
                plan.id,
                plan.status.label(),
                plan.revision,
                plan.model.as_deref().unwrap_or("model unknown")
            );
            let style = if selected {
                Style::default().fg(theme.background).bg(theme.accent)
            } else {
                Style::default().fg(theme.foreground)
            };
            buf.set_stringn(
                body.x,
                body.y.saturating_add(
                    u16::try_from(row.saturating_sub(self.list_offset)).unwrap_or(u16::MAX),
                ),
                text,
                usize::from(body.width),
                style,
            );
        }
        buf.set_stringn(
            inner.x.saturating_add(1),
            inner.bottom().saturating_sub(1),
            "↑/↓ select  ·  Enter preview  ·  Esc close",
            usize::from(inner.width.saturating_sub(2)),
            Style::default().fg(theme.muted),
        );
    }

    fn animated_chrome(&self, theme: &Theme) -> Chrome {
        let mut animated = *theme;
        let phase = (self.elapsed.as_secs_f64() * 1.5).sin().mul_add(0.12, 0.12);
        animated.border = terminalui::lerp_color(theme.border, theme.accent, phase);
        chrome(&animated)
    }
}

fn dialog(area: Rect) -> Rect {
    let width = area.width.saturating_mul(88) / 100;
    let height = area.height.saturating_mul(84) / 100;
    Rect {
        x: area.x.saturating_add(area.width.saturating_sub(width) / 2),
        y: area
            .y
            .saturating_add(area.height.saturating_sub(height) / 2),
        width,
        height,
    }
}

fn chrome(theme: &Theme) -> Chrome {
    Chrome {
        border: Some(Border {
            set: BorderSet::Rounded,
            color: Some(theme.border),
            radius: Radius::Small,
        }),
        background: Some(theme.secondary),
        radius: Radius::Small,
        padding: Padding {
            horizontal: 0,
            vertical: 0,
        },
        border_gradient: None,
        fill_gradient: None,
    }
}

fn paint_title(buf: &mut Buffer, inner: Rect, theme: &Theme, title: &str) {
    buf.set_stringn(
        inner.x.saturating_add(1),
        inner.y,
        title,
        usize::from(inner.width.saturating_sub(2)),
        Style::default()
            .fg(theme.accent)
            .add_modifier(Modifier::BOLD),
    );
}

fn paint_header(buf: &mut Buffer, inner: Rect, theme: &Theme, plan: &norte_code_wire::PlanSummary) {
    buf.set_stringn(
        inner.x.saturating_add(1),
        inner.y.saturating_add(1),
        format!(
            "{}  ·  {}  ·  rev {}  ·  {}",
            plan.id,
            plan.status.label(),
            plan.revision,
            plan.model.as_deref().unwrap_or("model unknown")
        ),
        usize::from(inner.width.saturating_sub(2)),
        Style::default().fg(theme.muted),
    );
}
