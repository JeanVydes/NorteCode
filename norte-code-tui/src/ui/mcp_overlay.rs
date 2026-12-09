//! MCP servers of the attached agent, opened by `/agent mcp`.

#[path = "mcp_overlay_render.rs"]
mod render;

use std::any::Any;
use std::time::Duration;

use crossterm::event::{KeyCode, MouseButton, MouseEventKind};
use ratatui::{
    buffer::Buffer,
    layout::{Position, Rect},
};
use serde::Serialize;
use terminalui::{Context, InputEvent, Outcome, Theme, View};

use norte_code_client::McpCatalog;

/// What a key asks the overlay's owner to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum McpOverlayAction {
    /// Turn the selected server on or off.
    Toggle {
        /// The server's name.
        server: String,
        /// Whether it is on.
        enabled: bool,
    },
    /// Forget the selected server.
    Remove {
        /// The server's name.
        server: String,
    },
}

#[derive(Default, Serialize)]
pub(crate) struct McpOverlay {
    open: bool,
    #[serde(skip)]
    catalog: McpCatalog,
    selected: usize,
    offset: usize,
    loading: bool,
    error: Option<String>,
    #[serde(skip)]
    actions: Vec<McpOverlayAction>,
    #[serde(skip)]
    area: Rect,
    #[serde(skip)]
    list_area: Rect,
    #[serde(skip)]
    elapsed: Duration,
}

impl McpOverlay {
    /// Opens the overlay on a catalogue, refreshing it first.
    pub(crate) fn open(&mut self) {
        self.open = true;
        self.selected = 0;
        self.offset = 0;
        self.loading = true;
        self.error = None;
    }

    pub(crate) fn is_open(&self) -> bool {
        self.open
    }

    /// The servers of the last answer, for a completion that names them.
    pub(crate) fn server_names(&self) -> Vec<String> {
        self.catalog
            .servers
            .iter()
            .map(|server| server.name.clone())
            .chain(
                self.catalog
                    .failures
                    .iter()
                    .map(|failure| failure.name.clone()),
            )
            .collect()
    }

    /// Replaces the listed servers with a fresh answer.
    pub(crate) fn loaded(&mut self, catalog: McpCatalog) {
        self.catalog = catalog;
        self.selected = self
            .selected
            .min(self.catalog.servers.len().saturating_sub(1));
        self.loading = false;
        self.error = None;
    }

    /// Reports a refresh that failed, keeping the last list.
    pub(crate) fn fail(&mut self, error: String) {
        self.loading = false;
        self.error = Some(error);
    }

    /// Takes what the user asked for since the last drain.
    pub(crate) fn take_actions(&mut self) -> Vec<McpOverlayAction> {
        std::mem::take(&mut self.actions)
    }

    fn selected_server(&self) -> Option<&norte_code_wire::McpInfo> {
        self.catalog.servers.get(self.selected)
    }

    fn move_selection(&mut self, amount: isize) {
        self.selected = self
            .selected
            .saturating_add_signed(amount)
            .min(self.catalog.servers.len().saturating_sub(1));
    }
}

impl View for McpOverlay {
    fn as_any(&mut self) -> &mut dyn Any {
        self
    }

    fn as_any_ref(&self) -> &dyn Any {
        self
    }

    fn tick(&mut self, delta: Duration, _cx: &mut Context) {
        if self.open {
            self.elapsed = self.elapsed.saturating_add(delta);
        }
    }

    fn focusable(&self) -> bool {
        self.open
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, _cx: &mut Context, theme: &Theme) {
        render::paint(self, area, buf, theme);
    }

    fn handle_event(&mut self, event: &InputEvent, _cx: &mut Context) -> Outcome {
        if !self.open {
            return Outcome::Ignored;
        }
        match event {
            InputEvent::Key(key) if key.kind == crossterm::event::KeyEventKind::Press => {
                match key.code {
                    KeyCode::Esc | KeyCode::Char('q') => self.open = false,
                    KeyCode::Up | KeyCode::Char('k') => self.move_selection(-1),
                    KeyCode::Down | KeyCode::Char('j') => self.move_selection(1),
                    KeyCode::PageUp | KeyCode::PageDown => {
                        self.move_selection(super::inventory_layout::page_delta(
                            self.list_area.height,
                            key.code == KeyCode::PageDown,
                        ));
                    }
                    KeyCode::Home => self.selected = 0,
                    KeyCode::End => self.selected = self.catalog.servers.len().saturating_sub(1),
                    KeyCode::Enter | KeyCode::Char(' ') => {
                        if let Some(server) = self.selected_server() {
                            self.actions.push(McpOverlayAction::Toggle {
                                server: server.name.clone(),
                                enabled: !server.active,
                            });
                        }
                    }
                    KeyCode::Char('d') => {
                        if let Some(server) = self.selected_server() {
                            self.actions.push(McpOverlayAction::Remove {
                                server: server.name.clone(),
                            });
                        }
                    }
                    _ => return Outcome::Ignored,
                }
            }
            InputEvent::Mouse(mouse)
                if self.area.contains(Position::new(mouse.column, mouse.row)) =>
            {
                match mouse.kind {
                    MouseEventKind::ScrollUp => self.move_selection(-3),
                    MouseEventKind::ScrollDown => self.move_selection(3),
                    MouseEventKind::Down(MouseButton::Left)
                        if self
                            .list_area
                            .contains(Position::new(mouse.column, mouse.row)) =>
                    {
                        let index = self.offset.saturating_add(
                            usize::from(mouse.row.saturating_sub(self.list_area.y)) / 2,
                        );
                        if index < self.catalog.servers.len() {
                            self.selected = index;
                        }
                    }
                    MouseEventKind::Down(_)
                    | MouseEventKind::Up(_)
                    | MouseEventKind::Drag(_)
                    | MouseEventKind::Moved => {}
                    _ => return Outcome::Ignored,
                }
            }
            _ => return Outcome::Ignored,
        }
        Outcome::Consumed
    }
}
