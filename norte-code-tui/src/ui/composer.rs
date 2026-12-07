//! The multiline composer.
//!
//! Wraps the library `Input` with a rounded border in the theme accent and
//! a caret that breathes; typed events flow through the tree and land here
//! when it has focus. The draft behind the input keeps long pastes and
//! uploads as atomic chips.

use std::any::Any;
use std::sync::Arc;

use norte_code_wire::{UploadReceipt, UserInputPart};
use ratatui::style::Style;
use serde::Serialize;
use terminalui::Node;
use terminalui::components::input::Input;

use terminalui::{Context, InputEvent, Outcome, Theme, View};

use crate::attachment::{
    AttachmentNotice, AttachmentSource, ComposerAction, MimeType, PreparedAttachment,
};
use crate::chip::{ChipLabel, Draft};
use crate::clipboard::{Clipboard, ClipboardContent, ClipboardImage};

/// Cap on retained sent messages; oldest fall off.
const MAX_HISTORY: usize = 200;

/// A paste longer than this becomes one chip instead of inline text.
const TEXT_CHIP_THRESHOLD: usize = 32;

/// Sent-message history with the unsent draft stashed while browsing.
#[derive(Default, serde::Serialize)]
struct History {
    /// Oldest first.
    entries: Vec<String>,
    /// Position into `entries` from the back while browsing; `0` is the
    /// newest. `None` when the user is not browsing.
    browse: Option<usize>,
    /// The text in the composer when browsing began.
    draft: String,
}

impl History {
    /// Retain a sent message; browsing resets.
    fn push(&mut self, text: &str) {
        if text.is_empty() || self.entries.last().is_some_and(|last| last == text) {
            return;
        }
        self.entries.push(text.to_owned());
        if self.entries.len() > MAX_HISTORY {
            self.entries.remove(0);
        }
        self.browse = None;
        self.draft.clear();
    }

    /// Recall the next-older message; `draft` is the text being edited.
    fn older(&mut self, draft: &str) -> Option<String> {
        if self.entries.is_empty() {
            return None;
        }
        let offset = match self.browse {
            None => {
                self.draft = draft.to_string();
                0
            }
            Some(offset) => {
                if offset + 1 >= self.entries.len() {
                    return None;
                }
                offset + 1
            }
        };
        self.browse = Some(offset);
        Some(self.entries[self.entries.len() - 1 - offset].clone())
    }

    /// Recall the next-newer message, or the stashed draft at the bottom.
    fn newer(&mut self) -> Option<String> {
        let offset = self.browse?;
        if offset == 0 {
            self.browse = None;
            return Some(std::mem::take(&mut self.draft));
        }
        self.browse = Some(offset - 1);
        Some(self.entries[self.entries.len() - offset].clone())
    }
}

/// The composed composer box; the tree knows it as one node.
#[derive(Serialize)]
pub(crate) struct Composer {
    #[serde(skip)]
    pub(super) preview: super::chip_preview::Preview,
    input: Input,
    draft: Draft,
    history: History,
    #[serde(skip)]
    actions: Vec<ComposerAction>,
    /// Hidden outside the chat tab; keeps its focus slot to stay consistent.
    #[serde(skip)]
    visible: bool,
    /// Observer attachments may read the transcript but cannot edit/send.
    enabled: bool,
    #[serde(skip)]
    clipboard: Arc<dyn Clipboard>,
}

impl Composer {
    /// Creates a composer reading from the given theme and clipboard.
    pub(crate) fn new(_theme: &Theme, clipboard: Arc<dyn Clipboard>) -> Self {
        Self {
            preview: super::chip_preview::Preview::default(),
            input: Input::new().multiline(true),
            draft: Draft::default(),
            history: History::default(),
            actions: Vec::new(),
            visible: true,
            enabled: true,
            clipboard,
        }
    }

    /// Show the composer only on the chat tab.
    pub(crate) fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
    }

    pub(crate) fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    /// The displayed text, including chip labels.
    #[cfg(test)]
    pub(crate) fn text(&self) -> &str {
        self.input.value()
    }

    /// The text the message really carries, with chips expanded.
    pub(crate) fn expanded_text(&self) -> String {
        self.draft.expanded_text()
    }

    /// Whether the caret is at the end, where a completion popup may own arrows.
    pub(crate) fn cursor_at_end(&self) -> bool {
        self.input.state.cursor >= self.draft.len()
    }

    /// Replace a plain-text slash draft with its selected completion.
    pub(crate) fn complete_command(&mut self, completion: &str) -> bool {
        if !self.draft.wire_parts().is_empty() {
            return false;
        }
        let completion = match completion {
            "/reasoning" | "/reasoning budget" => format!("{completion} "),
            _ => completion.to_owned(),
        };
        let cursor = self.draft.replace_range(0, self.draft.len(), &completion);
        self.apply_draft(cursor, None);
        true
    }

    /// The upload parts the message must carry.
    pub(crate) fn wire_parts(&self) -> Vec<UserInputPart> {
        self.draft.wire_parts()
    }

    pub(crate) fn pending_attachments(&self) -> Vec<PreparedAttachment> {
        self.draft.pending_attachments()
    }

    pub(crate) fn insert_pending(&mut self, attachment: PreparedAttachment) {
        let thumbnail = super::chip_preview::Thumbnail::from_attachment(&attachment);
        let position = self.draft.insert_pending(attachment);
        self.remember_thumbnail(position, thumbnail);
        self.apply_draft(position, None);
    }

    /// Requests the app has not handled yet.
    pub(crate) fn take_actions(&mut self) -> Vec<ComposerAction> {
        std::mem::take(&mut self.actions)
    }

    /// Add the chip for an upload the host confirmed.
    pub(crate) fn insert_upload(
        &mut self,
        attachment: &PreparedAttachment,
        receipt: UploadReceipt,
    ) {
        let position = self
            .draft
            .insert_upload(attachment.cursor, attachment.kind, receipt);
        self.remember_thumbnail(
            position,
            super::chip_preview::Thumbnail::from_attachment(attachment),
        );
        self.apply_draft(position, None);
    }

    fn remember_thumbnail(&mut self, end: usize, image: Option<super::chip_preview::Thumbnail>) {
        if let Some(image) = image
            && let Some(span) = self.draft.spans().iter().find(|span| span.end == end)
        {
            self.preview.images.insert(span.id, image);
        }
    }

    pub(crate) fn take_native_preview(&mut self) -> Option<(ratatui::layout::Rect, Arc<Vec<u8>>)> {
        self.preview.native.take()
    }

    pub(crate) fn hover(&mut self, x: u16, y: u16) {
        self.preview.pointer = Some((x, y));
    }

    /// Replace the whole draft with recalled or restored text.
    fn set_text(&mut self, text: &str) {
        self.draft.clear();
        let position = self.draft.replace_range(0, 0, text);
        self.apply_draft(position, None);
    }

    /// Put plain text into the draft, bypassing the input widget.
    #[cfg(test)]
    pub(crate) fn insert_draft_text_for_test(&mut self, text: &str) {
        let position = self.draft.replace_range(0, self.draft.len(), text);
        self.apply_draft(position, None);
    }

    /// The draft and caret, for saving a session's conversation.
    pub(crate) fn draft(&self) -> Draft {
        self.draft.clone()
    }

    /// Where the caret sits in the draft.
    pub(crate) fn cursor(&self) -> usize {
        self.input.state.cursor
    }

    /// Put a saved draft back, chips and caret included.
    pub(crate) fn restore(&mut self, draft: Draft, cursor: usize) {
        self.draft = draft;
        self.apply_draft(cursor, None);
    }

    /// Replace the text; used to clear after sending.
    pub(crate) fn clear(&mut self) {
        self.draft.clear();
        self.input.clear();
    }

    /// Clears the draft, recalled messages and pending composer actions.
    pub(crate) fn clear_all(&mut self) {
        self.clear();
        self.history = History::default();
        self.actions.clear();
    }

    /// Retain a sent message for Up/Down recall.
    pub(crate) fn push_history(&mut self, text: &str) {
        self.history.push(text);
    }

    fn apply_draft(&mut self, cursor: usize, anchor: Option<usize>) {
        let text = self.draft.text().to_owned();
        let len = self.draft.len();
        self.input.set_value(text);
        self.input.state.cursor = self.draft.normalize_index(cursor).min(len);
        self.input.state.anchor = anchor.map(|value| self.draft.normalize_index(value).min(len));
    }

    /// Mirror input edits back into the draft, expanding chip deletions.
    fn reconcile(&mut self) {
        let current = self.input.state.value.clone();
        if current != self.draft.text() {
            let old = self.draft.text().chars().collect::<Vec<_>>();
            let new = current.chars().collect::<Vec<_>>();
            let mut start = 0;
            while start < old.len() && start < new.len() && old[start] == new[start] {
                start += 1;
            }
            let mut old_end = old.len();
            let mut new_end = new.len();
            while old_end > start && new_end > start && old[old_end - 1] == new[new_end - 1] {
                old_end -= 1;
                new_end -= 1;
            }
            let inserted = new[start..new_end].iter().collect::<String>();
            self.draft.replace_range(start, old_end, &inserted);
        }
        let cursor = self.input.state.cursor;
        let anchor = self.input.state.anchor;
        let text = self.draft.text().to_owned();
        if self.input.state.value != text {
            self.input.state.value = text;
        }
        let len = self.draft.len();
        self.input.state.cursor = self.draft.normalize_index(cursor).min(len);
        self.input.state.anchor = anchor.map(|value| self.draft.normalize_index(value).min(len));
    }

    fn copy_range(&self) -> Option<(usize, usize)> {
        if let Some((start, end)) = self.input.selection()
            && start != end
        {
            return Some((start, end));
        }
        self.draft.chip_range_at(self.input.state.cursor)
    }

    /// Copy the selection, or the chip under the caret, to the system clipboard.
    pub(crate) fn copy_selection(&mut self) -> bool {
        let Some((start, end)) = self.copy_range() else {
            return false;
        };
        let text = self.draft.expanded_range(start, end);
        if text.is_empty() {
            return false;
        }
        if let Err(error) = self.clipboard.write(&text) {
            self.actions.push(ComposerAction::Notice(
                AttachmentNotice::ClipboardUnavailable {
                    reason: error.to_string(),
                },
            ));
        }
        true
    }

    /// Cut the selection to the system clipboard, deleting whole chips.
    fn cut_selection(&mut self) -> bool {
        if !self.copy_selection() {
            return false;
        }
        let Some((start, end)) = self.copy_range() else {
            return false;
        };
        let cursor = self.draft.replace_range(start, end, "");
        self.apply_draft(cursor, None);
        true
    }

    fn paste(&mut self, event_text: Option<&str>, cx: &mut Context) -> Outcome {
        match self.clipboard.read() {
            Ok(ClipboardContent::Image(image)) => self.queue_image(image),
            Ok(ClipboardContent::Files(files)) => self.queue_files(files),
            Ok(ClipboardContent::Text(text)) => {
                let paste = event_text.unwrap_or(text.as_str());
                self.insert_paste_text(paste);
            }
            Err(error) => {
                if let Some(text) = event_text {
                    self.insert_paste_text(text);
                } else {
                    self.actions.push(ComposerAction::Notice(
                        AttachmentNotice::ClipboardUnavailable {
                            reason: error.to_string(),
                        },
                    ));
                }
            }
        }
        let _ = cx.is_focused();
        Outcome::Consumed
    }

    fn insert_paste_text(&mut self, text: &str) {
        let (start, end) = self
            .input
            .selection()
            .unwrap_or((self.input.state.cursor, self.input.state.cursor));
        let position = if text.chars().count() > TEXT_CHIP_THRESHOLD {
            self.draft
                .insert_text_chip(start, crate::chip::OriginalText::new(text.to_owned()))
        } else {
            self.draft.replace_range(start, end, text)
        };
        self.apply_draft(position, None);
    }

    fn queue_image(&mut self, image: ClipboardImage) {
        let result = (|| {
            let kind = crate::attachment::capability::modality_of_mime(&image.mime)?;
            Ok(PreparedAttachment {
                kind,
                mime: image.mime,
                source: AttachmentSource::Image(image.bytes),
                cursor: self.input.state.cursor,
            })
        })();
        self.queue_result(result);
    }

    fn queue_files(&mut self, files: Vec<crate::clipboard::ClipboardFile>) {
        let mut cursor = self.input.state.cursor;
        let mut counts = [0usize; 4];
        for span in self.draft.spans() {
            let Some(chip) = self.draft.chip(span.id) else {
                continue;
            };
            let kind = chip.kind();
            counts[crate::attachment::slot_of(kind)] += 1;
        }
        for file in files {
            let result = (|| {
                let mime = MimeType::from_path(&file.path)?;
                let kind = crate::attachment::capability::modality_of_mime(&mime)?;
                Ok((mime, kind))
            })();
            match result {
                Ok((mime, kind)) => {
                    let slot = crate::attachment::slot_of(kind);
                    counts[slot] += 1;
                    let width = ChipLabel::uploaded(kind, counts[slot])
                        .as_str()
                        .chars()
                        .count();
                    self.actions
                        .push(ComposerAction::Attach(PreparedAttachment {
                            kind,
                            mime,
                            source: AttachmentSource::File(file.path),
                            cursor,
                        }));
                    cursor += width;
                }
                Err(error) => self.queue_result(Err(error)),
            }
        }
    }

    fn queue_result(
        &mut self,
        result: Result<PreparedAttachment, crate::attachment::AttachmentError>,
    ) {
        match result {
            Ok(attachment) => self.actions.push(ComposerAction::Attach(attachment)),
            Err(error) => self.actions.push(ComposerAction::Notice(error.into())),
        }
    }

    /// The caret's logical line, `(line, last_line)`.
    fn caret_line(&self) -> (usize, usize) {
        let mut line = 0usize;
        for (index, ch) in self.input.state.value.chars().enumerate() {
            if index == self.input.state.cursor {
                break;
            }
            if ch == '\n' {
                line += 1;
            }
        }
        let last_line = self
            .input
            .state
            .value
            .chars()
            .filter(|ch| *ch == '\n')
            .count();
        (line, last_line)
    }

    fn caret_on_first_line(&self) -> bool {
        self.caret_line().0 == 0
    }

    fn caret_on_last_line(&self) -> bool {
        let (line, last_line) = self.caret_line();
        line == last_line
    }

    fn recall_older(&mut self) -> bool {
        if let Some(text) = self.history.older(self.input.value()) {
            self.set_text(&text);
            return true;
        }
        false
    }

    fn recall_newer(&mut self) -> bool {
        if let Some(text) = self.history.newer() {
            self.set_text(&text);
            return true;
        }
        false
    }

    /// History recall on bare arrows; everything else flows to the input.
    fn handle_history_key(&mut self, key: &crossterm::event::KeyEvent) -> bool {
        use crossterm::event::{KeyCode, KeyEventKind, KeyModifiers};
        if key.kind != KeyEventKind::Press || key.modifiers != KeyModifiers::NONE {
            return false;
        }
        match key.code {
            KeyCode::Up if self.caret_on_first_line() => self.recall_older(),
            KeyCode::Down if self.caret_on_last_line() => self.recall_newer(),
            _ => false,
        }
    }
}

impl View for Composer {
    fn as_any(&mut self) -> &mut dyn Any {
        self
    }

    fn as_any_ref(&self) -> &dyn Any {
        self
    }

    fn children(&self) -> &[Node] {
        &[]
    }

    fn children_mut(&mut self) -> &mut [Node] {
        &mut []
    }

    fn measure(&self) -> Option<(u16, u16)> {
        None
    }

    fn render(
        &mut self,
        area: ratatui::layout::Rect,
        buf: &mut ratatui::buffer::Buffer,
        cx: &mut Context,
        theme: &Theme,
    ) {
        if self.visible {
            self.input.render(area, buf, cx, theme);
            self.paint_chips(area, buf, theme);
        } else {
            // Erase the box left by previous frames, then keep the focus
            // counter in step with the tree's count_focusable.
            buf.set_style(area, Style::default().bg(theme.background));
            for y in area.y..area.y + area.height {
                buf.set_stringn(area.x, y, "", 0, Style::default());
                for x in area.x..area.x + area.width {
                    if let Some(cell) = buf.cell_mut(ratatui::layout::Position::new(x, y)) {
                        cell.set_symbol(" ");
                        cell.set_style(Style::default().bg(theme.background));
                    }
                }
            }
            let _ = cx.is_focused();
        }
    }

    fn handle_event(&mut self, event: &InputEvent, cx: &mut Context) -> Outcome {
        use crossterm::event::{KeyCode, KeyEventKind, KeyModifiers};
        if !self.visible || !self.enabled {
            let _ = cx.is_focused();
            return Outcome::Ignored;
        }
        if let InputEvent::Key(key) = event
            && key.kind == KeyEventKind::Press
            && key.modifiers == KeyModifiers::CONTROL
        {
            match key.code {
                KeyCode::Char('x') => {
                    let _ = self.cut_selection();
                    return Outcome::Consumed;
                }
                KeyCode::Char('v') => return self.paste(None, cx),
                _ => {}
            }
        }
        if let InputEvent::Paste(text) = event {
            return self.paste(Some(text), cx);
        }
        if let InputEvent::Key(key) = event
            && key.kind == KeyEventKind::Press
            && key.modifiers == KeyModifiers::CONTROL
            && key.code == KeyCode::Char('j')
        {
            let newline = InputEvent::Key(crossterm::event::KeyEvent::new(
                KeyCode::Enter,
                KeyModifiers::SHIFT,
            ));
            let outcome = self.input.handle_event(&newline, cx);
            self.reconcile();
            return outcome;
        }
        if let InputEvent::Key(key) = event
            && self.handle_history_key(key)
        {
            return Outcome::Consumed;
        }
        if let InputEvent::Key(key) = event {
            // The terminal spells a capital or `~` as the base key plus SHIFT or
            // ALT (AltGr arrives as ALT, sometimes ALT|CTRL). The shared input
            // drops ALT and never re-cases the character, so the composer
            // resolves the text itself: the shifted spelling when the terminal
            // sent one, and the case implied by SHIFT otherwise.
            if let Some(text) = typed_text(*key)
                && !is_composer_shortcut(*key)
            {
                let outcome = self.input.handle_event(
                    &InputEvent::Key(crossterm::event::KeyEvent::new(
                        KeyCode::Char(text),
                        KeyModifiers::NONE,
                    )),
                    cx,
                );
                self.reconcile();
                return outcome;
            }
        }
        let outcome = self.input.handle_event(event, cx);
        self.reconcile();
        outcome
    }

    fn focusable(&self) -> bool {
        self.enabled && self.input.focusable()
    }
}

impl Composer {
    fn paint_chips(
        &mut self,
        area: ratatui::layout::Rect,
        buf: &mut ratatui::buffer::Buffer,
        theme: &Theme,
    ) {
        use ratatui::style::Modifier;
        let width = usize::from(area.width.saturating_sub(4)).max(1);
        let height = usize::from(area.height.saturating_sub(2));
        self.preview
            .images
            .retain(|id, _| self.draft.chip(*id).is_some());
        self.preview.native = None;
        let mut hovered = None;
        let mut row = 0usize;
        let mut col = 0usize;
        for (index, ch) in self.draft.text().chars().enumerate() {
            if ch == '\n' {
                row += 1;
                col = 0;
                continue;
            }
            if col == width {
                row += 1;
                col = 0;
            }
            if row >= self.input.state.scroll
                && row < self.input.state.scroll + height
                && !self
                    .input
                    .selection()
                    .is_some_and(|(start, end)| start <= index && index < end)
                && let Some(span) = self
                    .draft
                    .spans()
                    .iter()
                    .find(|span| span.start <= index && index < span.end)
                && let Some(chip) = self.draft.chip(span.id)
            {
                let color = match chip.kind() {
                    norte_code_wire::Modality::Document => theme.primary,
                    norte_code_wire::Modality::Audio => theme.foreground,
                    norte_code_wire::Modality::Video => theme.muted,
                    _ => theme.accent,
                };
                let x = area
                    .x
                    .saturating_add(2)
                    .saturating_add(u16::try_from(col).unwrap_or(u16::MAX));
                let y = area.y.saturating_add(1).saturating_add(
                    u16::try_from(row - self.input.state.scroll).unwrap_or(u16::MAX),
                );
                if self.preview.pointer == Some((x, y)) {
                    hovered = Some(span.id);
                }
                if index != self.input.state.cursor
                    && let Some(cell) = buf.cell_mut(ratatui::layout::Position::new(x, y))
                {
                    cell.set_style(
                        Style::default()
                            .fg(theme.background)
                            .bg(color)
                            .add_modifier(Modifier::BOLD),
                    );
                }
            }
            col += 1;
        }
        if let Some(id) = hovered
            && let Some(chip) = self.draft.chip(id)
        {
            self.preview
                .paint(id, &chip.expanded_text(), area, buf, theme);
        }
    }
}

/// The text a key press types into the composer, when it types one.
///
/// The terminal reports `A` as `a + SHIFT` and `~` as the base key plus ALT
/// (`AltGr`), sometimes `ALT|CTRL`. The character carries the shifted spelling when
/// the terminal sent one; otherwise SHIFT decides the case.
fn typed_text(key: crossterm::event::KeyEvent) -> Option<char> {
    use crossterm::event::{KeyCode, KeyModifiers};
    let KeyCode::Char(character) = key.code else {
        return None;
    };
    if key
        .modifiers
        .contains(KeyModifiers::SUPER | KeyModifiers::HYPER | KeyModifiers::META)
    {
        return None;
    }
    // Ctrl chords are shortcuts, not text. AltGr is spelled as Alt (often with
    // Ctrl) and only ever produces a character, so it is text.
    let altgr = key.modifiers.contains(KeyModifiers::ALT);
    if key.modifiers.contains(KeyModifiers::CONTROL) && !altgr {
        return None;
    }
    if key.modifiers.contains(KeyModifiers::SHIFT) && character.is_ascii_alphabetic() {
        return Some(character.to_ascii_uppercase());
    }
    Some(character)
}

/// Keys the app listens for with Alt held: they stay shortcuts, not text.
fn is_composer_shortcut(key: crossterm::event::KeyEvent) -> bool {
    use crossterm::event::{KeyCode, KeyModifiers};
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    alt && (matches!(key.code, KeyCode::Char('[' | ']'))
        || key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('0'..='9')))
}

#[cfg(test)]
#[path = "../../tests/unit/ui/composer.rs"]
mod tests;
