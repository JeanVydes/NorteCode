//! Wrap styled Markdown by display cells and associate links with cells **after**
//! wrapping. Preformatted code preserves indentation; prose uses word boundaries.
use ratatui::style::Style;
use ratatui::text::Span;
use unicode_width::UnicodeWidthChar;

type Cell = (char, Style, usize);

pub(super) fn mapped(
    spans: &[Span<'static>],
    width: usize,
    preformatted: bool,
    mut location: impl FnMut(usize, usize, usize, usize),
) -> Vec<Vec<Span<'static>>> {
    let width = width.max(1);
    let input = spans
        .iter()
        .enumerate()
        .flat_map(|(span, part)| part.content.chars().map(move |c| (c, part.style, span)));
    let mut out = Vec::new();
    let mut current = Vec::<Cell>::new();
    let mut cells = 0usize;
    let flush = |out: &mut Vec<Vec<Span<'static>>>, current: &mut Vec<Cell>| {
        let mut result: Vec<Span<'static>> = Vec::new();
        for &(ch, style, _) in current.iter() {
            if let Some(last) = result.last_mut()
                && last.style == style
            {
                last.content.to_mut().push(ch);
            } else {
                result.push(Span::styled(ch.to_string(), style));
            }
        }
        out.push(result);
        current.clear();
    };
    let mut put = |cell: Cell,
                   out: &mut Vec<Vec<Span<'static>>>,
                   current: &mut Vec<Cell>,
                   cells: &mut usize| {
        let w = cell.0.width().unwrap_or_default();
        if *cells > 0 && cells.saturating_add(w) > width {
            flush(out, current);
            *cells = 0;
        }
        let end = cells.saturating_add(w);
        location(cell.2, out.len(), *cells, end);
        current.push(cell);
        *cells = end;
    };
    let mut iter = input.peekable();
    let mut separator = None;
    let mut word = Vec::new();
    while let Some(cell) = iter.next() {
        if cell.0 == '\n' {
            flush(&mut out, &mut current);
            cells = 0;
            separator = None;
            continue;
        }
        if preformatted {
            if cell.0 == '\t' {
                let count = 4usize.saturating_sub(cells % 4);
                for _ in 0..count {
                    put((' ', cell.1, cell.2), &mut out, &mut current, &mut cells);
                }
            } else {
                put(cell, &mut out, &mut current, &mut cells);
            }
            continue;
        }
        if cell.0.is_whitespace() {
            separator = Some((' ', cell.1, cell.2));
            continue;
        }
        word.clear();
        word.push(cell);
        while iter.peek().is_some_and(|cell| !cell.0.is_whitespace()) {
            if let Some(next) = iter.next() {
                word.push(next);
            }
        }
        let size = word.iter().fold(0usize, |n, c| {
            n.saturating_add(c.0.width().unwrap_or_default())
        });
        if !current.is_empty() {
            if cells
                .saturating_add(usize::from(separator.is_some()))
                .saturating_add(size)
                > width
            {
                flush(&mut out, &mut current);
                cells = 0;
            } else if let Some(space) = separator {
                put(space, &mut out, &mut current, &mut cells);
            }
        }
        separator = None;
        for &c in &word {
            put(c, &mut out, &mut current, &mut cells);
        }
    }
    flush(&mut out, &mut current);
    out
}
