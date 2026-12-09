//! A list and Markdown preview of saved plans.
use super::markdown::{Markdown, open_link};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, MouseButton, MouseEvent, MouseEventKind};
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use serde::Serialize;
use std::any::Any;
use terminalui::{Context, InputEvent, Outcome, Theme, View};

#[path = "plan_overlay_document.rs"]
mod document;
#[path = "plan_overlay_render.rs"]
mod render;

/// The plan currently shown, if any.
#[derive(Serialize, Default)]
pub(crate) struct PlanOverlay {
    #[serde(skip)]
    elapsed: std::time::Duration,
    #[serde(skip)]
    plans: Option<Vec<norte_code_wire::PlanSummary>>,
    #[serde(skip)]
    list_selected: usize,
    #[serde(skip)]
    list_offset: usize,
    #[serde(skip)]
    list_body: Rect,
    #[serde(skip)]
    plan: Option<norte_code_wire::PlanSummary>,
    #[serde(skip)]
    doc: Markdown,
    #[serde(skip)]
    doc_theme: Option<Theme>,
    #[serde(skip)]
    width: u16,
    #[serde(skip)]
    scroll: u16,
    #[serde(skip)]
    area: Rect,
    #[serde(skip)]
    body: Rect,
}

impl PlanOverlay {
    pub(crate) fn open_list(&mut self, plans: Vec<norte_code_wire::PlanSummary>) {
        self.close();
        self.plans = Some(plans);
        self.list_selected = 0;
        self.list_offset = 0;
    }

    pub(crate) fn sync_plans(&mut self, plans: &[norte_code_wire::PlanSummary]) {
        if let Some(current) = self.plans.as_mut()
            && current != plans
        {
            current.clone_from(&plans.to_vec());
            self.list_selected = self.list_selected.min(current.len().saturating_sub(1));
        }
    }

    /// Show a plan from the beginning, as a read-only preview.
    pub(crate) fn open(&mut self, plan: norte_code_wire::PlanSummary) {
        self.plan = Some(plan);
        self.reset_interaction();
    }

    fn reset_interaction(&mut self) {
        self.doc = Markdown::default();
        self.doc_theme = None;
        self.width = 0;
        self.scroll = 0;
        self.area = Rect::new(0, 0, 0, 0);
        self.body = Rect::new(0, 0, 0, 0);
    }

    /// Whether a plan is showing.
    pub(crate) fn is_open(&self) -> bool {
        self.plan.is_some() || self.plans.is_some()
    }

    /// The plan currently showing.
    #[cfg(test)]
    pub(crate) fn plan(&self) -> Option<&norte_code_wire::PlanSummary> {
        self.plan.as_ref()
    }

    /// Close the overlay.
    pub(crate) fn close(&mut self) {
        self.plans = None;
        self.plan = None;
        self.doc = Markdown::default();
        self.doc_theme = None;
        self.scroll = 0;
        self.body = Rect::new(0, 0, 0, 0);
    }

    fn scroll_document(&mut self, rows: i16) {
        let max = self
            .doc
            .lines
            .len()
            .saturating_sub(usize::from(self.body.height));
        let next = usize::from(self.scroll).saturating_add_signed(isize::from(rows));
        self.scroll = u16::try_from(next.min(max)).unwrap_or(u16::MAX);
    }

    fn scroll_to(&mut self, top: bool, lines: usize) {
        let max = lines.saturating_sub(usize::from(self.body.height));
        let target = if top { 0 } else { max };
        self.scroll = u16::try_from(target).unwrap_or(u16::MAX);
    }

    fn handle_mouse(&mut self, mouse: MouseEvent) -> Outcome {
        if self.plan.is_none() && self.plans.is_some() {
            return match mouse.kind {
                MouseEventKind::ScrollUp
                    if self
                        .list_body
                        .contains(Position::new(mouse.column, mouse.row)) =>
                {
                    self.list_move(-3);
                    Outcome::Consumed
                }
                MouseEventKind::ScrollDown
                    if self
                        .list_body
                        .contains(Position::new(mouse.column, mouse.row)) =>
                {
                    self.list_move(3);
                    Outcome::Consumed
                }
                MouseEventKind::Down(MouseButton::Left)
                    if self
                        .list_body
                        .contains(Position::new(mouse.column, mouse.row)) =>
                {
                    let index = self
                        .list_offset
                        .saturating_add(usize::from(mouse.row.saturating_sub(self.list_body.y)));
                    if self.plans.as_ref().is_some_and(|plans| index < plans.len()) {
                        self.list_selected = index;
                        self.open_selected();
                    }
                    Outcome::Consumed
                }
                _ => Outcome::Ignored,
            };
        }
        match mouse.kind {
            MouseEventKind::ScrollUp => {
                self.scroll_document(-3);
                Outcome::Consumed
            }
            MouseEventKind::ScrollDown => {
                self.scroll_document(3);
                Outcome::Consumed
            }
            MouseEventKind::Down(MouseButton::Left) => self.handle_click(mouse),
            _ => Outcome::Ignored,
        }
    }

    fn handle_click(&mut self, mouse: MouseEvent) -> Outcome {
        if !self.body.contains(Position::new(mouse.column, mouse.row))
            || mouse.column < self.body.x.saturating_add(7)
            || mouse.column >= self.body.right().saturating_sub(2)
        {
            return Outcome::Ignored;
        }
        let row = usize::from(mouse.row.saturating_sub(self.body.y));
        let column = usize::from(mouse.column.saturating_sub(self.body.x).saturating_sub(7));
        let doc_row = row.saturating_add(usize::from(self.scroll));
        if let Some(url) = self.doc.link_at(doc_row, column) {
            open_link(url);
            Outcome::Consumed
        } else {
            Outcome::Ignored
        }
    }

    fn handle_key(&mut self, key: &KeyEvent) -> Outcome {
        if self.plan.is_none() && self.plans.is_some() {
            return match key.code {
                KeyCode::Esc => {
                    self.close();
                    Outcome::Consumed
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    self.list_move(-1);
                    Outcome::Consumed
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    self.list_move(1);
                    Outcome::Consumed
                }
                KeyCode::Enter => {
                    self.open_selected();
                    Outcome::Consumed
                }
                _ => Outcome::Ignored,
            };
        }
        self.handle_preview_key(key)
    }

    fn scroll_page(&mut self, down: bool) {
        let rows = i16::try_from(self.body.height.saturating_sub(1).max(1)).unwrap_or(i16::MAX);
        self.scroll_document(if down { rows } else { rows.saturating_neg() });
    }

    fn handle_preview_key(&mut self, key: &KeyEvent) -> Outcome {
        match key.code {
            KeyCode::Esc => {
                if self.plans.is_some() {
                    self.plan = None;
                } else {
                    self.close();
                }
                Outcome::Consumed
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.scroll_document(-1);
                Outcome::Consumed
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.scroll_document(1);
                Outcome::Consumed
            }
            KeyCode::PageUp | KeyCode::PageDown => {
                self.scroll_page(key.code == KeyCode::PageDown);
                Outcome::Consumed
            }
            KeyCode::Home | KeyCode::Char('g') => {
                self.scroll_to(true, self.doc.lines.len());
                Outcome::Consumed
            }
            KeyCode::End | KeyCode::Char('G') => {
                self.scroll_to(false, self.doc.lines.len());
                Outcome::Consumed
            }
            _ => Outcome::Ignored,
        }
    }

    fn list_move(&mut self, delta: isize) {
        let len = self.plans.as_ref().map_or(0, Vec::len);
        self.list_selected = self
            .list_selected
            .saturating_add_signed(delta)
            .min(len.saturating_sub(1));
    }

    fn open_selected(&mut self) {
        if let Some(plan) = self
            .plans
            .as_ref()
            .and_then(|plans| plans.get(self.list_selected))
            .cloned()
        {
            self.open(plan);
        }
    }
}

impl View for PlanOverlay {
    fn as_any(&mut self) -> &mut dyn Any {
        self
    }
    fn as_any_ref(&self) -> &dyn Any {
        self
    }
    fn focusable(&self) -> bool {
        true
    }

    fn tick(&mut self, delta: std::time::Duration, _cx: &mut Context) {
        if self.is_open() {
            self.elapsed = self.elapsed.saturating_add(delta);
        }
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, _cx: &mut Context, theme: &Theme) {
        self.paint(area, buf, theme);
    }

    fn handle_event(&mut self, event: &InputEvent, _cx: &mut Context) -> Outcome {
        if !self.is_open() {
            return Outcome::Ignored;
        }
        match event {
            InputEvent::Mouse(mouse)
                if self.area.contains(Position::new(mouse.column, mouse.row)) =>
            {
                let _ = self.handle_mouse(*mouse);
                Outcome::Consumed
            }
            InputEvent::Key(key) if key.kind == KeyEventKind::Press => self.handle_key(key),
            InputEvent::Key(_) | InputEvent::Mouse(_) | InputEvent::Paste(_) => Outcome::Consumed,
            _ => Outcome::Ignored,
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/ui/plan_overlay.rs"]
mod tests;
