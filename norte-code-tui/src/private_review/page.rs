use super::{Pending, ReviewKind, UiModel, expire};
use crossterm::event::{Event, KeyCode, KeyEventKind};
use std::cell::Cell;
pub(crate) struct Page {
    pub(super) request: Pending,
    pub(super) text: Vec<String>,
    pub(super) offset: usize,
    pub(super) step: Cell<usize>,
    pub(super) end: Cell<bool>,
    pub(super) confirm: bool,
    pub(super) armed_drawn: Cell<bool>,
    pub(super) quiet: bool,
}
impl Page {
    pub(crate) fn awaits_quiet_input(&self) -> bool {
        matches!(self.request.row, ReviewKind::Summary(_)) && self.armed_drawn.get() && !self.quiet
    }
    pub(crate) fn observed_quiet_input(&mut self) {
        self.quiet = self.awaits_quiet_input();
    }
    pub(crate) fn draw(&self, f: &mut ratatui::Frame<'_>) {
        use ratatui::widgets::{Clear, Paragraph};
        let area = f.area();
        f.render_widget(Clear, area);
        let w = usize::from(area.width).max(1);
        let h = usize::from(area.height);
        let rows: Vec<_> = self
            .text
            .iter()
            .flat_map(|l| {
                l.as_bytes()
                    .chunks(w)
                    .filter_map(|s| std::str::from_utf8(s).ok())
            })
            .collect();
        let count = h.saturating_sub(2);
        self.step.set(count);
        self.end
            .set(w >= 25 && count > 0 && self.offset.saturating_add(count) >= rows.len());
        self.armed_drawn.set(self.confirm && self.end.get());
        let hint = if self.confirm {
            "F10: confirm allow once | F9: deny"
        } else if self.end.get() {
            "F8: review allow | F9: deny"
        } else {
            "PgDn: more | F9: deny"
        };
        let title = match self.request.row {
            ReviewKind::Tool(_) => "PRIVATE TOOL REVIEW",
            ReviewKind::Summary(_) => "PRIVATE SUMMARY REVIEW",
        };
        let mut draw = vec![title, hint];
        draw.extend(rows.into_iter().skip(self.offset).take(count));
        f.render_widget(Paragraph::new(draw.join("\n")), area);
    }
}
pub(crate) fn handle(m: &mut UiModel, e: &Event) -> bool {
    match e {
        Event::FocusLost => m.terminal_focused = false,
        Event::FocusGained => m.terminal_focused = true,
        _ => {}
    }
    if expire(m) {
        return true;
    }
    let Some(p) = &mut m.review else { return false };
    let decision = match e {
        Event::Resize(..) => {
            p.offset = 0;
            p.confirm = false;
            p.end.set(false);
            None
        }
        Event::Key(k) if k.kind == KeyEventKind::Press => match k.code {
            KeyCode::F(9) | KeyCode::Esc => Some(false),
            KeyCode::F(10)
                if p.end.get()
                    && p.confirm
                    && (!matches!(p.request.row, ReviewKind::Summary(_)) || p.quiet) =>
            {
                Some(true)
            }
            KeyCode::F(8) if p.end.get() => {
                p.confirm = true;
                p.quiet = false;
                p.armed_drawn.set(false);
                None
            }
            KeyCode::PageDown if !p.end.get() => {
                p.offset = p.offset.saturating_add(p.step.replace(0));
                None
            }
            KeyCode::PageUp => {
                p.confirm = false;
                p.end.set(false);
                p.offset = p.offset.saturating_sub(p.step.get());
                None
            }
            _ => None,
        },
        _ => None,
    };
    if let Some(answer) = decision
        && let Some(p) = m.review.take()
    {
        p.request.answer(answer);
    }
    true
}
