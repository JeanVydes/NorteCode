//! Keep the live console bounded even when someone reads years of history.
//! The live window keeps receiving stream events. Beyond its retention limit
//! the reader holds one host page and a stack of cheap exclusive cursors, never
//! a second unbounded copy of the conversation.
use super::{HistoryQuery, Transcript};
use norte_code_wire::HistoryPage;

pub(super) struct Archive {
    pub(super) page: Box<Transcript>,
    before: String,
    newer: Vec<String>,
    forward: bool,
}

impl Transcript {
    /// An exclusive local projection has no history pager to restore discarded rows.
    pub(crate) fn can_append_without_trim(&self) -> bool {
        self.items.len().saturating_add(1) < self.retention.transcript_max_items
    }

    pub(crate) fn can_append_answer(&self) -> bool {
        self.items.len() < self.retention.transcript_max_items
    }

    /// Bind only the originating optimistic row to an RPC receipt. SSE may
    /// broadcast somebody else's input; steering acknowledgments do not create a turn.
    pub(crate) fn submitted(
        &mut self,
        ticket: u64,
        confirmed: Option<norte_code_wire::PublicTurnId>,
    ) -> bool {
        for item in self.items.iter_mut().rev() {
            if let super::Item::User { request, turn, .. } = item
                && *request == Some(ticket)
            {
                *request = None;
                *turn = confirmed;
                return true;
            }
        }
        false
    }

    pub(crate) fn take_history_query(&mut self) -> Option<HistoryQuery> {
        self.archive
            .as_mut()
            .map_or(&mut self.older, |entry| &mut entry.page.older)
            .dispatch()
    }

    pub(crate) fn fail_history_query(&mut self, query: &HistoryQuery, reason: &str) -> bool {
        self.archive
            .as_mut()
            .map_or(&mut self.older, |entry| &mut entry.page.older)
            .fail(query, reason)
    }

    pub(super) fn archive_scroll(&mut self, delta: isize) -> Option<bool> {
        let archive = self.archive.as_mut()?;
        if delta <= 0 || archive.page.first_visible < archive.page.max_offset() {
            if archive.page.older.ready() {
                archive.forward = false;
            }
            return Some(archive.page.scroll(delta));
        }
        if !archive.page.older.ready() {
            return Some(false);
        }
        if let Some(before) = archive.newer.last().cloned() {
            archive.forward = true;
            archive.page.older.request_before(before);
        } else {
            self.archive = None;
            self.follow_tail = false;
            self.first_visible = 0;
        }
        Some(false)
    }

    /// Explicitly return from historical browsing to the continuously updated tail.
    pub(crate) fn jump_live(&mut self) {
        self.archive = None;
        self.older.cancel();
        self.follow_tail = true;
        self.trim_items();
        self.first_visible = self.max_offset();
    }

    pub(crate) fn prepend_history(&mut self, query: &HistoryQuery, mut page: HistoryPage) -> bool {
        let expected = self
            .archive
            .as_ref()
            .map_or(&self.older, |entry| &entry.page.older);
        if !expected.expects(query) {
            return false;
        }
        // A legacy page may repeat the exclusive boundary and newer items.
        // Pages are chronological; opaque turn names carry no ordering.
        if let Some(boundary) = page
            .items
            .iter()
            .position(|row| row.turn_id.as_deref() == Some(query.before.as_str()))
        {
            page.items.truncate(boundary);
        }
        let cursor = page
            .next
            .clone()
            .or_else(|| page.items.iter().find_map(|item| item.turn_id.clone()));
        if page.has_more && (cursor.is_none() || cursor.as_ref() == Some(&query.before)) {
            return self.fail_history_query(query, "host returned a non-advancing cursor");
        }
        if page.items.is_empty() {
            let reader = self
                .archive
                .as_mut()
                .map_or(&mut self.older, |a| &mut a.page.older);
            reader.reset(None, false, false);
            return true;
        }
        let mut older = Self::with_retention(self.retention);
        older.clipboard = self.clipboard.clone();
        older.diff_mode = self.diff_mode;
        older.tool_preferences.output_expanded = self.tool_preferences.output_expanded;
        older.tool_preferences.grouped_activity = self.tool_preferences.grouped_activity;
        // A host page may contain one turn longer than its target size. It
        // remains whole and is the explicit upper bound in this exceptional case.
        older.follow_tail = false;
        older.assembling_page = true;
        let mut calls = std::collections::VecDeque::new();
        for item in page.items {
            older.append_history_item(item, &mut calls);
        }
        older.assembling_page = false;
        older.older.reset(cursor.clone(), page.has_more, false);
        let exceeds = older.items.len().saturating_add(self.items.len())
            > self.retention.transcript_max_items;
        if self.archive.is_some() || exceeds {
            let mut newer = Vec::new();
            let mut forward = false;
            if let Some(mut previous) = self.archive.take() {
                newer = std::mem::take(&mut previous.newer);
                forward = previous.forward;
                if forward {
                    newer.pop();
                } else {
                    newer.push(previous.before);
                }
            } else {
                // Keep the live window and its preceding cursor; moving down
                // from the last archived page resumes it without a network trip.
                self.older.reset(Some(query.before.clone()), true, false);
            }
            older.follow_tail = !forward;
            older.first_visible = if forward { 0 } else { usize::MAX };
            self.archive = Some(Archive {
                page: Box::new(older),
                before: query.before.clone(),
                newer,
                forward: false,
            });
            return true;
        }
        self.older.reset(cursor, page.has_more, false);
        let anchor = self.first_visible;
        let width = self.heights_width.max(1);
        let theme = self.doc_theme.unwrap_or_default();
        let added = older.items.len();
        older.items.append(&mut self.items);
        self.items = older.items;
        self.reset_render_cache();
        self.follow_tail = false;
        self.compute_heights(width, theme);
        self.first_visible = anchor
            .saturating_add(self.rows.top(added))
            .min(self.max_offset());
        self.focused_item = self.focused_item.and_then(|index| index.checked_add(added));
        self.menu = None;
        true
    }
}

pub(super) fn provenance_label(provenance: Option<&serde_json::Value>) -> Option<String> {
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
