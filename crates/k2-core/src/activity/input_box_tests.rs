use crate::activity::prompt_screen::{read, ScreenSays};

macro_rules! shots {
    ($($name:literal,)*) => {
        &[$(($name, include_str!(concat!("fixtures/start-prompts/", $name, ".txt")))),*]
    };
}

/// Every captured screen but the sizes: `<cli>-<version>-<what>`, `ready`
/// in the ones that show an input box.
const SHOTS: &[(&str, &str)] = shots![
    "agy-1.6.1-folder-trust",
    "agy-1.6.1-ready",
    "agy-1.6.1-settings-error",
    "agy-1.6.1-sign-in",
    "agy-1.6.1-sign-in-link",
    "agy-1.6.1-terms",
    "agy-1.6.1-theme",
    "claude-2.1.353-api-key",
    "claude-2.1.353-bypass",
    "claude-2.1.353-bypass-on-yes",
    "claude-2.1.353-folder-trust",
    "claude-2.1.353-imports",
    "claude-2.1.353-mcp",
    "claude-2.1.353-ready-after-bypass",
    "claude-2.1.353-ready-signed-out",
    "claude-2.1.353-ready-typed",
    "claude-2.1.353-sign-in",
    "claude-2.1.353-sign-in-link",
    "claude-2.1.353-theme",
    "codex-0.177.3-folder-trust",
    "codex-0.177.3-hooks",
    "codex-0.177.3-hooks-list",
    "codex-0.177.3-ready",
    "codex-0.177.3-ready-typed",
    "codex-0.177.3-sign-in",
    "codex-0.177.3-update",
    "cursor-2026.12.15-sign-in",
    "cursor-2026.12.15-sign-in-link",
    "gemini-0.70.0-folder-trust",
    "gemini-0.70.0-ready",
    "gemini-0.70.0-sign-in",
    "grok-1.0.116-sign-in",
];

/// The same CLIs in other window sizes: `===== <cli> <size> <what> <name>`.
const SIZES: &str = include_str!("fixtures/start-prompts/sizes.txt");

/// The same, the last rows of each: Claude Code in each of its modes with a
/// person's own status line of every kind, Codex and Gemini with their own
/// footer settings, and the questions each asked there.
const STATUS_LINES: &str = include_str!("fixtures/start-prompts/status-lines.txt");

fn rows(s: &str) -> Vec<String> {
    s.lines().map(str::to_string).collect()
}

fn is_box(harness: &str, rows: &[String]) -> bool {
    matches!(read(harness, rows), ScreenSays::InputBox { .. })
}

/// (cli, what it shows, its name, the screen)
fn captured() -> Vec<(String, String, String, String)> {
    let mut all: Vec<_> = SHOTS
        .iter()
        .map(|(name, s)| {
            let what = if name.contains("-ready") { "ready" } else { "asks" };
            (name.split('-').next().expect("cli").to_string(), what.to_string(), name.to_string(), s.to_string())
        })
        .collect();
    for shot in SIZES.split("\n===== ").chain(STATUS_LINES.split("\n===== ")) {
        let (head, screen) = shot.split_once('\n').expect("a head and a screen");
        let mut words = head.trim_start_matches("===== ").split(' ');
        let (cli, _size, what) = (words.next().expect("cli"), words.next().expect("size"), words.next().expect("what"));
        all.push((cli.to_string(), what.to_string(), head.to_string(), screen.to_string()));
    }
    all
}

/// No captured question, menu or list is ever an input box, in any size, in
/// its own CLI, in a shell, or under an old box that scrolled up.
#[test]
fn nothing_captured_that_asks_is_an_input_box() {
    let old = format!("{0}\n❯ what I asked before\n{0}\n  ⏵⏵ bypass permissions on (shift+tab to cycle)\n", "─".repeat(60));
    let mut seen = 0;
    for (cli, what, name, s) in captured() {
        if what == "ready" {
            continue;
        }
        seen += 1;
        assert!(!is_box(&cli, &rows(&s)), "{name}:\n{s}");
        assert!(!is_box(&cli, &rows(&format!("{old}{s}"))), "{name}, under an old box:\n{s}");
        for shell in ["shell", "zsh", "tmux", "cat"] {
            assert!(!is_box(shell, &rows(&s)), "{name} in {shell}");
        }
    }
    assert!(seen > 250, "{seen} screens");
}

/// Every captured input box of Claude, Codex, Gemini and Antigravity is seen:
/// empty, with a draft of any length, while the agent works, with its list of
/// keys open.
#[test]
fn the_captured_input_boxes_are_seen() {
    let mut by_cli = std::collections::BTreeMap::<String, (usize, usize)>::new();
    for (cli, what, name, s) in captured() {
        if what != "ready" {
            continue;
        }
        let says = read(&cli, &rows(&s));
        assert_ne!(says, ScreenSays::Prompt, "{name}:\n{s}");
        let n = by_cli.entry(cli).or_default();
        n.0 += 1;
        n.1 += usize::from(matches!(says, ScreenSays::InputBox { .. }));
        if !matches!(says, ScreenSays::InputBox { .. }) {
            println!("{name}: {says:?}\n{s}");
        }
    }
    for harness in ["claude", "codex", "gemini", "agy"] {
        let (all, seen) = by_cli[harness];
        assert_eq!(seen, all, "{harness}");
        assert!(all >= 13, "{harness}: {all}");
    }
}

/// The session of the field report: Claude lists its agents under its box.
#[test]
fn claudes_list_of_agents_under_its_box_is_no_doubt() {
    let rule = "─".repeat(69);
    let mut s = format!("✻ Waiting for 16 background agents to finish\n{rule}\n❯ \n{rule}\n\n  ⏵⏵ bypass permissions on · 48 background tasks · ← 1 agent · ↓ t…\n\n  ⏺ main\n");
    for n in 0..8 {
        s.push_str(&format!("  ◯ general-purpose  waiting on 3 shells · Task {n}\n"));
    }
    s.push_str("  ↓ 18 more");
    assert!(is_box("claude", &rows(&s)), "{:?}", read("claude", &rows(&s)));
}

/// The window sizes, and the words a task's name can have in common with a
/// menu's key hints.
const WINDOWS: &[(usize, usize)] = &[(200, 50), (120, 40), (80, 24), (80, 16), (60, 24), (45, 24), (80, 10)];
const TASKS: &[&str] = &[
    "Teach it to navigate the page",
    "Tests: esc to cancel in dialogs",
    "Make enter to select work",
    "Wait for CI to continue",
    "Ask to confirm the plan",
    "Find how to select a server",
    "Get the job to exit cleanly",
    "Prepare to submit the letter",
    "How to go back a version",
    "Prepare to amend the commit",
];

/// Claude at work in a window, with `under` below its box and its mode.
fn claude_with(under: &str, (w, h): (usize, usize)) -> Vec<String> {
    let line = "─".repeat(w);
    let s = format!("{}❯ do it\n\n⏺ Working on it.\n{line}\n❯\n{line}\n  ⏵⏵ bypass permissions on · ↓ to manage\n\n{under}", "output\n".repeat(50));
    let all: Vec<String> = s.trim_end().lines().map(|r| r.chars().take(w).collect()).collect();
    all[all.len().saturating_sub(h)..].to_vec()
}

/// `n` agents, one of which works on `task`.
fn agents(n: usize, task: &str) -> String {
    let list: String = (0..n).map(|i| format!("  ◯ general-purpose  {}\n", if i == n / 2 { task } else { "Read the files" })).collect();
    format!("  ⏺ main\n{list}")
}

/// What an agent in Claude's list works on hides no input box, in any window
/// that shows the box.
#[test]
fn an_agents_task_is_no_question() {
    let mut seen = 0;
    let mut wrong = Vec::new();
    for task in TASKS {
        for &size in WINDOWS {
            for n in [1, 5, 20] {
                let s = claude_with(&agents(n, task), size);
                if s.iter().filter(|r| r.starts_with('─')).count() < 2 {
                    continue;
                }
                seen += 1;
                if !is_box("claude", &s) {
                    wrong.push(format!("{n} agents, {size:?}, {task}: {:?}", read("claude", &s)));
                }
            }
        }
    }
    assert!(seen > 120, "{seen}");
    assert!(wrong.is_empty(), "{} of {seen}:\n{}", wrong.len(), wrong.join("\n"));
}

/// Whatever asks goes on holding a message beside that list: the list opened
/// as a panel, every question that was captured, and a menu whose choices look
/// like agents.
#[test]
fn what_asks_beside_the_list_of_agents_still_holds() {
    for &size in WINDOWS {
        for task in TASKS {
            // Opened, with its own key hints: under it, or beside `main`.
            for hints in ["  ↑/↓ to navigate · enter to view · esc to go back", "  Enter to select · ↑/↓ to navigate · Esc to cancel"] {
                let s = claude_with(&format!("{}{hints}", agents(5, task)), size);
                assert!(!is_box("claude", &s), "{task}, {hints}, {size:?}");
                // By a row with Claude's cursor above the hints, where there is room for one.
                if s.iter().any(|r| r == "❯ do it") {
                    assert_eq!(read("claude", &s), ScreenSays::Prompt, "{task}, {hints}, {size:?}");
                }
            }
            let beside = agents(1, task).replace("  ⏺ main", "  ⏺ main  ↑/↓ to select");
            assert!(!is_box("claude", &claude_with(&beside, size)), "{task}, {size:?}");
        }
        for (what, under) in [
            ("a question over such rows", "  Which one goes on?\n\n  ⏺ main\n  ◯ general-purpose  Wait to continue"),
            ("no agent called main", "  ⏺ demo\n  ◯ general-purpose  Wait to continue"),
            ("only choices", "  ◯ general-purpose  Wait to continue\n  ◯ explore  Go on"),
            ("choices, not agents", "  ⏺ main\n  ◯ Switch to continue\n  ◯ Stay"),
            ("numbered choices", "  ⏺ main\n  ◯ 1. Go on  Press enter to continue\n  ◯ 2. Stop"),
            ("a highlighted one", "  ⏺ main\n  ❯ ◯ general-purpose  Wait to continue"),
            ("a question after the list", "  ⏺ main\n  ◯ general-purpose  Read\n\n  Do you want to continue?\n  ❯ Yes\n    No"),
            ("another mark", "  ⏺ main\n  ▸ general-purpose  Wait to continue"),
        ] {
            let s = claude_with(under, size);
            assert!(!is_box("claude", &s), "{what}, {size:?}:\n{}", s.join("\n"));
        }
    }
    let mut seen = 0;
    for (cli, what, name, s) in captured() {
        if cli != "claude" || what == "ready" {
            continue;
        }
        seen += 1;
        let under = |n: usize| claude_with(&format!("{}\n{}", agents(n, TASKS[seen % TASKS.len()]), s.trim_end()), (200, 90));
        for n in [1, 5] {
            assert!(!is_box("claude", &under(n)), "{name} under {n} agents");
        }
    }
    assert!(seen > 60, "{seen}");
}

/// Screens that only look like an input box.
#[test]
fn a_prompt_is_never_taken_for_an_input_box() {
    let rule = "─".repeat(60);
    let top = format!("╭{}╮", "─".repeat(58));
    let mid = format!("├{}┤", "─".repeat(58));
    let end = format!("╰{}╯", "─".repeat(58));
    let quote = format!("{rule}\n> what I asked before\n{rule}\n");
    let filler = |n: usize| (0..n).map(|i| format!("output line {i}\n")).collect::<String>();
    let trust = " Do you trust the files in this folder?\n\n /home/alice/demo\n\n > Yes, proceed\n   No, exit\n";
    let cases: Vec<(&str, &str, String)> = vec![
        ("claude", "a line over the choices and a border under them", format!("{top}\n│ Edit file\n│ Do you want to make this edit?\n{mid}\n│ ❯ 1. Yes\n│   2. No\n{end}")),
        ("claude", "the same without numbers", format!("{top}\n│ Delete the worktree?\n{mid}\n│ ❯ Yes\n│   No\n{end}")),
        ("claude", "choices that are neither yes nor no", format!("Which colour?\n{rule}\n❯ Red\n  Blue\n{rule}")),
        ("claude", "a trust dialog under an old box", format!("{quote}{}{trust}", filler(20))),
        ("claude", "a trust dialog right under an old box", format!("{quote}{trust}")),
        ("claude", "hints pushed out of the last rows", format!("{quote}{}Do you want to proceed?\n > Yes\n   No\n\n Tab to add additional instructions\n a\n b\n c\n d", filler(6))),
        ("claude", "a short question under an old box", format!("{quote} Continue without saving?\n > Yes\n   No")),
        ("claude", "an old box above output", format!("{quote}{}", filler(9))),
        ("codex", "choices without numbers", "  Allow this command?\n\n› Yes, proceed\n  No\n\n  Press y to allow, n to refuse".into()),
        ("codex", "hints that aren't known", "  Pick one · or none\n\n› 1. Yes\n  2. No\n\n  space toggle · enter confirm".into()),
        ("codex", "what was asked, above its output", format!("› fix the tests\n\n{}", filler(12))),
        ("codex", "the same, shorter", format!("› fix the tests\n\n• Working on it\n{}", filler(2))),
        ("agy", "a question under an old box", format!("{quote}Requesting permission for: make\nAllow?\n> Allow\n  Deny")),
        ("shell", "a shell's own prompt", "~/demo on main\n› make test\n\nok · 12 passed".into()),
        ("zsh", "an agent's box in a shell", format!("{rule}\n❯ \n{rule}\n  ? for shortcuts")),
        ("tmux", "the same in tmux", format!("{rule}\n> \n{rule}\n  ? for shortcuts")),
    ];
    for (harness, what, s) in &cases {
        assert!(!is_box(harness, &rows(s)), "{harness}, {what}:\n{s}");
    }
}

/// No question is an input box because of what stands around it: a status
/// line under it that could be anything, an old input box of Claude's over
/// it, or the rest of it not drawn yet.
#[test]
fn nothing_around_a_question_makes_it_an_input_box() {
    const STATUS: &[&str] = &[
        "",
        "  ~/demo main 42% used",
        "  ~/demo main\n  Opus 5.5 | 42% used\n  tests: 12 ok, 1 failed",
        "  Ship it today?\n  1. Yes\n  2. No\n  ❯ main",
        "  ❯ 1. demo > main ?",
        "  ~/demo\n  ────────────────────\n  ❯ main",
    ];
    let line = "─".repeat(80);
    let mode = "  ⏵⏵ auto mode on (shift+tab to cycle) · ← for agents";
    let over = [
        String::new(),
        format!("{line}\n❯\n{line}\n{mode}\n"),
        format!("{line}\n❯\u{a0}what I typed\n{line}\n  ~/demo main\n"),
        format!("{line}\n❯\n{line}\n\n"),
    ];
    let mut seen = 0;
    for (cli, what, name, s) in captured() {
        if what == "ready" {
            continue;
        }
        let s = s.trim_end();
        for over in over.iter().filter(|o| cli == "claude" || o.is_empty()) {
            for status in STATUS {
                // Claude's own last row, under its questions only.
                let ends = if cli == "claude" { vec!["", mode] } else { vec![""] };
                for end in ends {
                    let screen = format!("{over}{s}\n{status}\n{end}");
                    assert!(!is_box(&cli, &rows(&screen)), "{name}:\n{screen}");
                    seen += 1;
                }
            }
        }
        let all = rows(s);
        for n in 1..all.len() {
            // Gemini's dialogs stand under its box: not begun, the box is
            // all there is.
            if cli == "gemini" && all[..n].iter().rfind(|r| !r.trim().is_empty()).is_some_and(|r| r.trim().starts_with('▀')) {
                continue;
            }
            assert!(!is_box(&cli, &all[..n]), "{name}, its first {n} rows:\n{}", all[..n].join("\n"));
        }
    }
    assert!(seen > 5_000, "{seen} screens");
}

/// A transcript can quote any question, as it was drawn or indented: with
/// the input box under it nothing is asked.
#[test]
fn a_question_in_the_transcript_is_not_open() {
    let all = captured();
    for harness in ["claude", "codex", "gemini", "agy"] {
        let of = |ready: bool| all.iter().filter(move |(c, what, ..)| c == harness && (what == "ready") == ready);
        let mut seen = 0;
        for (_, _, name, ready) in of(true) {
            // Each box under a few of them, so that every one had its turn.
            for (_, _, quoted, s) in of(false).skip(seen % 7).step_by(7) {
                let quote: Vec<&str> = s.trim_end().lines().collect();
                let quote = quote[quote.len().saturating_sub(18)..].join("\n");
                let indented = quote.replace('\n', "\n  ");
                for said in [quote, format!("⏺ It asked:\n\n  {indented}")] {
                    let screen = format!("{said}\n\n{}", ready.trim_start_matches('\n'));
                    assert!(is_box(harness, &rows(&screen)), "{quoted} over {name}: {:?}\n{screen}", read(harness, &rows(&screen)));
                }
            }
            seen += 1;
        }
        assert!(seen >= 13, "{harness}: {seen}");
    }
}

/// Claude's box is known by how it is drawn, whatever its status line says;
/// what only looks like it is none.
#[test]
fn claudes_own_box_needs_no_footer() {
    let line = "─".repeat(60);
    let below = ["", "  tab 3 | enter the demo\n", "  Continue without saving?\n  > Allow\n", "  a\n  b\n  c\n  d\n  e\n  f\n", "  ❯ 1. Yes\n    2. No\n"];
    for glyph in ["❯", "❯\u{a0}", "❯\u{a0}1. Yes", "❯\u{a0}a draft\n  of two rows"] {
        for below in below {
            let s = format!("output\n{line}\n{glyph}\n{line}\n{below}");
            assert!(is_box("claude", &rows(&s)), "{:?}:\n{s}", read("claude", &rows(&s)));
        }
    }
    let none = [
        ("a plain space: a choice", format!("Which colour?\n{line}\n❯ Red\n  Blue\n{line}")),
        ("indented: a menu", format!("Which colour?\n{line}\n ❯\u{a0}Red\n  Blue\n{line}")),
        ("no line over it", format!("Which colour?\n❯\u{a0}Red\n{line}")),
        ("no line under it yet", format!("{line}\n❯\u{a0}Red")),
        ("a question under an old one", format!("{line}\n❯\n{line}\n Do you want to proceed?\n ❯ Go\n   Stop")),
        ("its key hints, all indented", format!("{line}\n❯\n{line}\n  Go\n  Stop\n\n  Enter to confirm · Esc to cancel")),
    ];
    for (what, s) in &none {
        assert!(!is_box("claude", &rows(s)), "{what}:\n{s}");
    }
}

/// A custom status line of up to three rows may stand under the box of a
/// Claude Code that draws it another way.
#[test]
fn a_status_line_under_the_box_is_no_doubt() {
    let rule = "─".repeat(60);
    let s = |lines: &str| rows(&format!("{rule}\n❯ a draft\n{rule}\n{lines}  ⏵⏵ auto mode on (shift+tab to cycle)"));
    assert!(is_box("claude", &s("  demo · main · 41%\n  build ok\n")));
    assert!(!is_box("claude", &s("  a\n  b\n  c\n  d\n")));
}
