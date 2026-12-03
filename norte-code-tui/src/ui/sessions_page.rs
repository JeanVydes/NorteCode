//! The sessions page: every known session, attachable, renamable, removable.
//!
//! Enter on a session attaches to it; `r` renames it in place; `d` deletes
//! it after a confirmation. Both actions go out as pending requests the
//! host drains; the host re-lists the sessions afterwards. The attached
//! session is marked and cannot be deleted from here.

use std::any::Any;
use std::collections::HashSet;
use std::sync::Arc;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use serde::Serialize;
use terminalui::components::button::{Button, ButtonVariant};
use terminalui::components::dialog::Dialog;
use terminalui::components::form::FormField;
use terminalui::components::input::Input;
use terminalui::components::pagination::Pagination;
use terminalui::{Context, InputEvent, Node, Outcome, Stack, Theme, View, node};

use super::copy::{CANCEL, CONFIRM, NO_SESSIONS, TITLE_REQUIRED, delete_question};
use super::detail_panel::{DetailPanel, Field};
use super::node_lookup::find_node_mut;

/// Rows shown per page; keeps the pager meaningful on tall terminals.
const PAGE_ROWS: usize = 10;
const DETAIL_INDEX: usize = 0;
const NEW_INDEX: usize = 1;
const RENAME_DIALOG_INDEX: usize = 2;
const DELETE_DIALOG_INDEX: usize = 3;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum SessionOrder {
    #[default]
    Updated,
    Created,
    Turns,
}

impl SessionOrder {
    fn next(self) -> Self {
        match self {
            Self::Updated => Self::Created,
            Self::Created => Self::Turns,
            Self::Turns => Self::Updated,
        }
    }

    const fn label(self) -> &'static str {
        match self {
            Self::Updated => "last updated",
            Self::Created => "created",
            Self::Turns => "turns",
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct SessionRow {
    index: usize,
    depth: usize,
    has_children: bool,
    expanded: bool,
}

/// The interaction mode of the page.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
enum Mode {
    /// Browsing the list.
    #[default]
    Listing,
    /// Renaming a session in the composed dialog.
    Rename {
        /// The session to rename.
        session: norte_code_wire::SessionKey,
    },
    /// Confirming the removal in the composed dialog.
    ConfirmDelete {
        /// The session to delete.
        session: norte_code_wire::SessionKey,
    },
}

/// What the page is doing, as far as the host is concerned.
#[derive(Debug, Serialize)]
pub(crate) enum SessionsAction {
    /// Create a fresh session.
    Create,
    /// Attach to this session.
    Attach {
        /// The session to attach to.
        session: Box<norte_code_wire::SessionSummary>,
    },
    /// Rename this session.
    Rename {
        /// The session to rename.
        session: norte_code_wire::SessionKey,
        /// The new title.
        title: String,
    },
    /// Delete this session.
    Delete {
        /// The session to delete.
        session: norte_code_wire::SessionKey,
    },
}

/// The sessions page.
#[derive(Serialize)]
pub(crate) struct SessionsPage {
    /// Every known session, newest first.
    #[serde(skip)]
    sessions: Vec<norte_code_wire::SessionSummary>,
    /// The attached session, when one is.
    #[serde(skip)]
    active: Option<String>,
    /// Fleet telemetry rolled up by session, for the rows and detail panel.
    #[serde(skip)]
    usage: crate::session_stats::SharedUsage,
    /// Expanded parent sessions, kept only for this TUI instance.
    #[serde(skip)]
    expanded: HashSet<String>,
    /// Sort order applied to parents and their children.
    #[serde(skip)]
    order: SessionOrder,
    /// The selected row.
    selected: usize,
    #[serde(skip)]
    painted_selection: Option<usize>,
    #[serde(skip)]
    detail_transition: Option<terminalui::Animation>,
    /// The first visible row.
    offset: usize,
    /// What the page is doing over the list.
    #[serde(default)]
    mode: Mode,
    /// The last drawn area.
    #[serde(skip)]
    area: Rect,
    #[serde(skip)]
    list_area: Rect,
    /// Requests waiting for the host.
    #[serde(skip)]
    pending: Vec<SessionsAction>,
    /// Whether Enter was pressed in the rename field.
    #[serde(skip)]
    submit_requested: bool,
    /// The footer pager is mouse-only. Keyboard navigation belongs to the list.
    #[serde(skip)]
    pager: Pagination,
    /// Detail panel, buttons and dialogs.
    children: Vec<Node>,
}

impl SessionsPage {
    pub(crate) fn animating(&self) -> bool {
        self.detail_transition.is_some()
    }
    /// Creates an empty sessions page.
    pub(crate) fn new() -> Self {
        Self {
            sessions: Vec::new(),
            active: None,
            usage: crate::session_stats::SharedUsage::default(),
            expanded: HashSet::new(),
            order: SessionOrder::default(),
            selected: 0,
            painted_selection: None,
            detail_transition: None,
            offset: 0,
            mode: Mode::Listing,
            area: Rect::new(0, 0, 0, 0),
            list_area: Rect::new(0, 0, 0, 0),
            pending: Vec::new(),
            submit_requested: false,
            pager: Pagination::new(1),
            children: vec![
                node("session_detail", DetailPanel::new()),
                node("new_session", Button::new(ButtonVariant::Outline, "+ new")),
                node("rename_dialog", Dialog::new(Vec::new())),
                node("delete_dialog", Dialog::new(Vec::new())),
            ],
        }
    }

    fn dialog_actions(cancel_id: &str, confirm_id: &str, destructive: bool) -> Node {
        let confirm = if destructive {
            ButtonVariant::Destructive
        } else {
            ButtonVariant::Primary
        };
        node(
            "actions",
            Stack::horizontal().gap(2).children(vec![
                node(cancel_id, Button::new(ButtonVariant::Secondary, CANCEL)),
                node(confirm_id, Button::new(confirm, CONFIRM)),
            ]),
        )
    }

    fn rename_dialog(title: &str) -> Dialog {
        let mut field = FormField::text("title", "title").required_with_message(TITLE_REQUIRED);
        for child in field.children_mut() {
            if let Some(input) = child.view.as_any().downcast_mut::<Input>() {
                input.set_value(title);
                input.state.anchor = Some(0);
            }
        }
        Dialog::new(vec![
            node("title_field", field),
            Self::dialog_actions("rename_cancel", "rename_confirm", false),
        ])
        .without_overlay()
        .with_title(super::copy::RENAME_TITLE)
    }

    fn delete_dialog(title: &str) -> Dialog {
        Dialog::new(vec![Self::dialog_actions(
            "delete_cancel",
            "delete_confirm",
            true,
        )])
        .without_overlay()
        .with_title(super::copy::DELETE_TITLE)
        .with_message(delete_question(title))
    }

    /// Replace the session list; selection is preserved when possible.
    pub(crate) fn set_data(
        &mut self,
        sessions: Vec<norte_code_wire::SessionSummary>,
        active: Option<String>,
        usage: crate::session_stats::SharedUsage,
    ) {
        let selected_id = self
            .selected_session()
            .map(|session| session.session_id.clone());
        let unchanged =
            self.sessions == sessions && self.active == active && Arc::ptr_eq(&self.usage, &usage);
        if unchanged {
            return;
        }
        self.sessions = sessions;
        self.active = active;
        self.usage = usage;
        self.expanded.retain(|id| {
            self.sessions
                .iter()
                .any(|session| session.session_id == *id)
        });
        let rows = self.visible_rows();
        self.selected = selected_id
            .and_then(|id| {
                rows.iter()
                    .position(|row| self.sessions[row.index].session_id == id)
            })
            .unwrap_or_else(|| self.selected.min(rows.len().saturating_sub(1)));
        self.clamp_view();
    }

    /// Take any pending requests the host should action.
    pub(crate) fn take_pending(&mut self) -> Vec<SessionsAction> {
        self.drain_modal();
        std::mem::take(&mut self.pending)
    }

    fn selected_session(&self) -> Option<&norte_code_wire::SessionSummary> {
        let index = self.visible_rows().get(self.selected)?.index;
        self.sessions.get(index)
    }

    fn turn_count(&self, index: usize) -> u64 {
        let session = &self.sessions[index];
        session.turn_count.unwrap_or_else(|| {
            self.usage
                .get(&session.session_id)
                .map_or(0, |usage| usage.turns.len() as u64)
        })
    }

    fn order_value(&self, index: usize) -> i64 {
        let session = &self.sessions[index];
        match self.order {
            SessionOrder::Updated => session
                .last_activity_at
                .or(session.updated_at)
                .or(session.created_at)
                .unwrap_or(i64::MIN),
            SessionOrder::Created => session.created_at.unwrap_or(i64::MIN),
            SessionOrder::Turns => i64::try_from(self.turn_count(index)).unwrap_or(i64::MAX),
        }
    }

    fn sorted_indices(&self, mut indices: Vec<usize>) -> Vec<usize> {
        indices.sort_by(|left, right| {
            self.order_value(*right)
                .cmp(&self.order_value(*left))
                .then_with(|| {
                    self.sessions[*left]
                        .session_id
                        .cmp(&self.sessions[*right].session_id)
                })
        });
        indices
    }

    fn has_children(&self, index: usize) -> bool {
        let id = &self.sessions[index].session_id;
        self.sessions
            .iter()
            .any(|session| session.parent_session_id.as_deref() == Some(id.as_str()))
    }

    fn visible_rows(&self) -> Vec<SessionRow> {
        let mut rows = Vec::with_capacity(self.sessions.len());
        let mut visited = HashSet::with_capacity(self.sessions.len());
        let roots = self.sorted_indices(
            self.sessions
                .iter()
                .enumerate()
                .filter_map(|(index, session)| {
                    let has_parent = session.parent_session_id.as_ref().is_some_and(|parent| {
                        self.sessions
                            .iter()
                            .any(|candidate| candidate.session_id == *parent)
                    });
                    (!has_parent).then_some(index)
                })
                .collect(),
        );
        for root in roots {
            self.append_visible(root, 0, &mut visited, &mut rows);
        }
        // A malformed cycle has no natural root. Surface one entry from each
        // cycle so it remains reachable, while keeping ordinary children folded.
        for index in self.sorted_indices((0..self.sessions.len()).collect()) {
            if visited.contains(&index) {
                continue;
            }
            let mut path = HashSet::new();
            let mut current = index;
            loop {
                if !path.insert(current) {
                    self.append_visible(current, 0, &mut visited, &mut rows);
                    break;
                }
                let Some(parent_id) = self.sessions[current].parent_session_id.as_deref() else {
                    break;
                };
                let Some(parent) = self
                    .sessions
                    .iter()
                    .position(|session| session.session_id == parent_id)
                else {
                    break;
                };
                current = parent;
            }
        }
        rows
    }

    fn append_visible(
        &self,
        index: usize,
        depth: usize,
        visited: &mut HashSet<usize>,
        rows: &mut Vec<SessionRow>,
    ) {
        if !visited.insert(index) {
            return;
        }
        let session = &self.sessions[index];
        let expanded = self.expanded.contains(&session.session_id);
        let has_children = self.has_children(index);
        rows.push(SessionRow {
            index,
            depth,
            has_children,
            expanded,
        });
        if !expanded {
            return;
        }
        let children = self.sorted_indices(
            self.sessions
                .iter()
                .enumerate()
                .filter_map(|(child, candidate)| {
                    (candidate.parent_session_id.as_deref() == Some(session.session_id.as_str()))
                        .then_some(child)
                })
                .collect(),
        );
        for child in children {
            self.append_visible(child, depth + 1, visited, rows);
        }
    }

    fn expand_selected(&mut self) {
        let rows = self.visible_rows();
        let Some(row) = rows.get(self.selected).copied() else {
            return;
        };
        let id = self.sessions[row.index].session_id.clone();
        if row.has_children && !row.expanded {
            self.expanded.insert(id);
        } else if row.expanded
            && rows
                .get(self.selected + 1)
                .is_some_and(|child| child.depth > row.depth)
        {
            self.selected += 1;
        }
    }

    fn collapse_selected(&mut self) {
        let rows = self.visible_rows();
        let Some(row) = rows.get(self.selected).copied() else {
            return;
        };
        if row.expanded {
            self.expanded.remove(&self.sessions[row.index].session_id);
        } else if row.depth > 0
            && let Some(parent) = rows[..self.selected]
                .iter()
                .rposition(|candidate| candidate.depth + 1 == row.depth)
        {
            self.selected = parent;
        }
    }

    fn body_rows(&self) -> usize {
        (usize::from(self.area.height.saturating_sub(3)) / 2).min(PAGE_ROWS)
    }

    fn clamp_view(&mut self) {
        let body = self.body_rows();
        // Before the first render the area is zero; do not let that seed a
        // bogus offset that later flips to a random page.
        if body == 0 {
            return;
        }
        let len = self.visible_rows().len();
        if len <= body {
            self.offset = 0;
        } else if self.selected < self.offset || self.selected >= self.offset + body {
            // Jump whole pages so the pager number and the visible rows agree.
            self.offset = (self.selected / body) * body;
        }
        let body = body.max(1);
        let page = self.offset / body;
        self.pager.go_to(page);
    }

    /// Keep the pager's page count and the list's offset in agreement.
    fn sync_pager(&mut self) {
        let body = self.body_rows().max(1);
        let len = self.visible_rows().len();
        let total = len.div_ceil(body).max(1);
        let pager = &mut self.pager;
        if pager.total_pages != total {
            pager.set_total_pages(total);
        }
        let expected = (self.offset / body).min(total - 1);
        if pager.page() != expected {
            // The pager itself was clicked or keyed; follow its page.
            self.offset = (pager.page() * body).min(len.saturating_sub(1));
            self.selected = self.offset;
            self.clamp_view();
        }
    }

    /// Fill the detail panel from the selected session.
    fn sync_detail(&mut self) {
        let fields = self.selected_session().map_or_else(
            || vec![Field::new("no session", "select a row")],
            |session| {
                let usage = self
                    .usage
                    .get(&session.session_id)
                    .cloned()
                    .unwrap_or_default();
                super::session_detail::fields(session, &usage)
            },
        );
        let title = if self.visible_rows().is_empty() {
            "session".to_owned()
        } else {
            format!("session · {}", self.selected + 1)
        };
        if let Some(panel) = self
            .children
            .get_mut(DETAIL_INDEX)
            .and_then(|node| node.view.as_any().downcast_mut::<DetailPanel>())
        {
            panel.set(title, fields);
        }
    }

    fn attach(&mut self) {
        if let Some(session) = self.selected_session() {
            self.pending.push(SessionsAction::Attach {
                session: Box::new(session.clone()),
            });
        }
    }

    fn open_rename(&mut self, session: &norte_code_wire::SessionSummary) {
        let title = session
            .title
            .clone()
            .unwrap_or_else(|| session.session_id.clone());
        if let Some(dialog) = self
            .children
            .get_mut(RENAME_DIALOG_INDEX)
            .and_then(|node| node.view.as_any().downcast_mut::<Dialog>())
        {
            *dialog = Self::rename_dialog(&title);
            dialog.open();
        }
        self.mode = Mode::Rename {
            session: norte_code_wire::SessionKey::new(session.session_id.clone()),
        };
        self.submit_requested = false;
    }

    fn open_delete(&mut self, session: &norte_code_wire::SessionSummary) {
        let title = session
            .title
            .clone()
            .unwrap_or_else(|| session.session_id.clone());
        if let Some(dialog) = self
            .children
            .get_mut(DELETE_DIALOG_INDEX)
            .and_then(|node| node.view.as_any().downcast_mut::<Dialog>())
        {
            *dialog = Self::delete_dialog(&title);
            dialog.open();
        }
        self.mode = Mode::ConfirmDelete {
            session: norte_code_wire::SessionKey::new(session.session_id.clone()),
        };
        self.submit_requested = false;
    }

    /// The view the host should focus while a dialog is open.
    pub(crate) fn focus_id(&self) -> Option<&'static str> {
        match self.mode {
            Mode::Listing => None,
            Mode::Rename { .. } => Some("title:input"),
            Mode::ConfirmDelete { .. } => Some("delete_confirm"),
        }
    }

    fn dialog_child<F, R>(
        &mut self,
        index: usize,
        child_id: &str,
        action: impl FnOnce(&mut F) -> R,
    ) -> Option<R>
    where
        F: 'static,
    {
        self.children
            .get_mut(index)
            .and_then(|node| node.view.as_any().downcast_mut::<Dialog>())
            .and_then(|dialog| find_node_mut(dialog.children_mut(), child_id))
            .and_then(|node| node.view.as_any().downcast_mut::<F>())
            .map(action)
    }

    fn dialog_open(&self, index: usize) -> bool {
        self.children
            .get(index)
            .and_then(|node| node.view.as_any_ref().downcast_ref::<Dialog>())
            .is_some_and(Dialog::is_open)
    }

    /// Close finished dialogs and turn their component outcomes into actions.
    fn drain_modal(&mut self) {
        let mode = self.mode.clone();
        let (submitted, renamed, deleted) = match &mode {
            Mode::Listing => return,
            Mode::Rename { session } => {
                let submitted = self.submit_requested
                    || self
                        .dialog_child::<Button, _>(
                            RENAME_DIALOG_INDEX,
                            "rename_confirm",
                            Button::take_pressed,
                        )
                        .unwrap_or(false);
                let cancelled = self
                    .dialog_child::<Button, _>(RENAME_DIALOG_INDEX, "rename_cancel", |button| {
                        button.take_pressed()
                    })
                    .unwrap_or(false);
                if submitted || cancelled || !self.dialog_open(RENAME_DIALOG_INDEX) {
                    let title = self
                        .dialog_child::<FormField, _>(RENAME_DIALOG_INDEX, "title_field", |field| {
                            field.value().trim().to_owned()
                        })
                        .unwrap_or_default();
                    (submitted, Some((session.clone(), title)), None)
                } else {
                    return;
                }
            }
            Mode::ConfirmDelete { session } => {
                let confirmed = self.submit_requested
                    || self
                        .dialog_child::<Button, _>(
                            DELETE_DIALOG_INDEX,
                            "delete_confirm",
                            Button::take_pressed,
                        )
                        .unwrap_or(false);
                let cancelled = self
                    .dialog_child::<Button, _>(DELETE_DIALOG_INDEX, "delete_cancel", |button| {
                        button.take_pressed()
                    })
                    .unwrap_or(false);
                let was_open = self.dialog_open(DELETE_DIALOG_INDEX);
                if confirmed || cancelled || !was_open {
                    let delete = confirmed || !was_open;
                    (false, None, delete.then(|| session.clone()))
                } else {
                    return;
                }
            }
        };
        let index = match self.mode {
            Mode::Rename { .. } => RENAME_DIALOG_INDEX,
            Mode::ConfirmDelete { .. } => DELETE_DIALOG_INDEX,
            Mode::Listing => return,
        };
        if let Some(dialog) = self
            .children
            .get_mut(index)
            .and_then(|node| node.view.as_any().downcast_mut::<Dialog>())
        {
            dialog.close();
        }
        self.mode = Mode::Listing;
        self.submit_requested = false;
        if submitted
            && let Some((session, title)) = renamed
            && !title.is_empty()
        {
            self.pending.push(SessionsAction::Rename { session, title });
        }
        if let Some(session) = deleted {
            self.pending.push(SessionsAction::Delete { session });
        }
    }

    fn handle_listing_key(&mut self, key: &crossterm::event::KeyEvent) {
        use crossterm::event::KeyCode;
        if !matches!(
            key.modifiers,
            crossterm::event::KeyModifiers::NONE | crossterm::event::KeyModifiers::SHIFT
        ) {
            return;
        }
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => self.selected = self.selected.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => {
                self.selected =
                    (self.selected + 1).min(self.visible_rows().len().saturating_sub(1));
            }
            KeyCode::PageUp => {
                self.selected = self.selected.saturating_sub(self.body_rows().max(1));
            }
            KeyCode::PageDown => {
                self.selected = (self.selected + self.body_rows().max(1))
                    .min(self.visible_rows().len().saturating_sub(1));
            }
            KeyCode::Home => self.selected = 0,
            KeyCode::End => self.selected = self.visible_rows().len().saturating_sub(1),
            KeyCode::Right => self.expand_selected(),
            KeyCode::Left => self.collapse_selected(),
            KeyCode::Char('o') => {
                self.order = self.order.next();
                self.selected = 0;
                self.offset = 0;
            }
            KeyCode::Char('n') => self.pending.push(SessionsAction::Create),
            KeyCode::Enter => self.attach(),
            KeyCode::Char('r') => {
                if let Some(session) = self.selected_session().cloned() {
                    self.open_rename(&session);
                }
            }
            KeyCode::Char('d') => {
                if let Some(session) = self.selected_session().cloned() {
                    if self.active.as_deref() == Some(session.session_id.as_str()) {
                        return;
                    }
                    self.open_delete(&session);
                }
            }
            _ => return,
        }
        self.clamp_view();
    }

    fn handle_mouse(&mut self, mouse: crossterm::event::MouseEvent, cx: &Context) -> Outcome {
        use crossterm::event::{MouseButton, MouseEventKind};
        match mouse.kind {
            MouseEventKind::ScrollUp => {
                self.selected = self.selected.saturating_sub(3);
                self.clamp_view();
                Outcome::Consumed
            }
            MouseEventKind::ScrollDown => {
                self.selected =
                    (self.selected + 3).min(self.visible_rows().len().saturating_sub(1));
                self.clamp_view();
                Outcome::Consumed
            }
            MouseEventKind::Down(MouseButton::Left) => {
                if self.mode != Mode::Listing {
                    return Outcome::Ignored;
                }
                let mut pager_context = *cx;
                if self
                    .pager
                    .handle_event(&InputEvent::Mouse(mouse), &mut pager_context)
                    == Outcome::Consumed
                {
                    self.sync_pager();
                    return Outcome::Consumed;
                }
                if mouse.column < self.list_area.x || mouse.column >= self.list_area.right() {
                    return Outcome::Ignored;
                }
                let y = mouse.row;
                // Leave the hint and pager rows to the components that own them.
                if y > self.area.y
                    && y <= self.area.y + u16::try_from(self.body_rows() * 2).unwrap_or(0)
                {
                    let index = self.offset + usize::from(y - self.area.y - 1) / 2;
                    if let Some(row) = self.visible_rows().get(index).copied() {
                        self.selected = index;
                        if row.has_children
                            && (y - self.area.y) % 2 == 1
                            && mouse.column == self.marker_column(row)
                        {
                            let id = self.sessions[row.index].session_id.clone();
                            if !self.expanded.remove(&id) {
                                self.expanded.insert(id);
                            }
                        } else {
                            self.attach();
                        }
                        self.clamp_view();
                        return Outcome::Consumed;
                    }
                }
                Outcome::Ignored
            }
            _ => Outcome::Ignored,
        }
    }
}

impl View for SessionsPage {
    fn as_any(&mut self) -> &mut dyn Any {
        self
    }

    fn as_any_ref(&self) -> &dyn Any {
        self
    }

    fn kind(&self) -> &'static str {
        "sessions_page"
    }

    fn tick(&mut self, delta: std::time::Duration, _cx: &mut Context) {
        if let Some(animation) = &mut self.detail_transition {
            animation.tick(delta);
        }
    }

    fn children(&self) -> &[Node] {
        &self.children
    }

    fn children_mut(&mut self) -> &mut [Node] {
        &mut self.children
    }

    fn measure(&self) -> Option<(u16, u16)> {
        None
    }

    fn focusable(&self) -> bool {
        true
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, cx: &mut Context, theme: &Theme) {
        let _ = cx.is_focused();
        self.area = area;
        buf.set_style(area, Style::default().bg(theme.background));
        let detail_width = (area.width / 2)
            .clamp(26, 48)
            .min(area.width.saturating_sub(26));
        let list_width = area.width.saturating_sub(detail_width + 1);
        let list_area = Rect {
            width: list_width,
            ..area
        };
        self.list_area = list_area;
        let detail_area = Rect {
            x: area.x + list_width + 1,
            width: detail_width,
            ..area
        };

        self.paint_caption(list_area, buf, theme);
        let button_rect = Rect {
            x: list_area.x + list_area.width.saturating_sub(8),
            y: list_area.y,
            width: 7,
            height: 1,
        };
        if let Some(child) = self.children.get_mut(NEW_INDEX) {
            child.view.render(button_rect, buf, cx, theme);
            if let Some(button) = child.view.as_any().downcast_mut::<Button>() {
                button.state.area = button_rect;
            }
        }
        if self.mode == Mode::Listing {
            self.paint_list(list_area, buf, theme);
            Self::paint_hint(list_area, buf, theme);
        }

        self.sync_pager();
        self.sync_detail();
        if self
            .painted_selection
            .is_some_and(|previous| previous != self.selected)
        {
            self.detail_transition = Some(terminalui::Animation::new(
                std::time::Duration::from_millis(180),
                terminalui::Easing::EaseOutCubic,
            ));
        }
        self.painted_selection = Some(self.selected);
        let pager_rect = Rect {
            y: area.y + area.height.saturating_sub(1),
            width: list_width,
            height: 1,
            ..list_area
        };
        if self.mode == Mode::Listing {
            self.pager.render(pager_rect, buf, &mut (*cx), theme);
        }
        if let Some(child) = self.children.get_mut(DETAIL_INDEX) {
            if self
                .detail_transition
                .as_ref()
                .is_some_and(terminalui::Animation::is_done)
            {
                self.detail_transition = None;
            }
            if let Some(animation) = &self.detail_transition {
                terminalui::render_with(
                    &terminalui::Effect::FadeIn,
                    animation.progress(),
                    buf,
                    detail_area,
                    theme,
                    |area, buf, theme| {
                        child.view.render(area, buf, cx, theme);
                    },
                );
            } else {
                child.view.render(detail_area, buf, cx, theme);
            }
        }
        let dialog_index = match self.mode {
            Mode::Listing => None,
            Mode::Rename { .. } => Some(RENAME_DIALOG_INDEX),
            Mode::ConfirmDelete { .. } => Some(DELETE_DIALOG_INDEX),
        };
        if let Some(index) = dialog_index
            && let Some(dialog) = self.children.get_mut(index)
        {
            dialog.view.render(area, buf, cx, theme);
        }
    }

    fn handle_event(&mut self, event: &InputEvent, cx: &mut Context) -> Outcome {
        use crossterm::event::KeyEventKind;
        let _ = cx.is_focused();
        match event {
            InputEvent::Mouse(mouse) => self.handle_mouse(*mouse, cx),
            InputEvent::Key(key) => {
                if key.kind != KeyEventKind::Press {
                    return Outcome::Ignored;
                }
                if matches!(self.mode, Mode::Rename { .. }) {
                    if key.code == crossterm::event::KeyCode::Enter {
                        self.submit_requested = true;
                        return Outcome::Consumed;
                    }
                    return Outcome::Ignored;
                }
                if matches!(self.mode, Mode::ConfirmDelete { .. }) {
                    // The confirm button sits behind a Pane whose focus
                    // counting differs from the tree's, so Enter does not
                    // reliably reach it. Handle it here, as Rename does.
                    if key.code == crossterm::event::KeyCode::Enter {
                        self.submit_requested = true;
                        return Outcome::Consumed;
                    }
                    return Outcome::Ignored;
                }
                if self.mode != Mode::Listing {
                    return Outcome::Ignored;
                }
                self.handle_listing_key(key);
                Outcome::Consumed
            }
            _ => Outcome::Ignored,
        }
    }
}

impl SessionsPage {
    fn paint_caption(&self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        let caption = format!("sessions · {} ↓", self.order.label());
        buf.set_stringn(
            area.x + 1,
            area.y,
            &caption,
            caption.chars().count(),
            Style::default().fg(theme.muted),
        );
    }

    fn paint_hint(area: Rect, buf: &mut Buffer, theme: &Theme) {
        let y = area.y + area.height.saturating_sub(2);
        let hint = "⏎ open · → expand · ← collapse · o order · n new · r rename · d delete";
        buf.set_stringn(
            area.x + 1,
            y,
            hint,
            hint.chars().count(),
            Style::default().fg(theme.muted),
        );
    }

    fn marker_column(&self, row: SessionRow) -> u16 {
        let indent = u16::try_from(row.depth.saturating_mul(2)).unwrap_or(u16::MAX);
        self.list_area.x.saturating_add(indent)
    }

    #[allow(clippy::too_many_lines)]
    fn paint_list(&self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        let rows = self.body_rows();
        let visible = self.visible_rows();
        let end = (self.offset + rows).min(visible.len());
        for (offset, row) in visible[self.offset..end].iter().enumerate() {
            let y = area.y + 1 + u16::try_from(offset * 2).unwrap_or(0);
            let session = &self.sessions[row.index];
            let selected = self.selected == self.offset + offset;
            let is_active = self.active.as_deref() == Some(session.session_id.as_str());
            let background = if selected {
                theme.secondary
            } else {
                theme.background
            };
            buf.set_style(
                Rect::new(area.x, y, area.width, 2),
                Style::default().bg(background),
            );
            let marker = if row.has_children {
                if row.expanded { "▾" } else { "▸" }
            } else if session.parent_session_id.is_some() {
                "↳"
            } else if session.pinned {
                "◆"
            } else {
                " "
            };
            let marker_x = self.marker_column(*row);
            buf.set_stringn(
                marker_x,
                y,
                marker,
                1,
                Style::default().fg(theme.accent).bg(background),
            );
            let status_x = marker_x.saturating_add(1);
            if is_active {
                buf.set_stringn(
                    status_x,
                    y,
                    "●",
                    1,
                    Style::default().fg(theme.success).bg(background),
                );
            }
            let title = session
                .title
                .as_deref()
                .filter(|title| !title.is_empty())
                .unwrap_or("Untitled session");
            let title_style = Style::default()
                .fg(theme.foreground)
                .bg(background)
                .add_modifier(if selected {
                    Modifier::BOLD
                } else {
                    Modifier::empty()
                });
            let title = if session.parent_session_id.is_some() {
                format!("{title} · subagent")
            } else {
                title.to_owned()
            };
            let title_x = status_x.saturating_add(1);
            buf.set_stringn(
                title_x,
                y,
                &title,
                usize::from(area.right().saturating_sub(title_x)),
                title_style,
            );
            let provider = session.provider.as_deref().unwrap_or("unknown provider");
            let model = session
                .model
                .as_ref()
                .map_or("unknown model", |model| model.id.as_str());
            let turns = session.turn_count.or_else(|| {
                self.usage
                    .get(&session.session_id)
                    .map(|usage| usage.turns.len() as u64)
            });
            let turn_label = turns.map_or_else(
                || "turns unknown".to_owned(),
                |count| format!("{count} {}", if count == 1 { "turn" } else { "turns" }),
            );
            let updated = session
                .last_activity_at
                .or(session.updated_at)
                .or(session.created_at)
                .and_then(chrono::DateTime::from_timestamp_millis)
                .map_or_else(
                    || "date unknown".to_owned(),
                    |time| {
                        time.with_timezone(&chrono::Local)
                            .format("%b %d %H:%M")
                            .to_string()
                    },
                );
            let archived = if session.archived { " · archived" } else { "" };
            let summary = format!("{provider} / {model} · {turn_label} · {updated}{archived}");
            buf.set_stringn(
                title_x,
                y + 1,
                summary,
                usize::from(area.right().saturating_sub(title_x)),
                Style::default().fg(theme.muted).bg(background),
            );
        }
        if visible.is_empty() {
            let text = NO_SESSIONS;
            buf.set_stringn(
                area.x + 1,
                area.y + 1,
                text,
                text.chars().count(),
                Style::default().fg(theme.muted),
            );
        }
    }
}

#[cfg(test)]
#[path = "sessions_page_tests.rs"]
mod tests;
