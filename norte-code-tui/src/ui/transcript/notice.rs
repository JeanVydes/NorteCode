use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use terminalui::Theme;

use super::{BLOCK_GAP, Tone, display_width, wrap};

const MIN_LABELED_TEXT_WIDTH: usize = 8;

#[derive(Clone, Copy)]
pub(super) struct NoticeRow {
    tone: Tone,
    prefix: &'static str,
    text_width: usize,
}

impl NoticeRow {
    pub(super) fn labeled(width: usize, tone: Tone) -> Self {
        let label = match tone {
            Tone::Neutral => "· Notice: ",
            Tone::Warn => "! Warning: ",
            Tone::Error => "× Error: ",
        };
        if width >= display_width(label).saturating_add(MIN_LABELED_TEXT_WIDTH) {
            Self::new(width, tone, label)
        } else {
            Self::compact(width, tone)
        }
    }

    pub(super) fn compact(width: usize, tone: Tone) -> Self {
        let prefix = match tone {
            Tone::Neutral => "· ",
            Tone::Warn => "! ",
            Tone::Error => "× ",
        };
        let prefix = if width > display_width(prefix) {
            prefix
        } else {
            ""
        };
        Self::new(width, tone, prefix)
    }

    fn new(width: usize, tone: Tone, prefix: &'static str) -> Self {
        Self {
            tone,
            prefix,
            text_width: width.saturating_sub(display_width(prefix)),
        }
    }

    pub(super) fn height(self, text: &str) -> u16 {
        u16::try_from(wrap(text, self.text_width).len())
            .unwrap_or(u16::MAX)
            .saturating_add(BLOCK_GAP)
    }

    pub(super) fn paint(self, buf: &mut Buffer, area: Rect, text: &str, clip: u16, theme: &Theme) {
        let end = area.bottom().min(clip);
        if self.text_width == 0 || area.y >= end {
            return;
        }
        let color = match self.tone {
            Tone::Neutral => theme.muted,
            Tone::Warn => theme.warning,
            Tone::Error => theme.destructive,
        };
        let prefix_width = display_width(self.prefix);
        buf.set_stringn(
            area.x,
            area.y,
            self.prefix,
            prefix_width,
            Style::default().fg(color).add_modifier(Modifier::BOLD),
        );
        let text_x = area
            .x
            .saturating_add(u16::try_from(prefix_width).unwrap_or_default());
        let text_color = if self.tone == Tone::Neutral {
            theme.muted
        } else {
            theme.foreground
        };
        for (y, line) in (area.y..end).zip(wrap(text, self.text_width)) {
            buf.set_stringn(
                text_x,
                y,
                line,
                self.text_width,
                Style::default().fg(text_color),
            );
        }
    }
}
