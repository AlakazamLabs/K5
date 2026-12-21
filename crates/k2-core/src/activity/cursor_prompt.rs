//! cursor-agent's questions, as Cursor CLI 2026.12.15 draws them.
//!
//! A question takes the place of its input box: a line, what it is about,
//! the question, then its choices, one a row, each with its key and the
//! highlighted one behind an arrow. Enter picks that one, and it is the one
//! that says yes:
//!
//! ```text
//!  Run this MCP tool?
//!   → Run (once) (y)
//!     Allowlist MCP Tool (tab)
//!     Skip (esc or n)
//! ```
//!
//! So such a list is a question whatever it asks. Its input line is another
//! arrow, on its own between blank rows or half blocks, and never there while
//! it asks: what stands over one is the transcript, whatever that quotes.
//!
//! In a narrow window rows break anywhere, and in a low one the question has
//! scrolled away. Two choices with the highlighted one, or the one that takes
//! Esc, are enough. With neither on the screen (a window two rows high)
//! nothing tells the last choice from any text in brackets, and it isn't one.

use super::{bare, ScreenSays, View, FOOTER_ROWS};

/// What it asks, lowercased.
const QUESTIONS: &[&str] = &[
    "run this command?",
    "run this command outside the sandbox?",
    "not in allowlist:",
    "run this mcp tool?",
    "write to this file?",
    "delete this file?",
    "read this file?",
    "proceed with this edit?",
    "allow this web search?",
    "allow this web fetch?",
];

/// Under a question of [`QUESTIONS`].
const FOOT: &[&str] = &["waiting for approval", "(esc or n", "press the key shown"];

/// At the bottom of its other dialogs: one with lettered choices, a form,
/// and its password box.
const DIALOGS: &[&str] = &["enter to select, or press the key shown", "enter next/submit", "press enter to submit, escape to cancel"];

/// Its empty input line, while what is typed there answers something.
const ANSWERS_THERE: &[&str] = &[
    "→ waiting for decision (y",
    "→ approve mode switch (y",
    "→ answer questions (enter",
    "→ tell the agent what to do instead (enter",
    "→ describe how to revise the plan (enter",
    "→ edit the image prompt, then press enter",
];

/// The keys a choice names.
const KEYS: &[&str] = &["y", "n", "p", "a", "esc", "tab", "shift+tab", "enter"];

/// Rows under the last choice, at most: which approval this is, and the
/// model and folder, in a window where each breaks in two.
const BELOW: usize = 6;

/// `own`: Cursor runs there. Elsewhere (a shell a person started it from)
/// only a question it asks, or a list with its highlighted choice, is one.
pub(super) fn read(v: &View<'_>, own: bool) -> ScreenSays {
    let has = |text: &str, words: &[&str]| words.iter().any(|w| text.contains(w));
    let (input, rows) = match input_line(v.rows) {
        Some((at, end)) => (joined(&v.rows[at..end], usize::MAX), &v.rows[end..]),
        None => (String::new(), v.rows),
    };
    let foot = joined(rows, FOOTER_ROWS);
    let list = choices(rows);
    let asks = has(&joined(rows, usize::MAX), QUESTIONS) && has(&foot, FOOT)
        || list.highlighted && list.known >= 2
        || own && (list.takes_esc || has(&foot, DIALOGS) || has(&input, ANSWERS_THERE));
    if asks { ScreenSays::Prompt } else { ScreenSays::Unknown }
}

/// Its lowest input line, rows `from..to`: an arrow with nothing beside it,
/// in half blocks, in a box (its review of changes), or between blank rows.
fn input_line(rows: &[String]) -> Option<(usize, usize)> {
    let edge = |r: &String, marks: &[char]| r.trim().chars().next().is_some_and(|c| marks.contains(&c));
    let blank = |r: &String| r.trim().is_empty();
    (0..rows.len()).rev().find_map(|at| {
        if !bare(&rows[at]).starts_with('→') {
            return None;
        }
        let boxed = edge(&rows[at], &['│', '┃']);
        let over = at.checked_sub(1).map(|i| &rows[i]);
        let starts = over.is_none_or(|r| if boxed { edge(r, &['┌', '╭']) } else { blank(r) || edge(r, &['▄']) });
        let ends = |r: &String| if boxed { edge(r, &['└', '╰']) } else { blank(r) || edge(r, &['▀']) };
        let to = rows[at..].iter().position(ends).map_or(rows.len(), |n| at + n + 1);
        let closed = !boxed || rows[at..to].last().is_some_and(ends);
        // The choices of a question can stand on their own too.
        let list = choices(&rows[at..to]);
        (starts && closed && list.known < 2 && !list.takes_esc).then_some((at, to))
    })
}

/// The last `most` rows that aren't blank, as one text: lowercased, with
/// single spaces.
fn joined(rows: &[String], most: usize) -> String {
    let mut last: Vec<&str> = rows.iter().rev().map(|r| bare(r)).filter(|r| !r.is_empty()).take(most).collect();
    last.reverse();
    last.join(" ").split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// The choices at the bottom of the screen.
#[derive(Default)]
struct Choices {
    known: usize,
    highlighted: bool,
    /// One takes Esc and another key, as no prose names a key.
    takes_esc: bool,
}

/// The lowest rows without a blank one between them that end in a key.
fn choices(rows: &[String]) -> Choices {
    let mut below = 0;
    for block in rows.rsplit(|r| bare(r).is_empty()).filter(|b| !b.is_empty()) {
        let (list, under) = list_in(block);
        if list.known > 0 {
            return if below + under <= BELOW { list } else { Choices::default() };
        }
        below += block.len();
    }
    Choices::default()
}

/// The choices in `block`, and how many rows stand under the last one. A
/// choice ends its row with its key, after a space (`Skip (esc or n)`);
/// `O(n)`, `(a) first` and `Model (loading)` are none.
fn list_in(block: &[String]) -> (Choices, usize) {
    let (mut text, mut rows) = (String::new(), Vec::new());
    for r in block {
        if !text.is_empty() {
            text.push(' ');
        }
        let from = text.len();
        text.push_str(&joined(std::slice::from_ref(r), 1));
        rows.push((from, text.len()));
    }
    let mut list = Choices::default();
    let (mut last, mut arrow) = (0, None);
    for (n, &(from, to)) in rows.iter().enumerate() {
        if text[from..to].starts_with('→') {
            arrow = Some(from);
        }
        // Its key may have begun on the row above.
        let Some(open) = text[..to].strip_suffix(')').and_then(|t| t.rfind('(')) else { continue };
        let keys: Vec<&str> = text[open + 1..to - 1].split(" or ").map(str::trim).collect();
        if !keys.iter().all(|k| KEYS.contains(k)) || !(open == 0 || text[..open].ends_with(' ')) {
            continue;
        }
        list.known += 1;
        list.highlighted |= arrow.is_some_and(|a| a < open);
        list.takes_esc |= keys.len() > 1 && keys.contains(&"esc");
        last = n + 1;
    }
    let under = block.len() - last;
    (list, under)
}

#[cfg(test)]
#[path = "cursor_prompt_tests.rs"]
mod tests;
