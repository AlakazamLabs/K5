//! The child's stderr: never on the terminal, kept as a bounded tail for
//! the words of a failed handshake or an exit.

use std::collections::VecDeque;

/// How many bytes of the child's stderr are kept (the newest).
pub const STDERR_KEEP_BYTES: usize = 8 * 1024;
/// How much of it goes into a message.
pub const STDERR_SHOW_BYTES: usize = 1024;

#[derive(Debug, Default)]
pub(crate) struct Tail {
    bytes: VecDeque<u8>,
    total: u64,
}

impl Tail {
    pub(crate) fn push(&mut self, chunk: &[u8]) {
        self.total += chunk.len() as u64;
        self.bytes.extend(chunk);
        while self.bytes.len() > STDERR_KEEP_BYTES {
            self.bytes.pop_front();
        }
    }

    /// The newest stderr, cleaned: no control characters but newlines and
    /// tabs, at most [`STDERR_SHOW_BYTES`], trimmed. Empty when there was
    /// none.
    pub(crate) fn text(&self) -> String {
        let (a, b) = self.bytes.as_slices();
        let mut all = Vec::with_capacity(a.len() + b.len());
        all.extend_from_slice(a);
        all.extend_from_slice(b);
        let s = String::from_utf8_lossy(&all);
        let cleaned = clean(&s);
        let trimmed = cleaned.trim();
        if trimmed.len() <= STDERR_SHOW_BYTES {
            return trimmed.to_owned();
        }
        let mut start = trimmed.len() - STDERR_SHOW_BYTES;
        while !trimmed.is_char_boundary(start) {
            start += 1;
        }
        format!("…{}", &trimmed[start..])
    }
}

/// Drop escape sequences and control characters (but `\n` and `\t`), so
/// vendor text can't drive a terminal.
pub(crate) fn clean(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            // ESC [ … final byte, or ESC and one more.
            if chars.peek() == Some(&'[') {
                chars.next();
                for d in chars.by_ref() {
                    if ('@'..='~').contains(&d) {
                        break;
                    }
                }
            } else {
                chars.next();
            }
            continue;
        }
        if c == '\n' || c == '\t' || !c.is_control() {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_newest_bytes_cleaned() {
        let mut t = Tail::default();
        t.push(b"\x1b[31mred\x1b[0m and \x07bell\n");
        assert_eq!(t.text(), "red and bell");
        t.push(&vec![b'x'; STDERR_KEEP_BYTES * 2]);
        let s = t.text();
        assert!(s.starts_with('…') && s.len() <= STDERR_SHOW_BYTES + '…'.len_utf8(), "{}", s.len());
    }
}
