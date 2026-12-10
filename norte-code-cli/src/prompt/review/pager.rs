//! A scoped private screen for a single, terminal-sized invocation. No clipboard or disk state.
use std::{
    fs::File,
    io::{self, Write as _},
};

pub(super) struct PrivateScreen<'a> {
    tty: File,
    content: &'a str,
    id: &'a str,
    shape: (usize, usize),
    rows: Vec<&'a str>,
    offset: usize,
    next: Option<usize>,
}
impl<'a> PrivateScreen<'a> {
    pub(super) fn open(file: &File, content: &'a str, id: &'a str) -> io::Result<Self> {
        let mut screen = Self {
            tty: file.try_clone()?,
            content,
            id,
            shape: (0, 0),
            rows: Vec::new(),
            offset: 0,
            next: Some(0),
        };
        screen.tty.write_all(b"\x1b[?1049h")?;
        screen.refresh()?;
        Ok(screen)
    }
    /// Resize always restarts inspection at the first page.
    pub(super) fn refresh(&mut self) -> io::Result<()> {
        let size = rustix::termios::tcgetwinsize(&self.tty)?;
        let shape = (
            usize::from(size.ws_col).saturating_sub(1),
            usize::from(size.ws_row),
        );
        if shape.0 < 30 || shape.1 < 8 {
            return Err(io::Error::other("terminal too small for private review"));
        }
        if shape != self.shape {
            self.shape = shape;
            // All values were already ASCII-escaped before entering the pager.
            self.rows = self
                .content
                .lines()
                .flat_map(|line| line.as_bytes().chunks(shape.0))
                .map(std::str::from_utf8)
                .collect::<Result<_, _>>()
                .map_err(io::Error::other)?;
            self.offset = 0;
            self.draw()?;
        }
        Ok(())
    }
    fn draw(&mut self) -> io::Result<()> {
        let (width, height) = self.shape;
        let end_hint = format!(
            "To decide, type exactly: allow {} OR deny {}",
            self.id, self.id
        );
        let more_hint = format!("Type next for more, or deny {}", self.id);
        // Leave room for the entire instruction and one echoed decision line in canonical tty mode.
        let reserved = end_hint
            .len()
            .max(more_hint.len())
            .div_ceil(width)
            .saturating_add(self.id.len().saturating_add(8).div_ceil(width))
            .saturating_add(2);
        let count = height
            .checked_sub(reserved)
            .filter(|n| *n > 0)
            .ok_or_else(|| io::Error::other("terminal too short for private review"))?;
        let last = self.offset.saturating_add(count).min(self.rows.len());
        self.next = (last < self.rows.len()).then_some(last);
        self.tty.write_all(b"\x1b[2J\x1b[H")?;
        for row in self.rows.get(self.offset..last).unwrap_or_default() {
            writeln!(self.tty, "{row}")?;
        }
        let hint = if self.next.is_some() {
            more_hint
        } else {
            end_hint
        };
        writeln!(self.tty, "{hint}")?;
        self.tty.flush()
    }
    pub(super) fn input(&mut self, line: &str) -> io::Result<Option<bool>> {
        self.refresh()?;
        match super::decision(line, self.id) {
            Some(false) => return Ok(Some(false)),
            Some(true) if self.next.is_none() => return Ok(Some(true)),
            _ => {}
        }
        if line.trim() == "next"
            && let Some(n) = self.next
        {
            self.offset = n;
        }
        self.draw()?;
        Ok(None)
    }
}
impl Drop for PrivateScreen<'_> {
    fn drop(&mut self) {
        let _ = self.tty.write_all(b"\x1b[2J\x1b[?1049l");
    }
}
