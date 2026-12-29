//! The questions an agent CLI asks before it starts (0.47.7).
//!
//! A new agent can stop on one of these before any hook runs: accept
//! Bypass Permissions mode, sign in, trust this folder, update now? Nothing
//! but the screen says so. [`read`] names the one at the bottom of the
//! screen: what kind it is, its question, its choices and which of them is
//! highlighted.
//!
//! A screen is one of these only by its whole shape ([`ASKS`]): the words
//! of that CLI's own question, then its choices, in order, as rows of their
//! own, at most one highlighted, and under them the last rows that CLI
//! always draws ([`Ends`]) and nothing else. Its input box, a shell's
//! prompt, or more text under a quoted menu is none of those, so a chat or
//! a file that shows the same words is not a question.
//!
//! A narrow terminal breaks a row in two wherever the next word doesn't
//! fit ([`wraps`]); a row that is followed for another reason isn't joined.
//!
//! Pure: rows in, the question out. The words are from captured screens of
//! each CLI (`fixtures/start-prompts/`, one file per screen, the version in
//! its name).

/// What a CLI asks before it starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    /// Claude Code: accept Bypass Permissions mode, once.
    Bypass,
    /// Sign in (a menu of ways, a link to open, a code to paste).
    SignIn,
    /// Trust this folder?
    FolderTrust,
    /// Claude Code: use the API key found in the environment?
    ApiKey,
    /// Claude Code: use the project's MCP servers?
    McpServers,
    /// Claude Code: a CLAUDE.md imports files from outside the folder.
    Imports,
    /// Claude Code: first-run colours.
    Theme,
    /// An update is ready: install it now?
    Update,
    /// Codex: hooks it hasn't seen.
    Hooks,
    /// Antigravity: its terms, and whether Google may use what is typed.
    Terms,
    /// Its settings file can't be read: exit, or go on without it?
    Settings,
}

impl Kind {
    pub const ALL: &'static [Kind] = &[
        Kind::Bypass,
        Kind::SignIn,
        Kind::FolderTrust,
        Kind::ApiKey,
        Kind::McpServers,
        Kind::Imports,
        Kind::Theme,
        Kind::Update,
        Kind::Hooks,
        Kind::Terms,
        Kind::Settings,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Bypass => "bypass_permissions",
            Kind::SignIn => "sign_in",
            Kind::FolderTrust => "folder_trust",
            Kind::ApiKey => "api_key",
            Kind::McpServers => "mcp_servers",
            Kind::Imports => "imports",
            Kind::Theme => "theme",
            Kind::Update => "update",
            Kind::Hooks => "hooks",
            Kind::Terms => "terms",
            Kind::Settings => "settings",
        }
    }
}

/// One of these questions, open on a screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartPrompt {
    /// Which row of the table ([`Ask::id`]).
    pub id: &'static str,
    /// The CLI's word (`claude`, `codex`, …).
    pub harness: &'static str,
    pub kind: Kind,
    /// Its choices, as the screen shows them. Empty when it has none (a
    /// link to open, a code to paste).
    pub options: Vec<String>,
    /// The highlighted choice (from 0).
    pub cursor: Option<usize>,
    /// The question's rows, from its first words to the last row of the
    /// screen, trimmed, the cursor taken off: the same while the same
    /// question is open, wherever its highlight is.
    pub text: Vec<String>,
}

/// One question a CLI asks: how its screen is told apart.
struct Ask {
    id: &'static str,
    harness: &'static str,
    kind: Kind,
    /// All of these are above the first choice (or, with no choices, on the
    /// screen), lowercased, line breaks ignored. The first starts it.
    says: &'static [&'static str],
    /// How each choice starts, in order, lowercased. A choice not in the
    /// list, or one missing, is another screen.
    options: &'static [&'static str],
    /// What the rows under it may say besides key hints (each how a row
    /// starts), lowercased.
    foot: &'static [&'static str],
    /// The rows it always draws last.
    ends: Ends,
}

/// How a question's screen always ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ends {
    /// With a row of key hints.
    Hints,
    /// With the line of the box around it.
    Box,
    /// With a row that starts with one of these.
    Row(&'static [&'static str]),
    /// With its last choice, or the link itself.
    Nothing,
}

const ASKS: &[Ask] = &[
    Ask {
        id: "claude.bypass",
        harness: "claude",
        kind: Kind::Bypass,
        says: &["claude code running in bypass permissions mode", "you accept all responsibility"],
        options: &["no, exit", "yes, i accept"],
        foot: &[],
        ends: Ends::Hints,
    },
    Ask {
        id: "claude.folder_trust",
        harness: "claude",
        kind: Kind::FolderTrust,
        says: &["trust this folder?", "can run code without asking"],
        options: &["no, exit", "yes, i trust this folder"],
        foot: &[],
        ends: Ends::Hints,
    },
    // The same question for a repository, a repository that is the home
    // folder, a folder that lists worktrees, and a folder added to the
    // session (2.1.356's words).
    Ask {
        id: "claude.folder_trust_repository",
        harness: "claude",
        kind: Kind::FolderTrust,
        says: &["trust this repository?"],
        options: &["no, exit", "yes, i trust this repository"],
        foot: &[],
        ends: Ends::Hints,
    },
    Ask {
        id: "claude.folder_trust_repository_home",
        harness: "claude",
        kind: Kind::FolderTrust,
        says: &["trust this repository and your home folder?"],
        options: &["no, exit", "yes, i trust this repository and my home folder"],
        foot: &[],
        ends: Ends::Hints,
    },
    Ask {
        id: "claude.folder_trust_worktrees",
        harness: "claude",
        kind: Kind::FolderTrust,
        says: &["trust every worktree listed in this folder, now or later?"],
        options: &["no, exit", "yes, trust every listed worktree"],
        foot: &[],
        ends: Ends::Hints,
    },
    Ask {
        id: "claude.folder_trust_added",
        harness: "claude",
        kind: Kind::FolderTrust,
        says: &["add and trust this folder?"],
        options: &["yes, add it", "no, start without it", "no, exit"],
        foot: &[],
        ends: Ends::Hints,
    },
    // 2.1.332's words for it (2.1.356: "is this…").
    Ask {
        id: "claude.folder_trust_safety_check",
        harness: "claude",
        kind: Kind::FolderTrust,
        says: &["quick safety check", "is this a project you created or one you trust?"],
        options: &["no, exit", "yes, i trust this folder"],
        foot: &[],
        ends: Ends::Hints,
    },
    Ask {
        id: "claude.api_key",
        harness: "claude",
        kind: Kind::ApiKey,
        says: &["detected a custom api key in your environment", "do you want to use this api key?"],
        options: &["yes", "no (recommended)"],
        foot: &[],
        ends: Ends::Hints,
    },
    Ask {
        id: "claude.mcp",
        harness: "claude",
        kind: Kind::McpServers,
        says: &["new mcp server found in this project"],
        options: &["use this mcp server", "use this and all future mcp servers", "continue without using this mcp server"],
        foot: &[],
        ends: Ends::Hints,
    },
    // Two or more: a list to tick, then its button.
    Ask {
        id: "claude.mcp_several",
        harness: "claude",
        kind: Kind::McpServers,
        says: &["new mcp servers found in this project", "select any you wish to enable."],
        options: &["enable selected"],
        foot: &[],
        ends: Ends::Hints,
    },
    Ask {
        id: "claude.imports",
        harness: "claude",
        kind: Kind::Imports,
        says: &["allow external claude.md file imports?", "external imports:"],
        options: &["no, disable external imports", "yes, allow external imports"],
        foot: &[],
        ends: Ends::Hints,
    },
    Ask {
        id: "claude.theme",
        harness: "claude",
        kind: Kind::Theme,
        says: &["let's get started.", "choose the text style that looks best with your terminal"],
        options: &[
            "auto (match terminal)",
            "dark mode",
            "light mode",
            "dark mode (colorblind-friendly)",
            "light mode (colorblind-friendly)",
            "dark mode (ansi colors only)",
            "light mode (ansi colors only)",
        ],
        // The sample under the list.
        foot: &["1  function greet()", "2 -", "2 +", "3  }"],
        ends: Ends::Hints,
    },
    Ask {
        id: "claude.sign_in",
        harness: "claude",
        kind: Kind::SignIn,
        says: &["welcome to claude code v", "claude code can be used with your claude subscription", "select login method:"],
        options: &["claude account with subscription", "anthropic console account", "3rd-party platform"],
        foot: &[],
        ends: Ends::Nothing,
    },
    Ask {
        id: "claude.sign_in_link",
        harness: "claude",
        kind: Kind::SignIn,
        says: &["use the url below to sign in", "https://", "paste code here if prompted"],
        options: &[],
        foot: &[],
        ends: Ends::Row(&["esc to go back", "esc to clear"]),
    },
    Ask {
        id: "codex.sign_in",
        harness: "codex",
        kind: Kind::SignIn,
        says: &["welcome to codex", "choose how you want to use codex"],
        options: &["sign in with chatgpt", "sign in with device code", "sign in another way"],
        foot: &[],
        ends: Ends::Hints,
    },
    Ask {
        id: "codex.folder_trust",
        harness: "codex",
        kind: Kind::FolderTrust,
        says: &["folder access", "trust this folder? codex can read, edit, and run files here"],
        options: &["trust and continue", "back to agent command center"],
        foot: &[],
        ends: Ends::Hints,
    },
    Ask {
        id: "codex.update",
        harness: "codex",
        kind: Kind::Update,
        says: &["update available", "release notes:"],
        options: &["update now", "skip", "skip until next version"],
        foot: &[],
        ends: Ends::Hints,
    },
    Ask {
        id: "codex.hooks",
        harness: "codex",
        kind: Kind::Hooks,
        says: &["hooks need review", "hooks can run outside the sandbox"],
        options: &["review hooks", "trust all and continue", "continue without trusting"],
        foot: &[],
        ends: Ends::Hints,
    },
    Ask {
        id: "gemini.sign_in",
        harness: "gemini",
        kind: Kind::SignIn,
        says: &["how would you like to authenticate for this project?"],
        options: &["sign in with google", "use gemini api key", "vertex ai"],
        foot: &["no authentication method selected", "(use enter to select)", "terms of services and privacy notice", "https://geminicli.com/"],
        ends: Ends::Box,
    },
    Ask {
        id: "gemini.folder_trust",
        harness: "gemini",
        kind: Kind::FolderTrust,
        says: &["do you trust the files in this folder?", "trusting a folder allows gemini cli"],
        options: &["trust folder (", "trust parent folder (", "don't trust"],
        foot: &[],
        ends: Ends::Box,
    },
    Ask {
        id: "agy.sign_in",
        harness: "agy",
        kind: Kind::SignIn,
        says: &["welcome to the antigravity cli. you are currently not signed in", "select login method:"],
        options: &["continue with google", "use enterprise sso"],
        foot: &[],
        ends: Ends::Hints,
    },
    Ask {
        id: "agy.theme",
        harness: "agy",
        kind: Kind::Theme,
        says: &["welcome to antigravity cli!", "choose your color scheme:"],
        options: &[
            "terminal",
            "light",
            "solarized light",
            "colorblind-friendly light",
            "dark",
            "solarized dark",
            "colorblind-friendly dark",
            "tokyo night",
        ],
        foot: &["[next]", "(widen the terminal"],
        ends: Ends::Hints,
    },
    Ask {
        id: "agy.terms",
        harness: "agy",
        kind: Kind::Terms,
        says: &["terms of service & data use", "allowing google to collect and use my interactions data", "privacy policy:"],
        options: &[],
        foot: &["[previous]", "[done]"],
        ends: Ends::Hints,
    },
    Ask {
        id: "agy.folder_trust",
        harness: "agy",
        kind: Kind::FolderTrust,
        says: &["accessing workspace:", "do you trust the contents of this project?"],
        options: &["yes, i trust this folder", "no, exit"],
        foot: &[],
        ends: Ends::Hints,
    },
    Ask {
        id: "agy.settings",
        harness: "agy",
        kind: Kind::Settings,
        says: &["settings error", "nothing has been written to your file yet."],
        options: &["exit and fix manually", "continue with defaults this session", "overwrite the file with defaults"],
        foot: &[],
        ends: Ends::Hints,
    },
    Ask {
        id: "agy.sign_in_link",
        harness: "agy",
        kind: Kind::SignIn,
        says: &["your browser should open automatically", "https://accounts.google.com/"],
        options: &[],
        foot: &["copy and paste the url", "click here to authenticate", "if you aren't automatically redirected", "authorization code", "(1–"],
        ends: Ends::Hints,
    },
    Ask {
        id: "grok.sign_in",
        harness: "grok",
        kind: Kind::SignIn,
        says: &["approve in your browser to finish signing in", "make sure your browser shows this code"],
        options: &[],
        foot: &["click to copy sign-in url", "show full url", "hide full url", "waiting for approval"],
        ends: Ends::Row(&["ctrl+q"]),
    },
    // Its choices have no mark, only their keys: told apart by its words.
    Ask {
        id: "grok.folder_trust",
        harness: "grok",
        kind: Kind::FolderTrust,
        says: &["do you trust the contents of this directory?", "posing security risks"],
        options: &[],
        foot: &["yes, proceed", "no, quit"],
        ends: Ends::Row(&["grok build"]),
    },
    Ask {
        id: "cursor.sign_in",
        harness: "cursor",
        kind: Kind::SignIn,
        says: &["cursor agent", "press any key to log in"],
        options: &[],
        foot: &["press any key to log in"],
        ends: Ends::Row(&["press any key to log in"]),
    },
    Ask {
        id: "cursor.sign_in_link",
        harness: "cursor",
        kind: Kind::SignIn,
        says: &["signing in with the browser", "click this link to log in:", "https://cursor.com/login"],
        options: &[],
        foot: &["press q to show a qr code", "scan this qr code"],
        ends: Ends::Nothing,
    },
];

/// Codex explains each way to sign in under it.
const DESCRIBED: &[&str] = &["codex.sign_in"];
/// How many rows such an explanation may take.
const DESCRIPTION: usize = 3;

/// The start-up question open at the bottom of `harness`'s screen.
pub fn read(harness: &str, rows: &[String]) -> Option<StartPrompt> {
    let harness = if harness == "cursor-agent" { "cursor" } else { harness };
    find(rows, |a| a.harness == harness)
}

/// [`read`] for a shell a person started an agent in: any CLI's question.
pub fn read_any(rows: &[String]) -> Option<StartPrompt> {
    find(rows, |_| true)
}

/// [`read_any`] for a program that isn't known: only a question with
/// choices, never one told apart by its words alone.
pub fn read_any_menu(rows: &[String]) -> Option<StartPrompt> {
    find(rows, |a| !a.options.is_empty())
}

fn find(rows: &[String], wanted: impl Fn(&Ask) -> bool) -> Option<StartPrompt> {
    let screen = Screen::of(rows.iter().map(String::as_str));
    let beside = Screen::of(rows.iter().map(|r| beside_panel(r)));
    ASKS.iter().filter(|a| wanted(a)).find_map(|a| {
        let s = if a.harness == "agy" { &beside } else { &screen };
        if a.options.is_empty() {
            alone(a, s)
        } else {
            menu(a, s)
        }
    })
}

const EDGES: &[char] = &['│', '┃', '|', '╭', '╮', '╰', '╯', '─', '━', '╌', '┌', '┐', '└', '┘'];
const CURSORS: &[char] = &['❯', '›', '>', '●', '→'];

/// How far right a box must start to be a panel beside the question.
const PANEL_FROM: usize = 20;

/// A row without a panel drawn beside the question (Antigravity's color
/// preview).
fn beside_panel(row: &str) -> &str {
    let panel = row.char_indices().enumerate().find(|(n, (_, c))| *n >= PANEL_FROM && matches!(c, '│' | '╭' | '╰'));
    panel.map_or(row, |(_, (at, _))| &row[..at])
}

/// A row without the box around it.
#[derive(Debug, Clone, Copy)]
struct Line<'a> {
    text: &'a str,
    /// Where its words start (after a highlight's mark).
    column: usize,
    /// Where they end.
    end: usize,
    /// The bottom line of a box.
    closes: bool,
}

impl<'a> Line<'a> {
    fn of(row: &'a str) -> Self {
        let text = bare(row);
        let right = row.chars().rev().take_while(|c| EDGES.contains(c) || c.is_whitespace()).count();
        Line { text, column: column(row), end: row.chars().count().saturating_sub(right), closes: text.is_empty() && row.trim_start().starts_with(['╰', '└']) }
    }

    /// Its words without a highlight's mark.
    fn words(&self) -> &'a str {
        self.text.strip_prefix(CURSORS).map_or(self.text, str::trim_start)
    }
}

/// A screen's rows down to the last one that isn't blank, and how wide it
/// is, by its longest row.
struct Screen<'a> {
    rows: Vec<Line<'a>>,
    width: usize,
    /// It has no room left: what was above may have scrolled away.
    full: bool,
}

impl<'a> Screen<'a> {
    fn of(rows: impl Iterator<Item = &'a str>) -> Self {
        let mut width = 0;
        let mut rows: Vec<Line<'a>> = rows
            .map(|r| {
                width = width.max(r.trim_end().chars().count());
                Line::of(r)
            })
            .collect();
        let tall = rows.len();
        while rows.last().is_some_and(|l| l.text.is_empty() && !l.closes) {
            rows.pop();
        }
        Screen { full: rows.len() + 1 >= tall, rows, width }
    }

    /// Is row `i` the rest of the one above it: would its first word not
    /// have fitted there?
    fn wraps(&self, i: usize) -> bool {
        i > 0 && wraps(&self.rows[i - 1], &self.rows[i], self.width)
    }
}

/// A box and its padding take up to this much of a row.
const MARGIN: usize = 4;

fn wraps(above: &Line<'_>, below: &Line<'_>, width: usize) -> bool {
    let word = below.text.split_whitespace().next().map_or(0, |w| w.chars().count());
    word > 0 && !above.text.is_empty() && above.end + 1 + word > width.saturating_sub(MARGIN)
}

/// A row without the box around it; a row that is only a line reads blank.
fn bare(row: &str) -> &str {
    row.trim_matches(|c: char| EDGES.contains(&c) || c.is_whitespace())
}

fn column(row: &str) -> usize {
    row.chars().take_while(|c| EDGES.contains(c) || CURSORS.contains(c) || c.is_whitespace()).count()
}

/// A choice's row: is it highlighted, has it a number, and its label
/// without that or a tick mark.
fn choice(row: &str) -> (bool, bool, &str) {
    let (on, t) = match row.strip_prefix(CURSORS) {
        Some(t) => (true, t.trim_start()),
        None => (false, row),
    };
    let digits = t.bytes().take_while(u8::is_ascii_digit).count();
    let (numbered, t) = match t[digits..].strip_prefix(['.', ')']) {
        Some(rest) if digits > 0 => (true, rest.trim_start()),
        _ => (false, t),
    };
    (on, numbered, t.strip_prefix('✔').map_or(t, str::trim_start))
}

/// `label` starts with the words `want`, whole words, or is as much of them
/// as a narrow terminal has room for (`Dark mode (colorblind-f…`).
fn is_choice(label: &str, want: &str) -> bool {
    let cut = label.strip_suffix('…').map(str::to_lowercase);
    if cut.is_some_and(|l| l.len() >= 8 && want.starts_with(l.as_str())) {
        return true;
    }
    label.to_lowercase().strip_prefix(want).is_some_and(|rest| want.ends_with('(') || !rest.starts_with(char::is_alphanumeric))
}

/// A CLI's row of key hints: `enter to confirm · esc to cancel`, `enter
/// continue · esc back · ^c quit`, `↑/↓ Navigate`. Every part starts with a
/// key, and one of them with a key that has a name.
pub(crate) fn is_key_hints(row: &str) -> bool {
    const KEYS: &[&str] =
        &["enter ", "press enter ", "esc ", "tab ", "space ", "↑/↓ ", "←/→ ", "up/down ", "j/k ", "y/n ", "shift+", "ctrl+", "^c "];
    let l = bare(row).to_lowercase();
    let named = |p: &str| KEYS.iter().any(|k| p.starts_with(k));
    // `t trust all`, never a list's or a diff's mark.
    let letter = |p: &str| p.split_once(' ').is_some_and(|(k, _)| k.len() == 1 && k.starts_with(|c: char| c.is_ascii_alphanumeric()));
    let short = |p: &str| p.split_whitespace().count() <= 5;
    let parts = || l.split('·').map(str::trim).filter(|p| !p.is_empty());
    parts().any(named) && parts().all(|p| (named(p) || letter(p)) && short(p))
}

/// A row of key hints in which Enter answers something (`t trust all ·
/// enter review · esc close`): a menu or a list has the screen, not an
/// input box, where Enter sends.
fn enter_answers(row: &str) -> bool {
    const ANSWERS: &[&str] = &["continue", "confirm", "select", "review", "choose", "open", "toggle"];
    let l = bare(row).to_lowercase();
    is_key_hints(row)
        && l.contains('·')
        && l.split('·').any(|p| {
            let p = p.trim();
            let p = p.strip_prefix("press ").unwrap_or(p);
            p.strip_prefix("enter ").is_some_and(|w| ANSWERS.contains(&w.strip_prefix("to ").unwrap_or(w)))
        })
}

/// Is a menu or a list at the bottom of the screen, by its key hints
/// ([`enter_answers`]), whatever the rows they take? `status`: rows under
/// them that say something else (Antigravity's mode and model).
pub(crate) fn hints_answer(rows: &[String], status: usize) -> bool {
    let s = Screen::of(rows.iter().map(String::as_str));
    let last: Vec<usize> = (0..s.rows.len()).rev().filter(|&i| !s.rows[i].text.is_empty()).take(status + 3).collect();
    last.iter().take(status + 1).any(|&end| {
        let mut from = end;
        let mut said = s.rows[end].text.to_string();
        loop {
            if enter_answers(&said) {
                return true;
            }
            // The row above, when this one is its rest.
            if end - from >= 2 || !s.wraps(from) {
                return false;
            }
            from -= 1;
            said = format!("{} {said}", s.rows[from].text);
        }
    })
}

/// Are all of `says` in these rows, in order, whatever the line breaks?
fn all_said(rows: &[Line<'_>], says: &[&str]) -> bool {
    let text = rows.iter().filter(|r| !r.text.is_empty()).map(|r| r.text).collect::<Vec<_>>().join(" ").to_lowercase();
    let mut at = 0;
    says.iter().all(|s| match text[at..].find(s) {
        Some(i) => {
            at += i + s.len();
            true
        }
        None => false,
    })
}

/// The row the question starts on: the lowest from which all its words are
/// said before `to`.
fn starts_at(a: &Ask, rows: &[Line<'_>], to: usize) -> Option<usize> {
    if !all_said(&rows[..to], a.says) {
        return None;
    }
    (0..to).rev().find(|&i| all_said(&rows[i..to], a.says))
}

/// On a terminal too short for the whole question its first rows are gone:
/// then the last of its words, with all its choices and how it ends.
fn cut_off(a: &Ask, s: &Screen<'_>, to: usize) -> Option<usize> {
    let cut = a.says.len() > 1 && s.full;
    (cut && a.says.last().is_some_and(|w| all_said(&s.rows[..to], &[w]))).then_some(0)
}

fn menu(a: &Ask, s: &Screen<'_>) -> Option<StartPrompt> {
    (0..s.rows.len()).rev().find_map(|first| {
        let (options, cursor) = choices_from(a, s, first)?;
        let from = starts_at(a, &s.rows, first).or_else(|| cut_off(a, s, first))?;
        // Something is highlighted: a choice, what can be ticked above, or a
        // button below.
        let marked = |r: &Line<'_>| r.words().len() < r.text.len();
        (cursor.is_some() || s.rows[from..].iter().any(marked)).then(|| found(a, &s.rows, from, options, cursor))
    })
}

/// The choices of `a`, when they start on row `first` and the rest of the
/// screen is theirs: each choice in order, its own next rows, and after the
/// last only how that screen ends.
fn choices_from(a: &Ask, s: &Screen<'_>, first: usize) -> Option<(Vec<String>, Option<usize>)> {
    let described = DESCRIBED.contains(&a.id);
    let mut options: Vec<String> = Vec::new();
    let mut cursor = None;
    let mut column = 0;
    // Rows of explanation so far under the choice above; `None` under a
    // blank row.
    let mut under: Option<usize> = None;
    let mut i = first;
    while let Some(row) = s.rows.get(i) {
        if row.text.is_empty() {
            if row.closes {
                break;
            }
            under = None;
            i += 1;
            continue;
        }
        let (on, numbered, label) = choice(row.text);
        if let Some((label, next)) = a.options.get(options.len()).and_then(|want| whole_choice(s, i, label, want)) {
            if on && cursor.replace(options.len()).is_some() {
                return None;
            }
            options.push(label);
            (column, under, i) = (row.column, Some(0), next);
            continue;
        }
        let Some(n) = under else { break };
        let rest = !on && !numbered && s.wraps(i);
        if rest && n == 0 && row.column >= column {
            let label = options.last_mut()?;
            label.push(' ');
            label.push_str(row.text);
        } else if described && n < DESCRIPTION && !on && !numbered && (rest || row.column >= column) && !is_key_hints(row.text) {
            under = Some(n + 1);
        } else {
            break;
        }
        i += 1;
    }
    if options.len() < a.options.len() {
        return None;
    }
    let on_a_button = ends(a, s, i)?;
    (cursor.is_none() || !on_a_button).then_some((options, cursor))
}

/// The choice `want` starting on row `i` with `label`, over as many rows as
/// its known words need; the row after it.
fn whole_choice(s: &Screen<'_>, i: usize, label: &str, want: &str) -> Option<(String, usize)> {
    let mut whole = label.to_string();
    let mut next = i + 1;
    while !is_choice(&whole, want) {
        let more = want.strip_prefix(whole.to_lowercase().as_str()).is_some_and(|rest| rest.starts_with(' '));
        if !more || whole.is_empty() || next >= s.rows.len() || !s.wraps(next) {
            return None;
        }
        whole = format!("{whole} {}", s.rows[next].text);
        next += 1;
    }
    Some((whole, next))
}

/// Do the rows from `from` on end `a`'s screen: nothing but its key hints
/// and its own last rows, and the one it always draws? Is a button among
/// them highlighted?
fn ends(a: &Ask, s: &Screen<'_>, from: usize) -> Option<bool> {
    // A link's own rows, a code typed under it: one word each. Cursor's QR
    // code, or the "q" that asks for it.
    let one_word = |t: &str| match a.harness {
        "cursor" => is_qr(t) || t == "q",
        _ => a.options.is_empty() && !t.contains(char::is_whitespace),
    };
    let status = |row: &Line<'_>| a.harness == "agy" && row.column >= STATUS_FROM && row.text.contains(" · ");
    let last_row = |said: &str| matches!(a.ends, Ends::Row(w) if w.iter().any(|w| said.to_lowercase().starts_with(w)));
    let known = |row: &Line<'_>, said: &str| {
        let l = said.to_lowercase();
        status(row) || last_row(said) || is_key_hints(said) || one_word(said) || a.foot.iter().any(|f| l.starts_with(f))
    };
    let mut chunks: Vec<(Line<'_>, String)> = Vec::new();
    let mut on_a_button = false;
    for i in from..s.rows.len() {
        let row = s.rows[i];
        if row.text.is_empty() {
            continue;
        }
        // The rest of one of its own rows, wherever that was broken.
        let of_its_own = |said: &str| a.foot.iter().any(|f| f.strip_prefix(said.to_lowercase().as_str()).is_some_and(|rest| rest.starts_with(' ') || said.ends_with('-')));
        match chunks.last_mut() {
            Some((_, said)) if of_its_own(said) => {
                if !said.ends_with('-') {
                    said.push(' ');
                }
                said.push_str(row.words());
            }
            Some((above, said)) if !status(above) && !last_row(said) && !known(&row, row.words()) && s.wraps(i) => {
                said.push(' ');
                said.push_str(row.words());
            }
            _ => chunks.push((row, row.words().to_string())),
        }
        on_a_button |= row.words().len() < row.text.len() && row.words().starts_with('[');
    }
    let ended = match a.ends {
        Ends::Hints => chunks.iter().rev().find(|(row, _)| !status(row)).is_some_and(|(_, said)| is_key_hints(said)),
        Ends::Box => s.rows.last().is_some_and(|l| l.closes),
        Ends::Row(_) => chunks.last().is_some_and(|(_, said)| last_row(said)),
        Ends::Nothing => true,
    };
    (ended && chunks.iter().all(|(row, said)| known(row, said))).then_some(on_a_button)
}

/// A row of a QR code.
pub(crate) fn is_qr(row: &str) -> bool {
    row.contains(['▀', '▄', '█']) && row.chars().all(|c| c.is_whitespace() || matches!(c, '▀' | '▄' | '█'))
}

/// Antigravity writes its mode and model at the right of its last row.
const STATUS_FROM: usize = 14;

/// A question with no choices: its words, then nothing but its last rows.
fn alone(a: &Ask, s: &Screen<'_>) -> Option<StartPrompt> {
    let from = starts_at(a, &s.rows, s.rows.len())?;
    let said = (from..s.rows.len()).find(|&i| all_said(&s.rows[from..=i], a.says))?;
    // The row its last words are on may be all it draws last.
    let last_words_end_it = matches!(a.ends, Ends::Row(w) if w.iter().any(|w| s.rows[said].text.to_lowercase().starts_with(w)));
    let rest = if last_words_end_it { said } else { said + 1 };
    let mut rest = rest;
    while !last_words_end_it && s.rows.get(rest).is_some_and(|r| !r.text.is_empty()) && s.wraps(rest) {
        rest += 1;
    }
    ends(a, s, rest)?;
    Some(found(a, &s.rows, from, Vec::new(), None))
}

fn found(a: &Ask, rows: &[Line<'_>], from: usize, options: Vec<String>, cursor: Option<usize>) -> StartPrompt {
    let text = rows[from..].iter().filter(|r| !r.text.is_empty()).map(|r| r.words().to_string()).collect();
    StartPrompt { id: a.id, harness: a.harness, kind: a.kind, options, cursor, text }
}

#[cfg(test)]
#[path = "start_prompt_tests.rs"]
mod tests;
