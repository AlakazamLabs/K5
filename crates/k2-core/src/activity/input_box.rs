//! Is this the agent's own input box, where the CLI draws it (0.47.7)?
//!
//! "The input box is there" ends a wait on a person and lets a held message
//! be typed. Taken for granted where there is none, it hides a prompt and
//! types into it. So a row between two lines, or one that starts with `›`,
//! is an input box only where something says that it is the CLI's own, with
//! nothing under it that asks. In doubt it is none.
//!
//! - **Claude Code** draws its box in a way none of its menus is drawn
//!   ([`claudes`]). What stands under it doesn't matter then: a person's own
//!   status line can say anything, `1. Yes` too.
//! - **Gemini** frames its box with blocks.
//! - **Codex**, and a Claude Code that draws its box another way, need their
//!   footer. It isn't counted in rows: Claude lists its running agents under
//!   its box, as many as there are.

use super::prompt_screen::{after_glyph, bare, is_numbered, is_rule};

/// Words only the footers under an input box have.
const FOOTER: &[&str] = &[
    "⏵⏵",
    "⏸",
    "? for shortcuts",
    "shift+tab",
    "for agents",
    "esc to interrupt",
    "background task",
    "/effort",
    "context left",
    "to manage",
    "paste again to expand",
    "tab to queue",
];

/// Rows under a box that are neither its footer nor an agent: a person's own
/// status line. More than these, and the box is an old one above something
/// else.
const PLAIN_ROWS: usize = 3;

/// A draft this tall fills the screen down to its last row, with no room for
/// the footer. No menu without a blank row in it is.
const TALL_DRAFT: usize = 7;

/// The glyph a highlighted choice starts with.
const CURSORS: &[char] = &['❯', '›', '>', '▸', '→'];

/// Claude Code's own input box, the lowest on the screen: its first row and
/// its closing line. The line over it starts in the first column, so does
/// its `❯`, and after that comes a no-break space (cut off with the row's
/// end when the box is empty). Its menus indent their `❯`, put a plain space
/// after it, and never stand right under a line; a message in the transcript
/// has a plain space too.
///
/// Claude indents all it draws under its box by two: the status line, its
/// mode, its agents. A question under an old box doesn't keep to that, or
/// says how to answer. What an agent in its list works on says nothing: that
/// can be "wait for the tests to continue" ([`listed`]).
pub(super) fn claudes(rows: &[String]) -> Option<(usize, usize)> {
    let from = (1..rows.len()).rev().find(|&i| claudes_at(rows, i))?;
    let close = (from + 1..rows.len()).find(|&i| line(&rows[i]))?;
    let below = &rows[close + 1..];
    let indented = |r: &String| r.starts_with("  ") || r.trim().is_empty();
    let agents = listed(below);
    let quiet = |(i, r): (usize, &String)| indented(r) && (agents.contains(&i) || !answers(r));
    (keys_opened(below) || below.iter().enumerate().all(quiet)).then_some((from, close))
}

/// The agents Claude Code lists `below` its box, by where and how it draws
/// them: next after the row with its mode comes `⏺ main`, and right under that
/// one row each: its mark, its name, two spaces, its task. Anything else ends
/// the list or is none, and is read like any other row; in doubt a message
/// waits.
fn listed(below: &[String]) -> std::ops::Range<usize> {
    let main = |r: &String| r.strip_prefix("  ⏺ main").is_some_and(|t| t.trim().is_empty() || t.starts_with("  "));
    let placed = |i: usize| below[..i].iter().rfind(|r| !r.trim().is_empty()).is_some_and(|r| footer(r));
    let Some(head) = (0..below.len()).find(|&i| main(&below[i])).filter(|&i| placed(i)) else { return 0..0 };
    let one = |r: &&String| {
        let named = r.strip_prefix("  ").and_then(|t| t.strip_prefix(['◯', '○', '◉', '⏺'])).and_then(|t| t.strip_prefix(' '));
        named.and_then(|t| t.split_once("  ")).is_some_and(|(name, _)| !name.trim().is_empty() && !is_numbered(name))
    };
    head + 1..head + 1 + below[head + 1..].iter().take_while(one).count()
}

/// Does Claude Code itself ask here, in its box's place? Its question is the
/// last thing on the screen, under a line from the first column on, with a
/// choice highlighted, and none of its boxes is below it. A picture of one (a
/// document, a log, a message that imitates it) stands in the transcript, over
/// the box.
pub(super) fn claude_asks(rows: &[String]) -> bool {
    let from = |i: usize| (i + 1..rows.len()).find(|&j| line(&rows[j]));
    let choice = |i: usize| !claudes_at(rows, i) && after_glyph(&rows[i], &['❯']).is_some_and(|t| !t.is_empty());
    let Some(at) = (0..rows.len()).rev().find(|&i| choice(i)) else { return false };
    let old = (1..rows.len()).rev().find(|&i| claudes_at(rows, i)).and_then(from);
    let top = |r: &String| line(r) || r.starts_with('╭');
    old.is_none_or(|close| close < at) && rows[old.map_or(0, |c| c + 1)..at].iter().any(top)
}

/// Is row `i` the first one of a box that Claude Code draws?
pub(super) fn claudes_at(rows: &[String], i: usize) -> bool {
    let glyph = |r: &String| r.strip_prefix('❯').is_some_and(|t| t.starts_with('\u{a0}') || t.trim().is_empty());
    i > 0 && line(&rows[i - 1]) && glyph(&rows[i])
}

/// A line from the first column on.
fn line(row: &str) -> bool {
    is_rule(row) && !row.starts_with(char::is_whitespace)
}

/// Claude's list of keys, opened with `?`, takes the footer's place.
fn keys_opened(below: &[String]) -> bool {
    below.iter().find(|r| !r.trim().is_empty()).is_some_and(|r| bare(r).starts_with("! for"))
}

/// Does this row say how to answer a question?
fn answers(row: &str) -> bool {
    let l = row.to_lowercase();
    ["to confirm", "to select", "to cancel", "to navigate", "to continue", "to exit", "to amend", "to go back", "to submit"].iter().any(|w| l.contains(w))
}

/// Does the box whose first row is `from` stand where its CLI draws it?
/// `rows` ends with the last row that isn't blank.
pub(super) fn stands(rows: &[String], from: usize) -> bool {
    if from >= rows.len() {
        return false;
    }
    let ruled = from > 0 && is_rule(&rows[from - 1]);
    if !ruled && bare(&rows[from]).starts_with('›') {
        return codex(rows, from);
    }
    let Some(close) = (from + 1..rows.len()).find(|&i| is_rule(&rows[i])).filter(|_| ruled) else { return false };
    if keys_opened(&rows[close + 1..]) {
        return true;
    }
    let below: Vec<&String> = rows[close + 1..].iter().filter(|r| !r.trim().is_empty()).collect();
    if below.iter().any(|r| asks(r)) || below.iter().filter(|r| !footer(r) && !agent(r)).count() > PLAIN_ROWS {
        return false;
    }
    // Gemini's box is drawn with blocks no prompt has. Its footer is free,
    // and a person can turn it off; the frame of a dialog isn't one.
    let blocks = |r: &String| r.trim().starts_with(['▀', '▄']);
    if blocks(&rows[from - 1]) && blocks(&rows[close]) {
        !below.iter().any(|r| r.trim_start().starts_with(['╭', '│', '┌']))
    } else {
        below.iter().any(|r| footer(r))
    }
}

/// Codex: its input line has no lines around it. A free row is over it, and
/// under its draft the row with the model, its keys, or nothing.
fn codex(rows: &[String], from: usize) -> bool {
    if from > 0 && !free(&rows[from - 1]) {
        return false;
    }
    let draft = rows[from..].iter().position(|r| free(r)).map_or(rows.len(), |n| from + n);
    let below: Vec<&String> = rows[draft..].iter().filter(|r| !free(r)).collect();
    if below.is_empty() {
        // With a draft in its box Codex can have nothing to show under it.
        let typed = rows[from..draft].iter().all(|r| !choice(after_glyph(r, CURSORS).unwrap_or(bare(r))) && !answers(r));
        return (typed && bare(&rows[from]).chars().nth(1).is_some()) || (draft - from >= TALL_DRAFT && !rows[from + 1..draft].iter().any(|r| asks(r)));
    }
    let own = below.first().is_some_and(|r| r.contains(" · ") || footer(r));
    own && !below.iter().any(|r| asks(r)) && below.len() <= 2 * PLAIN_ROWS
}

/// A blank row, or one of the stars Codex draws on its start screen.
fn free(row: &str) -> bool {
    row.chars().all(|c| c.is_whitespace() || ('\u{2800}'..='\u{28ff}').contains(&c))
}

/// One of those words, or a row at the right edge with the mode and model
/// (Antigravity, Claude).
fn footer(row: &str) -> bool {
    let l = row.to_lowercase();
    FOOTER.iter().any(|w| l.contains(w)) || (row.starts_with("              ") && row.contains(" · "))
}

/// A row of Claude Code's list of running agents.
fn agent(row: &str) -> bool {
    after_glyph(row, &['⏺', '◯', '○', '◉', '↑', '↓']).is_some_and(|t| !is_numbered(t))
}

/// Does this row ask, or say how to answer?
fn asks(row: &str) -> bool {
    let t = bare(row);
    let picked = after_glyph(row, CURSORS);
    picked.is_some_and(|c| !c.is_empty()) || choice(picked.unwrap_or(t)) || choice(t) || (!footer(row) && keys(t))
}

/// Can `t` be a question, or one of its options?
fn choice(t: &str) -> bool {
    let l = t.to_lowercase();
    is_numbered(t) || l == "no" || l.starts_with("yes") || l.starts_with("no,") || t.ends_with('?')
}

/// Key hints: `enter confirm · esc skip`, `Press enter to confirm`.
fn keys(t: &str) -> bool {
    let l = t.to_lowercase();
    ["to confirm", "to select", "to cancel", "to navigate", "to continue"].iter().any(|w| l.contains(w))
        || l.split(['·', '│', '|']).map(str::trim).any(|p| ["enter", "esc", "tab", "space", "↑/↓"].iter().any(|k| p.starts_with(k)))
}

#[cfg(test)]
#[path = "input_box_tests.rs"]
mod tests;
