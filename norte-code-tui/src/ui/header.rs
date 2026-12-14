//! The slim header chrome: wordmark, tabs, the turn state and the theme.

use std::any::Any;
use std::time::Duration;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use serde::Serialize;

use terminalui::components::spinner::Spinner;
use terminalui::components::tabs::{Tab as TabView, Tabs};
use terminalui::{Context, InputEvent, Outcome, Theme, View, node};

use crate::ui_model::{Tab, TurnState};

/// Cells reserved between the tabs and the turn state for job activity.
const ACTIVITY_WIDTH: u16 = 6;

fn build_tabs(short: bool) -> Tabs {
    let children = Tab::ALL
        .iter()
        .enumerate()
        .map(|(index, tab)| {
            let label = if short {
                tab.short_label()
            } else {
                tab.label()
            };
            node(
                format!("tab-{index}"),
                TabView::with_title(format!("{} {label}", index.saturating_add(1))),
            )
        })
        .collect();
    Tabs::new(children)
}

fn job_count(count: usize) -> String {
    if count > 99 {
        "99+".to_owned()
    } else {
        count.to_string()
    }
}

/// One-row header rendered above everything.
#[derive(Serialize)]
pub(crate) struct Header {
    /// The turn the header reports.
    pub(crate) turn: TurnState,
    /// The session's own phase, as the host last reported it.
    pub(crate) session_phase: Option<norte_code_wire::Phase>,
    /// The theme the header reports.
    pub(crate) theme_name: String,
    /// Which tab is active; rendered between the wordmark and the state.
    pub(crate) tab: Tab,
    /// Number of jobs still doing work, shown as a spinner.
    pub(crate) jobs: usize,
    /// Static indication for a point-in-time snapshot, never a live spinner.
    #[serde(skip)]
    pub(crate) job_snapshot: crate::session_state::JobSnapshot,
    #[serde(skip)]
    spinner: Spinner,
    #[serde(skip)]
    tabs: Tabs,
    #[serde(skip)]
    short_tabs: bool,
    #[serde(skip)]
    requested_tab: Option<Tab>,
}

impl Header {
    /// Creates a header reading from the given state.
    pub(crate) fn new(turn: TurnState, theme_name: String) -> Self {
        Self {
            turn,
            session_phase: None,
            theme_name,
            tab: Tab::Chat,
            jobs: 0,
            job_snapshot: crate::session_state::JobSnapshot::NotRequested,
            spinner: Spinner::new(),
            tabs: build_tabs(false),
            short_tabs: false,
            requested_tab: None,
        }
    }

    /// Set the number of jobs still doing work.
    pub(crate) fn set_jobs(&mut self, jobs: usize) {
        self.jobs = jobs;
    }

    /// Take the tab the user clicked, if any; the host applies the switch.
    pub(crate) fn take_requested_tab(&mut self) -> Option<Tab> {
        self.requested_tab.take()
    }

    /// What the turn is doing, in the same words the rest of the interface uses.
    ///
    /// `ready` only when nothing runs: a session waiting on the host is not
    /// ready, and saying so was the one label that could be false.
    fn turn_label(&self) -> &'static str {
        // An active client turn takes priority over a session phase frame. A
        // delayed idle frame can arrive while the server is accepting a turn.
        if self.turn.is_active() {
            self.turn.label()
        } else {
            self.session_phase
                .map_or_else(|| self.turn.label(), session_phase_label)
        }
    }

    fn state_text(&self) -> String {
        self.turn_label().to_owned()
    }

    fn state_width(&self, area_width: u16) -> u16 {
        let text = self.state_text();
        u16::try_from(text.chars().count())
            .unwrap_or(u16::MAX)
            .saturating_add(3)
            .min(area_width)
    }

    fn paint_tabs(
        &mut self,
        area: Rect,
        buf: &mut Buffer,
        cx: &mut Context,
        theme: &Theme,
        status_x: u16,
    ) {
        let available = status_x.saturating_sub(ACTIVITY_WIDTH);
        let full_width: u16 = Tab::ALL
            .iter()
            .map(|tab| {
                u16::try_from(tab.label().chars().count())
                    .unwrap_or(0)
                    .saturating_add(4)
            })
            .sum();
        let short = area.x.saturating_add(3).saturating_add(full_width) > available;
        if short != self.short_tabs {
            self.short_tabs = short;
            self.tabs = build_tabs(short);
        }
        self.tabs.set_selected(self.tab.index());
        let x = area.x.saturating_add(3);
        let width = available.saturating_sub(x);
        let mut tab_cx = cx.clone();
        self.tabs
            .render(Rect::new(x, area.y, width, 1), buf, &mut tab_cx, theme);
    }

    fn paint_activity(
        &mut self,
        area: Rect,
        buf: &mut Buffer,
        cx: &mut Context,
        theme: &Theme,
        status_x: u16,
    ) {
        if let Some(label) = self.job_snapshot.label() {
            buf.set_stringn(
                status_x.saturating_sub(ACTIVITY_WIDTH),
                area.y,
                label,
                usize::from(ACTIVITY_WIDTH.saturating_sub(1)),
                Style::default().fg(theme.accent).bg(theme.secondary),
            );
            return;
        }
        if self.jobs == 0 {
            return;
        }
        let jobs_x = status_x.saturating_sub(ACTIVITY_WIDTH);
        self.spinner.render(
            Rect {
                x: jobs_x,
                y: area.y,
                width: 1,
                height: 1,
            },
            buf,
            cx,
            theme,
        );
        let count = job_count(self.jobs);
        buf.set_stringn(
            jobs_x.saturating_add(2),
            area.y,
            &count,
            count.chars().count(),
            Style::default()
                .fg(theme.accent)
                .bg(theme.secondary)
                .add_modifier(Modifier::BOLD),
        );
    }

    fn paint_state(&self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        let (dot, color) = match (self.session_phase, self.turn) {
            (Some(norte_code_wire::Phase::Idle), _) => ("●", theme.success),
            (Some(norte_code_wire::Phase::AwaitingTool), _) => ("●", theme.warning),
            // Running, and a phase a later host adds: it is working.
            (Some(_), _) => ("●", theme.accent),
            (None, turn) => match turn {
                TurnState::Idle => ("●", theme.success),
                TurnState::Connecting | TurnState::AwaitingApproval => ("●", theme.warning),
                TurnState::Thinking
                | TurnState::Streaming
                | TurnState::RunningTool
                | TurnState::Compacting
                | TurnState::Retrying => ("●", theme.accent),
            },
        };
        let available_text = area.width.saturating_sub(3);
        let _ = available_text;
        let state = self.state_text();
        let state_width = u16::try_from(state.chars().count()).unwrap_or(u16::MAX);
        let width = state_width.saturating_add(3).min(area.width);
        let x = area.x.saturating_add(area.width.saturating_sub(width));
        buf.set_stringn(
            x,
            area.y,
            dot,
            1,
            Style::default()
                .fg(color)
                .bg(theme.secondary)
                .add_modifier(Modifier::BOLD),
        );
        buf.set_stringn(
            x.saturating_add(3),
            area.y,
            &state,
            usize::from(available_text.min(state_width)),
            Style::default().fg(theme.muted).bg(theme.secondary),
        );
    }
}

impl View for Header {
    fn as_any(&mut self) -> &mut dyn Any {
        self
    }

    fn as_any_ref(&self) -> &dyn Any {
        self
    }

    fn measure(&self) -> Option<(u16, u16)> {
        Some((0, 1))
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, cx: &mut Context, theme: &Theme) {
        buf.set_style(area, Style::default().bg(theme.secondary));
        let mark = "◈";
        buf.set_stringn(
            area.x.saturating_add(1),
            area.y,
            mark,
            mark.chars().count(),
            Style::default()
                .fg(theme.accent)
                .bg(theme.secondary)
                .add_modifier(Modifier::BOLD),
        );

        let status_x = area
            .x
            .saturating_add(area.width.saturating_sub(self.state_width(area.width)));
        self.paint_tabs(area, buf, cx, theme, status_x);
        self.paint_activity(area, buf, cx, theme, status_x);
        self.paint_state(area, buf, theme);
    }

    fn tick(&mut self, delta: Duration, cx: &mut Context) {
        if matches!(
            self.job_snapshot,
            crate::session_state::JobSnapshot::NotRequested
        ) && self.jobs != 0
        {
            self.spinner.tick(delta, cx);
        }
    }

    fn handle_event(&mut self, event: &InputEvent, cx: &mut Context) -> Outcome {
        let before = self.tabs.selected();
        let mut tab_cx = cx.clone();
        let outcome = self.tabs.handle_event(event, &mut tab_cx);
        let after = self.tabs.selected();
        if before != after {
            self.requested_tab = Tab::ALL.get(after).copied();
        }
        outcome
    }
}

/// What a session phase means to a reader.
fn session_phase_label(phase: norte_code_wire::Phase) -> &'static str {
    match phase {
        norte_code_wire::Phase::Idle => "ready",
        norte_code_wire::Phase::AwaitingTool => "running a tool",
        // Running, and any phase a later host adds: the session is working.
        _ => "running",
    }
}
