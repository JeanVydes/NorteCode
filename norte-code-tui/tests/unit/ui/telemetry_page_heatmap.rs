//! The annual heatmap paints burned tokens above the chart stack.

use std::sync::Arc;

use chrono::{Datelike, Duration, Utc};
use norte_code_wire::{SeriesBucket, TelemetryOverview};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use terminalui::{Theme, Tree};

use super::{HEATMAP_HERO_ROWS, HEATMAP_ROWS, TelemetryPage};
use crate::theme::{ThemeChoice, ThemeKind};
use crate::ui::{build_tree, refresh_views, sync_views};
use crate::ui_model::{Tab, UiModel};
use crate::usage_calendar::CALENDAR_WEEKS;

fn report() -> TelemetryOverview {
    let today = Utc::now().date_naive();
    let daily = (0..4i64)
        .map(|index| {
            let day = today
                .checked_sub_signed(Duration::days(index))
                .unwrap_or(today);
            SeriesBucket {
                bucket: day.format("%Y-%m-%d").to_string(),
                requests: 1,
                input: u64::try_from(40_i64.saturating_sub(index.saturating_mul(10))).unwrap_or(0),
                ..SeriesBucket::default()
            }
        })
        .collect();
    TelemetryOverview {
        summary: norte_code_wire::Bucket {
            requests: 4,
            input_tokens: 100,
            ..norte_code_wire::Bucket::default()
        },
        daily,
        ..TelemetryOverview::default()
    }
}

fn heatmap_tree() -> (Tree, Theme) {
    let mut model = UiModel::detached();
    model.tab = Tab::Telemetry;
    model.preferences.theme = ThemeChoice::BuiltIn(ThemeKind::ByeRetina);
    model.telemetry = Some(Arc::new(report()));
    model.telemetry_usage =
        crate::session_stats::shared_by_buckets(&model.telemetry.clone().unwrap().sessions);
    let theme = model.preferences.catalog.theme(&model.preferences.theme);
    let mut tree = build_tree(&model);
    sync_views(&mut tree, &model);
    refresh_views(&mut tree, &model);
    (tree, theme)
}

fn page(tree: &Tree) -> &TelemetryPage {
    tree.find::<TelemetryPage>("telemetry")
        .expect("telemetry page")
}

/// The calendar rows, below the hero.
fn calendar(heatmap: Rect) -> Rect {
    Rect {
        y: heatmap.y.saturating_add(HEATMAP_HERO_ROWS),
        height: heatmap.height.saturating_sub(HEATMAP_HERO_ROWS),
        ..heatmap
    }
}

fn busiest_cell(heatmap: Rect) -> (u16, u16) {
    let today = Utc::now().date_naive();
    let weekday = u16::try_from(today.weekday().num_days_from_sunday()).unwrap_or(0);
    (
        heatmap
            .x
            .saturating_add(3)
            .saturating_add(u16::try_from(CALENDAR_WEEKS.saturating_sub(1)).unwrap_or(0)),
        heatmap.y.saturating_add(1).saturating_add(weekday),
    )
}

#[test]
fn the_heatmap_sits_above_the_chart_stack() {
    let (mut tree, theme) = heatmap_tree();
    let area = Rect::new(0, 0, 100, 60);
    let mut buf = Buffer::empty(area);

    tree.render(area, &mut buf, &theme);

    let heatmap = page(&tree).heatmap_area();
    assert_eq!(heatmap.height, HEATMAP_ROWS + HEATMAP_HERO_ROWS);
    assert!(page(&tree).chart_area(0).y >= heatmap.y + HEATMAP_ROWS + HEATMAP_HERO_ROWS);
}

#[test]
fn the_hero_shows_the_all_time_token_total() {
    let (mut tree, theme) = heatmap_tree();
    let area = Rect::new(0, 0, 100, 60);
    let mut buf = Buffer::empty(area);

    tree.render(area, &mut buf, &theme);

    // 40 + 30 + 20 + 10 input tokens, no output.
    assert_eq!(page(&tree).historical_tokens(), 100);
    let heatmap = page(&tree).heatmap_area();
    let row: String = (heatmap.x..heatmap.x + heatmap.width)
        .map(|x| buf[(x, heatmap.y + 1)].symbol())
        .collect();
    assert!(row.contains("100"), "{row:?}");
    assert!(row.contains("tokens"), "{row:?}");
}

#[test]
fn historical_header_includes_records_older_than_the_calendar() {
    let mut page = TelemetryPage::new();
    let report = TelemetryOverview {
        daily: vec![
            SeriesBucket {
                bucket: "2020-01-01".to_owned(),
                requests: 1,
                input: 1_000,
                ..SeriesBucket::default()
            },
            SeriesBucket {
                bucket: Utc::now().date_naive().format("%Y-%m-%d").to_string(),
                requests: 1,
                input: 75,
                ..SeriesBucket::default()
            },
        ],
        summary: norte_code_wire::Bucket {
            requests: 2,
            cache_read_tokens: 20,
            input_tokens: 1_075,
            output_tokens: 25,
            ..norte_code_wire::Bucket::default()
        },
        ..TelemetryOverview::default()
    };
    page.set_report(Some(Arc::new(report)), Arc::default());
    assert_eq!(page.historical_tokens(), 1_100);
    assert_eq!(page.overview.requests, 2);
    assert_eq!(page.overview.cache_read, 20);
    assert_eq!(page.usage_calendar.total_tokens(), 75);
    assert_eq!(super::heatmap::grouped_tokens(1_100), "1,100");
}

#[test]
fn the_busiest_day_uses_the_primary_color() {
    let (mut tree, theme) = heatmap_tree();
    let area = Rect::new(0, 0, 100, 60);
    let mut buf = Buffer::empty(area);

    tree.render(area, &mut buf, &theme);

    assert_eq!(page(&tree).heatmap_weeks(), CALENDAR_WEEKS);
    let (x, y) = busiest_cell(calendar(page(&tree).heatmap_area()));
    assert_eq!(buf[(x, y)].fg, theme.primary);
}

#[test]
fn unused_days_use_the_secondary_surface() {
    let (mut tree, theme) = heatmap_tree();
    let area = Rect::new(0, 0, 100, 60);
    let mut buf = Buffer::empty(area);

    tree.render(area, &mut buf, &theme);

    let heatmap = calendar(page(&tree).heatmap_area());
    assert_eq!(buf[(heatmap.x + 3, heatmap.y + 1)].symbol(), "·");
}

#[test]
fn month_names_and_the_legend_share_the_label_row() {
    let (mut tree, theme) = heatmap_tree();
    let area = Rect::new(0, 0, 100, 60);
    let mut buf = Buffer::empty(area);

    tree.render(area, &mut buf, &theme);

    let heatmap = calendar(page(&tree).heatmap_area());
    let row: String = (heatmap.x..heatmap.x + heatmap.width)
        .map(|x| buf[(x, heatmap.y)].symbol())
        .collect();
    assert!(row.contains("Nov"));
    assert!(row.contains("less"));
    assert!(row.contains("more"));
}

#[test]
fn the_space_right_of_the_calendar_carries_the_side_stats() {
    let (mut tree, theme) = heatmap_tree();
    let area = Rect::new(0, 0, 120, 60);
    let mut buf = Buffer::empty(area);

    tree.render(area, &mut buf, &theme);

    let heatmap = calendar(page(&tree).heatmap_area());
    let right: String = (heatmap.y..heatmap.y + heatmap.height)
        .flat_map(|y| (heatmap.x + 72..heatmap.x + heatmap.width).map(move |x| (x, y)))
        .map(|(x, y)| buf[(x, y)].symbol())
        .collect();
    assert!(right.contains("requests"), "{right:?}");
    assert!(right.contains("hit rate"), "{right:?}");
}

#[test]
fn narrow_terminals_keep_only_the_recent_weeks() {
    let (mut tree, theme) = heatmap_tree();
    let area = Rect::new(0, 0, 20, 40);
    let mut buf = Buffer::empty(area);

    tree.render(area, &mut buf, &theme);

    let weeks = page(&tree).heatmap_weeks();
    assert_eq!(weeks, 17);
    let heatmap = calendar(page(&tree).heatmap_area());
    let x = heatmap.x + 3 + u16::try_from(weeks - 1).unwrap_or(0);
    let today = Utc::now().date_naive();
    let y = heatmap.y + 1 + u16::try_from(today.weekday().num_days_from_sunday()).unwrap_or(0);
    assert_eq!(buf[(x, y)].fg, theme.primary);
}
