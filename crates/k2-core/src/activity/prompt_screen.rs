//! Is a prompt open on this agent CLI's screen? (0.47.5)
//!
//! A CLI's permission prompt or question menu takes the place of its input
//! box: an Enter then picks the highlighted option, and a key can be an
//! answer (or stop the countdown after which the prompt denies by itself).
//! [`read`] reads the rows of the terminal's grid, bottom first, for the
//! harness that runs in it:
//!
//! - [`ScreenSays::Prompt`]: its menu is the last thing on the screen: the
//!   row with the menu's cursor, and either the menu's key hints below it
//!   or a numbered list around it; or one of the questions the CLI asks
//!   before it starts ([`super::start_prompt`]: sign in, update now, …).
//! - [`ScreenSays::InputBox`]: its input box is the last thing on the
//!   screen, so whatever a transcript above it quotes, nothing is open.
//! - [`ScreenSays::Unknown`]: neither is recognised (another view, a
//!   harness with no reader here). The activity row decides then.
//!
//! Pure: rows in, a word out. The words and glyphs are from each CLI's
//! current build (Claude Code 2.1.346, Codex 0.171, Gemini CLI 0.70,
//! Antigravity, Grok Build 1.0.106, Cursor CLI 2026.12.15) and the 2026-07 terminal studies.

use super::{input_box, start_prompt};

#[path = "cursor_prompt.rs"]
mod cursor_prompt;

/// What the bottom of a screen shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenSays {
    /// A prompt or menu is open.
    Prompt,
    /// The input box, rows `from..to` of the screen.
    InputBox { from: usize, to: usize },
    /// Can't tell.
    Unknown,
}

/// Rows read, counted up from the last row that isn't blank.
const WINDOW_ROWS: usize = 40;

/// A menu's key hints sit in this many of the last rows that aren't blank.
const FOOTER_ROWS: usize = 4;

/// The menu's key hints, lowercased, as the CLIs print them.
const MENU_HINTS: &[&str] = &[
    // Claude Code
    "enter to select",
    "enter to confirm",
    "esc to cancel",
    "esc to exit",
    "tab to amend",
    "ready to submit your answers",
    // Codex
    "enter to continue",
    "enter to submit",
    "to submit answer",
    "esc to go back",
    // Gemini CLI, Antigravity
    "to navigate",
    // Hermes
    "to select, enter",
];

/// Read `rows` (the visible grid, top first) as `harness`'s screen:
/// `claude`, `codex`, `gemini`, `agy`, `grok`, `cursor`, `hermes`. A shell
/// (a person may have started any agent in it) is read as each; another
/// program as each but what is known by its words alone.
pub fn read(harness: &str, rows: &[String]) -> ScreenSays {
    let end = rows.iter().rposition(|r| !r.trim().is_empty()).map_or(0, |i| i + 1);
    let from = end.saturating_sub(WINDOW_ROWS);
    let view = View { rows: &rows[from..end], offset: from };
    // Claude's own box comes first: what stands over it is the transcript,
    // whatever it quotes, and what stands under it a status line.
    if let Some((from, to)) = (harness == "claude").then(|| input_box::claudes(view.rows)).flatten() {
        return ScreenSays::InputBox { from: view.offset + from, to: view.offset + to };
    }
    let shell = SHELLS.contains(&harness);
    let asks = match harness {
        h if KNOWN.contains(&h) => start_prompt::read(h, rows),
        _ if shell => start_prompt::read_any(rows),
        _ => start_prompt::read_any_menu(rows),
    };
    if asks.is_some() {
        return ScreenSays::Prompt;
    }
    match harness {
        "claude" => claude(&view),
        "codex" => codex(&view),
        "gemini" => gemini(&view),
        // Its other menus and lists, by their key hints over the row with
        // its mode and model.
        "agy" => match antigravity(&view) {
            ScreenSays::Unknown if start_prompt::hints_answer(view.rows, 1) => ScreenSays::Prompt,
            says => says,
        },
        "grok" => grok(&view),
        // Its sign-in's QR code, on a terminal too short for the words.
        "cursor" | "cursor-agent" if view.rows.iter().rev().take(8).filter(|r| start_prompt::is_qr(r)).count() == 8 => ScreenSays::Prompt,
        "cursor" | "cursor-agent" => cursor_prompt::read(&view, true),
        "hermes" => hermes(&view),
        "pi" => ScreenSays::Unknown,
        _ => any(&view, shell),
    }
}

/// Does the CLI itself ask on this screen, which [`read`] calls a prompt? For
/// whoever says so to a person: a message is held in doubt, a person is not
/// called for a picture of a question.
pub fn asks_in_place(harness: &str, rows: &[String]) -> bool {
    let end = rows.iter().rposition(|r| !r.trim().is_empty()).map_or(0, |i| i + 1);
    let from = end.saturating_sub(WINDOW_ROWS);
    let own = || harness != "claude" || start_prompt::read(harness, rows).is_some() || input_box::claude_asks(&rows[from..end]);
    read(harness, rows) == ScreenSays::Prompt && own()
}

/// Is `harness` a CLI whose questions are read by its own words and shapes? A
/// shell isn't, nor a program K5 can't name.
pub fn reads_questions(harness: &str) -> bool {
    harness != "pi" && KNOWN.contains(&harness)
}

/// Is `harness`'s input box known (in its builds so far)? Then a new
/// session's screen that says neither ([`ScreenSays::Unknown`]) can be a
/// question K2 doesn't know, where a typed text is a key and its Enter an
/// answer. A shell has none, nor a program K2 can't name: any agent may run
/// there.
pub fn reads_input_box(harness: &str) -> bool {
    matches!(harness, "claude" | "codex" | "gemini" | "agy")
}

/// The CLIs that have a reader of their own.
const KNOWN: &[&str] = &["claude", "codex", "gemini", "agy", "grok", "cursor", "cursor-agent", "hermes", "pi"];

/// Does a menu have the bottom of this screen, whatever program drew it: key
/// hints in which Enter answers, or a highlighted option in a numbered list?
/// Only there: what an agent wrote further up, or a list in its text, is none.
pub fn menu_at_the_bottom(rows: &[String]) -> bool {
    const CURSOR: &[char] = &['❯', '›', '●', '→'];
    let end = rows.iter().rposition(|r| !r.trim().is_empty()).map_or(0, |i| i + 1);
    let from = end.saturating_sub(WINDOW_ROWS);
    let v = View { rows: &rows[from..end], offset: from };
    start_prompt::hints_answer(v.rows, 1) || v.cursor_row(0, CURSOR).is_some_and(|at| v.numbered_list_at(at, 0, CURSOR))
}

/// Programs a person starts an agent from.
const SHELLS: &[&str] = &["shell", "sh", "bash", "zsh", "fish", "dash", "ksh", "nu", "pwsh", "powershell", "tmux"];

/// Which prompt is open on a screen that shows one: the same for as long as
/// it stands there (its highlight moved, its rows broken anew in a window
/// resized), another for another question or command. Never 0.
pub fn prompt_key(rows: &[String]) -> u64 {
    const CURSORS: &[char] = &['❯', '›', '●', '>', '▸', '→'];
    let end = rows.iter().rposition(|r| !r.trim().is_empty()).map_or(0, |i| i + 1);
    let rows = &rows[end.saturating_sub(WINDOW_ROWS)..end];
    if let Some(block) = barred(rows) {
        // Grok's: over its block stands a clock that runs, and in its choices
        // the mark moves and an answer is typed.
        let choices = block.iter().position(|r| ["(●)", "(○)"].iter().any(|m| r.contains(m))).unwrap_or(block.len());
        return key_of(block[..choices].iter().flat_map(|r| r.chars()));
    }
    let option = |r: &String| after_glyph(r, CURSORS).unwrap_or_else(|| bare(r)).to_string();
    // What is asked stands over its first option (or its highlighted one).
    let first = |r: &String| is_numbered(&option(r)) && option(r).starts_with(['1']) && !option(r)[1..].starts_with(|c: char| c.is_ascii_digit());
    let to = rows.iter().rposition(first).or_else(|| rows.iter().rposition(|r| after_glyph(r, CURSORS).is_some())).unwrap_or(rows.len());
    let from = rows[..to].iter().rposition(|r| is_rule(r)).map_or(0, |i| i + 1);
    key_of(rows[from..to].iter().flat_map(|r| r.chars()))
}

/// FNV-1a: it is kept across a restart, so it must never depend on the build.
/// Spaces and box sides come and go with the width.
fn key_of(text: impl Iterator<Item = char>) -> u64 {
    let text = text.filter(|c| !c.is_whitespace() && !matches!(c, '│' | '┃' | '|'));
    let hash = text.fold(0xcbf2_9ce4_8422_2325_u64, |h, c| (h ^ u64::from(u32::from(c))).wrapping_mul(0x0100_0000_01b3));
    hash.max(1)
}

/// The last rows that stand behind a heavy bar (`┃`), as Grok draws what it
/// asks, with at most its key hints under them.
fn barred(rows: &[String]) -> Option<&[String]> {
    let bar = |r: &String| r.trim_start().starts_with('┃');
    let last = rows.iter().rposition(bar)?;
    let under = rows[last + 1..].iter().filter(|r| !r.trim().is_empty()).count();
    let from = rows[..last].iter().rposition(|r| !bar(r)).map_or(0, |i| i + 1);
    (under <= 2 && last > from).then(|| &rows[from..=last])
}

/// A harness K2 can't name: a prompt any reader sees is one, and nothing
/// else says anything.
fn any(v: &View<'_>, shell: bool) -> ScreenSays {
    let grok = if shell { grok(v) } else { ScreenSays::Unknown };
    let said = [claude(v), codex(v), gemini(v), antigravity(v), hermes(v)];
    if grok == ScreenSays::Prompt || cursor_prompt::read(v, false) == ScreenSays::Prompt || said.contains(&ScreenSays::Prompt) && menu_is_last(v) {
        return ScreenSays::Prompt;
    }
    // Whose input box that would be nobody can say: a shell's own prompt
    // looks like one.
    ScreenSays::Unknown
}

/// Is the last row a menu's own: its key hints, an option, the box around
/// it, Antigravity's mode and model? A file that shows a menu, or a program
/// that has ended, has another.
fn menu_is_last(v: &View<'_>) -> bool {
    let Some(row) = v.rows.iter().rfind(|r| !r.trim().is_empty()) else { return false };
    let (t, l) = (bare(row), row.to_lowercase());
    is_rule(row)
        || is_numbered(t)
        || after_glyph(row, &['❯', '›', '●', '▸']).is_some_and(|t| !t.is_empty())
        || start_prompt::is_key_hints(row)
        || MENU_HINTS.iter().any(|h| l.contains(h))
        || l.contains("waiting for user confirmation")
        || row.starts_with("              ") && t.contains(" · ")
}

struct View<'a> {
    rows: &'a [String],
    offset: usize,
}

impl View<'_> {
    /// The input box, if it stands where its CLI draws it.
    fn input(&self, from: usize, to: usize) -> ScreenSays {
        if !input_box::stands(self.rows, from) {
            return ScreenSays::Unknown;
        }
        ScreenSays::InputBox { from: self.offset + from, to: self.offset + to }
    }

    /// The last row that isn't blank, without the box around it.
    fn last_row(&self) -> Option<&str> {
        self.rows.iter().map(|r| bare(r)).rfind(|r| !r.is_empty())
    }

    /// Does any of the last [`FOOTER_ROWS`] rows that aren't blank, at or
    /// after `from`, hold one of `words`?
    fn foot_says(&self, from: usize, words: &[&str]) -> bool {
        self.rows[from..]
            .iter()
            .rev()
            .filter(|r| !r.trim().is_empty())
            .take(FOOTER_ROWS)
            .any(|r| {
                let l = r.to_lowercase();
                words.iter().any(|w| l.contains(w))
            })
    }

    /// Does any row at or after `from` hold one of `words`?
    fn says(&self, from: usize, words: &[&str]) -> bool {
        self.rows[from..].iter().any(|r| {
            let l = r.to_lowercase();
            words.iter().any(|w| l.contains(w))
        })
    }

    /// The last row at or after `from` that starts with one of `glyphs`
    /// and has text after it (a menu's highlighted option).
    fn cursor_row(&self, from: usize, glyphs: &[char]) -> Option<usize> {
        (from..self.rows.len()).rev().find(|&i| after_glyph(&self.rows[i], glyphs).is_some_and(|t| !t.is_empty()))
    }

    /// A numbered list whose highlighted option is row `at`, with its last
    /// option among the last rows of the screen (nothing but key hints and
    /// an option's own explanation can follow it).
    fn numbered_list_at(&self, at: usize, from: usize, glyphs: &[char]) -> bool {
        if !after_glyph(&self.rows[at], glyphs).is_some_and(is_numbered) {
            return false;
        }
        let other = |i: usize| i != at && is_numbered(bare(&self.rows[i]));
        let lo = at.saturating_sub(16).max(from);
        let hi = (at + 24).min(self.rows.len());
        let Some(last) = (lo..hi).rev().find(|&i| other(i)) else { return false };
        self.rows[last.max(at) + 1..].iter().filter(|r| !bare(r).is_empty()).count() <= 4
    }
}

/// A row without the sides of a box drawn around it.
pub(super) fn bare(row: &str) -> &str {
    row.trim().trim_matches(|c: char| matches!(c, '│' | '┃' | '|')).trim()
}

/// The text after a row's leading glyph, when it starts with one.
pub(super) fn after_glyph<'a>(row: &'a str, glyphs: &[char]) -> Option<&'a str> {
    let t = bare(row);
    let first = t.chars().next()?;
    glyphs.contains(&first).then(|| t[first.len_utf8()..].trim())
}

/// `1. Yes`, `12) No`.
pub(super) fn is_numbered(t: &str) -> bool {
    let digits = t.bytes().take_while(u8::is_ascii_digit).count();
    (1..=2).contains(&digits) && t[digits..].starts_with(['.', ')']) && t[digits + 1..].starts_with(' ')
}

/// A line drawn across the screen: an input box's edge.
pub(super) fn is_rule(row: &str) -> bool {
    let t = row.trim();
    let line = |c: char| matches!(c, '─' | '━' | '▀' | '▄' | '═');
    let edge = |c: char| matches!(c, '╭' | '╰' | '┌' | '└' | '├');
    let mut chars = t.chars();
    let first = chars.next();
    let starts = match first {
        Some(c) if line(c) => true,
        Some(c) if edge(c) => chars.next().is_some_and(line),
        _ => false,
    };
    starts && t.chars().filter(|c| line(*c)).count() >= 8
}

/// The lowest input box drawn between two lines: a line, a row that starts
/// with one of `glyphs` (its first row), then more rows, then a line.
fn ruled_input(v: &View<'_>, glyphs: &[char]) -> Option<(usize, usize)> {
    (1..v.rows.len()).rev().find_map(|i| {
        let starts = is_rule(&v.rows[i - 1]) && bare(&v.rows[i]).starts_with(|c: char| glyphs.contains(&c));
        if !starts {
            return None;
        }
        (i + 1..v.rows.len()).find(|&j| is_rule(&v.rows[j])).map(|close| (i, close))
    })
}

/// Claude Code: the cursor is `❯`; the prompt replaces the input box,
/// which is a `❯` (older: `>`) row between two lines.
fn claude(v: &View<'_>) -> ScreenSays {
    if let Some((from, to)) = input_box::claudes(v.rows) {
        return ScreenSays::InputBox { from: v.offset + from, to: v.offset + to };
    }
    const CURSOR: &[char] = &['❯'];
    // A box that isn't the input box may be a prompt's own.
    // Claude's own way to draw it has been judged above.
    let input = ruled_input(v, &['❯', '>']).filter(|&(from, _)| !input_box::claudes_at(v.rows, from) && input_box::stands(v.rows, from));
    let from = input.map_or(0, |(_, to)| to);
    if let Some(at) = v.cursor_row(from, CURSOR) {
        if v.foot_says(at, MENU_HINTS) || v.numbered_list_at(at, from, CURSOR) {
            return ScreenSays::Prompt;
        }
    }
    // Its notes after signing in: any Enter goes on.
    if input.is_none() && v.last_row().is_some_and(|r| r.to_lowercase().starts_with("press enter to continue")) {
        return ScreenSays::Prompt;
    }
    input.map_or(ScreenSays::Unknown, |(a, b)| v.input(a, b))
}

/// Codex: the cursor is `›`, which also starts its input line, so a menu
/// needs its numbered options and its key hints.
fn codex(v: &View<'_>) -> ScreenSays {
    const CURSOR: &[char] = &['›'];
    let Some(at) = v.cursor_row(0, CURSOR) else { return ScreenSays::Unknown };
    if v.numbered_list_at(at, 0, CURSOR) && v.foot_says(at, MENU_HINTS) {
        return ScreenSays::Prompt;
    }
    // 0.177 writes its hints as `enter confirm · esc skip`, under menus and
    // lists alike; its input box's footer never offers Enter.
    if start_prompt::hints_answer(v.rows, 0) {
        return ScreenSays::Prompt;
    }
    // The input line is the last `›` row, near the bottom, with a blank row
    // (or the start screen's stars) over it: in a list another line is.
    let free = |r: &String| r.chars().all(|c| c.is_whitespace() || ('\u{2800}'..='\u{28ff}').contains(&c));
    let over = at == 0 || free(&v.rows[at - 1]);
    // Its draft goes on to the next blank row, however long it is.
    let draft = v.rows[at..].iter().position(|r| r.trim().is_empty()).map_or(v.rows.len(), |n| at + n);
    let below = v.rows[draft..].iter().filter(|r| !r.trim().is_empty()).count();
    let offers_enter = v.rows[at + 1..].iter().any(|r| {
        let l = bare(r).to_lowercase();
        l.split('·').map(str::trim).any(|p| ["enter", "press enter"].iter().any(|k| p.strip_prefix(k).is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))))
    });
    // `› 1. Update now` is a menu whose other rows aren't drawn yet, unless
    // the row with the model is under it: then it is a numbered draft.
    let numbered = after_glyph(&v.rows[at], CURSOR).is_some_and(is_numbered);
    let model = v.rows[draft..].iter().any(|r| r.contains(" · ") && !start_prompt::is_key_hints(r));
    if over && (!numbered || model) && below <= 10 && !offers_enter && !v.foot_says(at, MENU_HINTS) {
        v.input(at, v.rows.len())
    } else {
        ScreenSays::Unknown
    }
}

/// Gemini CLI: a radio list (`● 1. Allow once`) under "Action Required",
/// in a box; its input box is gone or above it meanwhile.
fn gemini(v: &View<'_>) -> ScreenSays {
    const CURSOR: &[char] = &['●'];
    // `*` while it approves by itself. Not `!`: there a text is a command
    // its shell runs.
    let typed = (0..v.rows.len()).rev().find(|&i| {
        let t = bare(&v.rows[i]).to_lowercase();
        // In a box with sides a highlighted choice looks the same, so there
        // only its empty box's own words count.
        let sides = v.rows[i].trim_start().starts_with(['│', '┃', '|']);
        t.contains("type your message") || (!sides && i > 0 && is_rule(&v.rows[i - 1]) && t.starts_with(['>', '*']))
    });
    let from = typed.map_or(0, |i| i + 1);
    let waits = v.says(from, &["waiting for user confirmation", "action required", "answer questions", "ready to start implementation?"]);
    if let Some(at) = v.cursor_row(from, CURSOR) {
        let list = (from..v.rows.len()).any(|i| i != at && is_numbered(bare(&v.rows[i])));
        if after_glyph(&v.rows[at], CURSOR).is_some_and(is_numbered) && (list || waits) {
            return ScreenSays::Prompt;
        }
    }
    if waits && v.foot_says(from, MENU_HINTS) {
        return ScreenSays::Prompt;
    }
    typed.map_or(ScreenSays::Unknown, |i| v.input(i, v.rows.len()))
}

/// Antigravity: one of its questions, with a highlighted option under it.
fn antigravity(v: &View<'_>) -> ScreenSays {
    const CURSOR: &[char] = &['❯', '›', '>', '●', '▸', '→'];
    const ASKS: &[&str] = &["do you want to proceed?", "requesting permission for", "allow access to this file?"];
    let input = ruled_input(v, &['>', '❯', '›']).filter(|&(from, _)| input_box::stands(v.rows, from));
    let from = input.map_or(0, |(_, to)| to);
    let asked = (from..v.rows.len()).rev().find(|&i| {
        let l = v.rows[i].to_lowercase();
        ASKS.iter().any(|a| l.contains(a))
    });
    if let Some(q) = asked {
        if let Some(at) = v.cursor_row(q + 1, CURSOR) {
            if v.numbered_list_at(at, q + 1, CURSOR) || v.foot_says(at, MENU_HINTS) || yes_row(&v.rows[at], CURSOR) {
                return ScreenSays::Prompt;
            }
        }
    }
    input.map_or(ScreenSays::Unknown, |(a, b)| v.input(a, b))
}

/// `> Yes, proceed`.
fn yes_row(row: &str, glyphs: &[char]) -> bool {
    after_glyph(row, glyphs).is_some_and(|t| {
        let l = t.to_lowercase();
        l.starts_with("yes") || l.starts_with("no,") || l == "no"
    })
}

/// Grok: a radio row (`1 (●) Yes, proceed`) with its others at the bottom,
/// or its gate's footer.
fn grok(v: &View<'_>) -> ScreenSays {
    if v.foot_says(0, &["ctrl+o:yolo"]) {
        return ScreenSays::Prompt;
    }
    let radio = |r: &String| {
        let t = bare(r);
        let d = t.bytes().take_while(u8::is_ascii_digit).count();
        d > 0 && (t[d..].starts_with(" (●)") || t[d..].starts_with(" (○)"))
    };
    let Some(last) = v.rows.iter().rposition(radio) else { return ScreenSays::Unknown };
    let picked = v.rows[..=last].iter().rev().take(12).any(|r| radio(r) && r.contains("(●)"));
    // Its own question comes with none picked, behind its heavy bar.
    let own = || barred(v.rows).is_some_and(|b| b.iter().filter(|r| radio(r)).count() >= 2);
    if (picked || own()) && v.rows[last + 1..].iter().filter(|r| !bare(r).is_empty()).count() <= FOOTER_ROWS {
        return ScreenSays::Prompt;
    }
    ScreenSays::Unknown
}

/// Hermes: its Dangerous Command box.
fn hermes(v: &View<'_>) -> ScreenSays {
    let picks = |r: &String| after_glyph(r, &['❯', '>']).is_some_and(|t| !t.is_empty() && !t.to_lowercase().contains("enter to confirm"));
    if v.foot_says(0, &["enter to confirm"]) && v.rows.iter().any(picks) {
        return ScreenSays::Prompt;
    }
    ScreenSays::Unknown
}

#[cfg(test)]
#[path = "prompt_screen_tests.rs"]
mod tests;
