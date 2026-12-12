//! Maps logical history rows to terminal-sized slices. Logical row positions
//! use usize: a long transcript must not stop scrolling at 65,535 rows.
use std::ops::Range;

#[derive(Default)]
pub(super) struct RowIndex {
    ends: Vec<usize>,
}

impl RowIndex {
    pub(super) fn refresh(&mut self, heights: &[u16], from: usize) {
        self.ends.truncate(from.min(heights.len()));
        let mut top = self.ends.last().copied().unwrap_or_default();
        for &height in heights.iter().skip(self.ends.len()) {
            top = top.saturating_add(usize::from(height));
            self.ends.push(top);
        }
    }

    pub(super) fn total(&self) -> usize {
        self.ends.last().copied().unwrap_or_default()
    }

    pub(super) fn item(&self, row: usize) -> Option<(usize, usize)> {
        let index = self.ends.partition_point(|end| *end <= row);
        self.ends.get(index)?;
        Some((index, self.top(index)))
    }

    pub(super) fn top(&self, index: usize) -> usize {
        index
            .checked_sub(1)
            .and_then(|i| self.ends.get(i))
            .copied()
            .unwrap_or_default()
    }

    pub(super) fn visible(&self, start: usize, height: u16) -> Range<usize> {
        let from = self.ends.partition_point(|end| *end <= start);
        if height == 0 {
            return from..from;
        }
        let stop = start.saturating_add(usize::from(height));
        let end = self
            .ends
            .partition_point(|end| *end < stop)
            .saturating_add(1)
            .min(self.ends.len());
        from..end
    }
}
