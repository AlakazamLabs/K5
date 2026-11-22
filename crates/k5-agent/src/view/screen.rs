//! Inline drawing (§5.0): finished blocks are printed into the normal
//! screen and so into the terminal's real scrollback; only a short live
//! region at the bottom is redrawn.
//!
//! **Every move is relative.** The terminal's cursor is kept hidden at the
//! live region's top-left corner. To print, the pane clears from there down
//! (`\r ESC[J`), writes the lines with `\r\n` (the terminal scrolls them
//! into its scrollback and soft-wraps them, so it can re-wrap them on a
//! resize), then draws the live region below. To redraw, it clears from the
//! corner down and writes the live rows again, then moves back up. So the
//! pane never needs to know absolute rows, and **a resize redraws the live
//! region only**: after the terminal re-wraps, the cursor is still at the
//! start of the region's first line, and everything above it is left as
//! printed.

use std::io::{self, Write};

pub struct Screen<W: Write> {
    out: W,
    cols: u16,
    rows: u16,
}

impl<W: Write> Screen<W> {
    pub fn new(out: W, cols: u16, rows: u16) -> Screen<W> {
        Screen { out, cols, rows }
    }

    pub fn set_size(&mut self, cols: u16, rows: u16) {
        self.cols = cols;
        self.rows = rows;
    }

    /// The width the live region draws in: one short of the terminal's, so
    /// a full row never leaves the cursor waiting to wrap.
    pub fn live_width(&self) -> u16 {
        self.cols.saturating_sub(1).max(1)
    }

    /// The live region's most rows: about a third of the height, at least 3.
    pub fn max_live(&self) -> usize {
        (self.rows as usize / 3).max(3)
    }

    /// Hide the cursor and start at a line's beginning.
    pub fn begin(&mut self) -> io::Result<()> {
        self.out.write_all(b"\r\x1b[?25l")?;
        self.out.flush()
    }

    /// Print lines (already in terminal bytes, one logical line each) into
    /// scrollback, above the live region. The live region is gone after
    /// this; draw it again.
    pub fn print(&mut self, lines: &[String]) -> io::Result<()> {
        if lines.is_empty() {
            return Ok(());
        }
        let mut buf = Vec::with_capacity(lines.iter().map(|l| l.len() + 2).sum::<usize>() + 8);
        buf.extend_from_slice(b"\r\x1b[J");
        for l in lines {
            buf.extend_from_slice(l.as_bytes());
            buf.extend_from_slice(b"\r\n");
        }
        self.out.write_all(&buf)?;
        self.out.flush()
    }

    /// Draw the live region (rows already cut to [`Self::live_width`]) and
    /// put the cursor back at its corner.
    pub fn draw_live(&mut self, rows: &[String]) -> io::Result<()> {
        let mut buf: Vec<u8> = Vec::new();
        buf.extend_from_slice(b"\r\x1b[J");
        for (i, r) in rows.iter().enumerate() {
            if i > 0 {
                buf.extend_from_slice(b"\r\n");
            }
            buf.extend_from_slice(r.as_bytes());
        }
        if rows.len() > 1 {
            buf.extend_from_slice(format!("\x1b[{}A", rows.len() - 1).as_bytes());
        }
        buf.push(b'\r');
        self.out.write_all(&buf)?;
        self.out.flush()
    }

    /// Remove the live region (before the raw CLI, and on exit); the cursor
    /// stays at the start of where it was, shown again.
    pub fn clear_live(&mut self) -> io::Result<()> {
        self.out.write_all(b"\r\x1b[J\x1b[0m\x1b[?25h")?;
        self.out.flush()
    }

    #[cfg(test)]
    pub fn into_inner(self) -> W {
        self.out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn printing_clears_the_live_region_writes_whole_lines_and_redrawing_is_relative() {
        let mut s = Screen::new(Vec::new(), 40, 12);
        s.print(&["one".into(), "two".into()]).unwrap();
        s.draw_live(&["live a".into(), "live b".into(), "status".into()]).unwrap();
        let out = String::from_utf8(s.into_inner()).unwrap();
        assert_eq!(out, "\r\x1b[Jone\r\ntwo\r\n\r\x1b[Jlive a\r\nlive b\r\nstatus\x1b[2A\r");
        assert!(!out.contains("\x1b[H") && !out.contains(';'), "no absolute positioning");
    }

    #[test]
    fn the_live_region_is_a_third_of_the_height() {
        let s = Screen::new(Vec::new(), 80, 30);
        assert_eq!(s.max_live(), 10);
        assert_eq!(Screen::new(Vec::new(), 80, 6).max_live(), 3);
        assert_eq!(s.live_width(), 79);
    }
}
