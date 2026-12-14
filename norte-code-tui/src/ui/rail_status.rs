//! Supporting geometry and formatting for the parent view.
use super::{
    ATTACHED, Badge, BadgeVariant, Buffer, CONNECTING_DOT, CONNECTION, Context, DETACHED, FAILED,
    Modifier, NO_SESSION, Rect, SESSION, SessionAttachmentState, Style, Theme, View, clipped,
};
pub(super) fn paint_session(
    buf: &mut Buffer,
    inner: Rect,
    y: u16,
    session: Option<&str>,
    title: Option<&str>,
    is_subagent: bool,
    theme: &Theme,
) -> u16 {
    let dim = Style::default().fg(theme.muted).bg(theme.background);
    let text = Style::default().fg(theme.foreground).bg(theme.background);
    buf.set_stringn(
        inner.x.saturating_add(1),
        y,
        SESSION,
        7,
        dim.add_modifier(Modifier::BOLD),
    );
    let y = y.saturating_add(1);
    let usable = usize::from(inner.width.saturating_sub(2));
    let mut next_y = if let Some(label) = title.or(session) {
        let chars: Vec<char> = label.chars().collect();
        let first: String = chars.iter().take(usable).collect();
        buf.set_stringn(
            inner.x.saturating_add(1),
            y,
            &first,
            first.chars().count(),
            text.add_modifier(Modifier::BOLD),
        );
        if chars.len() > usable {
            let second: String = chars.iter().skip(usable).take(usable).collect();
            buf.set_stringn(
                inner.x.saturating_add(1),
                y.saturating_add(1),
                &second,
                second.chars().count(),
                text.add_modifier(Modifier::BOLD),
            );
            y.saturating_add(2)
        } else {
            y.saturating_add(1)
        }
    } else {
        buf.set_stringn(inner.x.saturating_add(1), y, NO_SESSION, 10, dim);
        y.saturating_add(2)
    };
    if is_subagent {
        buf.set_stringn(
            inner.x.saturating_add(1),
            next_y,
            "↳ subagent",
            10,
            Style::default()
                .fg(theme.accent)
                .bg(theme.background)
                .add_modifier(Modifier::BOLD),
        );
        next_y = next_y.saturating_add(1);
    }
    next_y
}

pub(super) fn paint_model(
    buf: &mut Buffer,
    inner: Rect,
    y: u16,
    model: Option<&str>,
    provider: Option<&str>,
    theme: &Theme,
) -> u16 {
    let dim = Style::default().fg(theme.muted).bg(theme.background);
    let usable = usize::from(inner.width.saturating_sub(2));
    if let Some(model) = model {
        let model = clipped(model, usable);
        buf.set_stringn(
            inner.x.saturating_add(1),
            y,
            &model,
            model.chars().count(),
            Style::default().fg(theme.accent).bg(theme.background),
        );
    } else {
        buf.set_stringn(inner.x.saturating_add(1), y, "—", 1, dim);
    }
    let y = y.saturating_add(1);
    if let Some(provider) = provider {
        let provider = clipped(provider, usable);
        buf.set_stringn(
            inner.x.saturating_add(1),
            y,
            &provider,
            provider.chars().count(),
            dim,
        );
    } else {
        buf.set_stringn(inner.x.saturating_add(1), y, "—", 1, dim);
    }
    y.saturating_add(2)
}

pub(super) fn paint_modes(
    buf: &mut Buffer,
    inner: Rect,
    y: u16,
    thinking: &str,
    queue_mode: &str,
    theme: &Theme,
) -> u16 {
    let usable = usize::from(inner.width.saturating_sub(2));
    let muted = Style::default().fg(theme.muted).bg(theme.background);
    let value = Style::default().fg(theme.accent).bg(theme.background);
    for (offset, label, mode) in [(0, "thinking", thinking), (1, "queue", queue_mode)] {
        let text = format!("{label}: {mode}");
        let text: String = text.chars().take(usable).collect();
        buf.set_stringn(
            inner.x.saturating_add(1),
            y.saturating_add(offset),
            &text,
            text.chars().count(),
            muted,
        );
        if let Some(separator) = text.find(": ") {
            let value_x = inner
                .x
                .saturating_add(1)
                .saturating_add(u16::try_from(separator.saturating_add(2)).unwrap_or(u16::MAX));
            let value_text = &text[separator.saturating_add(2)..];
            buf.set_stringn(
                value_x,
                y.saturating_add(offset),
                value_text,
                value_text.chars().count(),
                value,
            );
        }
    }
    y.saturating_add(3)
}

fn badge_row(inner: Rect, y: u16, label: &str) -> Rect {
    Rect {
        x: inner.x.saturating_add(1),
        y,
        width: u16::try_from(label.chars().count().saturating_add(2)).unwrap_or(u16::MAX),
        height: 1,
    }
}

pub(super) fn paint_connection(
    buf: &mut Buffer,
    inner: Rect,
    y: u16,
    attachment: &SessionAttachmentState,
    cx: &mut Context,
    theme: &Theme,
) -> u16 {
    let dim = Style::default().fg(theme.muted).bg(theme.background);
    buf.set_stringn(
        inner.x.saturating_add(1),
        y,
        CONNECTION,
        10,
        dim.add_modifier(Modifier::BOLD),
    );
    let y = y.saturating_add(1);
    match attachment {
        SessionAttachmentState::Disconnected => Badge::new(DETACHED)
            .with_variant(BadgeVariant::Neutral)
            .render(badge_row(inner, y, DETACHED), buf, cx, theme),
        SessionAttachmentState::Connecting => Badge::new(CONNECTING_DOT)
            .with_variant(BadgeVariant::Warning)
            .render(badge_row(inner, y, CONNECTING_DOT), buf, cx, theme),
        SessionAttachmentState::Ready => Badge::new("ready")
            .with_variant(BadgeVariant::Success)
            .render(badge_row(inner, y, "ready"), buf, cx, theme),
        SessionAttachmentState::Attached => Badge::new(ATTACHED)
            .with_variant(BadgeVariant::Success)
            .render(badge_row(inner, y, ATTACHED), buf, cx, theme),
        SessionAttachmentState::Failed { reason } => {
            Badge::new(FAILED)
                .with_variant(BadgeVariant::Destructive)
                .render(badge_row(inner, y, FAILED), buf, cx, theme);
            let detail: String = reason
                .chars()
                .take(usize::from(inner.width.saturating_sub(3)))
                .collect();
            buf.set_stringn(
                inner.x.saturating_add(1),
                y.saturating_add(1),
                &detail,
                detail.len(),
                dim,
            );
            return y.saturating_add(3);
        }
    }
    y.saturating_add(2)
}
