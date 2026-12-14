//! Transient feedback for composer commands.
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Modifier, Style},
};
use serde::Serialize;
use std::{any::Any, collections::HashMap, time::Duration};
use terminalui::{Context, InputEvent, Outcome, Theme, View};

mod private;

const LIFETIME: Duration = Duration::from_secs(5);
const SLIDE: Duration = Duration::from_millis(300);

#[derive(Default, Serialize)]
pub(crate) struct CommandDock {
    #[serde(skip)]
    pub(crate) private: private::Panel,
    #[serde(skip)]
    pub(crate) controller: bool,
    #[serde(flatten)]
    global: DockEntry,
    chat_visible: bool,
    active_session: Option<String>,
    scoped: HashMap<String, DockEntry>,
}

#[derive(Default, Serialize)]
struct DockEntry {
    message: String,
    progress: bool,
    visible: bool,
    #[serde(skip)]
    elapsed: Duration,
}

impl CommandDock {
    pub(crate) fn show(&mut self, message: impl Into<String>, progress: bool) {
        self.global.message = message.into();
        self.global.progress = progress;
        self.global.visible = true;
        self.global.elapsed = Duration::ZERO;
    }
    pub(crate) fn show_for_session(
        &mut self,
        session: &str,
        message: impl Into<String>,
        progress: bool,
    ) {
        let entry = self.scoped.entry(session.to_owned()).or_default();
        entry.message = message.into();
        entry.progress = progress;
        entry.visible = true;
        entry.elapsed = Duration::ZERO;
    }
    pub(crate) fn finish_progress_for_session(
        &mut self,
        session: &str,
        message: impl Into<String>,
    ) {
        if let Some(entry) = self.scoped.get_mut(session)
            && entry.visible
            && entry.progress
        {
            entry.message = message.into();
            entry.progress = false;
            entry.elapsed = Duration::ZERO;
        }
    }
    pub(crate) fn is_active(&self) -> bool {
        (self.controller && self.private.visible(self.active_session.as_deref()))
            || self.active_entry().is_some()
    }
    pub(crate) fn set_chat_visible(&mut self, visible: bool) {
        self.chat_visible = visible;
    }
    pub(crate) fn set_active_session(&mut self, session: Option<&str>) {
        self.active_session = session.map(str::to_owned);
    }

    fn active_entry(&self) -> Option<(&str, bool, Duration)> {
        if let Some(entry) = self
            .active_session
            .as_ref()
            .and_then(|session| self.scoped.get(session))
            .filter(|entry| entry.visible)
        {
            return Some((&entry.message, entry.progress, entry.elapsed));
        }
        self.global.visible.then_some((
            self.global.message.as_str(),
            self.global.progress,
            self.global.elapsed,
        ))
    }
}
impl View for CommandDock {
    fn as_any(&mut self) -> &mut dyn Any {
        self
    }
    fn as_any_ref(&self) -> &dyn Any {
        self
    }
    fn tick(&mut self, delta: Duration, _: &mut Context) {
        self.private.retire();
        if self.global.visible {
            self.global.elapsed = self.global.elapsed.saturating_add(delta);
            if !self.global.progress && self.global.elapsed >= LIFETIME.saturating_add(SLIDE) {
                self.global.visible = false;
            }
        }
        for entry in self.scoped.values_mut() {
            if !entry.visible {
                continue;
            }
            entry.elapsed = entry.elapsed.saturating_add(delta);
            if !entry.progress && entry.elapsed >= LIFETIME.saturating_add(SLIDE) {
                entry.visible = false;
            }
        }
        self.scoped
            .retain(|_, entry| entry.visible || entry.progress);
    }
    fn render(&mut self, area: Rect, buf: &mut Buffer, _: &mut Context, theme: &Theme) {
        if self.chat_visible
            && self.controller
            && self
                .private
                .paint(self.active_session.as_deref(), area, buf, theme)
        {
            return;
        }
        let Some((message, progress, elapsed)) = self.active_entry() else {
            return;
        };
        if !self.chat_visible || area.width < 8 || area.height < 10 {
            return;
        }
        // Reveal upwards from the composer, then retract back underneath it.
        let fraction = if elapsed < SLIDE {
            elapsed.as_secs_f64() / SLIDE.as_secs_f64()
        } else if !progress && elapsed > LIFETIME {
            LIFETIME
                .saturating_add(SLIDE)
                .saturating_sub(elapsed)
                .as_secs_f64()
                / SLIDE.as_secs_f64()
        } else {
            1.0
        };
        let rows = if fraction < 0.33 {
            0
        } else if fraction < 0.66 {
            1
        } else {
            2
        };
        if rows == 0 {
            return;
        }
        let inset = u16::from(area.width >= 60);
        let x = area.x.saturating_add(inset);
        let width = area.width.saturating_sub(inset.saturating_mul(2));
        let bottom = area.bottom().saturating_sub(7);
        let y = bottom.saturating_sub(rows);
        let style = Style::default().bg(theme.secondary).fg(theme.foreground);
        for row in y..bottom {
            buf.set_stringn(
                x,
                row,
                " ".repeat(usize::from(width)),
                usize::from(width),
                style,
            );
        }
        if rows == 2 {
            buf.set_stringn(
                x,
                y,
                "─".repeat(usize::from(width)),
                usize::from(width),
                style.fg(theme.border),
            );
        }
        let spinner = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
        let icon = if progress {
            spinner
                .get((elapsed.as_millis() / 100 % 10) as usize)
                .copied()
                .unwrap_or("·")
        } else {
            "✓"
        };
        buf.set_stringn(
            x.saturating_add(1),
            bottom.saturating_sub(1),
            icon,
            1,
            style.fg(theme.accent).add_modifier(Modifier::BOLD),
        );
        buf.set_stringn(
            x.saturating_add(3),
            bottom.saturating_sub(1),
            message,
            usize::from(width.saturating_sub(4)),
            style,
        );
    }
    fn handle_event(&mut self, _: &InputEvent, _: &mut Context) -> Outcome {
        Outcome::Ignored
    }
}

#[cfg(test)]
#[path = "../../tests/unit/ui/command_dock.rs"]
mod tests;
