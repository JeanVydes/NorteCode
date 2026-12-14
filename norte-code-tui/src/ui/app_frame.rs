//! The main frame: header, page tabs, session tabs, content, composer, status.
//!
//! A custom view so the six composer rows go back to the tab pane outside Chat
//! instead of staying reserved as an empty box.
//!
//! The session strip is its own band under the header, so an open conversation
//! is always one click away no matter which page tab is showing.

use std::any::Any;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use serde::Serialize;
use terminalui::{Context, InputEvent, Node, Outcome, Theme, View};

/// The bands of the main frame.
#[derive(Serialize)]
pub(crate) struct AppFrame {
    show_chat_chrome: bool,
    show_session_tabs: bool,
    children: Vec<Node>,
}

impl AppFrame {
    /// Compose the frame from its bands.
    pub(crate) fn new(children: Vec<Node>, show_chat_chrome: bool) -> Self {
        Self {
            show_chat_chrome,
            show_session_tabs: false,
            children,
        }
    }

    /// Show the composer and status bands only on the chat tab.
    pub(crate) fn set_show_chat_chrome(&mut self, show: bool) {
        self.show_chat_chrome = show;
    }

    /// Show the strip of open sessions only while any is open.
    pub(crate) fn set_show_session_tabs(&mut self, show: bool) {
        self.show_session_tabs = show;
    }
}

impl View for AppFrame {
    fn as_any(&mut self) -> &mut dyn Any {
        self
    }
    fn as_any_ref(&self) -> &dyn Any {
        self
    }
    fn children(&self) -> &[Node] {
        &self.children
    }
    fn children_mut(&mut self) -> &mut [Node] {
        &mut self.children
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, cx: &mut Context, theme: &Theme) {
        buf.set_style(area, ratatui::style::Style::default().bg(theme.background));
        let header_height = u16::from(area.height > 1);
        let tabs_present = self.show_session_tabs && self.children.len() > 4;
        let session_tabs_height = u16::from(tabs_present && area.height >= 9);
        let status_height = u16::from(self.show_chat_chrome && area.height >= 7);
        let room = area
            .height
            .saturating_sub(header_height)
            .saturating_sub(session_tabs_height)
            .saturating_sub(status_height);
        let composer_height = if self.show_chat_chrome {
            if room >= 10 {
                6
            } else {
                room.saturating_sub(1).min(3)
            }
        } else {
            0
        };
        let middle_height = room.saturating_sub(composer_height);
        let inset = u16::from(area.width >= 60);
        let margin = u16::from(middle_height >= 12);
        let mut remaining = area;
        let mut band = |height: u16| {
            let row = Rect {
                height: height.min(remaining.height),
                ..remaining
            };
            remaining.y = remaining.y.saturating_add(row.height);
            remaining.height = remaining.height.saturating_sub(row.height);
            row
        };
        let bands = [
            band(header_height),
            band(session_tabs_height),
            band(middle_height).inner(ratatui::layout::Margin::new(inset, margin)),
            band(composer_height).inner(ratatui::layout::Margin::new(inset, 0)),
            band(status_height).inner(ratatui::layout::Margin::new(inset, 0)),
        ];
        for (index, child) in self.children.iter_mut().enumerate() {
            if let Some(rect) = bands.get(index)
                && rect.height > 0
            {
                // Through the node, not its view: the node is what enters the
                // child's styles into the context, and a view rendered directly
                // never sees them (the composer's box, the status bar's colors).
                child.render(*rect, buf, cx, theme);
            } else if child.view.focusable() {
                // Keep the focus counter in step with the tree's count_focusable.
                let _ = cx.is_focused();
            }
        }
    }

    fn handle_event(&mut self, _event: &InputEvent, _cx: &mut Context) -> Outcome {
        Outcome::Ignored
    }
}
