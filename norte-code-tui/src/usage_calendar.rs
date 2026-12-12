//! A GitHub-shaped year of usage, aggregated by calendar day.
//!
//! Columns are weeks starting on Sunday, rows are weekdays. Each cell holds
//! the input plus output tokens burned on that day. The window ends today, so
//! the last week is partial; its remaining days are reported as future.

use chrono::{Datelike, Duration, Month, NaiveDate};
use norte_code_wire::TelemetryOverview;

/// Weeks drawn by the annual heatmap.
pub(crate) const CALENDAR_WEEKS: usize = 52;
/// Cells in the grid: one per weekday in every week.
pub(crate) const CALENDAR_DAYS: usize = CALENDAR_WEEKS * 7;

/// Token usage for the trailing year, with display levels computed once.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct UsageCalendar {
    /// Sunday of the oldest week in the grid.
    start: NaiveDate,
    /// Last day counted, normally today.
    end: NaiveDate,
    /// Input plus output tokens, indexed from `start`.
    tokens: Vec<u64>,
    /// Relative intensity from 0 to 4, indexed like `tokens`.
    levels: Vec<u8>,
    /// Month changes, as `(week, short name)` pairs.
    month_labels: Vec<(usize, &'static str)>,
}

impl UsageCalendar {
    /// Aggregate an overview into the 52 weeks ending on `end`.
    pub(crate) fn from_overview(overview: Option<&TelemetryOverview>, end: NaiveDate) -> Self {
        let sunday_offset = i64::from(end.weekday().num_days_from_sunday());
        let current_sunday = end
            .checked_sub_signed(Duration::days(sunday_offset))
            .unwrap_or(end);
        let start = current_sunday
            .checked_sub_signed(Duration::days(51 * 7))
            .unwrap_or(current_sunday);
        let mut tokens: Vec<u64> = vec![0; CALENDAR_DAYS];
        if let Some(overview) = overview {
            // The server's daily buckets are the same days this calendar draws.
            for bucket in &overview.daily {
                let Ok(date) = NaiveDate::parse_from_str(&bucket.bucket, "%Y-%m-%d") else {
                    continue;
                };
                if date > end {
                    continue;
                }
                let Ok(offset) = usize::try_from(date.signed_duration_since(start).num_days())
                else {
                    continue;
                };
                let Some(cell) = tokens.get_mut(offset) else {
                    continue;
                };
                *cell = (*cell).saturating_add(bucket.input);
                *cell = (*cell).saturating_add(bucket.output);
            }
        }
        let levels = levels(&tokens);
        let month_labels = month_labels(start, end);
        Self {
            start,
            end,
            tokens,
            levels,
            month_labels,
        }
    }

    /// Intensity of one day, from 0 for unused to 4 for the busiest tier.
    pub(crate) fn level(&self, week: usize, weekday: usize) -> u8 {
        cell_index(week, weekday)
            .and_then(|index| self.levels.get(index))
            .copied()
            .unwrap_or(0)
    }

    /// Tokens burned on one day.
    #[cfg(test)]
    pub(crate) fn tokens(&self, week: usize, weekday: usize) -> u64 {
        cell_index(week, weekday)
            .and_then(|index| self.tokens.get(index))
            .copied()
            .unwrap_or(0)
    }

    /// Whether a cell belongs to the current week after today.
    pub(crate) fn is_future(&self, week: usize, weekday: usize) -> bool {
        let Some(index) = cell_index(week, weekday).and_then(|index| i64::try_from(index).ok())
        else {
            return false;
        };
        let Some(date) = self.start.checked_add_signed(Duration::days(index)) else {
            return false;
        };
        date > self.end
    }

    /// Where month names belong on the week axis.
    pub(crate) fn month_labels(&self) -> &[(usize, &'static str)] {
        &self.month_labels
    }

    /// Tokens burned in the whole window.
    #[cfg(test)]
    pub(crate) fn total_tokens(&self) -> u64 {
        self.tokens.iter().copied().fold(0, u64::saturating_add)
    }
}

fn cell_index(week: usize, weekday: usize) -> Option<usize> {
    if week >= CALENDAR_WEEKS || weekday >= 7 {
        return None;
    }
    week.checked_mul(7)?.checked_add(weekday)
}

fn levels(tokens: &[u64]) -> Vec<u8> {
    let mut active: Vec<u64> = tokens.iter().copied().filter(|value| *value > 0).collect();
    active.sort_unstable();
    tokens
        .iter()
        .map(|value| match *value {
            0 => 0,
            value => {
                let rank = active.partition_point(|candidate| *candidate <= value);
                u8::try_from(rank.saturating_mul(4).div_ceil(active.len()))
                    .unwrap_or(4)
                    .clamp(1, 4)
            }
        })
        .collect()
}

fn month_labels(start: NaiveDate, end: NaiveDate) -> Vec<(usize, &'static str)> {
    let mut labels = Vec::new();
    let mut previous = None;
    for week in 0..CALENDAR_WEEKS {
        let Some(offset) = cell_index(week, 3).and_then(|i| i64::try_from(i).ok()) else {
            break;
        };
        let Some(midweek) = start.checked_add_signed(Duration::days(offset)) else {
            break;
        };
        if midweek > end {
            break;
        }
        let Ok(month) = Month::try_from(u8::try_from(midweek.month()).unwrap_or(0)) else {
            break;
        };
        if previous != Some(month) {
            let first_of_month = NaiveDate::from_ymd_opt(midweek.year(), midweek.month(), 1);
            if first_of_month.is_some_and(|first| first >= start) {
                labels.push((week, month_name(month)));
            }
            previous = Some(month);
        }
    }
    labels
}

fn month_name(month: Month) -> &'static str {
    match month {
        Month::January => "Jan",
        Month::February => "Feb",
        Month::March => "Mar",
        Month::April => "Apr",
        Month::May => "May",
        Month::June => "Jun",
        Month::July => "Jul",
        Month::August => "Aug",
        Month::September => "Sep",
        Month::October => "Oct",
        Month::November => "Nov",
        Month::December => "Dec",
    }
}

#[cfg(test)]
#[path = "../tests/unit/usage_calendar.rs"]
mod tests;
