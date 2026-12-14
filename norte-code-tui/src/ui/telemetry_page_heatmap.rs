//! The annual usage heatmap painted above the telemetry charts.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use terminalui::Theme;

use crate::context::human_count;
use crate::usage_calendar::CALENDAR_WEEKS;

use super::{HEATMAP_HERO_ROWS, TelemetryPage};

const LABEL_WIDTH: u16 = 3;
/// The headline above the calendar.
const HERO_LABEL: &str = "tokens burned · all time";
const HERO_UNIT: &str = "tokens";
/// Columns the calendar grid needs before a side card fits beside it.
const SIDE_CARD_MIN_WIDTH: u16 = 16;
const SIDE_CARD_GAP: u16 = 2;
const WEEKDAY_LABELS: [(u16, &str); 3] = [(1, "Mon"), (3, "Wed"), (5, "Fri")];
const LEGEND: [u8; 5] = [0, 1, 2, 3, 4];
const LEGEND_WIDTH: u16 = 15;

impl TelemetryPage {
    #[cfg(test)]
    pub(crate) fn heatmap_area(&self) -> Rect {
        self.heatmap_area
    }

    #[cfg(test)]
    pub(crate) fn heatmap_weeks(&self) -> usize {
        self.heatmap_weeks
    }

    /// Tokens the whole history burned, the number the hero shows.
    #[cfg(test)]
    pub(crate) fn historical_tokens(&self) -> u64 {
        self.historical_tokens
    }

    pub(super) fn paint_heatmap(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        self.heatmap_area = area;
        let Some(grid_width) = area.width.checked_sub(LABEL_WIDTH) else {
            return;
        };
        let weeks = usize::from(grid_width).min(CALENDAR_WEEKS);
        self.heatmap_weeks = weeks;
        if area.height == 0 || weeks == 0 {
            return;
        }
        buf.set_style(area, Style::default().bg(theme.background));
        let hero = Rect {
            height: HEATMAP_HERO_ROWS.min(area.height),
            ..area
        };
        self.paint_hero(hero, buf, theme);
        let calendar = Rect {
            y: area.y.saturating_add(hero.height),
            height: area.height.saturating_sub(hero.height),
            ..area
        };
        if calendar.height == 0 {
            return;
        }
        // The grid keeps the calendar's natural width; the rest of the row
        // goes to the side card instead of empty space.
        let natural = u16::try_from(CALENDAR_WEEKS)
            .unwrap_or(u16::MAX)
            .saturating_add(LABEL_WIDTH)
            .saturating_add(LEGEND_WIDTH);
        let side_width = area.width.saturating_sub(natural);
        let show_side = side_width >= SIDE_CARD_MIN_WIDTH;
        let grid_width = if show_side {
            u16::try_from(CALENDAR_WEEKS).unwrap_or(u16::MAX)
        } else {
            calendar.width.saturating_sub(LABEL_WIDTH)
        };
        let weeks = usize::from(grid_width).min(CALENDAR_WEEKS);
        self.heatmap_weeks = weeks;
        if weeks == 0 {
            return;
        }
        let grid_x = calendar.x.saturating_add(LABEL_WIDTH);
        let first_week = CALENDAR_WEEKS.saturating_sub(weeks);
        self.paint_heatmap_labels(calendar, grid_x, first_week, weeks, buf, theme);
        self.paint_heatmap_cells(calendar, grid_x, first_week, weeks, buf, theme);
        Self::paint_heatmap_legend(calendar, grid_x, weeks, buf, theme);
        if show_side {
            let card = Rect {
                x: calendar
                    .x
                    .saturating_add(natural)
                    .saturating_add(SIDE_CARD_GAP),
                width: side_width.saturating_sub(SIDE_CARD_GAP),
                ..calendar
            };
            self.paint_side_stats(card, buf, theme);
        }
    }

    /// The headline above the calendar: one number, the tokens burned in the
    /// whole recorded history.
    fn paint_hero(&self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        if area.height == 0 || area.width < 10 {
            return;
        }
        let label = Style::default().fg(theme.muted);
        buf.set_stringn(
            area.x.saturating_add(LABEL_WIDTH),
            area.y,
            HERO_LABEL,
            usize::from(area.width.saturating_sub(LABEL_WIDTH)),
            label,
        );
        let number_y = area.y.saturating_add(1);
        if number_y >= area.bottom() {
            return;
        }
        let number = grouped_tokens(self.historical_tokens);
        let number_width = u16::try_from(number.chars().count()).unwrap_or(u16::MAX);
        buf.set_stringn(
            area.x.saturating_add(LABEL_WIDTH),
            number_y,
            &number,
            usize::from(area.width.saturating_sub(LABEL_WIDTH)),
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD),
        );
        let unit_x = area
            .x
            .saturating_add(LABEL_WIDTH)
            .saturating_add(number_width)
            .saturating_add(1);
        if unit_x < area.right() {
            buf.set_stringn(unit_x, number_y, HERO_UNIT, 6, label);
        }
        if area.height > 2 {
            let rule_width = area.width.saturating_sub(LABEL_WIDTH);
            let rule = "─".repeat(usize::from(rule_width));
            buf.set_stringn(
                area.x.saturating_add(LABEL_WIDTH),
                area.y.saturating_add(2),
                &rule,
                usize::from(rule_width),
                Style::default().fg(theme.border),
            );
        }
    }

    /// Fills the space the calendar leaves to its right with the report's
    /// headline figures, each on its own label and value line.
    fn paint_side_stats(&self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        if area.width < 14 || area.height == 0 {
            return;
        }
        let totals = self.overview;
        let rows = [
            ("requests", totals.requests.to_string()),
            ("input", format!("{} tok", human_count(totals.input))),
            ("output", format!("{} tok", human_count(totals.output))),
            ("cache", format!("{} tok", human_count(totals.cache_read))),
            ("hit rate", format!("{:.0}%", totals.cache_rate())),
        ];
        let value_style = Style::default().fg(theme.foreground);
        let label_style = Style::default().fg(theme.muted);
        for (index, (label, value)) in rows.iter().enumerate() {
            let y = area
                .y
                .saturating_add(u16::try_from(index).unwrap_or(u16::MAX));
            if y >= area.bottom() {
                break;
            }
            buf.set_stringn(area.x, y, label, usize::from(area.width), label_style);
            let label_width = u16::try_from(label.len()).unwrap_or(u16::MAX);
            let value_x = area.x.saturating_add(label_width).saturating_add(1);
            if value_x < area.right() {
                buf.set_stringn(
                    value_x,
                    y,
                    value,
                    usize::from(area.right().saturating_sub(value_x)),
                    value_style,
                );
            }
        }
    }

    fn paint_heatmap_labels(
        &self,
        area: Rect,
        grid_x: u16,
        first_week: usize,
        weeks: usize,
        buf: &mut Buffer,
        theme: &Theme,
    ) {
        let muted = Style::default().fg(theme.muted);
        for (weekday, label) in WEEKDAY_LABELS {
            let y = area.y.saturating_add(1).saturating_add(weekday);
            if y < area.bottom() {
                buf.set_stringn(area.x, y, label, usize::from(LABEL_WIDTH), muted);
            }
        }
        for (week, name) in self.usage_calendar.month_labels() {
            let Some(display) = week.checked_sub(first_week) else {
                continue;
            };
            if display >= weeks {
                continue;
            }
            let x = grid_x.saturating_add(u16::try_from(display).unwrap_or(u16::MAX));
            buf.set_stringn(x, area.y, name, name.len(), muted);
        }
    }

    fn paint_heatmap_cells(
        &self,
        area: Rect,
        grid_x: u16,
        first_week: usize,
        weeks: usize,
        buf: &mut Buffer,
        theme: &Theme,
    ) {
        for display in 0..weeks {
            let x = grid_x.saturating_add(u16::try_from(display).unwrap_or(u16::MAX));
            let source = first_week.saturating_add(display);
            for weekday in 0..7u16 {
                let y = area.y.saturating_add(1).saturating_add(weekday);
                if y >= area.bottom() {
                    break;
                }
                let cell = &mut buf[(x, y)];
                if self.usage_calendar.is_future(source, usize::from(weekday)) {
                    cell.set_symbol(" ")
                        .set_style(Style::default().bg(theme.background));
                    continue;
                }
                let level = self.usage_calendar.level(source, usize::from(weekday));
                let symbol = match level {
                    1 => "▪",
                    2 => "■",
                    3..=4 => "●",
                    _ => "·",
                };
                cell.set_symbol(symbol)
                    .set_style(Style::default().fg(level_color(theme, level)));
            }
        }
    }

    fn paint_heatmap_legend(
        area: Rect,
        grid_x: u16,
        weeks: usize,
        buf: &mut Buffer,
        theme: &Theme,
    ) {
        let legend_x = grid_x
            .saturating_add(u16::try_from(weeks).unwrap_or(u16::MAX))
            .saturating_add(1);
        if legend_x.saturating_add(LEGEND_WIDTH) > area.x.saturating_add(area.width) {
            return;
        }
        let muted = Style::default().fg(theme.muted);
        buf.set_stringn(legend_x, area.y, "less", 4, muted);
        for (index, level) in LEGEND.iter().enumerate() {
            let x = legend_x
                .saturating_add(5)
                .saturating_add(u16::try_from(index).unwrap_or(u16::MAX));
            let symbol = match level {
                1 => "▪",
                2 => "■",
                3..=4 => "●",
                _ => "·",
            };
            buf[(x, area.y)]
                .set_symbol(symbol)
                .set_fg(level_color(theme, *level));
        }
        buf.set_stringn(legend_x.saturating_add(11), area.y, "more", 4, muted);
    }
}

pub(super) fn grouped_tokens(tokens: u64) -> String {
    let digits = tokens.to_string();
    let mut grouped = String::with_capacity(digits.len().saturating_add(digits.len() / 3));
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && digits.len().saturating_sub(index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

fn level_color(theme: &Theme, level: u8) -> Color {
    match level {
        0 => theme.border,
        1 => blend(theme.background, theme.primary, 44),
        2 => blend(theme.background, theme.primary, 66),
        3 => blend(theme.background, theme.primary, 84),
        _ => theme.primary,
    }
}

fn blend(from: Color, to: Color, percent: u16) -> Color {
    let (Color::Rgb(from_red, from_green, from_blue), Color::Rgb(to_red, to_green, to_blue)) =
        (from, to)
    else {
        return to;
    };
    Color::Rgb(
        mix(from_red, to_red, percent),
        mix(from_green, to_green, percent),
        mix(from_blue, to_blue, percent),
    )
}

fn mix(from: u8, to: u8, percent: u16) -> u8 {
    let delta = i32::from(to).saturating_sub(i32::from(from));
    let value = i32::from(from).saturating_add(delta.saturating_mul(i32::from(percent)) / 100);
    u8::try_from(value).unwrap_or(255)
}
