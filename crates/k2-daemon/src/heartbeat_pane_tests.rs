//! S4b: a heartbeat whose wake prompt an agent pane holds. The occurrence's
//! id, the silent skip, and the deliveries' worker's hook at acceptance, at
//! a failure, after a typed fallback and at a re-queue. The pane session is
//! a store row (no process): what is under test is the bookkeeping, not the
//! pane.

use k2_core::pane::commands::{self, Move, QueueFacts, Target};
use k2_core::pane::origin::Origin;
use k2_core::pane::sessions;
use k5_agent_link::{AckResult, Command, DeliverySource, DeliveryState};

use super::*;

struct Ws {
    id: String,
    path: String,
}

fn workspace(home: &crate::test_support::TempHome, tag: &str, hb: &str) -> Ws {
    let handle = format!("{tag}{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    let dir = home.path().join(&handle);
    std::fs::create_dir_all(dir.join(format!(".k2/heartbeats/{hb}"))).expect("dirs");
    let path = dir.to_string_lossy().to_string();
    let id = uuid::Uuid::new_v4().to_string();
    let rel = format!(".k2/heartbeats/{hb}/WAKEUP.md");
    std::fs::write(dir.join(&rel), "Check the queue.\n").unwrap();
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute("INSERT INTO projects (id, name, path, handle, agent_enabled) VALUES (?1, ?2, ?3, ?2, 1)", rusqlite::params![id, handle, path])
        .expect("insert project");
    AgentHeartbeat::insert(&conn, &uuid::Uuid::new_v4().to_string(), &id, hb, "hourly", "{}", &rel, true).expect("insert heartbeat");
    Ws { id, path }
}

fn row(ws: &Ws, hb: &str) -> AgentHeartbeat {
    let db = k2_core::db::shared();
    let conn = db.lock();
    AgentHeartbeat::get_by_name(&conn, &ws.id, hb).expect("read").expect("row")
}

/// A fire's lease, taken `ago` before now: the start `last_fired` takes.
fn lease(ws: &Ws, hb: &str, ago: chrono::Duration) -> String {
    let at = (chrono::Utc::now() - ago).to_rfc3339();
    let db = k2_core::db::shared();
    db.lock()
        .execute("UPDATE workspace_heartbeats SET in_flight_started_at = ?1 WHERE project_id = ?2 AND name = ?3", rusqlite::params![at, ws.id, hb])
        .expect("lease");
    at
}

/// A fire's real claim: its lease and its occurrence's marker, with what
/// the fire keeps there for the stamp's winner.
fn claim(ws: &Ws, hb: &str, catchup_of: Option<&str>, digest_ids: Option<&str>) -> String {
    let db = k2_core::db::shared();
    let conn = db.lock();
    assert!(AgentHeartbeat::try_acquire_heartbeat(&conn, &ws.id, hb).unwrap(), "the claim");
    let lease = AgentHeartbeat::get_by_name(&conn, &ws.id, hb).unwrap().unwrap().in_flight_started_at.expect("a lease");
    assert_eq!(AgentHeartbeat::note_occurrence_facts(&conn, &ws.id, hb, &lease, catchup_of, digest_ids).unwrap(), 1, "the marker is there");
    lease
}

fn markers(ws: &Ws) -> i64 {
    k2_core::db::shared().lock().query_row("SELECT COUNT(*) FROM pane_held_fires WHERE project_id = ?1", [&ws.id], |r| r.get(0)).unwrap()
}

fn notices(ws: &Ws, tag: &str) -> Vec<i64> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    (0..2)
        .map(|i| {
            conn.execute(
                "INSERT INTO agent_mail_notices (project_id, source, inbox_id, inbox_address, message_token, rfc_message_id, from_addr, received_at, class, state, created_at)
                 VALUES (?1, 'hosted', 'in-1', 'a@example.test', 'tok', ?2, 'b@example.test', '2026-11-25T10:00:00Z', 'digest', 'pending', 1)",
                rusqlite::params![ws.id, format!("<m{i}-{tag}@example.test>")],
            )
            .unwrap();
            conn.last_insert_rowid()
        })
        .collect()
}

fn notice_states(ids: &[i64]) -> Vec<String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    ids.iter().map(|id| conn.query_row("SELECT state FROM agent_mail_notices WHERE id = ?1", [id], |r| r.get(0)).unwrap()).collect()
}

/// A live pane session in the store, its agent ready.
fn pane_session(sid: &str) {
    let now = k2_core::pane::now_ms();
    let db = k2_core::db::shared();
    let conn = db.lock();
    sessions::mint_claim_in(&conn, sid, now).unwrap();
    conn.execute(
        "UPDATE pane_sessions SET state = 'live', contract_version = 3, agent_ready_at = ?2 WHERE session_id = ?1",
        rusqlite::params![sid, now],
    )
    .unwrap();
    sessions::pty_cache::sync(&conn, sid);
}

/// The fire's wake prompt, held by the pane as the occurrence's command.
fn held_command(sid: &str, tag: &crate::pane_deliveries::Tag) -> u64 {
    let cmd = Command::Deliver { delivery_id: tag.delivery_id.clone(), text: "Check the queue.".into(), source: DeliverySource::Heartbeat };
    let db = k2_core::db::shared();
    let conn = db.lock();
    commands::queue_in_for(&conn, sid, &cmd, &QueueFacts::default(), k2_core::pane::now_ms()).expect("queued").seq
}

fn settle(sid: &str, seq: u64, mv: &Move<'_>) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    commands::settle(&conn, Target::Seq { session_id: sid, seq }, mv, k2_core::pane::now_ms()).expect("settle");
}

fn decisions(ws: &Ws) -> Vec<String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let mut stmt = conn.prepare("SELECT decision FROM heartbeat_fires WHERE project_id = ?1 ORDER BY id").unwrap();
    stmt.query_map([&ws.id], |r| r.get::<_, String>(0)).unwrap().map(|r| r.unwrap()).collect()
}

fn command_count(sid: &str) -> i64 {
    k2_core::db::shared().lock().query_row("SELECT COUNT(*) FROM pane_commands WHERE session_id = ?1", [sid], |r| r.get(0)).unwrap()
}

/// The tag is the heartbeat and its lease's start. The same lease, the same
/// id (a second press while held); a new lease, a new one; the failure
/// count and `last_fired` don't enter it.
#[test]
fn a_fires_tag_is_its_lease() {
    let _db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let ws = workspace(&home, "hbt", "daily");
    lease(&ws, "daily", chrono::Duration::minutes(1));
    let hb = row(&ws, "daily");
    let a = heartbeat_tag(&ws.id, &hb);
    assert_eq!(a, heartbeat_tag(&ws.id, &hb), "a second press while the same lease is held");
    assert_eq!(a.source, DeliverySource::Heartbeat);
    assert_eq!(Origin::of(&a.delivery_id), Origin::Heartbeat { heartbeat: format!("{}/daily", ws.id) });
    let same_lease = AgentHeartbeat { consecutive_failures: 0, last_fired: Some("2026-01-01T00:00:00+00:00".into()), ..hb.clone() };
    assert_eq!(heartbeat_tag(&ws.id, &same_lease).delivery_id, a.delivery_id, "only the lease names the occurrence");
    let next = AgentHeartbeat { in_flight_started_at: Some("2026-11-25T12:00:00.5+00:00".into()), ..hb.clone() };
    assert_ne!(heartbeat_tag(&ws.id, &next).delivery_id, a.delivery_id, "a new attempt takes a new lease");
}

/// A fire that finds its occurrence held is a silent skip: no command, no
/// run row; under `forbid` and `allow` alike.
#[test]
fn a_fire_whose_occurrence_a_pane_holds_is_a_silent_skip() {
    let _db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let ws = workspace(&home, "hbs", "daily");
    let sid = format!("s-hbs-{}", &ws.id[..8]);
    pane_session(&sid);
    lease(&ws, "daily", chrono::Duration::minutes(1));
    held_command(&sid, &heartbeat_tag(&ws.id, &row(&ws, "daily")));
    for policy in ["forbid", "allow"] {
        k2_core::db::shared()
            .lock()
            .execute("UPDATE workspace_heartbeats SET concurrency_policy = ?1 WHERE project_id = ?2", rusqlite::params![policy, ws.id])
            .unwrap();
        let v = smart_launch(&ws.path, "daily");
        assert_eq!(v["decision"], "skipped_held", "{policy}: {v}");
        assert!(decisions(&ws).is_empty(), "{policy}: no run row");
        assert_eq!(command_count(&sid), 1, "{policy}: no new command");
    }
}

/// The worker's hook at acceptance. Fired, with `last_fired` the lease's
/// start, the lease released, one `fired` row; the next fire is a new
/// occurrence.
#[test]
fn an_accepted_held_fire_is_fired_with_its_lease_start() {
    let _db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let ws = workspace(&home, "hba", "daily");
    let sid = format!("s-hba-{}", &ws.id[..8]);
    pane_session(&sid);
    let start = lease(&ws, "daily", chrono::Duration::minutes(3));
    let tag = heartbeat_tag(&ws.id, &row(&ws, "daily"));
    let seq = held_command(&sid, &tag);
    settle(&sid, seq, &Move::to(DeliveryState::Accepted));
    crate::pane_deliveries::worker::handle(&sid, seq);
    let hb = row(&ws, "daily");
    assert_eq!(hb.last_fired.as_deref(), Some(start.as_str()), "the lease's start, not now");
    assert!(hb.in_flight_started_at.is_none(), "the lease is released");
    assert_eq!(decisions(&ws), ["fired"]);
    assert_ne!(heartbeat_tag(&ws.id, &hb).delivery_id, tag.delivery_id, "the next fire is the next occurrence");
    // An acceptance told again (a repeat) fires nothing twice.
    crate::pane_deliveries::worker::handle(&sid, seq);
    assert_eq!(decisions(&ws), ["fired"]);
}

/// A held fire that fails before the agent took it is a counted failure:
/// the lease released, the count up, so its id changes and a fire on the
/// same live session is a new command, not a repeat.
#[test]
fn a_failed_held_fire_counts_and_retries_as_a_new_command() {
    let _db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let ws = workspace(&home, "hbf", "daily");
    let sid = format!("s-hbf-{}", &ws.id[..8]);
    pane_session(&sid);
    lease(&ws, "daily", chrono::Duration::minutes(1));
    let tag = heartbeat_tag(&ws.id, &row(&ws, "daily"));
    let seq = held_command(&sid, &tag);
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        commands::take_unsent(&conn, &sid, 1, "r1", k2_core::pane::now_ms()).unwrap();
        commands::record_ack(&conn, &sid, seq, &AckResult::Refused { reason: "the agent is not signed in".into(), error_kind: None }, k2_core::pane::now_ms()).unwrap();
    }
    crate::pane_deliveries::worker::handle(&sid, seq);
    let hb = row(&ws, "daily");
    assert_eq!(hb.consecutive_failures, 1, "counted");
    assert!(hb.in_flight_started_at.is_none(), "the lease is released");
    assert!(hb.last_fired.is_none(), "not fired");
    assert_eq!(decisions(&ws), ["error"]);
    lease(&ws, "daily", chrono::Duration::seconds(0));
    let next = heartbeat_tag(&ws.id, &row(&ws, "daily"));
    assert_ne!(next.delivery_id, tag.delivery_id, "the next fire's own lease");
    let facts = QueueFacts::default();
    let q = match crate::pane_deliveries::queue(&sid, &next, "Check the queue.", false, &facts) {
        Ok(q) => q,
        Err(a) => panic!("the next fire's command was not queued: {a:?}"),
    };
    let a = crate::pane_deliveries::wait(q, std::time::Duration::ZERO);
    assert_eq!(a.seq, Some(seq + 1), "a new command on the same live session, not the failed one again");
}

/// The typed fallback (the raw CLI opened and refused it): typed is fired,
/// not typed is a counted failure; a re-queue (the raw CLI closed first)
/// keeps the occurrence held, its lease kept.
#[test]
fn a_typed_fallback_fires_and_a_requeue_stays_held() {
    let _db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    for (typed, tag_s) in [(true, "hbty"), (false, "hbtn")] {
        let ws = workspace(&home, tag_s, "daily");
        let sid = format!("s-{tag_s}-{}", &ws.id[..8]);
        pane_session(&sid);
        let start = lease(&ws, "daily", chrono::Duration::minutes(2));
        let tag = heartbeat_tag(&ws.id, &row(&ws, "daily"));
        let seq = held_command(&sid, &tag);
        let (c, k) = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            commands::take_unsent(&conn, &sid, 1, "r1", k2_core::pane::now_ms()).unwrap();
            commands::record_ack(&conn, &sid, seq, &AckResult::Refused { reason: k5_agent_link::RAW_OPEN_REASON.into(), error_kind: None }, k2_core::pane::now_ms()).unwrap();
            (commands::get(&conn, &sid, seq).unwrap().unwrap(), commands::kept_text(&conn, &sid, seq).unwrap().expect("kept for typing"))
        };
        assert!(row(&ws, "daily").in_flight_started_at.is_some(), "held while kept for typing");
        crate::pane_deliveries::worker::after_typing(&c, &k, typed);
        let hb = row(&ws, "daily");
        if typed {
            assert_eq!(hb.last_fired.as_deref(), Some(start.as_str()), "typed: fired, at the lease's start");
            assert_eq!(decisions(&ws), ["fired"]);
        } else {
            assert_eq!((hb.consecutive_failures, hb.last_fired.as_deref()), (1, None), "not typed: a counted failure");
            assert_eq!(decisions(&ws), ["error"]);
        }
        assert!(hb.in_flight_started_at.is_none());
    }
    // The re-queue: the raw CLI closed before it was typed.
    let ws = workspace(&home, "hbrq", "daily");
    let sid = format!("s-hbrq-{}", &ws.id[..8]);
    pane_session(&sid);
    let start = lease(&ws, "daily", chrono::Duration::minutes(2));
    let tag = heartbeat_tag(&ws.id, &row(&ws, "daily"));
    let seq = held_command(&sid, &tag);
    let (c, k) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        commands::take_unsent(&conn, &sid, 1, "r1", k2_core::pane::now_ms()).unwrap();
        commands::record_ack(&conn, &sid, seq, &AckResult::Refused { reason: k5_agent_link::RAW_OPEN_REASON.into(), error_kind: None }, k2_core::pane::now_ms()).unwrap();
        (commands::get(&conn, &sid, seq).unwrap().unwrap(), commands::kept_text(&conn, &sid, seq).unwrap().expect("kept"))
    };
    crate::pane_deliveries::worker::requeue_for_tests(&c, &k);
    let hb = row(&ws, "daily");
    assert_eq!(hb.in_flight_started_at.as_deref(), Some(start.as_str()), "still held: the lease is kept");
    assert!(decisions(&ws).is_empty(), "nothing recorded yet");
    assert!(k2_core::db::schema::AgentHeartbeat::occurrence_held(&k2_core::db::shared().lock(), &ws.id, "daily", Some(&start)), "its new command holds the occurrence");
}

/// The fast path: the agent pane takes a pinned-chat fire's
/// whole body before the fire's wait returns, so the deliveries' worker
/// stamps the occurrence and writes its run row. That row says the body
/// went whole, as the fire path's would; a fire queued as the pointer
/// says nothing of the kind, nor does the typed fallback (it types the
/// pointer), even for a command queued whole.
#[test]
fn the_workers_run_row_says_when_the_whole_body_went() {
    let _db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let reasons = |ws: &Ws| -> Vec<String> {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let mut st = conn.prepare("SELECT COALESCE(reason, '') FROM heartbeat_fires WHERE project_id = ?1 AND decision = 'fired'").unwrap();
        st.query_map([&ws.id], |r| r.get::<_, String>(0)).unwrap().map(|r| r.unwrap()).collect()
    };
    for (whole, tag_s) in [(true, "hbwy"), (false, "hbwn")] {
        let ws = workspace(&home, tag_s, "daily");
        let sid = format!("s-{tag_s}-{}", &ws.id[..8]);
        pane_session(&sid);
        lease(&ws, "daily", chrono::Duration::minutes(1));
        let tag = heartbeat_tag(&ws.id, &row(&ws, "daily"));
        if whole {
            crate::pane_deliveries::note_whole_sent(&tag.delivery_id);
        }
        let seq = held_command(&sid, &tag);
        accept(&sid, seq);
        let r = reasons(&ws);
        assert_eq!(r.len(), 1, "{tag_s}: one fired row: {r:?}");
        assert_eq!(r[0].contains("sent whole to the agent pane"), whole, "{tag_s}: {r:?}");
    }
    // The typed fallback types the pointer: never "whole".
    let ws = workspace(&home, "hbwt", "daily");
    let sid = format!("s-hbwt-{}", &ws.id[..8]);
    pane_session(&sid);
    lease(&ws, "daily", chrono::Duration::minutes(1));
    let tag = heartbeat_tag(&ws.id, &row(&ws, "daily"));
    crate::pane_deliveries::note_whole_sent(&tag.delivery_id);
    let seq = held_command(&sid, &tag);
    let (c, k) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        commands::take_unsent(&conn, &sid, 1, "r1", k2_core::pane::now_ms()).unwrap();
        commands::record_ack(&conn, &sid, seq, &AckResult::Refused { reason: k5_agent_link::RAW_OPEN_REASON.into(), error_kind: None }, k2_core::pane::now_ms()).unwrap();
        (commands::get(&conn, &sid, seq).unwrap().unwrap(), commands::kept_text(&conn, &sid, seq).unwrap().expect("kept for typing"))
    };
    crate::pane_deliveries::worker::after_typing(&c, &k, true);
    let r = reasons(&ws);
    assert!(r.len() == 1 && !r[0].contains("whole"), "typed: the pointer, never whole: {r:?}");
}

/// What is typed or taken: a pane gets a heartbeat's whole 20 KB body, with
/// its pointer as the typed form a raw refusal keeps; a body past the
/// link's limit (less the headroom) goes as the pointer.
#[test]
fn a_whole_body_goes_to_the_pane_and_its_pointer_is_the_typed_form() {
    let pointer = "K2 heartbeat `daily` fired. Read your wake instructions at `/w/WAKEUP.md`.";
    let whole = format!("STEP 0: the head.\n{}", "x".repeat(20 * 1024));
    let (body, typed) = crate::workspace_msg::pane_body(pointer, Some(&whole), false);
    assert_eq!(body, whole, "the whole body, head and all");
    assert_eq!(typed.as_deref(), Some(pointer), "the raw CLI would get the pointer");
    let huge = "y".repeat(k5_agent_link::MAX_DELIVER_BYTES - crate::pane_deliveries::WHOLE_BODY_HEADROOM + 1);
    assert!(!crate::pane_deliveries::whole_fits(&huge));
    let (body, typed) = crate::workspace_msg::pane_body(pointer, Some(&huge), false);
    assert_eq!((body.as_str(), typed), (pointer, None), "over the limit: the pointer");
    let (body, typed) = crate::workspace_msg::pane_body("inline", None, false);
    assert_eq!((body.as_str(), typed), ("inline", None));
}

/// The agent pane takes command `seq`: accepted, then the worker's turn.
fn accept(sid: &str, seq: u64) {
    settle(sid, seq, &Move::to(DeliveryState::Accepted));
    crate::pane_deliveries::worker::handle(sid, seq);
}

/// A held fire with one counted failure, then `k2 heartbeat enable` (which
/// resets the count), then the tick sweep: the lease is kept, a fire
/// meanwhile is skipped (no second wake), and the acceptance stamps it
/// fired.
#[test]
fn enabling_a_heartbeat_while_a_pane_holds_it_keeps_the_occurrence() {
    let _db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let ws = workspace(&home, "hbe", "daily");
    let sid = format!("s-hbe-{}", &ws.id[..8]);
    pane_session(&sid);
    k2_core::db::shared().lock().execute("UPDATE workspace_heartbeats SET consecutive_failures = 1 WHERE project_id = ?1", [&ws.id]).unwrap();
    let start = lease(&ws, "daily", chrono::Duration::minutes(10));
    let seq = held_command(&sid, &heartbeat_tag(&ws.id, &row(&ws, "daily")));
    AgentHeartbeat::set_enabled(&k2_core::db::shared().lock(), &ws.id, "daily", true).expect("enable");
    assert_eq!(row(&ws, "daily").consecutive_failures, 0, "enabling reset the count");
    AgentHeartbeat::sweep_stale_leases(&k2_core::db::shared().lock(), 300).expect("the tick sweep");
    assert_eq!(row(&ws, "daily").in_flight_started_at.as_deref(), Some(start.as_str()), "the lease is kept");
    let v = smart_launch(&ws.path, "daily");
    assert_eq!(v["decision"], "skipped_held", "no second wake: {v}");
    assert_eq!(command_count(&sid), 1);
    accept(&sid, seq);
    let hb = row(&ws, "daily");
    assert_eq!(hb.last_fired.as_deref(), Some(start.as_str()), "fired at acceptance, at the lease's start");
    assert_eq!(decisions(&ws), ["fired"]);
}

/// A held fire failed with a usage-limit reason pauses the heartbeat (not
/// counted, the lease released). The first fire after the pause, on the
/// same live session, is a new command that delivers.
#[test]
fn after_a_usage_pause_the_next_fire_on_the_same_session_is_a_new_command() {
    let _db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let ws = workspace(&home, "hbu", "daily");
    let sid = format!("s-hbu-{}", &ws.id[..8]);
    pane_session(&sid);
    lease(&ws, "daily", chrono::Duration::minutes(1));
    let first = heartbeat_tag(&ws.id, &row(&ws, "daily"));
    let seq = held_command(&sid, &first);
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        commands::take_unsent(&conn, &sid, 1, "r1", k2_core::pane::now_ms()).unwrap();
        commands::record_ack(&conn, &sid, seq, &AckResult::Refused { reason: "usage_limit: the weekly limit is reached".into(), error_kind: None }, k2_core::pane::now_ms()).unwrap();
    }
    crate::pane_deliveries::worker::handle(&sid, seq);
    let hb = row(&ws, "daily");
    assert_eq!(hb.consecutive_failures, 0, "a usage pause is not counted");
    assert!(hb.in_flight_started_at.is_none(), "the lease is released");
    // The pause ends; the next fire takes its own lease.
    lease(&ws, "daily", chrono::Duration::seconds(0));
    let next = heartbeat_tag(&ws.id, &row(&ws, "daily"));
    assert_ne!(next.delivery_id, first.delivery_id);
    let q = match crate::pane_deliveries::queue(&sid, &next, "Check the queue.", false, &QueueFacts::default()) {
        Ok(q) => q,
        Err(a) => panic!("not queued: {a:?}"),
    };
    let a = crate::pane_deliveries::wait(q, std::time::Duration::ZERO);
    let new_seq = a.seq.expect("a command");
    assert_ne!(new_seq, seq, "a new command, not the failed one answered again");
    accept(&sid, new_seq);
    assert!(row(&ws, "daily").last_fired.is_some(), "it delivers and is fired");
}

/// The worker's hook and the fire path's stamp are each a compare-and-set
/// on the occurrence. Accepted then turn_started, each handed to the
/// worker, then the fire path's own stamp: one `fired` row, `last_fired`
/// the lease's start. And the other order: the fire path first, then the
/// worker: still one row.
#[test]
fn the_worker_and_the_fire_path_stamp_an_occurrence_once() {
    let _db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let ws = workspace(&home, "hbm", "daily");
    let sid = format!("s-hbm-{}", &ws.id[..8]);
    pane_session(&sid);
    let start = lease(&ws, "daily", chrono::Duration::minutes(2));
    let leased = row(&ws, "daily");
    let tag = heartbeat_tag(&ws.id, &leased);
    let seq = held_command(&sid, &tag);
    accept(&sid, seq);
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        commands::record_turn_started(&conn, &sid, &tag.delivery_id, "t-1", k2_core::pane::now_ms()).unwrap();
    }
    crate::pane_deliveries::worker::handle(&sid, seq);
    assert_eq!(fire_path_stamp(&ws.id, "agent", &leased, "smart_launch: delivered", None), FIRED_BY_PANE, "the fire path finds it already stamped");
    assert_eq!(decisions(&ws), ["fired"], "one fired row");
    assert_eq!(row(&ws, "daily").last_fired.as_deref(), Some(start.as_str()));
    // The other order.
    let ws2 = workspace(&home, "hbn", "daily");
    let sid2 = format!("s-hbn-{}", &ws2.id[..8]);
    pane_session(&sid2);
    lease(&ws2, "daily", chrono::Duration::minutes(2));
    let leased2 = row(&ws2, "daily");
    let seq2 = held_command(&sid2, &heartbeat_tag(&ws2.id, &leased2));
    assert_eq!(fire_path_stamp(&ws2.id, "agent", &leased2, "smart_launch: delivered", None), "fired", "the fire path stamps first");
    accept(&sid2, seq2);
    assert_eq!(decisions(&ws2), ["fired"], "the worker adds nothing");
}

/// A held mail digest's notice ids are on its occurrence's
/// marker. A failure leaves the notices pending (the next fire carries
/// them) and the marker goes with the lease; an acceptance marks them
/// digested and takes the marker.
#[test]
fn a_held_digest_marks_its_notices_only_at_acceptance() {
    let _db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    for (accepted, tag_s) in [(false, "hbdf"), (true, "hbda")] {
        let ws = workspace(&home, tag_s, "daily");
        let sid = format!("s-{tag_s}-{}", &ws.id[..8]);
        pane_session(&sid);
        k2_core::db::shared().lock().execute("UPDATE workspace_heartbeats SET kind = 'mail_digest' WHERE project_id = ?1", [&ws.id]).unwrap();
        let ids = notices(&ws, tag_s);
        claim(&ws, "daily", None, Some(&serde_json::to_string(&ids).unwrap()));
        let hb = row(&ws, "daily");
        let seq = held_command(&sid, &heartbeat_tag(&ws.id, &hb));
        let v = record_held(&ws.id, "agent", &hb, "starting", "digest");
        assert_eq!(v["decision"], "held", "{v}");
        assert!(!is_fired(&v), "held is not a fire: {v}");
        if accepted {
            accept(&sid, seq);
        } else {
            {
                let db = k2_core::db::shared();
                let conn = db.lock();
                commands::take_unsent(&conn, &sid, 1, "r1", k2_core::pane::now_ms()).unwrap();
                sessions::mark_dead(&conn, &sid, sessions::reason::PTY_EXITED, k2_core::pane::now_ms()).unwrap();
            }
            crate::pane_deliveries::worker::handle(&sid, seq);
        }
        let want = if accepted { "digested" } else { "pending" };
        let states = notice_states(&ids);
        assert!(states.iter().all(|s| s == want), "{tag_s}: {states:?}");
        assert_eq!(markers(&ws), 0, "{tag_s}: the occurrence's marker is gone once it settles");
    }
}

/// The agent takes the wake before the fire path reaches
/// `record_held`. The worker stamps and marks the notices; `record_held`
/// then finds the lease gone: no `held` row after the `fired` one, no
/// orphan marker, and an answer `is_fired` rejects (nothing marked twice).
#[test]
fn an_acceptance_before_record_held_leaves_no_held_row_and_no_orphan() {
    let _db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let ws = workspace(&home, "hbn3", "daily");
    let sid = format!("s-hbn3-{}", &ws.id[..8]);
    pane_session(&sid);
    k2_core::db::shared().lock().execute("UPDATE workspace_heartbeats SET kind = 'mail_digest' WHERE project_id = ?1", [&ws.id]).unwrap();
    let ids = notices(&ws, "hbn3");
    claim(&ws, "daily", None, Some(&serde_json::to_string(&ids).unwrap()));
    let hb = row(&ws, "daily");
    let seq = held_command(&sid, &heartbeat_tag(&ws.id, &hb));
    accept(&sid, seq);
    let v = record_held(&ws.id, "agent", &hb, "starting", "digest");
    assert_eq!(v["decision"], FIRED_BY_PANE, "{v}");
    assert!(!is_fired(&v));
    assert_eq!(decisions(&ws), ["fired"], "no held row after the fired one");
    assert_eq!(markers(&ws), 0, "no orphan marker");
    assert!(notice_states(&ids).iter().all(|s| s == "digested"), "marked once, by the worker");
}

/// An accepted command the worker has not told yet holds its
/// occurrence. The boot sweep (which runs before the worker's boot pass),
/// the tick sweep and the watchdog all keep the lease; the worker then
/// stamps it once, at the lease's start.
#[test]
fn an_accepted_but_untold_occurrence_survives_the_sweeps_and_is_stamped_once() {
    let _db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let ws = workspace(&home, "hbn1", "daily");
    let sid = format!("s-hbn1-{}", &ws.id[..8]);
    pane_session(&sid);
    let start = lease(&ws, "daily", chrono::Duration::minutes(10));
    let seq = held_command(&sid, &heartbeat_tag(&ws.id, &row(&ws, "daily")));
    settle(&sid, seq, &Move::to(DeliveryState::Accepted));
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        assert_eq!(AgentHeartbeat::sweep_stale_leases(&conn, 300).unwrap(), 0, "the boot and tick sweep keep it");
        assert_eq!(AgentHeartbeat::release_lease_if_stale(&conn, &ws.id, "daily", 120).unwrap(), 0, "the watchdog keeps it");
    }
    assert_eq!(smart_launch(&ws.path, "daily")["decision"], "skipped_held", "a fire meanwhile is a silent skip");
    crate::pane_deliveries::worker::handle(&sid, seq);
    let hb = row(&ws, "daily");
    assert_eq!(hb.last_fired.as_deref(), Some(start.as_str()), "stamped at the lease's start");
    assert_eq!(decisions(&ws), ["fired"], "once");
}

/// The worker wins the stamp on a person-set reminder that was
/// a catch-up. It writes `fired_catchup` (the slot from the occurrence's
/// marker) and tells the person once; the fire path then answers
/// `fired_by_pane`, which `is_fired` rejects, so it tells nobody again.
#[test]
fn when_the_worker_wins_the_stamp_the_note_and_the_catch_up_follow_it() {
    let _db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let ws = workspace(&home, "hbn2", "daily");
    let conversation = thread(&ws);
    let sid = format!("s-hbn2-{}", &ws.id[..8]);
    pane_session(&sid);
    k2_core::db::shared()
        .lock()
        .execute("UPDATE workspace_heartbeats SET kind = 'reminder', body = 'call the vendor', created_by = 'owner' WHERE project_id = ?1", [&ws.id])
        .unwrap();
    claim(&ws, "daily", Some("2026-11-25T09:00:00+00:00"), None);
    let hb = row(&ws, "daily");
    let seq = held_command(&sid, &heartbeat_tag(&ws.id, &hb));
    accept(&sid, seq);
    let decision = fire_path_stamp(&ws.id, "agent", &hb, "smart_launch: delivered", Some("2026-11-25T09:00:00+00:00"));
    assert_eq!(decision, FIRED_BY_PANE);
    assert!(!is_fired(&serde_json::json!({ "success": true, "decision": decision })), "the caller tells nobody");
    assert_eq!(decisions(&ws), ["fired_catchup"], "the worker's row keeps the catch-up");
    assert_eq!(notes(&conversation).len(), 1, "told once: {:?}", notes(&conversation));
}

/// Pins the overlap rule: under `forbid` (the default), a second
/// fire while one is in flight (claimed, nothing queued yet) or held is
/// refused, and queues nothing. Under `allow` and `replace`, two pane
/// fires that both start before either queues can share one lease: a
/// known limit (S5b), left as it is until someone needs `allow` on a pane
/// (see `heartbeat_launch::heartbeat_tag`).
#[test]
fn under_forbid_a_second_fire_while_one_is_in_flight_or_held_is_refused() {
    let _db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let ws = workspace(&home, "hbl2", "daily");
    let sid = format!("s-hbl2-{}", &ws.id[..8]);
    pane_session(&sid);
    claim(&ws, "daily", None, None);
    let v = smart_launch(&ws.path, "daily");
    assert_eq!(v["decision"], "skipped_locked", "in flight, nothing queued: {v}");
    assert_eq!(command_count(&sid), 0);
    held_command(&sid, &heartbeat_tag(&ws.id, &row(&ws, "daily")));
    let v = smart_launch(&ws.path, "daily");
    assert_eq!(v["decision"], "skipped_held", "held: {v}");
    assert_eq!(command_count(&sid), 1);
}

/// The Thread of `ws`, where the daemon's own receiver puts a reminder's
/// notes: a pinned conversation, so the notes have a place. The receiver is
/// set once for the whole process, so no test here sets one of its own.
fn thread(ws: &Ws) -> String {
    crate::heartbeat_wait::install_listener();
    let conversation = uuid::Uuid::new_v4().to_string();
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::db::schema::WorkspaceSession::upsert(&conn, &format!("ws-{conversation}"), &ws.id, None, Some(&conversation), "claude", "system", "running")
        .expect("pinned");
    conversation
}

/// The reminder notes on the Thread `conversation`, oldest first: code, text.
fn notes(conversation: &str) -> Vec<(String, String)> {
    k2_core::overlay::store::read_thread(conversation, 0)
        .expect("the Thread")
        .into_iter()
        .filter_map(|i| i.doc.system_notice.map(|n| (n.code, i.doc.body.unwrap_or_default())))
        .filter(|(code, _)| code.starts_with("reminder."))
        .collect()
}

/// A person-set reminder that a pane holds is not told "fired"
/// until the agent takes it; then it is, once.
#[test]
fn a_held_reminder_tells_its_person_only_at_acceptance() {
    let _db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let ws = workspace(&home, "hbr", "daily");
    let conversation = thread(&ws);
    let sid = format!("s-hbr-{}", &ws.id[..8]);
    pane_session(&sid);
    k2_core::db::shared()
        .lock()
        .execute("UPDATE workspace_heartbeats SET kind = 'reminder', body = 'call the vendor', created_by = 'owner' WHERE project_id = ?1", [&ws.id])
        .unwrap();
    lease(&ws, "daily", chrono::Duration::minutes(1));
    let hb = row(&ws, "daily");
    let seq = held_command(&sid, &heartbeat_tag(&ws.id, &hb));
    let v = record_held(&ws.id, "agent", &hb, "starting", "reminder");
    assert!(!is_fired(&v), "held: no fired note from the fire path");
    assert!(notes(&conversation).is_empty(), "nothing told while held");
    accept(&sid, seq);
    let notes = notes(&conversation);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert_eq!(notes[0].0, k2_core::heartbeats::reminders::NOTE_FIRED);
    assert!(notes[0].1.starts_with("Reminder fired: call the vendor"), "{notes:?}");
}

/// A hold longer than the interval, then acceptance, gives one wake: the
/// catch-up is coalesced (a `coalesced` row), and the next fire is one
/// interval after acceptance. Control: a short hold keeps the schedule on
/// the lease's start.
#[test]
fn a_hold_longer_than_the_interval_coalesces_the_catch_up() {
    let _db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    for (long, tag_s) in [(true, "hbl"), (false, "hbs")] {
        let ws = workspace(&home, tag_s, "daily");
        let sid = format!("s-{tag_s}-{}", &ws.id[..8]);
        pane_session(&sid);
        k2_core::db::shared()
            .lock()
            .execute("UPDATE workspace_heartbeats SET spec_json = '{\"every_seconds\":3600}' WHERE project_id = ?1", [&ws.id])
            .unwrap();
        let held_for = if long { chrono::Duration::hours(2) } else { chrono::Duration::minutes(10) };
        let start = lease(&ws, "daily", held_for);
        let seq = held_command(&sid, &heartbeat_tag(&ws.id, &row(&ws, "daily")));
        let before = chrono::Local::now();
        accept(&sid, seq);
        let hb = row(&ws, "daily");
        assert_eq!(hb.last_fired.as_deref(), Some(start.as_str()), "{tag_s}: last_fired stays the lease's start");
        let next = k2_core::heartbeats::cron::first_slot_after_reference(&hb).expect("a next slot");
        let lease_at = chrono::DateTime::parse_from_rfc3339(&start).unwrap().with_timezone(&chrono::Local);
        if long {
            assert_eq!(decisions(&ws), ["fired", "coalesced"], "{tag_s}");
            assert!(next >= before + chrono::Duration::minutes(59), "{tag_s}: one interval after acceptance: {next}");
            let reason: String = k2_core::db::shared()
                .lock()
                .query_row("SELECT reason FROM heartbeat_fires WHERE project_id = ?1 AND decision = 'coalesced'", [&ws.id], |r| r.get(0))
                .unwrap();
            assert!(reason.starts_with(COALESCED_REASON), "{reason}");
            // S5a: the times the run log's words read.
            let held = format!("(held since {start}; its ");
            assert!(reason.contains(&held), "{reason}");
            assert!(reason.contains(" time passed; restarts from "), "{reason}");
            assert!(!reason.contains("its unknown time"), "the skipped slot is named: {reason}");
            let d = k2_core::heartbeats::run_detail::parse("coalesced", Some(&reason)).expect("its values");
            assert_eq!(d.held_since.as_deref(), Some(start.as_str()), "{reason}");
            assert!(d.slot.is_some() && d.restarts_at.is_some(), "{reason}");
        } else {
            assert_eq!(decisions(&ws), ["fired"], "{tag_s}: nothing coalesced");
            assert!(next <= lease_at + chrono::Duration::minutes(61), "{tag_s}: anchored to the lease's start: {next}");
        }
    }
}

/// A worker job that panics doesn't end the worker. Its command
/// is failed and told, its heartbeat occurrence released with an `error`
/// row (nothing counted), and the next job, through the same worker
/// thread, is still processed.
#[test]
fn a_panicking_worker_job_releases_its_occurrence_and_the_worker_goes_on() {
    // The process-wide test DB, not a scoped one: the worker runs on its
    // own thread, which never sees this thread's scoped DB (nextest gives
    // the test its own process, so the shared DB is its own).
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    crate::pane_deliveries::worker::start();
    let ws1 = workspace(&home, "hbp1", "daily");
    let sid1 = format!("s-hbp1-{}", &ws1.id[..8]);
    pane_session(&sid1);
    lease(&ws1, "daily", chrono::Duration::minutes(1));
    let tag1 = heartbeat_tag(&ws1.id, &row(&ws1, "daily"));
    let seq1 = held_command(&sid1, &tag1);
    let ws2 = workspace(&home, "hbp2", "daily");
    let sid2 = format!("s-hbp2-{}", &ws2.id[..8]);
    pane_session(&sid2);
    let start2 = lease(&ws2, "daily", chrono::Duration::minutes(1));
    let seq2 = held_command(&sid2, &heartbeat_tag(&ws2.id, &row(&ws2, "daily")));
    crate::pane_deliveries::worker::tests_seam::panic_on(&tag1.delivery_id);
    settle(&sid1, seq1, &Move::to(DeliveryState::Accepted));
    settle(&sid2, seq2, &Move::to(DeliveryState::Accepted));
    crate::pane_deliveries::worker::settled(&sid1, seq1);
    crate::pane_deliveries::worker::settled(&sid2, seq2);
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while row(&ws2, "daily").last_fired.is_none() {
        assert!(std::time::Instant::now() < until, "the worker stopped: the next job was never processed");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(row(&ws2, "daily").last_fired.as_deref(), Some(start2.as_str()), "the next job: fired");
    let hb1 = row(&ws1, "daily");
    assert!(hb1.in_flight_started_at.is_none(), "the panicked job's lease is released");
    assert_eq!((hb1.consecutive_failures, hb1.last_fired.as_deref()), (0, None), "nothing counted, not fired");
    assert_eq!(decisions(&ws1), ["error"]);
    let c1 = commands::get(&k2_core::db::shared().lock(), &sid1, seq1).unwrap().unwrap();
    assert!(c1.sinks_told, "told, so it holds nothing");
}

/// A launch that panics after its wake was queued leaves the
/// lease an agent pane holds alone (nothing counted); the delivery settles
/// it. With nothing held, the panic still releases and counts.
#[test]
fn a_launch_panic_after_the_wake_was_queued_leaves_a_held_lease_alone() {
    let _db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let ws = workspace(&home, "hbr2", "daily");
    let sid = format!("s-hbr2-{}", &ws.id[..8]);
    pane_session(&sid);
    let start = lease(&ws, "daily", chrono::Duration::minutes(1));
    held_command(&sid, &heartbeat_tag(&ws.id, &row(&ws, "daily")));
    assert!(!release_after_panic(&ws.path, "daily", "boom"), "held: not released");
    let hb = row(&ws, "daily");
    assert_eq!(hb.in_flight_started_at.as_deref(), Some(start.as_str()), "the held lease stays");
    assert_eq!(hb.consecutive_failures, 0, "nothing counted");
    assert!(decisions(&ws).is_empty());
    // Control: nothing held.
    let other = workspace(&home, "hbr3", "daily");
    lease(&other, "daily", chrono::Duration::minutes(1));
    assert!(release_after_panic(&other.path, "daily", "boom"));
    let hb = row(&other, "daily");
    assert!(hb.in_flight_started_at.is_none());
    assert_eq!(hb.consecutive_failures, 1);
}

/// A fire path whose lease was released or taken before it
/// could stamp, with no stamp by the worker either, answers `error`, not
/// `fired_by_pane`: an `error` row says no run is recorded, the digest
/// stays pending and nothing is counted.
#[test]
fn a_fire_path_that_finds_no_stamp_answers_error_and_marks_nothing() {
    let _db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let ws = workspace(&home, "hbr4", "daily");
    k2_core::db::shared().lock().execute("UPDATE workspace_heartbeats SET kind = 'mail_digest' WHERE project_id = ?1", [&ws.id]).unwrap();
    let ids = notices(&ws, "hbr4");
    claim(&ws, "daily", None, Some(&serde_json::to_string(&ids).unwrap()));
    let hb = row(&ws, "daily");
    AgentHeartbeat::release_heartbeat_lease(&k2_core::db::shared().lock(), &ws.id, "daily").unwrap();
    let decision = fire_path_stamp(&ws.id, "agent", &hb, "smart_launch: delivered", None);
    assert_eq!(decision, FIRE_UNRECORDED);
    assert!(!is_fired(&serde_json::json!({ "success": decision != FIRE_UNRECORDED, "decision": decision })));
    assert_eq!(decisions(&ws), ["error"]);
    assert!(notice_states(&ids).iter().all(|s| s == "pending"), "the digest stays pending");
    let hb = row(&ws, "daily");
    assert_eq!((hb.last_fired.as_deref(), hb.consecutive_failures), (None, 0));
}

/// The pane fails the wake before the fire path reaches
/// `record_held`. The lease is gone with nothing stamped, so the answer is
/// a failure, not `fired_by_pane`: no `held` row, no `fired` one, and the
/// failure's own row is the only one.
#[test]
fn a_pane_failure_before_record_held_is_not_answered_fired_by_pane() {
    let _db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let ws = workspace(&home, "hbp14", "daily");
    claim(&ws, "daily", None, None);
    let hb = row(&ws, "daily");
    pane_fire_failed(&heartbeat_tag(&ws.id, &hb).delivery_id, "the agent is not signed in", k2_core::heartbeats::run_detail::PaneFailure::SignIn);
    let v = record_held(&ws.id, "agent", &hb, "starting", "session s");
    assert_ne!(v["decision"], FIRED_BY_PANE, "{v}");
    assert_eq!(v["success"], false, "{v}");
    assert!(!is_fired(&v));
    assert_eq!(decisions(&ws), ["error"], "the failure's row only");
    let hb = row(&ws, "daily");
    assert_eq!((hb.last_fired.as_deref(), hb.consecutive_failures), (None, 1), "not fired, counted once");
}

/// The pane fails a held occurrence and the fire path then
/// fails it too (a replacement that exited inside its confirm window):
/// one failure counted, not two.
#[test]
fn a_fire_failure_after_the_pane_failed_its_occurrence_counts_once() {
    let _db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let ws = workspace(&home, "hbp15", "daily");
    claim(&ws, "daily", None, None);
    let hb = row(&ws, "daily");
    pane_fire_failed(&heartbeat_tag(&ws.id, &hb).delivery_id, "the agent exited", k2_core::heartbeats::run_detail::PaneFailure::Closed);
    assert_eq!(row(&ws, "daily").consecutive_failures, 1);
    let v = record_fire_failure(&ws.id, "agent", &hb, "the new session exited at once");
    assert_eq!(v["success"], false);
    assert_eq!(row(&ws, "daily").consecutive_failures, 1, "counted once");
}

/// A failure for an occurrence whose lease is gone, while a
/// later fire holds its own, releases nothing: the later lease and its
/// marker stay, and nothing is counted.
#[test]
fn a_stale_occurrences_failure_leaves_a_later_fires_lease_alone() {
    let _db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let ws = workspace(&home, "hbp16", "daily");
    claim(&ws, "daily", None, None);
    let stale = row(&ws, "daily");
    AgentHeartbeat::release_heartbeat_lease(&k2_core::db::shared().lock(), &ws.id, "daily").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(5));
    let later = claim(&ws, "daily", None, None);
    assert_ne!(stale.in_flight_started_at.as_deref(), Some(later.as_str()));
    let _ = record_fire_failure(&ws.id, "agent", &stale, "the stale occurrence failed");
    let hb = row(&ws, "daily");
    assert_eq!(hb.in_flight_started_at.as_deref(), Some(later.as_str()), "the later fire keeps its lease");
    assert_eq!(markers(&ws), 1, "and its marker");
    assert_eq!(hb.consecutive_failures, 0, "nothing counted");
}
/// S5a: the unrecorded fire's run row names how many mail notices stay
/// pending (the run log's words drop the mail clause at 0).
#[test]
fn the_unrecorded_reason_counts_the_mail_that_stays_pending() {
    let base = "smart_launch: delivered";
    let none = unrecorded_reason(base, 0);
    assert!(none.starts_with(base) && none.ends_with(UNRECORDED_MARK), "{none}");
    assert!(!none.contains("mail"), "{none}");
    assert_eq!(unrecorded_reason(base, 1), format!("{none}; 1 mail notice stay pending"));
    assert_eq!(unrecorded_reason(base, 3), format!("{none}; 3 mail notices stay pending"));
}

fn notes_saying(conversation: &str, words: &str) -> usize {
    notes(conversation).iter().filter(|(_, t)| t.contains(words)).count()
}

fn told(sid: &str, seq: u64) -> bool {
    k2_core::db::shared()
        .lock()
        .query_row("SELECT sinks_told FROM pane_commands WHERE session_id = ?1 AND seq = ?2", rusqlite::params![sid, seq as i64], |r| r.get::<_, i64>(0))
        .unwrap()
        != 0
}

/// The agent took a heartbeat's wake and the fire's call heard
/// it (`pane_deliveries::wait`), then the daemon stopped before the fire
/// path's stamp. The call leaves the command untold, so the restart (the
/// boot sweeps, then the deliveries' worker's reconcile) stamps the
/// occurrence: one `fired` row, `last_fired` the lease's start, the lease
/// gone, and no fire left to run again.
#[test]
fn a_stop_between_the_panes_word_and_the_fire_paths_stamp_fires_once() {
    let _db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let ws = workspace(&home, "hbp0", "daily");
    let sid = format!("s-hbp0-{}", &ws.id[..8]);
    pane_session(&sid);
    let start = lease(&ws, "daily", chrono::Duration::minutes(10));
    let tag = heartbeat_tag(&ws.id, &row(&ws, "daily"));
    let q = crate::pane_deliveries::queue(&sid, &tag, "Check the queue.", false, &QueueFacts::default()).expect("queued");
    let seq = q.seq();
    settle(&sid, seq, &Move::to(DeliveryState::Accepted));
    let answer = crate::pane_deliveries::wait(q, std::time::Duration::from_secs(5));
    assert_eq!(answer.state, DeliveryState::Accepted, "the call hears the agent took it");
    // The stop: the fire path's stamp never runs.
    assert!(!told(&sid, seq), "the call leaves a heartbeat's taken wake to the stamp");
    assert!(decisions(&ws).is_empty(), "nothing is stamped yet");
    // The restart: the boot sweeps, then the worker's reconcile.
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        assert_eq!(AgentHeartbeat::sweep_stale_leases(&conn, 300).unwrap(), 0, "the boot sweep keeps the lease of an untold taken wake");
        AgentHeartbeat::sweep_orphan_occurrences(&conn).unwrap();
    }
    crate::pane_deliveries::worker::boot();
    let hb = row(&ws, "daily");
    assert_eq!(decisions(&ws), ["fired"], "fired once, by the restart");
    assert_eq!(hb.last_fired.as_deref(), Some(start.as_str()), "at the lease's start");
    assert!(hb.in_flight_started_at.is_none(), "the lease is gone");
    assert!(told(&sid, seq), "told in the stamp's transaction");
    // A second restart finds nothing left to do.
    crate::pane_deliveries::worker::boot();
    assert_eq!(decisions(&ws), ["fired"], "never twice");
}

/// The normal end: the fire path's stamp marks the taken wake
/// told in its own transaction, with its `fired` row.
#[test]
fn the_fire_paths_stamp_tells_the_taken_wake_with_its_row() {
    let _db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let ws = workspace(&home, "hbp1", "daily");
    let sid = format!("s-hbp1-{}", &ws.id[..8]);
    pane_session(&sid);
    lease(&ws, "daily", chrono::Duration::minutes(1));
    let hb = row(&ws, "daily");
    let q = crate::pane_deliveries::queue(&sid, &heartbeat_tag(&ws.id, &hb), "Check the queue.", false, &QueueFacts::default()).expect("queued");
    let seq = q.seq();
    settle(&sid, seq, &Move::to(DeliveryState::Accepted));
    crate::pane_deliveries::wait(q, std::time::Duration::from_secs(5));
    assert!(!told(&sid, seq));
    assert_eq!(fire_path_stamp(&ws.id, "agent", &hb, "smart_launch: delivered", None), "fired");
    assert!(told(&sid, seq), "told with the stamp");
    crate::pane_deliveries::worker::boot();
    assert_eq!(decisions(&ws), ["fired"], "a restart adds nothing");
}

/// What a stamp's winner writes goes in the stamp's own
/// transaction: a digest's notices are marked and a person-set reminder's
/// note is owed before the commit. A stop right after the commit (the
/// note not posted yet) leaves the note owed, and the next start posts
/// it, once.
#[test]
fn a_stop_after_the_stamp_loses_neither_the_digest_marks_nor_the_reminders_note() {
    let _db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    // A digest: marked in the stamp's transaction.
    let ws = workspace(&home, "hbp8d", "daily");
    k2_core::db::shared().lock().execute("UPDATE workspace_heartbeats SET kind = 'mail_digest' WHERE project_id = ?1", [&ws.id]).unwrap();
    let ids = notices(&ws, "hbp8d");
    let lease_d = claim(&ws, "daily", None, Some(&serde_json::to_string(&ids).unwrap()));
    let hb = row(&ws, "daily");
    let writes = winner_writes(&ws.id, "agent", &hb, "smart_launch: delivered", None, None, &lease_d);
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        assert!(AgentHeartbeat::stamp_fired_and_release_if_lease_with_row(&conn, &ws.id, "daily", &lease_d, &writes).unwrap().is_some());
    }
    assert!(notice_states(&ids).iter().all(|s| s == "digested"), "marked with the stamp: {:?}", notice_states(&ids));
    assert_eq!(decisions(&ws), ["fired"]);
    // A person-set reminder: its note owed with the stamp, posted at start.
    let ws = workspace(&home, "hbp8r", "daily");
    let conversation = thread(&ws);
    k2_core::db::shared()
        .lock()
        .execute("UPDATE workspace_heartbeats SET kind = 'reminder', body = 'renew the p8 lease', created_by = 'owner' WHERE project_id = ?1", [&ws.id])
        .unwrap();
    let lease_r = claim(&ws, "daily", None, None);
    let hb = row(&ws, "daily");
    let writes = winner_writes(&ws.id, "agent", &hb, "smart_launch: delivered", None, None, &lease_r);
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        assert!(AgentHeartbeat::stamp_fired_and_release_if_lease_with_row(&conn, &ws.id, "daily", &lease_r, &writes).unwrap().is_some());
        // The boot sweeps keep an owed note.
        AgentHeartbeat::sweep_stale_leases(&conn, 0).unwrap();
        AgentHeartbeat::sweep_orphan_occurrences(&conn).unwrap();
    }
    // The stop: the note was never posted.
    assert_eq!(notes_saying(&conversation, "renew the p8 lease"), 0);
    crate::pane_deliveries::worker::boot();
    assert_eq!(notes_saying(&conversation, "renew the p8 lease"), 1, "posted at the next start");
    crate::pane_deliveries::worker::boot();
    assert_eq!(notes_saying(&conversation, "renew the p8 lease"), 1, "once");
}

/// A winner's write that fails undoes the stamp: no `fired`
/// row, nothing marked, the lease kept for the next try.
#[test]
fn a_winners_write_that_fails_undoes_the_stamp() {
    let _db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let ws = workspace(&home, "hbp8f", "daily");
    let start = claim(&ws, "daily", None, None);
    let failing = |_: &rusqlite::Connection, _: &k2_core::db::schema::Stamped| -> rusqlite::Result<()> { Err(rusqlite::Error::InvalidQuery) };
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        assert!(AgentHeartbeat::stamp_fired_at_lease_start_with_row(&conn, &ws.id, "daily", &start, true, &failing).is_err(), "the error comes back");
    }
    let hb = row(&ws, "daily");
    assert!(hb.last_fired.is_none(), "not stamped");
    assert_eq!(hb.in_flight_started_at.as_deref(), Some(start.as_str()), "the lease is kept");
    assert_eq!(markers(&ws), 1, "the occurrence's marker is kept");
}

/// A stamp whose transaction fails rolls back; it is no lost race. Neither
/// the deliveries worker nor the fire path marks the taken wake told, the
/// fire path writes no "lease was gone" row, and the lease sweep keeps the
/// lease; once the store mends, the next start stamps the occurrence, once.
#[test]
fn a_stamp_that_rolls_back_leaves_the_taken_wake_for_the_next_try() {
    let _db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let ws = workspace(&home, "hbr3a", "daily");
    let sid = format!("s-hbr3a-{}", &ws.id[..8]);
    pane_session(&sid);
    let start = claim(&ws, "daily", None, None);
    let hb = row(&ws, "daily");
    let seq = held_command(&sid, &heartbeat_tag(&ws.id, &hb));
    settle(&sid, seq, &Move::to(DeliveryState::Accepted));
    // The run row can't be written: every stamp's transaction rolls back.
    k2_core::db::shared()
        .lock()
        .execute_batch(
            "CREATE TEMP TRIGGER r3_no_fired_row BEFORE INSERT ON heartbeat_fires WHEN NEW.decision IN ('fired', 'fired_catchup') \
             BEGIN SELECT RAISE(ABORT, 'the run row fails'); END;",
        )
        .unwrap();
    crate::pane_deliveries::worker::handle(&sid, seq);
    assert!(!told(&sid, seq), "the worker's stamp rolled back: the command stays untold");
    assert_eq!(fire_path_stamp(&ws.id, "agent", &hb, "smart_launch: delivered", None), FIRE_UNRECORDED);
    assert!(!told(&sid, seq), "the fire path's stamp rolled back: the command stays untold");
    assert!(decisions(&ws).is_empty(), "no \"lease was gone\" row for a held lease: {:?}", decisions(&ws));
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        assert_eq!(AgentHeartbeat::sweep_stale_leases(&conn, 0).unwrap(), 0, "the sweep keeps the lease of an untold taken wake");
        conn.execute_batch("DROP TRIGGER r3_no_fired_row;").unwrap();
    }
    let kept = row(&ws, "daily");
    assert_eq!(kept.in_flight_started_at.as_deref(), Some(start.as_str()), "the lease is kept");
    assert!(kept.last_fired.is_none(), "not stamped");
    // The store mended: the next start stamps it, once.
    crate::pane_deliveries::worker::boot();
    assert_eq!(decisions(&ws), ["fired"], "fired once, at the next try");
    assert_eq!(row(&ws, "daily").last_fired.as_deref(), Some(start.as_str()));
    assert!(told(&sid, seq), "told with the stamp");
    crate::pane_deliveries::worker::boot();
    assert_eq!(decisions(&ws), ["fired"], "never twice");
}

/// A heartbeat turned off (or archived, or deleted) while an
/// agent pane holds its wake: the wake is withdrawn (failed, told, and a
/// contract-3 pane that was sent it gets a `withdraw`), the lease and
/// marker go, and a late acceptance stamps nothing, writes no run row and
/// tells nobody.
#[test]
fn turning_a_heartbeat_off_withdraws_the_wake_a_pane_holds() {
    let _db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    for (how, tag_s) in [("off", "hbp7o"), ("archive", "hbp7a"), ("delete", "hbp7d")] {
        let ws = workspace(&home, tag_s, "daily");
        let conversation = thread(&ws);
        let body = format!("p7 {how} reminder");
        k2_core::db::shared()
            .lock()
            .execute("UPDATE workspace_heartbeats SET kind = 'reminder', body = ?2, created_by = 'owner' WHERE project_id = ?1", rusqlite::params![ws.id, body])
            .unwrap();
        let sid = format!("s-{tag_s}-{}", &ws.id[..8]);
        pane_session(&sid);
        claim(&ws, "daily", None, None);
        let hb = row(&ws, "daily");
        let tag = heartbeat_tag(&ws.id, &hb);
        let seq = held_command(&sid, &tag);
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            commands::take_unsent(&conn, &sid, 1, "r1", k2_core::pane::now_ms()).unwrap();
            match how {
                "off" => AgentHeartbeat::set_enabled(&conn, &ws.id, "daily", false).map(drop).unwrap(),
                "archive" => AgentHeartbeat::archive(&conn, &ws.id, "daily").map(drop).unwrap(),
                _ => AgentHeartbeat::delete(&conn, &ws.id, "daily").map(drop).unwrap(),
            }
            let c = commands::get(&conn, &sid, seq).unwrap().unwrap();
            assert_eq!(c.state, DeliveryState::Failed, "{how}: the held wake fails");
            assert_eq!(c.error_kind.as_deref(), Some(commands::HEARTBEAT_OFF), "{how}");
            assert!(c.sinks_told, "{how}: nothing left to tell");
            let withdraws: i64 = conn
                .query_row("SELECT COUNT(*) FROM pane_commands WHERE session_id = ?1 AND kind = 'withdraw'", [&sid], |r| r.get(0))
                .unwrap();
            assert_eq!(withdraws, 1, "{how}: the pane is told to drop it");
        }
        assert_eq!(markers(&ws), 0, "{how}: the marker goes");
        if how != "delete" {
            assert!(row(&ws, "daily").in_flight_started_at.is_none(), "{how}: the lease goes");
        }
        // The pane's ack, late: the settle table refuses it; the worker has
        // nothing to fire.
        settle(&sid, seq, &Move::to(DeliveryState::Accepted));
        crate::pane_deliveries::worker::handle(&sid, seq);
        crate::pane_deliveries::worker::boot();
        assert!(decisions(&ws).iter().all(|d| d != "fired"), "{how}: never fired: {:?}", decisions(&ws));
        assert_eq!(notes_saying(&conversation, &body), 0, "{how}: nobody is told it fired");
        if how != "delete" {
            assert!(row(&ws, "daily").last_fired.is_none(), "{how}: never stamped");
        }
    }
}

/// A heartbeat's wake held by an agent pane at contract 3 and sent to it:
/// `(session, its command's number)`.
fn sent_held_wake(ws: &Ws, hb: &str, tag_s: &str) -> (String, u64) {
    let sid = format!("s-{tag_s}-{}", &ws.id[..8]);
    pane_session(&sid);
    let seq = held_command(&sid, &heartbeat_tag(&ws.id, &row(ws, hb)));
    let db = k2_core::db::shared();
    commands::take_unsent(&db.lock(), &sid, 1, "r1", k2_core::pane::now_ms()).unwrap();
    (sid, seq)
}

/// The withdrawn wake: failed `heartbeat_off`, told, a `withdraw` queued.
fn assert_withdrawn(sid: &str, seq: u64, what: &str) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let c = commands::get(&conn, sid, seq).unwrap().unwrap();
    assert_eq!(c.state, DeliveryState::Failed, "{what}: the held wake fails");
    assert_eq!(c.error_kind.as_deref(), Some(commands::HEARTBEAT_OFF), "{what}");
    assert!(c.sinks_told, "{what}: nothing left to tell");
    let withdraws: i64 = conn.query_row("SELECT COUNT(*) FROM pane_commands WHERE session_id = ?1 AND kind = 'withdraw'", [sid], |r| r.get(0)).unwrap();
    assert_eq!(withdraws, 1, "{what}: the pane is told to drop it");
}

/// The `withdraw` for a heartbeat turned off wakes the pane's long poll at
/// once (the poll enables its waiter before it reads the queue), so a turn
/// ending meanwhile never runs the wake.
#[test]
fn a_withdrawn_wake_wakes_the_panes_long_poll() {
    let _db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let ws = workspace(&home, "hbr3w", "daily");
    claim(&ws, "daily", None, None);
    let (sid, seq) = sent_held_wake(&ws, "daily", "hbr3w");
    let n = k2_core::pane::notify::waiter(&sid);
    let mut woken = std::pin::pin!(n.notified());
    woken.as_mut().enable();
    AgentHeartbeat::set_enabled(&k2_core::db::shared().lock(), &ws.id, "daily", false).unwrap();
    assert_withdrawn(&sid, seq, "off");
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    assert!(std::future::Future::poll(woken.as_mut(), &mut cx).is_ready(), "the pane's long poll is woken for the withdraw");
}

/// A reminder cancelled (retired) while an agent pane holds its wake:
/// withdrawn as a heartbeat turned off is, the lease and marker gone; a
/// late acceptance fires nothing and tells nobody.
#[test]
fn a_cancelled_reminder_withdraws_the_held_wake() {
    let _db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let ws = workspace(&home, "hbr3c", "daily");
    let conversation = thread(&ws);
    k2_core::db::shared()
        .lock()
        .execute("UPDATE workspace_heartbeats SET kind = 'reminder', body = 'r3 cancelled reminder', created_by = 'owner' WHERE project_id = ?1", [&ws.id])
        .unwrap();
    claim(&ws, "daily", None, None);
    let (sid, seq) = sent_held_wake(&ws, "daily", "hbr3c");
    k2_core::heartbeats::reminders::retire(&k2_core::db::shared().lock(), &ws.id, "daily", "cancelled", chrono::Utc::now()).unwrap();
    assert_withdrawn(&sid, seq, "cancelled");
    assert_eq!(markers(&ws), 0, "cancelled: the marker goes");
    assert!(row(&ws, "daily").in_flight_started_at.is_none(), "cancelled: the lease goes");
    settle(&sid, seq, &Move::to(DeliveryState::Accepted));
    crate::pane_deliveries::worker::handle(&sid, seq);
    crate::pane_deliveries::worker::boot();
    assert!(decisions(&ws).iter().all(|d| d != "fired"), "cancelled: never fired: {:?}", decisions(&ws));
    assert_eq!(notes_saying(&conversation, "r3 cancelled reminder"), 0, "cancelled: nobody is told it fired");
}

/// A mail digest turned off while an agent pane holds its wake: withdrawn,
/// the lease and marker gone; a late acceptance fires nothing and marks no
/// notice digested.
#[test]
fn a_digest_turned_off_withdraws_the_held_wake() {
    let _db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let digest = crate::mail::watch::digest::DIGEST_NAME;
    let ws = workspace(&home, "hbr3g", "daily");
    crate::mail::watch::digest::upsert_row(&ws.id, 3600, None, None, true).unwrap();
    let ids = notices(&ws, "hbr3g");
    claim(&ws, digest, None, Some(&serde_json::to_string(&ids).unwrap()));
    let (sid, seq) = sent_held_wake(&ws, digest, "hbr3g");
    crate::mail::watch::digest::upsert_row(&ws.id, 3600, None, None, false).unwrap();
    assert_withdrawn(&sid, seq, "digest off");
    assert_eq!(markers(&ws), 0, "digest off: the marker goes");
    assert!(row(&ws, digest).in_flight_started_at.is_none(), "digest off: the lease goes");
    settle(&sid, seq, &Move::to(DeliveryState::Accepted));
    crate::pane_deliveries::worker::handle(&sid, seq);
    crate::pane_deliveries::worker::boot();
    assert!(decisions(&ws).iter().all(|d| d != "fired"), "digest off: never fired: {:?}", decisions(&ws));
    assert!(notice_states(&ids).iter().all(|s| s == "pending"), "digest off: no notice marked digested: {:?}", notice_states(&ids));
}

/// A heartbeat turned off while its wake waits, refused because the raw CLI
/// was open, its text kept for the typed fallback: the text goes and the
/// command is told, so the fallback never types it and nothing stamps it
/// fired.
#[test]
fn turning_a_heartbeat_off_drops_a_raw_refusals_kept_text() {
    let _db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let ws = workspace(&home, "hbr3k", "daily");
    claim(&ws, "daily", None, None);
    let (sid, seq) = sent_held_wake(&ws, "daily", "hbr3k");
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let refused = AckResult::Refused { reason: k5_agent_link::RAW_OPEN_REASON.into(), error_kind: None };
        commands::record_ack(&conn, &sid, seq, &refused, k2_core::pane::now_ms()).unwrap();
        assert!(commands::kept_text(&conn, &sid, seq).unwrap().is_some(), "kept for typing");
        AgentHeartbeat::set_enabled(&conn, &ws.id, "daily", false).unwrap();
        assert!(commands::kept_text(&conn, &sid, seq).unwrap().is_none(), "the kept text goes");
        let c = commands::get(&conn, &sid, seq).unwrap().unwrap();
        assert!(c.sinks_told, "told: the fallback has nothing to type");
    }
    assert_eq!(markers(&ws), 0, "the marker goes");
    assert!(row(&ws, "daily").in_flight_started_at.is_none(), "the lease goes");
    crate::pane_deliveries::worker::handle(&sid, seq);
    crate::pane_deliveries::worker::boot();
    assert!(decisions(&ws).iter().all(|d| d != "fired"), "never fired: {:?}", decisions(&ws));
    assert!(row(&ws, "daily").last_fired.is_none(), "never stamped");
}
