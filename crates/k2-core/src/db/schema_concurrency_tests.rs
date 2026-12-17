//! CAS and multi-connection concurrency tests for schema-level
//! operations. These tests use file-backed SQLite (via a temp
//! directory) because in-memory `:memory:` databases are not
//! shared across `Connection` handles — to actually race
//! connections we need real disk state.
//!
//! The resilience review introduced `try_acquire_running` with
//! `BEGIN IMMEDIATE` specifically to avoid a TOCTOU race between
//! two heartbeats firing at the same time. These tests PROVE the
//! claim by spawning N threads, each opening their own
//! connection, and asserting exactly one wins the acquisition.
//! Without these, "concurrency-safe" is just an assertion in the
//! doc comment.
use super::*;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// Build a unique on-disk DB path and bootstrap it through the
/// full migration + seed sequence. Caller is responsible for
/// cleanup (directory removal after the test).
fn scratch_db() -> (PathBuf, PathBuf) {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "k2-schema-test-{}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    let db_path = dir.join("k2so.db");
    crate::db::bootstrap_test_db_at(&db_path).expect("bootstrap");
    (dir, db_path)
}

/// A production-configured connection, with a longer busy wait. These
/// tests prove the CAS (winner counts) and that contenders queue on
/// BEGIN IMMEDIATE instead of failing at once; up to 20 serialized
/// WAL commits (an fsync each) can take longer than the production
/// 500 ms under soak load (2026-10-14: 2 of 50 loops hit
/// `database is locked` with the build box's disks busy). A real
/// regression (BUSY without waiting, a lost CAS) still fails.
fn open_conn(path: &std::path::Path) -> Connection {
    let conn = crate::db::open_with_resilience(path).expect("open connection");
    conn.busy_timeout(std::time::Duration::from_secs(30))
        .expect("busy_timeout");
    conn
}

fn make_project(conn: &Connection, project_path: &str) -> String {
    // Schema requires a projects row: workspace_sessions.project_id
    // is a FK to projects.id, and PRAGMA foreign_keys is ON.
    // Returns the generated UUID — callers pass that as the
    // project_id arg to try_acquire_running.
    let id = uuid::Uuid::new_v4().to_string();
    conn.execute(
        "INSERT OR IGNORE INTO projects (id, name, path) VALUES (?1, ?2, ?3)",
        params![id, "test", project_path],
    )
    .expect("insert project");
    id
}

#[test]
fn try_acquire_running_exactly_one_winner_under_parallel_contention() {
    // 20 threads race to acquire the same workspace's session
    // lock. Exactly one must return Ok(true); all others Ok(false).
    // The pre-0.32.9 is_locked() → spawn → upsert sequence had a
    // TOCTOU here; BEGIN IMMEDIATE closes it. This test is the
    // proof.
    let (dir, db_path) = scratch_db();
    let project_id = {
        let conn = open_conn(&db_path);
        make_project(&conn, "/tmp/proj-a")
    };

    let db_path = Arc::new(db_path);
    let project = Arc::new(project_id);
    let n_threads = 20usize;

    let handles: Vec<_> = (0..n_threads)
        .map(|tid| {
            let db_path = db_path.clone();
            let project = project.clone();
            std::thread::spawn(move || -> bool {
                let conn = open_conn(&db_path);
                WorkspaceSession::try_acquire_running(
                    &conn,
                    &format!("session-{}", tid),
                    &project,
                    None,
                    "claude",
                    "manager",
                )
                .expect("try_acquire_running")
            })
        })
        .collect();

    let results: Vec<bool> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    let winners = results.iter().filter(|&&r| r).count();
    assert_eq!(
        winners, 1,
        "expected exactly 1 winner under contention, got {}: results={:?}",
        winners, results
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn try_acquire_running_different_workspaces_all_succeed() {
    // The CAS is per-workspace (project_id), not global. Eight
    // different workspaces, each acquired by its own thread, all
    // should win. Replaces the pre-0.37.0 "different agents same
    // project" test, which is now unreachable — the schema-level
    // UNIQUE(project_id) makes one-row-per-workspace the law.
    let (dir, db_path) = scratch_db();
    let n_workspaces = 8usize;
    let project_ids: Vec<String> = {
        let conn = open_conn(&db_path);
        (0..n_workspaces)
            .map(|i| make_project(&conn, &format!("/tmp/proj-multi-{i}")))
            .collect()
    };

    let db_path = Arc::new(db_path);
    let handles: Vec<_> = project_ids
        .into_iter()
        .enumerate()
        .map(|(i, project)| {
            let db_path = db_path.clone();
            std::thread::spawn(move || -> bool {
                let conn = open_conn(&db_path);
                WorkspaceSession::try_acquire_running(
                    &conn,
                    &format!("session-w{}", i),
                    &project,
                    None,
                    "claude",
                    "manager",
                )
                .expect("try_acquire_running")
            })
        })
        .collect();

    let results: Vec<bool> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    let winners = results.iter().filter(|&&r| r).count();
    assert_eq!(winners, n_workspaces, "different workspaces should all win: {:?}", results);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn try_acquire_running_serializes_without_busy_errors() {
    // 5 rounds of 10 threads each. After each round the winner
    // releases the lock (status='stopped'). Next round must also
    // produce exactly one winner. Verifies that BEGIN IMMEDIATE
    // + busy_timeout doesn't surface SQLITE_BUSY as an error —
    // instead callers block on the write queue until they get
    // their turn.
    let (dir, db_path) = scratch_db();
    let project_id = {
        let conn = open_conn(&db_path);
        make_project(&conn, "/tmp/proj-c")
    };

    for round in 0..5 {
        let db_path = Arc::new(db_path.clone());
        let project = Arc::new(project_id.clone());

        let handles: Vec<_> = (0..10)
            .map(|tid| {
                let db_path = db_path.clone();
                let project = project.clone();
                std::thread::spawn(move || -> bool {
                    let conn = open_conn(&db_path);
                    WorkspaceSession::try_acquire_running(
                        &conn,
                        &format!("session-r{}-t{}", round, tid),
                        &project,
                        None,
                        "claude",
                        "manager",
                    )
                    .expect("try_acquire_running should never error, only return false")
                })
            })
            .collect();

        let winners: usize = handles
            .into_iter()
            .map(|h| h.join().unwrap() as usize)
            .sum();
        assert_eq!(winners, 1, "round {}: expected 1 winner, got {}", round, winners);

        // Release the lock so the next round has something to acquire.
        let conn = open_conn(&db_path);
        conn.execute(
            "UPDATE workspace_sessions SET status='stopped' WHERE project_id=?1",
            params![project_id],
        ).expect("release lock");
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn try_acquire_running_reacquires_after_release() {
    // Single-threaded correctness check: acquire → release →
    // re-acquire must all return Ok(true). Catches a regression
    // where the CAS could treat a released row as still held.
    let (dir, db_path) = scratch_db();
    let conn = open_conn(&db_path);
    let project = make_project(&conn, "/tmp/proj-d");

    let first = WorkspaceSession::try_acquire_running(
        &conn, "s1", &project, None, "claude", "manager",
    )
    .unwrap();
    assert!(first, "first acquire should win");

    let second = WorkspaceSession::try_acquire_running(
        &conn, "s2", &project, None, "claude", "manager",
    )
    .unwrap();
    assert!(!second, "second acquire (already held) should lose");

    // Release (status != 'running').
    conn.execute(
        "UPDATE workspace_sessions SET status='stopped' WHERE project_id=?1",
        params![project],
    )
    .unwrap();

    let third = WorkspaceSession::try_acquire_running(
        &conn, "s3", &project, None, "claude", "manager",
    )
    .unwrap();
    assert!(third, "re-acquire after release should win");

    let _ = std::fs::remove_dir_all(&dir);
}

// ── Heartbeat lease (try_acquire_heartbeat) ──────────────────────
//
// Mirrors the WorkspaceSession CAS tests above. The pre-P5 production
// path had no concurrency control on heartbeat fires — two ticks
// overlapping (which becomes a real risk once StartInterval drops
// from 300 to 60 in P5.7) would spawn the same heartbeat twice.
// These tests prove the new CAS prevents that.

fn make_heartbeat(conn: &Connection, project_id: &str, name: &str) {
    AgentHeartbeat::insert(
        conn,
        &uuid::Uuid::new_v4().to_string(),
        project_id,
        name,
        "hourly",
        r#"{"every_seconds":3600}"#,
        ".k2so/agents/x/wakeups/test/WAKEUP.md",
        true,
    )
    .expect("insert heartbeat");
}

#[test]
fn try_acquire_heartbeat_exactly_one_winner_under_parallel_contention() {
    let (dir, db_path) = scratch_db();
    let project = {
        let conn = open_conn(&db_path);
        let project = make_project(&conn, "/tmp/proj-hb-a");
        make_heartbeat(&conn, &project, "test-hb");
        project
    };

    let db_path = Arc::new(db_path);
    let project = Arc::new(project);
    let n_threads = 20usize;

    let handles: Vec<_> = (0..n_threads)
        .map(|_| {
            let db_path = db_path.clone();
            let project = project.clone();
            std::thread::spawn(move || -> bool {
                let conn = open_conn(&db_path);
                AgentHeartbeat::try_acquire_heartbeat(&conn, &project, "test-hb")
                    .expect("try_acquire_heartbeat")
            })
        })
        .collect();

    let winners: usize = handles
        .into_iter()
        .map(|h| h.join().unwrap() as usize)
        .sum();
    assert_eq!(winners, 1, "expected exactly 1 winner under contention");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn try_acquire_heartbeat_release_allows_reacquire() {
    let (dir, db_path) = scratch_db();
    let conn = open_conn(&db_path);
    let project = make_project(&conn, "/tmp/proj-hb-b");
    make_heartbeat(&conn, &project, "test-hb");

    let first = AgentHeartbeat::try_acquire_heartbeat(&conn, &project, "test-hb")
        .expect("first acquire");
    assert!(first, "first acquire should win");

    let second = AgentHeartbeat::try_acquire_heartbeat(&conn, &project, "test-hb")
        .expect("second acquire");
    assert!(!second, "second acquire (lease held) should lose");

    AgentHeartbeat::release_heartbeat_lease(&conn, &project, "test-hb")
        .expect("release lease");

    let third = AgentHeartbeat::try_acquire_heartbeat(&conn, &project, "test-hb")
        .expect("third acquire");
    assert!(third, "re-acquire after release should win");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn stamp_fired_and_release_clears_lease() {
    let (dir, db_path) = scratch_db();
    let conn = open_conn(&db_path);
    let project = make_project(&conn, "/tmp/proj-hb-c");
    make_heartbeat(&conn, &project, "test-hb");

    AgentHeartbeat::try_acquire_heartbeat(&conn, &project, "test-hb")
        .expect("acquire");
    AgentHeartbeat::stamp_fired_and_release(&conn, &project, "test-hb")
        .expect("stamp");

    let row = AgentHeartbeat::get_by_name(&conn, &project, "test-hb")
        .expect("get")
        .expect("row exists");
    assert!(row.in_flight_started_at.is_none(), "lease should be cleared");
    assert!(row.last_fired.is_some(), "last_fired should be stamped");

    // Re-acquire works because the lease was cleared.
    let next = AgentHeartbeat::try_acquire_heartbeat(&conn, &project, "test-hb")
        .expect("re-acquire");
    assert!(next, "post-stamp re-acquire should win");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn sweep_stale_leases_clears_old_in_flight_rows() {
    let (dir, db_path) = scratch_db();
    let conn = open_conn(&db_path);
    let project = make_project(&conn, "/tmp/proj-hb-d");
    make_heartbeat(&conn, &project, "stale-hb");
    make_heartbeat(&conn, &project, "fresh-hb");

    // Stale lease: 1 hour old.
    let stale_ts = (chrono::Utc::now() - chrono::Duration::hours(1)).to_rfc3339();
    conn.execute(
        "UPDATE workspace_heartbeats SET in_flight_started_at = ?1 WHERE name = 'stale-hb'",
        params![stale_ts],
    )
    .unwrap();
    // Fresh lease: just now.
    AgentHeartbeat::try_acquire_heartbeat(&conn, &project, "fresh-hb")
        .expect("acquire fresh");

    // Sweep anything older than 5 minutes.
    let cleared = AgentHeartbeat::sweep_stale_leases(&conn, 300).expect("sweep");
    assert_eq!(cleared, 1, "exactly one stale lease should be cleared");

    let stale = AgentHeartbeat::get_by_name(&conn, &project, "stale-hb")
        .unwrap()
        .unwrap();
    assert!(stale.in_flight_started_at.is_none(), "stale lease cleared");

    let fresh = AgentHeartbeat::get_by_name(&conn, &project, "fresh-hb")
        .unwrap()
        .unwrap();
    assert!(fresh.in_flight_started_at.is_some(), "fresh lease preserved");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn release_lease_if_stale_only_clears_old_lease_for_named_row() {
    let (dir, db_path) = scratch_db();
    let conn = open_conn(&db_path);
    let project = make_project(&conn, "/tmp/proj-hb-watchdog");
    make_heartbeat(&conn, &project, "hung-hb");
    make_heartbeat(&conn, &project, "other-hb");

    // A fresh lease must survive the conditional release (the
    // watchdog must never clobber a lease re-acquired by a later
    // fire attempt).
    AgentHeartbeat::try_acquire_heartbeat(&conn, &project, "hung-hb").expect("acquire");
    let cleared = AgentHeartbeat::release_lease_if_stale(&conn, &project, "hung-hb", 120)
        .expect("conditional release");
    assert_eq!(cleared, 0, "a fresh lease must not be force-released");

    // Age the lease past the cutoff → cleared, and only this row.
    let old = (chrono::Utc::now() - chrono::Duration::seconds(300)).to_rfc3339();
    conn.execute(
        "UPDATE workspace_heartbeats SET in_flight_started_at = ?1 WHERE name = 'hung-hb'",
        params![old],
    )
    .unwrap();
    AgentHeartbeat::try_acquire_heartbeat(&conn, &project, "other-hb").expect("acquire other");
    let cleared = AgentHeartbeat::release_lease_if_stale(&conn, &project, "hung-hb", 120)
        .expect("conditional release");
    assert_eq!(cleared, 1, "stale lease must be force-released");
    let other = AgentHeartbeat::get_by_name(&conn, &project, "other-hb").unwrap().unwrap();
    assert!(other.in_flight_started_at.is_some(), "unrelated row's lease untouched");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn note_fire_failure_counts_and_success_resets() {
    let (dir, db_path) = scratch_db();
    let conn = open_conn(&db_path);
    let project = make_project(&conn, "/tmp/proj-hb-failures");
    make_heartbeat(&conn, &project, "flaky-hb");

    let retry = (chrono::Utc::now() + chrono::Duration::seconds(60)).to_rfc3339();
    let n1 = AgentHeartbeat::note_fire_failure(&conn, &project, "flaky-hb", Some(&retry))
        .expect("failure 1");
    assert_eq!(n1, 1);
    let n2 = AgentHeartbeat::note_fire_failure(&conn, &project, "flaky-hb", Some(&retry))
        .expect("failure 2");
    assert_eq!(n2, 2, "consecutive failures must accumulate");
    let row = AgentHeartbeat::get_by_name(&conn, &project, "flaky-hb").unwrap().unwrap();
    assert_eq!(row.next_retry_at.as_deref(), Some(retry.as_str()));

    // A successful fire resets the counter + backoff window.
    AgentHeartbeat::stamp_fired_and_release(&conn, &project, "flaky-hb").expect("stamp");
    let row = AgentHeartbeat::get_by_name(&conn, &project, "flaky-hb").unwrap().unwrap();
    assert_eq!(row.consecutive_failures, 0, "success must reset the failure counter");
    assert!(row.next_retry_at.is_none(), "success must clear the backoff window");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn auto_disable_records_reason_and_reenable_clears_state() {
    let (dir, db_path) = scratch_db();
    let conn = open_conn(&db_path);
    let project = make_project(&conn, "/tmp/proj-hb-disable");
    make_heartbeat(&conn, &project, "doomed-hb");
    conn.execute(
        "UPDATE workspace_heartbeats SET enabled = 1 WHERE name = 'doomed-hb'",
        [],
    )
    .unwrap();
    AgentHeartbeat::note_fire_failure(&conn, &project, "doomed-hb", None).expect("failure");

    AgentHeartbeat::auto_disable(&conn, &project, "doomed-hb", "failures")
        .expect("auto disable");
    let row = AgentHeartbeat::get_by_name(&conn, &project, "doomed-hb").unwrap().unwrap();
    assert!(!row.enabled, "auto_disable must flip enabled off");
    assert_eq!(
        row.disabled_reason.as_deref(),
        Some("failures"),
        "auto_disable must record WHY for the UI badge",
    );

    // Manual re-enable = clean slate: reason, counter, backoff all reset.
    AgentHeartbeat::set_enabled(&conn, &project, "doomed-hb", true).expect("re-enable");
    let row = AgentHeartbeat::get_by_name(&conn, &project, "doomed-hb").unwrap().unwrap();
    assert!(row.enabled);
    assert!(row.disabled_reason.is_none(), "re-enable must clear disabled_reason");
    assert_eq!(row.consecutive_failures, 0, "re-enable must reset the failure counter");
    assert!(row.next_retry_at.is_none(), "re-enable must clear the backoff window");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn schedule_error_set_clear_and_edit_clears() {
    let (dir, db_path) = scratch_db();
    let conn = open_conn(&db_path);
    let project = make_project(&conn, "/tmp/proj-hb-scherr");
    make_heartbeat(&conn, &project, "broken-hb");

    AgentHeartbeat::set_schedule_error(&conn, &project, "broken-hb", Some("bad spec"))
        .expect("set error");
    let row = AgentHeartbeat::get_by_name(&conn, &project, "broken-hb").unwrap().unwrap();
    assert_eq!(row.schedule_error.as_deref(), Some("bad spec"));

    // Editing the schedule clears the recorded error.
    AgentHeartbeat::update_schedule(&conn, &project, "broken-hb", "daily", r#"{"time":"09:00"}"#)
        .expect("edit");
    let row = AgentHeartbeat::get_by_name(&conn, &project, "broken-hb").unwrap().unwrap();
    assert!(row.schedule_error.is_none(), "editing the schedule must clear schedule_error");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn scheduler_meta_roundtrips_and_upserts() {
    let (dir, db_path) = scratch_db();
    let conn = open_conn(&db_path);
    assert_eq!(SchedulerMeta::get(&conn, SchedulerMeta::LAST_TICK_AT), None);
    SchedulerMeta::set(&conn, SchedulerMeta::LAST_TICK_AT, "2026-07-02T10:00:00Z")
        .expect("set");
    SchedulerMeta::set(&conn, SchedulerMeta::LAST_TICK_AT, "2026-07-02T10:01:00Z")
        .expect("upsert");
    assert_eq!(
        SchedulerMeta::get(&conn, SchedulerMeta::LAST_TICK_AT).as_deref(),
        Some("2026-07-02T10:01:00Z"),
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn try_acquire_heartbeat_allow_policy_skips_lease_check() {
    let (dir, db_path) = scratch_db();
    let conn = open_conn(&db_path);
    let project = make_project(&conn, "/tmp/proj-hb-e");
    make_heartbeat(&conn, &project, "allow-hb");

    // Flip policy to 'allow'.
    conn.execute(
        "UPDATE workspace_heartbeats SET concurrency_policy = 'allow' WHERE name = 'allow-hb'",
        [],
    )
    .unwrap();

    let first = AgentHeartbeat::try_acquire_heartbeat(&conn, &project, "allow-hb")
        .expect("first");
    let second = AgentHeartbeat::try_acquire_heartbeat(&conn, &project, "allow-hb")
        .expect("second");
    assert!(first && second, "allow policy permits both fires");

    let _ = std::fs::remove_dir_all(&dir);
}

/// S4b: a lease whose occurrence an agent pane still holds survives the
/// tick and boot sweep and the watchdog's release, however old; once the
/// delivery settles, the sweeps clear it.
#[test]
fn a_lease_whose_occurrence_a_pane_holds_survives_the_sweeps_until_it_settles() {
    use crate::pane::{commands, sessions};
    use k5_agent_link::{Command, DeliverySource, DeliveryState};
    let (dir, db_path) = scratch_db();
    let conn = open_conn(&db_path);
    let project = make_project(&conn, "/tmp/proj-hb-held");
    make_heartbeat(&conn, &project, "held-hb");
    make_heartbeat(&conn, &project, "plain-hb");
    let old = (chrono::Utc::now() - chrono::Duration::hours(1)).to_rfc3339();
    conn.execute("UPDATE workspace_heartbeats SET in_flight_started_at = ?1 WHERE project_id = ?2", params![old, project]).unwrap();
    let now = crate::pane::now_ms();
    sessions::mint_claim_in(&conn, "s-hb-held", now).unwrap();
    let id = crate::pane::origin::Origin::heartbeat_occurrence_id(&project, "held-hb", &old);
    let cmd = Command::Deliver { delivery_id: id.clone(), text: "wake".into(), source: DeliverySource::Heartbeat };
    let q = commands::queue_in(&conn, "s-hb-held", &cmd, now).unwrap();
    assert_eq!(q.state, DeliveryState::Starting);
    assert!(AgentHeartbeat::occurrence_held(&conn, &project, "held-hb", Some(&old)));
    assert!(!AgentHeartbeat::occurrence_held(&conn, &project, "held-hb", Some("2026-01-01T00:00:00+00:00")), "another lease is not held");
    assert!(!AgentHeartbeat::occurrence_held(&conn, &project, "held-hb", None), "no lease, nothing held");
    // A fire meanwhile, under any policy, is refused inside the claim.
    conn.execute("UPDATE workspace_heartbeats SET concurrency_policy = 'allow' WHERE project_id = ?1", params![project]).unwrap();
    assert_eq!(AgentHeartbeat::try_acquire_heartbeat_checked(&conn, &project, "held-hb", LeaseCheck::Manual).unwrap(), LeaseOutcome::Held);
    let kept = AgentHeartbeat::get_by_name(&conn, &project, "held-hb").unwrap().unwrap();
    assert_eq!(kept.in_flight_started_at.as_deref(), Some(old.as_str()), "the claim did not overwrite the held lease");
    assert_eq!(AgentHeartbeat::sweep_stale_leases(&conn, 300).expect("sweep"), 1, "only the plain lease");
    let held = AgentHeartbeat::get_by_name(&conn, &project, "held-hb").unwrap().unwrap();
    assert_eq!(held.in_flight_started_at.as_deref(), Some(old.as_str()), "the held lease is kept");
    assert_eq!(AgentHeartbeat::release_lease_if_stale(&conn, &project, "held-hb", 120).expect("watchdog"), 0, "the watchdog keeps it too");
    let mv = commands::Move::to(DeliveryState::Accepted);
    commands::settle(&conn, commands::Target::Seq { session_id: "s-hb-held", seq: q.seq }, &mv, now + 1).unwrap();
    // Accepted, but the worker has not told the heartbeat yet (a restart's
    // boot sweep runs before the worker's boot pass): still held, so
    // neither sweep releases it.
    assert!(AgentHeartbeat::occurrence_held(&conn, &project, "held-hb", Some(&old)), "accepted, not yet told: held");
    assert_eq!(AgentHeartbeat::sweep_stale_leases(&conn, 300).expect("sweep"), 0, "the boot and tick sweep keep it");
    assert_eq!(AgentHeartbeat::release_lease_if_stale(&conn, &project, "held-hb", 120).expect("watchdog"), 0, "the watchdog keeps it");
    assert!(commands::mark_told(&conn, "s-hb-held", q.seq, DeliveryState::Accepted).unwrap());
    assert!(!AgentHeartbeat::occurrence_held(&conn, &project, "held-hb", Some(&old)), "settled and told");
    assert_eq!(AgentHeartbeat::sweep_stale_leases(&conn, 300).expect("sweep"), 1, "now the sweep clears it");
    let _ = std::fs::remove_dir_all(&dir);
}

/// S4b: a held fire stamped at acceptance takes the lease's start as
/// `last_fired`, so the schedule doesn't drift.
#[test]
fn a_held_fire_is_stamped_with_its_lease_start() {
    let (dir, db_path) = scratch_db();
    let conn = open_conn(&db_path);
    let project = make_project(&conn, "/tmp/proj-hb-stamp");
    make_heartbeat(&conn, &project, "hb");
    let start = (chrono::Utc::now() - chrono::Duration::minutes(7)).to_rfc3339();
    conn.execute(
        "UPDATE workspace_heartbeats SET in_flight_started_at = ?1, consecutive_failures = 2 WHERE project_id = ?2",
        params![start, project],
    )
    .unwrap();
    // Compare-and-set on the occurrence. Another lease's stamp changes
    // nothing; this lease's, once.
    assert_eq!(AgentHeartbeat::stamp_fired_at_lease_start(&conn, &project, "hb", "2026-01-01T00:00:00+00:00", false).unwrap(), None, "not this occurrence");
    assert!(AgentHeartbeat::stamp_fired_at_lease_start(&conn, &project, "hb", &start, false).unwrap().is_some());
    let row = AgentHeartbeat::get_by_name(&conn, &project, "hb").unwrap().unwrap();
    assert_eq!(row.last_fired.as_deref(), Some(start.as_str()), "the lease's start, not now");
    assert!(row.in_flight_started_at.is_none(), "the lease is released");
    assert_eq!(row.consecutive_failures, 0, "a fire resets the count");
    assert_eq!(AgentHeartbeat::stamp_fired_and_release_if_lease(&conn, &project, "hb", &start).unwrap(), None, "the fire path's stamp after the worker's: nothing");
    assert_eq!(AgentHeartbeat::get_by_name(&conn, &project, "hb").unwrap().unwrap().last_fired.as_deref(), Some(start.as_str()), "still the lease's start");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The claim writes the occurrence's marker before anything can carry it;
/// the fire keeps its facts there; the stamp's winner takes them, once; a
/// release forgets them; the boot's sweep removes markers whose lease is
/// gone.
#[test]
fn an_occurrences_marker_goes_to_the_stamps_winner_and_never_outlives_its_lease() {
    let (dir, db_path) = scratch_db();
    let conn = open_conn(&db_path);
    let project = make_project(&conn, "/tmp/proj-hb-marker");
    make_heartbeat(&conn, &project, "hb");
    let markers = |conn: &Connection| -> i64 { conn.query_row("SELECT COUNT(*) FROM pane_held_fires", [], |r| r.get(0)).unwrap() };
    assert_eq!(AgentHeartbeat::try_acquire_heartbeat(&conn, &project, "hb").unwrap(), true);
    let lease = AgentHeartbeat::get_by_name(&conn, &project, "hb").unwrap().unwrap().in_flight_started_at.unwrap();
    assert_eq!(markers(&conn), 1, "the claim marks the occurrence");
    assert_eq!(AgentHeartbeat::note_occurrence_facts(&conn, &project, "hb", &lease, Some("2026-11-25T09:00:00+00:00"), Some("[4,5]")).unwrap(), 1);
    let won = AgentHeartbeat::stamp_fired_at_lease_start(&conn, &project, "hb", &lease, false).unwrap().expect("the winner");
    assert_eq!(won.facts, OccurrenceFacts { catchup_of: Some("2026-11-25T09:00:00+00:00".into()), digest_ids: Some("[4,5]".into()) });
    assert_eq!(markers(&conn), 0, "taken by the winner");
    assert_eq!(AgentHeartbeat::stamp_fired_and_release_if_lease(&conn, &project, "hb", &lease).unwrap(), None, "the loser gets nothing");
    // A release forgets the next occurrence's marker.
    assert!(AgentHeartbeat::try_acquire_heartbeat(&conn, &project, "hb").unwrap());
    assert_eq!(markers(&conn), 1);
    AgentHeartbeat::release_heartbeat_lease(&conn, &project, "hb").unwrap();
    assert_eq!(markers(&conn), 0, "released: forgotten");
    // A marker whose lease is gone (released by a path that kept it) is
    // swept at boot; one whose lease still holds stays.
    assert!(AgentHeartbeat::try_acquire_heartbeat(&conn, &project, "hb").unwrap());
    conn.execute("INSERT INTO pane_held_fires (delivery_id, project_id, name, created_at) VALUES ('k5d:heartbeat:gone:x', ?1, 'hb', 0)", params![project]).unwrap();
    conn.execute("INSERT INTO pane_held_fires (delivery_id, project_id, name, created_at) VALUES ('k5d:heartbeat:deleted:y', ?1, 'no-such-hb', 0)", params![project]).unwrap();
    assert_eq!(AgentHeartbeat::sweep_orphan_occurrences(&conn).unwrap(), 2);
    assert_eq!(markers(&conn), 1, "the live occurrence's marker stays");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A release bound to an occurrence's lease. A stale lease
/// releases nothing and forgets no marker (a later fire keeps both); its
/// own lease is released with its marker, once.
#[test]
fn a_lease_release_bound_to_its_occurrence_leaves_a_later_fire_alone() {
    let (dir, db_path) = scratch_db();
    let conn = open_conn(&db_path);
    let project = make_project(&conn, "/tmp/proj-hb-release-if");
    make_heartbeat(&conn, &project, "hb");
    let markers = |conn: &Connection| -> i64 { conn.query_row("SELECT COUNT(*) FROM pane_held_fires", [], |r| r.get(0)).unwrap() };
    assert!(AgentHeartbeat::try_acquire_heartbeat(&conn, &project, "hb").unwrap());
    let later = AgentHeartbeat::get_by_name(&conn, &project, "hb").unwrap().unwrap().in_flight_started_at.unwrap();
    assert_eq!(markers(&conn), 1);
    let stale = "2026-01-01T00:00:00+00:00";
    assert!(!AgentHeartbeat::release_heartbeat_lease_if(&conn, &project, "hb", stale).unwrap(), "a stale lease releases nothing");
    assert_eq!(AgentHeartbeat::get_by_name(&conn, &project, "hb").unwrap().unwrap().in_flight_started_at.as_deref(), Some(later.as_str()), "the later fire keeps its lease");
    assert_eq!(markers(&conn), 1, "and its marker");
    assert!(AgentHeartbeat::release_heartbeat_lease_if(&conn, &project, "hb", &later).unwrap(), "its own lease: released");
    assert!(AgentHeartbeat::get_by_name(&conn, &project, "hb").unwrap().unwrap().in_flight_started_at.is_none());
    assert_eq!(markers(&conn), 0, "with its marker");
    assert!(!AgentHeartbeat::release_heartbeat_lease_if(&conn, &project, "hb", &later).unwrap(), "a second release: nothing");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Under `allow` two fires each take a lease; each claim
/// answers the lease it wrote, so neither reads the other's back.
#[test]
fn each_claim_under_allow_answers_the_lease_it_wrote() {
    let (dir, db_path) = scratch_db();
    let conn = open_conn(&db_path);
    let project = make_project(&conn, "/tmp/proj-hb-allow-lease");
    make_heartbeat(&conn, &project, "hb");
    conn.execute("UPDATE workspace_heartbeats SET concurrency_policy = 'allow' WHERE project_id = ?1", params![project]).unwrap();
    let (o1, first) = AgentHeartbeat::try_acquire_heartbeat_lease(&conn, &project, "hb", LeaseCheck::Manual).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(5));
    let (o2, second) = AgentHeartbeat::try_acquire_heartbeat_lease(&conn, &project, "hb", LeaseCheck::Manual).unwrap();
    assert_eq!((o1, o2), (LeaseOutcome::Acquired, LeaseOutcome::Acquired));
    let (first, second) = (first.expect("the first lease"), second.expect("the second lease"));
    assert_ne!(first, second, "each fire its own lease");
    assert_eq!(AgentHeartbeat::get_by_name(&conn, &project, "hb").unwrap().unwrap().in_flight_started_at.as_deref(), Some(second.as_str()));
    let _ = std::fs::remove_dir_all(&dir);
}

/// The coalesce is in the stamp's own update. A held heartbeat
/// accepted after its next slot passed gets its anchor in the same
/// compare-and-set; a short hold doesn't; a loser coalesces nothing.
#[test]
fn the_coalesce_is_part_of_the_winning_stamp() {
    let (dir, db_path) = scratch_db();
    let conn = open_conn(&db_path);
    let project = make_project(&conn, "/tmp/proj-hb-coalesce");
    for (name, ago, overdue) in [("long", chrono::Duration::hours(2), true), ("short", chrono::Duration::minutes(10), false)] {
        make_heartbeat(&conn, &project, name);
        let lease = (chrono::Utc::now() - ago).to_rfc3339();
        conn.execute(
            "UPDATE workspace_heartbeats SET in_flight_started_at = ?1, spec_json = '{\"every_seconds\":3600}' WHERE project_id = ?2 AND name = ?3",
            params![lease, project, name],
        )
        .unwrap();
        let won = AgentHeartbeat::stamp_fired_at_lease_start(&conn, &project, name, &lease, true).unwrap().expect("won");
        assert_eq!(won.coalesced, overdue, "{name}");
        let row = AgentHeartbeat::get_by_name(&conn, &project, name).unwrap().unwrap();
        assert_eq!(row.last_fired.as_deref(), Some(lease.as_str()), "{name}: last_fired stays the lease's start");
        assert_eq!(row.schedule_anchor_at.is_some(), overdue, "{name}: the anchor moved in the same update");
        assert_eq!(AgentHeartbeat::stamp_fired_at_lease_start(&conn, &project, name, &lease, true).unwrap(), None, "{name}: once");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The worker's stamp writes its winner's run row in the stamp's own
/// transaction, from the occurrence's facts; a stamp that loses writes
/// none.
#[test]
fn the_workers_stamp_writes_its_run_row_in_the_same_transaction() {
    let (dir, db_path) = scratch_db();
    let conn = open_conn(&db_path);
    let project = make_project(&conn, "/tmp/proj-hb-row");
    make_heartbeat(&conn, &project, "hb");
    assert!(AgentHeartbeat::try_acquire_heartbeat(&conn, &project, "hb").unwrap());
    let lease = AgentHeartbeat::get_by_name(&conn, &project, "hb").unwrap().unwrap().in_flight_started_at.unwrap();
    assert_eq!(AgentHeartbeat::note_occurrence_facts(&conn, &project, "hb", &lease, Some("2026-11-25T09:00:00+00:00"), None).unwrap(), 1);
    let rows = |conn: &Connection| -> Vec<(String, Option<String>)> {
        let mut st = conn.prepare("SELECT decision, reason FROM heartbeat_fires WHERE project_id = ?1 ORDER BY id").unwrap();
        st.query_map([&project], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(|r| r.unwrap()).collect()
    };
    let row = |conn: &Connection, won: &Stamped| -> rusqlite::Result<()> {
        // Inside the transaction: the stamp is already visible here.
        let stamped = AgentHeartbeat::get_by_name(conn, &project, "hb").unwrap().unwrap();
        assert_eq!(stamped.last_fired.as_deref(), Some(lease.as_str()), "the row is written after the stamp, before the commit");
        HeartbeatFire::insert_with_actor(conn, &project, None, Some("hb"), "hourly", "fired_catchup", won.facts.catchup_of.as_deref(), None, None, None, None)?;
        Ok(())
    };
    assert!(AgentHeartbeat::stamp_fired_at_lease_start_with_row(&conn, &project, "hb", &lease, false, &row).unwrap().is_some());
    assert_eq!(rows(&conn), [("fired_catchup".to_owned(), Some("2026-11-25T09:00:00+00:00".to_owned()))], "one row, with the occurrence's facts");
    assert!(AgentHeartbeat::stamp_fired_at_lease_start_with_row(&conn, &project, "hb", &lease, false, &row).unwrap().is_none(), "once");
    assert_eq!(rows(&conn).len(), 1, "a stamp that loses writes no row");
    let _ = std::fs::remove_dir_all(&dir);
}
