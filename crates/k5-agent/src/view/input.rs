//! The one input box. It always has the keyboard: nothing the pane shows or
//! receives ever takes or clears its text, except the person pressing
//! Enter.

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct InputBox {
    text: String,
    /// The cursor, as a byte offset at a char boundary.
    cursor: usize,
}

impl InputBox {
    #[cfg(test)]
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn insert(&mut self, s: &str) {
        self.text.insert_str(self.cursor, s);
        self.cursor += s.len();
    }

    pub fn backspace(&mut self) {
        if let Some((i, _)) = self.text[..self.cursor].char_indices().next_back() {
            self.text.replace_range(i..self.cursor, "");
            self.cursor = i;
        }
    }

    pub fn delete(&mut self) {
        if let Some(c) = self.text[self.cursor..].chars().next() {
            self.text.replace_range(self.cursor..self.cursor + c.len_utf8(), "");
        }
    }

    pub fn left(&mut self) {
        if let Some((i, _)) = self.text[..self.cursor].char_indices().next_back() {
            self.cursor = i;
        }
    }

    pub fn right(&mut self) {
        if let Some(c) = self.text[self.cursor..].chars().next() {
            self.cursor += c.len_utf8();
        }
    }

    pub fn home(&mut self) {
        self.cursor = self.text[..self.cursor].rfind('\n').map_or(0, |i| i + 1);
    }

    pub fn end(&mut self) {
        self.cursor = self.text[self.cursor..].find('\n').map_or(self.text.len(), |i| self.cursor + i);
    }

    /// Clear the line before the cursor (^U).
    pub fn kill_to_start(&mut self) {
        let start = self.text[..self.cursor].rfind('\n').map_or(0, |i| i + 1);
        self.text.replace_range(start..self.cursor, "");
        self.cursor = start;
    }

    /// Take the text (Enter).
    pub fn take(&mut self) -> String {
        self.cursor = 0;
        std::mem::take(&mut self.text)
    }

    /// The box's lines with a drawn cursor (the terminal's own cursor stays
    /// hidden, at the live region's corner), at most `max` lines: the last
    /// ones, where the cursor is.
    pub fn lines(&self, max: usize) -> Vec<Line<'static>> {
        let cursor_style = Style::default().add_modifier(Modifier::REVERSED);
        let mut out = Vec::new();
        let mut offset = 0usize;
        for (i, raw) in self.text.split('\n').enumerate() {
            let glyph = if i == 0 { "› " } else { "  " };
            let mut spans = vec![Span::raw(glyph)];
            let start = offset;
            let end = start + raw.len();
            if (start..=end).contains(&self.cursor) {
                let at = self.cursor - start;
                spans.push(Span::raw(raw[..at].to_owned()));
                let mut rest = raw[at..].chars();
                match rest.next() {
                    Some(c) => {
                        spans.push(Span::styled(c.to_string(), cursor_style));
                        spans.push(Span::raw(rest.as_str().to_owned()));
                    }
                    None => spans.push(Span::styled(" ", cursor_style)),
                }
            } else {
                spans.push(Span::raw(raw.to_owned()));
            }
            out.push(Line::from(spans));
            offset = end + 1;
        }
        let n = out.len();
        if n > max {
            out.drain(..n - max);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(l: &Line<'_>) -> String {
        l.spans.iter().map(|s| s.content.as_ref()).collect()
    }

    #[test]
    fn editing_keeps_the_text_and_the_cursor_together() {
        let mut b = InputBox::default();
        b.insert("hellø");
        b.left();
        b.backspace();
        assert_eq!(b.text(), "helø");
        b.home();
        b.insert(">");
        b.end();
        b.insert("!");
        assert_eq!(b.text(), ">helø!");
        assert_eq!(plain(&b.lines(3)[0]), "› >helø! ");
        assert_eq!(b.take(), ">helø!");
        assert!(b.is_empty());
    }

    #[test]
    fn a_long_box_shows_its_last_lines() {
        let mut b = InputBox::default();
        b.insert("a\nb\nc\nd");
        let l = b.lines(2);
        assert_eq!(l.iter().map(plain).collect::<Vec<_>>(), vec!["  c", "  d "]);
    }
}
