//! The agent pane's events as row evidence (§6.2; S5a): the `protocol`
//! source.
//!
//! A pane session's row is driven by the vendor's own protocol, through
//! the pane, and by nothing else: its hooks, transcript, title, keys and
//! screen are muted ([`super::row::RowFacts::protocol`], [`muted`]). The
//! turn events are exact, so the row follows them both ways:
//!
//! - `turn_started` makes the lead working and starts a turn; the same
//!   turn id again (the pane re-sends its turn after every hello) is
//!   evidence only, so `turnSeq` and the counts stay.
//! - `turn_ended` ends that turn with its outcome: `ok` → `turn_done`
//!   (success), `failed` and `refused` → `turn_failed` (failure: never
//!   done), `interrupted` → `interrupted` (cancelled). A `turn_ended` for a
//!   turn the row never saw start is a start that failed before the agent
//!   took the message: evidence only, no turn.
//! - A tool call in progress is on the lead's in-flight list
//!   (`tool_running`) and counts once by its item id; a shell command
//!   (`execute`, ACP's kind, or a known shell tool) counts as a command.
//! - An approval the agent asks a person for is `waiting`; its close
//!   returns to the running turn, or to idle with no turn.
//! - Anything else the pane reports (text, reasoning, a delta, an item
//!   outside a turn, the session, raw, an error) is evidence only: it keeps
//!   a long turn from decaying, and moves nothing.
//! - **A turn its source lost** ends with its end unknown
//!   (`stale`, no outcome: never done, never failed): at once on a
//!   hand-over to a new run ([`ProtocolSignal::Lost`]); after lost events
//!   ([`ProtocolSignal::Resync`]) only if the source does not re-declare it
//!   within [`RESYNC_GRACE_MS`] (its snapshot follows the gap and re-sends
//!   the turn in flight). A lost turn that is re-declared later opens
//!   again. Any wait closes with it.
//!
//! A protocol row decays to `unverifiable` at the silence window, not at
//! the 30 minutes a heuristic row gets ([`super::row::Row::stale_after_ms`]).

use super::claude::{lead_end, lead_waiting, lead_working};
use super::row::{EvidenceSource, LeadState, Outcome, Reason, Row};
use super::Evidence;

/// After lost events, how long the source has to re-declare its open turn
/// before the turn counts as lost. Its snapshot follows the gap marker in
/// the same stream, so this only covers a batch split between them.
pub const RESYNC_GRACE_MS: i64 = 30_000;

/// How a pane turn ended (the contract's `TurnOutcome`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProtocolOutcome {
    Ok,
    Failed,
    Interrupted,
    Refused,
}

impl ProtocolOutcome {
    /// The row's outcome and end reason (DA31's words; no new reason).
    pub fn row_end(self) -> (Outcome, Reason) {
        match self {
            ProtocolOutcome::Ok => (Outcome::Success, Reason::TurnDone),
            ProtocolOutcome::Failed | ProtocolOutcome::Refused => (Outcome::Failure, Reason::TurnFailed),
            ProtocolOutcome::Interrupted => (Outcome::Cancelled, Reason::Interrupted),
        }
    }
}

/// One pane event, as the row reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProtocolSignal<'a> {
    /// The agent began turn `turn_id`.
    TurnStarted { turn_id: &'a str },
    /// Turn `turn_id` ended.
    TurnEnded { turn_id: &'a str, outcome: ProtocolOutcome },
    /// A tool call of the turn, as it stands: `in_progress` while it runs.
    Tool { id: &'a str, tool: &'a str, command: bool, in_progress: bool },
    /// The agent asks a person: a question answered in words when
    /// `question`, else a permission.
    Waiting { question: bool },
    /// That request closed (answered or withdrawn).
    WaitingClosed,
    /// The source lost events and re-declares what is open next: a turn it
    /// does not re-declare within [`RESYNC_GRACE_MS`] is lost.
    Resync,
    /// The source can't report its open turn (a hand-over to a new run):
    /// the turn is lost, any wait closes.
    Lost,
    /// Anything else the pane reported: evidence only.
    Other,
}

/// The pane's id for the turn the row is following, and whether it ended.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProtocolTurn {
    pub id: String,
    pub ended: bool,
    /// Events were lost: the turn is lost unless re-declared by then.
    #[serde(default)]
    pub resync_until: Option<i64>,
    /// Ended because its source lost it, not by its own end: re-declared,
    /// it opens again.
    #[serde(default)]
    pub lost: bool,
}

/// ACP's tool kind for a shell command.
pub const ACP_EXECUTE: &str = "execute";

/// Is a pane tool call a shell command? ACP names its kind (`execute`);
/// another adapter may name the vendor's own shell tool.
pub fn is_command(tool: &str) -> bool {
    tool.trim() == ACP_EXECUTE || super::tools::is_command_tool(tool)
}

/// Inputs a protocol row ignores: every one but its own protocol and the
/// process ends (the PTY, the hook owner).
pub fn muted(ev: &Evidence<'_>) -> bool {
    !matches!(ev, Evidence::Protocol(_) | Evidence::PtyExited | Evidence::OwnerReleased)
}

/// Apply one protocol signal.
pub(crate) fn apply(row: &mut Row, signal: &ProtocolSignal<'_>, now: i64) {
    row.note_evidence(EvidenceSource::Protocol, now);
    match *signal {
        ProtocolSignal::TurnStarted { turn_id } => {
            if let Some(t) = row.protocol_turn.as_mut().filter(|t| t.id == turn_id) {
                // The same turn again (a snapshot re-sends it): it is still
                // in flight. A turn lost meanwhile opens again.
                t.resync_until = None;
                if t.lost {
                    t.lost = false;
                    t.ended = false;
                    lead_working(row, now);
                }
                return;
            }
            row.protocol_turn = Some(ProtocolTurn { id: turn_id.to_string(), ended: false, resync_until: None, lost: false });
            row.latch = None;
            row.pending_cancel = None;
            row.in_flight.clear();
            row.start_turn(now);
            lead_working(row, now);
        }
        ProtocolSignal::TurnEnded { turn_id, outcome } => {
            let ours = row.protocol_turn.as_mut().filter(|t| t.id == turn_id && !t.ended);
            let Some(turn) = ours else { return };
            turn.ended = true;
            turn.resync_until = None;
            let (outcome, reason) = outcome.row_end();
            if row.lead.state != LeadState::Idle {
                lead_end(row, outcome, reason, now);
            }
        }
        ProtocolSignal::Tool { id, tool, command, in_progress } => {
            if !open(row) {
                return;
            }
            row.note_tool(Some(id), command);
            row.in_flight.retain(|(t, _, _)| t != id);
            if in_progress {
                if row.in_flight.len() >= super::row::IN_FLIGHT_CAP {
                    row.in_flight.remove(0);
                }
                row.in_flight.push((id.to_string(), tool.to_string(), None));
            }
        }
        ProtocolSignal::Waiting { question } => lead_waiting(row, question, None, None, now),
        ProtocolSignal::WaitingClosed => {
            if row.lead.state != LeadState::Waiting {
                return;
            }
            if open(row) {
                lead_working(row, now);
            } else {
                idle_with_no_turn(row, now);
            }
        }
        ProtocolSignal::Resync => {
            if let Some(t) = row.protocol_turn.as_mut().filter(|t| !t.ended) {
                t.resync_until = Some(now + RESYNC_GRACE_MS);
            }
        }
        ProtocolSignal::Lost => lose(row, now),
        ProtocolSignal::Other => {}
    }
}

/// A request asked with no turn in flight closed: back to idle, no turn end.
fn idle_with_no_turn(row: &mut Row, now: i64) {
    row.lead.state = LeadState::Idle;
    row.lead.waiting = None;
    row.lead.since = now;
    row.lead_idle_since = Some(now);
}

/// The source lost its open turn: it ends `stale` with no outcome (never
/// done, never failed), and any wait closes.
fn lose(row: &mut Row, now: i64) {
    let had_turn = match row.protocol_turn.as_mut().filter(|t| !t.ended) {
        Some(t) => {
            t.ended = true;
            t.lost = true;
            t.resync_until = None;
            true
        }
        None => false,
    };
    if had_turn && row.lead.state != LeadState::Idle {
        lead_end(row, Outcome::None, Reason::Stale, now);
    } else if row.lead.state == LeadState::Waiting {
        idle_with_no_turn(row, now);
    }
}

/// The resync deadline (`ends::run_timers`): a turn not re-declared in
/// time is lost, at its deadline.
pub(crate) fn run_timer(row: &mut Row, now: i64) {
    if let Some(due) = next_timer(row).filter(|due| now >= *due) {
        lose(row, due);
    }
}

/// When [`run_timer`] has something to do.
pub(crate) fn next_timer(row: &Row) -> Option<i64> {
    row.protocol_turn.as_ref().filter(|t| !t.ended).and_then(|t| t.resync_until)
}

/// A turn is open on the row.
fn open(row: &Row) -> bool {
    row.protocol_turn.as_ref().is_some_and(|t| !t.ended)
}

#[cfg(test)]
mod tests {
    use super::super::row::{Display, RowFacts, STALE_AFTER_MS};
    use super::*;
    use crate::activity::{KeyInput, TitleSignal, TranscriptSignal};

    const WINDOW: i64 = 2 * 60 * 60 * 1000;

    fn row() -> Row {
        let facts = RowFacts {
            session_id: "s".into(),
            harness: "grok".into(),
            protocol: true,
            silence_window_ms: Some(WINDOW),
            ..Default::default()
        };
        Row::new(facts, 1_000)
    }

    fn p(r: &mut Row, s: ProtocolSignal<'_>, at: i64) -> crate::activity::Change {
        r.apply(Evidence::Protocol(s), at)
    }

    /// Test 1: working on `turn_started`, idle on `turn_ended`, for each
    /// outcome; a failed (or refused) turn is `turn_failed`/failure, never
    /// done.
    #[test]
    fn a_protocol_row_follows_the_turn_both_ways_for_each_outcome() {
        for (outcome, want) in [
            (ProtocolOutcome::Ok, (Outcome::Success, Reason::TurnDone)),
            (ProtocolOutcome::Failed, (Outcome::Failure, Reason::TurnFailed)),
            (ProtocolOutcome::Refused, (Outcome::Failure, Reason::TurnFailed)),
            (ProtocolOutcome::Interrupted, (Outcome::Cancelled, Reason::Interrupted)),
        ] {
            let mut r = row();
            let c = p(&mut r, ProtocolSignal::TurnStarted { turn_id: "t1" }, 2_000);
            assert_eq!((r.display, r.reason, r.lead.state), (Display::Working, Reason::TurnRunning, LeadState::Working), "{outcome:?}");
            assert_eq!(r.evidence_source, Some(EvidenceSource::Protocol));
            assert!(c.lead_started_working);
            assert_eq!(r.turn_seq, 1);
            let c = p(&mut r, ProtocolSignal::TurnEnded { turn_id: "t1", outcome }, 3_000);
            assert_eq!(r.lead.state, LeadState::Idle, "{outcome:?}");
            assert_eq!((r.lead.outcome, r.reason), want, "{outcome:?}");
            let ended = c.turn_ended.expect("a turn end");
            assert_eq!((ended.outcome, ended.reason), want, "{outcome:?}");
            assert_eq!(r.to_json()["evidenceSource"], "protocol");
        }
    }

    /// Test 3: the snapshot after a re-hello re-sends `turn_started` for
    /// the turn in flight: `turnSeq`, `turnStartedAt` and the counts stay.
    /// A repeated `turn_ended` ends nothing twice.
    #[test]
    fn a_repeated_turn_started_keeps_the_turn_and_its_counts() {
        let mut r = row();
        p(&mut r, ProtocolSignal::TurnStarted { turn_id: "t1" }, 2_000);
        p(&mut r, ProtocolSignal::Tool { id: "c1", tool: ACP_EXECUTE, command: true, in_progress: true }, 2_100);
        assert_eq!((r.reason, r.turn_counts().tools, r.turn_counts().commands), (Reason::ToolRunning, 1, 1));
        // The replay: the same turn and the same tool, again.
        p(&mut r, ProtocolSignal::TurnStarted { turn_id: "t1" }, 5_000);
        p(&mut r, ProtocolSignal::Tool { id: "c1", tool: ACP_EXECUTE, command: true, in_progress: true }, 5_001);
        assert_eq!((r.turn_seq, r.turn_started_at), (1, Some(2_000)), "the same turn");
        assert_eq!((r.turn_counts().tools, r.turn_counts().commands), (1, 1), "counted once");
        p(&mut r, ProtocolSignal::Tool { id: "c1", tool: ACP_EXECUTE, command: true, in_progress: false }, 5_100);
        assert_eq!(r.reason, Reason::TurnRunning, "the tool finished");
        let c = p(&mut r, ProtocolSignal::TurnEnded { turn_id: "t1", outcome: ProtocolOutcome::Ok }, 6_000);
        assert!(c.turn_ended.is_some());
        let again = p(&mut r, ProtocolSignal::TurnEnded { turn_id: "t1", outcome: ProtocolOutcome::Ok }, 6_100);
        assert!(again.turn_ended.is_none(), "ended once");
        let late = p(&mut r, ProtocolSignal::TurnStarted { turn_id: "t1" }, 6_200);
        assert_eq!((r.lead.state, r.turn_seq), (LeadState::Idle, 1), "an ended turn never starts again");
        assert!(!late.lead_started_working);
        // The next turn is a new one.
        p(&mut r, ProtocolSignal::TurnStarted { turn_id: "t2" }, 7_000);
        assert_eq!((r.turn_seq, r.turn_counts().tools), (2, 0));
    }

    /// A `turn_ended` for a turn the row never saw start is a start that
    /// failed before the agent took the message: no turn, and the turn in
    /// flight goes on.
    #[test]
    fn a_turn_ended_with_no_start_is_no_turn() {
        let mut r = row();
        let c = p(&mut r, ProtocolSignal::TurnEnded { turn_id: "never", outcome: ProtocolOutcome::Failed }, 2_000);
        assert!(c.turn_ended.is_none());
        assert_eq!((r.lead.state, r.turn_seq), (LeadState::Idle, 0));
        p(&mut r, ProtocolSignal::TurnStarted { turn_id: "t1" }, 3_000);
        p(&mut r, ProtocolSignal::TurnEnded { turn_id: "other", outcome: ProtocolOutcome::Failed }, 3_500);
        assert_eq!(r.lead.state, LeadState::Working, "another turn's failed start leaves this one running");
    }

    /// Test 2: a protocol row ignores a hook bucket, a title, a key, a
    /// transcript record and a screen marker; it still takes `PtyExited`.
    #[test]
    fn a_protocol_row_is_deaf_to_every_other_source_but_the_process() {
        let mut r = row();
        let inputs = [
            Evidence::LegacyHook("start"),
            Evidence::Title(TitleSignal::Working),
            Evidence::Key(KeyInput::CtrlC),
            Evidence::Transcript(&TranscriptSignal::Thinking),
            Evidence::TranscriptTurnEnd,
            Evidence::TranscriptInterrupt,
            Evidence::Screen(true),
        ];
        for ev in inputs {
            let c = r.apply(ev, 2_000);
            assert!(!c.changed, "{ev:?} changed the row");
            assert_eq!((r.lead.state, r.confirmed, r.evidence_at), (LeadState::Idle, false, None), "{ev:?}");
        }
        p(&mut r, ProtocolSignal::TurnStarted { turn_id: "t1" }, 3_000);
        for ev in [Evidence::LegacyHook("stop"), Evidence::Title(TitleSignal::Idle), Evidence::Screen(false), Evidence::TranscriptTurnEnd] {
            r.apply(ev, 4_000);
            assert_eq!(r.lead.state, LeadState::Working, "{ev:?} ended the turn");
            assert_eq!(r.evidence_at, Some(3_000), "{ev:?} is not evidence");
        }
        let c = r.apply(Evidence::PtyExited, 5_000);
        assert_eq!((r.lead.state, r.reason), (LeadState::Idle, Reason::PtyExited));
        assert!(c.turn_ended.is_some());
        // The same inputs reach a row that is not a protocol row.
        let mut typed = Row::new(RowFacts { session_id: "t".into(), harness: "grok".into(), ..Default::default() }, 1_000);
        typed.apply(Evidence::Title(TitleSignal::Working), 2_000);
        assert_eq!(typed.lead.state, LeadState::Working, "the title still speaks for a typed row");
    }

    /// A tool counts only inside a turn; `execute` (ACP) and a known shell
    /// tool count as commands.
    #[test]
    fn tools_count_in_a_turn_and_execute_is_a_command() {
        assert!(is_command("execute") && is_command("bash") && !is_command("read") && !is_command("edit"));
        let mut r = row();
        p(&mut r, ProtocolSignal::Tool { id: "x", tool: "read", command: false, in_progress: true }, 2_000);
        assert_eq!(r.turn_counts().tools, 0, "no turn: not counted");
        p(&mut r, ProtocolSignal::TurnStarted { turn_id: "t1" }, 3_000);
        p(&mut r, ProtocolSignal::Tool { id: "a", tool: "read", command: false, in_progress: true }, 3_100);
        p(&mut r, ProtocolSignal::Tool { id: "b", tool: "execute", command: true, in_progress: false }, 3_200);
        assert_eq!((r.turn_counts().tools, r.turn_counts().commands), (2, 1));
        // The in-flight list stays capped, as for hooks.
        let ids: Vec<String> = (0..super::super::row::IN_FLIGHT_CAP + 8).map(|i| format!("c{i}")).collect();
        for id in &ids {
            p(&mut r, ProtocolSignal::Tool { id: id.as_str(), tool: "read", command: false, in_progress: true }, 3_300);
        }
        assert_eq!(r.in_flight.len(), super::super::row::IN_FLIGHT_CAP);
        assert!(r.in_flight.last().is_some_and(|(id, _, _)| id == ids.last().unwrap()), "the newest kept");
    }

    /// An approval asked of a person is `waiting`; its close goes back to
    /// the turn, or to idle with no turn end when none runs.
    #[test]
    fn waiting_follows_the_request() {
        let mut r = row();
        p(&mut r, ProtocolSignal::TurnStarted { turn_id: "t1" }, 2_000);
        p(&mut r, ProtocolSignal::Waiting { question: false }, 2_100);
        assert_eq!((r.display, r.reason), (Display::Waiting, Reason::WaitingPermission));
        p(&mut r, ProtocolSignal::WaitingClosed, 2_200);
        assert_eq!(r.lead.state, LeadState::Working);
        p(&mut r, ProtocolSignal::TurnEnded { turn_id: "t1", outcome: ProtocolOutcome::Ok }, 2_300);
        p(&mut r, ProtocolSignal::Waiting { question: true }, 2_400);
        assert_eq!(r.reason, Reason::WaitingQuestion);
        let c = p(&mut r, ProtocolSignal::WaitingClosed, 2_500);
        assert_eq!(r.lead.state, LeadState::Idle);
        assert!(c.turn_ended.is_none(), "no turn ended: none ran");
    }

    /// An approval nobody answers goes on waiting, however long: its pane
    /// says when it closes. The screen isn't watched for its end, and the
    /// wait is never unconfirmed.
    #[test]
    fn a_request_nobody_answers_goes_on_waiting() {
        let mut r = row();
        p(&mut r, ProtocolSignal::TurnStarted { turn_id: "t1" }, 0);
        p(&mut r, ProtocolSignal::Waiting { question: false }, 100);
        assert!(!r.watch_screen() && r.watch_mark().is_none());
        assert_eq!(r.next_deadline(), None, "no timer ends it");
        let confirmed = |r: &Row| r.waits_on_person().map(|w| w.confirmed);
        r.tick(100 + 10 * WINDOW);
        assert_eq!((r.display, confirmed(&r), r.stale_since), (Display::Waiting, Some(true), None));
        p(&mut r, ProtocolSignal::WaitingClosed, 200 + 10 * WINDOW);
        assert_eq!((r.display, r.lead.state, confirmed(&r)), (Display::Working, LeadState::Working, None));
    }

    /// A protocol row decays at the silence window, not at 30 minutes;
    /// a typed row still decays at 30 minutes.
    #[test]
    fn a_protocol_row_decays_at_the_silence_window() {
        let mut r = row();
        p(&mut r, ProtocolSignal::TurnStarted { turn_id: "t1" }, 0);
        assert_eq!(r.next_deadline(), Some(WINDOW));
        r.tick(STALE_AFTER_MS + 1);
        assert_eq!(r.display, Display::Working, "30 minutes of silence is still working");
        r.tick(WINDOW - 1);
        assert_eq!(r.display, Display::Working);
        r.tick(WINDOW);
        assert_eq!((r.display, r.reason, r.stale_since), (Display::Unverifiable, Reason::StaleNoEvidence, Some(WINDOW)));
        p(&mut r, ProtocolSignal::Other, WINDOW + 5);
        assert_eq!(r.display, Display::Working, "any event brings it back");
        let mut typed = Row::new(RowFacts { session_id: "t".into(), harness: "grok".into(), ..Default::default() }, 0);
        typed.apply(Evidence::Title(TitleSignal::Working), 0);
        typed.tick(STALE_AFTER_MS);
        assert_eq!(typed.display, Display::Unverifiable, "a typed row: 30 minutes");
        // A protocol row with no window set uses the default.
        let mut bare = Row::new(RowFacts { session_id: "b".into(), protocol: true, ..Default::default() }, 0);
        p(&mut bare, ProtocolSignal::TurnStarted { turn_id: "t" }, 0);
        assert_eq!(bare.next_deadline(), Some(super::super::row::DEFAULT_SILENCE_WINDOW_MS));
    }

    /// A hand-over loses the open turn at once, `stale` with no
    /// outcome (never done or failed), and closes its wait; a wait with no
    /// turn just closes; with nothing open it changes nothing.
    #[test]
    fn a_lost_turn_ends_stale_with_no_outcome() {
        let mut r = row();
        p(&mut r, ProtocolSignal::TurnStarted { turn_id: "t1" }, 2_000);
        p(&mut r, ProtocolSignal::Waiting { question: false }, 2_100);
        let c = p(&mut r, ProtocolSignal::Lost, 2_200);
        assert_eq!((r.lead.state, r.lead.outcome, r.reason, r.display), (LeadState::Idle, Outcome::None, Reason::Stale, Display::Idle));
        let ended = c.turn_ended.expect("the turn ended");
        assert_eq!((ended.outcome, ended.reason), (Outcome::None, Reason::Stale));
        assert!(p(&mut r, ProtocolSignal::Lost, 2_300).turn_ended.is_none(), "nothing open: nothing changes");
        let mut w = row();
        p(&mut w, ProtocolSignal::Waiting { question: true }, 2_000);
        let c = p(&mut w, ProtocolSignal::Lost, 2_100);
        assert_eq!(w.lead.state, LeadState::Idle, "a wait with no turn closes");
        assert!(c.turn_ended.is_none(), "no turn ran");
    }

    /// After lost events a turn the source re-declares within
    /// the grace runs on; one it doesn't is lost at the grace; one
    /// re-declared after that opens again; one that ends meanwhile just
    /// ends.
    #[test]
    fn after_lost_events_only_a_re_declared_turn_runs_on() {
        let mut r = row();
        p(&mut r, ProtocolSignal::TurnStarted { turn_id: "t1" }, 2_000);
        p(&mut r, ProtocolSignal::Resync, 3_000);
        assert_eq!(r.next_deadline(), Some(3_000 + RESYNC_GRACE_MS));
        p(&mut r, ProtocolSignal::Other, 3_100);
        r.tick(3_000 + RESYNC_GRACE_MS - 1);
        assert_eq!(r.lead.state, LeadState::Working, "inside the grace");
        let c = r.tick(3_000 + RESYNC_GRACE_MS);
        assert_eq!((r.lead.state, r.reason), (LeadState::Idle, Reason::Stale), "not re-declared: lost");
        assert!(c.turn_ended.is_some());
        p(&mut r, ProtocolSignal::TurnStarted { turn_id: "t1" }, 40_000);
        assert_eq!(r.lead.state, LeadState::Working, "re-declared late: open again");
        // Re-declared in time: no deadline left, still working long after.
        let mut k = row();
        p(&mut k, ProtocolSignal::TurnStarted { turn_id: "t1" }, 2_000);
        p(&mut k, ProtocolSignal::Resync, 3_000);
        p(&mut k, ProtocolSignal::TurnStarted { turn_id: "t1" }, 3_100);
        assert_eq!(k.next_deadline(), Some(3_100 + WINDOW), "only the silence window");
        k.tick(3_000 + RESYNC_GRACE_MS + 1);
        assert_eq!((k.lead.state, k.turn_seq), (LeadState::Working, 1), "the same one turn");
        // Ended meanwhile: its own end, with its outcome.
        let mut e = row();
        p(&mut e, ProtocolSignal::TurnStarted { turn_id: "t1" }, 2_000);
        p(&mut e, ProtocolSignal::Resync, 3_000);
        p(&mut e, ProtocolSignal::TurnEnded { turn_id: "t1", outcome: ProtocolOutcome::Ok }, 3_100);
        assert_eq!(e.reason, Reason::TurnDone);
        assert_eq!(e.next_deadline(), None, "no resync left");
        // Nothing open: a gap sets nothing.
        let mut n = row();
        p(&mut n, ProtocolSignal::Resync, 3_000);
        assert_eq!(n.next_deadline(), None);
    }

    /// A row carried across a restart keeps the turn it follows, so
    /// the snapshot's `turn_started` is no new turn there either.
    #[test]
    fn a_carried_row_keeps_the_turn_id() {
        let mut r = row();
        p(&mut r, ProtocolSignal::TurnStarted { turn_id: "t1" }, 2_000);
        let mut back: Row = serde_json::from_value(serde_json::to_value(&r).unwrap()).unwrap();
        p(&mut back, ProtocolSignal::TurnStarted { turn_id: "t1" }, 9_000);
        assert_eq!((back.turn_seq, back.turn_started_at), (1, Some(2_000)));
        // An older carried row without the field reads as no turn yet.
        let mut v = serde_json::to_value(&r).unwrap();
        v.as_object_mut().unwrap().remove("protocol_turn");
        let old: Row = serde_json::from_value(v).unwrap();
        assert!(old.protocol_turn.is_none());
    }
}
