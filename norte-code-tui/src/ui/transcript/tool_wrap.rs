//! Wrapping policy shared by tool measurement and painting.
use unicode_width::UnicodeWidthChar;
const TAB_STOP: usize = 4;
/// Soft-wrap keeping each logical line's leading indentation, inner runs of
/// spaces and tabs. A tab expands to the next [`TAB_STOP`] column.
pub(in crate::ui::transcript) fn wrap_preserving(text: &str, width: usize) -> Vec<String> {
    if width == 0 {
        return Vec::new();
    }
    let mut lines = Vec::new();
    for logical in text.split('\n') {
        let logical = logical.strip_suffix('\r').unwrap_or(logical);
        let mut current = String::new();
        let mut cells = 0_usize;
        for character in logical.chars() {
            let size = if character == '\t' {
                TAB_STOP.saturating_sub(cells % TAB_STOP)
            } else {
                UnicodeWidthChar::width(character).unwrap_or(0)
            };
            if cells.saturating_add(size) > width && !current.is_empty() {
                lines.push(std::mem::take(&mut current));
                cells = 0;
            }
            if character == '\t' {
                let size = TAB_STOP.saturating_sub(cells % TAB_STOP);
                current.push(' ');
                cells = cells.saturating_add(1);
                for _ in 1..size {
                    if cells >= width {
                        break;
                    }
                    current.push(' ');
                    cells = cells.saturating_add(1);
                }
            } else {
                current.push(character);
                cells = cells.saturating_add(size);
            }
        }
        lines.push(current);
    }
    lines
}
