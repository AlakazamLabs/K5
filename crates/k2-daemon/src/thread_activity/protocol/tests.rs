//! The strip for an agent pane session (S5a), on the pure
//! tracker with a fake row.

use std::cell::RefCell;

use k2_core::activity::row::ThreadChildCounts;
use k2_core::activity::{Display, LeadState, Reason};
use k2_core::pane::origin::Origin;
use k5_agent_proto::Event;
use serde_json::{json, Value};

use super::super::{guest_turn_body, BindKind, EndReason, Lifecycle, Out, RowSnap, Tracker, GUEST_TURN_KEYS};
use super::{thread_turn_of, tool_line_of};
use crate::turn_activity::Delivery;

const CONV: &str = "conv-1";
const ADDR: &str = "example-ws";
const SID: &str = "11111111-2222-4333-8444-555555555555";
const WINDOW: i64 = 2 * 60 * 60 * 1000;

/// A pane session's row as the strip reads it.
fn pane_snap(lead: LeadState, display: Display, turn: Option<i64>, end: Option<Reason>) -> RowSnap {
    RowSnap {
        lead,
        lead_since: turn.unwrap_or(0),
        lead_end_reason: end,
        display,
        turn_started_at: turn,
        evidence_at: turn,
        stale_since: None,
        waiting_question: false,
        waiting_subagent: false,
        waiting_since: None,
        waiting_unsure: false,
        subagents: 0,
        owed_subagents: 0,
        background: 0,
        children: Vec::new(),
        child_counts: ThreadChildCounts::default(),
        lifecycle: Lifecycle::Agent,
        protocol: true,
        stale_after_ms: WINDOW,
    }
}

struct Row(RefCell<RowSnap>);

impl Row {
    fn set(&self, s: RowSnap) {
        *self.0.borrow_mut() = s;
    }
    fn lookup(&self) -> impl Fn(&str) -> Option<RowSnap> + '_ {
        move |sid: &str| (sid == SID).then(|| self.0.borrow().clone())
    }
}

fn idle() -> RowSnap {
    pane_snap(LeadState::Idle, Display::Idle, None, None)
}

fn working(turn: i64) -> RowSnap {
    pane_snap(LeadState::Working, Display::Working, Some(turn), None)
}

fn ended(turn: i64, at: i64, reason: Reason) -> RowSnap {
    RowSnap { lead_since: at, evidence_at: Some(at), ..pane_snap(LeadState::Idle, Display::Idle, Some(turn), Some(reason)) }
}

fn delivery_id(turn: &str) -> String {
    Origin::Thread { addr: ADDR.into(), turn: turn.into() }.id_with(turn)
}

fn turn_started(pane_turn: &str, delivery: Option<&str>) -> Event {
    serde_json::from_value(json!({"kind": "turn_started", "turn_id": pane_turn, "delivery_id": delivery})).expect("turn_started")
}

fn turn_ended(pane_turn: &str, delivery: Option<&str>, outcome: &str) -> Event {
    serde_json::from_value(json!({"kind": "turn_ended", "turn_id": pane_turn, "delivery_id": delivery, "outcome": outcome, "outcome_source": "protocol"}))
        .expect("turn_ended")
}

fn tool(pane_turn: &str, id: &str, status: &str, input: Value) -> Event {
    serde_json::from_value(json!({
        "kind": "item",
        "turn_id": pane_turn,
        "item": {"id": id, "status": status, "body": {"kind": "tool_call", "tool": "execute", "title": "a command", "input": input}}
    }))
    .expect("item")
}

fn ends(out: &[Out]) -> Vec<String> {
    out.iter().filter_map(|o| o.body["end"]["reason"].as_str().map(str::to_owned)).collect()
}

/// The event JSON shape matches the contract (a wrong guess would make
/// every test below vacuous).
#[test]
fn the_test_events_are_the_contracts() {
    assert!(matches!(turn_started("p1", Some("d")), Event::TurnStarted(_)));
    assert!(matches!(turn_ended("p1", None, "ok"), Event::TurnEnded(_)));
    assert!(matches!(tool("p1", "c1", "in_progress", json!({})), Event::Item(_)));
    assert_eq!(thread_turn_of(&delivery_id("doc-1")).as_deref(), Some("doc-1"));
    let card = Origin::CardAnswer { addr: ADDR.into(), card: "doc-2".into() }.id_with("doc-2");
    assert_eq!(thread_turn_of(&card).as_deref(), Some("doc-2"));
    assert_eq!(thread_turn_of("m_abcdefghij"), None, "a recorded send names no Thread turn");
}

/// A Thread line to a pane binds by its delivery id (here before the
/// delivery even returned) and ends `done` at its own turn's end.
#[test]
fn a_thread_line_binds_by_its_delivery_id_and_ends_done() {
    let row = Row(RefCell::new(idle()));
    let mut t = Tracker::default();
    assert!(t.start(CONV, ADDR, "doc-1", &row.lookup(), 1_000).is_empty());
    // The pane took it and started its turn while the line was delivering.
    row.set(working(1_100));
    assert!(t.protocol(SID, &turn_started("p1", Some(&delivery_id("doc-1"))), 1_100, &row.lookup(), 1_100).is_empty(), "nothing before delivery");
    let out = t.delivered(CONV, "doc-1", Some(SID), &row.lookup(), 1_200);
    assert_eq!(out.len(), 1, "the strip opens: {out:?}");
    assert_eq!(out[0].body["state"], "working");
    assert!(out[0].guest.is_some(), "bound at once: never held for guests");
    // The turn ends: done, from the row's own end.
    row.set(ended(1_100, 5_000, Reason::TurnDone));
    let out = t.protocol(SID, &turn_ended("p1", Some(&delivery_id("doc-1")), "ok"), 5_000, &row.lookup(), 5_000);
    assert_eq!(ends(&out), ["done"]);
}

/// A line held while another turn runs (`waiting_in_turn`) does not end
/// when that turn ends (the unbound rule is off for a pane): it binds the
/// turn that later starts with its id, and ends after that one.
#[test]
fn a_held_line_binds_the_turn_that_starts_with_its_id() {
    let row = Row(RefCell::new(working(500)));
    let mut t = Tracker::default();
    t.start(CONV, ADDR, "doc-2", &row.lookup(), 1_000);
    let out = t.delivered(CONV, "doc-2", Some(SID), &row.lookup(), 1_100);
    assert!(out.is_empty(), "held: nothing of the busy turn shows, it is not this message's: {out:?}");
    // The other turn ends, well past the unbound floor.
    row.set(ended(500, 9_000, Reason::TurnDone));
    let out = t.row_changed(SID, &row.lookup(), 9_000);
    assert!(ends(&out).is_empty(), "the other turn's end ends nothing: {out:?}");
    let out = t.tick(&row.lookup(), 20_000);
    assert!(ends(&out).is_empty(), "nor does waiting: {out:?}");
    // The held line's own turn.
    row.set(working(21_000));
    let out = t.protocol(SID, &turn_started("p2", Some(&delivery_id("doc-2"))), 21_000, &row.lookup(), 21_000);
    assert!(ends(&out).is_empty());
    row.set(ended(21_000, 25_000, Reason::TurnDone));
    let out = t.protocol(SID, &turn_ended("p2", Some(&delivery_id("doc-2")), "ok"), 25_000, &row.lookup(), 25_000);
    assert_eq!(ends(&out), ["done"]);
}

/// The bite for the unbound rule: the same held line on a session that is
/// not a pane ends `unbound_turn_end` when the other turn ends.
#[test]
fn a_typed_session_keeps_the_unbound_rule() {
    let typed = |s: RowSnap| RowSnap { protocol: false, ..s };
    let row = Row(RefCell::new(typed(working(500))));
    let mut t = Tracker::default();
    t.start(CONV, ADDR, "doc-3", &row.lookup(), 1_000);
    t.delivered(CONV, "doc-3", Some(SID), &row.lookup(), 1_100);
    row.set(typed(ended(500, 9_000, Reason::TurnDone)));
    t.row_changed(SID, &row.lookup(), 9_000);
    let out = t.tick(&row.lookup(), 9_000 + super::super::UNBOUND_GRACE_MS);
    assert_eq!(ends(&out), ["done"]);
    assert_eq!(out[0].body["end"]["detail"], Reason::UnboundTurnEnd.as_str());
}

/// A tool item in progress is the `tool` phase with a redacted line, and
/// counts once however often the item is re-sent; its end goes back to
/// working. A failed turn ends `failed`.
#[test]
fn a_tool_item_is_the_tool_phase_with_a_redacted_line() {
    let row = Row(RefCell::new(idle()));
    let mut t = Tracker::default();
    t.start(CONV, ADDR, "doc-4", &row.lookup(), 1_000);
    t.delivered(CONV, "doc-4", Some(SID), &row.lookup(), 1_050);
    row.set(working(1_100));
    t.protocol(SID, &turn_started("p4", Some(&delivery_id("doc-4"))), 1_100, &row.lookup(), 1_100);
    let secret = "sk-abcdefghijklmnopqrstuvwxyz0123";
    let cmd = json!({ "command": format!("curl -H 'Authorization: Bearer {secret}' https://example.test") });
    let out = t.protocol(SID, &tool("p4", "c1", "in_progress", cmd.clone()), 1_200, &row.lookup(), 2_000);
    let b = &out.last().expect("a frame").body;
    assert_eq!((b["phase"].as_str(), b["stepKind"].as_str()), (Some("tool"), Some("cmd")), "{b}");
    let line = b["line"].as_str().expect("a line");
    assert!(line.starts_with("Running `curl"), "{line}");
    assert!(!line.contains(secret), "redacted: {line}");
    assert_eq!(b["tally"]["cmd"], 1);
    // The same item again (its output grew): counted once.
    t.protocol(SID, &tool("p4", "c1", "in_progress", cmd.clone()), 1_300, &row.lookup(), 3_000);
    let out = t.protocol(SID, &tool("p4", "c1", "completed", cmd), 1_400, &row.lookup(), 4_000);
    let b = &out.last().expect("a frame").body;
    assert_eq!(b["tally"]["cmd"], 1, "counted once: {b}");
    assert_ne!(b["phase"], "tool", "the tool finished");
    // One that finished before its first report counts too, once.
    t.protocol(SID, &tool("p4", "c2", "completed", json!({"command": "true"})), 1_500, &row.lookup(), 4_600);
    let out = t.protocol(SID, &tool("p4", "c2", "completed", json!({"command": "true"})), 1_600, &row.lookup(), 5_200);
    let b = &out.last().map(|o| o.body.clone()).unwrap_or_else(|| t.current(CONV, &row.lookup(), 5_300).expect("the turn"));
    assert_eq!(b["tally"]["cmd"], 2, "a fast tool counts once: {b}");
    row.set(ended(1_100, 6_000, Reason::TurnFailed));
    let out = t.protocol(SID, &turn_ended("p4", Some(&delivery_id("doc-4")), "failed"), 6_000, &row.lookup(), 6_000);
    assert_eq!(ends(&out), ["failed"], "a failed turn never shows as done");
}

/// The lines for ACP's tool kinds, in the hook path's words.
#[test]
fn acp_tool_kinds_read_as_the_hook_paths_lines() {
    let call = |tool: &str, input: Value, paths: &[&str]| -> String {
        let c: k5_agent_proto::ToolCall = serde_json::from_value(json!({"tool": tool, "title": "t", "input": input, "paths": paths})).unwrap();
        tool_line_of(&c)
    };
    assert_eq!(call("execute", json!({"command": "cargo test"}), &[]), "Running `cargo test`");
    assert_eq!(call("read", Value::Null, &["/w/example/src/lib.rs"]), "Reading `lib.rs`");
    assert_eq!(call("edit", json!({"path": "/w/example/a.rs"}), &[]), "Editing `a.rs`");
    assert!(call("search", json!({"pattern": "TODO"}), &[]).starts_with("Searching `TODO"));
    assert_eq!(call("think", Value::Null, &[]), "Using think");
}

/// A stalled link shows on the owner's frames only (`linkStalledSince`),
/// never on a guest's; it goes away when the link is back, with no line of
/// its own.
#[test]
fn a_stalled_link_shows_on_the_owner_frame_only() {
    let row = Row(RefCell::new(working(900)));
    let mut t = Tracker::default();
    t.start(CONV, ADDR, "doc-5", &row.lookup(), 1_000);
    row.set(working(1_100));
    t.protocol(SID, &turn_started("p5", Some(&delivery_id("doc-5"))), 1_100, &row.lookup(), 1_100);
    t.delivered(CONV, "doc-5", Some(SID), &row.lookup(), 1_200);
    let out = t.set_link_stalled(SID, Some(50_000), &row.lookup(), 50_000);
    let o = out.last().expect("a frame");
    assert_eq!(o.body["linkStalledSince"], 50_000, "{}", o.body);
    let g = o.guest.as_ref().expect("a guest frame");
    assert!(g.get("linkStalledSince").is_none(), "never in a guest frame: {g}");
    assert!(!GUEST_TURN_KEYS.contains(&"linkStalledSince"));
    assert!(guest_turn_body(&o.body).get("linkStalledSince").is_none());
    assert!(t.set_link_stalled(SID, Some(60_000), &row.lookup(), 60_000).is_empty(), "already stalled: nothing new");
    let out = t.set_link_stalled(SID, None, &row.lookup(), 70_000);
    let o = out.last().expect("a frame");
    assert_eq!(o.body["linkStalledSince"], Value::Null, "back: the line goes away");
    assert!(o.body["end"].is_null(), "and nothing else happens");
}

/// A start that failed before the agent took the message: its Thread turn
/// ends, as an undelivered line does. Held behind another turn, it never
/// showed, so it ends with no frame.
#[test]
fn a_failed_start_ends_the_thread_turn() {
    let row = Row(RefCell::new(working(500)));
    let mut t = Tracker::default();
    t.start(CONV, ADDR, "doc-6", &row.lookup(), 1_000);
    let opened = t.delivered(CONV, "doc-6", Some(SID), &row.lookup(), 1_100);
    assert!(opened.is_empty(), "held: nothing shows");
    assert!(t.turns.contains_key(CONV), "but the turn waits");
    let out = t.protocol(SID, &turn_ended("never-started", Some(&delivery_id("doc-6")), "failed"), 2_000, &row.lookup(), 2_000);
    assert!(out.is_empty(), "never shown, so no end frame: {out:?}");
    assert!(!t.turns.contains_key(CONV), "gone");
}

/// A24 for a pane: twice the row's silence window, not twice 30 minutes.
#[test]
fn a_pane_turn_goes_stale_at_twice_its_window() {
    let row = Row(RefCell::new(idle()));
    let mut t = Tracker::default();
    t.start(CONV, ADDR, "doc-7", &row.lookup(), 1_000);
    t.delivered(CONV, "doc-7", Some(SID), &row.lookup(), 1_000);
    row.set(working(1_000));
    t.protocol(SID, &turn_started("p7", Some(&delivery_id("doc-7"))), 1_000, &row.lookup(), 1_000);
    let past_typed = 1_000 + 2 * k2_core::activity::row::STALE_AFTER_MS + 1;
    assert!(ends(&t.tick(&row.lookup(), past_typed)).is_empty(), "an hour of silence ends nothing on a pane");
    assert_eq!(ends(&t.tick(&row.lookup(), 1_000 + 2 * WINDOW)), ["stale"]);
}

/// A pane turn that started and ended before the line's delivery returned
/// (a quick answer): the bind is to that exact turn, so the Thread turn is
/// over at delivery, never left waiting for a newer turn until A24.
#[test]
fn a_turn_over_before_delivery_returns_ends_the_thread_turn() {
    let row = Row(RefCell::new(idle()));
    let mut t = Tracker::default();
    t.start(CONV, ADDR, "doc-8", &row.lookup(), 1_000);
    row.set(working(1_100));
    t.protocol(SID, &turn_started("p8", Some(&delivery_id("doc-8"))), 1_100, &row.lookup(), 1_100);
    row.set(ended(1_100, 1_300, Reason::TurnDone));
    let out = t.protocol(SID, &turn_ended("p8", Some(&delivery_id("doc-8")), "ok"), 1_300, &row.lookup(), 1_300);
    // The turn_ended is not a failed start: the pending bind
    // from its turn_started keeps the Thread turn for delivery.
    assert!(ends(&out).is_empty(), "never delivery_failed: {out:?}");
    let pending = t.turns.get(CONV).expect("still there").pending_binds.clone();
    assert!(pending.iter().any(|(s, k, _)| s == SID && *k == BindKind::Delivery), "the pending bind waits: {pending:?}");
    t.delivered(CONV, "doc-8", Some(SID), &row.lookup(), 1_400);
    assert!(t.current(CONV, &row.lookup(), 1_500).is_none(), "over at delivery");
    assert_eq!(t.next_deadline(), None, "nothing left to wait for");
}

/// The worker's settle ends only a Thread turn no pane turn
/// took: a held line ends `delivery_failed` (or `done` when typed into the
/// raw CLI); a bound one, or one with a pending bind, is left to its own
/// pane turn's end.
#[test]
fn the_workers_settle_ends_only_an_untaken_line() {
    for reason in [EndReason::DeliveryFailed, EndReason::Done] {
        let row = Row(RefCell::new(working(500)));
        let mut t = Tracker::default();
        t.start(CONV, ADDR, "doc-9", &row.lookup(), 1_000);
        let opened = t.delivered(CONV, "doc-9", Some(SID), &row.lookup(), 1_100);
        assert!(opened.is_empty(), "held behind the busy agent's turn: nothing shows");
        assert!(t.settle_unbound("another-session", "doc-9", reason, &row.lookup(), 1_150).is_empty(), "another session's settle");
        assert!(t.turns.contains_key(CONV), "another session's settle ends nothing");
        let out = t.settle_unbound(SID, "doc-9", reason, &row.lookup(), 1_200);
        assert!(out.is_empty(), "never shown, so no end frame: {out:?}");
        assert!(!t.turns.contains_key(CONV), "{reason:?}: ended");
    }
    // Bound: the pane took it; a late failure (its turn failed) ends nothing here.
    let row = Row(RefCell::new(idle()));
    let mut t = Tracker::default();
    t.start(CONV, ADDR, "doc-10", &row.lookup(), 1_000);
    t.delivered(CONV, "doc-10", Some(SID), &row.lookup(), 1_050);
    row.set(working(1_100));
    t.protocol(SID, &turn_started("p10", Some(&delivery_id("doc-10"))), 1_100, &row.lookup(), 1_100);
    assert!(t.settle_unbound(SID, "doc-10", EndReason::DeliveryFailed, &row.lookup(), 1_200).is_empty(), "bound: its own turn ends it");
    assert!(t.current(CONV, &row.lookup(), 1_300).is_some());
    // A pending bind (started while the line was still delivering) too.
    let row = Row(RefCell::new(idle()));
    let mut t = Tracker::default();
    t.start(CONV, ADDR, "doc-11", &row.lookup(), 1_000);
    row.set(working(1_100));
    t.protocol(SID, &turn_started("p11", Some(&delivery_id("doc-11"))), 1_100, &row.lookup(), 1_100);
    // A turn never opened ends silently, so the frames can't tell: the
    // turn itself must still be there, its pending bind waiting.
    assert!(t.settle_unbound(SID, "doc-11", EndReason::DeliveryFailed, &row.lookup(), 1_200).is_empty(), "pending bind: taken");
    assert!(
        t.turns.get(CONV).is_some_and(|x| x.pending_binds.iter().any(|(s, k, _)| s == SID && *k == BindKind::Delivery)),
        "pending bind: the Thread turn stays for its delivery"
    );
}

/// A held line's Thread turn never counts another pane turn's
/// tools (here a turn already running when the line arrived); its own
/// turn's tools count once it starts with the line's id.
#[test]
fn a_held_turn_counts_only_its_own_pane_turns_tools() {
    let row = Row(RefCell::new(working(500)));
    let mut t = Tracker::default();
    t.start(CONV, ADDR, "doc-12", &row.lookup(), 1_000);
    t.delivered(CONV, "doc-12", Some(SID), &row.lookup(), 1_100);
    t.protocol(SID, &tool("other-turn", "c1", "in_progress", json!({"command": "make"})), 1_200, &row.lookup(), 1_200);
    assert!(t.current(CONV, &row.lookup(), 1_300).is_none(), "held: nothing shows");
    let tally = t.turns.get(CONV).expect("the held turn").tally;
    assert_eq!(tally.cmd, 0, "another turn's tool: {tally:?}");
    row.set(ended(500, 2_000, Reason::TurnDone));
    t.row_changed(SID, &row.lookup(), 2_000);
    row.set(working(2_100));
    t.protocol(SID, &turn_started("p12", Some(&delivery_id("doc-12"))), 2_100, &row.lookup(), 2_100);
    t.protocol(SID, &tool("p12", "c2", "in_progress", json!({"command": "make test"})), 2_200, &row.lookup(), 2_200);
    let body = t.current(CONV, &row.lookup(), 2_300).expect("its own turn");
    assert_eq!(body["tally"]["cmd"], 1, "its own turn's tool counts: {body}");
}

// ── only a turn's own Thread sees it ─────────

const CONV2: &str = "conv-2";
const ADDR2: &str = "other-ws";

/// A turn no Thread line started: a heartbeat's or the owner's own prompt
/// in the pane (its delivery id names no Thread turn).
fn untagged_started(pane_turn: &str) -> Event {
    serde_json::from_value(json!({"kind": "turn_started", "turn_id": pane_turn, "delivery_id": "m_abcdefghij"})).expect("turn_started")
}

fn delivery_id_at(addr: &str, turn: &str) -> String {
    Origin::Thread { addr: addr.into(), turn: turn.into() }.id_with(turn)
}

fn of_conv<'a>(out: &'a [Out], conv: &str) -> Vec<&'a Out> {
    out.iter().filter(|o| o.conversation_id == conv).collect()
}

/// A line held while another turn runs (a heartbeat's, with its
/// tools) shows nothing of that turn: no strip, no line, no count. Its own
/// turn opens the strip, shows its own tools and ends `done`.
#[test]
fn a_held_line_shows_nothing_of_another_turn() {
    let row = Row(RefCell::new(idle()));
    let mut t = Tracker::default();
    row.set(working(500));
    t.protocol(SID, &untagged_started("hb1"), 500, &row.lookup(), 500);
    t.protocol(SID, &tool("hb1", "c1", "in_progress", json!({"command": "make secret-target"})), 600, &row.lookup(), 600);
    t.start(CONV, ADDR, "doc-20", &row.lookup(), 1_000);
    let out = t.delivered(CONV, "doc-20", Some(SID), &row.lookup(), 1_100);
    assert!(out.is_empty(), "held: nothing of the heartbeat's turn shows: {out:?}");
    let out = t.protocol(SID, &tool("hb1", "c2", "in_progress", json!({"command": "make other-target"})), 1_200, &row.lookup(), 1_200);
    assert!(of_conv(&out, CONV).is_empty(), "nor its next tool: {out:?}");
    assert!(t.current(CONV, &row.lookup(), 1_300).is_none(), "no strip for a turn that isn't this line's");
    row.set(ended(500, 2_000, Reason::TurnDone));
    let out = t.protocol(SID, &turn_ended("hb1", None, "ok"), 2_000, &row.lookup(), 2_000);
    assert!(out.is_empty(), "its end ends nothing here: {out:?}");
    // The line's own turn.
    row.set(working(2_100));
    let out = t.protocol(SID, &turn_started("p20", Some(&delivery_id("doc-20"))), 2_100, &row.lookup(), 2_100);
    assert_eq!(of_conv(&out, CONV).len(), 1, "its own turn opens the strip: {out:?}");
    let out = t.protocol(SID, &tool("p20", "c3", "in_progress", json!({"command": "cargo test"})), 2_200, &row.lookup(), 2_700);
    let b = &out.last().expect("a frame").body;
    assert!(b["line"].as_str().is_some_and(|l| l.contains("cargo test")), "its own tool: {b}");
    assert_eq!(b["tally"]["cmd"], 1, "only its own turn's tool counts: {b}");
    row.set(ended(2_100, 3_000, Reason::TurnDone));
    let out = t.protocol(SID, &turn_ended("p20", Some(&delivery_id("doc-20")), "ok"), 3_000, &row.lookup(), 3_000);
    assert_eq!(ends(&out), ["done"]);
}

/// Two Threads on one pane. Thread A's turn runs with its tools;
/// Thread B's line, held behind it, shows none of them. When A's turn
/// ends, only A ends; B's own turn then shows only B's tools.
#[test]
fn a_second_thread_on_one_pane_sees_only_its_own_turn() {
    let row = Row(RefCell::new(idle()));
    let mut t = Tracker::default();
    t.start(CONV, ADDR, "doc-21", &row.lookup(), 1_000);
    row.set(working(1_100));
    t.protocol(SID, &turn_started("p21", Some(&delivery_id("doc-21"))), 1_100, &row.lookup(), 1_100);
    let out = t.delivered(CONV, "doc-21", Some(SID), &row.lookup(), 1_150);
    assert_eq!(of_conv(&out, CONV).len(), 1, "A's strip opens: {out:?}");
    t.protocol(SID, &tool("p21", "c1", "in_progress", json!({"command": "make build"})), 1_200, &row.lookup(), 1_700);
    t.start(CONV2, ADDR2, "doc-22", &row.lookup(), 1_800);
    let out = t.delivered(CONV2, "doc-22", Some(SID), &row.lookup(), 1_900);
    assert!(of_conv(&out, CONV2).is_empty(), "B is held behind A's turn: {out:?}");
    let out = t.protocol(SID, &tool("p21", "c2", "in_progress", json!({"command": "make lint"})), 2_000, &row.lookup(), 2_600);
    assert!(of_conv(&out, CONV2).is_empty(), "A's tools never reach B: {out:?}");
    let a = of_conv(&out, CONV);
    assert!(a.last().is_some_and(|o| o.body["line"].as_str().is_some_and(|l| l.contains("make lint"))), "A shows its own: {out:?}");
    assert!(t.current(CONV2, &row.lookup(), 2_700).is_none(), "no strip for B yet");
    row.set(ended(1_100, 3_000, Reason::TurnDone));
    let out = t.protocol(SID, &turn_ended("p21", Some(&delivery_id("doc-21")), "ok"), 3_000, &row.lookup(), 3_000);
    assert_eq!(ends(&of_conv(&out, CONV).into_iter().cloned().collect::<Vec<_>>()), ["done"], "A ends: {out:?}");
    assert!(of_conv(&out, CONV2).is_empty(), "B doesn't: {out:?}");
    row.set(working(3_100));
    let out = t.protocol(SID, &turn_started("p22", Some(&delivery_id_at(ADDR2, "doc-22"))), 3_100, &row.lookup(), 3_100);
    assert_eq!(of_conv(&out, CONV2).len(), 1, "B's own turn opens B: {out:?}");
    let out = t.protocol(SID, &tool("p22", "c3", "in_progress", json!({"command": "cargo test"})), 3_200, &row.lookup(), 3_700);
    let b = &of_conv(&out, CONV2).last().expect("a frame for B").body;
    assert!(b["line"].as_str().is_some_and(|l| l.contains("cargo test")), "{b}");
    assert_eq!(b["tally"]["cmd"], 1, "B counts only its own: {b}");
}

/// A guest's Thread turn whose follow-up waits for the next turn
/// never streams a turn no line of theirs started: the owner's own prompt
/// and a heartbeat after it hold the turn for guests (no guest frame) and
/// show none of their tools to anyone; the follow-up's own turn lifts it.
#[test]
fn a_guest_never_sees_a_turn_no_line_of_theirs_started() {
    let row = Row(RefCell::new(idle()));
    let mut t = Tracker::default();
    t.start(CONV, ADDR, "doc-23", &row.lookup(), 1_000);
    row.set(working(1_100));
    t.protocol(SID, &turn_started("p23", Some(&delivery_id("doc-23"))), 1_100, &row.lookup(), 1_100);
    let out = t.delivered(CONV, "doc-23", Some(SID), &row.lookup(), 1_150);
    assert!(out[0].guest.is_some(), "its own turn: guests see it");
    // A follow-up joins the running turn; the agent can't steer, so it
    // waits for the next turn (`waiting_in_turn`).
    t.start(CONV, ADDR, "doc-24", &row.lookup(), 1_500);
    t.delivered(CONV, "doc-24", Some(SID), &row.lookup(), 1_600);
    row.set(ended(1_100, 2_000, Reason::TurnDone));
    let out = t.protocol(SID, &turn_ended("p23", Some(&delivery_id("doc-23")), "ok"), 2_000, &row.lookup(), 2_000);
    assert!(ends(&out).is_empty(), "the follow-up is still to come: {out:?}");
    // The owner's own prompt in the pane, then a heartbeat.
    let mut seen = Vec::new();
    row.set(working(2_100));
    seen.extend(t.protocol(SID, &untagged_started("own1"), 2_100, &row.lookup(), 2_600));
    seen.extend(t.protocol(SID, &tool("own1", "c9", "in_progress", json!({"command": "cat private-notes"})), 2_200, &row.lookup(), 3_200));
    row.set(ended(2_100, 4_000, Reason::TurnDone));
    seen.extend(t.protocol(SID, &turn_ended("own1", None, "ok"), 4_000, &row.lookup(), 4_000));
    row.set(working(4_100));
    seen.extend(t.protocol(SID, &untagged_started("hb2"), 4_100, &row.lookup(), 4_600));
    seen.extend(t.protocol(SID, &tool("hb2", "c10", "in_progress", json!({"command": "grep secret-hb"})), 4_200, &row.lookup(), 5_200));
    for o in of_conv(&seen, CONV) {
        assert!(o.guest.is_none(), "held for guests: {o:?}");
        let line = o.body["line"].as_str().unwrap_or("");
        assert!(!line.contains("private-notes") && !line.contains("secret-hb"), "another turn's line: {}", o.body);
        assert!(o.body["end"].is_null(), "and it doesn't end: {}", o.body);
    }
    if let Some(b) = t.current_guest(CONV, &row.lookup(), 5_300) {
        assert_ne!(b["stepKind"], "cmd", "a guest's catch-up shows no other turn's step: {b}");
    }
    // The follow-up's own turn: guests see it again.
    row.set(ended(4_100, 6_000, Reason::TurnDone));
    t.protocol(SID, &turn_ended("hb2", None, "ok"), 6_000, &row.lookup(), 6_000);
    row.set(working(6_100));
    let mut out = t.protocol(SID, &turn_started("p24", Some(&delivery_id("doc-24"))), 6_100, &row.lookup(), 6_100);
    out.extend(t.protocol(SID, &tool("p24", "c11", "in_progress", json!({"command": "make docs"})), 6_200, &row.lookup(), 7_000));
    let last = out.last().expect("a frame");
    assert!(last.guest.is_some(), "its own turn: held no more: {out:?}");
    assert_eq!(last.guest.as_ref().expect("guest")["tally"]["cmd"], 1, "the guests' tally holds only their turns' tools");
    row.set(ended(6_100, 8_000, Reason::TurnDone));
    let out = t.protocol(SID, &turn_ended("p24", Some(&delivery_id("doc-24")), "ok"), 8_000, &row.lookup(), 8_000);
    assert_eq!(ends(&out), ["done"]);
}

/// A follow-up that joined a running turn and was not taken (the
/// worker settled it, or the pane reported its start failed) ends
/// nothing: the turn it joined runs on and ends with its pane turn.
#[test]
fn a_follow_up_not_taken_never_ends_the_running_turn() {
    let row = Row(RefCell::new(idle()));
    let mut t = Tracker::default();
    t.start(CONV, ADDR, "doc-25", &row.lookup(), 1_000);
    row.set(working(1_100));
    t.protocol(SID, &turn_started("p25", Some(&delivery_id("doc-25"))), 1_100, &row.lookup(), 1_100);
    t.delivered(CONV, "doc-25", Some(SID), &row.lookup(), 1_150);
    t.start(CONV, ADDR, "doc-26", &row.lookup(), 1_500);
    let out = t.settle_unbound(SID, "doc-26", EndReason::DeliveryFailed, &row.lookup(), 1_600);
    assert!(ends(&out).is_empty(), "the running turn is not the follow-up's to end: {out:?}");
    assert!(t.current(CONV, &row.lookup(), 1_650).is_some(), "it runs on");
    let out = t.protocol(SID, &turn_ended("never-26", Some(&delivery_id("doc-26")), "failed"), 1_700, &row.lookup(), 1_700);
    assert!(ends(&out).is_empty(), "nor a failed start of it: {out:?}");
    assert!(t.current(CONV, &row.lookup(), 1_750).is_some(), "it still runs");
    row.set(ended(1_100, 3_000, Reason::TurnDone));
    let out = t.protocol(SID, &turn_ended("p25", Some(&delivery_id("doc-25")), "ok"), 3_000, &row.lookup(), 3_000);
    assert_eq!(ends(&out), ["done"], "it ends with its own turn");
}

/// A follow-up steered into the running turn (the pane's ack names
/// that turn; no `turn_started` will carry its id) ends with that turn,
/// never left on "Working" until A24.
#[test]
fn a_steered_follow_up_ends_with_the_turn_it_joined() {
    let row = Row(RefCell::new(idle()));
    let mut t = Tracker::default();
    t.start(CONV, ADDR, "doc-27", &row.lookup(), 1_000);
    row.set(working(1_100));
    t.protocol(SID, &turn_started("p27", Some(&delivery_id("doc-27"))), 1_100, &row.lookup(), 1_100);
    t.delivered(CONV, "doc-27", Some(SID), &row.lookup(), 1_150);
    t.start(CONV, ADDR, "doc-28", &row.lookup(), 1_500);
    let out = t.took(SID, "doc-28", "p27", 1_550, &row.lookup(), 1_550);
    assert!(ends(&out).is_empty(), "{out:?}");
    t.delivered(CONV, "doc-28", Some(SID), &row.lookup(), 1_600);
    row.set(ended(1_100, 3_000, Reason::TurnDone));
    let out = t.protocol(SID, &turn_ended("p27", Some(&delivery_id("doc-27")), "ok"), 3_000, &row.lookup(), 3_000);
    assert_eq!(ends(&out), ["done"], "never left on working: {out:?}");
    // The bite: without the ack the follow-up may still be held for the
    // next turn, so the running turn's end ends nothing.
    let row = Row(RefCell::new(idle()));
    let mut t = Tracker::default();
    t.start(CONV, ADDR, "doc-27", &row.lookup(), 1_000);
    row.set(working(1_100));
    t.protocol(SID, &turn_started("p27", Some(&delivery_id("doc-27"))), 1_100, &row.lookup(), 1_100);
    t.delivered(CONV, "doc-27", Some(SID), &row.lookup(), 1_150);
    t.start(CONV, ADDR, "doc-28", &row.lookup(), 1_500);
    t.delivered(CONV, "doc-28", Some(SID), &row.lookup(), 1_600);
    row.set(ended(1_100, 3_000, Reason::TurnDone));
    let out = t.protocol(SID, &turn_ended("p27", Some(&delivery_id("doc-27")), "ok"), 3_000, &row.lookup(), 3_000);
    assert!(ends(&out).is_empty(), "no ack: waits for the follow-up's own turn: {out:?}");
}

/// A follow-up the pane held for the next turn binds that turn by
/// its id, even when the pane's ack for it (naming the new turn) comes
/// before the new turn's `turn_started`: the old turn's end ends nothing,
/// the new turn shows its own tools and ends `done`.
#[test]
fn a_held_follow_up_binds_its_own_next_turn() {
    let row = Row(RefCell::new(idle()));
    let mut t = Tracker::default();
    t.start(CONV, ADDR, "doc-29", &row.lookup(), 1_000);
    row.set(working(1_100));
    t.protocol(SID, &turn_started("p29", Some(&delivery_id("doc-29"))), 1_100, &row.lookup(), 1_100);
    t.delivered(CONV, "doc-29", Some(SID), &row.lookup(), 1_150);
    t.start(CONV, ADDR, "doc-30", &row.lookup(), 1_500);
    t.delivered(CONV, "doc-30", Some(SID), &row.lookup(), 1_600);
    row.set(ended(1_100, 3_000, Reason::TurnDone));
    let out = t.protocol(SID, &turn_ended("p29", Some(&delivery_id("doc-29")), "ok"), 3_000, &row.lookup(), 3_000);
    assert!(ends(&out).is_empty(), "the follow-up is still to come: {out:?}");
    // The ack for the next turn comes first; the turn is not over yet.
    let out = t.took(SID, "doc-30", "p30", 3_050, &row.lookup(), 3_050);
    assert!(ends(&out).is_empty(), "p30 hasn't even started: {out:?}");
    let out = t.tick(&row.lookup(), 3_100);
    assert!(ends(&out).is_empty(), "{out:?}");
    row.set(working(3_200));
    t.protocol(SID, &turn_started("p30", Some(&delivery_id("doc-30"))), 3_200, &row.lookup(), 3_200);
    let out = t.protocol(SID, &tool("p30", "c1", "in_progress", json!({"command": "make check"})), 3_300, &row.lookup(), 3_800);
    let b = &out.last().expect("a frame").body;
    assert!(b["line"].as_str().is_some_and(|l| l.contains("make check")), "{b}");
    row.set(ended(3_200, 5_000, Reason::TurnDone));
    let out = t.protocol(SID, &turn_ended("p30", Some(&delivery_id("doc-30")), "ok"), 5_000, &row.lookup(), 5_000);
    assert_eq!(ends(&out), ["done"]);
}

/// A steer into another turn (a fresh line taken into a heartbeat's turn,
/// by the ack): that turn is now the line's too, so it shows and ends with it.
#[test]
fn a_line_steered_into_another_turn_follows_that_turn() {
    let row = Row(RefCell::new(idle()));
    let mut t = Tracker::default();
    row.set(working(500));
    t.protocol(SID, &untagged_started("hb3"), 500, &row.lookup(), 500);
    t.start(CONV, ADDR, "doc-31", &row.lookup(), 1_000);
    t.took(SID, "doc-31", "hb3", 1_050, &row.lookup(), 1_050);
    let out = t.delivered(CONV, "doc-31", Some(SID), &row.lookup(), 1_100);
    assert_eq!(of_conv(&out, CONV).len(), 1, "the turn it went into shows: {out:?}");
    row.set(ended(500, 2_000, Reason::TurnDone));
    let out = t.protocol(SID, &turn_ended("hb3", None, "ok"), 2_000, &row.lookup(), 2_000);
    assert_eq!(ends(&out), ["done"]);
}

// ── a late ack, or a follow-up not taken, after another turn ──

/// Thread A's turn p40 with a follow-up (doc-41) joined and not yet
/// acked; p40 ends (`end`), then a private turn own1 starts on the same
/// pane. Returns the frames Thread A's guests were sent.
fn joined_then_own_turn(t: &mut Tracker, row: &Row, end: Reason) -> Vec<Out> {
    let mut seen = Vec::new();
    t.start(CONV, ADDR, "doc-40", &row.lookup(), 1_000);
    row.set(working(1_100));
    seen.extend(t.protocol(SID, &turn_started("p40", Some(&delivery_id("doc-40"))), 1_100, &row.lookup(), 1_100));
    seen.extend(t.delivered(CONV, "doc-40", Some(SID), &row.lookup(), 1_150));
    seen.extend(t.start(CONV, ADDR, "doc-41", &row.lookup(), 1_500));
    seen.extend(t.delivered(CONV, "doc-41", Some(SID), &row.lookup(), 1_600));
    row.set(ended(1_100, 2_000, end));
    let out = t.protocol(SID, &turn_ended("p40", Some(&delivery_id("doc-40")), "ok"), 2_000, &row.lookup(), 2_000);
    assert!(ends(&out).is_empty(), "the follow-up may still be held for the next turn: {out:?}");
    seen.extend(out);
    row.set(working(2_100));
    seen.extend(t.protocol(SID, &untagged_started("own1"), 2_100, &row.lookup(), 2_100));
    seen
}

/// The pane is asking the owner, for own1.
fn own_turn_asks(row: &Row) {
    row.set(RowSnap { lead_since: 2_300, evidence_at: Some(2_300), ..pane_snap(LeadState::Waiting, Display::Waiting, Some(2_100), None) });
}

fn asks_owner(b: &Value) -> bool {
    b["state"] == "needs-you" || b["phase"] == "waiting" || !b["waitingOn"].is_null() || b["state"] == "unverifiable"
}

/// The follow-up's steer ack comes after p40 ended and own1
/// started. Thread A ends at once, with p40's own end (here failed),
/// never waiting for own1 nor taking own1's end.
#[test]
fn a_late_steer_ack_ends_the_thread_turn_with_its_own_turns_end() {
    for (end, want) in [(Reason::TurnFailed, "failed"), (Reason::TurnDone, "done"), (Reason::Interrupted, "interrupted")] {
        let row = Row(RefCell::new(idle()));
        let mut t = Tracker::default();
        joined_then_own_turn(&mut t, &row, end);
        let out = t.delivery(SID, "doc-41", &Delivery::Took { turn_id: Some("p40") }, 2_200, &row.lookup(), 2_200);
        assert_eq!(ends(&of_conv(&out, CONV).into_iter().cloned().collect::<Vec<_>>()), [want], "at once, with p40's end: {out:?}");
        assert!(t.current(CONV, &row.lookup(), 2_250).is_none(), "nothing left open through own1");
        // own1 ends its own way: nothing more for Thread A.
        row.set(ended(2_100, 3_000, Reason::Interrupted));
        let out = t.protocol(SID, &turn_ended("own1", None, "ok"), 3_000, &row.lookup(), 3_000);
        assert!(of_conv(&out, CONV).is_empty(), "own1's end is not Thread A's: {out:?}");
    }
}

/// Through own1 (its ask to the owner, then the late ack),
/// Thread A's App guests are sent nothing of own1: no needs-you, no
/// waiting on the owner, in a frame or in a catch-up.
#[test]
fn a_guest_sees_nothing_of_another_turns_ask_around_a_late_ack() {
    let row = Row(RefCell::new(idle()));
    let mut t = Tracker::default();
    let mut seen = joined_then_own_turn(&mut t, &row, Reason::TurnDone);
    own_turn_asks(&row);
    seen.extend(t.tick(&row.lookup(), 2_400));
    if let Some(g) = t.current_guest(CONV, &row.lookup(), 2_450) {
        assert!(!asks_owner(&g), "a guest's catch-up shows own1's ask: {g}");
    }
    seen.extend(t.delivery(SID, "doc-41", &Delivery::Took { turn_id: Some("p40") }, 2_500, &row.lookup(), 2_500));
    seen.extend(t.tick(&row.lookup(), 3_100));
    if let Some(g) = t.current_guest(CONV, &row.lookup(), 3_150) {
        assert!(!asks_owner(&g), "a guest's catch-up shows own1's ask: {g}");
    }
    for o in of_conv(&seen, CONV) {
        if let Some(g) = &o.guest {
            let wire = serde_json::to_string(g).expect("guest frame");
            assert!(!asks_owner(g), "a guest frame shows own1's ask: {wire}");
        }
    }
    assert_eq!(ends(&of_conv(&seen, CONV).into_iter().cloned().collect::<Vec<_>>()), ["done"], "{seen:?}");
}

/// The late ack names a turn that is over, so it says nothing
/// of what the pane runs now: guests stay held through own1. Their strip
/// still comes down, carrying only what they last saw (never own1's
/// evidence time).
#[test]
fn a_late_ack_never_lifts_the_guest_hold() {
    let row = Row(RefCell::new(idle()));
    let mut t = Tracker::default();
    let seen = joined_then_own_turn(&mut t, &row, Reason::TurnDone);
    let last_seen = of_conv(&seen, CONV).into_iter().filter_map(|o| o.guest.clone()).last().expect("guests saw Thread A");
    let out = t.delivery(SID, "doc-41", &Delivery::Took { turn_id: Some("p40") }, 2_200, &row.lookup(), 2_200);
    let end = of_conv(&out, CONV).into_iter().find(|o| !o.body["end"].is_null()).expect("Thread A ends");
    let g = end.guest.as_ref().expect("the guests' strip comes down");
    assert_eq!(g["evidenceAt"], last_seen["evidenceAt"], "held: only what guests last saw: {g}");
    assert_ne!(g["evidenceAt"], json!(2_100), "never own1's evidence: {g}");
}

/// The follow-up is not taken (withdrawn, swept) while own1
/// runs: Thread A ends at once with p40's end, not stalled behind own1.
#[test]
fn a_follow_up_not_taken_while_another_turn_runs_ends_the_thread_turn_at_once() {
    let row = Row(RefCell::new(idle()));
    let mut t = Tracker::default();
    joined_then_own_turn(&mut t, &row, Reason::TurnDone);
    let out = t.delivery(SID, "doc-41", &Delivery::NotTaken, 2_200, &row.lookup(), 2_200);
    assert_eq!(ends(&of_conv(&out, CONV).into_iter().cloned().collect::<Vec<_>>()), ["done"], "{out:?}");
    assert!(t.current(CONV, &row.lookup(), 2_250).is_none());
}

/// p40 ended and the follow-up waits; the pane asks the owner
/// with no turn of this Thread's running. Neither the owner's frames nor
/// the guests' show that ask on Thread A.
#[test]
fn an_ask_while_a_follow_up_waits_never_shows_on_the_waiting_thread() {
    let row = Row(RefCell::new(idle()));
    let mut t = Tracker::default();
    t.start(CONV, ADDR, "doc-42", &row.lookup(), 1_000);
    row.set(working(1_100));
    t.protocol(SID, &turn_started("p42", Some(&delivery_id("doc-42"))), 1_100, &row.lookup(), 1_100);
    t.delivered(CONV, "doc-42", Some(SID), &row.lookup(), 1_150);
    t.start(CONV, ADDR, "doc-43", &row.lookup(), 1_500);
    t.delivered(CONV, "doc-43", Some(SID), &row.lookup(), 1_600);
    row.set(ended(1_100, 2_000, Reason::TurnDone));
    let mut seen = t.protocol(SID, &turn_ended("p42", Some(&delivery_id("doc-42")), "ok"), 2_000, &row.lookup(), 2_000);
    // An ask with no turn running (no turn_started: no hold for guests).
    row.set(RowSnap { lead_since: 2_300, evidence_at: Some(2_300), ..pane_snap(LeadState::Waiting, Display::Waiting, Some(1_100), None) });
    seen.extend(t.tick(&row.lookup(), 2_400));
    seen.extend(t.tick(&row.lookup(), 3_000));
    for o in of_conv(&seen, CONV) {
        assert!(!asks_owner(&o.body), "the owner's frame shows an ask that isn't this turn's: {}", o.body);
        if let Some(g) = &o.guest {
            assert!(!asks_owner(g), "a guest frame shows it: {g}");
        }
    }
    let owner = t.current(CONV, &row.lookup(), 3_100).expect("still waiting for the follow-up");
    assert!(!asks_owner(&owner), "{owner}");
    let guest = t.current_guest(CONV, &row.lookup(), 3_100).expect("guests see the strip");
    assert!(!asks_owner(&guest), "{guest}");
}

/// An older pane's steer ack names no turn (the turn ended
/// while the steer was in flight). The follow-up went into the turn it
/// joined, so that turn's end ends the strip, never left on "Working".
#[test]
fn a_steer_ack_naming_no_turn_ends_with_the_turn_it_joined() {
    // The ack after the turn ended: the strip ends at once.
    let row = Row(RefCell::new(idle()));
    let mut t = Tracker::default();
    t.start(CONV, ADDR, "doc-44", &row.lookup(), 1_000);
    row.set(working(1_100));
    t.protocol(SID, &turn_started("p44", Some(&delivery_id("doc-44"))), 1_100, &row.lookup(), 1_100);
    t.delivered(CONV, "doc-44", Some(SID), &row.lookup(), 1_150);
    t.start(CONV, ADDR, "doc-45", &row.lookup(), 1_500);
    t.delivered(CONV, "doc-45", Some(SID), &row.lookup(), 1_600);
    row.set(ended(1_100, 2_000, Reason::TurnDone));
    let out = t.protocol(SID, &turn_ended("p44", Some(&delivery_id("doc-44")), "ok"), 2_000, &row.lookup(), 2_000);
    assert!(ends(&out).is_empty(), "{out:?}");
    let out = t.delivery(SID, "doc-45", &Delivery::Took { turn_id: None }, 2_100, &row.lookup(), 2_100);
    assert_eq!(ends(&out), ["done"], "not left on working: {out:?}");
    // The ack while the turn still runs: it ends with that turn.
    let row = Row(RefCell::new(idle()));
    let mut t = Tracker::default();
    t.start(CONV, ADDR, "doc-44", &row.lookup(), 1_000);
    row.set(working(1_100));
    t.protocol(SID, &turn_started("p44", Some(&delivery_id("doc-44"))), 1_100, &row.lookup(), 1_100);
    t.delivered(CONV, "doc-44", Some(SID), &row.lookup(), 1_150);
    t.start(CONV, ADDR, "doc-45", &row.lookup(), 1_500);
    t.delivered(CONV, "doc-45", Some(SID), &row.lookup(), 1_600);
    let out = t.delivery(SID, "doc-45", &Delivery::Took { turn_id: None }, 1_700, &row.lookup(), 1_700);
    assert!(ends(&out).is_empty(), "{out:?}");
    row.set(ended(1_100, 2_000, Reason::TurnDone));
    let out = t.protocol(SID, &turn_ended("p44", Some(&delivery_id("doc-44")), "ok"), 2_000, &row.lookup(), 2_000);
    assert_eq!(ends(&out), ["done"], "{out:?}");
}

/// A reconnect's snapshot declares again the turn a follow-up
/// joined (with the first message's id): it is still this Thread's turn,
/// so guests are not held off it.
#[test]
fn a_re_declared_turn_after_a_follow_up_joined_keeps_its_guests() {
    let row = Row(RefCell::new(idle()));
    let mut t = Tracker::default();
    t.start(CONV, ADDR, "doc-46", &row.lookup(), 1_000);
    row.set(working(1_100));
    t.protocol(SID, &turn_started("p46", Some(&delivery_id("doc-46"))), 1_100, &row.lookup(), 1_100);
    t.delivered(CONV, "doc-46", Some(SID), &row.lookup(), 1_150);
    t.start(CONV, ADDR, "doc-47", &row.lookup(), 1_500);
    t.delivered(CONV, "doc-47", Some(SID), &row.lookup(), 1_600);
    // The snapshot after a reconnect: the same turn, its first message's id.
    t.protocol(SID, &turn_started("p46", Some(&delivery_id("doc-46"))), 2_000, &row.lookup(), 2_000);
    let out = t.protocol(SID, &tool("p46", "c1", "in_progress", json!({"command": "make check"})), 2_100, &row.lookup(), 2_700);
    let a = of_conv(&out, CONV);
    let last = a.last().expect("a frame for Thread A");
    assert!(last.guest.is_some(), "its own turn: guests are not held: {out:?}");
    assert!(t.current_guest(CONV, &row.lookup(), 2_800).is_some_and(|g| g["stepKind"] == "cmd"));
}
