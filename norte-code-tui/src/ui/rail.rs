//! The rail: session identity, connection state and context usage.
//!

use std::any::Any;

use crossterm::event::MouseEventKind;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use serde::{Deserialize, Serialize};

use terminalui::components::badge::{Badge, BadgeVariant};
use terminalui::components::chrome::{Chrome, Padding, draw_box};
use terminalui::components::gauge::Gauge;
use terminalui::components::stat::Stat;
use terminalui::{Context, InputEvent, Node, Outcome, Theme, View, node};

use crate::context::{ContextGauge, ContextUsage, compaction_threshold, human_count};
use crate::ui::copy::{
    ATTACHED, COMPACT_AT, CONNECTING_DOT, CONNECTION, CONTEXT, DETACHED, FAILED, NO_SESSION, NONE,
    PLANS, SESSION, SUBAGENTS, TODO_COMPLETED, TODO_IN_PROGRESS, TODO_PENDING, TODOS,
};
use crate::ui_model::SessionAttachmentState;

const RAIL_WIDTH: u16 = 26;
/// Where virtual rail rows land on screen.
struct WidgetViewport {
    /// The rail's inner rectangle.
    inner: Rect,
    /// Rows scrolled out of view.
    scroll: u16,
}

/// Where the session rail sits relative to the conversation.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RailPosition {
    /// No rail.
    Hide,
    /// Left of the stream.
    #[default]
    Left,
    /// Right of the stream.
    Right,
    /// Above the stream, below the tabs.
    Top,
    /// Below the stream, above the composer.
    Bottom,
}

impl RailPosition {
    /// The label shown in the config page.
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Hide => "hide",
            Self::Left => "left",
            Self::Right => "right",
            Self::Top => "top",
            Self::Bottom => "bottom",
        }
    }

    /// Read the label the settings page reports.
    pub(crate) fn from_label(label: &str) -> Option<Self> {
        match label {
            "hide" => Some(Self::Hide),
            "left" => Some(Self::Left),
            "right" => Some(Self::Right),
            "top" => Some(Self::Top),
            "bottom" => Some(Self::Bottom),
            _ => None,
        }
    }

    /// The next position in the cycle.
    pub(crate) const fn next(self) -> Self {
        match self {
            Self::Hide => Self::Left,
            Self::Left => Self::Right,
            Self::Right => Self::Top,
            Self::Top => Self::Bottom,
            Self::Bottom => Self::Hide,
        }
    }
}

/// The rail, with the context gauge as a child.
#[derive(Serialize)]
pub(crate) struct Rail {
    /// Where the connection stands right now.
    pub(crate) attachment: SessionAttachmentState,
    /// The session id, when one exists.
    pub(crate) session: Option<String>,
    /// The session title, when the host reported one.
    pub(crate) title: Option<String>,
    /// Whether the attached session was created as a child of another session.
    pub(crate) is_subagent: bool,
    /// The provider id, when the host reported one.
    pub(crate) provider: Option<String>,
    /// The model id, when the host reported one.
    pub(crate) model: Option<String>,
    /// The active reasoning mode shown for the model.
    pub(crate) thinking: String,
    /// What happens when a message is sent during a running turn.
    pub(crate) queue_mode: String,
    /// The context the session last reported.
    context: ContextUsage,
    /// Plans of the attached session.
    plans: Vec<norte_code_wire::PlanSummary>,
    /// The task list of the attached session.
    todos: Vec<norte_code_wire::TodoInfo>,
    /// The subagents the attached session spawned.
    subagents: Vec<crate::session_state::SubagentRow>,
    plugin_views: Vec<norte_code_wire::plugin_widgets::WidgetUpdate>,
    /// Clickable plan rows, recorded during render.
    plan_rows: Vec<(Rect, String)>,
    /// A plan the user clicked, waiting for the host to open it.
    pending_plan: Option<String>,
    /// Whether the user clicked the TODO section.
    #[serde(skip)]
    pending_todos: Option<Vec<norte_code_wire::TodoInfo>>,
    /// TODO section bounds in the rail's virtual content coordinates.
    #[serde(skip)]
    todo_area: Rect,
    /// Whether the next render should bring the plans section into view.
    reveal_plans: bool,
    /// Whether the next render should bring the todo section into view.
    reveal_todos: bool,
    /// How many virtual rows are scrolled out of view.
    scroll: u16,
    /// The last rendered frame, for mouse hit-testing.
    area: Rect,
    inner: Rect,
    children: Vec<Node>,
}

impl Rail {
    /// Creates a rail for a never-attached session.
    pub(crate) fn detached() -> Self {
        let mut gauge = node("context_gauge", Gauge::new(0.0));
        gauge.set_style(terminalui::Style::WarningThreshold(compaction_threshold()));
        Self {
            attachment: SessionAttachmentState::Disconnected,
            session: None,
            title: None,
            is_subagent: false,
            provider: None,
            model: None,
            thinking: "auto".to_owned(),
            queue_mode: "steer".to_owned(),
            context: ContextUsage::default(),
            plans: Vec::new(),
            todos: Vec::new(),
            subagents: Vec::new(),
            plugin_views: Vec::new(),
            plan_rows: Vec::new(),
            pending_plan: None,
            pending_todos: None,
            todo_area: Rect::new(0, 0, 0, 0),
            reveal_plans: false,
            reveal_todos: false,
            scroll: 0,
            area: Rect::new(0, 0, 0, 0),
            inner: Rect::new(0, 0, 0, 0),
            children: vec![gauge],
        }
    }

    /// Replace the session shown; `None` clears the id line.
    pub(crate) fn set_session(&mut self, session: Option<String>) {
        self.session = session;
    }

    pub(crate) fn set_modes(&mut self, thinking: String, queue_mode: String) {
        self.thinking = thinking;
        self.queue_mode = queue_mode;
    }

    /// Replace the title shown; `None` falls back to the session id.
    pub(crate) fn set_title(&mut self, title: Option<String>) {
        self.title = title;
    }

    /// The context the gauge currently reports.
    pub(crate) fn context(&self) -> ContextUsage {
        self.context
    }

    /// Replace the context the gauge reports.
    pub(crate) fn set_context(&mut self, context: ContextUsage) {
        self.context = context;
    }

    /// The plans currently shown by the rail.
    pub(crate) fn plans(&self) -> &[norte_code_wire::PlanSummary] {
        &self.plans
    }

    pub(crate) fn set_plans(&mut self, plans: Vec<norte_code_wire::PlanSummary>) {
        let revealed = self.plans.is_empty() && !plans.is_empty();
        self.plans = plans;
        self.reveal_plans |= revealed;
    }

    /// The task list currently shown by the rail.
    pub(crate) fn todos(&self) -> &[norte_code_wire::TodoInfo] {
        &self.todos
    }

    /// Replace the subagents the rail lists.
    pub(crate) fn set_subagents(&mut self, subagents: Vec<crate::session_state::SubagentRow>) {
        self.subagents = subagents;
    }

    /// The subagents it lists now.
    pub(crate) fn subagents(&self) -> &[crate::session_state::SubagentRow] {
        &self.subagents
    }

    pub(crate) fn set_todos(&mut self, todos: Vec<norte_code_wire::TodoInfo>) {
        let revealed = self.todos.is_empty() && !todos.is_empty();
        self.todos = todos;
        self.reveal_todos |= revealed;
    }

    pub(crate) fn set_plugin_views(
        &mut self,
        views: &[norte_code_wire::plugin_widgets::WidgetUpdate],
    ) {
        if self.plugin_views != views {
            self.plugin_views = views.to_vec();
        }
    }

    pub(crate) fn take_plan_request(&mut self) -> Option<String> {
        self.pending_plan.take()
    }

    pub(crate) fn take_todos_request(&mut self) -> Option<Vec<norte_code_wire::TodoInfo>> {
        self.pending_todos.take()
    }

    /// Rows the whole rail would need without clipping.
    fn content_height(&self, width: u16) -> u16 {
        let usable = usize::from(width.saturating_sub(2));
        let mut height = 0u16;
        if width >= 10 {
            height += match &self.session {
                Some(session) if session.chars().count() > usable => 3,
                Some(_) => 2,
                None => 3,
            };
            if self.is_subagent {
                height += 1;
            }
            height += 3;
            height += 3;
            height += if matches!(self.attachment, SessionAttachmentState::Failed { .. }) {
                4
            } else {
                3
            };
        }
        height += 5;
        height += super::plugin_rail_view::height(&self.plugin_views);
        if !self.todos.is_empty() {
            height += section_rows(self.todos.len());
        }
        if !self.subagents.is_empty() {
            height += section_rows(self.subagents.len());
        }
        height += section_rows(self.plans.len());
        height
    }

    fn to_screen(rect: Rect, viewport: &WidgetViewport) -> Rect {
        Rect {
            x: viewport.inner.x + rect.x,
            y: viewport.inner.y + 1 + rect.y.saturating_sub(viewport.scroll),
            ..rect
        }
    }

    fn paint_context(
        &mut self,
        inner: Rect,
        y: u16,
        buf: &mut Buffer,
        cx: &mut Context,
        theme: &Theme,
        _viewport: &WidgetViewport,
    ) -> u16 {
        let usage = self.context;
        let start = y + 1;
        let dim = Style::default().fg(theme.muted).bg(theme.background);

        buf.set_stringn(
            inner.x + 1,
            start,
            CONTEXT,
            8,
            dim.add_modifier(Modifier::BOLD),
        );
        let (used, limit) = match usage.window.filter(|window| *window > 0) {
            Some(window) => (human_count(usage.used), human_count(window)),
            None => (human_count(usage.used), "?".to_owned()),
        };
        let counts = format!("{used} / {limit}");
        let compact = if usage.window.is_some() {
            format!("{COMPACT_AT} {}", human_count(usage.compaction_limit()))
        } else {
            format!("{COMPACT_AT} ?")
        };
        let mut metric_node = node("context_metric", Stat::new(compact, counts));
        if usage.over_limit() {
            metric_node.set_style(terminalui::Style::Value(
                terminalui::ThemeColor::Warning.into(),
            ));
        }
        metric_node.render(
            Rect {
                x: inner.x + 1,
                y: start + 2,
                width: inner.width.saturating_sub(2),
                height: 2,
            },
            buf,
            cx,
            theme,
        );

        let bar_y = start + 1;
        let gauge_rect = Rect {
            x: inner.x + 1,
            y: bar_y,
            width: 12,
            height: 1,
        };
        if let Some(node) = self.children.first_mut() {
            if let Some(gauge) = node.view.as_any().downcast_mut::<Gauge>() {
                gauge.value = usage.fraction();
            }
            node.render(gauge_rect, buf, cx, theme);
        }
        start + 4
    }

    /// Paints a titled list of plain lines, clipped to the rail width.
    /// The subagents this session spawned: state, agent name and task.
    fn paint_subagents(&mut self, buf: &mut Buffer, inner: Rect, y: u16, theme: &Theme) -> u16 {
        if self.subagents.is_empty() || y + 1 >= inner.y + inner.height {
            return y;
        }
        let dim = Style::default().fg(theme.muted).bg(theme.background);
        let width = usize::from(inner.width.saturating_sub(3));
        buf.set_stringn(
            inner.x + 1,
            y,
            SUBAGENTS,
            9,
            dim.add_modifier(Modifier::BOLD),
        );
        let mut row = y + 1;
        for subagent in &self.subagents {
            if row >= inner.y + inner.height {
                break;
            }
            let (marker, style) = match subagent.state {
                norte_code_wire::ChildState::Running => {
                    ("◐", Style::default().fg(theme.accent).bg(theme.background))
                }
                norte_code_wire::ChildState::AwaitingApproval => {
                    ("◑", Style::default().fg(theme.warning).bg(theme.background))
                }
                norte_code_wire::ChildState::Failed => (
                    "✗",
                    Style::default().fg(theme.destructive).bg(theme.background),
                ),
                norte_code_wire::ChildState::Idle | norte_code_wire::ChildState::Stopped => {
                    ("●", Style::default().fg(theme.success).bg(theme.background))
                }
            };
            let agent = subagent
                .agent
                .as_deref()
                .filter(|name| !name.is_empty())
                .unwrap_or("subagent");
            // The phase is the live detail: a child that reads idle while its
            // turn still streams says so here.
            let label = match (subagent.phase, &subagent.title) {
                (Some(phase), Some(title)) if !title.is_empty() => format!("{phase} · {title}"),
                (Some(phase), _) => phase.to_string(),
                (None, title) => title.clone().unwrap_or_default(),
            };
            let agent_width = width.saturating_sub(2);
            let agent = clipped(agent, agent_width);
            let label_width = width.saturating_sub(agent.chars().count() + 4);
            let label = clipped(&label, label_width);
            let text = if label.is_empty() {
                format!("{marker} {agent}")
            } else {
                format!("{marker} {agent} · {label}")
            };
            buf.set_stringn(inner.x + 1, row, &text, width, style);
            row += 1;
        }
        row
    }

    fn paint_todos(&mut self, buf: &mut Buffer, inner: Rect, y: u16, theme: &Theme) -> u16 {
        if self.todos.is_empty() || y + 1 >= inner.y + inner.height {
            self.todo_area = Rect::new(0, 0, 0, 0);
            return y;
        }
        let dim = Style::default().fg(theme.muted).bg(theme.background);
        let width = usize::from(inner.width.saturating_sub(3));
        self.todo_area = Rect::new(
            inner.x + 1,
            y,
            inner.width.saturating_sub(2),
            u16::try_from(self.todos.len())
                .unwrap_or(u16::MAX)
                .saturating_add(1),
        );
        buf.set_stringn(inner.x + 1, y, TODOS, 6, dim.add_modifier(Modifier::BOLD));
        let mut row = y + 1;
        for todo in &self.todos {
            if row >= inner.y + inner.height {
                break;
            }
            let marker = match todo.status {
                norte_code_wire::TodoStatus::Pending => TODO_PENDING,
                norte_code_wire::TodoStatus::InProgress => TODO_IN_PROGRESS,
                norte_code_wire::TodoStatus::Completed => TODO_COMPLETED,
            };
            let style = match todo.status {
                norte_code_wire::TodoStatus::Pending => dim,
                norte_code_wire::TodoStatus::InProgress => {
                    Style::default().fg(theme.accent).bg(theme.background)
                }
                norte_code_wire::TodoStatus::Completed => {
                    Style::default().fg(theme.success).bg(theme.background)
                }
            };
            let text = format!(
                "{marker} {}",
                clipped(&todo.content, width.saturating_sub(2))
            );
            buf.set_stringn(inner.x + 1, row, &text, width, style);
            row += 1;
        }
        row
    }

    fn paint_plans(
        &mut self,
        buf: &mut Buffer,
        inner: Rect,
        y: u16,
        theme: &Theme,
        viewport: &WidgetViewport,
        _cx: &mut Context,
    ) {
        self.plan_rows.clear();
        if y + 1 >= inner.y + inner.height {
            return;
        }
        let dim = Style::default().fg(theme.muted).bg(theme.background);
        buf.set_stringn(inner.x + 1, y, PLANS, 6, dim.add_modifier(Modifier::BOLD));
        if self.plans.is_empty() {
            buf.set_stringn(inner.x + 1, y + 1, NONE, 4, dim);
            return;
        }
        for (row, plan) in (y + 1..).zip(self.plans.iter()) {
            if row >= inner.y + inner.height {
                break;
            }
            let title = plan.title.clone().unwrap_or_else(|| plan.id.clone());
            buf.set_stringn(
                inner.x + 1,
                row,
                &title,
                usize::from(inner.width.saturating_sub(3)),
                Style::default().fg(theme.accent).bg(theme.background),
            );
            self.plan_rows.push((
                Self::to_screen(
                    Rect {
                        x: inner.x,
                        y: row,
                        width: inner.width,
                        height: 1,
                    },
                    viewport,
                ),
                plan.id.clone(),
            ));
        }
    }
}

impl View for Rail {
    fn as_any(&mut self) -> &mut dyn Any {
        self
    }

    fn as_any_ref(&self) -> &dyn Any {
        self
    }

    fn measure(&self) -> Option<(u16, u16)> {
        Some((RAIL_WIDTH, 12))
    }

    fn children(&self) -> &[Node] {
        &self.children
    }

    fn children_mut(&mut self) -> &mut [Node] {
        &mut self.children
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, cx: &mut Context, theme: &Theme) {
        let chrome = Chrome::themed(
            theme,
            Some(theme.border),
            None,
            Padding {
                horizontal: 0,
                vertical: 0,
            },
        );
        let inner = draw_box(buf, area, &chrome, theme);
        self.area = area;
        self.inner = inner;

        let content_height = self.content_height(inner.width);
        let visible_rows = inner.height.saturating_sub(2);
        if self.reveal_plans || self.reveal_todos {
            self.scroll = content_height.saturating_sub(visible_rows);
            self.reveal_plans = false;
            self.reveal_todos = false;
        }
        self.scroll = self.scroll.min(content_height.saturating_sub(visible_rows));

        let content = Rect {
            x: 0,
            y: 0,
            width: inner.width,
            height: content_height.max(1),
        };
        let mut scratch = Buffer::empty(content);
        scratch.set_style(content, Style::default().bg(theme.background));
        let mut y = 0u16;

        if inner.width >= 10 {
            y = paint_session(
                &mut scratch,
                content,
                y,
                self.session.as_deref(),
                self.title.as_deref(),
                self.is_subagent,
                theme,
            );
            y = paint_model(
                &mut scratch,
                content,
                y,
                self.model.as_deref(),
                self.provider.as_deref(),
                theme,
            );
            y = paint_modes(
                &mut scratch,
                content,
                y,
                &self.thinking,
                &self.queue_mode,
                theme,
            );
            y = paint_connection(&mut scratch, content, y, &self.attachment, cx, theme);
        }
        let viewport = WidgetViewport {
            inner,
            scroll: self.scroll,
        };
        y = self.paint_context(content, y, &mut scratch, cx, theme, &viewport);
        y = super::plugin_rail_view::paint(&self.plugin_views, &mut scratch, content, y, theme);
        y = self.paint_subagents(&mut scratch, content, y, theme);
        y = self.paint_todos(&mut scratch, content, y, theme);
        self.paint_plans(&mut scratch, content, y, theme, &viewport, cx);

        for row in 0..visible_rows {
            let source = row.saturating_add(self.scroll);
            for column in 0..inner.width {
                let Some(cell) = scratch.cell(ratatui::layout::Position::new(column, source))
                else {
                    continue;
                };
                if let Some(target) = buf.cell_mut(ratatui::layout::Position::new(
                    inner.x + column,
                    inner.y + 1 + row,
                )) {
                    *target = cell.clone();
                }
            }
        }
    }

    fn handle_event(&mut self, event: &InputEvent, _cx: &mut Context) -> Outcome {
        let InputEvent::Mouse(mouse) = event else {
            return Outcome::Ignored;
        };
        let point = ratatui::layout::Position::new(mouse.column, mouse.row);
        if !self.area.contains(point) {
            return Outcome::Ignored;
        }
        match mouse.kind {
            MouseEventKind::ScrollUp => {
                self.scroll = self.scroll.saturating_sub(3);
                Outcome::Consumed
            }
            MouseEventKind::ScrollDown => {
                let viewport = self.inner.height.saturating_sub(2);
                let max = self
                    .content_height(self.inner.width)
                    .saturating_sub(viewport);
                self.scroll = self.scroll.saturating_add(3).min(max);
                Outcome::Consumed
            }
            MouseEventKind::Down(crossterm::event::MouseButton::Left) => {
                let todo_rect = Rect {
                    x: self.inner.x + self.todo_area.x,
                    y: self.inner.y + 1 + self.todo_area.y.saturating_sub(self.scroll),
                    width: self.todo_area.width,
                    height: self.todo_area.height,
                };
                if !self.todos.is_empty() && todo_rect.contains(point) {
                    self.pending_todos = Some(self.todos.clone());
                    return Outcome::Consumed;
                }
                for (rect, id) in &self.plan_rows {
                    if rect.contains(point) {
                        self.pending_plan = Some(id.clone());
                        return Outcome::Consumed;
                    }
                }
                Outcome::Ignored
            }
            _ => Outcome::Ignored,
        }
    }
}

fn section_rows(count: usize) -> u16 {
    if count == 0 {
        2
    } else {
        u16::try_from(count).unwrap_or(u16::MAX).saturating_add(1)
    }
}

fn clipped(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

fn paint_session(
    buf: &mut Buffer,
    inner: Rect,
    y: u16,
    session: Option<&str>,
    title: Option<&str>,
    is_subagent: bool,
    theme: &Theme,
) -> u16 {
    let dim = Style::default().fg(theme.muted).bg(theme.background);
    let text = Style::default().fg(theme.foreground).bg(theme.background);
    buf.set_stringn(inner.x + 1, y, SESSION, 7, dim.add_modifier(Modifier::BOLD));
    let y = y + 1;
    let usable = usize::from(inner.width.saturating_sub(2));
    let mut next_y = if let Some(label) = title.or(session) {
        let chars: Vec<char> = label.chars().collect();
        let first: String = chars.iter().take(usable).collect();
        buf.set_stringn(
            inner.x + 1,
            y,
            &first,
            first.chars().count(),
            text.add_modifier(Modifier::BOLD),
        );
        if chars.len() > usable {
            let second: String = chars.iter().skip(usable).take(usable).collect();
            buf.set_stringn(
                inner.x + 1,
                y + 1,
                &second,
                second.chars().count(),
                text.add_modifier(Modifier::BOLD),
            );
            y + 2
        } else {
            y + 1
        }
    } else {
        buf.set_stringn(inner.x + 1, y, NO_SESSION, 10, dim);
        y + 2
    };
    if is_subagent {
        buf.set_stringn(
            inner.x + 1,
            next_y,
            "↳ subagent",
            10,
            Style::default()
                .fg(theme.accent)
                .bg(theme.background)
                .add_modifier(Modifier::BOLD),
        );
        next_y += 1;
    }
    next_y
}

fn paint_model(
    buf: &mut Buffer,
    inner: Rect,
    y: u16,
    model: Option<&str>,
    provider: Option<&str>,
    theme: &Theme,
) -> u16 {
    let dim = Style::default().fg(theme.muted).bg(theme.background);
    let usable = usize::from(inner.width.saturating_sub(2));
    if let Some(model) = model {
        let model = clipped(model, usable);
        buf.set_stringn(
            inner.x + 1,
            y,
            &model,
            model.chars().count(),
            Style::default().fg(theme.accent).bg(theme.background),
        );
    } else {
        buf.set_stringn(inner.x + 1, y, "—", 1, dim);
    }
    let y = y + 1;
    if let Some(provider) = provider {
        let provider = clipped(provider, usable);
        buf.set_stringn(inner.x + 1, y, &provider, provider.chars().count(), dim);
    } else {
        buf.set_stringn(inner.x + 1, y, "—", 1, dim);
    }
    y + 2
}

fn paint_modes(
    buf: &mut Buffer,
    inner: Rect,
    y: u16,
    thinking: &str,
    queue_mode: &str,
    theme: &Theme,
) -> u16 {
    let usable = usize::from(inner.width.saturating_sub(2));
    let muted = Style::default().fg(theme.muted).bg(theme.background);
    let value = Style::default().fg(theme.accent).bg(theme.background);
    for (offset, label, mode) in [(0, "thinking", thinking), (1, "queue", queue_mode)] {
        let text = format!("{label}: {mode}");
        let text: String = text.chars().take(usable).collect();
        buf.set_stringn(inner.x + 1, y + offset, &text, text.chars().count(), muted);
        if let Some(separator) = text.find(": ") {
            let value_x = inner.x + 1 + u16::try_from(separator + 2).unwrap_or(u16::MAX);
            let value_text = &text[separator + 2..];
            buf.set_stringn(
                value_x,
                y + offset,
                value_text,
                value_text.chars().count(),
                value,
            );
        }
    }
    y + 3
}

fn badge_row(inner: Rect, y: u16, label: &str) -> Rect {
    Rect {
        x: inner.x + 1,
        y,
        width: u16::try_from(label.chars().count() + 2).unwrap_or(u16::MAX),
        height: 1,
    }
}

fn paint_connection(
    buf: &mut Buffer,
    inner: Rect,
    y: u16,
    attachment: &SessionAttachmentState,
    cx: &mut Context,
    theme: &Theme,
) -> u16 {
    let dim = Style::default().fg(theme.muted).bg(theme.background);
    buf.set_stringn(
        inner.x + 1,
        y,
        CONNECTION,
        10,
        dim.add_modifier(Modifier::BOLD),
    );
    let y = y + 1;
    match attachment {
        SessionAttachmentState::Disconnected => Badge::new(DETACHED)
            .with_variant(BadgeVariant::Neutral)
            .render(badge_row(inner, y, DETACHED), buf, cx, theme),
        SessionAttachmentState::Connecting => Badge::new(CONNECTING_DOT)
            .with_variant(BadgeVariant::Warning)
            .render(badge_row(inner, y, CONNECTING_DOT), buf, cx, theme),
        SessionAttachmentState::Ready => Badge::new("ready")
            .with_variant(BadgeVariant::Success)
            .render(badge_row(inner, y, "ready"), buf, cx, theme),
        SessionAttachmentState::Attached => Badge::new(ATTACHED)
            .with_variant(BadgeVariant::Success)
            .render(badge_row(inner, y, ATTACHED), buf, cx, theme),
        SessionAttachmentState::Failed { reason } => {
            Badge::new(FAILED)
                .with_variant(BadgeVariant::Destructive)
                .render(badge_row(inner, y, FAILED), buf, cx, theme);
            let detail: String = reason
                .chars()
                .take(usize::from(inner.width.saturating_sub(3)))
                .collect();
            buf.set_stringn(inner.x + 1, y + 1, &detail, detail.len(), dim);
            return y + 3;
        }
    }
    y + 2
}
