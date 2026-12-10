//! Keyboard and mouse commands for each telemetry pane.
use super::{CHART_ROWS, LeaderboardClick, Outcome, TelemetryPage, TelemetryView};
impl TelemetryPage {
    pub(in crate::ui::telemetry_page) fn handle_mouse(
        &mut self,
        mouse: crossterm::event::MouseEvent,
    ) -> Option<Outcome> {
        use crossterm::event::MouseEventKind;
        match self.view {
            TelemetryView::Charts => {
                if self.chart_scroll.handle_mouse(mouse, CHART_ROWS) {
                    return Some(Outcome::Consumed);
                }
                if !matches!(
                    mouse.kind,
                    MouseEventKind::ScrollUp | MouseEventKind::ScrollDown
                ) {
                    return None;
                }
                let chart = self.chart_areas.iter().position(|area| {
                    mouse.column >= area.x
                        && mouse.column < area.x.saturating_add(area.width)
                        && mouse.row >= area.y
                        && mouse.row < area.y.saturating_add(area.height)
                });
                let delta = if mouse.kind == MouseEventKind::ScrollUp {
                    -3
                } else {
                    3
                };
                if chart.is_some() {
                    self.scroll_chart_history(delta);
                    return Some(Outcome::Consumed);
                }
                if !self.chart_grid
                    && mouse.column >= self.chart_viewport.x
                    && mouse.column < self.chart_viewport.right()
                    && mouse.row >= self.chart_viewport.y
                    && mouse.row < self.chart_viewport.bottom()
                {
                    self.chart_scroll.scroll(delta, CHART_ROWS);
                    return Some(Outcome::Consumed);
                }
                None
            }
            TelemetryView::Leaderboards => match self.leaderboard.handle_mouse(mouse) {
                LeaderboardClick::Tab => {
                    self.rebuild_leaderboard();
                    Some(Outcome::Consumed)
                }
                LeaderboardClick::Row => Some(Outcome::Consumed),
                LeaderboardClick::None => None,
            },
            TelemetryView::Sessions | TelemetryView::Requests => None,
        }
    }

    pub(super) fn handle_chart_key(&mut self, key: crossterm::event::KeyEvent) -> Option<Outcome> {
        use crossterm::event::{KeyCode, KeyModifiers};
        if self.view != TelemetryView::Charts {
            return None;
        }
        match key.code {
            KeyCode::Up | KeyCode::PageUp => {
                self.scroll_chart_view(if key.code == KeyCode::Up { -3 } else { -6 });
            }
            KeyCode::Down | KeyCode::PageDown => {
                self.scroll_chart_view(if key.code == KeyCode::Down { 3 } else { 6 });
            }
            KeyCode::Char('[') => self.cycle_interval(true),
            KeyCode::Char(']') => self.cycle_interval(false),
            KeyCode::Char('d') if key.modifiers == KeyModifiers::NONE => {
                self.cycle_chart_density();
            }
            KeyCode::Char('c') if key.modifiers == KeyModifiers::NONE => {
                self.cycle_chart_contrast();
            }
            KeyCode::Char('v') if key.modifiers == KeyModifiers::NONE => {
                self.cycle_chart_dot_size();
            }
            KeyCode::Char('g') if key.modifiers == KeyModifiers::NONE => self.cycle_chart_glyphs(),
            KeyCode::Char('+' | '=')
                if matches!(key.modifiers, KeyModifiers::NONE | KeyModifiers::SHIFT) =>
            {
                self.zoom_chart_window(1.25);
            }
            KeyCode::Char('-' | '_')
                if matches!(key.modifiers, KeyModifiers::NONE | KeyModifiers::SHIFT) =>
            {
                self.zoom_chart_window(0.8);
            }
            _ => return None,
        }
        Some(Outcome::Consumed)
    }
}
