//! A private result is only renderable or actionable on its originating live controller.
use crate::private_actions::{Input, Request, State, Update};
use crate::ui::plugin_rail_view::{line, paint_widget, widget_height};
use norte_code_wire::{PluginCommandCompleted, SessionKey};
use ratatui::{buffer::Buffer, layout::Rect, style::Style};
use std::collections::HashMap;
use terminalui::Theme;
use tokio::sync::mpsc::Sender;

#[derive(Default)]
pub(crate) struct Panel {
    sessions: HashMap<SessionKey, Entry>,
}
struct Entry {
    tx: Sender<Request>,
    phase: Phase,
}
enum Phase {
    Ready,
    Pending,
    Completed(Box<PluginCommandCompleted>),
    Rejected,
    Notice(String),
}

impl Panel {
    pub(crate) fn apply(&mut self, update: Update) -> bool {
        if update.requests.is_closed() {
            return false;
        }
        if matches!(update.state, State::Ready) {
            self.sessions.insert(
                update.session,
                Entry {
                    tx: update.requests,
                    phase: Phase::Ready,
                },
            );
            return true;
        }
        let Some(entry) = self.sessions.get_mut(&update.session) else {
            return false;
        };
        if !entry.tx.same_channel(&update.requests) || !matches!(entry.phase, Phase::Pending) {
            return false;
        }
        entry.phase = match update.state {
            State::Ready => return false,
            State::Completed(result) => Phase::Completed(result),
            State::Rejected => Phase::Rejected,
            State::Notice(msg) => Phase::Notice(msg),
        };
        true
    }

    pub(crate) fn send(&mut self, key: &SessionKey, input: &Input) -> Result<(), &'static str> {
        let entry = self
            .sessions
            .get_mut(key)
            .filter(|e| !e.tx.is_closed())
            .ok_or("Private controller unavailable")?;
        if matches!(entry.phase, Phase::Pending) {
            return Err("An action is pending; do not retry it");
        }
        let request = match input {
            Input::Summary(action, source, total, output) => {
                Request::Summary(action.clone(), source.clone(), *total, *output)
            }
            Input::Close => {
                entry.phase = Phase::Ready;
                return Ok(());
            }
            Input::Run(name, args) => Request::Invoke(name.clone(), args.clone()),
            Input::Choose(number) => {
                let Phase::Completed(result) = &entry.phase else {
                    return Err("No current presentation");
                };
                let action = number
                    .checked_sub(1)
                    .and_then(|i| result.presentation.as_ref()?.actions.get(i))
                    .ok_or("No such choice in the active presentation")?;
                Request::Choose(action.ticket.clone())
            }
        };
        entry
            .tx
            .try_send(request)
            .map_err(|_| "Private controller unavailable; action was not queued")?;
        entry.phase = Phase::Pending;
        Ok(())
    }

    pub(super) fn retire(&mut self) {
        self.sessions.retain(|_, e| !e.tx.is_closed());
    }
    fn entry(&self, session: Option<&str>) -> Option<&Entry> {
        self.sessions
            .get(&SessionKey::new(session?))
            .filter(|e| !e.tx.is_closed())
    }
    pub(super) fn visible(&self, session: Option<&str>) -> bool {
        self.entry(session)
            .is_some_and(|e| !matches!(e.phase, Phase::Ready))
    }

    pub(super) fn paint(
        &self,
        session: Option<&str>,
        area: Rect,
        buf: &mut Buffer,
        theme: &Theme,
    ) -> bool {
        let Some(entry) = self.entry(session) else {
            return false;
        };
        if !self.visible(session) || area.width < 8 || area.height < 10 {
            return false;
        }
        let (message, presentation) = match &entry.phase {
            Phase::Ready => return false,
            Phase::Completed(result) => (result.message.as_str(), result.presentation.as_ref()),
            Phase::Pending => ("Private action pending", None),
            Phase::Notice(msg) => (msg.as_str(), None),
            Phase::Rejected => (
                "Action unavailable; verify its outcome before retrying",
                None,
            ),
        };
        let style = Style::default().bg(theme.secondary).fg(theme.foreground);
        let height = area.height.saturating_sub(7).min(24);
        let rect = Rect::new(
            area.x,
            area.bottom().saturating_sub(7).saturating_sub(height),
            area.width,
            height,
        );
        buf.set_style(rect, style);
        for y in rect.y..rect.bottom() {
            for x in rect.x..rect.right() {
                buf[(x, y)].set_symbol(" ");
            }
        }
        let mut y = rect.y;
        let row = |y| Rect::new(rect.x, y, rect.width, 1);
        if let Some(view) = presentation.and_then(|p| p.view.as_ref()) {
            if let Some(title) = &view.title {
                line(buf, row(y), title, style);
                y = y.saturating_add(1);
            }
            for widget in &view.content {
                let h = widget_height(widget).min(rect.bottom().saturating_sub(y));
                if h == 0 {
                    break;
                }
                paint_widget(
                    widget,
                    buf,
                    Rect::new(rect.x, y, rect.width, h),
                    style,
                    theme,
                );
                y = y.saturating_add(h);
            }
        } else {
            for text in message.lines().take(usize::from(height)) {
                line(buf, row(y), text, style);
                y = y.saturating_add(1);
            }
        }
        if let Some(p) = presentation {
            for (i, action) in p.actions.iter().enumerate() {
                if y == rect.bottom() {
                    break;
                }
                line(
                    buf,
                    row(y),
                    &format!("{}: {}", i.saturating_add(1), action.label),
                    style,
                );
                y = y.saturating_add(1);
            }
        }
        true
    }
}
