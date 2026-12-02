//! Full-screen task list opened from the chat rail.

use std::any::Any;

use crossterm::event::{KeyCode, KeyEventKind, MouseEventKind};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Widget, Wrap};
use serde::Serialize;
use terminalui::{Context, InputEvent, Outcome, Theme, View};

/// Shows every task and its current state, with scrolling for long lists.
#[derive(Serialize, Default)]
pub(crate) struct TodoOverlay {
    #[serde(skip)]
    open: bool,
    #[serde(skip)]
    todos: Vec<norte_code_wire::TodoInfo>,
    #[serde(skip)]
    scroll: u16,
    #[serde(skip)]
    area: Rect,
}

impl TodoOverlay {
    pub(crate) fn open(&mut self, todos: Vec<norte_code_wire::TodoInfo>) {
        self.todos = todos;
        self.scroll = 0;
        self.open = true;
    }

    pub(crate) fn close(&mut self) {
        self.open = false;
    }

    pub(crate) fn is_open(&self) -> bool {
        self.open
    }
}

impl View for TodoOverlay {
    fn as_any(&mut self) -> &mut dyn Any {
        self
    }

    fn as_any_ref(&self) -> &dyn Any {
        self
    }

    fn kind(&self) -> &'static str {
        "todo_overlay"
    }

    fn children(&self) -> &[terminalui::Node] {
        &[]
    }

    fn children_mut(&mut self) -> &mut [terminalui::Node] {
        &mut []
    }

    fn focusable(&self) -> bool {
        true
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, _cx: &mut Context, theme: &Theme) {
        if !self.open {
            return;
        }
        let width = area.width.saturating_sub(4).clamp(1, 88);
        let height = area.height.saturating_sub(4).max(1);
        let panel = Rect {
            x: area.x + area.width.saturating_sub(width) / 2,
            y: area.y + area.height.saturating_sub(height) / 2,
            width,
            height,
        };
        self.area = panel;
        Clear.render(panel, buf);
        let block = Block::default()
            .borders(Borders::ALL)
            .title(format!(" TODOs · {} · Esc to close ", self.todos.len()))
            .border_style(Style::default().fg(theme.border))
            .style(Style::default().fg(theme.foreground).bg(theme.background));
        let inner = block.inner(panel);
        block.render(panel, buf);

        let mut lines = Vec::new();
        for (index, todo) in self.todos.iter().enumerate() {
            let (marker, label, color) = match todo.status {
                norte_code_wire::TodoStatus::Pending => ("○", "pending", theme.muted),
                norte_code_wire::TodoStatus::InProgress => ("◉", "in progress", theme.accent),
                norte_code_wire::TodoStatus::Completed => ("●", "completed", theme.success),
            };
            lines.push(Line::from(vec![
                Span::styled(format!("{marker} "), Style::default().fg(color)),
                Span::styled(
                    format!("{:>2}. ", index + 1),
                    Style::default().fg(theme.muted),
                ),
                Span::styled(
                    format!("[{label}] "),
                    Style::default().fg(color).add_modifier(Modifier::BOLD),
                ),
                Span::styled(todo.content.clone(), Style::default().fg(theme.foreground)),
            ]));
            lines.push(Line::default());
        }
        if self.todos.is_empty() {
            lines.push(Line::from(Span::styled(
                "No TODOs in this session.",
                Style::default().fg(theme.muted),
            )));
        }
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .scroll((self.scroll, 0))
            .render(inner, buf);
    }

    fn handle_event(&mut self, event: &InputEvent, _cx: &mut Context) -> Outcome {
        if !self.open {
            return Outcome::Ignored;
        }
        match event {
            InputEvent::Key(key) if key.kind == KeyEventKind::Press => match key.code {
                KeyCode::Esc | KeyCode::Char('q') => {
                    self.close();
                    Outcome::Consumed
                }
                KeyCode::Up => {
                    self.scroll = self.scroll.saturating_sub(1);
                    Outcome::Consumed
                }
                KeyCode::Down => {
                    self.scroll = self.scroll.saturating_add(1);
                    Outcome::Consumed
                }
                KeyCode::PageUp => {
                    self.scroll = self
                        .scroll
                        .saturating_sub(self.area.height.saturating_sub(2));
                    Outcome::Consumed
                }
                KeyCode::PageDown => {
                    self.scroll = self
                        .scroll
                        .saturating_add(self.area.height.saturating_sub(2));
                    Outcome::Consumed
                }
                _ => Outcome::Ignored,
            },
            InputEvent::Mouse(mouse)
                if self
                    .area
                    .contains(ratatui::layout::Position::new(mouse.column, mouse.row)) =>
            {
                match mouse.kind {
                    MouseEventKind::ScrollUp => {
                        self.scroll = self.scroll.saturating_sub(3);
                        Outcome::Consumed
                    }
                    MouseEventKind::ScrollDown => {
                        self.scroll = self.scroll.saturating_add(3);
                        Outcome::Consumed
                    }
                    _ => Outcome::Ignored,
                }
            }
            _ => Outcome::Ignored,
        }
    }
}

#[cfg(test)]
#[path = "todo_overlay_tests.rs"]
mod tests;
