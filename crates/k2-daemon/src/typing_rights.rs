//! May this workspace's own process have something typed into that session?
//!
//! The one place that answers it ([`may_type`]), for every way text of an
//! agent, a sidecar, a job run or a shell tab gets into a live session:
//! a message, a held message that goes in later, a heartbeat, a signal.
//! - a person's shell tab: never, the own workspace's neither (what is typed
//!   there runs, with that person's rights);
//! - a session of the own workspace: yes;
//! - another workspace's: when the two are connected.
//!
//! **How it is asked.** Work a passport starts runs inside
//! [`for_workspace`]; the target is asked about before anything is woken
//! ([`target_stop`]), and the session at the moment of typing: in
//! `workspace_msg`'s stop before every write, and under all of them in
//! `LiveSession::write`. A message that waits keeps its sender's workspace
//! and is asked about again when it goes in; one whose sender isn't on
//! record doesn't go in ([`sent_by`]). A thread carries the work on with
//! [`hand_over`]. A person's work, and the server's own, names no workspace
//! and is not asked.
//!
//! A K5 Admin Agent is asked like any other agent; with its second switch
//! on it also reaches the agents it answers for (their main chats and
//! sidecars, [`crate::admin_agent::questions::may_manage`]).
//!
//! `typing_rights_tests.rs` lists every place that types into a session and
//! what it asks: a new one is red until it is listed there.

//! **Not under the database lock.** The question reads the session map, the
//! passports and the database, so whoever asks holds none of their locks: a
//! build with debug assertions stops at a question asked by a thread that
//! holds the shared database's ([`lock_free`]).

use std::cell::{Cell, RefCell};

use k2_core::session::SessionId;
use k2_core::terminal::DaemonPtySession;

use crate::session_lookup::LiveSession;
use crate::session_origin::SessionOrigin;
use crate::terminal_front::{self, Front};
use crate::workspace_msg::MsgTarget;

/// Why nothing is typed there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum No {
    /// A person's shell tab of the own workspace.
    ShellTab,
    /// Not a session this workspace can name: another workspace's it isn't
    /// connected to, or one nobody can place. Said as "no such target".
    Unknown,
    /// A command, and that session takes none from another workspace.
    Command,
    /// The agent's AI program isn't running there ([`front_stop`]).
    NoProgram,
}

/// The work a workspace's own process started.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Work {
    ws: String,
    /// Its text starts with a command for another workspace's agent
    /// ([`as_command`]).
    command: bool,
}

thread_local! {
    static WORK: RefCell<Option<Work>> = const { RefCell::new(None) };
    static AT_THE_TERMINAL: Cell<bool> = const { Cell::new(false) };
}

/// Run `f` for someone at the terminal's own door, which has asked for the
/// right to type in this very terminal.
pub(crate) fn at_the_terminal<R>(f: impl FnOnce() -> R) -> R {
    struct Back(bool);
    impl Drop for Back {
        fn drop(&mut self) {
            AT_THE_TERMINAL.set(self.0);
        }
    }
    let _back = Back(AT_THE_TERMINAL.replace(true));
    f()
}

/// Every question starts here: this thread holds no database lock.
fn lock_free() {
    debug_assert!(!k2_core::db::held_here(), "typing_rights is asked while this thread holds the database lock: ask before taking it, or after letting it go");
}

/// Puts the work that was current back.
pub(crate) struct Restore(Option<Work>);

impl Drop for Restore {
    fn drop(&mut self) {
        let before = self.0.take();
        WORK.with(|w| *w.borrow_mut() = before);
    }
}

fn set(work: Option<Work>) -> Restore {
    Restore(WORK.with(|w| w.replace(work)))
}

/// Run `f` as work of workspace `ws`'s own process: everything it types is
/// asked about. An empty id is a workspace that reaches nothing. `None`: a
/// person's work, or the server's.
pub(crate) fn for_workspace<R>(ws: Option<&str>, f: impl FnOnce() -> R) -> R {
    let _restore = set(ws.map(|w| Work { ws: w.trim().to_string(), command: false }));
    f()
}

/// `f`, still the current work's on whatever thread runs it. Work on
/// another thread is nobody's until it is handed over: every thread start in
/// a file that types is listed in `typing_rights_tests.rs`.
pub(crate) fn hand_over<R>(f: impl FnOnce() -> R) -> impl FnOnce() -> R {
    let work = WORK.with(|w| w.borrow().clone());
    move || {
        let _restore = set(work);
        f()
    }
}

/// The workspace the current work is for, inside [`for_workspace`].
pub(crate) fn sender() -> Option<String> {
    WORK.with(|w| w.borrow().as_ref().map(|w| w.ws.clone()))
}

// ── A command for another workspace's agent ──────────────────────────

/// The commands one workspace's agent may put in front of a message to
/// another's (`--command`).
const COMMANDS: [&str; 4] = ["/compact", "/clear", "/new", "/loop"];

/// May `command` go in front of `text` from `from` to another workspace's
/// agent? One of [`COMMANDS`], exactly, and the rest on its one line.
pub(crate) fn command_may_cross(command: &str, text: &str, from: &str) -> bool {
    let breaks = |s: &str| s.chars().any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'));
    COMMANDS.contains(&command) && !breaks(text) && !breaks(from)
}

/// Until the guard goes, what the current work types starts with a command:
/// it goes into another workspace's main session or sidecar only, and only
/// one that runs an AI program.
pub(crate) fn as_command() -> Restore {
    let work = WORK.with(|w| w.borrow().clone());
    set(work.map(|w| Work { command: true, ..w }))
}

/// Is the current work a command ([`as_command`])?
pub(crate) fn is_command() -> bool {
    WORK.with(|w| w.borrow().as_ref().is_some_and(|w| w.command))
}

/// A main session or a sidecar whose program is an AI CLI known here: not a
/// heartbeat's run, not an API's session, not any other program.
fn takes_commands(session: &DaemonPtySession) -> bool {
    let key = crate::v2_session_map::agent_name_for_session_id(&session.session_id).unwrap_or_default();
    let place = !key.is_empty() && !key.contains(":hb:") && !key.starts_with("api-");
    place && session.program.as_deref().is_some_and(|p| k2_core::workspace::provider_resume::provider_resume_for_command(p).is_some())
}

/// The way for a call for help, between an admin agent and an agent it looks
/// after ([`crate::admin_agent::questions::calls`]): messages only, into a main
/// chat, or from the admin agent also into a sidecar.
fn calls(ws: &str, there: Option<&str>, session: Option<&DaemonPtySession>) -> bool {
    let Some(there) = there.filter(|t| !is_command() && !AT_THE_TERMINAL.get() && crate::admin_agent::questions::calls::open(ws, t)) else { return false };
    let Some(session) = session else { return true };
    let main = crate::v2_session_map::agent_name_for_session_id(&session.session_id).as_deref() == Some(there);
    main || k2_core::admin_agent::answers_questions(ws) && crate::admin_agent::questions::agent_of(&session.session_id).as_deref() == Some(there)
}

/// The question.
pub(crate) fn may_type(ws: &str, session: &DaemonPtySession) -> Result<(), No> {
    let there = workspace_of(session);
    // At the terminal's own door, an admin agent with its second switch on
    // reaches the agents it answers for, as their person does (that door
    // writes its record row).
    let manages = || AT_THE_TERMINAL.get() && there.as_deref().is_some_and(|t| crate::admin_agent::questions::may_manage(ws, t, &session.session_id));
    if !reaches(ws, there.as_deref()) && !manages() && !calls(ws, there.as_deref(), Some(session)) {
        return Err(No::Unknown);
    }
    if is_shell_tab(session) {
        // Only the own one is called by its name.
        return Err(if there.as_deref() == Some(ws) { No::ShellTab } else { No::Unknown });
    }
    Ok(())
}

/// Does no AI program read a message there ([`front_stop`])? The last
/// question: who may type there, whether the agent is retired and whether its
/// pane takes the message are answered first.
pub(crate) fn no_program(session: &DaemonPtySession) -> bool {
    front_stop(session, terminal_front::look).is_err()
}

/// [`may_type_now`] and then [`front_stop`], right before `bytes` are
/// written: before the text and again before its Enter.
pub(crate) fn may_write_now(session: &DaemonPtySession, bytes: &[u8]) -> Result<(), No> {
    may_type_now(session)?;
    // Ctrl-C and Esc alone say nothing.
    if matches!(bytes, [0x03] | [0x1b]) { Ok(()) } else { front_stop(session, terminal_front::settled) }
}

/// [`may_type`] for the current work: always yes outside [`for_workspace`].
pub(crate) fn may_type_now(session: &DaemonPtySession) -> Result<(), No> {
    let Some(work) = WORK.with(|w| w.borrow().clone()) else { return Ok(()) };
    may_type(&work.ws, session)?;
    if work.command && !is_of(&work.ws, session) && !takes_commands(session) {
        return Err(No::Command);
    }
    Ok(())
}

/// A message is for an agent's AI program. A session whose own program isn't
/// a shell ends with that, and nothing is looked at. One that a shell started
/// (or that has no command) can be left at the shell's prompt: then only
/// somebody who may type in that terminal gets through. Where K5
/// can't tell what runs there, messages go in.
fn front_stop(session: &DaemonPtySession, look: impl FnOnce(&DaemonPtySession) -> Front) -> Result<(), No> {
    let at_it = AT_THE_TERMINAL.get() && sender().is_none();
    if !wraps_a_shell(session.program.as_deref(), &session.args) || at_it || person_may(session) || look(session) != Front::Prompt {
        return Ok(());
    }
    Err(No::NoProgram)
}

/// The current request is a person's own, and that login may type in this
/// terminal today: the owner and Admins, a Member by the terminal's own rule
/// ([`crate::session_origin::member_may_type`]), a Voice & Chat login never.
fn person_may(session: &DaemonPtySession) -> bool {
    use k2_core::connect_users::{can_manage_users, role_for_user, Role};
    let who = if sender().is_none() { crate::session_origin::request_opener() } else { None };
    who.is_some_and(|w| match w.strip_prefix("login:") {
        None => true,
        Some(user) => match role_for_user(user) {
            None | Some(Role::VoiceChat) => false,
            Some(role) if can_manage_users(role) => true,
            Some(_) => crate::session_origin::member_may_type(user, &session.session_id, session.program.as_deref()),
        },
    })
}

/// Why the current work may not even reach `target`, asked before a
/// session is looked for or started there.
pub(crate) fn target_stop(target: &MsgTarget) -> Option<No> {
    let ws = sender()?;
    lock_free();
    let there = match target {
        MsgTarget::Session { session_id } => match live(session_id) {
            Some(l) => return may_type_now(&l.0).err(),
            None => workspace_of_conversation(session_id),
        },
        MsgTarget::WorkspaceCanonical { path } | MsgTarget::Sidecar { path, .. } => {
            let db = k2_core::db::shared();
            let conn = db.lock();
            k2_core::workspace::agent_identity::resolve_project_id(&conn, path)
        }
    };
    (!reaches(&ws, there.as_deref()) && !calls(&ws, there.as_deref(), None)).then_some(No::Unknown)
}

/// Is `target` in the current work's own workspace? `true` outside
/// [`for_workspace`].
pub(crate) fn target_is_own(target: &MsgTarget) -> bool {
    let Some(ws) = sender() else { return true };
    lock_free();
    let there = match target {
        MsgTarget::Session { session_id } => live(session_id).and_then(|l| workspace_of(&l.0)).or_else(|| workspace_of_conversation(session_id)),
        MsgTarget::WorkspaceCanonical { path } | MsgTarget::Sidecar { path, .. } => {
            let db = k2_core::db::shared();
            let conn = db.lock();
            k2_core::workspace::agent_identity::resolve_project_id(&conn, path)
        }
    };
    there.as_deref() == Some(ws.as_str())
}

/// Who sent a recorded delivery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SentBy {
    /// A workspace's own process.
    Workspace(String),
    /// A person, the server, an API key, another server or a Postal address:
    /// each let in by its own rules.
    Others,
    /// Its record is missing, can't be read, or names an agent without its
    /// workspace: it doesn't go in.
    NotKnown,
}

/// What a sender is told of a message with no record of who sent it.
pub(crate) const NOT_RECORDED: &str = "Your message couldn't be recorded, so it wasn't delivered. Try again.";

/// Who sent delivery `id`, by its record. A delivery that never has one (a
/// Thread's, a heartbeat's, a notice: the id says which) is one of the
/// server's own; an agent's message always has one.
pub(crate) fn sent_by(id: &str) -> SentBy {
    lock_free();
    use k2_core::pane::origin::Origin;
    let row = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::hire::deliveries::get(&conn, id)
    };
    match row {
        Some(d) => match d.sender_workspace_id.filter(|w| !w.trim().is_empty()) {
            Some(ws) => SentBy::Workspace(ws),
            None if matches!(d.via.as_str(), "owner" | "api-key" | "federation" | "postal") => SentBy::Others,
            None => SentBy::NotKnown,
        },
        None if Origin::of(id) == Origin::Recorded => SentBy::NotKnown,
        None => SentBy::Others,
    }
}

/// May workspace `ws` write to session `session_id`, live or not? One that
/// isn't live is judged by its passport or its rows; with neither: no.
fn may_reach(ws: &str, session_id: &str) -> Result<(), No> {
    if let Some(l) = live(session_id) {
        return may_type(ws, &l.0);
    }
    lock_free();
    let there = crate::session_token::workspace_for_session(session_id)
        .or_else(|| crate::retire_guard::session_row_workspace(session_id))
        .or_else(|| workspace_of_row(session_id));
    if reaches(ws, there.as_deref()) { Ok(()) } else { Err(No::Unknown) }
}

/// [`may_reach`] for the current work: always yes outside [`for_workspace`].
pub(crate) fn may_reach_now(session_id: &str) -> Result<(), No> {
    match sender() {
        Some(ws) => may_reach(&ws, session_id),
        None => Ok(()),
    }
}

/// May a queued message go into session `session_id` now? Why not, for its
/// sender.
// Its caller, the pane link, exists on Unix only.
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) fn queued_may_go(delivery_id: &str, session_id: &str) -> Result<(), &'static str> {
    match sent_by(delivery_id) {
        SentBy::NotKnown => Err(NOT_RECORDED),
        SentBy::Workspace(ws) => may_reach(&ws, session_id).map_err(|_| "Its sender may not write to this agent."),
        SentBy::Others => Ok(()),
    }
}

/// Is live session `session` one of workspace `ws` itself?
pub(crate) fn is_of(ws: &str, session: &DaemonPtySession) -> bool {
    !ws.is_empty() && workspace_of(session).as_deref() == Some(ws)
}

fn reaches(ws: &str, there: Option<&str>) -> bool {
    lock_free();
    match there.map(str::trim).filter(|t| !t.is_empty()) {
        Some(t) => t == ws || k2_core::connections::are_local_peers(ws, t),
        None => false,
    }
}

fn live(session_id: &str) -> Option<LiveSession> {
    SessionId::parse(session_id).and_then(|s| crate::session_lookup::lookup_by_session_id(&s))
}

/// The workspace a live session belongs to: its passport's, else the one
/// its key or its rows name, else the one whose folder it runs in.
pub(crate) fn workspace_of(session: &DaemonPtySession) -> Option<String> {
    lock_free();
    let sid = session.session_id.to_string();
    let named = |s: Option<String>| s.map(|w| w.trim().to_string()).filter(|w| !w.is_empty());
    if let Some(ws) = named(crate::session_token::workspace_for_session(&sid)) {
        return Some(ws);
    }
    if let Some(key) = crate::v2_session_map::agent_name_for_session_id(&session.session_id) {
        // `<workspace id>` and `<workspace id>:hb:<name>`.
        let first = key.split([':', '/']).next().unwrap_or("").to_string();
        let known = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.query_row("SELECT 1 FROM projects WHERE id = ?1", [&first], |_| Ok(())).is_ok()
        };
        if known {
            return Some(first);
        }
        let row = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.query_row("SELECT project_id FROM workspace_tab_sessions WHERE agent_name = ?1 LIMIT 1", [&key], |r| r.get::<_, String>(0)).ok()
        };
        if let Some(ws) = named(row) {
            return Some(ws);
        }
    }
    if let Some(ws) = workspace_of_row(&sid) {
        return Some(ws);
    }
    let cwd = session.cwd.as_ref()?.to_string_lossy().into_owned();
    named(k2_core::agent_retirement::owner_of_path(&cwd).ok().flatten())
}

/// The workspace a conversation belongs to: the one it runs in now, else
/// the one that keeps it. `None`: nobody here knows it.
pub(crate) fn workspace_of_conversation(id: &str) -> Option<String> {
    lock_free();
    let running = crate::session_lookup::snapshot_all().into_iter().find(|(_, l)| {
        l.is_child_alive() && k2_core::workspace::provider_resume::argv_references_session(&l.args(), id)
    });
    running.and_then(|(_, l)| workspace_of(&l.0)).or_else(|| workspace_of_row(id))
}

/// May a heartbeat of workspace `ws` go on with conversation `id`? Not with
/// one that is another workspace's: by where it runs, by the records, or by
/// the folder its CLI kept for it. One nobody has heard of passes: it isn't
/// there to go on with, and each caller finds that out itself.
pub(crate) fn conversation_is_own(ws: &str, id: &str) -> bool {
    if let Some(home) = workspace_of_conversation(id) {
        return home == ws;
    }
    match k2_core::chat_history::folder_in_shared_store(id) {
        Some(folder) if folder.trim().is_empty() => false,
        Some(folder) => k2_core::agent_retirement::owner_of_path(&folder).ok().flatten().as_deref() == Some(ws),
        // Every other CLI keeps its conversations by folder, and is asked
        // for this workspace's.
        None => true,
    }
}

fn workspace_of_row(id: &str) -> Option<String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::workspace_session_handles::project_id_for_session_id(&conn, id).ok().flatten().filter(|w| !w.trim().is_empty())
}

/// A session where typed text runs as a command: a person's shell tab, the
/// shell a remote grant opened, any plain login shell, and any other tab
/// that isn't known to run an AI program (`tmux`, a shell started with
/// arguments). A sidecar is known by the record of its opening, also when a
/// wrapper starts its program (`npx`); a tab opened as a shell never has
/// one, whatever is started in it. A wrapper that is a shell itself can be
/// left at its prompt when the program ends, and which of the two waits
/// for input isn't known here: such a tab is a shell ([`wraps_a_shell`]).
fn is_shell_tab(session: &DaemonPtySession) -> bool {
    if crate::session_origin::of(&session.session_id) == Some(SessionOrigin::PersonShellTab) {
        return true;
    }
    use k2_core::workspace_session_handles::{is_harness_command, is_remote_shell_agent_name, is_tab_agent_name};
    let key = crate::v2_session_map::agent_name_for_session_id(&session.session_id).unwrap_or_default();
    if is_remote_shell_agent_name(&key) {
        return true;
    }
    // A sidecar is a tab too: opened as one, a known CLI, a custom model's,
    // or a pane.
    let ai = || {
        is_harness_command(session.program.as_deref())
            || k2_core::models::engine::is_agent_tab(&key)
            || k2_core::pane::sessions::pty_cache::entry(&session.session_id.to_string()).is_some()
            || k2_core::sidecar::opened_as_sidecar(&k2_core::db::shared().lock(), &key)
    };
    if is_tab_agent_name(&key) && (wraps_a_shell(session.program.as_deref(), &session.args) || !ai()) {
        return true;
    }
    // A plain login shell, whoever is on record as its opener.
    !k2_core::cli_folder_trust::needs_gate(session.program.as_deref(), &session.args, &std::collections::HashMap::new())
}

/// Programs with a prompt that runs what is typed.
const SHELLS: [&str; 26] = [
    "sh", "bash", "zsh", "dash", "fish", "ksh", "mksh", "csh", "tcsh", "ash", "rbash", "rzsh", "rksh", "busybox", "nu", "xonsh", "elvish", "pwsh", "powershell", "cmd",
    "wsl", "su", "tmux", "screen", "byobu", "zellij",
];

/// Is `word` a shell's name, or the path of one?
pub(crate) fn names_a_shell(word: &str) -> bool {
    let name = word.trim().rsplit(['/', '\\']).next().unwrap_or("").to_ascii_lowercase();
    let name = [".exe", ".cmd", ".bat"].iter().find_map(|e| name.strip_suffix(e)).unwrap_or(&name);
    SHELLS.contains(&name)
}

/// The program is a shell, or one that runs what it is handed (`env`,
/// `nohup`, `npx`) and is handed a shell: as a word of its own, or in the
/// command text after `-c`.
fn wraps_a_shell(program: Option<&str>, args: &[String]) -> bool {
    let Some(program) = program else { return true };
    if names_a_shell(program) {
        return true;
    }
    if !k2_core::models::review::runs_what_it_is_handed(program) {
        return false;
    }
    let in_text = |t: &str| t.split(|c: char| c.is_whitespace() || ";&|()'\"`".contains(c)).any(names_a_shell);
    args.iter().any(|a| names_a_shell(a)) || args.windows(2).any(|w| matches!(w[0].as_str(), "-c" | "--command" | "--call") && in_text(&w[1]))
}

#[cfg(all(test, unix))]
#[path = "typing_rights_tests.rs"]
mod tests;
