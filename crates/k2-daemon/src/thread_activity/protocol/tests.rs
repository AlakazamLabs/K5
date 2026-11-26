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
    assert_eq!(out.len(), 1, "the agent is busy: the strip shows it");
    assert!(out[0].guest.is_none(), "held for guests: the busy turn is not this message's");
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
/// ends `delivery_failed`, as an undelivered line does.
#[test]
fn a_failed_start_ends_the_thread_turn() {
    let row = Row(RefCell::new(working(500)));
    let mut t = Tracker::default();
    t.start(CONV, ADDR, "doc-6", &row.lookup(), 1_000);
    let opened = t.delivered(CONV, "doc-6", Some(SID), &row.lookup(), 1_100);
    assert_eq!(opened.len(), 1);
    let out = t.protocol(SID, &turn_ended("never-started", Some(&delivery_id("doc-6")), "failed"), 2_000, &row.lookup(), 2_000);
    assert_eq!(ends(&out), ["delivery_failed"]);
    assert!(t.current(CONV, &row.lookup(), 2_100).is_none(), "gone");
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
    for (reason, want) in [(EndReason::DeliveryFailed, "delivery_failed"), (EndReason::Done, "done")] {
        let row = Row(RefCell::new(working(500)));
        let mut t = Tracker::default();
        t.start(CONV, ADDR, "doc-9", &row.lookup(), 1_000);
        let opened = t.delivered(CONV, "doc-9", Some(SID), &row.lookup(), 1_100);
        assert_eq!(opened[0].body["state"], "working", "held on the busy agent");
        assert!(t.settle_unbound("another-session", "doc-9", reason, &row.lookup(), 1_150).is_empty(), "another session's settle");
        let out = t.settle_unbound(SID, "doc-9", reason, &row.lookup(), 1_200);
        assert_eq!(ends(&out), [want]);
        assert!(t.current(CONV, &row.lookup(), 1_300).is_none());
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
    let body = t.current(CONV, &row.lookup(), 1_300).expect("the held turn");
    assert!(body["tally"]["cmd"].as_u64().unwrap_or(0) == 0, "another turn's tool: {body}");
    row.set(ended(500, 2_000, Reason::TurnDone));
    t.row_changed(SID, &row.lookup(), 2_000);
    row.set(working(2_100));
    t.protocol(SID, &turn_started("p12", Some(&delivery_id("doc-12"))), 2_100, &row.lookup(), 2_100);
    t.protocol(SID, &tool("p12", "c2", "in_progress", json!({"command": "make test"})), 2_200, &row.lookup(), 2_200);
    let body = t.current(CONV, &row.lookup(), 2_300).expect("its own turn");
    assert_eq!(body["tally"]["cmd"], 1, "its own turn's tool counts: {body}");
}
