//! S4a's daemon unit tests. The PTY tests with the stub pane and the fake
//! are in `crates/k2-daemon/tests/pane_s2a_pty_integration.rs` (its S4a
//! section).

use k2_core::pane::commands;
use k2_core::pane::origin::Origin;
use k2_core::pane::sessions::{self, RawFor};
use k5_agent_link::{AckResult, DeliverySource, DeliveryState};

use super::*;

const NOW: i64 = 1_800_000_000_000;

/// `inject_framed_locked` has one caller. Walks the source of
/// `workspace_msg.rs` (comments and the function's own definition aside)
/// and fails if a second call appears.
#[test]
fn inject_framed_locked_has_exactly_one_caller() {
    let src = include_str!("../workspace_msg.rs");
    let calls: Vec<(usize, &str)> = src
        .lines()
        .enumerate()
        .filter(|(_, l)| {
            let code = l.split("//").next().unwrap_or("");
            code.contains("inject_framed_locked(") && !code.contains("fn inject_framed_locked(")
        })
        .collect();
    assert_eq!(calls.len(), 1, "inject_framed_locked must keep exactly one caller (the branch's typed half): {calls:?}");
    // And no other file in the daemon calls it.
    let here = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut others = Vec::new();
    walk(&here, &mut |p, text| {
        if !p.ends_with("workspace_msg.rs") && !p.ends_with("pane_deliveries/tests.rs") && text.contains("inject_framed_locked(") {
            others.push(p.display().to_string());
        }
    });
    assert!(others.is_empty(), "inject_framed_locked is called outside workspace_msg.rs: {others:?}");
}

fn walk(dir: &std::path::Path, f: &mut dyn FnMut(&std::path::Path, &str)) {
    for e in std::fs::read_dir(dir).expect("the daemon's src is readable") {
        let p = e.expect("an entry").path();
        if p.is_dir() {
            walk(&p, f);
        } else if p.extension().is_some_and(|x| x == "rs") {
            let text = std::fs::read_to_string(&p).expect("a source file");
            f(&p, &text);
        }
    }
}

fn session(conn: &rusqlite::Connection, sid: &str, contract: u32) {
    sessions::mint_claim_in(conn, sid, NOW).unwrap();
    conn.execute(
        "UPDATE pane_sessions SET state = 'live', contract_version = ?2, agent_ready_at = ?3 WHERE session_id = ?1",
        rusqlite::params![sid, contract, NOW],
    )
    .unwrap();
    sessions::pty_cache::sync(conn, sid);
}

/// The route comes from the cache's state, raw split by purpose.
#[test]
fn the_route_reads_the_cache_state_and_the_raw_purpose() {
    let g = k2_core::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    assert_eq!(route("not-a-pane-session"), Route::Typed);
    session(&conn, "s-route", 3);
    assert_eq!(route("s-route"), Route::Pane { stalled: false });
    sessions::set_raw(&conn, "s-route", Some(RawFor::RawCli), NOW).unwrap();
    assert_eq!(route("s-route"), Route::Typed, "the raw CLI: typed");
    assert!(raw_cli_open("s-route"));
    sessions::set_raw(&conn, "s-route", Some(RawFor::SignIn), NOW).unwrap();
    assert_eq!(route("s-route"), Route::Pane { stalled: false }, "sign-in: queued, never typed");
    assert!(!raw_cli_open("s-route"));
    sessions::set_raw(&conn, "s-route", Some(RawFor::Unknown), NOW).unwrap();
    assert_eq!(route("s-route"), Route::Pane { stalled: false }, "a pane too old to say: never typed");
    sessions::set_raw(&conn, "s-route", None, NOW).unwrap();
    sessions::mark_dead(&conn, "s-route", sessions::reason::STOPPED, NOW).unwrap();
    assert_eq!(route("s-route"), Route::Dead);
}

/// At most once by id per session; the wait ends at once on any ack
/// (waiting_in_turn included), and a held answer is success.
#[test]
fn a_repeat_id_is_never_queued_again_and_the_wait_ends_on_any_ack() {
    let g = k2_core::db::scoped_for_test();
    let db = g.handle();
    let sid = "s-once";
    {
        let conn = db.lock();
        session(&conn, sid, 3);
    }
    let tag = Tag::new(Origin::Compose, DeliverySource::Compose);
    let q = qq(sid, &tag, "[from alice] hi").expect("queued");
    let seq = q.seq;
    {
        let conn = db.lock();
        commands::take_unsent(&conn, sid, 1, "r1", NOW).unwrap();
        commands::record_ack(&conn, sid, seq, &AckResult::WaitingInTurn, NOW).unwrap();
    }
    let a = wait(q, Duration::from_secs(5));
    assert_eq!((a.state, a.success(), a.delivered(), a.held()), (DeliveryState::WaitingInTurn, true, false, true));
    let again = qq(sid, &tag, "[from alice] hi").expect("answered");
    assert_eq!(again.seq, seq, "the same command, not a new one");
    let a = wait(again, Duration::from_secs(5));
    assert_eq!(a.state, DeliveryState::WaitingInTurn);
    let n: i64 = db.lock().query_row("SELECT COUNT(*) FROM pane_commands WHERE session_id = ?1", [sid], |r| r.get(0)).unwrap();
    assert_eq!(n, 1, "queued once");
}

/// A Voice & Chat only line loses its controls in the branch.
#[test]
fn the_branch_cleans_esc_always_and_an_untrusted_lines_other_controls() {
    let text = "[from alice] a\u{1b}[201~b\u{7}c";
    assert_eq!(crate::workspace_msg::pane_clean(text, false), "[from alice] a[201~b\u{7}c");
    assert_eq!(crate::workspace_msg::pane_clean(text, true), "[from alice] a[201~bc");
}

/// The announcement line: one K2 line ahead of the typed text, only when
/// the count is above zero, never naming the values.
#[test]
fn the_redaction_announcement_says_how_many_and_only_when_any() {
    use crate::workspace_msg::announce_redacted;
    assert_eq!(announce_redacted("[from alice] deploy [k2v:KEY]", 0), "[from alice] deploy [k2v:KEY]");
    assert_eq!(announce_redacted("[from alice] a [k2v:A] b [k2v:B]", 2), "[from alice] (2 values redacted)\n[from alice] a [k2v:A] b [k2v:B]");
    assert_eq!(
        announce_redacted("no stamp [k2v:A]", 1),
        format!("[from {}] (1 value redacted)\nno stamp [k2v:A]", k2_core::brand::CLI_NAME)
    );
}

/// The refusal names the command in one plain sentence.
#[test]
fn a_slash_refusal_names_the_command() {
    let s = slash_refusal("/compact now");
    assert!(s.starts_with("/compact isn't available in the agent pane yet"), "{s}");
    assert!(!s.contains('\n'));
}

/// The late-failure words for a command sent and never acked
/// when its session died say it may or may not have reached the agent and
/// is not sent again.
#[test]
fn a_death_after_the_send_says_it_may_or_may_not_have_reached_the_agent() {
    let mut c = commands::CommandState {
        session_id: "s".into(),
        seq: 1,
        kind: "deliver".into(),
        delivery_id: Some("m_words00001".into()),
        source: Some("msg".into()),
        state: DeliveryState::Failed,
        state_reason: Some(commands::PROCESS_EXITED.into()),
        error_kind: Some(commands::PROCESS_EXITED.into()),
        turn_id: None,
        queued_at: NOW,
        sent_at: Some(NOW),
        sent_run_id: Some("r1".into()),
        acked_at: None,
        has_body: false,
        sinks_told: false,
    };
    let w = worker::failure_words(&c);
    assert!(w.contains("may or may not have reached the agent") && w.contains("won't send it again"), "{w}");
    c.sent_at = None;
    let w = worker::failure_words(&c);
    assert!(w.contains("before it took this message"), "{w}");
}

/// A sink is safe to call twice, and never blocks on a lock a
/// door or a wake holds: its methods only write rows and wake waiters.
#[test]
fn the_sink_is_safe_twice() {
    use crate::pane_link::sink::{PaneEventSink, PaneSessionRef};
    let g = k2_core::db::scoped_for_test();
    let db = g.handle();
    let sid = "s-twice";
    {
        let conn = db.lock();
        session(&conn, sid, 3);
        commands::queue_in(&conn, sid, &k5_agent_link::Command::Deliver { delivery_id: "m_twice00001".into(), text: "x".into(), source: DeliverySource::Msg }, NOW).unwrap();
        commands::take_unsent(&conn, sid, 1, "r1", NOW).unwrap();
        commands::record_ack(&conn, sid, 1, &AckResult::Failed { reason: "no".into(), error_kind: None }, NOW).unwrap();
    }
    let s = sink::Sink;
    let r = PaneSessionRef { session_id: sid, pane_run_id: Some("r1") };
    s.on_settled(&r, 1);
    s.on_settled(&r, 1);
    worker::handle(sid, 1);
    worker::handle(sid, 1);
    let c = commands::get(&db.lock(), sid, 1).unwrap().unwrap();
    assert!(c.sinks_told, "told once, and the second call found it told");
    assert!(worker::tests_seam::seen("m_twice00001").is_some(), "the late-failure function ran");
}

/// One case per source: the delivery is held, the call returns, the session
/// dies, and the late-failure function shows it where that source's sender
/// looks. Here the function's choice is read through the test seam (origin
/// and words); the PTY versions, which read the Thread, the ticket, the
/// chat and the inbox themselves, are in
/// `tests/pane_s2a_pty_integration.rs`.
#[test]
fn every_source_fails_late_where_its_sender_looks() {
    let g = k2_core::db::scoped_for_test();
    let db = g.handle();
    let sid = "s-late";
    {
        let conn = db.lock();
        session(&conn, sid, 3);
    }
    let ws = scratch_ws();
    let package = k2_core::inbox::compose(std::path::Path::new(&ws), "A package", "its cover", None, None, None).unwrap().id;
    let origins = [
        (Origin::Recorded, "recorded"),
        (Origin::InboxWake { package: package.clone(), workspace: ws.clone() }, "inbox"),
        (Origin::Unrecorded, "unrecorded"),
        (Origin::DaemonNotice, "daemon_notice"),
        (Origin::Heartbeat { heartbeat: "proj/daily".into() }, "heartbeat"),
        (Origin::Thread { addr: "alice".into(), turn: "t1".into() }, "thread"),
        (Origin::CardAnswer { addr: "alice".into(), card: "c1".into() }, "card"),
        (Origin::Ticket { ticket: "tk-1".into() }, "ticket"),
        (Origin::ProjectChat { group: "g-1".into() }, "project"),
        (Origin::Compose, "compose"),
        (Origin::Wake, "wake"),
        (Origin::Sources { source: "rss".into() }, "sources"),
        (Origin::Ci, "ci"),
        (Origin::Compute, "compute"),
        (Origin::Docs, "docs"),
        (Origin::Notice { kind: "approvals".into() }, "notice"),
        (Origin::Signals, "signals"),
    ];
    let mut ids = Vec::new();
    for (o, _) in &origins {
        let tag = Tag::new(o.clone(), DeliverySource::Msg);
        // Held: queued, and the call returned (its ticket dropped).
        let q = qq(sid, &tag, "[from alice] a message").expect("queued");
        drop(q);
        ids.push(tag.delivery_id);
    }
    {
        let conn = db.lock();
        commands::take_unsent(&conn, sid, 1, "r1", NOW).unwrap();
        assert!(sessions::mark_dead(&conn, sid, sessions::reason::PTY_EXITED, NOW).unwrap());
    }
    let untold: Vec<u64> = commands::untold(&db.lock()).unwrap().into_iter().map(|c| c.seq).collect();
    assert_eq!(untold.len(), origins.len(), "every one is the sinks' to tell");
    for seq in untold {
        worker::handle(sid, seq);
    }
    for ((_, kind), id) in origins.iter().zip(&ids) {
        let (seen_kind, words) = worker::tests_seam::seen(id).unwrap_or_else(|| panic!("{kind}: never shown"));
        assert_eq!(&seen_kind, kind);
        assert!(words.contains("may or may not have reached the agent"), "{kind}: sent, never acked: {words}");
        let c = commands::state_on(&db.lock(), sid, id).unwrap().unwrap();
        assert!(c.sinks_told, "{kind}: told once");
        assert!(!c.has_body, "{kind}: its kept text (if any) is purged once the fallback had it");
    }
}

/// The fallback sources: held then accepted writes nothing
/// anywhere else; held then failed shows exactly once, however often the
/// worker hears of it.
#[test]
fn a_fallback_source_held_then_accepted_writes_nothing_and_failed_writes_once() {
    let g = k2_core::db::scoped_for_test();
    let db = g.handle();
    let sid = "s-fallback";
    {
        let conn = db.lock();
        session(&conn, sid, 3);
    }
    let ok = Tag::new(Origin::Ci, DeliverySource::Msg);
    let bad = Tag::new(Origin::Ci, DeliverySource::Msg);
    drop(qq(sid, &ok, "ci: green").unwrap());
    drop(qq(sid, &bad, "ci: red").unwrap());
    {
        let conn = db.lock();
        commands::take_unsent(&conn, sid, 1, "r1", NOW).unwrap();
        commands::record_ack(&conn, sid, 1, &AckResult::Accepted { turn_id: Some("t".into()) }, NOW).unwrap();
        commands::record_ack(&conn, sid, 2, &AckResult::Failed { reason: "no".into(), error_kind: None }, NOW).unwrap();
        assert!(commands::kept_text(&conn, sid, 2).unwrap().is_some(), "kept for its fallback");
    }
    for _ in 0..2 {
        worker::handle(sid, 1);
        worker::handle(sid, 2);
    }
    assert!(worker::tests_seam::seen(&ok.delivery_id).is_none(), "accepted: no fallback");
    assert!(worker::tests_seam::seen(&bad.delivery_id).is_some(), "failed: its fallback");
    assert!(commands::kept_text(&db.lock(), sid, 2).unwrap().is_none(), "purged once written");
}

/// A call still attached owns its command's final state; the
/// worker leaves it be (no double: the call's answer says it).
#[test]
fn the_worker_leaves_a_command_whose_call_still_waits() {
    let g = k2_core::db::scoped_for_test();
    let db = g.handle();
    let sid = "s-attached";
    {
        let conn = db.lock();
        session(&conn, sid, 3);
    }
    let tag = Tag::new(Origin::Ci, DeliverySource::Msg);
    let q = qq(sid, &tag, "x").unwrap();
    {
        let conn = db.lock();
        commands::take_unsent(&conn, sid, 1, "r1", NOW).unwrap();
        commands::record_ack(&conn, sid, 1, &AckResult::Failed { reason: "no".into(), error_kind: None }, NOW).unwrap();
    }
    worker::handle(sid, 1);
    assert!(worker::tests_seam::seen(&tag.delivery_id).is_none(), "the call answers it");
    let a = wait(q, Duration::from_secs(1));
    assert_eq!((a.state, a.success()), (DeliveryState::Failed, false));
    assert!(commands::get(&db.lock(), sid, 1).unwrap().unwrap().sinks_told, "the call marked it told");
}

fn answer(state: DeliveryState, reason: Option<&str>, sent: bool) -> PaneAnswer {
    PaneAnswer { session_id: "s-ans".into(), seq: Some(1), state, reason: reason.map(str::to_owned), sent, type_it: false }
}

/// The answers' table, and the seven answers that print `success` as
/// "delivered": they read `delivered()`, true only at accepted or
/// turn_started; a held delivery is success with its state; a refusal or
/// failure carries the pane's reason in `hint`.
#[test]
fn the_cascades_answer_follows_the_table() {
    use crate::workspace_msg::MsgResponse;
    let tag = Tag::new(Origin::Compose, DeliverySource::Compose);
    for (state, success, delivered) in [
        (DeliveryState::Accepted, true, true),
        (DeliveryState::TurnStarted, true, true),
        (DeliveryState::Queued, true, false),
        (DeliveryState::Starting, true, false),
        (DeliveryState::WaitingInTurn, true, false),
        (DeliveryState::Refused, false, false),
        (DeliveryState::Failed, false, false),
    ] {
        let r = MsgResponse::from_pane(&answer(state, Some("why"), true), "b", &tag);
        assert_eq!((r.success, r.delivered()), (success, delivered), "{state}");
        assert_eq!(r.state.as_deref(), Some(state.as_str()));
        let v = serde_json::to_value(&r).unwrap();
        assert_eq!(v["state"], state.as_str(), "the state is on the wire");
        assert!(v.get("pane").is_none(), "internal facts stay off the wire");
        if !success {
            assert!(r.hint.as_deref().is_some_and(|h| h.contains("why")), "{state}: {r:?}");
        }
    }
    let stalled = MsgResponse::from_pane(&answer(DeliveryState::Queued, Some(STALLED_REASON), false), "b", &tag);
    assert_eq!((stalled.success, stalled.state_reason.as_deref()), (true, Some("agent link stalled")));
    // A typed answer keeps its own meaning, and no state.
    let mut typed = MsgResponse::fail(crate::workspace_msg::MsgReason::PtyDied);
    typed.success = true;
    assert!(typed.delivered() && typed.state.is_none());
    // The Thread's design answers (two of the seven).
    let held = crate::overlay_routes::ThreadDelivery { success: true, target_session_id: None, state: Some("starting".into()) };
    assert!(!held.delivered());
    let done = crate::overlay_routes::ThreadDelivery { success: true, target_session_id: None, state: Some("accepted".into()) };
    assert!(done.delivered());
}

/// The new answer codes, reasons and error kinds, in one list.
#[test]
fn the_new_codes_reasons_and_error_kinds_are_pinned() {
    use k2_core::pane::commands as c;
    assert_eq!(
        [
            SLASH_REFUSED,
            STALLED_REASON,
            DEAD_REASON,
            NO_TURN_REASON,
            c::PROCESS_EXITED,
            c::UNREADABLE_ROW,
            c::HELD_TOO_LONG,
            c::HELD_TOO_LONG_KIND,
            c::TURN_NEVER_ENDED,
            c::TURN_FAILED,
            k5_agent_link::RAW_OPEN_REASON,
            k5_agent_link::SIGN_IN_REASON,
        ],
        [
            "pane_slash_unavailable",
            "agent link stalled",
            "the agent's pane has ended",
            "no turn is running",
            "process_exited",
            "unreadable command row",
            "held over 24 hours and never taken by the agent",
            "held_too_long",
            "turn_never_ended",
            "turn_failed",
            "the raw CLI is open",
            "the agent is signing in",
        ]
    );
    // The answer codes `from_pane` writes.
    let tag = Tag::new(Origin::Compose, DeliverySource::Compose);
    let refused = crate::workspace_msg::MsgResponse::from_pane(&answer(DeliveryState::Refused, None, true), "b", &tag);
    let failed = crate::workspace_msg::MsgResponse::from_pane(&answer(DeliveryState::Failed, None, true), "b", &tag);
    assert_eq!((refused.reason.as_deref(), failed.reason.as_deref()), (Some("pane_refused"), Some("pane_failed")));
    assert_eq!(k2_core::overlay::SystemNotice::info("delivery.pane_failed").code, "delivery.pane_failed");
}

/// The journal at boot: a Thread row whose line is already in
/// the pane's queue (found by its turn id) gets no notice; the id is the
/// same one the delivery used.
#[test]
fn the_journals_boot_rule_finds_a_queued_thread_line_by_its_turn() {
    let g = k2_core::db::scoped_for_test();
    let db = g.handle();
    let sid = "s-journal";
    {
        let conn = db.lock();
        session(&conn, sid, 3);
    }
    let tag = crate::overlay_routes::thread_tag("alice", Some("turn-7"), false);
    assert_eq!(tag.delivery_id, crate::overlay_routes::thread_tag("alice", Some("turn-7"), false).delivery_id, "stable");
    let card = crate::overlay_routes::thread_tag("alice", Some("turn-7"), true);
    assert_eq!(card.source, DeliverySource::CardAnswer, "a card's answer keeps its source");
    assert_eq!(Origin::of(&card.delivery_id), Origin::CardAnswer { addr: "alice".into(), card: "turn-7".into() });
    drop(qq(sid, &tag, "[thread:alice] hi").unwrap());
    let found = commands::state(&tag.delivery_id).unwrap();
    assert!(found.is_some(), "the queue owns it: no notice");
    let body = serde_json::json!({
        "lane": "l", "addr": "alice", "payload": "[thread:alice] hi", "from": "bob", "guest": false,
        "via": "thread", "command": "", "turn": {"conversation_id": "c", "turn_id": "turn-7", "started_at": 1}
    });
    let row = k2_core::delivery_journal::JournalRow {
        id: "j-1".into(), lane: "l".into(), kind: "thread".into(), body: body.to_string(), queued_at: 1, started_at: Some(1),
    };
    use std::sync::atomic::Ordering;
    let before = crate::overlay_routes::JOURNAL_NOTICES.load(Ordering::SeqCst);
    crate::overlay_routes::abandon_thread_delivery(&row, crate::delivery_journal::Abandon::Interrupted);
    assert_eq!(crate::overlay_routes::JOURNAL_NOTICES.load(Ordering::SeqCst), before, "queued in the pane: no notice");
    // A row whose line never reached the queue gets its notice.
    let other = k2_core::delivery_journal::JournalRow {
        body: row.body.replace("turn-7", "turn-8"),
        ..row
    };
    crate::overlay_routes::abandon_thread_delivery(&other, crate::delivery_journal::Abandon::Interrupted);
    assert_eq!(crate::overlay_routes::JOURNAL_NOTICES.load(Ordering::SeqCst), before + 1, "not queued: the notice");
}

// ── the real places, the boot, the crash rules ─────

fn scratch_ws() -> String {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("k2-s4a-ws-{}-{n}", std::process::id()));
    std::fs::create_dir_all(dir.join(".k2")).unwrap();
    dir.display().to_string()
}

fn facts(ws: &str) -> commands::QueueFacts {
    commands::QueueFacts { workspace: Some(ws.to_owned()), untrusted: false, sidecar: None, typed_form: None }
}

fn qq(sid: &str, tag: &Tag, text: &str) -> Result<Queued, PaneAnswer> {
    queue(sid, tag, text, false, &facts(&scratch_ws()))
}

fn inbox_hits(ws: &str, id: &str) -> usize {
    k2_core::inbox::search(std::path::Path::new(ws), id).len()
}

/// Queue `tag` with `ws`'s facts, serve it, kill the session, and hand
/// every untold command to the worker `times` times.
fn fail_late(sid: &str, tag: &Tag, ws: &str, times: usize) {
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        session(&conn, sid, 3);
    }
    drop(queue(sid, tag, "[from k2] the note's text", false, &facts(ws)).unwrap());
    let untold: Vec<u64> = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        commands::take_unsent(&conn, sid, 1, "r1", NOW).unwrap();
        sessions::mark_dead(&conn, sid, sessions::reason::PTY_EXITED, NOW).unwrap();
        commands::untold(&conn).unwrap().into_iter().filter(|c| c.session_id == sid).map(|c| c.seq).collect()
    };
    for _ in 0..times {
        for seq in &untold {
            worker::handle(sid, *seq);
        }
        worker::boot();
    }
}

/// Each fallback source's late failure is an inbox item in
/// the workspace stored at the queueing (no live session needed), exactly
/// once however often the worker and the boot hear of it.
#[test]
fn every_fallback_source_writes_one_real_inbox_item() {
    let g = k2_core::db::scoped_for_test();
    let _db = g.handle();
    for (i, o) in [
        Origin::Sources { source: "rss".into() },
        Origin::Ci,
        Origin::Compute,
        Origin::Signals,
        Origin::Unrecorded,
        Origin::DaemonNotice,
    ]
    .into_iter()
    .enumerate()
    {
        let ws = scratch_ws();
        let tag = Tag::new(o.clone(), DeliverySource::Msg);
        fail_late(&format!("s-real-{i}"), &tag, &ws, 2);
        assert_eq!(inbox_hits(&ws, &tag.delivery_id), 1, "{o}: one inbox item");
        let items = k2_core::inbox::list_root(std::path::Path::new(&ws));
        assert_eq!(items.len(), 1, "{o}");
        let text = k2_core::inbox::read_by_id(std::path::Path::new(&ws), &items[0].id).unwrap();
        assert!(text.contains("the note's text"), "{o}: the kept text is the item: {text}");
    }
}

/// Decision 10: an inbox wake's late failure is one line on its package's
/// cover, in the package's workspace.
#[test]
fn an_inbox_wake_that_fails_late_adds_one_line_to_its_package() {
    let g = k2_core::db::scoped_for_test();
    let _db = g.handle();
    let ws = scratch_ws();
    let pkg = k2_core::inbox::compose(std::path::Path::new(&ws), "A package", "its cover", None, None, None).unwrap().id;
    let tag = Tag::new(Origin::InboxWake { package: pkg.clone(), workspace: ws.clone() }, DeliverySource::InboxWake);
    fail_late("s-wake-cover", &tag, &scratch_ws(), 2);
    let cover = k2_core::inbox::read_by_id(std::path::Path::new(&ws), &pkg).unwrap();
    assert_eq!(cover.matches("the wake for this package failed").count(), 1, "{cover}");
    assert!(cover.contains("its cover"));
}

/// Decision 10: a project chat's late failure is a line in that chat.
#[test]
fn a_project_chat_late_failure_is_a_line_in_the_chat() {
    let g = k2_core::db::scoped_for_test();
    let _db = g.handle();
    let group = k2_core::project_groups::create_group("s4a-chat").unwrap();
    let tag = Tag::new(Origin::ProjectChat { group: group.id.clone() }, DeliverySource::Msg);
    fail_late("s-chat", &tag, &scratch_ws(), 1);
    let page = k2_core::project_groups::list_messages_after_seq(&group.id, 0, None).unwrap();
    assert!(page.messages.iter().any(|m| m.body.contains("may or may not have reached the agent")), "{:?}", page.messages.len());
}

/// A turn that failed after the agent took the message has its own words,
/// and no cover line or heartbeat failure row.
#[test]
fn a_turn_failed_after_acceptance_has_its_own_words_and_no_cover_line() {
    let g = k2_core::db::scoped_for_test();
    let db = g.handle();
    let ws = scratch_ws();
    let pkg = k2_core::inbox::compose(std::path::Path::new(&ws), "A package", "its cover", None, None, None).unwrap().id;
    let tag = Tag::new(Origin::InboxWake { package: pkg.clone(), workspace: ws.clone() }, DeliverySource::InboxWake);
    let sid = "s-after";
    {
        let conn = db.lock();
        session(&conn, sid, 3);
    }
    drop(queue(sid, &tag, "[inbox:x] open it", false, &facts(&ws)).unwrap());
    {
        let conn = db.lock();
        commands::take_unsent(&conn, sid, 1, "r1", NOW).unwrap();
        commands::record_ack(&conn, sid, 1, &AckResult::Accepted { turn_id: Some("t".into()) }, NOW).unwrap();
        commands::mark_told(&conn, sid, 1, DeliveryState::Accepted).unwrap();
        commands::record_turn_failed(&conn, sid, Some(&tag.delivery_id), "t", Some("the model errored"), NOW).unwrap();
    }
    worker::handle(sid, 1);
    let (_, words) = worker::tests_seam::seen(&tag.delivery_id).expect("told");
    assert!(words.starts_with("The agent took this message, then its turn failed"), "{words}");
    let cover = k2_core::inbox::read_by_id(std::path::Path::new(&ws), &pkg).unwrap();
    assert!(!cover.contains("wake for this package failed"), "no cover line: {cover}");
}

/// The boot reconcile tells each untold command once, and the
/// kept-text scan, read after it, doesn't tell it again.
#[test]
fn the_boot_reconcile_and_the_kept_text_scan_tell_once() {
    let g = k2_core::db::scoped_for_test();
    let db = g.handle();
    let ws = scratch_ws();
    let tag = Tag::new(Origin::Ci, DeliverySource::Msg);
    let sid = "s-boot";
    {
        let conn = db.lock();
        session(&conn, sid, 3);
    }
    drop(queue(sid, &tag, "ci: red", false, &facts(&ws)).unwrap());
    {
        let conn = db.lock();
        commands::take_unsent(&conn, sid, 1, "r1", NOW).unwrap();
        commands::record_ack(&conn, sid, 1, &AckResult::Failed { reason: "no".into(), error_kind: None }, NOW).unwrap();
        assert!(commands::kept_text(&conn, sid, 1).unwrap().is_some(), "untold, kept: the state a crash leaves");
    }
    worker::boot();
    worker::boot();
    assert_eq!(inbox_hits(&ws, &tag.delivery_id), 1, "once");
    let conn = db.lock();
    assert!(commands::kept_text(&conn, sid, 1).unwrap().is_none(), "purged once written");
    assert!(commands::get(&conn, sid, 1).unwrap().unwrap().sinks_told);
}

/// The boot after the pane reload (`pane_link::death::after_ready`): a
/// message queued and settled while the reload still runs, before the
/// worker has started (its settle job reaches no worker), is told by the
/// worker's boot reconcile once the reload is done: once, not lost, and a
/// settle job that does reach the worker afterwards tells nothing again.
/// The reload task keeps that order: the PTY cache (and the 0340 check),
/// the stored stalled lines, then the worker, then the reload is done; the
/// possibly-stuck note rides the watchdog's tick.
#[test]
fn a_message_settled_during_the_reload_is_told_once_after_it() {
    let g = k2_core::db::scoped_for_test();
    let db = g.handle();
    let ws = scratch_ws();
    let tag = Tag::new(Origin::Ci, DeliverySource::Msg);
    let sid = "s-reload";
    {
        let conn = db.lock();
        session(&conn, sid, 3);
    }
    drop(queue(sid, &tag, "ci: red while the reload runs", false, &facts(&ws)).unwrap());
    {
        let conn = db.lock();
        commands::take_unsent(&conn, sid, 1, "r1", NOW).unwrap();
        commands::record_ack(&conn, sid, 1, &AckResult::Failed { reason: "no".into(), error_kind: None }, NOW).unwrap();
        assert!(!commands::get(&conn, sid, 1).unwrap().unwrap().sinks_told, "no worker yet: untold");
    }
    // The worker's first job, once the reload task starts it.
    worker::boot();
    assert_eq!(inbox_hits(&ws, &tag.delivery_id), 1, "told once the reload is done: not lost");
    // The settle job that does reach the worker, and a second look.
    worker::handle(sid, 1);
    worker::boot();
    assert_eq!(inbox_hits(&ws, &tag.delivery_id), 1, "once");
    assert!(commands::get(&db.lock(), sid, 1).unwrap().unwrap().sinks_told);

    // The boot's order, anchored on what it protects rather than on a fn or
    // a task, so it holds wherever the reload runs: in the fn that starts the
    // deliveries' worker, the stored stalled lines, then the reload, then
    // the worker, then the reload's own reload_done() (the first after the
    // worker; the no-runtime return's own call before it is no reload's).
    let src = include_str!("../pane_link/death.rs");
    let src = src.split("\n#[cfg(test)]\nmod tests").next().expect("prod part");
    let start = "crate::pane_deliveries::worker::start();";
    assert_eq!(src.matches(start).count(), 1, "the worker starts in one place");
    let at = src.find(start).expect(start);
    let fn_start = ["\nfn ", "\nasync fn ", "\npub fn ", "\npub(crate) fn ", "\npub(super) fn "]
        .iter()
        .filter_map(|h| src[..at].rfind(h))
        .max()
        .expect("inside a fn");
    let fn_end = at + src[at..].find("\n}\n").expect("its end");
    let body = &src[fn_start..fn_end];
    let pos = |n: &str| body.find(n).unwrap_or_else(|| panic!("the fn that starts the worker has no {n}"));
    let worker = pos(start);
    assert!(body[worker..].contains("reload_done();"), "reload_done() after the worker starts, in the same fn");
    // The stored stalled lines before the load, so no pane that outlived
    // the restart can revive its session (and clear its line) before the
    // line is restored.
    assert!(pos("crate::pane_activity::restore_stalled_from_store") < pos("reload_pty_cache("), "the stalled lines before the reload lets a pane in");
    assert!(pos("crate::pane_activity::restore_stalled_from_store") < worker, "the stalled lines before the worker");
    assert!(pos("reload_pty_cache(") < worker, "the reload before the worker");
    // The possibly-stuck note on the watchdog's tick, after its look.
    let tick = &src[src.find("check_all(Instant::now(), boot, &").expect("the watchdog's look")..];
    let tick = &tick[..tick.find("\n}\n").unwrap_or(tick.len())];
    assert!(tick.contains("super::stuck::note_all("), "the possibly-stuck note on the watchdog's tick");
    let reload = &src[src.find("fn reload_pty_cache(").expect("reload_pty_cache")..];
    assert!(reload.find("sessions::missing_columns(").expect("the 0340 check") < reload.find("sessions::load_pty_cache(").expect("the load"), "the 0340 check first");
}

/// The crash between the typing intent and its end: the boot scan finds the
/// mark, tells the sender it may not have arrived, purges the text and
/// never types it again.
#[test]
fn an_interrupted_typing_found_at_boot_is_told_and_never_typed_again() {
    let g = k2_core::db::scoped_for_test();
    let db = g.handle();
    let sid = "s-typed-crash";
    let tag = Tag::new(Origin::Compose, DeliverySource::Compose);
    {
        let conn = db.lock();
        session(&conn, sid, 3);
    }
    drop(queue(sid, &tag, "type me", false, &facts(&scratch_ws())).unwrap());
    {
        let conn = db.lock();
        commands::take_unsent(&conn, sid, 1, "r1", NOW).unwrap();
        commands::record_ack(&conn, sid, 1, &AckResult::Refused { reason: k5_agent_link::RAW_OPEN_REASON.into(), error_kind: None }, NOW).unwrap();
        // The call owned it, set its intent, and the daemon died typing.
        commands::mark_told(&conn, sid, 1, DeliveryState::Refused).unwrap();
        assert!(commands::mark_typing(&conn, sid, 1).unwrap());
    }
    worker::boot();
    let (_, words) = worker::tests_seam::seen(&tag.delivery_id).expect("told");
    assert!(words.contains("may not have arrived") && words.contains("won't type it again"), "{words}");
    assert!(commands::kept_text(&db.lock(), sid, 1).unwrap().is_none(), "purged, never retyped");
}

/// The hand-over tells the senders of what the old run held, through the
/// worker, once.
#[test]
fn the_hand_over_tells_the_senders_of_what_the_old_run_held() {
    use crate::pane_link::sink::{HandOverInfo, PaneEventSink, PaneSessionRef};
    let g = k2_core::db::scoped_for_test();
    let db = g.handle();
    let sid = "s-hand";
    let tag = Tag::new(Origin::Compose, DeliverySource::Compose);
    {
        let conn = db.lock();
        session(&conn, sid, 3);
    }
    drop(queue(sid, &tag, "x", false, &facts(&scratch_ws())).unwrap());
    {
        let conn = db.lock();
        commands::take_unsent(&conn, sid, 1, "r-old", NOW).unwrap();
        commands::fail_on_takeover(&conn, sid, "r-old", NOW).unwrap();
    }
    let hand = HandOverInfo { old_run_id: Some("r-old".into()), old_pid: None, new_run_id: Some("r-new".into()), new_pid: None };
    sink::Sink.on_hand_over(&PaneSessionRef { session_id: sid, pane_run_id: Some("r-new") }, &hand);
    // The sink hands it to the worker thread; run the worker's job here.
    worker::handle(sid, 1);
    let (_, words) = worker::tests_seam::seen(&tag.delivery_id).expect("told");
    // Sent and never acked: it may have been acted on.
    assert_eq!(words, commands::HANDED_OVER_REASON);
    assert!(commands::get(&db.lock(), sid, 1).unwrap().unwrap().sinks_told);
}

// ── notes deduplicated by delivery id; a sidecar's fallback ──────────

fn workspace_row(name: &str) -> (String, String) {
    let ws = scratch_ws();
    let id = format!("p-{name}");
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute("INSERT INTO projects (id, name, path) VALUES (?1, ?2, ?3)", rusqlite::params![id, name, ws]).unwrap();
    (id, ws)
}

/// Decision 10 and 3: a Thread's late failure is one notice in that
/// Thread, read back from its items, however often it is told.
#[test]
fn a_thread_late_failure_is_one_notice_in_its_thread() {
    let g = k2_core::db::scoped_for_test();
    let _db = g.handle();
    let (project, _ws) = workspace_row("s4a-thread-ws");
    // The Thread's address resolves through the workspace's pinned chat.
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::db::schema::WorkspaceSession::upsert(&conn, "ws-s4a-thread", &project, None, Some("conv-s4a-thread"), "claude", "system", "running")
            .expect("pin the chat");
    }
    let tag = crate::overlay_routes::thread_tag("s4a-thread-ws", Some("turn-1"), false);
    fail_late("s-thread-real", &tag, &scratch_ws(), 3);
    let bodies = crate::overlay_routes::thread_bodies_for_tests("s4a-thread-ws");
    let mine: Vec<&String> = bodies.iter().filter(|b| b.contains(&tag.delivery_id)).collect();
    assert_eq!(mine.len(), 1, "one notice: {bodies:?}");
    assert!(mine[0].contains("may or may not have reached the agent"), "{}", mine[0]);
}

/// Decision 10 and 3: a ticket's late failure is one comment on it, read
/// back from its comments, however often it is told.
#[test]
fn a_ticket_late_failure_is_one_comment_on_it() {
    let g = k2_core::db::scoped_for_test();
    let _db = g.handle();
    let (project, _ws) = workspace_row("s4a-ticket-ws");
    let item = k2_core::feedback::create(k2_core::feedback::NewFeedback {
        project_id: project,
        session_id: None,
        session_kind: None,
        agent_name: "alice".into(),
        kind: "question".into(),
        title: "a question".into(),
        body: None,
        options: None,
        priority: 0,
    })
    .unwrap();
    let tag = Tag::new(Origin::Ticket { ticket: item.id.clone() }, DeliverySource::TicketAnswer);
    fail_late("s-ticket-real", &tag, &scratch_ws(), 3);
    let (_, comments) = k2_core::feedback::get_with_comments(&item.id).expect("the ticket");
    let mine: Vec<_> = comments.iter().filter(|c| c.body.contains(&tag.delivery_id)).collect();
    assert_eq!(mine.len(), 1, "one comment");
    assert!(mine[0].body.contains("may or may not have reached the agent"));
}

/// A project chat's line is written once however often the late failure is
/// told (the earlier chat test reads it once; this one tells it three
/// times).
#[test]
fn a_project_chat_late_failure_is_one_line_however_often_told() {
    let g = k2_core::db::scoped_for_test();
    let _db = g.handle();
    let group = k2_core::project_groups::create_group("s4a-chat-once").unwrap();
    let tag = Tag::new(Origin::ProjectChat { group: group.id.clone() }, DeliverySource::Msg);
    fail_late("s-chat-once", &tag, &scratch_ws(), 3);
    let page = k2_core::project_groups::list_messages_after_seq(&group.id, 0, None).unwrap();
    assert_eq!(page.messages.iter().filter(|m| m.body.contains(&tag.delivery_id)).count(), 1);
}

/// A sidecar's fallback lands in the workspace's own inbox, with the
/// sidecar's address in the item's header, whether the sidecar runs in a
/// worktree or in the workspace folder itself. The place comes from the
/// cascade's target (the tab's project), stored at the queueing, never from
/// the live session's folder.
#[test]
fn a_sidecars_fallback_lands_in_the_workspace_inbox_naming_it() {
    let g = k2_core::db::scoped_for_test();
    let _db = g.handle();
    let ws = scratch_ws();
    let worktree = format!("{ws}/.k2/worktrees/scientist");
    for (i, cwd) in [worktree.as_str(), ws.as_str()].into_iter().enumerate() {
        let target = crate::workspace_msg::MsgTarget::Sidecar {
            path: ws.clone(),
            handle: "scientist".into(),
            conversation_key: format!("conv-{i}"),
            current_handle: "scientist".into(),
        };
        let (workspace, sidecar) = crate::workspace_msg::place_of(&target, "sales/scientist");
        let mut tag = Tag::new(Origin::Ci, DeliverySource::Msg);
        tag.workspace = workspace;
        tag.sidecar = sidecar;
        let f = tag.facts(cwd, false);
        assert_eq!(f.workspace.as_deref(), Some(ws.as_str()), "case {i}: the workspace, not {cwd}");
        assert_eq!(f.sidecar.as_deref(), Some("sales/scientist"));
        let sid = format!("s-sidecar-{i}");
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            session(&conn, &sid, 3);
        }
        drop(queue(&sid, &tag, "ci: red", false, &f).unwrap());
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            commands::take_unsent(&conn, &sid, 1, "r1", NOW).unwrap();
            sessions::mark_dead(&conn, &sid, sessions::reason::PTY_EXITED, NOW).unwrap();
        }
        worker::handle(&sid, 1);
        let items = k2_core::inbox::list_root(std::path::Path::new(&ws));
        let mine: Vec<_> = items.iter().filter(|it| k2_core::inbox::read_by_id(std::path::Path::new(&ws), &it.id).is_ok_and(|t| t.contains(&tag.delivery_id))).collect();
        assert_eq!(mine.len(), 1, "case {i}: in the workspace's inbox");
        assert_eq!(mine[0].for_addr.as_deref(), Some("sales/scientist"), "case {i}: named in the header");
        assert!(!std::path::Path::new(&worktree).join(".k2/inbox").exists(), "never the worktree's inbox");
    }
}

/// A recorded delivery the pane refused because the raw CLI is open, at
/// `at`: its row says so, and a Postal replay sees it in flight.
fn raw_refused_row(db: &k2_core::db::DbLock, sid: &str, at: i64) -> String {
    use k2_core::hire::deliveries;
    let tag = Tag::new(Origin::Compose, DeliverySource::Compose);
    {
        let conn = db.lock();
        session(&conn, sid, 3);
        deliveries::record(&conn, &deliveries::Delivery { id: tag.delivery_id.clone(), via: "owner".into(), target: "b".into(), ..Default::default() })
            .unwrap();
    }
    drop(queue(sid, &tag, "type me", false, &facts(&scratch_ws())).unwrap());
    let conn = db.lock();
    commands::take_unsent(&conn, sid, 1, "r1", at).unwrap();
    commands::record_ack(&conn, sid, 1, &AckResult::Refused { reason: k5_agent_link::RAW_OPEN_REASON.into(), error_kind: None }, at).unwrap();
    let d = deliveries::get(&conn, &tag.delivery_id).unwrap();
    assert_eq!(deliveries::postal_replay(&d), deliveries::PostalReplay::InFlight { state: "refused".into() }, "{sid}");
    tag.delivery_id
}

/// Every way a raw refusal ends without the typing (a typing a
/// restart cut short, the pane ended first, a sign-in, the 24 h expiry)
/// leaves its row settled `failed`, never at the raw refusal: a Postal
/// replay may release it, and its stored file lands in the inbox.
#[test]
fn a_raw_refusal_that_is_never_typed_settles_its_row() {
    use k2_core::hire::deliveries;
    let g = k2_core::db::scoped_for_test();
    let db = g.handle();
    let settled = |id: &str, why: &str| {
        let d = deliveries::get(&db.lock(), id).unwrap();
        assert_eq!((d.state.as_deref(), d.delivered), (Some("failed"), false), "{why}: {:?}", d.reason);
        assert_ne!(d.reason.as_deref(), Some(k5_agent_link::RAW_OPEN_REASON), "{why}");
        assert_eq!(deliveries::postal_replay(&d), deliveries::PostalReplay::Undelivered, "{why}");
    };
    // A restart cut the typing short.
    let cut = raw_refused_row(&db, "s-raw-cut", NOW);
    {
        let conn = db.lock();
        commands::mark_told(&conn, "s-raw-cut", 1, DeliveryState::Refused).unwrap();
        assert!(commands::mark_typing(&conn, "s-raw-cut", 1).unwrap());
    }
    worker::boot();
    settled(&cut, "the typing cut short");
    // The pane ended before it could be typed.
    let dead = raw_refused_row(&db, "s-raw-dead", NOW);
    sessions::mark_dead(&db.lock(), "s-raw-dead", sessions::reason::STOPPED, NOW).unwrap();
    worker::handle("s-raw-dead", 1);
    settled(&dead, "the pane ended");
    // A sign-in has the terminal: never typed.
    let sign_in = raw_refused_row(&db, "s-raw-sign-in", NOW);
    sessions::set_raw(&db.lock(), "s-raw-sign-in", Some(RawFor::SignIn), NOW).unwrap();
    worker::handle("s-raw-sign-in", 1);
    settled(&sign_in, "a sign-in");
    // Kept 24 hours and never typed.
    let old = k2_core::pane::now_ms() - commands::KEPT_MAX_AGE_MS - 60_000;
    let expired = raw_refused_row(&db, "s-raw-old", old);
    worker::boot();
    settled(&expired, "the 24 h expiry");
}

/// A call's held Chatter line can come after its command
/// settled and the worker ran (the window between the ticket's finish and
/// the hold). Accepted by then: recorded at once, and once. Refused or
/// failed by then: dropped. Either way nothing stays held in memory.
#[test]
fn a_chatter_line_held_after_the_settle_is_recorded_or_dropped_at_once() {
    use worker::tests_seam::{chatter_pending, flushes};
    let g = k2_core::db::scoped_for_test();
    let db = g.handle();
    for (sid, end, recorded) in [("s-chat-ok", DeliveryState::Accepted, 1), ("s-chat-no", DeliveryState::Failed, 0)] {
        {
            let conn = db.lock();
            session(&conn, sid, 3);
        }
        let tag = Tag::new(Origin::Compose, DeliverySource::Compose);
        let q = qq(sid, &tag, "[from alice] hi").expect("queued");
        let seq = q.seq;
        let a = wait(q, Duration::ZERO);
        assert!(a.held(), "the call answered held: {a:?}");
        // The window: the pane settles it and the worker runs first.
        {
            let conn = db.lock();
            let mv = commands::Move::to(end).reason("the agent's pane has ended");
            commands::settle(&conn, commands::Target::Seq { session_id: sid, seq }, &mv, NOW).unwrap();
        }
        worker::handle(sid, seq);
        let line = worker::ChatterLine {
            workspace_token: "no-such-workspace".into(),
            from: crate::overlay_routes::sender::ChatterFrom::as_sent("alice").to_owned_from(),
            text: "[from alice] hi".into(),
            via: "msg".into(),
            delivery_id: None,
            summary: None,
        };
        worker::chatter_hold(sid, &tag.delivery_id, line);
        assert!(!chatter_pending(&tag.delivery_id), "{end:?}: nothing stays held");
        assert_eq!(flushes(&tag.delivery_id), recorded, "{end:?}: recorded once, or dropped");
        // A later settle signal changes nothing.
        worker::handle(sid, seq);
        assert_eq!(flushes(&tag.delivery_id), recorded, "{end:?}: still once");
    }
}

/// A pane below contract 3 refuses because the raw CLI is open, but keeps
/// no text, so nothing will ever type it. Its row is a plain refusal (never
/// "in flight" for a Postal replay), the call that owns the telling answers
/// so, and with no call left the worker tells the sender in those words.
#[test]
fn a_raw_refusal_with_no_kept_text_is_a_plain_refusal_and_its_sender_is_told() {
    use k2_core::hire::deliveries;
    let g = k2_core::db::scoped_for_test();
    let db = g.handle();
    let refused = |sid: &str| -> (Tag, Queued) {
        let tag = Tag::new(Origin::Compose, DeliverySource::Compose);
        {
            let conn = db.lock();
            session(&conn, sid, 2);
            deliveries::record(&conn, &deliveries::Delivery { id: tag.delivery_id.clone(), via: "owner".into(), target: "b".into(), ..Default::default() })
                .unwrap();
        }
        let q = qq(sid, &tag, "type me").expect("queued");
        let conn = db.lock();
        commands::take_unsent(&conn, sid, 1, "r1", NOW).unwrap();
        commands::record_ack(&conn, sid, q.seq, &AckResult::Refused { reason: k5_agent_link::RAW_OPEN_REASON.into(), error_kind: None }, NOW).unwrap();
        let d = deliveries::get(&conn, &tag.delivery_id).unwrap();
        assert_eq!((d.state.as_deref(), d.reason.as_deref()), (Some("refused"), Some(commands::RAW_OPEN_NOT_KEPT)), "{sid}");
        assert_eq!(deliveries::postal_replay(&d), deliveries::PostalReplay::Undelivered, "{sid}: never in flight");
        (tag, q)
    };
    // The call is still waiting: it answers the plain refusal.
    let (_, q) = refused("s-raw-c2-call");
    let a = wait(q, Duration::from_secs(5));
    assert_eq!((a.state, a.reason.as_deref(), a.type_it), (DeliveryState::Refused, Some(commands::RAW_OPEN_NOT_KEPT), false));
    // No call left: the worker tells the sender.
    let (tag, q) = refused("s-raw-c2-late");
    drop(q);
    worker::handle("s-raw-c2-late", 1);
    let (_, words) = worker::tests_seam::seen(&tag.delivery_id).expect("told");
    assert_eq!(words, worker::RAW_NOT_KEPT_WORDS);
}

/// At a hand-over the old run's sent, never-acked message and its held
/// (`waiting_in_turn`) one both fail through the settle function, and their
/// senders are told apart, word for word: the sent one may have been acted
/// on; the held one never reached the agent. Neither is a refusal.
#[test]
fn a_hand_over_tells_a_sent_message_and_a_held_one_apart() {
    use k2_core::agent_hooks::owner::ProcKey;
    let g = k2_core::db::scoped_for_test();
    let db = g.handle();
    let sid = "s-handover";
    let (old, new) = (ProcKey { pid: 760, start_time: 1 }, ProcKey { pid: 761, start_time: 2 });
    let run = |id: &str| k5_agent_link::PaneRunId::new(id).unwrap();
    {
        let conn = db.lock();
        let claim = sessions::mint_claim_in(&conn, sid, NOW).unwrap();
        sessions::record_pty_in(&conn, sid, old, NOW).unwrap();
        let r = sessions::redeem(&conn, sid, Some(claim.as_str()), &"a".repeat(64), &run("r-old"), 3, NOW).unwrap();
        assert_eq!(r, sessions::Redeemed::Bound { first: true });
        sessions::note_session_event(&conn, sid, None, NOW).unwrap();
    }
    let sent = Tag::new(Origin::Compose, DeliverySource::Compose);
    let held = Tag::new(Origin::Compose, DeliverySource::Compose);
    drop(qq(sid, &sent, "[from alice] one").expect("queued"));
    drop(qq(sid, &held, "[from alice] two").expect("queued"));
    {
        let conn = db.lock();
        assert_eq!(commands::take_unsent(&conn, sid, 1, "r-old", NOW).unwrap().len(), 2);
        commands::record_ack(&conn, sid, 2, &AckResult::WaitingInTurn, NOW).unwrap();
        let claim = sessions::mint_claim_in(&conn, sid, NOW + 1).unwrap();
        sessions::record_pty_in(&conn, sid, new, NOW + 1).unwrap();
        let h = sessions::redeem_hello(&conn, sid, sessions::Role::Next, Some(claim.as_str()), &"b".repeat(64), &run("r-new"), 3, NOW + 2).unwrap();
        assert_eq!(h.redeemed, sessions::Redeemed::Bound { first: true });
        sessions::promote_next(&conn, sid, NOW + 3).unwrap().expect("a hand-over");
    }
    worker::handle(sid, 1);
    worker::handle(sid, 2);
    let (_, sent_words) = worker::tests_seam::seen(&sent.delivery_id).expect("the sent message's sender is told");
    assert_eq!(sent_words, "handed over to a new pane before the agent confirmed it; it may or may not have been acted on");
    let (_, held_words) = worker::tests_seam::seen(&held.delivery_id).expect("the held message's sender is told");
    assert_eq!(
        held_words,
        format!(
            "A new pane took over the agent's session before this message reached the agent; it was not delivered, and {} won't send it again.",
            k2_core::brand::PRODUCT_NAME
        )
    );
    let conn = db.lock();
    for (tag, kind, reason) in [
        (&sent, commands::HANDED_OVER, commands::HANDED_OVER_REASON),
        (&held, commands::PANE_REPLACED, commands::PANE_REPLACED),
    ] {
        let c = commands::state_on(&conn, sid, &tag.delivery_id).unwrap().expect("its command");
        assert_eq!(
            (c.state, c.error_kind.as_deref(), c.state_reason.as_deref(), c.sinks_told),
            (DeliveryState::Failed, Some(kind), Some(reason), true),
            "{kind}: failed, never refused, told once"
        );
    }
}

/// A whole body whose JSON is exactly the link's limit less the headroom
/// fits, one byte more doesn't; and a body that fits passes the queueing's
/// own limit with its facts (the pointer as its typed form, the workspace)
/// beside it.
#[test]
fn a_whole_body_just_under_the_limit_fits_and_queues_with_its_facts() {
    let g = k2_core::db::scoped_for_test();
    let db = g.handle();
    let fits = "a".repeat(k5_agent_link::MAX_DELIVER_BYTES - WHOLE_BODY_HEADROOM - 2);
    assert!(whole_fits(&fits), "exactly at the limit less the headroom");
    assert!(!whole_fits(&format!("{fits}a")), "one byte more");
    let pointer = "K2 heartbeat `daily` fired. Read your wake instructions at `/w/WAKEUP.md`.";
    let (body, typed) = crate::workspace_msg::pane_body(pointer, Some(&fits), false);
    assert_eq!(body.len(), fits.len());
    {
        let conn = db.lock();
        session(&conn, "s-fits", 3);
    }
    let id = Origin::Heartbeat { heartbeat: "p-1/daily".into() }.id_with("2026-11-25T10:00:00+00:00");
    let cmd = k5_agent_link::Command::Deliver { delivery_id: id, text: body, source: DeliverySource::Heartbeat };
    let facts = commands::QueueFacts { workspace: Some("/w/example".into()), typed_form: typed, ..Default::default() };
    let conn = db.lock();
    let q = commands::queue_in_for(&conn, "s-fits", &cmd, &facts, NOW);
    assert!(q.is_ok(), "within the link's limit with its facts: {:?}", q.err());
}

/// S5b (the pinned-chat path): a heartbeat's whole body rides its pointer's
/// tag. Only the pointer's own turn takes it (a turn with other text, a
/// restart's brief before it, sends its own), a wake's copy of the tag
/// keeps it, it is never in the tag's `Debug`, and the door's held first
/// prompt queues the whole body with the pointer as its typed form (what a
/// raw-refused body types).
#[test]
fn a_whole_body_rides_its_pointers_tag_to_the_held_first_prompt() {
    let g = k2_core::db::scoped_for_test();
    let db = g.handle();
    {
        let conn = db.lock();
        session(&conn, "s-wtag", 3);
    }
    let pointer = "[from heartbeat] K2 heartbeat `daily` fired. Read your wake instructions at `/w/WAKEUP.md`.";
    let body = format!("[from heartbeat] STEP 0: read this first.\n{}THE END", "do the work. ".repeat(1600));
    let id = Origin::Heartbeat { heartbeat: "p-1/daily".into() }.id_with("2026-11-25T10:00:00+00:00");
    let tag = Tag::recorded(&id, DeliverySource::Heartbeat).with_whole(pointer.to_owned(), body.clone());
    assert_eq!(tag.whole_for(pointer), Some(body.as_str()), "the pointer's own turn");
    assert_eq!(tag.whole_for(&format!("restart brief\n\n{pointer}")), None, "any other text sends itself");
    assert_eq!(tag.with_source(DeliverySource::Wake).whole_for(pointer), Some(body.as_str()), "a wake's copy keeps it");
    assert!(!format!("{tag:?}").contains("STEP 0"), "a body is never in the Debug form");
    let turn = crate::workspace_msg::Turn::new(pointer, &tag, std::time::Duration::from_secs(1));
    assert_eq!(turn.whole, Some(body.as_str()), "a cascade turn on the tag carries it");
    assert_eq!(crate::workspace_msg::Turn::new("other", &tag, std::time::Duration::from_secs(1)).whole, None);

    let held = hold_first_prompt("s-wtag", &tag, pointer, false, "/w/example").expect("held at the door");
    let conn = db.lock();
    let stored: String = conn
        .query_row("SELECT body FROM pane_commands WHERE session_id = 's-wtag' AND seq = ?1", [held.seq as i64], |r| r.get(0))
        .expect("the command");
    let v: serde_json::Value = serde_json::from_str(&stored).unwrap();
    assert_eq!(v["text"].as_str(), Some(body.as_str()), "the whole body, never the pointer");
    assert_eq!(v["k2_typed"].as_str(), Some(pointer), "the pointer is its typed form");
    drop(conn);
    // The run row's "sent whole" is read from what was queued.
    assert!(whole_was_sent(&tag.delivery_id), "queued whole");
    let plain_id = Origin::Heartbeat { heartbeat: "p-1/plain".into() }.id_with("2026-11-25T11:00:00+00:00");
    let plain = Tag::recorded(&plain_id, DeliverySource::Heartbeat);
    hold_first_prompt("s-wtag", &plain, pointer, false, "/w/example").expect("held");
    assert!(!whole_was_sent(&plain_id), "a pointer alone was not sent whole");
}

/// A first turn K2 composes for a session it opens (a new
/// sidecar's brief pointer, `k2 msg --session`'s message, a recovered
/// sidecar's restart) keeps its text, and when it fails late it lands in
/// the workspace's inbox, naming the sidecar: never only a log line.
#[test]
fn a_first_turns_late_failure_reaches_the_workspace_inbox() {
    let g = k2_core::db::scoped_for_test();
    let _db = g.handle();
    let ws = scratch_ws();
    let tag = first_turn_tag(&ws, Some("example-ws/notes"), DeliverySource::Wake);
    assert_eq!(tag.origin(), Origin::Unrecorded);
    // The session's folder is the sidecar's worktree: the item still lands
    // in the workspace.
    let f = tag.facts(&format!("{ws}/.k2/worktrees/notes"), false);
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        session(&conn, "s-m5", 3);
    }
    drop(queue("s-m5", &tag, "Read your brief at .k2/sidecars/notes/BRIEF.md", false, &f).unwrap());
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        commands::take_unsent(&conn, "s-m5", 1, "r1", NOW).unwrap();
        sessions::mark_dead(&conn, "s-m5", sessions::reason::PTY_EXITED, NOW).unwrap();
    }
    worker::handle("s-m5", 1);
    let items = k2_core::inbox::list_root(std::path::Path::new(&ws));
    let mine: Vec<_> = items.iter().filter(|it| k2_core::inbox::read_by_id(std::path::Path::new(&ws), &it.id).is_ok_and(|t| t.contains("BRIEF.md"))).collect();
    assert_eq!(mine.len(), 1, "the brief pointer's failure is in the workspace's inbox");
    assert_eq!(mine[0].for_addr.as_deref(), Some("example-ws/notes"), "naming the sidecar");
}

/// A held wake's failure kind comes from the command and its
/// session, never from the words: a sign-in refusal, a pane that never
/// started, one that ended, and anything else.
#[test]
fn a_pane_failure_kind_is_read_from_the_command_and_its_session() {
    use k2_core::heartbeats::run_detail::PaneFailure;
    let g = k2_core::db::scoped_for_test();
    let db = g.handle();
    {
        let conn = db.lock();
        session(&conn, "s-kind-start", 3);
        sessions::mark_dead(&conn, "s-kind-start", sessions::reason::SPAWN_FAILED, NOW).unwrap();
        session(&conn, "s-kind-ended", 3);
        sessions::mark_dead(&conn, "s-kind-ended", sessions::reason::PTY_EXITED, NOW).unwrap();
    }
    let c = |sid: &str, state: DeliveryState, reason: &str, kind: Option<&str>| commands::CommandState {
        session_id: sid.into(),
        seq: 1,
        kind: "deliver".into(),
        delivery_id: Some("hb_kind00001".into()),
        source: Some("heartbeat".into()),
        state,
        // The words could say anything: they are never read.
        state_reason: Some(reason.into()),
        error_kind: kind.map(str::to_owned),
        turn_id: None,
        queued_at: NOW,
        sent_at: None,
        sent_run_id: None,
        acked_at: None,
        has_body: false,
        sinks_told: false,
    };
    let exited = Some(commands::PROCESS_EXITED);
    assert_eq!(worker::pane_failure_of(&c("s-kind-ended", DeliveryState::Refused, k5_agent_link::SIGN_IN_REASON, None)), PaneFailure::SignIn);
    assert_eq!(worker::pane_failure_of(&c("s-kind-start", DeliveryState::Failed, commands::PROCESS_EXITED, exited)), PaneFailure::NotStarted);
    assert_eq!(worker::pane_failure_of(&c("s-kind-ended", DeliveryState::Failed, commands::PROCESS_EXITED, exited)), PaneFailure::Closed);
    assert_eq!(
        worker::pane_failure_of(&c("s-kind-ended", DeliveryState::Failed, "could not tell it from a sign-in; connection closed", Some(commands::PANE_REPLACED))),
        PaneFailure::Other,
        "sign-in and closed in the words are not the kind"
    );
    assert_eq!(worker::pane_failure_of(&c("s-kind-ended", DeliveryState::Refused, "signing in", None)), PaneFailure::Other, "only the pane's own sign-in reason");
}
