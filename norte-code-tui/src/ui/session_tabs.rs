//! The strip of open sessions, one tab per mounted conversation.
//!
//! It sits under the page tabs and above the content. Each tab carries the
//! session's title, a status glyph, and a close button. The glyph says what the
//! session is doing without needing to open it: a spinner while it works, a
//! plain dot when it is idle, and a warning dot when it is waiting for the
//! reader (a plan to review, a question to answer).

use std::any::Any;
use std::time::Duration;

use crossterm::event::{KeyEventKind, MouseButton, MouseEventKind};
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use serde::Serialize;

use terminalui::components::spinner::Spinner;
use terminalui::{Context, InputEvent, Outcome, Theme, View};

use crate::session_tab::{SessionTab, TabStatus};

/// What the user asked the strip to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SessionTabsAction {
    /// Bring this session's tab forward.
    Focus(String),
    /// Close this session's tab.
    Close(String),
}

/// One strip of session tabs.
#[derive(Serialize)]
pub(crate) struct SessionTabs {
    tabs: Vec<SessionTab>,
    /// The session whose tab is drawn as current.
    selected: Option<String>,
    #[serde(skip)]
    spinner: Spinner,
    #[serde(skip)]
    spinner_visible: bool,
    #[serde(skip)]
    hits: Vec<(Rect, String, bool)>,
    #[serde(skip)]
    pending: Option<SessionTabsAction>,
}

impl SessionTabs {
    pub(crate) fn new() -> Self {
        Self {
            tabs: Vec::new(),
            selected: None,
            spinner: Spinner::new(),
            spinner_visible: false,
            hits: Vec::new(),
            pending: None,
        }
    }

    /// Replace the whole strip; the app owns which sessions are open.
    pub(crate) fn set_tabs(&mut self, tabs: Vec<SessionTab>, selected: Option<String>) {
        self.tabs = tabs;
        self.selected = selected;
    }

    /// The action the user requested, if any; consuming it clears it.
    pub(crate) fn take_action(&mut self) -> Option<SessionTabsAction> {
        self.pending.take()
    }
    fn tab_label(tab: &SessionTab) -> String {
        let title = tab.title.clone().unwrap_or_else(|| tab.id.clone());
        let trimmed: String = title.chars().take(24).collect();
        if trimmed.chars().count() < title.chars().count() {
            format!("{trimmed}…")
        } else {
            trimmed
        }
    }

    fn status_glyph(status: TabStatus) -> (&'static str, bool) {
        match status {
            TabStatus::Working => (" ", true),
            TabStatus::Idle => ("●", false),
            TabStatus::Waiting => ("◆", false),
        }
    }

    fn status_color(status: TabStatus, theme: &Theme) -> ratatui::style::Color {
        match status {
            TabStatus::Working => theme.accent,
            TabStatus::Idle => theme.success,
            TabStatus::Waiting => theme.warning,
        }
    }
}

impl View for SessionTabs {
    fn as_any(&mut self) -> &mut dyn Any {
        self
    }

    fn as_any_ref(&self) -> &dyn Any {
        self
    }

    fn measure(&self) -> Option<(u16, u16)> {
        Some((0, 1))
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, cx: &mut Context, theme: &Theme) {
        buf.set_style(area, Style::default().bg(theme.background));
        self.hits.clear();
        self.spinner_visible = false;
        let mut x = area.x;
        let limit = area.x.saturating_add(area.width);
        for tab in &self.tabs {
            let label = Self::tab_label(tab);
            // glyph, space, label, space, close button
            let width = u16::try_from(label.chars().count())
                .unwrap_or(0)
                .saturating_add(4);
            if x.saturating_add(width) > limit {
                break;
            }
            let cell = Rect::new(x, area.y, width, 1);
            let current = self.selected.as_deref() == Some(tab.id.as_str());
            let base = if current {
                Style::default()
                    .fg(theme.background)
                    .bg(theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.muted).bg(theme.secondary)
            };
            buf.set_style(cell, base);

            let (glyph, spinning) = Self::status_glyph(tab.status);
            if spinning {
                self.spinner_visible = true;
                let mut spinner_cx = cx.clone();
                self.spinner
                    .render(Rect::new(x, area.y, 1, 1), buf, &mut spinner_cx, theme);
            } else {
                buf.set_stringn(
                    x,
                    area.y,
                    glyph,
                    1,
                    base.fg(Self::status_color(tab.status, theme)),
                );
            }
            buf.set_stringn(x.saturating_add(1), area.y, " ", 1, base);
            buf.set_stringn(
                x.saturating_add(2),
                area.y,
                &label,
                usize::from(width.saturating_sub(4)),
                base,
            );
            buf.set_stringn(
                x.saturating_add(width).saturating_sub(2),
                area.y,
                " ",
                1,
                base,
            );
            buf.set_stringn(
                x.saturating_add(width).saturating_sub(1),
                area.y,
                "×",
                1,
                base.add_modifier(Modifier::BOLD),
            );

            self.hits.push((cell, tab.id.clone(), false));
            let close = Rect::new(x.saturating_add(width).saturating_sub(1), area.y, 1, 1);
            self.hits.push((close, tab.id.clone(), true));
            x = x.saturating_add(width.saturating_add(1));
        }
    }

    fn tick(&mut self, delta: Duration, cx: &mut Context) {
        if self.spinner_visible {
            self.spinner.tick(delta, cx);
        }
    }

    fn handle_event(&mut self, event: &InputEvent, _cx: &mut Context) -> Outcome {
        match event {
            InputEvent::Key(key) => {
                if key.kind != KeyEventKind::Press {
                    return Outcome::Ignored;
                }
                Outcome::Ignored
            }
            InputEvent::Mouse(mouse) => {
                if !matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
                    return Outcome::Ignored;
                }
                let point = Position::new(mouse.column, mouse.row);
                // The close button is tested first: it sits inside the tab.
                let hit = self
                    .hits
                    .iter()
                    .filter(|(rect, _, _)| rect.contains(point))
                    .max_by_key(|(_, _, close)| u8::from(*close));
                let Some((_, id, close)) = hit else {
                    return Outcome::Ignored;
                };
                self.pending = Some(if *close {
                    SessionTabsAction::Close(id.clone())
                } else {
                    SessionTabsAction::Focus(id.clone())
                });
                Outcome::Consumed
            }
            _ => Outcome::Ignored,
        }
    }

    fn focusable(&self) -> bool {
        false
    }
}

#[cfg(test)]
#[path = "../../tests/unit/ui/session_tabs.rs"]
mod tests;

#[cfg(test)]
#[path = "../../tests/unit/ui/session_tabs_strip.rs"]
mod strip_tests;
