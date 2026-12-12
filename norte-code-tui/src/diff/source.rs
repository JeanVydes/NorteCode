//! Apply an edit call's replacements to a source text.
//!
//! The result is only used to diff against the original, so a replacement
//! that cannot be located exactly returns `None` and the caller falls back
//! to the unnumbered fragment preview.

use super::EditArgs;

fn exact_range(
    text: &str,
    search: &str,
    occurrence: Option<usize>,
) -> Option<std::ops::Range<usize>> {
    if search.is_empty() {
        return None;
    }
    let mut from = 0usize;
    let mut matches = std::iter::from_fn(|| {
        let offset = from.checked_add(text.get(from..)?.find(search)?)?;
        from = offset.checked_add(text.get(offset..)?.chars().next()?.len_utf8())?;
        Some(offset)
    });
    let offset = if let Some(nth) = occurrence {
        matches.nth(nth.checked_sub(1)?)?
    } else {
        let first = matches.next()?;
        if matches.next().is_some() {
            return None;
        }
        first
    };
    Some(offset..offset.saturating_add(search.len()))
}

/// Normalize the replacement's line endings to the file's.
fn normalize_eol(text: &str, offset: usize, replacement: &str) -> String {
    let crlf = text[offset..].find('\n').map_or_else(
        || text.matches("\r\n").count() > text.matches('\n').count() / 2,
        |end| {
            offset
                .saturating_add(end)
                .checked_sub(1)
                .and_then(|index| text.as_bytes().get(index))
                == Some(&b'\r')
        },
    );
    if crlf {
        replacement.replace("\r\n", "\n").replace('\n', "\r\n")
    } else {
        replacement.to_owned()
    }
}

/// The text after every replacement, or `None` when one cannot be located.
pub(super) fn apply(before: &str, arguments: &EditArgs) -> Option<String> {
    let mut after = before.to_owned();
    for (search, replace, occurrence) in arguments.replacements() {
        let (search, replace) = (search?, replace?);
        let range = exact_range(&after, search, occurrence)?;
        let replace = normalize_eol(&after, range.start, replace);
        if after[range.clone()] == replace {
            return None;
        }
        after.replace_range(range, &replace);
    }
    Some(after)
}
