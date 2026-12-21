//! Cursor's screens, worded and laid out as its program does it (Cursor CLI
//! 2026.12.15, read from the program: showing one takes an account).

use super::super::{read, ScreenSays};

const LINE: &str = "────────────────────────────────────────────────────────────";

/// Every question it asks: what it is about, the question, its choices.
const ASKED: &[(&str, &str, &[&str])] = &[
    ("$ npm test", "Run this command?", &["Run (once) (y)", "Add Shell(npm) to allowlist? (tab)", "Run Everything (shift+tab)", "Skip & tell the agent what to do instead (esc or n)"]),
    ("$ npm install", "Run this command outside the sandbox?", &["Run outside sandbox (once) (y)", "Run in Sandbox (shift+tab)", "Skip & tell the agent what to do instead (esc or n)"]),
    ("notes: add_note", "Run this MCP tool?", &["Run (once) (y)", "Allowlist MCP Tool (tab)", "Reject & propose changes (p)", "Skip (esc or n)"]),
    ("Calendar", "Run this MCP tool?", &["Allow Calendar for this session (y)", "Always allow Calendar (tab)", "Skip (esc or n)"]),
    ("old.txt", "Delete this file?", &["Delete (y)", "Keep (n)"]),
    ("notes.txt", "Write to this file?", &["Proceed (y)", "Reject & propose changes (esc or n or p)", "Add Write(notes.txt) to allowlist? (tab)"]),
    ("notes.txt", "Read this file?", &["Allow once (y)", "Skip (esc or n)"]),
    ("weather today", "Allow this web search?", &["Allow search (y)", "Skip (esc or n)"]),
    ("https://example.com", "Allow this web fetch?", &["Fetch (y)", "Always allow example.com (tab)", "Skip (esc or n)"]),
    // Worded nowhere here: its list alone says it.
    ("a plan", "Switch to Agent mode?", &["Approve mode switch (y)", "Reject (n or esc)"]),
    ("something new", "Shall this go ahead?", &["Go ahead (y)", "Checking Run Everything availability (loading)", "Not now (n)"]),
];

/// A question's rows, with choice `on` highlighted.
fn question((about, asks, choices): &(&str, &str, &[&str]), on: usize) -> Vec<String> {
    let mut rows = vec![LINE.to_string(), format!(" {about}"), String::new(), format!(" {asks}")];
    rows.extend(choices.iter().enumerate().map(|(i, c)| format!("  {} {c}", if i == on { "→" } else { " " })));
    rows.push(String::new());
    rows
}

/// `rows` in a window `width` wide: broken between words.
fn narrow(rows: &[String], width: usize) -> Vec<String> {
    let mut out = Vec::new();
    for r in rows {
        let indent = " ".repeat(r.chars().take_while(|c| *c == ' ').count().min(4));
        let mut now = String::new();
        for w in r.split_whitespace() {
            let w: String = w.chars().take(width).collect();
            if !now.is_empty() && now.chars().count() + 1 + w.chars().count() > width {
                out.push(std::mem::take(&mut now));
            }
            now = if now.is_empty() { format!("{indent}{w}") } else { format!("{now} {w}") };
        }
        out.push(now);
    }
    out
}

fn text(rows: &[String]) -> String {
    rows.join("\n")
}

fn lines(s: &str) -> Vec<String> {
    s.lines().map(str::to_string).collect()
}

fn is_asked(harness: &str, rows: &[String]) -> bool {
    read(harness, rows) == ScreenSays::Prompt
}

/// Nothing is asked on it, in Cursor's terminal nor in a shell's.
fn asks_nothing(rows: &[String]) {
    for harness in ["cursor", "cursor-agent", "shell"] {
        assert!(!is_asked(harness, rows), "{harness}:\n{}", text(rows));
    }
}

#[test]
fn each_of_its_questions_is_one_whichever_choice_is_highlighted() {
    for q in ASKED {
        for on in 0..q.2.len() {
            let rows = question(q, on);
            for harness in ["cursor", "cursor-agent", "shell"] {
                assert!(is_asked(harness, &rows), "{harness}:\n{}", text(&rows));
            }
            let several = [rows.clone(), lines(" ←/→ to switch approval\n  Composer 2 · 12%\n  ~/demo · main")].concat();
            assert!(is_asked("cursor", &several), "one of several:\n{}", text(&several));
            // Under a transcript with its earlier input line, and with the
            // choices on their own.
            let after = [lines("  → fix the tests\n\n  Working on it.\n"), rows.clone()].concat();
            assert!(is_asked("cursor", &after), "{}", text(&after));
            let mut apart = rows.clone();
            apart.insert(4, String::new());
            assert!(is_asked("cursor", &apart), "{}", text(&apart));
        }
    }
}

/// A low window: the question has scrolled away, and choices with it. It is
/// one for as long as the highlighted choice and another, or the one that
/// takes Esc, are there: two rows, whatever it asks.
#[test]
fn a_question_half_scrolled_away_is_still_one() {
    for q in ASKED {
        let rows = question(q, 0);
        for gone in 1..=4 {
            assert!(is_asked("cursor", &rows[gone..]), "{gone} rows gone:\n{}", text(&rows[gone..]));
        }
        let esc = q.2.iter().rposition(|c| c.ends_with("(esc or n)") || c.ends_with("(n or esc)") || c.ends_with("(esc or n or p)"));
        for gone in 5..5 + esc.unwrap_or(0) {
            assert!(is_asked("cursor", &rows[gone..]), "{gone} rows gone:\n{}", text(&rows[gone..]));
        }
    }
    // Highlighted, and alone on the screen.
    assert!(is_asked("cursor", &lines("  → Skip (esc or n)\n")));
}

#[test]
fn a_question_in_a_narrow_window_is_still_one() {
    for q in ASKED {
        for on in [0, q.2.len() - 1] {
            for width in 16..100 {
                let rows = narrow(&question(q, on), width);
                assert!(is_asked("cursor", &rows), "{width} wide:\n{}", text(&rows));
            }
        }
    }
}

/// Its form with several questions, its lettered choices, its password box,
/// and its input line while what is typed there answers something: a text
/// and its Enter would answer each.
#[test]
fn its_other_dialogs_are_questions() {
    for s in [
        " Question 1 of 2\n 1. Which colour?\n\n   → Red\n     Blue\n\n ↑/↓ option · ←/→ question · Space select · Enter next/submit · Esc to skip",
        " Command Execution\n\n → [a] Auto\n   [m] Manual\n   [q] Quit\n\n Use arrow keys to navigate, Enter to select, or press the key shown",
        " Sudo Authentication Required\n\n Password: Enter password...\n\n Press Enter to submit, Escape to cancel\n\n Your password is secure and will not be visible to the AI model.",
    ] {
        assert!(is_asked("cursor", &lines(s)), "{s}");
    }
    for there in [
        "Waiting for decision (y/n/p)...",
        "Approve mode switch (y/n)",
        "Answer questions (Enter to select/next, Esc to skip)",
        "Tell the agent what to do instead (Enter to send, empty to skip, Esc to cancel)",
        "Describe how to revise the plan (Enter to submit, Esc to cancel)",
        "Edit the image prompt, then press Enter to generate",
    ] {
        for frame in FRAMES {
            let rows = frame(there, &[]);
            assert!(is_asked("cursor", &rows), "{}", text(&rows));
        }
    }
}

/// Its input line with `under` below it: between half blocks, between blank
/// rows, and in the box of its review of changes, with either corner.
const FRAMES: [fn(&str, &[&str]) -> Vec<String>; 4] = [
    |typed, under| framed(["  ▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄", "  → ", "", "  ▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀"], typed, under),
    |typed, under| framed(["", "  → ", "", ""], typed, under),
    |typed, under| framed(["┌──────────────────────────┐", "│ → ", " │", "└──────────────────────────┘"], typed, under),
    |typed, under| framed(["╭──────────────────────────╮", "│ → ", " │", "╰──────────────────────────╯"], typed, under),
];

fn framed([over, open, close, below]: [&str; 4], typed: &str, under: &[&str]) -> Vec<String> {
    let mut rows = vec![over.to_string(), format!("{open}{typed}{close}"), below.to_string()];
    rows.extend(under.iter().map(|u| format!("  {u}")));
    rows
}

/// Every line its footer can have under the input line, and what its list of
/// keys and commands puts there.
const FOOTERS: &[&str] = &[
    "Composer 2 · 12% · 1 file edited",
    "Composer 2 high · MAX · 40%                    Run Everything",
    "Composer 2                                      Auto-review",
    "Composer 2                                  Run in Sandbox",
    "Composer 2                                -- NORMAL --",
    "Starting...",
    "~/demo · main · #12",
    "~/demo · fix (n)",
    "Plan (shift+tab to cycle)",
    "Ask (shift+tab to cycle)",
    "Debug (shift+tab to cycle)",
    "Agent (shift+tab to exit)",
    "^ Move to cloud agent",
    "^ Cloud agent",
    "^ Please set up cloud agents to move to cloud (Enter to open setup)",
    "^ Set up cloud agents (Enter)",
    "Press Ctrl+C again to exit",
    "ctrl+r to review changed files",
    "shift + tab        to switch mode",
    "/run-everything    to enable Run Everything",
    "→ /model    Pick a model",
    // Written as nothing there is, to be sure.
    "Auto (loading)",
    "Plan (shift+tab)",
    "main (a)",
];

const TYPED: &[&str] = &["Plan, search, build anything", "Add a follow-up", "Add a follow-up                 ctrl+c to stop", "shall I press (y) or (n)", "is it O(n)", "yes (y)"];

/// At rest and with a draft: whatever its footer says, and with one or two
/// lines of it or none.
#[test]
fn an_idle_screen_asks_nothing_whatever_its_footer_says() {
    for frame in FRAMES {
        for typed in TYPED {
            asks_nothing(&frame(typed, &[]));
            for f in FOOTERS {
                asks_nothing(&frame(typed, &[f]));
                asks_nothing(&frame(typed, &[f, "~/demo · main"]));
                asks_nothing(&frame(typed, &["^ Set up cloud agents (Enter)", f]));
            }
        }
    }
}

/// A question that is answered is transcript, right above the input line.
#[test]
fn a_quoted_question_over_the_input_line_is_over() {
    let unders: [&[&str]; 3] = [&[], &["Composer 2 · 12%"], &["Composer 2 · 12%", "~/demo · main"]];
    for q in ASKED {
        for quoted in [question(q, 0), narrow(&question(q, 0), 24)] {
            for frame in FRAMES {
                for under in unders {
                    asks_nothing(&[quoted.clone(), frame("Add a follow-up", under)].concat());
                    // With no blank row between them.
                    asks_nothing(&[quoted[..quoted.len() - 1].to_vec(), frame("Add a follow-up", under)].concat());
                }
            }
        }
    }
}

/// Keys in brackets in what an agent writes, reads or runs, where the screen
/// has no input line: its transcript view, or output on its way.
#[test]
fn text_with_brackets_is_no_question() {
    for s in [
        "  Sorting is O(n)\n  and foo(a)\n  (a) first\n  (n) second\n  Model (loading)\n\n  ctrl+o to close",
        "  the lookup is O (n)",
        "+    let ok = ask(y);\n-    skip(n)\n+    call(esc)\n     run(a)",
        "  1 + fn pick(a: Key) -> bool { matches(y) }\n  2 - assert!(is(n))",
        "  Question        Answer\n  Overwrite it?   (y)\n  Keep the old?   (n)",
        "  │ Question      │ Key │\n  │ Overwrite it? │ (y) │\n  │ Keep the old? │ (n) │",
        "  Reading files (enter)\n  Fetching (loading)",
        "  → Read src/main.rs\n    → 120 lines\n\n  ⬢ Running npm test (12s)",
        "  → Checking (loading)\n    Fetching (loading)",
        "  Continue (y or n)",
    ] {
        asks_nothing(&lines(s));
    }
}

/// Where the two pull apart, only a highlighted choice holds: text that
/// draws a whole list, at the bottom, looks the same until it moves on.
#[test]
fn a_list_drawn_in_text_counts_until_it_has_moved_up() {
    let list = "  The old menu was:\n  → Keep (y)\n    Drop (n)";
    assert!(is_asked("cursor", &lines(list)));
    let more = (0..8).fold(list.to_string(), |s, i| format!("{s}\nline {i}"));
    asks_nothing(&lines(&more));
}

/// In a shell only a question it asks, or its list with the highlighted
/// choice, counts: many programs ask `(y)`.
#[test]
fn a_shell_with_a_key_in_brackets_is_no_question() {
    for s in ["$ rm old.txt\nremove old.txt? (y)", "Continue (y or n)", "→ built in 3s (y)", "  Keep (n)", "  Skip (esc or n)"] {
        for harness in ["shell", "my-tool", "claude", "codex"] {
            assert!(!is_asked(harness, &lines(s)), "{harness}:\n{s}");
        }
    }
}
