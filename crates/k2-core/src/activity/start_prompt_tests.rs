use super::*;
use crate::activity::prompt_screen::{self, ScreenSays};

macro_rules! shot {
    ($name:literal) => {
        ($name, include_str!(concat!("fixtures/start-prompts/", $name, ".txt")))
    };
}

/// A captured screen: its file's name and what is in it.
type Shot = (&'static str, &'static str);

/// The captured screens that ask: the CLI, the file, the kind, how many
/// choices, which one is highlighted.
type Asking = (&'static str, Shot, Kind, usize, Option<usize>);
const ASKING: &[Asking] = &[
    ("claude", shot!("claude-2.1.353-bypass"), Kind::Bypass, 2, Some(0)),
    ("claude", shot!("claude-2.1.353-bypass-on-yes"), Kind::Bypass, 2, Some(1)),
    ("claude", shot!("claude-2.1.353-folder-trust"), Kind::FolderTrust, 2, Some(0)),
    ("claude", shot!("claude-2.1.356-folder-trust-worktree"), Kind::FolderTrust, 2, Some(0)),
    ("claude", shot!("claude-2.1.356-folder-trust-subfolder"), Kind::FolderTrust, 2, Some(0)),
    ("claude", shot!("claude-2.1.356-folder-trust-home"), Kind::FolderTrust, 2, Some(0)),
    ("claude", shot!("claude-2.1.353-api-key"), Kind::ApiKey, 2, Some(1)),
    ("claude", shot!("claude-2.1.353-mcp"), Kind::McpServers, 3, Some(2)),
    ("claude", shot!("claude-2.1.353-imports"), Kind::Imports, 2, Some(0)),
    ("claude", shot!("claude-2.1.353-theme"), Kind::Theme, 7, Some(0)),
    ("claude", shot!("claude-2.1.353-sign-in"), Kind::SignIn, 3, Some(0)),
    ("claude", shot!("claude-2.1.353-sign-in-link"), Kind::SignIn, 0, None),
    ("codex", shot!("codex-0.177.3-sign-in"), Kind::SignIn, 3, Some(0)),
    ("codex", shot!("codex-0.177.3-folder-trust"), Kind::FolderTrust, 2, Some(0)),
    ("codex", shot!("codex-0.177.3-update"), Kind::Update, 3, Some(0)),
    ("codex", shot!("codex-0.177.3-hooks"), Kind::Hooks, 3, Some(0)),
    ("gemini", shot!("gemini-0.70.0-sign-in"), Kind::SignIn, 3, Some(0)),
    ("gemini", shot!("gemini-0.70.0-folder-trust"), Kind::FolderTrust, 3, Some(0)),
    ("agy", shot!("agy-1.6.1-sign-in"), Kind::SignIn, 2, Some(0)),
    ("agy", shot!("agy-1.6.1-sign-in-link"), Kind::SignIn, 0, None),
    ("agy", shot!("agy-1.6.1-theme"), Kind::Theme, 8, Some(0)),
    ("agy", shot!("agy-1.6.1-terms"), Kind::Terms, 0, None),
    ("agy", shot!("agy-1.6.1-folder-trust"), Kind::FolderTrust, 2, Some(0)),
    ("agy", shot!("agy-1.6.1-settings-error"), Kind::Settings, 3, Some(0)),
    ("grok", shot!("grok-1.0.116-sign-in"), Kind::SignIn, 0, None),
    ("grok", shot!("grok-1.0.122-folder-trust"), Kind::FolderTrust, 0, None),
    ("cursor", shot!("cursor-2026.12.15-sign-in"), Kind::SignIn, 0, None),
    ("cursor", shot!("cursor-2026.12.15-sign-in-link"), Kind::SignIn, 0, None),
];

/// The captured screens of a CLI that is ready.
const READY: &[(&str, Shot)] = &[
    ("claude", shot!("claude-2.1.353-ready-after-bypass")),
    ("claude", shot!("claude-2.1.353-ready-signed-out")),
    ("claude", shot!("claude-2.1.353-ready-typed")),
    ("codex", shot!("codex-0.177.3-ready")),
    ("codex", shot!("codex-0.177.3-ready-typed")),
    ("gemini", shot!("gemini-0.70.0-ready")),
    ("agy", shot!("agy-1.6.1-ready")),
];

fn rows(s: &str) -> Vec<String> {
    s.lines().map(str::to_string).collect()
}

/// As a terminal's grid has it: blank rows to the bottom.
fn grid(s: &str) -> Vec<String> {
    let mut r = rows(s);
    r.resize(r.len().max(40), String::new());
    r
}

#[test]
fn each_captured_question_is_named() {
    for (harness, (name, s), kind, options, cursor) in ASKING {
        let p = read(harness, &grid(s)).unwrap_or_else(|| panic!("{name}: not recognised"));
        assert_eq!((p.kind, p.options.len(), p.cursor), (*kind, *options, *cursor), "{name}: {p:?}");
        assert_eq!(p.harness, *harness, "{name}");
        assert_eq!(read_any(&grid(s)), Some(p), "{name}: in a shell tab");
    }
}

#[test]
fn the_choices_read_as_the_screen_has_them() {
    let p = read("claude", &grid(shot!("claude-2.1.353-bypass").1)).expect("bypass");
    assert_eq!(p.options, ["No, exit", "Yes, I accept"]);
    assert_eq!(p.text.first().map(String::as_str), Some("WARNING: Claude Code running in Bypass Permissions mode"));
    let p = read("codex", &grid(shot!("codex-0.177.3-update").1)).expect("update");
    assert_eq!(p.options, ["Update now (runs `npm install -g @openai/codex`)", "Skip", "Skip until next version"]);
}

/// The highlight moves; the question stays the same one.
#[test]
fn moving_the_highlight_keeps_the_question() {
    let a = read("claude", &grid(shot!("claude-2.1.353-bypass").1)).expect("on no");
    let b = read("claude", &grid(shot!("claude-2.1.353-bypass-on-yes").1)).expect("on yes");
    assert_eq!((a.id, &a.options, &a.text), (b.id, &b.options, &b.text));
    assert_ne!(a.cursor, b.cursor);
}

/// Nothing K5 types may go into any of them (a message's Enter would start
/// Codex's update, or pick a way to sign in).
#[test]
fn no_message_is_typed_into_a_captured_question() {
    for (harness, (name, s), ..) in ASKING {
        assert_eq!(prompt_screen::read(harness, &grid(s)), ScreenSays::Prompt, "{name}");
        assert_eq!(prompt_screen::read("zsh", &grid(s)), ScreenSays::Prompt, "{name}: in a shell tab");
    }
    // Codex's list of hooks, opened from its question: "t" trusts them all.
    let (name, s) = shot!("codex-0.177.3-hooks-list");
    assert_eq!(prompt_screen::read("codex", &grid(s)), ScreenSays::Prompt, "{name}");
}

#[test]
fn a_ready_agent_is_not_asking() {
    for (harness, (name, s)) in READY {
        assert_eq!(read(harness, &grid(s)), None, "{name}");
        assert_eq!(read_any(&grid(s)), None, "{name}: in a shell tab");
        assert!(matches!(prompt_screen::read(harness, &grid(s)), ScreenSays::InputBox { .. }), "{name}: {:?}", prompt_screen::read(harness, &grid(s)));
    }
}

/// A chat or a file that shows a question whole, word for word.
#[test]
fn a_quoted_question_is_not_one() {
    for (_, (quoted, q), ..) in ASKING {
        for (harness, (name, ready)) in READY {
            let s = grid(&format!("⏺ This is what it shows:\n\n{q}\n{ready}"));
            assert_eq!(read(harness, &s), None, "{quoted} above {name}");
            assert_eq!(read_any(&s), None, "{quoted} above {name}, in a shell tab");
            assert!(matches!(prompt_screen::read(harness, &s), ScreenSays::InputBox { .. }), "{quoted} above {name}");
        }
        for after in ["alice@demo ~ $", "$ ", "~/demo ❯", "The file ends here.", "⏺ It asks once.", "(END)", ":", "-- INSERT --", "  Showing detailed transcript · ctrl+o to toggle"] {
            for gap in ["", "\n"] {
                let s = grid(&format!("$ cat notes.txt\n{}\n{gap}{after}", q.trim_end()));
                assert_eq!(read_any(&s), None, "{quoted}, then {after:?}");
            }
        }
    }
}

/// Another CLI's question on this CLI's screen is not its own.
#[test]
fn a_clis_question_is_its_own() {
    for (owner, (name, s), ..) in ASKING {
        for (other, ..) in ASKING.iter().filter(|(h, ..)| h != owner) {
            assert_eq!(read(other, &grid(s)), None, "{name} read as {other}");
        }
    }
}

/// Some of its words, or the menu without its question, say nothing.
#[test]
fn part_of_a_question_is_not_one() {
    for s in [
        "❯ No, exit\n  Yes, I accept\n\nenter to confirm · esc to cancel",
        "WARNING: Claude Code running in Bypass Permissions mode\nBy proceeding, you accept all responsibility for actions taken.",
        "Claude Code running in Bypass Permissions mode asks: you accept all responsibility. Choose\n  No, exit\n  Yes, I accept",
        "Update available! Release notes: https://example.com\n1. Update now\n2. Skip\n3. Skip until next version",
        "Press any key to log in...",
        "Sign in with ChatGPT",
    ] {
        assert_eq!(read_any(&grid(s)), None, "{s}");
    }
}

/// A narrow terminal breaks the words over more rows.
#[test]
fn a_narrow_screen_reads_the_same() {
    let s = "\
  WARNING: Claude Code running in Bypass
  Permissions mode

  By proceeding, you accept all
  responsibility for actions taken while
  running in Bypass Permissions mode.

  ❯ No, exit
    Yes, I accept

  enter to confirm · esc to cancel";
    let p = read("claude", &grid(s)).expect("bypass, narrow");
    assert_eq!((p.kind, p.cursor), (Kind::Bypass, Some(0)));
}

#[test]
fn the_kinds_words_are_distinct() {
    let words: std::collections::BTreeSet<_> = Kind::ALL.iter().map(|k| k.as_str()).collect();
    assert_eq!(words.len(), Kind::ALL.len());
    for a in ASKS {
        assert!(Kind::ALL.contains(&a.kind), "{}", a.id);
        assert_eq!(a.says.iter().chain(a.options).chain(a.foot).find(|w| **w != w.to_lowercase()), None, "{}: lowercase", a.id);
    }
}

/// Every first question, each CLI's input box (empty, with a draft, with its
/// command list, while it works) and its other views, at narrow, short, tall
/// and wide sizes: captured, each headed by the CLI, the size and what it is
/// (a question by its id, a `menu` whose question has scrolled away, `ready`,
/// or `other`: a view where a message has no place, such as its settings, an
/// older conversation or its shell mode).
const SIZES: &str = include_str!("fixtures/start-prompts/sizes.txt");

#[test]
fn every_size_reads_the_same() {
    let mut wrong = Vec::new();
    let mut seen = std::collections::BTreeMap::<&str, usize>::new();
    for shot in SIZES.split("===== ").skip(1) {
        let (head, body) = shot.split_once('\n').expect("a head");
        let mut words = head.split(' ');
        let (harness, size, want) = (words.next().expect("cli"), words.next().expect("size"), words.next().expect("what"));
        let tall = size.split_once('x').expect("size").1.parse().expect("rows");
        let mut screen = rows(body);
        screen.resize(screen.len().max(tall), String::new());
        let id = read(harness, &screen).map(|p| p.id);
        let says = prompt_screen::read(harness, &screen);
        let right = match want {
            "ready" => id.is_none() && matches!(says, ScreenSays::InputBox { .. }),
            "menu" => id.is_none() && says == ScreenSays::Prompt,
            "other" => id.is_none() && !matches!(says, ScreenSays::InputBox { .. }),
            named => id == Some(named) && says == ScreenSays::Prompt,
        };
        *seen.entry(want).or_default() += 1;
        if !right {
            wrong.push(format!("{head}: read as {id:?}, {says:?}\n{body}"));
        }
    }
    assert!(wrong.is_empty(), "{} of {seen:?}:\n{}", wrong.len(), wrong.join("\n"));
    assert!(seen["ready"] >= 80 && seen["menu"] >= 6 && seen["other"] >= 15 && seen.len() >= 20, "{seen:?}");
}

/// A shell whose program showed a question and ended, a diff, a page and a
/// list are none of them, whatever the program is called.
#[test]
fn what_a_program_prints_is_not_a_question() {
    let hints = [
        "+  enter to confirm · esc to cancel",
        "-  enter to confirm · esc to cancel",
        "* enter to confirm · esc to cancel",
        "> enter to confirm · esc to cancel",
        "# enter to select · esc to exit",
    ];
    for program in ["zsh", "bash", "cat", "git", "less", "python3", "cargo"] {
        for h in hints {
            for s in [format!("$ git diff\n{h}"), format!("{h}\n$ "), format!("notes\n\n{h}\n\nmore notes")] {
                assert_ne!(prompt_screen::read(program, &grid(&s)), ScreenSays::Prompt, "{program}: {s:?}");
            }
        }
        for (_, (quoted, q), ..) in ASKING {
            for after in ["alice@demo ~ $", "$ ", "one more line", "one\ntwo\nthree", "     an indented line\n     and another"] {
                for gap in ["", "\n"] {
                    let s = grid(&format!("$ cat notes.txt\n{}\n{gap}{after}", q.trim_end()));
                    assert_ne!(prompt_screen::read(program, &s), ScreenSays::Prompt, "{program}: {quoted}, then {after:?}");
                }
            }
        }
    }
}

/// A program K2 doesn't know is no agent: words alone say nothing there.
#[test]
fn words_alone_ask_only_in_a_shell() {
    for (_, (name, s), _, options, _) in ASKING.iter().filter(|a| a.3 == 0) {
        assert_eq!(*options, 0);
        assert_eq!(prompt_screen::read("zsh", &grid(s)), ScreenSays::Prompt, "{name}");
        assert_eq!(prompt_screen::read("less", &grid(s)), ScreenSays::Unknown, "{name}");
    }
}

/// Codex's list of hooks on a narrow terminal breaks its key hints in two,
/// and the highlighted hook looks like its input line. A typed "t" trusts
/// every hook.
#[test]
fn codexs_hooks_are_never_an_input_box() {
    let list = |hints: &str| format!("  Hooks\n\n  Event            Active\n  SessionStart     0/0\n› Stop             0/1 !\n  SubagentStop     0/0\n\n{hints}");
    for hints in ["  t trust all · enter review · esc close", "  t trust all · enter review ·\n  esc close", "  t trust all · enter\n  review · esc close", "  t trust all ·\n  enter review ·\n  esc close"] {
        let s = list(hints);
        let says = prompt_screen::read("codex", &rows(&s));
        assert!(!matches!(says, ScreenSays::InputBox { .. }), "{says:?}:\n{s}");
    }
    // Hints K2 has never seen, or none: still no input box.
    for hints in ["", "  x do something"] {
        assert_eq!(prompt_screen::read("codex", &rows(&list(hints))), ScreenSays::Unknown, "{hints:?}");
    }
}

/// A menu drawn line by line, and a dialog K2 doesn't know, never look like
/// the input box.
#[test]
fn a_half_drawn_menu_or_an_unknown_dialog_is_no_input_box() {
    let (_, whole) = shot!("codex-0.177.3-update");
    let all = rows(whole);
    for n in 1..all.len() {
        let says = prompt_screen::read("codex", &grid(&all[..n].join("\n")));
        assert!(!matches!(says, ScreenSays::InputBox { .. }), "{n} rows: {says:?}");
    }
    for s in ["\n› 1. Update now\n  2. Skip\n\n  press enter\n  to continue", "\n› Go on\n\n  esc back · enter\n  go on"] {
        assert!(!matches!(prompt_screen::read("codex", &grid(s)), ScreenSays::InputBox { .. }), "{s}");
    }
    for s in ["╭──────────────╮\n│ > Yes        │\n│   No         │\n╰──────────────╯", "╭──────────────╮\n│ > OK         │\n╰──────────────╯"] {
        assert!(!matches!(prompt_screen::read("gemini", &grid(s)), ScreenSays::InputBox { .. }), "{s}");
    }
}

/// The question's links, with an agent's own input box under them.
#[test]
fn a_link_above_the_input_box_is_not_a_question() {
    let s = "⏺ Run it and you see:\n\n  Use the URL below to sign in\n  https://claude.ai/oauth/authorize?x\n  Paste code here if prompted\n\n────────────────────\n> \n────────────────────\n  ? for shortcuts";
    assert!(matches!(prompt_screen::read("claude", &grid(s)), ScreenSays::InputBox { .. }));
}

/// Claude Code 2.1.356 asks about the repository in a worktree or a
/// subfolder of one (captured), and about the folder at a repository's top.
#[test]
fn claudes_repository_question_names_the_repository() {
    for name in ["claude-2.1.356-folder-trust-worktree", "claude-2.1.356-folder-trust-subfolder"] {
        let (_, s) = ASKING.iter().map(|a| a.1).find(|(n, _)| *n == name).expect("captured");
        let p = read("claude", &grid(s)).expect("recognised");
        assert_eq!(p.id, "claude.folder_trust_repository", "{name}");
        assert_eq!(p.options, ["No, exit", "Yes, I trust this repository"], "{name}");
    }
    let p = read("claude", &grid(shot!("claude-2.1.356-folder-trust-home").1)).expect("home");
    assert_eq!(p.id, "claude.folder_trust", "the home folder's question is the folder one");
}

/// Its questions not captured yet, drawn from its own strings the way the
/// captured ones look (cursor on the first choice, no numbers, key hints
/// under them): each is its folder trust question with its choices, and
/// nothing is typed into it.
#[test]
fn claudes_repository_worktree_and_added_folder_questions_are_folder_trust() {
    let drawn = |question: &str, choices: &[&str]| {
        let mut s = format!("────────────────────────────────────────\n {question}\n\n /home/alice/demo\n\n Files here can run code without asking.\n\n");
        for (n, c) in choices.iter().enumerate() {
            s.push_str(&format!(" {} {c}\n", if n == 0 { "❯" } else { " " }));
        }
        s.push_str("\n enter to confirm · esc to cancel");
        s
    };
    for (id, question, choices) in [
        ("claude.folder_trust_repository", "Trust this repository?", &["No, exit", "Yes, I trust this repository"][..]),
        ("claude.folder_trust_repository_home", "Trust this repository and your home folder?", &["No, exit", "Yes, I trust this repository and my home folder"][..]),
        ("claude.folder_trust_worktrees", "Trust every worktree listed in this folder, now or later?", &["No, exit", "Yes, trust every listed worktree"][..]),
        ("claude.folder_trust_added", "Add and trust this folder?", &["Yes, add it", "No, start without it", "No, exit"][..]),
        ("claude.folder_trust_safety_check", "Quick safety check: is this a project you created or one you trust?", &["No, exit", "Yes, I trust this folder"][..]),
    ] {
        let s = drawn(question, choices);
        let p = read("claude", &grid(&s)).unwrap_or_else(|| panic!("{id}: not recognised:\n{s}"));
        assert_eq!((p.id, p.kind, p.cursor), (id, Kind::FolderTrust, Some(0)), "{s}");
        assert_eq!(p.options, choices, "{s}");
        assert_eq!(prompt_screen::read("claude", &grid(&s)), ScreenSays::Prompt, "{id}");
        // Its question in a reply, with the agent's input box under it.
        let quoted = grid(&format!("⏺ It asked:\n\n{s}\n{}", shot!("claude-2.1.353-ready-typed").1));
        assert_eq!(read("claude", &quoted), None, "{id}: quoted above the input box");
        // Its choices without the question.
        let bare = grid(&s.replacen(question, "", 1));
        assert_ne!(read("claude", &bare).map(|p| p.id), Some(id), "{id}: without its question");
    }
}
