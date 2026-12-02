//! Reconstruct a numbered preview only when each replacement can be located.

use std::collections::VecDeque;
use std::ops::Range;

use super::{EditArgs, Line, LineKind};

const CONTEXT: usize = 3;
const MAX_OCCURRENCE: usize = 33;
const NO_ORIGIN: u32 = u32::MAX;
const MAX_SOURCE_BYTES: usize = 2 * 1024 * 1024;

pub(super) fn preview(before: &str, args: &EditArgs, limit: usize) -> Option<Vec<Line>> {
    if before.len() > MAX_SOURCE_BYTES {
        return None;
    }
    let mut after = before.to_owned();
    // Track the bytes that actually survived each replacement. A text-only
    // diff can attach a change to the wrong occurrence of a repeated line.
    let mut origin: Vec<u32> = (0..u32::try_from(before.len()).ok()?).collect();
    for (search, replace, occurrence) in args.replacements() {
        let (search, replace) = (search?, replace?);
        let range = exact_range(&after, search, occurrence)?;
        let replace = normalize_eol(&after, range.start, replace);
        if after[range.clone()] == *replace {
            return None;
        }
        origin.splice(range.clone(), std::iter::repeat_n(NO_ORIGIN, replace.len()));
        after.replace_range(range, &replace);
        if after.len() > MAX_SOURCE_BYTES {
            return None;
        }
    }
    Some(numbered(before, &after, &origin, limit))
}

fn exact_range(text: &str, search: &str, occurrence: Option<usize>) -> Option<Range<usize>> {
    if search.is_empty() {
        return None;
    }
    let mut from = 0;
    let mut matches = std::iter::from_fn(|| {
        let offset = from + text.get(from..)?.find(search)?;
        from = offset + text[offset..].chars().next()?.len_utf8();
        Some(offset)
    });
    let offset = if let Some(nth) = occurrence {
        matches.nth(nth.checked_sub(1).filter(|index| *index < MAX_OCCURRENCE)?)?
    } else {
        let first = matches.next()?;
        if matches.next().is_some() {
            return None;
        }
        first
    };
    Some(offset..offset + search.len())
}

fn normalize_eol<'a>(text: &str, offset: usize, replacement: &'a str) -> std::borrow::Cow<'a, str> {
    let crlf = text[offset..].find('\n').map_or_else(
        || text.matches("\r\n").count() > text.matches('\n').count() / 2,
        |end| {
            (offset + end)
                .checked_sub(1)
                .and_then(|i| text.as_bytes().get(i))
                == Some(&b'\r')
        },
    );
    if crlf {
        replacement
            .replace("\r\n", "\n")
            .replace('\n', "\r\n")
            .into()
    } else {
        replacement.into()
    }
}

fn spans(text: &str) -> impl Iterator<Item = (usize, &str)> {
    text.split_inclusive('\n').scan(0, |offset, line| {
        let start = *offset;
        *offset += line.len();
        Some((start, line))
    })
}

fn numbered(before: &str, after: &str, origin: &[u32], limit: usize) -> Vec<Line> {
    if before == after {
        return Vec::new();
    }
    let old: Vec<_> = spans(before).collect();
    let new: Vec<_> = spans(after).collect();
    let mut builder = Numbered::new(&old, &new, limit);
    let mut old_cursor = 0;
    for (new_index, &(offset, line)) in new.iter().enumerate() {
        let Ok(start) = usize::try_from(origin[offset]) else {
            continue;
        };
        while old_cursor < old.len() && old[old_cursor].0 < start && origin[offset] != NO_ORIGIN {
            old_cursor += 1;
        }
        if old.get(old_cursor) == Some(&(start, line))
            && origin[offset..offset + line.len()]
                .iter()
                .enumerate()
                .all(|(i, &at)| at as usize == start + i)
        {
            builder.anchor(old_cursor, new_index);
            if builder.rows.len() >= limit {
                return builder.rows;
            }
            old_cursor += 1;
        }
    }
    builder.anchor(old.len(), new.len());
    builder.rows
}

struct Numbered<'a> {
    before: &'a [(usize, &'a str)],
    after: &'a [(usize, &'a str)],
    last: (usize, usize),
    context: VecDeque<(usize, usize)>,
    skipped: bool,
    following: usize,
    rows: Vec<Line>,
    limit: usize,
}

impl<'a> Numbered<'a> {
    fn new(before: &'a [(usize, &'a str)], after: &'a [(usize, &'a str)], limit: usize) -> Self {
        Self {
            before,
            after,
            last: (0, 0),
            context: VecDeque::new(),
            skipped: false,
            following: 0,
            rows: Vec::new(),
            limit,
        }
    }

    fn anchor(&mut self, old: usize, new: usize) {
        let (mut first_old, mut first_new) = self.last;
        let (mut end_old, mut end_new) = (old, new);
        while first_old < end_old
            && first_new < end_new
            && self.before[first_old].1 == self.after[first_new].1
        {
            self.context_line(first_old, first_new);
            first_old += 1;
            first_new += 1;
        }
        while first_old < end_old
            && first_new < end_new
            && self.before[end_old - 1].1 == self.after[end_new - 1].1
        {
            end_old -= 1;
            end_new -= 1;
        }
        if first_old != end_old || first_new != end_new {
            self.change(first_old..end_old, first_new..end_new);
        }
        for (left, right) in (end_old..old).zip(end_new..new) {
            self.context_line(left, right);
        }
        if old < self.before.len() && new < self.after.len() {
            self.context_line(old, new);
        }
        self.last = (old + 1, new + 1);
    }

    fn change(&mut self, old: Range<usize>, new: Range<usize>) {
        if self.skipped && !self.rows.is_empty() {
            self.push(Line::marker("... unchanged lines ..."));
        }
        while let Some((left, right)) = self.context.pop_front() {
            self.push(Line::numbered(
                LineKind::Context,
                self.before[left].1,
                Some(left + 1),
                Some(right + 1),
            ));
        }
        self.skipped = false;
        for i in old.take(self.limit.saturating_sub(self.rows.len())) {
            self.push(Line::numbered(
                LineKind::Removed,
                self.before[i].1,
                Some(i + 1),
                None,
            ));
        }
        for i in new.take(self.limit.saturating_sub(self.rows.len())) {
            self.push(Line::numbered(
                LineKind::Added,
                self.after[i].1,
                None,
                Some(i + 1),
            ));
        }
        self.following = CONTEXT;
    }

    fn context_line(&mut self, old: usize, new: usize) {
        if self.following > 0 {
            self.following -= 1;
            self.push(Line::numbered(
                LineKind::Context,
                self.before[old].1,
                Some(old + 1),
                Some(new + 1),
            ));
        } else {
            if self.context.len() == CONTEXT {
                self.context.pop_front();
                self.skipped = true;
            }
            self.context.push_back((old, new));
        }
    }

    fn push(&mut self, row: Line) {
        if self.rows.len() < self.limit {
            self.rows.push(row);
        }
    }
}
