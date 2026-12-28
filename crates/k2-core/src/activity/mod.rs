//! The per-session activity row and its state machine
//! (prd-daemon-activity-and-thread-working-v1 S2: DA19–DA26, DA29–DA32).
//!
//! Pure and clock-injected: every entry point takes `now` (unix ms, the
//! daemon's receipt clock), nothing here reads the time, the disk, a
//! process, or the database. The daemon's `activity_store` owns one
//! [`Row`] per live v2 session and performs the side effects a
//! [`Change`] asks for (the `workspace_sessions.status` lock release,
//! the compat lifecycle emits, the Active touch).
//!
//! - [`row`]: the row, its vocabulary, and its JSON (§7.2).
//! - [`claude`]: Claude hook envelopes → lead state and roster (§6.1).
//! - [`fold`]: lead + roster → display and reason, then decay (§6.2).
//! - [`ends`]: the explicit ends (§5.4): inventory reconcile, the owed
//!   lease, interrupt inference, process exits.
//! - [`lock`]: when the row may touch the session lock (DA32).
//! - [`transcript`]: transcript records → evidence (S3: DA27, A16, A19).
//! - [`asks`]: when a prompt is over: the terminal says it, no hook does.
//! - [`screen`]: the interrupt-marker scan for titleless CLIs (S3: A13).
//! - [`prompt_screen`]: is a permission prompt or a question open on the
//!   screen, or the input box? (0.47.5: a message never answers a prompt)
//! - [`start_prompt`]: which question a CLI asks before it starts (accept
//!   a mode, sign in, trust the folder, update). (0.47.7)
//! - [`terminal_says`]: what a terminal sends that nobody typed.
//! - [`tools`]: which tool calls are shell commands (the per-turn
//!   `tools` / `commands` counts, [`Row::turn_counts`]).
//! - [`protocol`]: the agent pane's events (S5a): the one source a pane
//!   session's row hears.
//!
//! Silence is never "done" (DA3): no timer moves a row to `idle`. Time
//! only decays a row to `unverifiable` ([`row::STALE_AFTER_MS`]) or ends
//! a lease that was taken on evidence (the owed notification, the
//! Ctrl-C settle).
//!
//! Seams for later slices: [`Evidence::Transcript`] (S3 feeds it from the
//! transcript follower; [`Evidence::TranscriptInterrupt`] and
//! [`Evidence::TranscriptTurnEnd`] are the same ends without a record),
//! [`Row::set_transcript_resolvable`] (S3), [`Change`] and
//! [`Row::to_json`] (S4's `activity_changed` and snapshot), and
//! [`Change::turn_ended`] (S6's Thread turn tracker).

mod asks;
pub mod claude;
pub mod ends;
pub mod fold;
pub mod lock;
mod input_box;
pub mod prompt_screen;
pub mod protocol;
pub mod row;
pub mod screen;
pub mod start_prompt;
pub mod terminal_says;
pub mod tools;
pub mod transcript;

pub use asks::WaitsOnPerson;
pub use ends::KeyInput;
pub use protocol::{ProtocolOutcome, ProtocolSignal};
pub use row::{
    Change, ChildKind, Display, EvidenceSource, LeadState, Outcome, Reason, Row, RowFacts,
    TitleSignal, TurnCounts, TurnEnded,
};
pub use transcript::{TranscriptReader, TranscriptSignal};

use crate::agent_hooks::envelope::HookEnvelope;

/// One piece of evidence (or one input) for a row.
#[derive(Debug, Clone, Copy)]
pub enum Evidence<'a> {
    /// An owner envelope from `POST /hook/event` (DA14 already passed).
    Hook(&'a HookEnvelope),
    /// A legacy `GET /hook/complete` bucket (`start` | `stop` |
    /// `permission`) from a live pane (DA13). No payload, no pid.
    LegacyHook(&'a str),
    /// The PTY title/bell observer (DA28). Counts only while the row has
    /// had no hook and no transcript evidence since registration.
    Title(TitleSignal),
    /// A client keystroke read in the daemon (DA26). Not evidence of the
    /// agent; it can only open an inference window.
    Key(KeyInput),
    /// S3 seam: a Claude transcript user record starting
    /// `[Request interrupted by user` (A16).
    TranscriptInterrupt,
    /// S3 seam: a transcript turn end (Claude `end_turn` with no hook for
    /// 5 s, Codex `task_complete`, Grok final assistant record).
    TranscriptTurnEnd,
    /// One record from the session's transcript (DA27). Drives the lead
    /// both ways only while the row has had no hook since registration;
    /// with hooks it is evidence, a cancel, or Claude's 5 s `end_turn`
    /// cross-check.
    Transcript(&'a TranscriptSignal),
    /// The screen marker scan (A13): `true` the harness's interrupt
    /// marker is on screen, `false` it has been gone 3 s. Counts only
    /// while the row has had no hook and no transcript evidence.
    Screen(bool),
    /// The terminal, looked at more than once: a prompt is open on it, by
    /// its key ([`prompt_screen::prompt_key`]), or `None`: the agent's input
    /// box is there and nothing is asked ([`asks`]). Evidence only when it
    /// ends a wait.
    Prompt(Option<u64>),
    /// The lead (`None`) or a subagent did something it can't do while its
    /// own prompt is open (a later tool call, the lead's Thread post), and
    /// the screen can't tell.
    MovedOn(Option<&'a str>),
    /// A question seen at that time (ms) may still be open, that no event told
    /// of: only the screen showed it, or the daemon was away
    /// ([`asks::went_on`]).
    AskedBefore(i64),
    /// A question that no event told of has stood on the screen since that
    /// time (ms), and it is another one than any before.
    ScreenAsks(i64),
    /// The pane's owner process exited or its pid was reused (DA14-6).
    OwnerReleased,
    /// The PTY child exited (`ChildExit`, or the 10 s liveness sweep).
    PtyExited,
    /// One agent pane event (S5a). The only evidence a pane session's row
    /// takes besides the process ends ([`protocol::muted`]).
    Protocol(ProtocolSignal<'a>),
}

#[cfg(test)]
mod replay;
