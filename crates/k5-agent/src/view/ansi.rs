//! Lines to terminal bytes, in the **16 ANSI colours only**: no 256-colour
//! or truecolor codes ever leave the pane, so it follows the terminal's
//! theme (Terminal and Glass, dark and light). **Never bold and dim
//! together**: when a style asks for both, bold is dropped.
//!
//! And the reverse direction's hygiene: text from the agent is printed as
//! text, never as terminal commands ([`clean`]).

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

/// The SGR foreground code of one of the 16 colours; anything else is the
/// terminal's default colour.
fn fg_code(c: Color) -> u8 {
    match c {
        Color::Black => 30,
        Color::Red => 31,
        Color::Green => 32,
        Color::Yellow => 33,
        Color::Blue => 34,
        Color::Magenta => 35,
        Color::Cyan => 36,
        Color::Gray => 37,
        Color::DarkGray => 90,
        Color::LightRed => 91,
        Color::LightGreen => 92,
        Color::LightYellow => 93,
        Color::LightBlue => 94,
        Color::LightMagenta => 95,
        Color::LightCyan => 96,
        Color::White => 97,
        // Reset, and every colour outside the 16 (never used by the pane).
        _ => 39,
    }
}

fn bg_code(c: Color) -> u8 {
    match fg_code(c) {
        39 => 49,
        n => n + 10,
    }
}

/// The SGR sequence for a style, from a reset.
pub fn sgr(style: Style) -> String {
    let mut codes: Vec<String> = vec!["0".into()];
    let m = style.add_modifier - style.sub_modifier;
    if m.contains(Modifier::DIM) {
        codes.push("2".into());
    } else if m.contains(Modifier::BOLD) {
        codes.push("1".into());
    }
    if m.contains(Modifier::ITALIC) {
        codes.push("3".into());
    }
    if m.contains(Modifier::UNDERLINED) {
        codes.push("4".into());
    }
    if m.contains(Modifier::REVERSED) {
        codes.push("7".into());
    }
    if let Some(fg) = style.fg {
        if fg != Color::Reset {
            codes.push(fg_code(fg).to_string());
        }
    }
    if let Some(bg) = style.bg {
        if bg != Color::Reset {
            codes.push(bg_code(bg).to_string());
        }
    }
    format!("\x1b[{}m", codes.join(";"))
}

pub const RESET: &str = "\x1b[0m";

/// A whole line for scrollback: its spans with their styles, then a reset.
/// The width is the terminal's business (it soft-wraps and re-wraps).
pub fn line(l: &Line<'_>) -> String {
    let mut out = String::new();
    for span in &l.spans {
        let style = l.style.patch(span.style);
        out.push_str(&sgr(style));
        out.push_str(&span.content);
    }
    out.push_str(RESET);
    out
}

/// Draw `lines` into a buffer `width` wide (cut to fit), and turn each row
/// into terminal bytes. For the live region only, which is redrawn whole.
pub fn live_rows(lines: &[Line<'_>], width: u16) -> Vec<String> {
    if lines.is_empty() || width == 0 {
        return lines.iter().map(|_| String::new()).collect();
    }
    let area = Rect::new(0, 0, width, lines.len() as u16);
    let mut buf = Buffer::empty(area);
    for (y, l) in lines.iter().enumerate() {
        buf.set_line(0, y as u16, l, width);
    }
    (0..area.height).map(|y| row(&buf, y, width)).collect()
}

fn row(buf: &Buffer, y: u16, width: u16) -> String {
    // Trailing default blanks are left off (the row was cleared first).
    let mut last = 0u16;
    for x in 0..width {
        let c = &buf[(x, y)];
        if c.symbol() != " " || c.bg != Color::Reset || c.modifier.contains(Modifier::REVERSED) {
            last = x + 1;
        }
    }
    let mut out = String::new();
    let mut current: Option<Style> = None;
    let mut skip = 0usize;
    for x in 0..last {
        if skip > 0 {
            skip -= 1;
            continue;
        }
        let c = &buf[(x, y)];
        let style = Style::default().fg(c.fg).bg(c.bg).add_modifier(c.modifier);
        if current != Some(style) {
            out.push_str(&sgr(style));
            current = Some(style);
        }
        let sym = c.symbol();
        out.push_str(sym);
        skip = Span::raw(sym).width().saturating_sub(1);
    }
    out.push_str(RESET);
    out
}

/// Agent text made safe to print: escape sequences and control characters
/// are removed (tabs and newlines kept), so nothing the agent writes can
/// move the cursor, retitle the window or change the terminal's modes.
pub fn clean(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => match chars.peek() {
                Some('[') => {
                    chars.next();
                    // CSI: parameters and intermediates, then a final byte.
                    for n in chars.by_ref() {
                        if ('\x40'..='\x7e').contains(&n) {
                            break;
                        }
                    }
                }
                Some(']') | Some('P') | Some('_') | Some('^') => {
                    chars.next();
                    // OSC / DCS / APC / PM: to BEL or ST.
                    while let Some(n) = chars.next() {
                        if n == '\x07' {
                            break;
                        }
                        if n == '\x1b' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                Some(_) => {
                    chars.next();
                }
                None => {}
            },
            '\n' | '\t' => out.push(c),
            '\r' => {}
            c if c.is_control() => {}
            // Bidi controls: text can't be reordered on screen.
            '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}' => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_sixteen_colours_are_ever_written() {
        let all = [
            Color::Reset, Color::Black, Color::Red, Color::Green, Color::Yellow, Color::Blue, Color::Magenta, Color::Cyan,
            Color::Gray, Color::DarkGray, Color::LightRed, Color::LightGreen, Color::LightYellow, Color::LightBlue,
            Color::LightMagenta, Color::LightCyan, Color::White, Color::Rgb(1, 2, 3), Color::Indexed(200),
        ];
        for c in all {
            let s = sgr(Style::default().fg(c).bg(c));
            assert!(!s.contains("38;") && !s.contains("48;"), "{c:?}: {s:?}");
            for code in s.trim_start_matches("\x1b[").trim_end_matches('m').split(';') {
                let n: u8 = code.parse().unwrap();
                assert!(matches!(n, 0..=7 | 30..=37 | 39 | 40..=47 | 49 | 90..=97 | 100..=107), "{c:?}: {n}");
            }
        }
    }

    #[test]
    fn bold_and_dim_are_never_together() {
        let s = sgr(Style::default().add_modifier(Modifier::BOLD | Modifier::DIM));
        assert_eq!(s, "\x1b[0;2m");
    }

    #[test]
    fn a_line_keeps_its_text_whole_whatever_the_width() {
        let l = Line::from(vec![Span::styled("· ", Style::default().add_modifier(Modifier::DIM)), Span::raw("x".repeat(500))]);
        let s = line(&l);
        assert!(s.contains(&"x".repeat(500)), "scrollback lines are never cut or padded");
    }

    #[test]
    fn live_rows_are_cut_to_the_width_and_wide_characters_counted_once() {
        let rows = live_rows(&[Line::raw("ab界cd"), Line::raw("0123456789")], 6);
        let plain = |s: &str| clean(s);
        assert_eq!(plain(&rows[0]), "ab界cd");
        assert_eq!(plain(&rows[1]), "012345");
    }

    #[test]
    fn agent_text_cannot_drive_the_terminal() {
        assert_eq!(clean("a\x1b[2Jb\x1b]0;title\x07c\x1b]8;;u\x1b\\d\re\x08f\tg\n"), "abcdef\tg\n");
        assert_eq!(clean("safe\u{202E}txt.exe\u{2066}x\u{2069}\u{200F}\u{200E}!"), "safetxt.exex!", "bidi controls stripped");
    }
}
