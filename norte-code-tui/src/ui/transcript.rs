//! The conversation stream.
//!
//! Items arrive from the host and are painted bottom-pinned in a windowed
//! view: only visible rows render, and per-item heights are cached instead
//! of measured every frame. While an agent turn is in flight a thinking row
//! is appended after the newest content.

use std::any::Any;
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use crossterm::event::{KeyCode, KeyEventKind};
use norte_code_client::config::RetentionConfig;

use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use unicode_width::UnicodeWidthStr;

use super::scroll_drag::Scrollbar;
use crate::diff::LineKind;
use serde::Serialize;

use terminalui::components::console::Console;
use terminalui::components::scroll::{Scroll, ScrollbarStyle, render_scrollbar};
use terminalui::{Context, InputEvent, Outcome, Theme, View};

const SPINNER_FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
const BLOCK_GAP: u16 = 1;
#[path = "transcript/notice.rs"]
mod notice;
#[path = "transcript/tool.rs"]
mod tool;

use notice::NoticeRow;
use tool::{ToolHeader, ToolLayout, ToolPaint, has_body, tool_body};

#[derive(Clone, Copy)]
struct ItemPaint<'a> {
    clip: u16,
    diff_mode: crate::diff::DiffMode,
    focused: bool,
    streaming: Option<Duration>,
    thinking: Option<Duration>,
    /// Time the view has run for, so a row that keeps a spinner without a turn
    /// behind it still animates.
    clock: Option<Duration>,
    doc: Option<&'a super::markdown::Markdown>,
    theme: &'a Theme,
}

/// Execution state of a tool block.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub(crate) enum ToolState {
    /// Completed successfully.
    Done,
    /// In flight right now.
    Running,
    /// The tool ended with an error.
    Failed,
    /// The turn ended before the tool answered.
    Interrupted,
    /// The call stopped being waited for; it keeps running as a job, so it
    /// draws the running spinner until the job itself reports its end.
    Detached,
}

/// The activity summarized by an expandable group.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ActivityStatus {
    Thinking,
    Tool {
        name: String,
        context: Option<String>,
        meta: Option<String>,
    },
    Complete,
}

/// How loud a notice is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub(crate) enum Tone {
    /// Informational; muted.
    Neutral,
    /// Something needs attention.
    Warn,
    /// Something failed.
    Error,
}

/// One block of the stream.
#[derive(Serialize)]
#[non_exhaustive]
pub(crate) enum Item {
    /// The user asked.
    User {
        /// The raw text.
        text: String,
        /// The turn this message belongs to, when known.
        turn: Option<u64>,
    },
    /// The assistant answered; inline code draws as accented spans.
    Assistant {
        /// The raw text.
        text: String,
        /// The turn this message belongs to, when known.
        turn: Option<u64>,
    },
    /// A tool call with a trailing status glyph.
    Tool {
        /// The call id the host names; used to match completions.
        call_id: String,
        /// Tool name, e.g. `grep`.
        name: String,
        /// Arguments or target, when the host reports one.
        target: Option<String>,
        /// Execution state.
        state: ToolState,
        /// Whether the tool's detailed output is shown.
        expanded: bool,
        /// Optional meta column, e.g. `+41 −12`.
        meta: Option<String>,
        /// The change an edit made, drawn under its header.
        diff: Option<crate::diff::Diff>,
        /// Final text returned by the tool.
        output: Option<String>,
        /// Error returned by the tool.
        error: Option<String>,
        /// A shell call's live output, under its header.
        console: Option<Box<Console>>,
    },
    /// A contiguous run of reasoning and tool activity.
    Activity {
        /// Ordered activity items.
        entries: Vec<Item>,
        /// Whether the group header is visible.
        grouped: bool,
        /// Whether the group's entries are visible.
        expanded: bool,
        /// The live status displayed while the group is active.
        status: ActivityStatus,
    },
    /// A host notice, e.g. `model switched to claude-sonnet-4.5`.
    Notice {
        /// The notice text.
        text: String,
        /// How loud the notice is.
        tone: Tone,
    },
    /// A retry announcement; updates in place so a retry storm is one line.
    Retry {
        /// The retry text.
        text: String,
        /// How loud the notice is.
        tone: Tone,
    },
    /// Reasoning text, muted; collapsed by default, click expands.
    Reasoning {
        /// The raw text.
        text: String,
        /// Whether the block is expanded in place.
        expanded: bool,
    },
}

pub(crate) fn parse_turn(turn_id: Option<&str>) -> Option<u64> {
    turn_id.and_then(|id| id.strip_prefix("turn_").unwrap_or(id).parse().ok())
}

fn provenance_label(provenance: Option<&serde_json::Value>) -> Option<String> {
    let origin = provenance?.get("origin")?.as_str()?;
    match origin {
        "user" => None,
        "job" => Some(format!("from job {}", provenance?.get("job_id")?.as_str()?)),
        "child_question" => Some(format!(
            "question {} from subagent {}",
            provenance?.get("question_id")?.as_str()?,
            provenance?.get("child_session_id")?.as_str()?
        )),
        "child" => Some(format!(
            "from subagent {}",
            provenance?.get("child_session_id")?.as_str()?
        )),
        "delegator" => Some("from the delegator".to_owned()),
        "plugin" => Some(format!(
            "from plugin {}",
            provenance?.get("plugin_id")?.as_str()?
        )),
        "tool" => Some(format!("from tool {}", provenance?.get("tool")?.as_str()?)),
        other => Some(format!("from {other}")),
    }
}

fn wrap(text: &str, width: usize) -> Vec<String> {
    if width == 0 {
        return vec![String::new()];
    }
    let mut lines = Vec::new();
    for logical in text.lines() {
        if logical.is_empty() {
            lines.push(String::new());
            continue;
        }
        let mut current = String::new();
        let mut cells = 0usize;
        for word in logical.split_whitespace() {
            let word_cells = display_width(word);
            let needed = if cells == 0 {
                word_cells
            } else {
                cells + 1 + word_cells
            };
            if needed > width && cells > 0 {
                lines.push(std::mem::take(&mut current));
                cells = 0;
            }
            if word_cells > width {
                let mut chunk = String::new();
                let mut chunk_cells = 0usize;
                for character in word.chars() {
                    let size = char_width(character);
                    if chunk_cells + size > width && !chunk.is_empty() {
                        lines.push(std::mem::take(&mut chunk));
                        chunk_cells = 0;
                    }
                    chunk.push(character);
                    chunk_cells += size;
                }
                current = chunk;
                cells = chunk_cells;
                continue;
            }
            if cells > 0 {
                current.push(' ');
                cells += 1;
            }
            current.push_str(word);
            cells += word_cells;
        }
        lines.push(current);
    }
    if text.ends_with('\n') {
        lines.push(String::new());
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

fn display_width(text: &str) -> usize {
    text.chars().map(char_width).sum()
}

fn char_width(character: char) -> usize {
    unicode_width::UnicodeWidthChar::width(character).unwrap_or(0)
}

#[derive(Clone, Copy)]
struct PaintedRow {
    item: usize,
    offset: u16,
}

/// The conversation stream, bottom-pinned.
#[derive(Serialize)]
pub(crate) struct Transcript {
    items: Vec<Item>,
    #[serde(skip)]
    welcome: super::welcome::Welcome,
    #[serde(skip)]
    retention: RetentionConfig,
    #[serde(skip)]
    first_visible: u16,
    #[serde(skip)]
    view_height: u16,
    #[serde(skip)]
    heights: Vec<u16>,
    #[serde(skip)]
    content_height: u16,
    #[serde(skip)]
    heights_width: u16,
    #[serde(skip)]
    dirty: bool,
    /// Time spent in the current thinking phase; `None` when idle.
    #[serde(skip)]
    thinking: Option<Duration>,
    /// When this view was last ticked, so the time it spent parked off screen
    /// is counted too: a session resumed hours later kept showing the few
    /// seconds it had been on screen, because only the frame delta added up.
    #[serde(skip)]
    last_tick: Option<std::time::Instant>,
    /// Time this view has been ticked for, used to animate rows that keep a
    /// spinner after the turn moved on, like a call running as a job.
    #[serde(skip)]
    clock: Duration,
    /// What the turn is doing now, for the footer's word.
    #[serde(skip)]
    turn: Option<crate::ui_model::TurnState>,
    /// The provider's finer phase, when the host reported one.
    #[serde(skip)]
    phase: Option<norte_code_wire::TurnPhaseName>,
    #[serde(skip)]
    streaming: Option<Duration>,
    /// The y of the item area, set during render; used for click hit tests.
    #[serde(skip)]
    origin_y: u16,
    /// Whether the view follows the tail as new content streams in.
    #[serde(skip)]
    follow_tail: bool,
    /// The page before the oldest item, once the reader nears the top.
    #[serde(skip)]
    older: OlderPage,
    /// The transcript's area; mouse hit-testing is meaningless without it.
    #[serde(skip)]
    area: Rect,
    /// The in-progress text selection.
    #[serde(skip)]
    selection: Option<Selection>,
    /// The painted lines of the last render, one per row.
    #[serde(skip)]
    painted: Vec<Vec<String>>,
    /// Whether the row's source item may be copied or highlighted.
    #[serde(skip)]
    painted_copyable: Vec<bool>,
    /// Whether a row carries the user message's leading bar.
    #[serde(skip)]
    painted_user: Vec<bool>,
    /// Which item owns each visible row, cached by the last render.
    #[serde(skip)]
    row_map: Vec<Option<PaintedRow>>,
    /// The scrollbar drawn in the last frame, when the content overflows.
    #[serde(skip)]
    scrollbar: Option<Scrollbar>,
    /// Whether the user is dragging the scrollbar thumb.
    #[serde(skip)]
    dragging_thumb: bool,
    /// The open message menu, if any.
    #[serde(skip)]
    menu: Option<MessageMenu>,
    /// The message the user last clicked, highlighted in the stream.
    #[serde(skip)]
    focused_item: Option<usize>,
    /// Message actions waiting for the host.
    #[serde(skip)]
    message_actions: Vec<MessageAction>,
    /// Toast requests waiting for the host.
    #[serde(skip)]
    toasts: Vec<ToastRequest>,
    /// How edit diffs are drawn.
    #[serde(skip)]
    diff_mode: crate::diff::DiffMode,
    #[serde(skip)]
    tool_preferences: ToolPreferences,
    /// Rendered Markdown for message items, indexed like `items`.
    #[serde(skip)]
    docs: Vec<Option<super::markdown::Markdown>>,
    /// The palette the cached documents were rendered with.
    #[serde(skip)]
    doc_theme: Option<Theme>,
    /// The one clipboard all copy paths write to.
    #[serde(skip)]
    clipboard: Arc<dyn crate::clipboard::Clipboard>,
}

/// The older page the reader scrolled back to, asked for once.
#[derive(Default)]
struct OlderPage {
    /// Whether a page was already asked for and has not arrived.
    requested: bool,
    /// The turn that page ends before, waiting for the app to send it.
    before: Option<String>,
}

impl OlderPage {
    fn request(&mut self, oldest: Option<String>) {
        if self.requested {
            return;
        }
        if let Some(turn) = oldest {
            self.requested = true;
            self.before = Some(turn);
        }
    }

    fn take(&mut self) -> Option<String> {
        let turn = self.before.take();
        if turn.is_none() {
            self.requested = false;
        }
        turn
    }

    fn arrived(&mut self) {
        self.requested = false;
    }
}

#[derive(Default)]
struct ToolPreferences {
    output_expanded: bool,
    grouped_activity: bool,
}

/// What the message menu was asked to do.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum MessageAction {
    /// Fork the session at this message's turn.
    Fork { turn: Option<u64> },
    /// Rewind the session to this message's turn.
    Rewind { turn: Option<u64> },
}

/// A transient message the view asks the host to display.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ToastRequest {
    pub(crate) text: String,
    pub(crate) tone: Tone,
}

/// An open message menu.
#[derive(Clone, Copy, Debug)]
struct MessageMenu {
    /// The item the menu belongs to.
    item: usize,
    /// Screen column where the click happened.
    column: u16,
    /// Screen row where the click happened.
    row: u16,
}

/// A cell position in transcript coordinates (rows from the transcript's top).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
struct Pos {
    /// Row within the transcript.
    row: u16,
    /// Column within the transcript.
    col: u16,
}

/// The drag-selected range.
#[derive(Clone, Copy, Debug)]
struct Selection {
    /// Where the drag started.
    anchor: Pos,
    /// Where the drag currently is.
    cur: Pos,
}

impl Default for Transcript {
    fn default() -> Self {
        Self::new()
    }
}

impl Transcript {
    pub(crate) fn set_sessionless(&mut self, sessionless: bool) {
        let empty = self
            .items
            .iter()
            .all(|item| matches!(item, Item::Notice { .. }));
        self.welcome.set_visible(sessionless && empty);
    }

    pub(crate) fn welcome_animating(&self) -> bool {
        self.welcome.animating()
    }

    /// Creates a bottom-pinned empty stream with default retention.
    pub(crate) fn new() -> Self {
        Self::with_retention(RetentionConfig::default())
    }

    /// Creates a bottom-pinned empty stream with the host's retention limits.
    pub(crate) fn with_retention(retention: RetentionConfig) -> Self {
        Self {
            items: Vec::new(),
            welcome: super::welcome::Welcome::default(),
            retention,
            first_visible: u16::MAX,
            view_height: 0,
            heights: Vec::new(),
            content_height: 0,
            heights_width: 0,
            dirty: true,
            thinking: None,
            last_tick: None,
            clock: Duration::ZERO,
            turn: None,
            phase: None,
            streaming: None,
            origin_y: 0,
            area: Rect::new(0, 0, 0, 0),
            selection: None,
            painted: Vec::new(),
            painted_copyable: Vec::new(),
            painted_user: Vec::new(),
            row_map: Vec::new(),
            scrollbar: None,
            dragging_thumb: false,
            menu: None,
            focused_item: None,
            message_actions: Vec::new(),
            toasts: Vec::new(),
            diff_mode: crate::diff::DiffMode::Unified,
            tool_preferences: ToolPreferences::default(),
            docs: Vec::new(),
            doc_theme: None,
            follow_tail: true,
            older: OlderPage::default(),
            clipboard: crate::clipboard::system(),
        }
    }

    /// Use a test clipboard instead of the platform one.
    #[cfg(test)]
    pub(crate) fn set_clipboard(&mut self, clipboard: Arc<dyn crate::clipboard::Clipboard>) {
        self.clipboard = clipboard;
    }

    /// The items on screen, for a test outside this module.
    #[cfg(test)]
    pub(crate) fn items(&self) -> &[Item] {
        &self.items
    }

    /// Set the diff layout; a change rebuilds the cached row heights.
    pub(crate) fn set_diff_mode(&mut self, mode: crate::diff::DiffMode) {
        if self.diff_mode != mode {
            self.diff_mode = mode;
            self.dirty = true;
        }
    }

    /// Set the default expansion and activity grouping preferences.
    pub(crate) fn set_tool_preferences(&mut self, show_output: bool, verbosity: bool) {
        if self.tool_preferences.output_expanded == show_output
            && self.tool_preferences.grouped_activity == verbosity
        {
            return;
        }
        let verbosity_changed = self.tool_preferences.grouped_activity != verbosity;
        self.tool_preferences = ToolPreferences {
            output_expanded: show_output,
            grouped_activity: verbosity,
        };
        if verbosity_changed {
            let items = std::mem::take(&mut self.items);
            self.items = if verbosity {
                group_activity_items(items)
            } else {
                flatten_activity_items(items)
            };
            if verbosity && self.thinking.is_some() {
                self.ensure_activity(ActivityStatus::Thinking);
            }
        }
        for item in &mut self.items {
            if let Item::Activity {
                expanded, status, ..
            } = item
                && verbosity_changed
            {
                *expanded = matches!(
                    status,
                    ActivityStatus::Thinking | ActivityStatus::Tool { .. }
                );
            }
        }
        self.dirty = true;
    }

    fn reset_render_cache(&mut self) {
        self.heights.clear();
        self.docs.clear();
        self.painted.clear();
        self.painted_copyable.clear();
        self.painted_user.clear();
        self.row_map.clear();
        self.content_height = 0;
        self.heights_width = 0;
        self.doc_theme = None;
        self.dirty = true;
    }

    fn trim_items(&mut self) {
        if self.items.len() < self.retention.transcript_max_items {
            return;
        }
        let skip = self.items.len() - self.retention.transcript_keep_items;
        self.items.drain(..skip);
        self.focused_item = self.focused_item.and_then(|item| item.checked_sub(skip));
        if let Some(menu) = self.menu.as_mut() {
            menu.item = menu.item.saturating_sub(skip);
        }
        self.reset_render_cache();
    }

    pub(crate) fn take_view(&mut self) -> Self {
        let mut empty = Self::with_retention(self.retention);
        std::mem::swap(&mut empty, self);
        empty
    }

    pub(crate) fn clear_all(&mut self) {
        self.items.clear();
        self.thinking = None;
        self.streaming = None;
        self.reset_render_cache();
        self.first_visible = u16::MAX;
        self.follow_tail = true;
    }

    /// Replace the stream with a history page; scroll pins to the bottom.
    pub(crate) fn replace_history(&mut self, items: Vec<norte_code_wire::HistoryItem>) {
        self.items.clear();
        self.thinking = None;
        self.reset_render_cache();
        let mut pending_calls = VecDeque::<(Option<String>, Option<String>, String)>::new();
        for item in items {
            self.append_history_item(item, &mut pending_calls);
        }
        self.trim_items();
        self.dirty = true;
        self.first_visible = u16::MAX;
        self.follow_tail = true;
    }

    fn append_history_item(
        &mut self,
        item: norte_code_wire::HistoryItem,
        pending_calls: &mut VecDeque<(Option<String>, Option<String>, String)>,
    ) {
        match item.kind {
            norte_code_wire::HistoryItemKind::User => {
                let text = match provenance_label(item.provenance.as_ref()) {
                    Some(label) if item.content.is_empty() => label,
                    Some(label) => format!("{}\n{label}", item.content),
                    None => item.content,
                };
                self.push(Item::User {
                    text,
                    turn: parse_turn(item.turn_id.as_deref()),
                });
            }
            norte_code_wire::HistoryItemKind::Assistant => self.push(Item::Assistant {
                text: item.content,
                turn: parse_turn(item.turn_id.as_deref()),
            }),
            norte_code_wire::HistoryItemKind::Reasoning => self.push(Item::Reasoning {
                text: item.content,
                expanded: false,
            }),
            norte_code_wire::HistoryItemKind::Refusal => self.push(Item::Notice {
                text: item.content,
                tone: Tone::Warn,
            }),
            norte_code_wire::HistoryItemKind::ToolResult => {
                self.attach_history_tool_result(
                    item.call_id.as_deref(),
                    item.turn_id.as_deref(),
                    &item.content,
                    pending_calls,
                );
            }
            norte_code_wire::HistoryItemKind::SystemEvent
            | norte_code_wire::HistoryItemKind::Tool
            | norte_code_wire::HistoryItemKind::ToolCall => {
                let mut lines = item.content.lines();
                let first = lines.next().unwrap_or("tool").trim();
                let has_brace = first.ends_with('{');
                let summary = first.strip_suffix('{').unwrap_or(first).trim().to_owned();
                let rest = lines.collect::<Vec<_>>().join("\n");
                let arguments = if has_brace { format!("{{{rest}") } else { rest };
                let edit = (summary == "edit")
                    .then(|| serde_json::from_str::<crate::diff::EditArgs>(&arguments).ok())
                    .flatten();
                let shell = serde_json::from_str::<serde_json::Value>(&arguments)
                    .ok()
                    .and_then(|value| {
                        serde_json::from_value::<crate::shell::ShellArgs>(value).ok()
                    });
                let command = shell.as_ref().and_then(crate::shell::ShellArgs::command);
                let is_shell = matches!(summary.as_str(), "shell" | "bash");
                let delegation = serde_json::from_str::<serde_json::Value>(&arguments)
                    .ok()
                    .and_then(|value| crate::delegation::label(&summary, &value, None));
                let target = edit
                    .as_ref()
                    .and_then(|edit| edit.path.clone())
                    .or(delegation)
                    .or_else(|| command.map(str::to_owned));
                let diff = edit
                    .as_ref()
                    .and_then(|edit| crate::diff::preview(None, edit));
                let console = if is_shell {
                    command.map(|command| {
                        Box::new(
                            Console::new(command)
                                .with_max_visible(6)
                                .with_output_preview()
                                .with_output_visible(self.tool_preferences.output_expanded)
                                .with_max_retained_lines(Some(self.retention.console_max_lines)),
                        )
                    })
                } else {
                    None
                };
                let call_id = item.id;
                pending_calls.push_back((
                    item.call_id.clone(),
                    item.turn_id.clone(),
                    call_id.clone(),
                ));
                self.push(Item::Tool {
                    call_id,
                    name: if summary.len() > 40 {
                        let clipped: String = summary.chars().take(39).collect();
                        format!("{clipped}…")
                    } else {
                        summary
                    },
                    target,
                    state: ToolState::Done,
                    expanded: self.tool_preferences.output_expanded,
                    meta: None,
                    diff,
                    output: None,
                    error: None,
                    console,
                });
            }
        }
    }

    /// Gives a replayed result to the call it answers.
    ///
    /// The call id decides when the page carries one. Without it, the turn is
    /// the next best thing: it keeps a missing result from shifting every
    /// later one onto the wrong call.
    fn attach_history_tool_result(
        &mut self,
        call_id: Option<&str>,
        turn_id: Option<&str>,
        content: &str,
        pending_calls: &mut VecDeque<(Option<String>, Option<String>, String)>,
    ) {
        let position = call_id
            .and_then(|call_id| {
                pending_calls
                    .iter()
                    .position(|(id, _, _)| id.as_deref() == Some(call_id))
            })
            .or_else(|| {
                pending_calls
                    .iter()
                    .position(|(_, turn, _)| turn.as_deref() == turn_id)
            })
            .or_else(|| pending_calls.iter().position(|(_, turn, _)| turn.is_none()));
        match position.and_then(|position| pending_calls.remove(position)) {
            Some((_, _, call_id)) => self.set_history_tool_result(&call_id, content),
            None => self.push(Item::Notice {
                text: "tool result arrived without its call".to_owned(),
                tone: Tone::Warn,
            }),
        }
    }

    fn set_history_tool_result(&mut self, call_id: &str, output: &str) {
        for_each_tool_mut(&mut self.items, &mut |item| {
            if let Item::Tool {
                call_id: id,
                name,
                output: tool_output,
                console,
                state,
                diff,
                error,
                ..
            } = item
                && id == call_id
            {
                if name == "edit" && output.starts_with("edit failed:") {
                    *state = ToolState::Failed;
                    *diff = None;
                    *error = Some(output.to_owned());
                } else {
                    *tool_output = (!matches!(name.as_str(), "shell" | "bash")
                        && !output.is_empty())
                    .then(|| output.to_owned());
                }
                if let Some(console) = console {
                    for line in output.lines() {
                        crate::console_log::push_line(
                            console,
                            line.to_owned(),
                            norte_code_wire::OutputStream::Stdout,
                            self.retention,
                        );
                    }
                    console.set_exit(Some(0));
                }
            }
        });
    }

    /// Append an item; the view stays pinned to the bottom while following the tail.
    pub(crate) fn push(&mut self, mut item: Item) {
        match &mut item {
            Item::Tool {
                name,
                target,
                meta,
                state,
                expanded,
                ..
            } => {
                *expanded = self.tool_preferences.output_expanded;
                let running = *state == ToolState::Running;
                if running {
                    set_activity_status(
                        &mut self.items,
                        ActivityStatus::Tool {
                            name: name.clone(),
                            context: target.clone(),
                            meta: meta.clone(),
                        },
                    );
                    self.thinking = Some(Duration::ZERO);
                }
                if self.tool_preferences.grouped_activity {
                    push_activity_entry(&mut self.items, item, true);
                    self.thinking = if running { Some(Duration::ZERO) } else { None };
                } else {
                    self.close_activity();
                    if running {
                        self.thinking = Some(Duration::ZERO);
                    }
                    self.items.push(item);
                }
                self.dirty = true;
                if self.follow_tail {
                    self.first_visible = u16::MAX;
                }
                return;
            }
            Item::Reasoning { .. } => {
                if self.tool_preferences.grouped_activity {
                    set_activity_status(&mut self.items, ActivityStatus::Thinking);
                    push_activity_entry(&mut self.items, item, true);
                    self.thinking = Some(Duration::ZERO);
                } else {
                    self.close_activity();
                    self.items.push(item);
                    self.thinking = None;
                }
                self.dirty = true;
                if self.follow_tail {
                    self.first_visible = u16::MAX;
                }
                return;
            }
            Item::Activity { .. } => {}
            _ => self.close_activity(),
        }
        self.items.push(item);
        self.trim_items();
        self.dirty = true;
        if self.follow_tail {
            self.first_visible = u16::MAX;
        }
    }

    /// Report a retry; the previous retry line is rewritten in place so a
    /// failure streak stays one line. A streak separated from an older one
    /// by other items starts a new line.
    pub(crate) fn push_retry(&mut self, text: String, tone: Tone) {
        if let Some(Item::Retry {
            text: current,
            tone: current_tone,
        }) = self.items.last_mut()
        {
            *current = text;
            *current_tone = tone;
            self.dirty = true;
            return;
        }
        self.push(Item::Retry { text, tone });
    }

    /// Say what the turn is doing, so the footer names it.
    pub(crate) fn set_turn(&mut self, turn: crate::ui_model::TurnState) {
        self.turn = Some(turn);
        if !turn.is_active() {
            self.phase = None;
        }
    }

    /// Say the provider's finer phase, so the footer names it precisely.
    pub(crate) fn set_phase(&mut self, phase: Option<norte_code_wire::TurnPhaseName>) {
        self.phase = phase;
    }

    /// Begin the thinking row.
    pub(crate) fn start_thinking(&mut self) {
        self.streaming = None;
        if self.tool_preferences.grouped_activity {
            self.thinking = Some(Duration::from_millis(1));
            self.ensure_activity(ActivityStatus::Thinking);
        } else if self.thinking.is_none() {
            self.thinking = Some(Duration::from_millis(1));
        }
    }

    /// End the thinking row.
    pub(crate) fn stop_thinking(&mut self) {
        self.thinking = None;
        self.streaming = None;
    }

    /// Close every `Running` tool block the turn left open.
    ///
    /// `Interrupted` and not `Done`: the call never answered, so a check mark
    /// would claim a success nobody saw.
    pub(crate) fn interrupt_running_tools(&mut self) {
        for_each_tool_mut(&mut self.items, &mut |item| {
            if let Item::Tool { state, console, .. } = item
                && *state == ToolState::Running
            {
                *state = ToolState::Interrupted;
                if let Some(console) = console
                    && console.is_running()
                {
                    console.set_exit(None);
                }
            }
        });
        self.dirty = true;
    }

    /// Moves the tool row a job belongs to to the state the job is in now.
    ///
    /// A detached call is drawn as running until the job itself ends: the
    /// call's own answer only says it stopped being waited for. The job names
    /// the call when it has one; without it, every detached row follows the
    /// job, since the session usually has only one.
    pub(crate) fn set_job_tool_state(&mut self, call_id: &str, state: ToolState) -> bool {
        let mut changed = false;
        for_each_tool_mut(&mut self.items, &mut |item| {
            if let Item::Tool {
                call_id: id,
                state: current,
                ..
            } = item
                && *current == ToolState::Detached
                && (call_id.is_empty() || id == call_id)
            {
                *current = state;
                changed = true;
            }
        });
        if changed {
            self.dirty = true;
        }
        changed
    }

    /// Append streaming output to the console with the given call id.
    pub(crate) fn append_console_output(
        &mut self,
        call_id: &str,
        chunk: &str,
        stream: norte_code_wire::OutputStream,
    ) -> bool {
        let mut appended = false;
        for_each_tool_mut(&mut self.items, &mut |item| {
            if let Item::Tool {
                call_id: id,
                console: Some(console),
                ..
            } = item
                && *id == call_id
            {
                crate::console_log::push_chunk(console, chunk, stream, self.retention);
                appended = true;
            }
        });
        if appended {
            self.dirty = true;
        }
        appended
    }

    /// Flip the `Running` tool block with the given call id to `Done`.
    pub(crate) fn finish_tool(
        &mut self,
        call_id: &str,
        is_error: bool,
        detached: bool,
        output: Option<&str>,
        error: Option<&str>,
    ) {
        let mut finished = false;
        for_each_tool_mut(&mut self.items, &mut |item| {
            if let Item::Tool {
                call_id: id,
                state,
                console,
                output: tool_output,
                error: tool_error,
                diff,
                meta,
                name,
                ..
            } = item
                && *id == call_id
                && *state == ToolState::Running
            {
                *state = if detached {
                    ToolState::Detached
                } else if is_error {
                    ToolState::Failed
                } else {
                    ToolState::Done
                };
                if let Some(console) = console {
                    // A detached process has not exited: it keeps the running
                    // status instead of borrowing an exit code it never had.
                    if detached {
                        console.set_exit(None);
                    } else {
                        console.set_exit(if is_error { Some(1) } else { Some(0) });
                    }
                }
                let output = output.filter(|text| !text.is_empty());
                let duplicate_console_output = matches!(name.as_str(), "shell" | "bash")
                    && console.as_ref().is_some_and(|console| {
                        console.lines().join("\n").trim() == output.unwrap_or_default().trim()
                    });
                *tool_output = if (name == "edit"
                    && diff.as_ref().is_some_and(|diff| diff.number_width() > 0))
                    || duplicate_console_output
                    || detached
                {
                    None
                } else {
                    output.map(str::to_owned)
                };
                if name == "edit" && is_error {
                    *diff = None;
                    *meta = None;
                }
                *tool_error = error.filter(|text| !text.is_empty()).map(str::to_owned);
                finished = true;
            }
        });
        if finished {
            set_activity_status(&mut self.items, ActivityStatus::Thinking);
            self.thinking = Some(Duration::ZERO);
            self.dirty = true;
        }
    }

    /// Append assistant text; merges into the trailing assistant block.
    pub(crate) fn push_assistant_text(
        &mut self,
        text: &str,
        turn: Option<&crate::ui_model::ActiveTurn>,
    ) {
        self.close_activity();
        if self.streaming.is_none() {
            self.streaming = Some(Duration::ZERO);
        }
        let assistant = self
            .items
            .iter_mut()
            .rev()
            .find_map(|item| match item {
                Item::Assistant { text, .. } => Some(Some(text)),
                Item::Reasoning { .. } => None,
                Item::Activity { entries, .. }
                    if entries
                        .iter()
                        .all(|entry| matches!(entry, Item::Reasoning { .. })) =>
                {
                    None
                }
                _ => Some(None),
            })
            .flatten();
        if let Some(existing) = assistant {
            existing.push_str(text);
            self.dirty = true;
            return;
        }
        self.push(Item::Assistant {
            text: text.to_string(),
            turn: turn.and_then(|turn| crate::ui::parse_turn(Some(&turn.id))),
        });
    }

    /// Append reasoning text to the open reasoning block.
    ///
    /// Merge reasoning across interleaved answer deltas until a tool or input.
    pub(crate) fn push_reasoning_text(&mut self, text: &str) {
        let current = self
            .items
            .iter_mut()
            .rev()
            .find_map(|item| match item {
                Item::Reasoning { text, .. } => Some(Some(text)),
                Item::Assistant { .. } => None,
                Item::Activity { entries, .. } => {
                    entries.iter_mut().next_back().map(|entry| match entry {
                        Item::Reasoning { text, .. } => Some(text),
                        _ => None,
                    })
                }
                _ => Some(None),
            })
            .flatten();
        if let Some(existing) = current {
            existing.push_str(text);
            self.dirty = true;
            return;
        }
        self.push(Item::Reasoning {
            text: text.to_string(),
            expanded: false,
        });
    }

    fn ensure_activity(&mut self, status: ActivityStatus) {
        if let Some(Item::Activity {
            status: current,
            expanded,
            ..
        }) = self.items.last_mut()
        {
            *current = status;
            *expanded = true;
            self.dirty = true;
            return;
        }
        self.items.push(Item::Activity {
            entries: Vec::new(),
            grouped: self.tool_preferences.grouped_activity,
            expanded: true,
            status,
        });
        self.dirty = true;
    }

    fn close_activity(&mut self) {
        if let Some(Item::Activity {
            entries,
            grouped,
            expanded,
            status,
        }) = self.items.last_mut()
        {
            if entries.is_empty() {
                self.items.pop();
            } else {
                *status = ActivityStatus::Complete;
                if *grouped {
                    *expanded = false;
                }
            }
            self.dirty = true;
        }
        self.thinking = None;
    }

    /// Finish the current activity block at the end of a turn.
    pub(crate) fn finish_activity(&mut self) {
        self.close_activity();
    }

    fn item_height(
        item: &Item,
        width: usize,
        diff_mode: crate::diff::DiffMode,
        doc_lines: Option<usize>,
    ) -> u16 {
        match item {
            Item::User { .. } | Item::Assistant { .. } => u16::try_from(doc_lines.unwrap_or(1))
                .unwrap_or(u16::MAX)
                .saturating_add(BLOCK_GAP),
            Item::Notice { text, tone } => NoticeRow::labeled(width, *tone).height(text),
            Item::Retry { text, tone } => NoticeRow::compact(width, *tone).height(text),
            Item::Reasoning { expanded, .. } => {
                if *expanded {
                    u16::try_from(doc_lines.unwrap_or(1) + 1)
                        .unwrap_or(u16::MAX)
                        .saturating_add(BLOCK_GAP)
                } else {
                    1 + BLOCK_GAP
                }
            }
            Item::Tool {
                name,
                target,
                state,
                meta,
                diff,
                output,
                error,
                console,
                expanded,
                ..
            } => {
                let tool = u16::try_from(width).unwrap_or(u16::MAX);
                let command = console
                    .as_ref()
                    .map(|console| console.command.as_str())
                    .filter(|_| *expanded);
                let body = tool_body(
                    diff.as_ref(),
                    output.as_deref(),
                    error.as_deref(),
                    *expanded,
                );
                let header = ToolHeader {
                    name,
                    target: target.as_deref(),
                    state: *state,
                    meta: meta.as_deref(),
                    expanded: *expanded,
                    useful: has_body(
                        diff.as_ref(),
                        output.as_deref(),
                        error.as_deref(),
                        console.as_deref(),
                    ),
                    backgroundable: *state == ToolState::Running,
                    frame: 0,
                };
                let layout = ToolLayout::new(tool, &header, &body, command, diff_mode);
                let console_width = u16::try_from(width.saturating_sub(4)).unwrap_or(u16::MAX);
                layout
                    .height()
                    .saturating_add(console.as_ref().map_or(0, |console| {
                        console.wrapped_height(console_width).saturating_add(2)
                    }))
            }
            Item::Activity {
                entries,
                grouped,
                expanded,
                ..
            } => {
                let children = if *grouped && !*expanded {
                    0
                } else {
                    entries.iter().fold(0_u16, |height, entry| {
                        height.saturating_add(Self::item_height(entry, width, diff_mode, None))
                    })
                };
                if *grouped {
                    children.saturating_add(2)
                } else {
                    children
                }
            }
        }
    }

    fn compute_heights(&mut self, width: u16, theme: Theme) {
        if !self.dirty && self.heights_width == width && self.doc_theme == Some(theme) {
            return;
        }
        let cells = usize::from(width);
        self.docs = self
            .items
            .iter()
            .map(|item| match item {
                Item::User { text, .. } => Some(super::markdown::Markdown::render(
                    text,
                    u16::try_from(cells.saturating_sub(1)).unwrap_or(u16::MAX),
                    &theme,
                )),
                Item::Assistant { text, .. } => {
                    Some(super::markdown::Markdown::render(text, width, &theme))
                }
                Item::Reasoning { text, .. } => Some(super::markdown::Markdown::render(
                    text,
                    u16::try_from(cells.saturating_sub(2)).unwrap_or(u16::MAX),
                    &theme,
                )),
                _ => None,
            })
            .collect();
        self.heights = self
            .items
            .iter()
            .enumerate()
            .map(|(index, item)| {
                let lines = self
                    .docs
                    .get(index)
                    .and_then(Option::as_ref)
                    .map(|doc| doc.lines.len());
                Self::item_height(item, cells, self.diff_mode, lines)
            })
            .collect();
        self.content_height = self
            .heights
            .iter()
            .fold(0u16, |total, height| total.saturating_add(*height));
        self.heights_width = width;
        self.doc_theme = Some(theme);
        self.dirty = false;
        let max = self.max_offset();
        if self.follow_tail {
            self.first_visible = max;
            return;
        }
        if self.first_visible == u16::MAX || self.first_visible > max {
            self.first_visible = max;
        }
    }

    fn max_offset(&self) -> u16 {
        self.content_height.saturating_sub(self.view_height)
    }

    /// Flip the expansion of the reasoning block at `row`, when that row is one.
    pub(crate) fn toggle_reasoning_at(&mut self, row: u16) -> bool {
        let theme = self.doc_theme.unwrap_or_default();
        self.compute_heights(self.heights_width.max(1), theme);
        let mut top = 0u16;
        for (index, height) in self.heights.iter().enumerate() {
            let end = top.saturating_add(*height);
            if row >= top && row < end {
                if toggle_reasoning_in_item(
                    &mut self.items[index],
                    row - top,
                    usize::from(self.heights_width.max(1)),
                    self.diff_mode,
                ) {
                    self.dirty = true;
                    return true;
                }
                return false;
            }
            top = end;
        }
        false
    }

    /// Flip the expansion of the shell output at `row`, when that row has one.
    pub(crate) fn toggle_console_at(&mut self, row: u16) -> bool {
        let theme = self.doc_theme.unwrap_or_default();
        self.compute_heights(self.heights_width.max(1), theme);
        let mut top = 0u16;
        for (index, height) in self.heights.iter().enumerate() {
            let end = top.saturating_add(*height);
            if row >= top && row < end {
                if toggle_console_in_item(
                    &mut self.items[index],
                    row - top,
                    usize::from(self.heights_width.max(1)),
                    self.diff_mode,
                ) {
                    self.dirty = true;
                    return true;
                }
                return false;
            }
            top = end;
        }
        false
    }

    /// Flip the details of a tool call at its header row.
    pub(crate) fn toggle_tool_at(&mut self, row: u16) -> bool {
        let theme = self.doc_theme.unwrap_or_default();
        self.compute_heights(self.heights_width.max(1), theme);
        let mut top = 0_u16;
        for (index, height) in self.heights.iter().enumerate() {
            let end = top.saturating_add(*height);
            if row >= top && row < end {
                if toggle_tool_in_item(
                    &mut self.items[index],
                    row - top,
                    usize::from(self.heights_width.max(1)),
                    self.diff_mode,
                ) {
                    self.dirty = true;
                    return true;
                }
                return false;
            }
            top = end;
        }
        false
    }

    /// Paint one tool row with its diff or its live console underneath.
    fn paint_tool_item(
        item: &mut Item,
        rect: Rect,
        buf: &mut Buffer,
        cx: &mut Context,
        paint: &ItemPaint<'_>,
    ) {
        let Item::Tool {
            name,
            target,
            state,
            expanded,
            meta,
            diff,
            output,
            error,
            console,
            ..
        } = item
        else {
            return;
        };
        let command = console.as_ref().map(|console| console.command.as_str());
        let body = tool_body(
            diff.as_ref(),
            output.as_deref(),
            error.as_deref(),
            *expanded,
        );
        let header = ToolHeader {
            name,
            target: target.as_deref(),
            state: *state,
            meta: meta.as_deref(),
            expanded: *expanded,
            useful: has_body(
                diff.as_ref(),
                output.as_deref(),
                error.as_deref(),
                console.as_deref(),
            ),
            // The host publishes a detach token for a call in flight; once the
            // call answered there is nothing to let go of.
            backgroundable: *state == ToolState::Running,
            frame: paint
                .thinking
                .or(paint.streaming)
                .or(paint.clock)
                .map_or(0, |elapsed| {
                    usize::try_from(elapsed.as_millis() / 80).unwrap_or(0)
                }),
        };
        let layout = ToolLayout::new(
            rect.width,
            &header,
            &body,
            command.filter(|_| *expanded),
            paint.diff_mode,
        );
        tool::paint_tool(
            buf,
            rect,
            &header,
            &body,
            command.filter(|_| *expanded),
            &layout,
            &ToolPaint {
                clip: paint.clip,
                diff_mode: paint.diff_mode,
                diff_path: target.as_deref().unwrap_or("edit"),
                theme: paint.theme,
            },
        );
        if let Some(console) = console {
            let console_width = rect.width.saturating_sub(4);
            let rows = console.wrapped_height(console_width);
            // Keep a visual gutter between the tool summary and its stdout panel.
            let y = rect
                .y
                .saturating_add(1)
                .saturating_add(layout.body_rows())
                .saturating_add(1);
            if y < paint.clip {
                console.render(
                    Rect {
                        x: rect.x.saturating_add(1),
                        y,
                        width: rect.width.saturating_sub(2),
                        height: rows.min(paint.clip.saturating_sub(y)),
                    },
                    buf,
                    cx,
                    paint.theme,
                );
            }
        }
    }

    fn paint_activity_item(
        item: &mut Item,
        rect: Rect,
        buf: &mut Buffer,
        cx: &mut Context,
        paint: &ItemPaint<'_>,
    ) {
        let Item::Activity {
            entries,
            grouped,
            expanded,
            status,
        } = item
        else {
            return;
        };
        let mut y = rect.y;
        if *grouped {
            paint_activity_header(
                buf,
                Rect { height: 1, ..rect },
                status,
                entries,
                *expanded,
                paint,
            );
            if !*expanded {
                return;
            }
            y = y.saturating_add(1);
        }
        for entry in entries {
            let height = Self::item_height(entry, usize::from(rect.width), paint.diff_mode, None);
            Self::paint_item(
                entry,
                Rect { y, height, ..rect },
                buf,
                cx,
                &ItemPaint {
                    focused: false,
                    doc: None,
                    ..*paint
                },
            );
            y = y.saturating_add(height);
        }
    }

    fn paint_item(
        item: &mut Item,
        rect: Rect,
        buf: &mut Buffer,
        cx: &mut Context,
        paint: &ItemPaint<'_>,
    ) {
        let theme = paint.theme;
        match item {
            Item::User { .. } => {
                if paint.focused {
                    buf.set_style(rect, Style::default().bg(theme.secondary));
                }
                paint_user(buf, rect, paint.doc, paint.clip, theme);
            }
            Item::Assistant { .. } => {
                if paint.focused {
                    buf.set_style(rect, Style::default().bg(theme.secondary));
                }
                paint_assistant(buf, rect, paint.doc, paint.clip, paint.streaming, theme);
            }
            Item::Tool { .. } => {
                Self::paint_tool_item(item, rect, buf, cx, paint);
            }
            Item::Activity { .. } => {
                Self::paint_activity_item(item, rect, buf, cx, paint);
            }
            Item::Notice { text, tone } => NoticeRow::labeled(usize::from(rect.width), *tone)
                .paint(buf, rect, text, paint.clip, theme),
            Item::Retry { text, tone } => NoticeRow::compact(usize::from(rect.width), *tone)
                .paint(buf, rect, text, paint.clip, theme),
            Item::Reasoning { text, expanded } => {
                paint_reasoning(buf, rect, text, *expanded, paint.doc, paint.clip, theme);
            }
        }
    }

    fn blit_visible_rows(
        source: &Buffer,
        target: &mut Buffer,
        content: Rect,
        screen_y: u16,
        first_row: u16,
        rows: u16,
    ) {
        for row in 0..rows {
            for column in 0..content.width {
                let Some(cell) = source.cell(ratatui::layout::Position::new(
                    content.x + column,
                    first_row + row,
                )) else {
                    continue;
                };
                if let Some(dst) = target.cell_mut(ratatui::layout::Position::new(
                    content.x + column,
                    screen_y + row,
                )) {
                    *dst = cell.clone();
                }
            }
        }
    }

    /// Paint the selection over the text cells only.
    ///
    /// Rows with no text or with system content stay untouched, and the
    /// highlight never reaches past the trailing spaces of a line.
    fn paint_selection(&self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        let Some(selection) = self.selection else {
            return;
        };
        let Some((start, end)) = Self::ordered_selection(selection) else {
            return;
        };
        for offset in 0..=(end.row - start.row) {
            let row = start.row + offset;
            let row_index = usize::from(row);
            if !self
                .painted_copyable
                .get(usize::from(row))
                .copied()
                .unwrap_or(true)
            {
                continue;
            }
            let Some(line) = self.painted.get(row_index) else {
                continue;
            };
            let text_end = line
                .iter()
                .rposition(|symbol| !symbol.trim().is_empty())
                .map_or(0, |column| column + 1);
            if text_end == 0 {
                continue;
            }
            let from = if row == start.row {
                usize::from(start.col)
            } else {
                0
            };
            let from = if self.painted_user.get(row_index).copied().unwrap_or(false) {
                from.max(2)
            } else {
                from
            };
            let mut to = if row == end.row {
                usize::from(end.col).saturating_add(1).min(text_end)
            } else {
                text_end
            };
            if let Some(bar) = self.scrollbar {
                let rail = usize::from(bar.x.saturating_sub(area.x));
                to = to.min(rail);
            }
            if from >= to {
                continue;
            }
            let y = area.y + row;
            for x in from..to {
                let position = ratatui::layout::Position::new(
                    area.x + u16::try_from(x).unwrap_or(u16::MAX),
                    y,
                );
                if let Some(cell) = buf.cell_mut(position)
                    && !cell.symbol().trim().is_empty()
                {
                    cell.set_bg(theme.accent);
                    cell.set_fg(theme.background);
                }
            }
        }
    }

    /// Which item produced each visible row, if any.
    fn build_row_map(&self) -> Vec<Option<PaintedRow>> {
        let mut map = vec![None; usize::from(self.area.height)];
        if self.heights.len() != self.items.len() {
            return map;
        }
        let mut top = 0u16;
        let visible_start = self.first_visible;
        let visible_end = visible_start.saturating_add(self.area.height);
        for (index, height) in self.heights.iter().enumerate() {
            let end = top.saturating_add(*height);
            let start = top.max(visible_start);
            let stop = end.min(visible_end);
            for row in start..stop {
                map[usize::from(row - visible_start)] = Some(PaintedRow {
                    item: index,
                    offset: row - top,
                });
            }
            top = end;
        }
        map
    }

    /// Remember the painted lines for clipboard extraction.
    fn capture_painted(&mut self, area: Rect, buf: &Buffer, row_map: &[Option<PaintedRow>]) {
        self.painted.clear();
        self.painted_copyable.clear();
        self.painted_user.clear();
        for y in area.y..area.y + area.height {
            let row = usize::from(y - area.y);
            let mut line = Vec::with_capacity(area.width as usize);
            for x in 0..area.width {
                if let Some(cell) = buf.cell(ratatui::layout::Position::new(area.x + x, y)) {
                    line.push(cell.symbol().to_owned());
                }
            }
            let source = row_map.get(row).copied().flatten();
            let copyable = source.is_some_and(|row| self.row_is_copyable(row));
            let user = source
                .is_some_and(|row| matches!(self.items.get(row.item), Some(Item::User { .. })));
            self.painted.push(line);
            self.painted_copyable.push(copyable);
            self.painted_user.push(user);
        }
    }

    fn row_is_copyable(&self, row: PaintedRow) -> bool {
        match self.items.get(row.item) {
            Some(Item::Activity { expanded: true, .. }) => {
                row.offset != 0 && row.offset < self.heights[row.item].saturating_sub(BLOCK_GAP)
            }
            Some(
                Item::User { .. }
                | Item::Assistant { .. }
                | Item::Reasoning { .. }
                | Item::Tool { .. }
                | Item::Activity { grouped: false, .. },
            ) => true,
            _ => false,
        }
    }

    /// The selected range in row/col, ordered.
    fn ordered_selection(selection: Selection) -> Option<(Pos, Pos)> {
        if selection.anchor == selection.cur {
            return None;
        }
        Some(if selection.anchor <= selection.cur {
            (selection.anchor, selection.cur)
        } else {
            (selection.cur, selection.anchor)
        })
    }

    /// The selected text, rows joined by newlines.
    fn selection_text(&self, selection: Selection) -> Option<String> {
        let (start, end) = Self::ordered_selection(selection)?;
        let mut selected_lines = Vec::new();
        for row in start.row..=end.row {
            let row_index = usize::from(row);
            if !self
                .painted_copyable
                .get(usize::from(row))
                .copied()
                .unwrap_or(true)
            {
                continue;
            }
            let Some(line) = self.painted.get(row_index) else {
                continue;
            };
            let cells = line;
            let from = if row == start.row {
                usize::from(start.col)
            } else {
                0
            };
            let from = if self.painted_user.get(row_index).copied().unwrap_or(false) {
                from.max(2)
            } else {
                from
            };
            let mut to = if row == end.row {
                usize::from(end.col).saturating_add(1).min(cells.len())
            } else {
                cells.len()
            };
            if let Some(bar) = self.scrollbar {
                to = to.min(usize::from(bar.x.saturating_sub(self.area.x)));
            }
            if from < to {
                let slice = cells[from..to].concat();
                let text = slice.trim_matches(' ');
                if !text.is_empty() {
                    selected_lines.push(text.to_owned());
                }
            }
        }
        (!selected_lines.is_empty()).then(|| selected_lines.join("\n"))
    }

    /// Mouse: scroll, select text to copy on release, toggle thoughts.
    fn handle_mouse(&mut self, mouse: crossterm::event::MouseEvent) -> Outcome {
        use crossterm::event::{MouseButton, MouseEventKind};

        let inside = mouse.row >= self.area.y
            && mouse.row < self.area.y + self.area.height
            && mouse.column >= self.area.x
            && mouse.column < self.area.x + self.area.width;
        let mut pos = Pos {
            row: mouse.row.saturating_sub(self.area.y),
            col: mouse.column.saturating_sub(self.area.x),
        };
        let bar = self.scrollbar.filter(|_| inside);
        if let Some(bar) = bar {
            // The rail is one cell wide; never let text selection cover it.
            pos.col = pos
                .col
                .min(bar.x.saturating_sub(self.area.x).saturating_sub(1));
        }
        match mouse.kind {
            // The tree hands a mouse event to every widget, so a wheel over
            // the rail would scroll the stream too: only the widget under the
            // pointer takes it.
            MouseEventKind::ScrollUp if inside => {
                self.scroll(-1);
                Outcome::Consumed
            }
            MouseEventKind::ScrollDown if inside => {
                self.scroll(1);
                Outcome::Consumed
            }
            MouseEventKind::Down(MouseButton::Left)
                if let Some(bar) = bar
                    && mouse.column == bar.x =>
            {
                let local = mouse.row.saturating_sub(self.area.y);
                if bar.thumb_contains(local) {
                    self.dragging_thumb = true;
                } else {
                    let page = isize::try_from(self.view_height.max(1)).unwrap_or(isize::MAX);
                    self.scroll(bar.page(local) * page);
                }
                Outcome::Consumed
            }
            // Right click opens the per-message menu at the pointer.
            MouseEventKind::Down(MouseButton::Right) => {
                if self.click_menu(mouse.column, mouse.row) {
                    return Outcome::Consumed;
                }
                if !inside {
                    return Outcome::Ignored;
                }
                let local_row = mouse.row.saturating_sub(self.area.y);
                if let Some(index) = self.message_at(usize::from(local_row)) {
                    self.focused_item = Some(index);
                    self.open_menu(mouse.column, local_row);
                    return Outcome::Consumed;
                }
                self.menu = None;
                Outcome::Consumed
            }
            // Left click selects text (and toggles thoughts on a non-message row).
            MouseEventKind::Down(MouseButton::Left) => {
                if self.click_menu(mouse.column, mouse.row) {
                    return Outcome::Consumed;
                }
                if !inside {
                    return Outcome::Ignored;
                }
                if let Some(url) = self.link_at_screen(mouse.row, mouse.column) {
                    super::markdown::open_link(url);
                    return Outcome::Consumed;
                }
                let row = mouse
                    .row
                    .saturating_sub(self.origin_y)
                    .saturating_add(self.first_visible);
                if self.toggle_tool_at(row)
                    || self.toggle_reasoning_at(row)
                    || self.toggle_console_at(row)
                {
                    return Outcome::Consumed;
                }
                self.start_selection(true, pos)
            }
            MouseEventKind::Up(MouseButton::Left | MouseButton::Right) if self.dragging_thumb => {
                self.dragging_thumb = false;
                Outcome::Consumed
            }
            MouseEventKind::Drag(MouseButton::Left) if self.dragging_thumb => {
                if let Some(bar) = bar {
                    self.drag_thumb(bar, mouse.row.saturating_sub(self.area.y));
                }
                Outcome::Consumed
            }
            MouseEventKind::Drag(MouseButton::Left | MouseButton::Right) => {
                let Some(selection) = &mut self.selection else {
                    return Outcome::Ignored;
                };
                selection.cur = pos;
                Outcome::Consumed
            }
            MouseEventKind::Up(MouseButton::Left | MouseButton::Right) => self.finish_selection(),
            _ => Outcome::Ignored,
        }
    }

    fn paint_menu(&self, buf: &mut Buffer, theme: &Theme) {
        let Some(menu) = self.menu else {
            return;
        };
        let rect = Rect {
            x: menu.column,
            y: menu.row + 1,
            width: 26,
            height: 2,
        };
        // Cover the text under the menu so the buttons stay readable.
        for y in rect.y..rect.y + rect.height {
            for x in rect.x..rect.x + rect.width {
                if let Some(cell) = buf.cell_mut(Position::new(x, y)) {
                    cell.set_symbol(" ");
                    cell.set_style(Style::default().bg(theme.secondary));
                }
            }
        }
        for index in 0..3 {
            let button = Self::menu_button_rect(menu, index);
            let label = ["fork", "copy", "rewind"][index];
            buf.set_stringn(
                button.x,
                button.y,
                label,
                label.len(),
                Style::default()
                    .fg(theme.accent)
                    .bg(theme.secondary)
                    .add_modifier(Modifier::BOLD),
            );
        }
    }

    /// Take the message actions queued by the floating menu.
    pub(crate) fn take_message_actions(&mut self) -> Vec<MessageAction> {
        std::mem::take(&mut self.message_actions)
    }

    /// Take the toast requests queued by copy actions.
    pub(crate) fn take_toasts(&mut self) -> Vec<ToastRequest> {
        std::mem::take(&mut self.toasts)
    }

    /// The item occupying a visible row, if it is a message.
    fn message_at(&self, local_row: usize) -> Option<usize> {
        self.row_map
            .get(local_row)
            .copied()
            .flatten()
            .map(|row| row.item)
            .filter(|index| {
                matches!(
                    self.items.get(*index),
                    Some(Item::User { .. } | Item::Assistant { .. })
                )
            })
    }

    /// The link under a screen cell, when a message has one there.
    fn link_at_screen(&self, screen_row: u16, column: u16) -> Option<&str> {
        let local_row = screen_row.checked_sub(self.area.y)?;
        let row = self.row_map.get(usize::from(local_row))?.as_ref()?;
        let line = usize::from(row.offset);
        let item_data = self.items.get(row.item)?;
        if matches!(item_data, Item::Reasoning { .. }) && line == 0 {
            return None;
        }
        let doc = self.docs.get(row.item)?.as_ref()?;
        let text_x = match item_data {
            Item::User { .. } | Item::Reasoning { .. } => self.area.x + 2,
            _ => self.area.x + 1,
        };
        let line = line.saturating_sub(usize::from(matches!(item_data, Item::Reasoning { .. })));
        let local = usize::from(column.saturating_sub(text_x));
        doc.link_at(line, local)
    }

    /// Open the menu for a clicked message.
    fn open_menu(&mut self, column: u16, local_row: u16) {
        self.menu = self
            .message_at(usize::from(local_row))
            .map(|item| MessageMenu {
                item,
                column,
                row: local_row + self.area.y,
            });
    }

    fn start_selection(&mut self, inside: bool, pos: Pos) -> Outcome {
        if !inside {
            return Outcome::Ignored;
        }
        self.menu = None;
        self.selection = Some(Selection {
            anchor: pos,
            cur: pos,
        });
        Outcome::Consumed
    }

    fn finish_selection(&mut self) -> Outcome {
        let Some(selection) = self.selection.take() else {
            return Outcome::Consumed;
        };
        if selection.anchor == selection.cur {
            return Outcome::Consumed;
        }
        match self.selection_text(selection) {
            Some(text) => self.copy_text(&text, "selection"),
            None => {
                self.toasts.push(ToastRequest {
                    text: "selection produced no text".to_string(),
                    tone: Tone::Warn,
                });
            }
        }
        Outcome::Consumed
    }

    fn click_menu(&mut self, column: u16, row: u16) -> bool {
        let Some(menu) = self.menu else {
            return false;
        };
        for index in 0..3 {
            if Self::menu_button_rect(menu, index).contains(Position::new(column, row)) {
                self.activate_menu(index);
                return true;
            }
        }
        self.menu = None;
        false
    }

    fn menu_button_rect(menu: MessageMenu, index: usize) -> Rect {
        Rect {
            x: menu.column + u16::try_from(index).unwrap_or(0) * 8,
            y: menu.row + 1,
            width: 8,
            height: 1,
        }
    }

    /// Apply a menu button click.
    fn activate_menu(&mut self, button: usize) {
        let Some(menu) = self.menu.take() else {
            return;
        };
        let (turn, source) = match self.items.get(menu.item) {
            Some(Item::User { turn, text, .. } | Item::Assistant { turn, text, .. }) => {
                (*turn, text.clone())
            }
            _ => return,
        };
        let text = self
            .docs
            .get(menu.item)
            .and_then(Option::as_ref)
            .map_or(source, rendered_text);
        match button {
            0 => self.message_actions.push(MessageAction::Fork { turn }),
            1 => self.copy_text(&text, "message text"),
            _ => self.message_actions.push(MessageAction::Rewind { turn }),
        }
    }

    fn copy_text(&mut self, text: &str, description: &str) {
        let request = match self.clipboard.write(text) {
            Ok(()) => ToastRequest {
                text: format!("{description} copied ({} characters)", text.chars().count()),
                tone: Tone::Neutral,
            },
            Err(error) => ToastRequest {
                text: format!("could not copy {description}: {error}"),
                tone: Tone::Warn,
            },
        };
        self.toasts.push(request);
    }

    fn drag_thumb(&mut self, bar: Scrollbar, local: u16) {
        self.first_visible = bar.offset_for_drag(local, self.max_offset());
        self.follow_tail = self.first_visible >= self.max_offset();
    }

    /// The turn of the oldest item on screen, the cursor for the page before it.
    pub(crate) fn oldest_turn(&self) -> Option<String> {
        self.items.iter().find_map(|item| match item {
            Item::User { turn, .. } | Item::Assistant { turn, .. } => {
                turn.map(|turn| format!("turn_{turn}"))
            }
            _ => None,
        })
    }

    /// Asks for the page before the oldest item, once.
    ///
    /// The reader is near the top, so the page is fetched now and is there
    /// when they arrive. The app takes the request and sends it.
    fn request_older_page(&mut self) {
        self.older.request(self.oldest_turn());
    }

    /// Takes the turn the reader scrolled back past, if any.
    pub(crate) fn take_requested_before(&mut self) -> Option<String> {
        self.older.take()
    }

    /// Flips the reading position and reports whether it landed on the top.
    ///
    /// The caller asks for an older page when it did: the whole history is not
    /// fetched up front, only as far back as the reader goes.
    pub(crate) fn scroll(&mut self, delta: isize) -> bool {
        let max = i64::from(self.max_offset());
        let next = i64::from(self.first_visible) + i64::try_from(delta).unwrap_or(0);
        self.first_visible = u16::try_from(next.clamp(0, max)).unwrap_or(u16::MAX);
        self.follow_tail = self.first_visible >= self.max_offset();
        // Near enough to the top that the next wheel notch would hit it: the
        // older page is asked for now, so it is there when the reader arrives.
        let near = self.first_visible <= self.view_height.max(1);
        if near {
            self.request_older_page();
        }
        near
    }

    /// Adds an older page above what is shown, keeping the reader where they were.
    ///
    /// The page comes oldest first, as the host sends it, so it is prepended in
    /// order. The view is shifted down by the height the page adds, so the line
    /// the reader was looking at stays where it is.
    pub(crate) fn prepend_history(&mut self, items: Vec<norte_code_wire::HistoryItem>) {
        // The request is done, whatever came back: an empty page means the
        // reader reached the start, and a short scroll there asks again only
        // when a new request is made.
        self.older.arrived();
        if items.is_empty() {
            return;
        }
        let mut older = Transcript::with_retention(self.retention);
        let mut pending_calls = VecDeque::<(Option<String>, Option<String>, String)>::new();
        for item in items {
            older.append_history_item(item, &mut pending_calls);
        }
        let added = older.items.len();
        older.items.append(&mut self.items);
        self.items = older.items;
        self.reset_render_cache();
        // The reader stays on the same line: everything above grew by the page.
        let theme = self.doc_theme.unwrap_or_default();
        self.compute_heights(self.heights_width.max(1), theme);
        let grew = self
            .heights
            .iter()
            .take(added)
            .fold(0u16, |total, height| total.saturating_add(*height));
        // Keep the reader on the same line, and still near the top if they
        // were: the page they asked for is now above them.
        self.first_visible = self
            .first_visible
            .saturating_add(grew)
            .min(self.max_offset());
        self.trim_items();
        self.dirty = true;
    }

    fn paint_items(
        &mut self,
        area: Rect,
        content: Rect,
        buf: &mut Buffer,
        cx: &mut Context,
        docs: &[Option<super::markdown::Markdown>],
        theme: &Theme,
    ) {
        let bottom = area.y + area.height;
        let skip = self.first_visible;
        let item_count = self.items.len();
        let streaming = self.streaming;
        let mut row: u16 = 0;
        for (index, item) in self.items.iter_mut().enumerate() {
            let height = self.heights[index];
            let top = row;
            row = row.saturating_add(height);
            if top == row || row <= skip || top >= skip.saturating_add(area.height) {
                continue;
            }
            let screen_y = area.y + top.saturating_sub(skip);
            let scrolled = skip.saturating_sub(top);
            let visible = (row - top).saturating_sub(scrolled).min(area.height);
            let paint = ItemPaint {
                clip: bottom,
                diff_mode: self.diff_mode,
                focused: self.focused_item == Some(index),
                streaming: (index + 1 == item_count).then_some(streaming).flatten(),
                thinking: self.thinking,
                clock: Some(self.clock),
                doc: docs.get(index).and_then(Option::as_ref),
                theme,
            };
            if scrolled == 0 {
                Self::paint_item(
                    item,
                    Rect {
                        y: screen_y,
                        height,
                        ..content
                    },
                    buf,
                    cx,
                    &paint,
                );
                continue;
            }
            let scratch_height = height.min(scrolled.saturating_add(area.height));
            let scratch_area = Rect {
                x: content.x,
                y: 0,
                width: content.width,
                height: scratch_height,
            };
            let mut scratch = Buffer::empty(scratch_area);
            scratch.set_style(scratch_area, Style::default().bg(theme.background));
            let mut scratch_paint = paint;
            scratch_paint.clip = scratch_height;
            Self::paint_item(
                item,
                Rect {
                    y: 0,
                    height,
                    ..scratch_area
                },
                &mut scratch,
                cx,
                &scratch_paint,
            );
            Self::blit_visible_rows(&scratch, buf, content, screen_y, scrolled, visible);
        }
    }
}

fn push_activity_entry(items: &mut Vec<Item>, entry: Item, grouped: bool) {
    if let Some(Item::Activity {
        entries,
        expanded,
        status,
        ..
    }) = items.last_mut()
    {
        entries.push(entry);
        *expanded = true;
        if let Some(last) = entries.last() {
            *status = entry_activity_status(last);
        }
    } else {
        let status = match &entry {
            Item::Tool {
                name,
                target,
                meta,
                state: ToolState::Running,
                ..
            } => ActivityStatus::Tool {
                name: name.clone(),
                context: target.clone(),
                meta: meta.clone(),
            },
            _ => ActivityStatus::Thinking,
        };
        items.push(Item::Activity {
            entries: vec![entry],
            grouped,
            expanded: true,
            status,
        });
    }
}

fn entry_activity_status(entry: &Item) -> ActivityStatus {
    match entry {
        Item::Tool {
            name,
            target,
            meta,
            state: ToolState::Running,
            ..
        } => ActivityStatus::Tool {
            name: name.clone(),
            context: target.clone(),
            meta: meta.clone(),
        },
        _ => ActivityStatus::Thinking,
    }
}

fn group_activity_items(items: Vec<Item>) -> Vec<Item> {
    let mut grouped = Vec::new();
    for item in items {
        if matches!(item, Item::Tool { .. } | Item::Reasoning { .. }) {
            push_activity_entry(&mut grouped, item, true);
        } else {
            complete_activity(&mut grouped);
            grouped.push(item);
        }
    }
    complete_activity(&mut grouped);
    grouped
}

fn flatten_activity_items(items: Vec<Item>) -> Vec<Item> {
    let mut flattened = Vec::new();
    for item in items {
        if let Item::Activity { entries, .. } = item {
            flattened.extend(entries);
        } else {
            flattened.push(item);
        }
    }
    flattened
}

fn complete_activity(items: &mut [Item]) {
    if let Some(Item::Activity {
        status, expanded, ..
    }) = items.last_mut()
        && !matches!(status, ActivityStatus::Tool { .. })
    {
        *status = ActivityStatus::Complete;
        *expanded = false;
    }
}

fn for_each_tool_mut(items: &mut [Item], action: &mut impl FnMut(&mut Item)) {
    for item in items {
        match item {
            Item::Activity { entries, .. } => for_each_tool_mut(entries, action),
            Item::Tool { .. } => action(item),
            _ => {}
        }
    }
}

fn set_activity_status(items: &mut [Item], status: ActivityStatus) {
    if let Some(Item::Activity {
        status: current,
        expanded,
        ..
    }) = items.last_mut()
    {
        *current = status;
        *expanded = true;
    }
}

fn toggle_tool_in_item(
    item: &mut Item,
    row: u16,
    width: usize,
    diff_mode: crate::diff::DiffMode,
) -> bool {
    match item {
        Item::Activity {
            entries,
            grouped,
            expanded,
            ..
        } => {
            if *grouped {
                if row == 0 {
                    *expanded = !*expanded;
                    return true;
                }
                if !*expanded {
                    return false;
                }
            }
            let mut offset = row.saturating_sub(u16::from(*grouped));
            for entry in entries {
                let height = Transcript::item_height(entry, width, diff_mode, None);
                if offset < height {
                    return toggle_tool_in_item(entry, offset, width, diff_mode);
                }
                offset = offset.saturating_sub(height);
            }
            false
        }
        Item::Tool { expanded, .. } if row == 0 => {
            *expanded = !*expanded;
            true
        }
        _ => false,
    }
}

fn toggle_reasoning_in_item(
    item: &mut Item,
    row: u16,
    width: usize,
    diff_mode: crate::diff::DiffMode,
) -> bool {
    match item {
        Item::Activity {
            entries,
            grouped,
            expanded,
            ..
        } => {
            if *grouped && (row == 0 || !*expanded) {
                return false;
            }
            let mut offset = row.saturating_sub(u16::from(*grouped));
            for entry in entries {
                let height = Transcript::item_height(entry, width, diff_mode, None);
                if offset < height {
                    return toggle_reasoning_in_item(entry, offset, width, diff_mode);
                }
                offset = offset.saturating_sub(height);
            }
            false
        }
        Item::Reasoning { expanded, .. } if row == 0 => {
            *expanded = !*expanded;
            true
        }
        _ => false,
    }
}

fn toggle_console_in_item(
    item: &mut Item,
    row: u16,
    width: usize,
    diff_mode: crate::diff::DiffMode,
) -> bool {
    match item {
        Item::Activity {
            entries,
            grouped,
            expanded,
            ..
        } => {
            if *grouped && (row == 0 || !*expanded) {
                return false;
            }
            let mut offset = row.saturating_sub(u16::from(*grouped));
            for entry in entries {
                let height = Transcript::item_height(entry, width, diff_mode, None);
                if offset < height {
                    return toggle_console_in_item(entry, offset, width, diff_mode);
                }
                offset = offset.saturating_sub(height);
            }
            false
        }
        Item::Tool {
            name,
            target,
            state,
            meta,
            diff,
            output,
            error,
            expanded,
            console: Some(console),
            ..
        } => {
            // The hit test reads the same layout the height and paint use, so
            // a click lands on the row it is drawn on.
            let body = tool_body(
                diff.as_ref(),
                output.as_deref(),
                error.as_deref(),
                *expanded,
            );
            let header = ToolHeader {
                name,
                target: target.as_deref(),
                state: *state,
                meta: meta.as_deref(),
                expanded: *expanded,
                useful: !body.is_empty(),
                backgroundable: *state == ToolState::Running,
                frame: 0,
            };
            let layout = ToolLayout::new(
                u16::try_from(width).unwrap_or(u16::MAX),
                &header,
                &body,
                expanded.then_some(console.command.as_str()),
                diff_mode,
            );
            let console_start = usize::from(layout.body_rows().saturating_add(2));
            match usize::from(row).cmp(&console_start) {
                std::cmp::Ordering::Equal => {
                    console.toggle_output_visible();
                    true
                }
                std::cmp::Ordering::Greater => {
                    console.toggle_expanded();
                    true
                }
                std::cmp::Ordering::Less => false,
            }
        }
        _ => false,
    }
}

fn rendered_text(document: &super::markdown::Markdown) -> String {
    let mut lines: Vec<String> = document
        .lines
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
                .trim_end()
                .to_owned()
        })
        .collect();
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines.join("\n")
}

impl View for Transcript {
    fn as_any(&mut self) -> &mut dyn Any {
        self
    }

    fn as_any_ref(&self) -> &dyn Any {
        self
    }

    fn children(&self) -> &[terminalui::Node] {
        &[]
    }

    fn children_mut(&mut self) -> &mut [terminalui::Node] {
        &mut []
    }

    fn tick(&mut self, delta: Duration, cx: &mut Context) {
        // The view is not ticked while its session is parked in the workspace,
        // so a frame delta alone would lose all the time spent elsewhere. The
        // wall clock since the last tick counts that time; `delta` stays the
        // floor, so a synthetic tick in a test still advances as it asked.
        let now = std::time::Instant::now();
        let elapsed = self
            .last_tick
            .map_or(delta, |last| now.saturating_duration_since(last).max(delta));
        self.last_tick = Some(now);
        self.clock = self.clock.saturating_add(elapsed);
        self.welcome.tick(elapsed);
        if let Some(thinking) = self.thinking {
            self.thinking = Some(thinking.saturating_add(elapsed));
        }
        if let Some(streaming) = self.streaming {
            self.streaming = Some(streaming.saturating_add(elapsed));
        }
        for_each_tool_mut(&mut self.items, &mut |item| {
            if let Item::Tool {
                console: Some(console),
                ..
            } = item
            {
                console.tick(elapsed, cx);
            }
        });
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, cx: &mut Context, theme: &Theme) {
        buf.set_style(area, Style::default().bg(theme.background));
        let _ = cx.is_focused();
        self.view_height = area.height;
        self.origin_y = area.y;
        self.area = area;
        let content = Rect {
            x: area.x.saturating_add(2),
            width: area.width.saturating_sub(3),
            ..area
        };
        self.compute_heights(content.width, *theme);
        let row_map = self.build_row_map();

        let docs = std::mem::take(&mut self.docs);
        self.paint_items(area, content, buf, cx, &docs, theme);
        self.docs = docs;
        self.welcome.paint(area, buf, theme);

        // The footer says what the turn is doing now, not just that it thinks:
        // a tool running or an answer streaming is the same row with another
        // word. The grouped activity draws its own status, so it is skipped
        // there, and a running tool is already visible as its own block.
        if !self.tool_preferences.grouped_activity
            && self.first_visible >= self.max_offset()
            && let Some(thinking) = self.thinking
        {
            paint_activity_footer(buf, content, self.turn, self.phase, thinking, theme);
        }

        if self.content_height > area.height {
            let scroll_style = ScrollbarStyle {
                track_color: Some(theme.background),
                ..ScrollbarStyle::default()
            };
            let scroll = Scroll {
                offset: usize::from(self.first_visible),
                viewport: usize::from(area.height),
                total: usize::from(self.content_height),
            };
            let (top, size) = scroll.thumb();
            self.scrollbar = Some(Scrollbar::new(
                area.x + area.width.saturating_sub(1),
                area.y,
                area.height,
                top,
                size,
            ));
            render_scrollbar(buf, area, &scroll_style, theme, &scroll);
        } else {
            self.scrollbar = None;
            self.dragging_thumb = false;
        }

        self.capture_painted(area, buf, &row_map);
        self.row_map = row_map;
        self.paint_selection(area, buf, theme);
        self.paint_menu(buf, theme);
    }

    fn handle_event(&mut self, event: &InputEvent, cx: &mut Context) -> Outcome {
        let focused = cx.is_focused();
        match event {
            InputEvent::Key(key) => {
                if key.kind != KeyEventKind::Press || !focused {
                    return Outcome::Ignored;
                }
                let half = isize::try_from((self.view_height / 2).max(1)).unwrap_or(1);
                match key.code {
                    KeyCode::Up => {
                        self.scroll(-1);
                        Outcome::Consumed
                    }
                    KeyCode::Down => {
                        self.scroll(1);
                        Outcome::Consumed
                    }
                    KeyCode::PageUp => {
                        self.scroll(-half);
                        Outcome::Consumed
                    }
                    KeyCode::PageDown => {
                        self.scroll(half);
                        Outcome::Consumed
                    }
                    KeyCode::Home => {
                        self.first_visible = 0;
                        Outcome::Consumed
                    }
                    KeyCode::End => {
                        self.first_visible = self.max_offset();
                        self.follow_tail = true;
                        Outcome::Consumed
                    }
                    _ => Outcome::Ignored,
                }
            }
            InputEvent::Mouse(mouse) => self.handle_mouse(*mouse),
            _ => Outcome::Ignored,
        }
    }

    fn focusable(&self) -> bool {
        true
    }
}

fn paint_user(
    buf: &mut Buffer,
    area: Rect,
    doc: Option<&super::markdown::Markdown>,
    clip: u16,
    theme: &Theme,
) {
    let text = Rect {
        x: area.x.saturating_add(1),
        width: area.width.saturating_sub(2),
        ..area
    };
    buf.set_style(text, Style::default().bg(theme.secondary));
    paint_doc(buf, text, doc, clip);
    for y in area.y..(area.y + area.height).min(clip) {
        buf.set_stringn(
            area.x,
            y,
            "▌",
            1,
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        );
    }
}

fn paint_assistant(
    buf: &mut Buffer,
    area: Rect,
    doc: Option<&super::markdown::Markdown>,
    clip: u16,
    streaming: Option<Duration>,
    theme: &Theme,
) {
    paint_doc(buf, area, doc, clip);
    let Some(elapsed) = streaming else {
        return;
    };
    let Some(line) = doc.and_then(|doc| doc.lines.iter().rev().find(|line| !line.spans.is_empty()))
    else {
        return;
    };
    let row = doc
        .and_then(|doc| doc.lines.iter().rposition(|line| !line.spans.is_empty()))
        .unwrap_or(0);
    let Some(y) = area.y.checked_add(u16::try_from(row).unwrap_or(u16::MAX)) else {
        return;
    };
    if y >= clip || y >= area.y.saturating_add(area.height) {
        return;
    }
    let width = line
        .spans
        .iter()
        .map(|span| UnicodeWidthStr::width(span.content.as_ref()))
        .sum::<usize>();
    if width >= usize::from(area.width) {
        return;
    }
    let x = area
        .x
        .saturating_add(u16::try_from(width).unwrap_or(u16::MAX));
    let color = if elapsed.as_millis() / 450 % 2 == 0 {
        theme.accent
    } else {
        theme.muted
    };
    buf.set_stringn(
        x,
        y,
        "▍",
        1,
        Style::default().fg(color).add_modifier(Modifier::BOLD),
    );
}

fn paint_doc(buf: &mut Buffer, area: Rect, doc: Option<&super::markdown::Markdown>, clip: u16) {
    let Some(doc) = doc else {
        return;
    };
    for (row, line) in doc.lines.iter().enumerate() {
        let y = area.y + u16::try_from(row).unwrap_or(u16::MAX);
        if y >= clip || y >= area.y.saturating_add(area.height) {
            break;
        }
        let mut column = 0u16;
        for span in &line.spans {
            if column >= area.width {
                break;
            }
            buf.set_stringn(
                area.x + column,
                y,
                span.content.as_ref(),
                usize::from(area.width.saturating_sub(column)),
                span.style,
            );
            column = column.saturating_add(u16::try_from(span.content.width()).unwrap_or(u16::MAX));
        }
    }
}

fn paint_activity_header(
    buf: &mut Buffer,
    area: Rect,
    status: &ActivityStatus,
    entries: &[Item],
    expanded: bool,
    paint: &ItemPaint<'_>,
) {
    if area.y >= paint.clip || area.width == 0 {
        return;
    }
    let (label, color, running) = match status {
        ActivityStatus::Thinking => ("thinking".to_owned(), paint.theme.accent, true),
        ActivityStatus::Tool {
            name,
            context,
            meta,
        } => {
            let mut label = context
                .as_ref()
                .map_or_else(|| name.clone(), |context| format!("{name} · {context}"));
            if let Some(meta) = meta {
                label.push_str(" · ");
                label.push_str(meta);
            }
            (label, paint.theme.accent, true)
        }
        ActivityStatus::Complete => {
            let count = count_tools(entries);
            let failed = has_tool_state(entries, ToolState::Failed);
            let label = match count {
                0 => "reasoning".to_owned(),
                1 => "1 tool call".to_owned(),
                _ => format!("{count} tool calls"),
            };
            if failed {
                (
                    format!("! {label} · failed"),
                    paint.theme.destructive,
                    false,
                )
            } else {
                (label, paint.theme.muted, false)
            }
        }
    };
    let marker = match (expanded, area.width) {
        (true, 1..=4) => "-",
        (false, 1..=4) => "+",
        (true, _) => "[-]",
        (false, _) => "[+]",
    };
    let marker_width = u16::try_from(marker.len()).unwrap_or_default();
    let marker_x = area.right() - marker_width;
    let mut column = area.x;
    if running && column < marker_x {
        let elapsed = paint.thinking.unwrap_or_default();
        let frame = SPINNER_FRAMES
            [usize::try_from(elapsed.as_millis() / 80).unwrap_or(0) % SPINNER_FRAMES.len()];
        buf.set_stringn(column, area.y, frame, 1, Style::default().fg(color));
        column = column.saturating_add(2);
    }
    let label_width = usize::from(marker_x.saturating_sub(column).saturating_sub(1));
    if label_width > 0 {
        let clipped = clip_cells(&label, label_width);
        buf.set_stringn(
            column,
            area.y,
            &clipped,
            label_width,
            Style::default().fg(color).add_modifier(Modifier::BOLD),
        );
    }
    buf.set_stringn(
        marker_x,
        area.y,
        marker,
        usize::from(marker_width),
        Style::default().fg(paint.theme.accent),
    );
}

fn count_tools(items: &[Item]) -> usize {
    items
        .iter()
        .map(|item| match item {
            Item::Tool { .. } => 1,
            Item::Activity { entries, .. } => count_tools(entries),
            _ => 0,
        })
        .sum()
}

fn has_tool_state(items: &[Item], expected: ToolState) -> bool {
    items.iter().any(|item| match item {
        Item::Tool { state, .. } => *state == expected,
        Item::Activity { entries, .. } => has_tool_state(entries, expected),
        _ => false,
    })
}

fn clip_cells(text: &str, width: usize) -> String {
    // A tool target can be a multi-line command. `set_stringn` drops control
    // characters, so a raw '\n' would join the lines with no separator
    // (`…norte-codepython3`); a space keeps the command readable.
    let text = text.replace(['\n', '\r', '\t'], " ");
    let text = text.as_str();
    if UnicodeWidthStr::width(text) <= width {
        return text.to_owned();
    }
    if width == 0 {
        return String::new();
    }
    let mut clipped = String::new();
    let target = width.saturating_sub(1);
    let mut cells = 0usize;
    for character in text.chars() {
        let character_width = unicode_width::UnicodeWidthChar::width(character).unwrap_or(0);
        if cells.saturating_add(character_width) > target {
            break;
        }
        clipped.push(character);
        cells += character_width;
    }
    clipped.push('…');
    clipped
}

fn paint_diff(
    buf: &mut Buffer,
    area: Rect,
    diff: &crate::diff::Diff,
    mode: crate::diff::DiffMode,
    path: &str,
    clip: u16,
    theme: &Theme,
) {
    if area.height < 3 || area.width < 4 || area.y >= clip {
        return;
    }
    paint_diff_frame(buf, area, diff, path, clip, theme);
    let inner_x = area.x + 2;
    let inner_w = area.width.saturating_sub(4);
    match mode {
        crate::diff::DiffMode::Split => {
            paint_diff_split(buf, area, diff, inner_x, inner_w, clip, theme);
        }
        // Unified, and any layout a later build adds, reads best as one column.
        _ => {
            paint_diff_unified(buf, area, diff, inner_x, inner_w, clip, theme);
        }
    }
}

fn paint_diff_frame(
    buf: &mut Buffer,
    area: Rect,
    diff: &crate::diff::Diff,
    path: &str,
    clip: u16,
    theme: &Theme,
) {
    let (removed, added) = diff.counts();
    let suffix = if diff.number_width() == 0 {
        " · fragment"
    } else {
        ""
    };
    let title = format!(" −{removed} +{added}{suffix}  {path} ");
    let top = format!("╭─{title}");
    let head_len = u16::try_from(top.width())
        .unwrap_or(u16::MAX)
        .saturating_add(1);
    let top = format!(
        "{top}{}",
        "─".repeat(usize::from(area.width.saturating_sub(head_len)))
    );
    let border = Style::default().fg(theme.border);
    buf.set_stringn(area.x, area.y, top, usize::from(area.width - 1), border);
    buf.set_stringn(area.right() - 1, area.y, "╮", 1, border);
    for row in 1..area.height - 1 {
        let y = area.y + row;
        if y < clip {
            buf.set_stringn(area.x, y, "│", 1, Style::default().fg(theme.border));
            buf.set_stringn(
                area.right() - 1,
                y,
                "│",
                1,
                Style::default().fg(theme.border),
            );
        }
    }
    if area.y + area.height - 1 < clip {
        let bottom = format!(
            "╰{}╯",
            "─".repeat(usize::from(area.width.saturating_sub(2)))
        );
        buf.set_stringn(
            area.x,
            area.y + area.height - 1,
            &bottom,
            usize::from(area.width),
            Style::default().fg(theme.border),
        );
    }
}

fn paint_diff_unified(
    buf: &mut Buffer,
    area: Rect,
    diff: &crate::diff::Diff,
    x: u16,
    width: u16,
    clip: u16,
    theme: &Theme,
) {
    let digits = diff.number_width();
    for (offset, line) in diff.lines.iter().enumerate() {
        let y = area.y + 1 + u16::try_from(offset).unwrap_or(u16::MAX);
        if y >= area.bottom() - 1 || y >= clip {
            return;
        }
        let numbers = if line.old_number.is_some() || line.new_number.is_some() {
            format!(
                "{} {}",
                line_number(line.old_number, digits),
                line_number(line.new_number, digits)
            )
        } else if line.kind == LineKind::Context {
            String::new()
        } else {
            format!("{:width$}", "", width = digits * 2 + 1)
        };
        paint_diff_line(buf, Rect::new(x, y, width, 1), line, &numbers, theme);
    }
}

fn paint_diff_split(
    buf: &mut Buffer,
    area: Rect,
    diff: &crate::diff::Diff,
    x: u16,
    width: u16,
    clip: u16,
    theme: &Theme,
) {
    let mut y = area.y + 1;
    let mut index = 0usize;
    let half = width.saturating_sub(1) / 2;
    let right_width = width.saturating_sub(half + 1);
    let digits = diff.number_width();
    while index < diff.lines.len() && y < area.bottom() - 1 && y < clip {
        let line = &diff.lines[index];
        if line.kind == LineKind::Context {
            if line.old_number.is_none() && line.new_number.is_none() {
                paint_diff_line(buf, Rect::new(x, y, width, 1), line, "", theme);
            } else {
                paint_diff_pair(
                    buf,
                    Rect::new(x, y, half, 1),
                    right_width,
                    Some(line),
                    Some(line),
                    digits,
                    theme,
                );
            }
            y += 1;
            index += 1;
            continue;
        }
        let start = index;
        while index < diff.lines.len() && diff.lines[index].kind != LineKind::Context {
            index += 1;
        }
        let run = &diff.lines[start..index];
        let mut removed = run
            .iter()
            .filter(|line| line.kind == LineKind::Removed)
            .peekable();
        let mut added = run
            .iter()
            .filter(|line| line.kind == LineKind::Added)
            .peekable();
        while (removed.peek().is_some() || added.peek().is_some())
            && y < area.bottom() - 1
            && y < clip
        {
            paint_diff_pair(
                buf,
                Rect::new(x, y, half, 1),
                right_width,
                removed.next(),
                added.next(),
                digits,
                theme,
            );
            y += 1;
        }
    }
}

fn paint_diff_pair(
    buf: &mut Buffer,
    left: Rect,
    right_width: u16,
    old: Option<&crate::diff::Line>,
    new: Option<&crate::diff::Line>,
    digits: usize,
    theme: &Theme,
) {
    if let Some(line) = old {
        paint_diff_line(
            buf,
            left,
            line,
            &line_number(line.old_number, digits),
            theme,
        );
    }
    buf.set_stringn(
        left.right(),
        left.y,
        "│",
        1,
        Style::default().fg(theme.border),
    );
    if let Some(line) = new {
        let right = Rect::new(left.right() + 1, left.y, right_width, 1);
        paint_diff_line(
            buf,
            right,
            line,
            &line_number(line.new_number, digits),
            theme,
        );
    }
}

fn line_number(number: Option<usize>, digits: usize) -> String {
    number.map_or_else(|| format!("{:digits$}", ""), |n| format!("{n:>digits$}"))
}

fn sign_and_color(kind: LineKind, theme: &Theme) -> (&'static str, ratatui::style::Color) {
    match kind {
        LineKind::Removed => ("−", theme.destructive),
        LineKind::Added => ("+", theme.success),
        _ => (" ", theme.muted),
    }
}

fn paint_diff_line(
    buf: &mut Buffer,
    area: Rect,
    line: &crate::diff::Line,
    numbers: &str,
    theme: &Theme,
) {
    let (sign, color) = sign_and_color(line.kind, theme);
    let gutter = u16::try_from(numbers.len()).unwrap_or(u16::MAX);
    let gutter = if gutter + 3 < area.width { gutter } else { 0 };
    let style = Style::default().fg(color).bg(theme.secondary);
    if gutter > 0 {
        buf.set_stringn(
            area.x,
            area.y,
            numbers,
            usize::from(gutter),
            Style::default().fg(theme.muted).bg(theme.secondary),
        );
    }
    let sign_offset = if gutter == 0 { 0 } else { gutter + 1 };
    if sign_offset < area.width {
        buf.set_stringn(area.x + sign_offset, area.y, sign, 1, style);
    }
    let text_offset = sign_offset + 2;
    if text_offset < area.width {
        let mut text = String::new();
        let mut columns = 0;
        for ch in line.text.chars() {
            if ch == '\t' {
                let spaces = 4 - columns % 4;
                text.extend(std::iter::repeat_n(' ', spaces));
                columns += spaces;
            } else {
                let ch = if ch.is_control() { '�' } else { ch };
                text.push(ch);
                columns += unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
            }
            if columns > usize::from(area.width - text_offset) {
                break;
            }
        }
        buf.set_stringn(
            area.x + text_offset,
            area.y,
            text,
            usize::from(area.width - text_offset),
            style,
        );
    }
}

fn paint_reasoning(
    buf: &mut Buffer,
    area: Rect,
    text: &str,
    expanded: bool,
    doc: Option<&super::markdown::Markdown>,
    clip: u16,
    theme: &Theme,
) {
    if !expanded {
        if area.y >= clip {
            return;
        }
        let line_count = doc.map_or_else(
            || wrap(text, usize::from(area.width)).len(),
            |doc| doc.lines.len(),
        );
        let label = format!("▸ ◌ thought · {line_count} lines · ");
        let label_width = u16::try_from(label.width()).unwrap_or(u16::MAX);
        buf.set_stringn(
            area.x + 2,
            area.y,
            &label,
            usize::from(area.width.saturating_sub(2)),
            Style::default()
                .fg(theme.muted)
                .add_modifier(Modifier::ITALIC),
        );
        let preview = Rect::new(
            area.x + 2 + label_width,
            area.y,
            area.width.saturating_sub(label_width + 2),
            1,
        );
        if doc.is_some() {
            paint_doc(buf, preview, doc, clip);
        } else {
            let preview_text: String = text
                .split_whitespace()
                .take(8)
                .collect::<Vec<_>>()
                .join(" ");
            buf.set_stringn(
                preview.x,
                preview.y,
                &preview_text,
                usize::from(preview.width),
                Style::default()
                    .fg(theme.muted)
                    .add_modifier(Modifier::ITALIC),
            );
        }
        return;
    }
    let header = "▾ ◌ thought";
    buf.set_stringn(
        area.x + 2,
        area.y,
        header,
        header.chars().count(),
        Style::default()
            .fg(theme.muted)
            .add_modifier(Modifier::ITALIC),
    );
    let body = Rect::new(
        area.x + 2,
        area.y + 1,
        area.width.saturating_sub(2),
        area.height.saturating_sub(1),
    );
    paint_doc(buf, body, doc, clip);
}

/// The row under the stream: what the turn is doing, and for how long.
fn paint_activity_footer(
    buf: &mut Buffer,
    area: Rect,
    turn: Option<crate::ui_model::TurnState>,
    phase: Option<norte_code_wire::TurnPhaseName>,
    elapsed: Duration,
    theme: &Theme,
) {
    let y = area.y + area.height.saturating_sub(1);
    let secs = elapsed.as_secs();
    // The provider's phase is finer than the turn's own word: it is what the
    // footer shows while a turn is active. A row started without either (a
    // test, or a push before the first event) is still the thinking row.
    let word = match phase {
        Some(phase) => phase.label(),
        None => match turn {
            Some(state) if state.is_active() => state.label(),
            _ => "thinking",
        },
    };
    let label = format!("{word} {secs}s");
    let frame = SPINNER_FRAMES
        [usize::try_from(elapsed.as_millis() / 80).unwrap_or(0) % SPINNER_FRAMES.len()];
    buf.set_stringn(area.x, y, frame, 1, Style::default().fg(theme.accent));
    let sweep_span = u128::try_from(label.chars().count()).unwrap_or(0) + 12;
    let sweep = i64::try_from((elapsed.as_millis() / 90) % sweep_span).unwrap_or(0) - 6;
    for (index, ch) in label.chars().enumerate() {
        let distance = (i64::try_from(index).unwrap_or(0) - sweep).abs();
        let style = if distance <= 3 {
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.muted)
        };
        buf.set_stringn(
            area.x + 2 + u16::try_from(index).unwrap_or(u16::MAX),
            y,
            ch.to_string(),
            1,
            style,
        );
    }
}

#[cfg(test)]
#[path = "../../tests/unit/ui/transcript.rs"]
mod tests;
