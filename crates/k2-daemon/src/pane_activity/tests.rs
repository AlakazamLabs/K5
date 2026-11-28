//! The S5a sink on the daemon's real store, with no pane process: a pane
//! session row is minted in the test database, the activity row is
//! registered as a spawn registers it, and events go through the sink's
//! own entry point.

use k2_core::activity::Evidence;
use k5_agent_proto::Event;
use serde_json::json;

use super::*;
use crate::activity_store::{self, SessionFacts};

fn ev(v: serde_json::Value) -> Event {
    serde_json::from_value(v).unwrap_or_else(|e| panic!("not an event ({e})"))
}

/// A fresh session id with a pane session row (`starting`) in the store.
fn pane_session() -> String {
    let sid = uuid::Uuid::new_v4().to_string();
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::pane::sessions::mint_claim_in(&conn, &sid, 1).expect("a pane session");
    sid
}

fn register(sid: &str, program: &str) {
    activity_store::register(SessionFacts { session_id: sid.into(), agent_name: format!("tab-{sid}"), cwd: None, program: Some(program.into()) });
}

fn row(sid: &str) -> serde_json::Value {
    activity_store::row_json(sid).expect("a row")
}

/// The event mapping: turns, tool items (`execute` a command), approvals;
/// everything else is evidence only.
#[test]
fn each_event_maps_to_its_signal() {
    use k2_core::activity::{ProtocolOutcome, ProtocolSignal};
    let started = ev(json!({"kind": "turn_started", "turn_id": "t1", "delivery_id": "d1"}));
    assert_eq!(signal_of(&started), ProtocolSignal::TurnStarted { turn_id: "t1" });
    for (wire, want) in [("ok", ProtocolOutcome::Ok), ("failed", ProtocolOutcome::Failed), ("interrupted", ProtocolOutcome::Interrupted), ("refused", ProtocolOutcome::Refused)] {
        let e = ev(json!({"kind": "turn_ended", "turn_id": "t1", "outcome": wire, "outcome_source": "protocol"}));
        assert_eq!(signal_of(&e), ProtocolSignal::TurnEnded { turn_id: "t1", outcome: want }, "{wire}");
    }
    let tool = |name: &str, status: &str| ev(json!({"kind": "item", "turn_id": "t1", "item": {"id": "c1", "status": status, "body": {"kind": "tool_call", "tool": name, "title": "x"}}}));
    assert_eq!(signal_of(&tool("execute", "in_progress")), ProtocolSignal::Tool { id: "c1", tool: "execute", command: true, in_progress: true });
    assert_eq!(signal_of(&tool("read", "completed")), ProtocolSignal::Tool { id: "c1", tool: "read", command: false, in_progress: false });
    let text = ev(json!({"kind": "item", "turn_id": "t1", "item": {"id": "m1", "status": "completed", "body": {"kind": "agent_message", "text": "hi"}}}));
    assert_eq!(signal_of(&text), ProtocolSignal::Other);
    let ask = |options: serde_json::Value, true_stop: bool| ev(json!({"kind": "approval_asked", "request_id": "r1", "title": "Run it?", "options": options, "true_stop": true_stop}));
    let allow = json!([{"id": "a", "label": "Allow", "kind": "allow_once"}]);
    assert_eq!(signal_of(&ask(allow.clone(), true)), ProtocolSignal::Waiting { question: false });
    assert_eq!(signal_of(&ask(json!([]), true)), ProtocolSignal::Waiting { question: true });
    assert_eq!(signal_of(&ask(allow, false)), ProtocolSignal::Other, "the pane answers it at once (never ask): no wait");
    let closed = ev(json!({"kind": "approval_closed", "request_id": "r1"}));
    assert_eq!(signal_of(&closed), ProtocolSignal::WaitingClosed);
    let outside = ev(json!({"kind": "session_item", "item": {"id": "s1", "status": "in_progress", "body": {"kind": "tool_call", "tool": "execute", "title": "bg"}}}));
    assert_eq!(signal_of(&outside), ProtocolSignal::Other, "an item outside a turn is evidence only");
}

/// S5a: a pane session's row is right with no hook installed and no
/// follower tracked, under the harness names `grok` and `agy`; the store
/// decided it from the pane session's row.
#[test]
fn a_pane_sessions_row_follows_its_protocol_with_no_follower() {
    let _db = k2_core::db::init_for_tests();
    for harness in ["grok", "agy"] {
        let sid = pane_session();
        register(&sid, harness);
        assert!(activity_store::is_protocol(&sid), "{harness}: a protocol row");
        assert!(!crate::activity_transcript::is_tracked(&sid), "{harness}: no transcript follower or screen scan");
        let t0 = chrono::Utc::now().timestamp_millis() + 60_000;
        apply_event(&sid, &ev(json!({"kind": "turn_started", "turn_id": "t1"})), t0);
        let r = row(&sid);
        assert_eq!((r["display"].as_str(), r["evidenceSource"].as_str(), r["turnSeq"].as_u64()), (Some("working"), Some("protocol"), Some(1)), "{harness}: {r}");
        // The snapshot after a re-hello: the same turn again.
        apply_event(&sid, &ev(json!({"kind": "turn_started", "turn_id": "t1"})), t0 + 10);
        assert_eq!(row(&sid)["turnSeq"], 1, "{harness}: the replay is no new turn");
        apply_event(&sid, &ev(json!({"kind": "turn_ended", "turn_id": "t1", "outcome": "failed", "outcome_source": "profile"})), t0 + 20);
        let r = row(&sid);
        assert_eq!((r["display"].as_str(), r["reason"].as_str(), r["lead"]["outcome"].as_str()), (Some("idle"), Some("turn_failed"), Some("failure")), "{harness}: never done: {r}");
        activity_store::unregister(&sid);
    }
}

/// The flag comes from the store, not the pane cache (empty during
/// adoption); a dead pane session, or none, is a typed row with its
/// follower. The row never takes a pane's title; the title is still kept
/// for the session (the busy gate reads it while the raw CLI is open).
#[test]
fn the_flag_is_read_from_the_store_and_mutes_the_title() {
    let _db = k2_core::db::init_for_tests();
    let sid = pane_session();
    // A restarted daemon: the store keeps the row, the in-memory cache has
    // no entry until `pane_link::start` loads it, after ptyd adoption has
    // registered the session. The mint filled this process's
    // cache; forget it, as a new daemon starts with none.
    k2_core::pane::sessions::pty_cache::forget_for_tests(&sid);
    assert!(k2_core::pane::sessions::pty_cache::entry(&sid).is_none(), "the cache never heard of it, as during adoption");
    register(&sid, "grok");
    assert!(activity_store::is_protocol(&sid));
    activity_store::apply_title(&sid, k2_core::activity::TitleSignal::Working);
    assert!(activity_store::title_says_busy(&sid), "the session's title is kept");
    assert_eq!(activity_store::raw_pane_busy_display(&sid), Some(k2_core::activity::Display::Working), "for the busy gate");
    assert_eq!(row(&sid)["lead"]["state"], "idle", "and the row ignored it");
    activity_store::apply(&sid, Evidence::LegacyHook("start"));
    assert_eq!(row(&sid)["confirmed"], false, "a forged hook is no evidence");
    activity_store::unregister(&sid);

    let dead = pane_session();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        assert!(k2_core::pane::sessions::mark_dead(&conn, &dead, k2_core::pane::sessions::reason::PTY_EXITED, 2).expect("dead"));
    }
    register(&dead, "titletest");
    assert!(!activity_store::is_protocol(&dead), "a dead pane session is no pane session");
    activity_store::apply_title(&dead, k2_core::activity::TitleSignal::Working);
    assert!(activity_store::title_says_busy(&dead), "a typed row keeps its title");
    assert_eq!(activity_store::raw_pane_busy_display(&dead), None, "only a pane row's title is read so");
    activity_store::unregister(&dead);

    let typed = uuid::Uuid::new_v4().to_string();
    register(&typed, "grok");
    assert!(!activity_store::is_protocol(&typed));
    assert!(crate::activity_transcript::is_tracked(&typed), "a typed Grok tab keeps its transcript follower");
    activity_store::unregister(&typed);
}

/// A turn with usage lands one ledger row for a harness the scan
/// doesn't read, and a replay adds none; Grok's is the scan's.
#[test]
fn usage_lands_once_and_is_skipped_for_a_scanned_harness() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::init_for_tests();
    let count = |sid: &str| -> i64 {
        let ledger = k2_core::token_usage::ledger_path();
        if !ledger.is_file() {
            return 0;
        }
        rusqlite::Connection::open(ledger)
            .unwrap()
            .query_row("SELECT COUNT(*) FROM turns WHERE turn_key = ?1", [k2_core::token_usage::pane_turn_key(sid, "t1")], |r| r.get(0))
            .unwrap()
    };
    let ended = ev(json!({"kind": "turn_ended", "turn_id": "t1", "outcome": "ok", "outcome_source": "protocol", "usage": {"input_tokens": 100, "output_tokens": 20}}));
    for (harness, want) in [("agy", 1), ("grok", 0)] {
        let sid = pane_session();
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.execute("UPDATE pane_sessions SET harness = ?2 WHERE session_id = ?1", rusqlite::params![sid, harness]).unwrap();
        }
        register(&sid, harness);
        let t0 = chrono::Utc::now().timestamp_millis();
        apply_event(&sid, &ev(json!({"kind": "turn_started", "turn_id": "t1"})), t0);
        apply_event(&sid, &ended, t0 + 10);
        apply_event(&sid, &ended, t0 + 20);
        assert_eq!(count(&sid), want, "{harness}");
        activity_store::unregister(&sid);
    }
}

/// The pane's death ends its lead: `pty_exited` from the PTY, an agent end
/// for a deliberate end.
#[test]
fn the_panes_death_ends_its_lead() {
    let _db = k2_core::db::init_for_tests();
    for (reason, want) in [("pty_exited", "pty_exited"), ("dismissed", "agent_exited")] {
        let sid = pane_session();
        register(&sid, "grok");
        apply_event(&sid, &ev(json!({"kind": "turn_started", "turn_id": "t1"})), chrono::Utc::now().timestamp_millis());
        Sink.on_pane_dead(&PaneSessionRef { session_id: &sid, pane_run_id: None }, reason);
        let r = row(&sid);
        assert_eq!((r["lead"]["state"].as_str(), r["reason"].as_str()), (Some("idle"), Some(want)), "{reason}: {r}");
        activity_store::unregister(&sid);
    }
}

/// The stalled line's "since" is the link's last poll, not when
/// the watchdog noticed; a hello clears it, and so does the pane's death.
#[test]
fn the_stalled_line_starts_at_the_last_poll_and_ends_at_hello_or_death() {
    use crate::pane_link::sink::{HelloInfo, PaneEventSink, PaneSessionRef};
    let _db = k2_core::db::init_for_tests();
    crate::thread_activity::clear_for_tests();
    let sid = pane_session();
    register(&sid, "grok");
    let last_poll = chrono::Utc::now().timestamp_millis() - 90_000;
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("UPDATE pane_sessions SET last_poll_at_ms = ?2 WHERE session_id = ?1", rusqlite::params![sid, last_poll]).expect("a last poll");
    }
    let me = PaneSessionRef { session_id: &sid, pane_run_id: Some("run-1") };
    let hello = HelloInfo { contract_version: 3, pane_version: "0.0.0".into(), pane_run_id: "run-1".into(), last_event_seq: None, first: false, taking_over: false };
    Sink.on_stalled(&me);
    assert_eq!(crate::thread_activity::link_stalled_since_for_tests(&sid), Some(last_poll), "since the last poll");
    Sink.on_hello(&me, &hello);
    assert_eq!(crate::thread_activity::link_stalled_since_for_tests(&sid), None, "a hello: back");
    Sink.on_stalled(&me);
    assert!(crate::thread_activity::link_stalled_since_for_tests(&sid).is_some());
    Sink.on_pane_dead(&me, k2_core::pane::sessions::reason::PTY_EXITED);
    assert_eq!(crate::thread_activity::link_stalled_since_for_tests(&sid), None, "dead: no stalled line");
    activity_store::unregister(&sid);
}

/// A hand-over or lost events never leave the row working (and
/// the computer awake) for hours. A hand-over ends the old run's open turn
/// and its wait at once, `stale` with no outcome (its end is unknown: never
/// done, never failed); the new run's session that follows starts nothing.
/// After lost events, a turn the pane's snapshot does not re-declare is
/// lost at the resync grace; one it re-declares runs on.
#[test]
fn a_hand_over_or_lost_events_settle_the_open_turn() {
    use crate::pane_link::sink::HandOverInfo;
    let _db = k2_core::db::init_for_tests();
    let now = chrono::Utc::now().timestamp_millis();
    let session = || ev(json!({"kind": "session", "harness": "grok", "cli_version": "1", "protocol_name": "acp", "protocol_version": "1", "capabilities": {}}));
    let hand = HandOverInfo { old_run_id: Some("run-1".into()), old_pid: None, new_run_id: Some("run-2".into()), new_pid: None };
    for asked in [false, true] {
        let sid = pane_session();
        register(&sid, "grok");
        apply_event(&sid, &ev(json!({"kind": "turn_started", "turn_id": "t1"})), now);
        if asked {
            apply_event(&sid, &ev(json!({"kind": "approval_asked", "request_id": "r1", "title": "Run it?", "options": [], "true_stop": true})), now + 5);
            assert_eq!(row(&sid)["lead"]["state"], "waiting");
        }
        Sink.on_hand_over(&PaneSessionRef { session_id: &sid, pane_run_id: Some("run-2") }, &hand);
        apply_event(&sid, &session(), now + 1_000);
        let r = row(&sid);
        let got = (r["lead"]["state"].as_str(), r["reason"].as_str(), r["lead"]["outcome"].as_str());
        assert_eq!(got, (Some("idle"), Some("stale"), Some("none")), "asked={asked}: {r}");
        activity_store::unregister(&sid);
    }
    let gap = k5_agent_link::Gap { from_seq: 3, to_seq: 6, reason: "the pane's buffer overflowed".into() };
    // Lost events, and the snapshot has no turn in flight (it ended unseen).
    let sid = pane_session();
    register(&sid, "grok");
    apply_event(&sid, &ev(json!({"kind": "turn_started", "turn_id": "t2"})), now);
    Sink.on_gap(&PaneSessionRef { session_id: &sid, pane_run_id: Some("run-1") }, 7, &gap);
    apply_event(&sid, &session(), now + 1_000);
    activity_store::tick_all(now + 20_000);
    assert_eq!(row(&sid)["lead"]["state"], "working", "inside the grace the snapshot may still re-declare it");
    activity_store::tick_all(now + 60_000);
    let r = row(&sid);
    assert_eq!((r["lead"]["state"].as_str(), r["reason"].as_str()), (Some("idle"), Some("stale")), "lost, not working for hours: {r}");
    activity_store::unregister(&sid);
    // Lost events, and the snapshot re-declares the turn: it runs on.
    let sid = pane_session();
    register(&sid, "grok");
    // The row's clock starts at its registration (the daemon's now): its
    // events come after it, as a pane's do, or the turn's start reads as
    // one the row didn't see and counts twice.
    let now = chrono::Utc::now().timestamp_millis();
    apply_event(&sid, &ev(json!({"kind": "turn_started", "turn_id": "t3"})), now);
    Sink.on_gap(&PaneSessionRef { session_id: &sid, pane_run_id: Some("run-1") }, 7, &gap);
    apply_event(&sid, &session(), now + 1_000);
    apply_event(&sid, &ev(json!({"kind": "turn_started", "turn_id": "t3"})), now + 1_001);
    activity_store::tick_all(now + 60_000);
    let r = row(&sid);
    assert_eq!((r["lead"]["state"].as_str(), r["turnSeq"].as_u64()), (Some("working"), Some(1)), "still its one turn: {r}");
    activity_store::unregister(&sid);
}

/// A takeover's new run saying hello is not the run that
/// stalled: the stalled line stands until the hand-over, which clears it.
#[test]
fn a_takeovers_hello_keeps_the_stalled_line_until_the_hand_over() {
    use crate::pane_link::sink::{HandOverInfo, HelloInfo};
    let _db = k2_core::db::init_for_tests();
    crate::thread_activity::clear_for_tests();
    let sid = pane_session();
    register(&sid, "grok");
    let current = PaneSessionRef { session_id: &sid, pane_run_id: Some("run-1") };
    let next = PaneSessionRef { session_id: &sid, pane_run_id: Some("run-2") };
    Sink.on_stalled(&current);
    assert!(crate::thread_activity::link_stalled_since_for_tests(&sid).is_some(), "stalled");
    let hello = HelloInfo { contract_version: 3, pane_version: "0.0.0".into(), pane_run_id: "run-2".into(), last_event_seq: None, first: false, taking_over: true };
    Sink.on_hello(&next, &hello);
    assert!(crate::thread_activity::link_stalled_since_for_tests(&sid).is_some(), "a takeover's hello: the stall stands");
    let hand = HandOverInfo { old_run_id: Some("run-1".into()), old_pid: None, new_run_id: Some("run-2".into()), new_pid: None };
    Sink.on_hand_over(&next, &hand);
    assert_eq!(crate::thread_activity::link_stalled_since_for_tests(&sid), None, "the new run is current: no stalled line");
    activity_store::unregister(&sid);
}
/// S5a's note, finished in S5b: a restarted daemon shows a stored
/// `stalled` state on the owner's strip from the store, since the last
/// poll, before the link stalls again; a live session shows none.
#[test]
fn a_restarted_daemon_shows_a_stored_stalled_state_from_the_store() {
    use crate::pane_link::sink::{HelloInfo, PaneEventSink, PaneSessionRef};
    let _db = k2_core::db::init_for_tests();
    crate::thread_activity::clear_for_tests();
    let (stalled, live) = (pane_session(), pane_session());
    let last_poll = chrono::Utc::now().timestamp_millis() - 120_000;
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("UPDATE pane_sessions SET state = 'stalled', last_poll_at_ms = ?2 WHERE session_id = ?1", rusqlite::params![stalled, last_poll]).unwrap();
        conn.execute("UPDATE pane_sessions SET state = 'live', last_poll_at_ms = ?2 WHERE session_id = ?1", rusqlite::params![live, last_poll]).unwrap();
    }
    assert_eq!(crate::thread_activity::link_stalled_since_for_tests(&stalled), None, "a new daemon knows nothing yet");
    assert!(restore_stalled_from_store() >= 1);
    assert_eq!(crate::thread_activity::link_stalled_since_for_tests(&stalled), Some(last_poll), "from the store, since the last poll");
    assert_eq!(crate::thread_activity::link_stalled_since_for_tests(&live), None, "a live link shows no line");
    let me = PaneSessionRef { session_id: &stalled, pane_run_id: Some("run-1") };
    let hello = HelloInfo { contract_version: 3, pane_version: "0.0.0".into(), pane_run_id: "run-1".into(), last_event_seq: None, first: false, taking_over: false };
    Sink.on_hello(&me, &hello);
    assert_eq!(crate::thread_activity::link_stalled_since_for_tests(&stalled), None, "its hello clears it as usual");
}

/// S5b: the write-back's Thread move reaches open Thread clients: the
/// overlay's move listener sends the `moved` frame on the old key and the
/// new one, so a view re-subscribes on the vendor's id.
#[test]
fn a_write_back_tells_open_thread_clients_that_the_thread_moved() {
    let _db = k2_core::db::init_for_tests();
    crate::overlay_ws::install_move_listener();
    let mut bus = crate::overlay_ws::subscribe();
    let pid = uuid::Uuid::new_v4().to_string();
    let premint = uuid::Uuid::new_v4().to_string();
    let vendor = uuid::Uuid::new_v4().to_string();
    let db = k2_core::db::shared();
    {
        let conn = db.lock();
        conn.execute("INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)", rusqlite::params![pid, format!("wbm-{}", &pid[..8]), format!("/tmp/wbm-{pid}")]).unwrap();
        k2_core::db::schema::WorkspaceSession::upsert(&conn, &format!("ws-{premint}"), &pid, None, Some(&premint), "grok", "user", "running").unwrap();
        k2_core::overlay::post_thread(&conn, &premint, &pid, "owner", "wbm", "hello", "thread").unwrap();
        conn.execute("UPDATE workspace_sessions SET unstarted_session_id = ?2 WHERE project_id = ?1", rusqlite::params![pid, premint]).unwrap();
        let sid = uuid::Uuid::new_v4().to_string();
        k2_core::pane::sessions::mint_claim_in(&conn, &sid, 1).unwrap();
        let done = k2_core::pane::write_back::write_back(&conn, &pid, &pid, &sid, &vendor).unwrap();
        assert_eq!(done, k2_core::pane::write_back::WriteBack::Repinned { from: Some(premint.clone()) });
    }
    let mut moved_on = Vec::new();
    while let Ok(f) = bus.try_recv() {
        if f.collection == crate::overlay_ws::MOVED_COLLECTION && f.id == vendor {
            moved_on.push(f.conversation_id.clone().unwrap_or_default());
        }
    }
    moved_on.sort();
    let mut want = vec![premint.clone(), vendor.clone()];
    want.sort();
    assert_eq!(moved_on, want, "the moved frame on both keys");
}
