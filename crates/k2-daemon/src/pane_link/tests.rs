//! Unit checks for the link's pure parts; the routes run end to end in
//! `tests/pane_link_integration.rs` and under k2-ptyd in
//! `tests/pane_link_ptyd_integration.rs`.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use super::routes::{parse_query_for_tests, Route};
use super::pane_items::{self, Admit, RateLimit, LOG_LINES_PER_WINDOW, LOG_WINDOW};
use super::sink::{self, PaneEventSink, PaneSessionRef};

#[test]
fn the_poll_query_needs_a_run_and_a_cursor_and_caps_the_wait() {
    let (run, from, wait) = parse_query_for_tests("pane_run_id=run-1&from=7&wait=20").unwrap();
    assert_eq!((run.as_str(), from, wait), ("run-1", 7, 20));
    let (_, _, wait) = parse_query_for_tests("pane_run_id=run-1&from=7&wait=999").unwrap();
    assert_eq!(wait, k5_agent_link::POLL_WAIT_SECS, "the wait is capped");
    let (_, _, wait) = parse_query_for_tests("from=1&pane_run_id=r").unwrap();
    assert_eq!(wait, k5_agent_link::POLL_WAIT_SECS, "the contract's wait by default");
    assert!(parse_query_for_tests("from=1").is_err());
    assert!(parse_query_for_tests("pane_run_id=r").is_err());
    assert!(parse_query_for_tests("pane_run_id=bad%20id&from=1").is_err());
    // A repeated key fails closed, whichever copy a reader would take.
    for q in ["pane_run_id=a&pane_run_id=b&from=1", "pane_run_id=a&from=1&from=9", "pane_run_id=a&from=1&wait=1&wait=20"] {
        assert_eq!(parse_query_for_tests(q).unwrap_err(), "a query key is repeated", "{q}");
    }
    // Other keys may repeat (they are not read).
    assert!(parse_query_for_tests("x=1&x=2&pane_run_id=a&from=1").is_ok());
    // The contract's own writer is read back.
    let q = k5_agent_link::CommandsQuery {
        pane_run_id: k5_agent_link::PaneRunId::new("run-9").unwrap(),
        from: 3,
        wait: 20,
    };
    assert_eq!(parse_query_for_tests(&q.to_query()).unwrap().1, 3);
}

#[test]
fn routes_are_the_contracts_and_each_has_one_method() {
    for r in Route::ALL {
        assert_eq!(Route::of(r.path()), Some(r));
        assert!(r.path().starts_with("/pane/"));
    }
    assert_eq!(Route::Commands.method(), "GET");
    assert_eq!(Route::Hello.method(), "POST");
    assert_eq!(Route::of("/pane/other"), None);
}

/// A door's word on a launch's environment: its own names (not one the
/// door replaced) by source, and a secret by the vault's own checks: a name
/// it delivered, a secret-looking name, or a key-shaped value under any name.
#[test]
fn a_doors_launch_env_names_its_own_and_flags_a_secret_by_the_vaults_checks() {
    use std::collections::HashMap;
    let env = |pairs: &[(&str, &str)]| pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect::<HashMap<_, _>>();
    let none = HashMap::new();
    let door = |before: &HashMap<String, String>, after: &HashMap<String, String>, vault: &[String]| {
        super::door_launch_env(&super::DoorEnv { before, after, owner: &none, from_role_file: false, vault_delivered: vault, wallet: &[], wallet_api_key: false })
    };
    let before = env(&[("EXAMPLE_PRESET_FLAG", "on"), ("K2_HOOK_TOKEN", "the person's")]);
    let after = env(&[("EXAMPLE_PRESET_FLAG", "on"), ("K2_HOOK_TOKEN", "the door's"), ("PATH", "/bin")]);
    let plain = door(&before, &after, &[]);
    assert_eq!((plain.launch_names(), plain.secret()), (vec!["EXAMPLE_PRESET_FLAG".to_owned()], false), "plain: no secret");
    // A name the vault delivered.
    assert!(door(&before, &after, &["EXAMPLE_DELIVERED".to_owned()]).secret());
    // A secret-looking name with a plain value typed into a preset.
    let named = env(&[("EXAMPLE_API_KEY", "example-value")]);
    assert!(door(&named, &named, &[]).secret(), "a secret-looking name");
    // A key-shaped value (made up, built here) under a plain name.
    let shaped = env(&[("EXAMPLE_SETTING", format!("{}{}", "sk-ant-", "x".repeat(32)).as_str())]);
    assert!(door(&shaped, &shaped, &[]).secret(), "a key-shaped value");
    // An empty value is not a typed secret.
    let empty = env(&[("EXAMPLE_API_KEY", "")]);
    assert!(!door(&empty, &empty, &[]).secret());
    // A name the door replaced is not the launch's: neither moved nor judged.
    let replaced_after = env(&[("EXAMPLE_API_KEY", "the door's own")]);
    let replaced = door(&named, &replaced_after, &[]);
    assert_eq!((replaced.launch_names(), replaced.secret()), (vec![], false));
}

#[test]
fn a_panicking_sink_never_stops_the_others() {
    struct Boom;
    impl PaneEventSink for Boom {
        fn name(&self) -> &'static str {
            "boom"
        }
        fn on_pane_dead(&self, s: &PaneSessionRef<'_>, _reason: &str) {
            if s.session_id == "sink-unit-session" {
                panic!("a sink failed");
            }
        }
    }
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    struct Count;
    impl PaneEventSink for Count {
        fn name(&self) -> &'static str {
            "count"
        }
        fn on_pane_dead(&self, s: &PaneSessionRef<'_>, _reason: &str) {
            if s.session_id == "sink-unit-session" {
                COUNT.fetch_add(1, Ordering::SeqCst);
            }
        }
    }
    sink::register(Arc::new(Boom));
    sink::register(Arc::new(Count));
    let session = PaneSessionRef { session_id: "sink-unit-session", pane_run_id: None };
    sink::each("on_pane_dead", "sink-unit-session", |s| s.on_pane_dead(&session, "no_poll"));
    assert_eq!(COUNT.load(Ordering::SeqCst), 1, "the sink after the panicking one still ran");
}

/// serde_json's `preserve_order` must never reach the daemon. The pane's ACP
/// crate (`agent-client-protocol`) turns it on, and a cargo run that builds
/// the pane's crates together with the daemon's would unify it in: every
/// `serde_json::Map` would then keep insertion order, and snapshots, JSON
/// hashes and signed payloads would change quietly. Here a map iterates and
/// serialises in sorted key order, or this fails loudly.
/// `scripts/ci/pane-dep-guard.sh` checks the trees themselves.
#[test]
fn serde_json_maps_iterate_in_sorted_key_order() {
    let mut m = serde_json::Map::new();
    for k in ["zeta", "alpha", "mid"] {
        m.insert(k.to_owned(), serde_json::Value::Null);
    }
    let keys: Vec<&str> = m.keys().map(String::as_str).collect();
    assert_eq!(keys, ["alpha", "mid", "zeta"], "serde_json's preserve_order leaked into the daemon's build");
    assert_eq!(serde_json::to_string(&m).unwrap(), r#"{"alpha":null,"mid":null,"zeta":null}"#);
}


/// A pane's log line is untrusted. Control characters, a
/// newline and 2 KB become one capped line.
#[test]
fn a_hostile_log_line_is_one_capped_line() {
    let hostile = format!("refused fs/read\n[fake] session=other: \x1b[31mred\x07\u{202e}\u{2028}\u{2029}{}", "x".repeat(2048));
    let clean = pane_items::sanitize(&hostile, k5_agent_link::MAX_LOG_LINE_BYTES);
    assert!(clean.len() <= k5_agent_link::MAX_LOG_LINE_BYTES, "{}", clean.len());
    assert!(!clean.chars().any(|c| c.is_control() || matches!(c, '\u{202e}' | '\u{2028}' | '\u{2029}')), "{clean:?}");
    assert!(clean.starts_with("refused fs/read [fake] session=other:  [31mred "), "{clean:?}");
    // A cut never splits a character.
    assert_eq!(pane_items::sanitize("ééé", 5), "éé");
}

#[test]
fn the_log_rate_limit_drops_counts_and_reports_the_drops() {
    let mut r = RateLimit::default();
    let t0 = std::time::Instant::now();
    for _ in 0..LOG_LINES_PER_WINDOW {
        assert_eq!(r.admit("s-1", t0), Admit::Yes { dropped_before: 0 });
    }
    for _ in 0..5 {
        assert_eq!(r.admit("s-1", t0), Admit::No);
    }
    // Another session has its own window.
    assert_eq!(r.admit("s-2", t0), Admit::Yes { dropped_before: 0 });
    // The next window opens with the count of the drops.
    assert_eq!(r.admit("s-1", t0 + LOG_WINDOW), Admit::Yes { dropped_before: 5 });
    assert_eq!(r.admit("s-1", t0 + LOG_WINDOW), Admit::Yes { dropped_before: 0 });
    // Silent sessions age out, so the map can't grow for ever.
    for _ in 0..3 {
        r.admit("s-3", t0 + LOG_WINDOW);
    }
    assert_eq!(r.len(), 3);
    let later = t0 + LOG_WINDOW + pane_items::WINDOW_FORGET;
    assert!(r.sweep(later).is_empty(), "nothing dropped to report");
    assert!(r.is_empty());
}

#[test]
fn on_audit_hands_typed_records_to_the_sinks() {
    use std::sync::Mutex;
    static SEEN: Mutex<Vec<(u64, k5_agent_link::LinkAudit)>> = Mutex::new(Vec::new());
    struct Audits;
    impl PaneEventSink for Audits {
        fn name(&self) -> &'static str {
            "audits"
        }
        fn on_audit(&self, s: &PaneSessionRef<'_>, seq: u64, a: &k5_agent_link::LinkAudit) {
            if s.session_id == "audit-unit-session" {
                SEEN.lock().unwrap().push((seq, a.clone()));
            }
        }
    }
    sink::register(Arc::new(Audits));
    let session = PaneSessionRef { session_id: "audit-unit-session", pane_run_id: Some("run-1") };
    let a = k5_agent_link::LinkAudit {
        kind: k5_agent_link::AuditKind::RefusedRequest,
        session_id: "vendor-1".into(),
        method: "fs/read_text_file".into(),
        at_ms: 5,
        count: 3,
    };
    pane_items::on_audit(&session, 42, &a);
    // A hostile method is cut and cleaned before the sinks see it.
    let hostile = k5_agent_link::LinkAudit { method: format!("fs/\n{}", "x".repeat(1000)), ..a.clone() };
    pane_items::on_audit(&session, 43, &hostile);
    let seen = SEEN.lock().unwrap().clone();
    assert_eq!(seen[0], (42, a));
    assert_eq!(seen[1].1.method.len(), k5_agent_link::MAX_AUDIT_FIELD_BYTES);
    assert!(seen[1].1.method.starts_with("fs/ x"));
}

/// A batch from a run handed over from, authenticated as the
/// current run just before the hand-over, is refused as stale before the
/// sinks see it, and the new run's turn is unchanged, in the store and in
/// memory.
#[test]
fn a_late_batch_from_a_run_handed_over_from_is_stale_and_changes_no_turn() {
    use k2_core::agent_hooks::owner::ProcKey;
    use k2_core::pane::sessions::{self, Role, TurnChange};
    let g = k2_core::db::scoped_for_test();
    let db = g.handle();
    let sid = "s-late-old-run";
    let run = |id: &str| k5_agent_link::PaneRunId::new(id).unwrap();
    let (old, new) = (ProcKey { pid: 7001, start_time: 1 }, ProcKey { pid: 7002, start_time: 2 });
    // The old run's request read the row while it was still current.
    let old_row = {
        let conn = db.lock();
        let claim = sessions::mint_claim_in(&conn, sid, 1).unwrap();
        sessions::record_pty_in(&conn, sid, old, 1).unwrap();
        assert_eq!(
            sessions::redeem(&conn, sid, Some(claim.as_str()), &"a".repeat(64), &run("r-old"), 3, 1).unwrap(),
            sessions::Redeemed::Bound { first: true }
        );
        let next = sessions::mint_claim_in(&conn, sid, 2).unwrap();
        sessions::record_pty_in(&conn, sid, new, 2).unwrap();
        sessions::redeem_hello(&conn, sid, Role::Next, Some(next.as_str()), &"b".repeat(64), &run("r-new"), 3, 3).unwrap();
        sessions::get(&conn, sid).unwrap().unwrap()
    };
    // The hand-over, and the new run starts a turn.
    {
        let conn = db.lock();
        sessions::promote_next(&conn, sid, 4).unwrap().expect("a hand-over");
        assert!(sessions::note_events_for_run(&conn, sid, "r-new", u64::from(u32::MAX) + 100, Some(5), &TurnChange::Started("t-new".into()), &sessions::OutOfTurn::default(), 5).unwrap());
    }
    let late = vec![serde_json::json!({"seq": 1, "at_ms": 6u64, "body": {"kind": "turn_ended", "turn_id": "t-old", "outcome": "ok", "outcome_source": "protocol"}})];
    let got = super::routes::handle_batch_status_for_tests(sid, &old_row, Role::Current, late);
    assert_eq!(got, Err("409 Conflict"), "the existing stale-run answer");
    let row = sessions::get(&db.lock(), sid).unwrap().unwrap();
    assert_eq!((row.pane_run_id.as_deref(), row.turn_in_flight.as_deref()), (Some("r-new"), Some("t-new")), "the store is unchanged");
    assert!(sessions::pty_cache::entry(sid).unwrap().turn_in_flight, "and so is memory");
}

/// PRD §6.3a's events outside a turn, through the route (S5b): the batch
/// is walked in order from the stored turn, so an item in a turn, even one
/// before the batch's `turn_ended`, never counts; an item, a delta or an
/// approval with no turn open does; a turn that starts clears the mark;
/// the handshake event never counts.
#[test]
fn the_batch_counts_only_events_with_no_turn_open() {
    use k2_core::agent_hooks::owner::ProcKey;
    use k2_core::pane::sessions::{self, Role};
    use serde_json::json;
    let g = k2_core::db::scoped_for_test();
    let db = g.handle();
    let sid = "s-out-of-turn";
    let now = k2_core::pane::now_ms() as u64;
    {
        let conn = db.lock();
        let claim = sessions::mint_claim_in(&conn, sid, 1).unwrap();
        sessions::record_pty_in(&conn, sid, ProcKey { pid: 7201, start_time: 1 }, 1).unwrap();
        let bound = sessions::redeem(&conn, sid, Some(claim.as_str()), &"a".repeat(64), &k5_agent_link::PaneRunId::new("r-oot").unwrap(), 3, 1);
        assert_eq!(bound.unwrap(), sessions::Redeemed::Bound { first: true });
    }
    let row = || sessions::get(&db.lock(), sid).unwrap().unwrap();
    let send = |seq: u64, body: serde_json::Value| {
        let r = row();
        super::routes::handle_batch_status_for_tests(sid, &r, Role::Current, vec![json!({"seq": seq, "at_ms": now - 1000 + seq, "body": body})])
            .expect("stored")
    };
    let item = |turn: Option<&str>| {
        let body = json!({"id": "i1", "status": "completed", "body": {"kind": "agent_message", "text": "hi"}});
        match turn {
            Some(t) => json!({"kind": "item", "turn_id": t, "item": body}),
            None => json!({"kind": "session_item", "item": body}),
        }
    };
    send(1, json!({"kind": "session", "harness": "grok", "cli_version": "1", "protocol_name": "acp", "protocol_version": "1", "capabilities": {}}));
    assert_eq!(row().last_out_of_turn_at_ms, None, "the handshake is not work");
    send(2, item(None));
    assert_eq!(row().last_out_of_turn_at_ms, Some((now - 998) as i64), "a session item with no turn");
    send(3, json!({"kind": "turn_started", "turn_id": "t1"}));
    assert_eq!(row().last_out_of_turn_at_ms, None, "a start clears it");
    send(4, item(Some("t1")));
    assert_eq!(row().last_out_of_turn_at_ms, None, "an item in the turn never counts");
    // One batch: an item in the turn, the end, then nothing.
    let r = row();
    let batch = vec![
        json!({"seq": 5, "at_ms": now - 990, "body": item(Some("t1"))}),
        json!({"seq": 6, "at_ms": now - 989, "body": {"kind": "turn_ended", "turn_id": "t1", "outcome": "ok", "outcome_source": "protocol"}}),
    ];
    super::routes::handle_batch_status_for_tests(sid, &r, Role::Current, batch).expect("stored");
    assert_eq!(row().last_out_of_turn_at_ms, None, "an event before the batch's turn_ended never counts");
    send(7, json!({"kind": "item_delta", "item_id": "i2", "field": "text", "offset": 0, "text": "x"}));
    assert_eq!(row().last_out_of_turn_at_ms, Some((now - 993) as i64), "a delta with no turn");
    send(8, json!({"kind": "item_delta", "item_id": "i2", "turn_id": "t0", "field": "text", "offset": 1, "text": "y"}));
    assert_eq!(row().last_out_of_turn_at_ms, Some((now - 993) as i64), "a delta naming a turn does not move it");
    assert!(sessions::pty_cache::entry(sid).unwrap().last_out_of_turn_received.is_some(), "memory follows");
}

/// Through the route: a batch that only re-announces the
/// session and the turn already in flight (a re-hello's snapshot) moves
/// no clock, so a noted spell stays noted; a snapshot merged with a fresh
/// item of that turn is new work, so the later silence is a new spell
/// that gets its note.
#[test]
fn a_snapshot_batch_keeps_the_noted_spell() {
    use k2_core::agent_hooks::owner::ProcKey;
    use k2_core::pane::sessions::{self, Role, TurnChange};
    use serde_json::json;
    let g = k2_core::db::scoped_for_test();
    let db = g.handle();
    let sid = "s-snapshot-mark";
    let now = k2_core::pane::now_ms();
    {
        let conn = db.lock();
        let claim = sessions::mint_claim_in(&conn, sid, 1).unwrap();
        sessions::record_pty_in(&conn, sid, ProcKey { pid: 7301, start_time: 1 }, 1).unwrap();
        let bound = sessions::redeem(&conn, sid, Some(claim.as_str()), &"a".repeat(64), &k5_agent_link::PaneRunId::new("r-snap").unwrap(), 3, 1);
        assert_eq!(bound.unwrap(), sessions::Redeemed::Bound { first: true });
        sessions::note_events(&conn, sid, 1, Some(now - 10_000), &TurnChange::Started("t1".into()), now - 10_000).unwrap();
        assert!(sessions::mark_stuck_noted(&conn, sid, now - 10_000, now - 9_000).unwrap());
    }
    let row = || sessions::get(&db.lock(), sid).unwrap().unwrap();
    let session = json!({"kind": "session", "harness": "grok", "cli_version": "1", "protocol_name": "acp", "protocol_version": "1", "capabilities": {}});
    let snapshot = vec![
        json!({"seq": 2, "at_ms": now - 100, "body": session.clone()}),
        json!({"seq": 3, "at_ms": now - 99, "body": {"kind": "turn_started", "turn_id": "t1"}}),
    ];
    super::routes::handle_batch_status_for_tests(sid, &row(), Role::Current, snapshot).expect("stored");
    let r = row();
    assert_eq!((r.last_event_at_ms, r.stuck_noted_since), (Some(now - 10_000), Some(now - 10_000)), "the snapshot moves nothing");
    // A snapshot merged with a fresh item of the turn: new work.
    let item = json!({"kind": "item", "turn_id": "t1", "item": {"id": "i2", "status": "completed", "body": {"kind": "agent_message", "text": "new"}}});
    let merged = vec![
        json!({"seq": 4, "at_ms": now - 60, "body": session}),
        json!({"seq": 5, "at_ms": now - 59, "body": {"kind": "turn_started", "turn_id": "t1"}}),
        json!({"seq": 6, "at_ms": now - 50, "body": item}),
    ];
    super::routes::handle_batch_status_for_tests(sid, &row(), Role::Current, merged).expect("stored");
    let r = row();
    assert_eq!((r.last_event_at_ms, r.stuck_noted_since), (Some(now - 50), Some(now - 10_000)), "new work: a new spell");
    assert!(sessions::mark_stuck_noted(&db.lock(), sid, now - 50, now).unwrap(), "the later silence gets its own note");
}

/// The ceiling on the keep-alive, through the route. A turn open: a pane
/// that re-sends its hello (its session and the turn in flight) every half
/// window, with no progress, never refreshes its receipt, so one window
/// after its last real event it is possibly stuck (the note's rule) and not
/// working (the reaper's). No turn: events outside a turn every half window
/// spare it only within two windows of its last turn's end; past that it is
/// idle. A pane bound just now, with no turn yet, is spared by its work
/// outside a turn.
#[test]
fn a_pane_re_sending_its_hello_with_no_progress_is_noted_and_aged_out() {
    use std::time::Duration;
    use k2_core::agent_hooks::owner::ProcKey;
    use k2_core::pane::sessions::{self, pty_cache, Role};
    use serde_json::json;
    let window = Duration::from_secs(2 * 60 * 60);
    let half = window / 2;
    let g = k2_core::db::scoped_for_test();
    let db = g.handle();
    let sid = "s-ceiling";
    let now = k2_core::pane::now_ms();
    {
        let conn = db.lock();
        let claim = sessions::mint_claim_in(&conn, sid, 1).unwrap();
        sessions::record_pty_in(&conn, sid, ProcKey { pid: 7311, start_time: 1 }, 1).unwrap();
        let bound = sessions::redeem(&conn, sid, Some(claim.as_str()), &"a".repeat(64), &k5_agent_link::PaneRunId::new("r-ceil").unwrap(), 3, 1);
        assert_eq!(bound.unwrap(), sessions::Redeemed::Bound { first: true });
    }
    let row = || sessions::get(&db.lock(), sid).unwrap().unwrap();
    let e = || pty_cache::entry(sid).expect("cached");
    let mut seq = 0u64;
    let mut send = |bodies: Vec<serde_json::Value>| {
        let batch = bodies
            .into_iter()
            .map(|b| {
                seq += 1;
                json!({"seq": seq, "at_ms": now - 100 + seq as i64, "body": b})
            })
            .collect();
        super::routes::handle_batch_status_for_tests(sid, &row(), Role::Current, batch).expect("stored");
    };
    let session = json!({"kind": "session", "harness": "grok", "cli_version": "1", "protocol_name": "acp", "protocol_version": "1", "capabilities": {}});
    let started = json!({"kind": "turn_started", "turn_id": "t1"});
    let item = json!({"kind": "session_item", "item": {"id": "i1", "status": "completed", "body": {"kind": "agent_message", "text": "hi"}}});

    // Bound just now, no turn yet: work outside a turn spares it, from its
    // binding.
    send(vec![session.clone(), item.clone()]);
    let bound = e().idle_since_received.expect("its binding, received");
    assert!(e().working_at(now, bound + Duration::from_secs(60), window), "a pane bound a minute ago, working outside a turn");
    assert!(e().working_at(now, bound + window, window), "and within the window of that work");

    send(vec![session.clone(), started.clone()]);
    let t0 = e().last_event_received.expect("the turn's start, received");
    let at0 = row().last_event_at_ms;
    for k in 1..=4u32 {
        send(vec![session.clone(), started.clone()]);
        assert_eq!(e().last_event_received, Some(t0), "re-hello {k}: no receipt");
        assert_eq!(row().last_event_at_ms, at0, "re-hello {k}: nor a stored time");
        let at = t0 + half * k;
        assert_eq!(e().working_at(now, at, window), k <= 2, "re-hello {k}, {k} half windows on: working only within the window");
        assert_eq!(e().possibly_stuck_at(now, at, window), k > 2, "re-hello {k}: possibly stuck past it, so it gets its note");
    }

    // The turn ends; then work outside a turn every half window.
    send(vec![json!({"kind": "turn_ended", "turn_id": "t1", "outcome": "ok", "outcome_source": "protocol"})]);
    let idle0 = e().idle_since_received.expect("the turn's end, received");
    for k in 1..=6u32 {
        send(vec![item.clone()]);
        assert_eq!(e().idle_since_received, Some(idle0), "event {k}: the idle spell's start stays");
        // The event arrived k half windows after the turn ended; look a
        // minute later.
        pty_cache::set_last_out_of_turn_received_for_tests(sid, idle0 + half * k);
        let at = idle0 + half * k + Duration::from_secs(60);
        assert_eq!(e().working_at(now, at, window), k < 4, "event {k}: spared only within two windows of the turn's end");
        assert!(!e().possibly_stuck_at(now, at, window), "no turn: idle, never possibly stuck");
    }
    // A re-hello with no turn re-sends only the session: nothing changes.
    pty_cache::set_last_out_of_turn_received_for_tests(sid, idle0 + half);
    send(vec![session]);
    assert_eq!(e().last_out_of_turn_received, Some(idle0 + half), "a re-hello is no work outside a turn");
}

/// A live session `sid` (run `r-old`) with a takeover bound (run `r-new`):
/// the row as the run taking over read it at its hello, and its base.
fn bound_takeover(db: &k2_core::db::DbLock, sid: &str) -> (k2_core::pane::sessions::PaneSession, u64) {
    use k2_core::agent_hooks::owner::ProcKey;
    use k2_core::pane::sessions::{self, Role};
    let run = |id: &str| k5_agent_link::PaneRunId::new(id).unwrap();
    let conn = db.lock();
    let claim = sessions::mint_claim_in(&conn, sid, 1).unwrap();
    sessions::record_pty_in(&conn, sid, ProcKey { pid: 7101, start_time: 1 }, 1).unwrap();
    assert_eq!(
        sessions::redeem(&conn, sid, Some(claim.as_str()), &"a".repeat(64), &run("r-old"), 3, 1).unwrap(),
        sessions::Redeemed::Bound { first: true }
    );
    let next = sessions::mint_claim_in(&conn, sid, 2).unwrap();
    sessions::record_pty_in(&conn, sid, ProcKey { pid: 7102, start_time: 2 }, 2).unwrap();
    let base = sessions::redeem_hello(&conn, sid, Role::Next, Some(next.as_str()), &"b".repeat(64), &run("r-new"), 3, 3)
        .unwrap()
        .last_stored_seq;
    (sessions::get(&conn, sid).unwrap().unwrap(), base)
}

/// Through the route: a run taking over has its batch's highest number in
/// the high-water mark before anything else, so after the session ends (and
/// the batch's own write does nothing) a later takeover still numbers past
/// every number the sinks saw.
#[test]
fn the_route_raises_the_high_water_mark_before_the_session_ends() {
    use k2_core::pane::sessions::{self, Role};
    let g = k2_core::db::scoped_for_test();
    let db = g.handle();
    let sid = "s-n3-route";
    let (row, base) = bound_takeover(&db, sid);
    assert!(sessions::mark_dead(&db.lock(), sid, sessions::reason::DISMISSED, 4).unwrap(), "the session ends");
    let batch: Vec<serde_json::Value> = (1..=9u64)
        .map(|i| serde_json::json!({"seq": base + i, "at_ms": 5u64, "body": {"kind": "turn_started", "turn_id": "t-n3"}}))
        .collect();
    let got = super::routes::handle_batch_status_for_tests(sid, &row, Role::Next, batch);
    assert_eq!(got, Ok(base + 9), "handed on, with the row read before the end");
    let after = sessions::get(&db.lock(), sid).unwrap().unwrap();
    assert!(after.takeover_seq_high >= base + 9, "the mark holds the batch's top: {} < {}", after.takeover_seq_high, base + 9);
}

/// A hand-over that commits and then fails its next write is
/// still told (the sinks hear it once), and the batch is not acknowledged;
/// the re-sent batch comes as the current run's and is recorded, with no
/// second hand-over.
#[test]
fn a_hand_over_whose_next_write_fails_is_still_told_once() {
    use k2_core::pane::sessions::{self, Role};
    static HANDS: AtomicUsize = AtomicUsize::new(0);
    struct Hands;
    impl PaneEventSink for Hands {
        fn name(&self) -> &'static str {
            "hands"
        }
        fn on_hand_over(&self, s: &PaneSessionRef<'_>, _hand: &super::sink::HandOverInfo) {
            if s.session_id == "s-n2-hand" {
                HANDS.fetch_add(1, Ordering::SeqCst);
            }
        }
    }
    sink::register(Arc::new(Hands));
    let g = k2_core::db::scoped_for_test();
    let db = g.handle();
    let sid = "s-n2-hand";
    let (row, base) = bound_takeover(&db, sid);
    // The batch's own write (it sets last_event_at_ms; the promotion does not).
    db.lock()
        .execute_batch(
            "CREATE TEMP TRIGGER k5_test_refuse_batch_write BEFORE UPDATE OF last_event_at_ms ON pane_sessions \
             WHEN NEW.session_id = 's-n2-hand' BEGIN SELECT RAISE(ABORT, 'refused by the test'); END;",
        )
        .expect("the test trigger");
    let batch = vec![serde_json::json!({"seq": base + 1, "at_ms": 1u64, "body": {"kind": "session", "harness": "grok", "cli_version": "1",
        "protocol_name": "acp", "protocol_version": "1", "vendor_session_id": "vendor-n2", "capabilities": {}}})];
    let got = super::routes::handle_batch_status_for_tests(sid, &row, Role::Next, batch.clone());
    assert_eq!(got, Err("503 Service Unavailable"), "not acknowledged");
    let promoted = sessions::get(&db.lock(), sid).unwrap().unwrap();
    assert_eq!(promoted.pane_run_id.as_deref(), Some("r-new"), "the promotion committed");
    assert!(!promoted.takeover_pending());
    assert_eq!(HANDS.load(Ordering::SeqCst), 1, "and its hand-over is told");
    db.lock().execute_batch("DROP TRIGGER k5_test_refuse_batch_write;").expect("drop the trigger");
    let again = super::routes::handle_batch_status_for_tests(sid, &promoted, Role::Current, batch);
    assert_eq!(again, Ok(base + 1), "the re-sent batch is the current run's");
    assert_eq!(HANDS.load(Ordering::SeqCst), 1, "never a second hand-over");
    let row = sessions::get(&db.lock(), sid).unwrap().unwrap();
    assert_eq!(row.vendor_session_id.as_deref(), Some("vendor-n2"), "its session event is noted on the re-send");
}

/// K2's boot rule: nothing before `ready` may fail or delay boot. With the
/// store locked by another thread and damaged under it (the tables the
/// PTY-child reload and the upgrade audit read are gone), the pane's part
/// of boot still gets past `ready` at once, with the sinks registered for
/// the first spawns; its store work runs after, and fails only itself.
#[test]
fn a_locked_or_damaged_store_never_holds_the_pane_short_of_ready() {
    use std::sync::mpsc;
    use std::time::Duration;

    let home = k2_core::test_env::TempHome::new();
    // A provider supported (never announced in this home): the upgrade
    // audit reads the store.
    let _gates = k2_core::pane::launch::TestOverride::set(
        k2_core::pane::toggle::Gates { rewrite_built: true, resume_taken: false },
        Vec::new(),
    );
    let scoped = k2_core::db::scoped_for_test();
    let db = scoped.handle();
    db.lock()
        .execute_batch("ALTER TABLE pane_sessions RENAME TO pane_sessions_damaged; ALTER TABLE projects RENAME TO projects_damaged;")
        .expect("damage the store");

    // Another thread holds the store's lock until told.
    let (held_tx, held_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let holder = {
        let db = db.clone();
        std::thread::spawn(move || {
            let _held = db.lock();
            held_tx.send(()).unwrap();
            let _ = release_rx.recv();
        })
    };
    held_rx.recv().unwrap();

    // The boot's order, on its own thread in the runtime, on this store.
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let (ready_tx, ready_rx) = mpsc::channel();
    let (after_tx, after_rx) = mpsc::channel();
    let boot = {
        let db = db.clone();
        let handle = rt.handle().clone();
        std::thread::spawn(move || {
            let _rt = handle.enter();
            k2_core::db::with_scoped_handle(db, || {
                super::register_at_boot();
                // `boot_status::set_ready()` comes here in `async_main`.
                ready_tx.send(()).unwrap();
                after_tx.send(super::after_ready()).unwrap();
            })
        })
    };
    let reached = ready_rx.recv_timeout(Duration::from_secs(10));
    let after = after_rx.recv_timeout(Duration::from_secs(10));
    // Released before asserting, so a failure never leaves a thread stuck.
    release_tx.send(()).unwrap();
    holder.join().unwrap();
    boot.join().unwrap();
    reached.expect("boot reached ready while the store was locked: nothing before ready waits on it");
    let after = after.expect("the work after ready is spawned, never waited for");
    assert!(sink::registered_at_boot(), "an early spawn after ready finds the sinks registered");
    let audit = after.audit.expect("the audit was spawned");
    let reload = after.reload.expect("the reload was spawned");

    // Then the work after ready runs and fails on the damaged store: the
    // audit wrote nothing, and the reload is NOT marked
    // finished, so the reaper keeps skipping the panes it can't see.
    let written = rt.block_on(async {
        tokio::time::timeout(Duration::from_secs(30), async {
            let audit = audit.await.expect("the audit ran");
            while super::death::reload_failures() == 0 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            audit
        })
        .await
        .expect("the work after ready settled")
    });
    assert_eq!(written, 0, "the audit could not read the workspaces and wrote nothing");
    assert!(!k2_core::paths::k2_home().join(k2_core::pane::announce::MARKER_FILE).exists(), "nothing announced");
    assert!(!super::death::reload_finished(), "a failed reload is never marked finished");
    assert!(!rt.block_on(super::death::wait_for_reload(Duration::from_millis(200))), "the reaper still waits");
    // The store recovers: the next tick's reload succeeds and only then is
    // it finished.
    db.lock()
        .execute_batch("ALTER TABLE pane_sessions_damaged RENAME TO pane_sessions; ALTER TABLE projects_damaged RENAME TO projects;")
        .expect("repair the store");
    assert!(
        rt.block_on(super::death::wait_for_reload(Duration::from_secs(30))),
        "the reload is tried again and finishes once the store answers"
    );
    reload.abort();
    drop(rt);
    drop(home);
}

/// The boot itself keeps that order: the sinks before `ready`; the store
/// work (the reload, the watchdog, the sweep, the upgrade audit) only from
/// `after_ready`, after it; nothing else of the link runs on the boot path.
#[test]
fn the_daemon_registers_the_pane_before_ready_and_starts_its_store_work_after() {
    let src = include_str!("../daemon_main.rs");
    let ready = src.find("boot_status::set_ready();").expect("the ready call");
    assert_eq!(src.matches("boot_status::set_ready();").count(), 1, "one ready call");
    let register = src.find("crate::pane_link::register_at_boot();").expect("the sinks' registration");
    let after = src.find("crate::pane_link::after_ready()").expect("the store work's start");
    assert!(register < ready, "the sinks are registered before ready");
    assert!(after > ready, "the store work starts after ready");
    for old in ["pane_link::start()", "announce::run_at_boot", "load_pty_cache"] {
        assert!(!src.contains(old), "{old} is not called on the boot path");
    }
}
/// A batch's `session` and `raw_open` take effect in their
/// numbers' order. `session` then `raw_open` leaves the agent not ready
/// (the vendor's app has the PTY), however the route orders its writes.
#[test]
fn a_session_event_before_raw_open_in_one_batch_leaves_the_agent_not_ready() {
    use k2_core::agent_hooks::owner::ProcKey;
    use k2_core::pane::sessions::{self, PaneState, Role};
    let g = k2_core::db::scoped_for_test();
    let db = g.handle();
    let sid = "s-batch-order";
    let run = k5_agent_link::PaneRunId::new("r-one").unwrap();
    let row = {
        let conn = db.lock();
        let claim = sessions::mint_claim_in(&conn, sid, 1).unwrap();
        sessions::record_pty_in(&conn, sid, ProcKey { pid: 7101, start_time: 1 }, 1).unwrap();
        assert_eq!(
            sessions::redeem(&conn, sid, Some(claim.as_str()), &"c".repeat(64), &run, 3, 1).unwrap(),
            sessions::Redeemed::Bound { first: true }
        );
        conn.execute("UPDATE pane_sessions SET state = 'live' WHERE session_id = ?1", [sid]).unwrap();
        sessions::get(&conn, sid).unwrap().unwrap()
    };
    let batch = vec![
        serde_json::json!({"seq": 1, "at_ms": 2u64, "body": {"kind": "session", "harness": "grok", "cli_version": "1",
            "protocol_name": "acp", "protocol_version": "1", "vendor_session_id": "v-1", "capabilities": {}}}),
        serde_json::json!({"seq": 2, "at_ms": 3u64, "body": {"kind": "raw_open"}}),
    ];
    assert_eq!(super::routes::handle_batch_status_for_tests(sid, &row, Role::Current, batch), Ok(2));
    let row = sessions::get(&db.lock(), sid).unwrap().unwrap();
    assert_eq!(row.state, PaneState::Raw, "the raw CLI has the PTY");
    assert!(row.agent_ready_at.is_none(), "raw_open came after the session event: not ready");
}
/// A run taking over reaches the sinks only after its hand-over
/// is told, so the old run's open turn is settled before the new run's own
/// events (its session, a turn it reports) are read. A batch that hands
/// nothing over still reaches them.
#[test]
fn a_run_taking_over_is_heard_after_its_hand_over() {
    use k2_core::pane::sessions::Role;
    static SEEN: std::sync::Mutex<Vec<(String, String)>> = std::sync::Mutex::new(Vec::new());
    struct Order;
    impl PaneEventSink for Order {
        fn name(&self) -> &'static str {
            "order"
        }
        fn on_hand_over(&self, s: &PaneSessionRef<'_>, _hand: &super::sink::HandOverInfo) {
            if s.session_id.starts_with("s-p14-") {
                SEEN.lock().unwrap().push((s.session_id.to_owned(), "hand_over".to_owned()));
            }
        }
        fn on_event(&self, s: &PaneSessionRef<'_>, e: &k5_agent_link::Numbered<k5_agent_proto::Event>) {
            if s.session_id.starts_with("s-p14-") {
                SEEN.lock().unwrap().push((s.session_id.to_owned(), format!("event {}", e.seq)));
            }
        }
    }
    sink::register(Arc::new(Order));
    let g = k2_core::db::scoped_for_test();
    let db = g.handle();
    let seen = |sid: &str| -> Vec<String> { SEEN.lock().unwrap().iter().filter(|(s, _)| s == sid).map(|(_, w)| w.clone()).collect() };
    let sid = "s-p14-order";
    let (row, base) = bound_takeover(&db, sid);
    let batch = vec![
        serde_json::json!({"seq": base + 1, "at_ms": 1u64, "body": {"kind": "session", "harness": "grok", "cli_version": "1",
            "protocol_name": "acp", "protocol_version": "1", "vendor_session_id": "vendor-p14", "capabilities": {}}}),
        serde_json::json!({"seq": base + 2, "at_ms": 2u64, "body": {"kind": "turn_started", "turn_id": "t-p14"}}),
    ];
    assert_eq!(super::routes::handle_batch_status_for_tests(sid, &row, Role::Next, batch), Ok(base + 2));
    assert_eq!(seen(sid), vec!["hand_over".to_owned(), format!("event {}", base + 1), format!("event {}", base + 2)], "the hand-over first");
    // No session event: nothing handed over, and the sinks still hear it.
    let quiet = "s-p14-quiet";
    let (row, base) = bound_takeover(&db, quiet);
    let batch = vec![serde_json::json!({"seq": base + 1, "at_ms": 1u64, "body": {"kind": "item", "turn_id": "t-q",
        "item": {"id": "i1", "status": "completed", "body": {"kind": "agent_message", "text": "hi"}}}})];
    assert_eq!(super::routes::handle_batch_status_for_tests(quiet, &row, Role::Next, batch), Ok(base + 1));
    assert_eq!(seen(quiet), vec![format!("event {}", base + 1)]);
}

/// A pane polls for its messages while other work wants the database: it
/// gets an answer in time, with the messages whose sender may write to this
/// agent. The rest fail and say why.
#[test]
fn a_poll_answers_in_time_and_serves_only_messages_that_may_go() {
    use k2_core::agent_hooks::owner::ProcKey;
    use k2_core::hire::deliveries;
    use k2_core::pane::{commands, sessions};
    use k5_agent_link::{Command, DeliverySource};
    use std::sync::atomic::AtomicBool;
    use std::time::Duration;
    let _home = k2_core::test_env::TempHome::new();
    let g = k2_core::db::scoped_for_test();
    let db = g.handle();
    let sid = uuid::Uuid::new_v4().to_string();
    let run = "r-poll";
    let ids: Vec<String> = {
        let conn = db.lock();
        for ws in ["w-here", "w-peer", "w-far"] {
            conn.execute("INSERT INTO projects (id, name, path) VALUES (?1, ?1, '/nowhere/' || ?1)", [ws]).expect("workspace");
        }
        conn.execute("INSERT INTO workspace_relations (id, source_project_id, target_project_id, relation_type) VALUES ('r-pp', 'w-peer', 'w-here', 'collaborator')", []).expect("connected");
        k2_core::db::schema::WorkspaceSession::upsert(&conn, "ws-poll", "w-here", None, Some(&sid), "claude", "user", "running").expect("its row");
        let claim = sessions::mint_claim_in(&conn, &sid, 1).unwrap();
        sessions::record_pty_in(&conn, &sid, ProcKey { pid: 7301, start_time: 1 }, 1).unwrap();
        sessions::redeem(&conn, &sid, Some(claim.as_str()), &"b".repeat(64), &k5_agent_link::PaneRunId::new(run).unwrap(), 3, 1).unwrap();
        // The owner's, a connected agent's, one that isn't connected, and
        // one whose record is gone.
        [(None, "owner", true), (Some("w-peer"), "passport", true), (Some("w-far"), "passport", true), (Some("w-peer"), "passport", false)]
            .map(|(ws, via, keep)| {
                let id = deliveries::new_id();
                let d = deliveries::Delivery { id: id.clone(), sender_workspace_id: ws.map(str::to_string), via: via.into(), target: "w-here".into(), ..Default::default() };
                deliveries::record(&conn, &d).expect("recorded");
                commands::queue_in(&conn, &sid, &Command::Deliver { delivery_id: id.clone(), text: "hello".into(), source: DeliverySource::Msg }, 1).expect("queued");
                if !keep {
                    conn.execute("DELETE FROM msg_deliveries WHERE id = ?1", [&id]).expect("gone");
                }
                id
            })
            .to_vec()
    };
    let done = Arc::new(AtomicBool::new(false));
    let others = {
        let (db, done) = (db.clone(), done.clone());
        std::thread::spawn(move || {
            while !done.load(Ordering::Relaxed) {
                drop(db.lock());
                std::thread::yield_now();
            }
        })
    };
    let (tx, rx) = std::sync::mpsc::channel();
    let poll = {
        let (db, sid) = (db.clone(), sid.clone());
        std::thread::spawn(move || {
            let r = k2_core::db::with_scoped_handle(db, || super::routes::poll_for_tests(&sid, run, 1));
            let _ = tx.send(r);
        })
    };
    let answer = rx.recv_timeout(Duration::from_secs(20));
    done.store(true, Ordering::Relaxed);
    let (served, failed) = answer.expect("the poll answers within 20 s");
    poll.join().expect("the poll's thread");
    others.join().expect("the other work");
    assert_eq!(served, ids[..2], "the owner's and the connected agent's");
    assert_eq!(failed.len(), 2, "the other two failed: {failed:?}");
    let conn = db.lock();
    let why = commands::get(&conn, &sid, failed[1]).unwrap().unwrap().state_reason;
    assert_eq!(why.as_deref(), Some(crate::typing_rights::NOT_RECORDED));
}
