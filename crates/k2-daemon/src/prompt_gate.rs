//! Is a prompt open on this session's screen? (0.47.5)
//!
//! Text typed into a CLI's permission prompt or question menu is dropped,
//! and the Enter after it picks the highlighted option: a message could
//! approve a command nobody looked at. Even one key changes something
//! (Claude's prompt denies by itself after two minutes, and any key stops
//! that countdown). So nothing K2 types goes into a session while
//! [`open_prompt`] names one; `workspace_msg`'s one inject chokepoint asks
//! before the text and again before the Enter. A person's own keystrokes
//! (the grid socket) never come through here.
//!
//! Either signal is enough:
//! - **the screen**: the harness's own menu is the last thing on it
//!   ([`k2_core::activity::prompt_screen`]), or one of the start-up menus
//!   K2 already knew (grok's gate, Claude's Bypass Permissions accept, a
//!   folder trust dialog);
//! - **the activity row**: the agent, or one of its subagents, is waiting
//!   on a person (a PermissionRequest or a question hook). The screen wins
//!   when it plainly shows the input box, after [`ROW_GRACE_MS`] (the hook
//!   can arrive before the prompt is drawn), so a row that missed its end
//!   never holds for ever. On a screen K2 can't read the wait holds until it
//!   has ended, the agent's own or a subagent's, confirmed or not: no time
//!   limit lifts it. A late message is better than an Enter that approves
//!   what nobody looked at.
//!
//! And while a session is new, a screen that shows neither a question nor
//! its CLI's input box ([`OpenPrompt::Unclear`]) is never typed into on a
//! guess: it may be a start-up question K2 doesn't know. It is looked at
//! again for [`SETTLE`], and then the message waits like at a prompt, until
//! the session has proven itself once ([`proven`]). From then on only a
//! question K2 recognizes holds: a CLI that redraws its input box in an
//! update must not stop the messages to every agent that runs it.
//!
//! That wait ends after [`STARTS_WITHIN`]: a newer version of a CLI, or a
//! wrapper by its name, may draw its start in a way K2 doesn't know. The message
//! then goes in as it always did. While a menu has the bottom of the screen the
//! time doesn't run, and starts again when it is gone. An agent this daemon
//! didn't start, and a program K2 has no screen rules for, never waits for this.
//!
//! **Started with its first message on the command line** (a wake), a session is
//! starting until that first turn has begun ([`begun`]), whatever its screen
//! shows: a CLI that reads an old conversation can draw its input box and still
//! drop what is typed. What else comes for it waits, and the time above doesn't
//! end that ([`Look::late`]): its first turn always comes, so the sign does too.
//! Should the sign fail, its input box counts after [`STARTS_WITHIN`]. A CLI
//! that gives no sign, or whose input box can't be read, waits no longer than
//! that ([`waits_for_its_sign`]).
//!
//! [`look`] is the one place that decides whether K2 may type.
//!
//! It takes a session id, so an agent's pane, which has its own way to
//! hold a message, can skip it and use it once the raw CLI has the screen.

use k2_core::activity::prompt_screen::{self, ScreenSays};
use k2_core::session::SessionId;

use crate::session_lookup::{self, LiveSession};

/// How long a row that says "waiting" holds on its own while the screen
/// still shows an input box.
pub(crate) const ROW_GRACE_MS: i64 = 3_000;

/// How long a screen that shows neither a question nor the input box is
/// looked at again before a message waits for it.
const SETTLE: std::time::Duration = std::time::Duration::from_millis(1_000);

/// What says a prompt is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenPrompt {
    /// Its menu is on the screen.
    Screen,
    /// The activity row: the agent waits on a person.
    Row,
    /// Grok's permission gate.
    GrokGate,
    /// Claude's Bypass Permissions accept menu.
    BypassMenu,
    /// A CLI's folder trust dialog.
    TrustDialog,
    /// Nothing known on a new session's screen: neither a question nor the
    /// input box.
    Unclear,
}

/// The prompt open in session `id`, or `None` (also when it isn't live).
pub fn open_prompt(id: &SessionId) -> Option<OpenPrompt> {
    session_lookup::lookup_by_session_id(id).and_then(|live| open_prompt_in(&live))
}

/// [`open_prompt`] for a live session. Takes up to [`SETTLE`] while the
/// screen is unclear.
pub(crate) fn open_prompt_in(live: &LiveSession) -> Option<OpenPrompt> {
    settled_look(live).holds()
}

/// [`look`], again while the screen is unclear, for up to [`SETTLE`].
pub(crate) fn settled_look(live: &LiveSession) -> Look {
    let since = std::time::Instant::now();
    loop {
        let l = look(live);
        if !l.unclear || since.elapsed() >= SETTLE || !live.is_child_alive() {
            return l;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// How far apart two looks are that both see a new session's input box. A
/// start-up menu drawn line by line can look like one for a moment.
const CONFIRM: std::time::Duration = std::time::Duration::from_millis(300);

/// How long a new session may go without asking anything or showing its input
/// box before its messages go in all the same.
pub(crate) use k2_core::msg_hold::STARTS_WITHIN;

/// What was seen of a session's start.
#[derive(Debug, Clone, Copy)]
struct Start {
    /// Since when it has asked nothing: its start, or the last look that saw a
    /// question there.
    quiet: std::time::Instant,
    /// Since when every look has seen its input box.
    in_box: Option<std::time::Instant>,
    /// Its input box was seen twice in a row: it is ready, for good.
    ready: bool,
    /// Its first message was on its command line.
    first: bool,
}

/// Session `id` starts with its first message on its command line. Said
/// before anybody can find the session.
pub(crate) fn starts_with_message(id: &SessionId) {
    let now = std::time::Instant::now();
    STARTS.lock().entry(*id).or_insert(Start { quiet: now, in_box: None, ready: false, first: false }).first = true;
}

/// Did session `id` start with its first message on its command line, and
/// hasn't been seen past it?
pub(crate) fn waits_for_its_first_turn(id: &SessionId) -> bool {
    let first = STARTS.lock().get(id).is_some_and(|s| s.first);
    first && !session_lookup::lookup_by_session_id(id).is_some_and(|live| proven(&live))
}

/// Is `live`, started with its first message on its command line, still before
/// that turn: would it drop what is typed now?
pub(crate) fn is_starting(live: &LiveSession) -> bool {
    let first = STARTS.lock().get(&live.session_id()).is_some_and(|s| s.first);
    first && !proven(live) && (quiet_for(live) < STARTS_WITHIN || waits_for_its_sign(&harness_of(live)))
}

/// Has a turn of `live` begun since it started, by its CLI's own hook or
/// transcript? (An old conversation's turns don't count: its transcript is
/// read from its end.)
fn begun(live: &LiveSession) -> bool {
    crate::activity_store::with_row(&live.session_id().to_string(), |r| r.turn_seq > 0 && (r.had_hook() || r.had_transcript())).unwrap_or(false)
}

/// Every CLI K5 starts, and whether its hook or transcript says that a turn has
/// begun. A test holds it to the list of CLIs.
const TELLS_ITS_TURNS: &[(&str, bool)] = &[
    ("claude", true),
    ("codex", true),
    ("gemini", true),
    ("agy", true),
    ("cursor", true),
    ("grok", true),
    ("pi", false),
    ("hermes", false),
];

/// Does a session of `harness` that started with its first message wait for the
/// sign of its first turn without a time limit? Only where its input box can be
/// read too: a sign that fails must not keep messages for a day.
fn waits_for_its_sign(harness: &str) -> bool {
    prompt_screen::reads_input_box(harness) && TELLS_ITS_TURNS.contains(&(harness, true))
}

static STARTS: std::sync::LazyLock<parking_lot::Mutex<std::collections::HashMap<SessionId, Start>>> = std::sync::LazyLock::new(Default::default);

/// One look at `live`'s screen said `says`; `asks`: a question is open there.
pub(crate) fn note_look(live: &LiveSession, says: ScreenSays, asks: bool) {
    let (id, now) = (live.session_id(), std::time::Instant::now());
    let mut starts = STARTS.lock();
    let new = !starts.contains_key(&id);
    let s = starts.entry(id).or_insert(Start { quiet: live.0.started, in_box: None, ready: false, first: false });
    if asks {
        s.quiet = now;
    }
    s.in_box = matches!(says, ScreenSays::InputBox { .. }).then(|| s.in_box.unwrap_or(now));
    s.ready |= s.in_box.is_some_and(|since| now - since >= CONFIRM);
    // Now and then, the sessions that are gone.
    if new && starts.len().is_multiple_of(256) {
        let known: Vec<SessionId> = starts.keys().copied().collect();
        drop(starts);
        let gone: Vec<SessionId> = known.into_iter().filter(|id| session_lookup::lookup_by_session_id(id).is_none()).collect();
        STARTS.lock().retain(|id, _| !gone.contains(id));
    }
}

/// How long `live` has asked nothing.
fn quiet_for(live: &LiveSession) -> std::time::Duration {
    STARTS.lock().get(&live.session_id()).map_or(live.0.started, |s| s.quiet).elapsed()
}

#[cfg(test)]
pub(crate) fn listed_for_signs() -> Vec<&'static str> {
    TELLS_ITS_TURNS.iter().map(|(h, _)| *h).collect()
}

/// What a stopped daemon forgets of a session's start.
#[cfg(test)]
pub(crate) fn forget_start(id: &SessionId) {
    STARTS.lock().remove(id);
}

/// `live` has asked nothing for `ago` longer.
#[cfg(test)]
pub(crate) fn quiet_longer(live: &LiveSession, ago: std::time::Duration) {
    look(live);
    if let Some(s) = STARTS.lock().get_mut(&live.session_id()) {
        s.quiet -= ago;
    }
}

/// Has this session got past its CLI's start, once? A hook of it came, its
/// transcript has a turn, its input box was recognized twice in a row, or it
/// ran before this daemon did. One that goes on with an earlier conversation:
/// its input box, or a turn since (its hooks come before it reads what is
/// typed). One with its first message on its command line: that turn has begun.
/// Never a title: a CLI that checks for updates or signs in shows a spinner
/// there too.
pub(crate) fn proven(live: &LiveSession) -> bool {
    let s = &live.0;
    let resumed = || s.program.as_deref().is_some_and(|p| k2_core::workspace::provider_resume::resumes_conversation(p, &s.args));
    let ran = || crate::activity_store::with_row(&live.session_id().to_string(), |r| r.had_hook() || r.had_transcript());
    let (ready, first, quiet) = STARTS.lock().get(&live.session_id()).map_or((false, false, s.started), |s| (s.ready, s.first, s.quiet));
    if first {
        return begun(live) || ready && quiet.elapsed() >= STARTS_WITHIN;
    }
    ready || s.is_ptyd_adopted() || if resumed() { begun(live) } else { ran().unwrap_or(false) }
}

/// Does a just-started agent's first message wait for this screen: one of
/// its CLI's questions, or, with the hold on (0357), whatever a message waits
/// for?
pub(crate) fn first_message_waits(live: &LiveSession) -> bool {
    let l = look(live);
    l.says == ScreenSays::Prompt || l.holds().is_some() && crate::workspace_msg::hold_on(live)
}

/// One look at a session's screen.
pub(crate) struct Look {
    /// The prompt that is open.
    pub open: Option<OpenPrompt>,
    /// A question is open: that prompt, or, in a session that is starting, a
    /// menu K2 doesn't know.
    pub asks: bool,
    /// A new session of a CLI whose input box is known, with no prompt on its
    /// screen and that box not there (or seen only once so far).
    pub unclear: bool,
    /// Its first turn hasn't begun, longer than a CLI takes to start.
    pub late: bool,
    pub rows: Vec<String>,
    pub says: ScreenSays,
}

impl Look {
    /// Why nothing may be typed now.
    pub fn holds(&self) -> Option<OpenPrompt> {
        self.open.or(self.unclear.then_some(OpenPrompt::Unclear))
    }

    /// Nothing on the screen can be read, and the row says somebody waits for
    /// an answer there.
    pub fn cant_tell(&self) -> bool {
        self.open == Some(OpenPrompt::Row) && self.says == ScreenSays::Unknown
    }
}

pub(crate) fn look(live: &LiveSession) -> Look {
    // Blank right after a resize (the child hasn't repainted): the picture
    // from before it, as the first hello reads it. A prompt open then is
    // still open.
    let rows = crate::workspace_msg::screen_as_last_drawn(live);
    let harness = harness_of(live);
    let says = prompt_screen::read(&harness, &rows);
    let open = known_menu(&harness, &rows, says).or_else(|| decide(says, || waiting_ms(&live.session_id().to_string())));
    let menu = || !matches!(says, ScreenSays::InputBox { .. }) && prompt_screen::menu_at_the_bottom(&rows);
    let known = prompt_screen::reads_input_box(&harness);
    let first = STARTS.lock().get(&live.session_id()).is_some_and(|s| s.first);
    let starting = || (known || first) && !proven(live);
    let asks = open.is_some() || known && starting() && menu();
    note_look(live, says, asks);
    let (soon, sign) = (quiet_for(live) < STARTS_WITHIN, first && waits_for_its_sign(&harness));
    let unclear = open.is_none() && starting() && (asks || soon || sign);
    Look { open, asks, unclear, late: unclear && !asks && !soon, rows, says }
}

/// Rows with words under the last answer of a dialog, at most: its key hints,
/// and a mode or model row (three in every captured one).
const ROWS_AFTER_ANSWERS: usize = 4;

/// A prompt, menu or dialog K2 knows by its words. These come before the
/// input box: only what stands above one, where a transcript quotes it, is
/// not open. Nor is a dialog that isn't the last thing on the screen: its
/// words alone can be anybody's.
fn known_menu(harness: &str, rows: &[String], says: ScreenSays) -> Option<OpenPrompt> {
    let from = match says {
        ScreenSays::Prompt if harness != "grok" => return Some(OpenPrompt::Screen),
        ScreenSays::InputBox { to, .. } => to.min(rows.len()),
        _ => 0,
    };
    let rows = &rows[from..];
    let ends_with = |answer: fn(&str) -> bool| {
        let last = rows.iter().rposition(|r| answer(r));
        last.is_some_and(|i| rows[i + 1..].iter().filter(|r| r.contains(char::is_alphanumeric)).count() <= ROWS_AFTER_ANSWERS)
    };
    if harness == "grok" && crate::workspace_msg::screen_shows_grok_gate(rows) {
        Some(OpenPrompt::GrokGate)
    } else if says == ScreenSays::Prompt {
        Some(OpenPrompt::Screen)
    } else if crate::workspace_msg::screen_shows_claude_bypass_menu(rows) && ends_with(|r| r.to_lowercase().contains("yes, i accept")) {
        Some(OpenPrompt::BypassMenu)
    } else if crate::classify_routes::screen_shows_cli_trust_dialog(rows) && ends_with(crate::classify_routes::is_trust_answer_row) {
        Some(OpenPrompt::TrustDialog)
    } else {
        None
    }
}

/// What a session's screen says about a prompt, for the activity row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Shows {
    /// One is open: this one ([`prompt_screen::prompt_key`]).
    Prompt(u64),
    /// The agent's input box, and nothing is asked.
    Nothing,
    /// Another view, or a prompt that may not be drawn yet.
    CantTell,
}

/// [`open_prompt_in`], the way the row hears it: the same reading holds a
/// message and ends (or keeps) the row's wait.
pub(crate) fn shows(live: &LiveSession) -> Shows {
    let l = look(live);
    match (l.open, l.says) {
        (Some(OpenPrompt::Row), _) => Shows::CantTell,
        (Some(_), _) => Shows::Prompt(prompt_screen::prompt_key(&l.rows)),
        (None, ScreenSays::InputBox { .. }) if prompt_screen::reads_input_box(&harness_of(live)) => Shows::Nothing,
        (None, _) => Shows::CantTell,
    }
}

/// The two signals together. `waiting_ms`: how long the activity row has
/// said the agent waits on a person (`None`: it doesn't), read only when the
/// screen leaves it open.
fn decide(says: ScreenSays, waiting_ms: impl FnOnce() -> Option<i64>) -> Option<OpenPrompt> {
    match says {
        ScreenSays::Prompt => Some(OpenPrompt::Screen),
        ScreenSays::InputBox { .. } => waiting_ms().filter(|ms| *ms < ROW_GRACE_MS).map(|_| OpenPrompt::Row),
        ScreenSays::Unknown => waiting_ms().map(|_| OpenPrompt::Row),
    }
}

/// The agent CLI in `live`, as [`crate::activity_store::harness_for`]
/// names it.
fn harness_of(live: &LiveSession) -> String {
    crate::activity_store::harness_for(live.command().as_deref())
}

/// How long (ms) the session's agent, or a subagent of it, has waited on a
/// person, by its activity row.
fn waiting_ms(session: &str) -> Option<i64> {
    let now = chrono::Utc::now().timestamp_millis();
    crate::activity_store::with_row(session, |row| row.asked_at().or_else(|| row.waiting_since())).flatten().map(|at| (now - at).max(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn either_signal_holds_and_the_input_box_wins_after_the_grace() {
        let idle = ScreenSays::InputBox { from: 1, to: 2 };
        assert_eq!(decide(ScreenSays::Prompt, || None), Some(OpenPrompt::Screen), "the screen alone");
        assert_eq!(decide(ScreenSays::Unknown, || Some(60_000)), Some(OpenPrompt::Row), "the row alone");
        assert_eq!(decide(idle, || Some(ROW_GRACE_MS - 1)), Some(OpenPrompt::Row), "the hook came before the prompt was drawn");
        assert_eq!(decide(idle, || Some(ROW_GRACE_MS)), None, "the screen plainly shows the input box");
        assert_eq!(decide(idle, || None), None);
        assert_eq!(decide(ScreenSays::Unknown, || None), None, "another view, nobody waited on: as before");
    }

    /// A dialog drawn under an old input box is open, whatever its words for
    /// the highlighted row; one quoted above the real input box is not.
    #[test]
    fn a_known_dialog_comes_before_the_input_box() {
        let rule = "─".repeat(60);
        let rows = |s: &str| s.lines().map(str::to_string).collect::<Vec<_>>();
        let gate = |harness: &str, s: &str| {
            let rows = rows(s);
            known_menu(harness, &rows, prompt_screen::read(harness, &rows))
        };
        let trust = " Do you trust the files in this folder?\n\n /home/alice/demo\n\n > Yes, proceed\n   No, exit\n";
        let bypass = " WARNING: Claude Code running in Bypass Permissions mode\n\n > 1. No, exit\n   2. Yes, I accept\n";
        let old = format!("{rule}\n> what I asked before\n{rule}\n");
        let real = format!("\n{rule}\n❯ \n{rule}\n  ? for shortcuts");
        for dialog in [trust, bypass] {
            for above in ["", old.as_str()] {
                let s = format!("{above}{dialog}");
                assert!(gate("claude", &s).is_some(), "{s}");
                assert!(gate("shell", &s).is_some(), "{s}");
            }
            assert_eq!(gate("claude", &format!("{dialog}{real}")), None, "quoted above the input box");
        }
        assert_eq!(gate("claude", &real), None);
        // Quoted in the transcript, on a screen whose input box isn't known.
        let output = (1..=6).map(|n| format!("output line {n}\n")).collect::<String>();
        for dialog in [trust, bypass] {
            for harness in ["claude", "codex", "shell", "cursor"] {
                assert_eq!(gate(harness, &format!("{dialog}\n{output}» \n")), None, "{harness}: {dialog}");
            }
        }
    }
}
