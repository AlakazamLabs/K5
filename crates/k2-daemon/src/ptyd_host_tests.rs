//! The route and the run's rules, on a stand-in host (`Fake`): no test here
//! reads or touches this machine's daemon, ptyd or home (review P0-1). The
//! live paths refuse any home that isn't a test's under `cfg(test)`
//! (`live_home_ok`), and the test that pins that runs first.

use super::*;
use serde_json::json;
use std::cell::RefCell;

/// Tests that use the process-wide run (`RUN`) take this. The env lock comes
/// first, as for every module lock (`k2_core::test_env::serial`): a test
/// that held this one and then asked for the env lock (the update jobs'
/// guard does) waited for ever on one that held them the other way round.
static RUN_LOCK: Mutex<()> = Mutex::new(());

pub(crate) fn run_guard() -> k2_core::test_env::SerialGuard {
    k2_core::test_env::serial(&RUN_LOCK)
}

/// While another test holds the env lock, a test that asks for the run guard
/// waits without holding the run lock, so the two can't block each other.
#[test]
fn the_run_guard_takes_the_env_lock_first() {
    let env = k2_core::test_env::lock();
    let (asking, asked) = std::sync::mpsc::channel();
    let t = std::thread::spawn(move || {
        asking.send(()).unwrap();
        drop(run_guard());
    });
    asked.recv_timeout(Duration::from_secs(5)).expect("the thread started");
    std::thread::sleep(Duration::from_millis(200));
    let free = !matches!(RUN_LOCK.try_lock(), Err(std::sync::TryLockError::WouldBlock));
    assert!(!t.is_finished(), "it waits for the env lock");
    drop(env);
    t.join().expect("then it gets both");
    assert!(free, "the run lock was held while waiting for the env lock");
}

/// A stand-in daemon: what it detects, whether it's busy, and the starts
/// and audit lines the route asked for.
struct Fake {
    detection: Detection,
    busy: Option<&'static str>,
    start: Result<(), &'static str>,
    started: RefCell<Vec<(u64, String)>>,
    audited: RefCell<Vec<String>>,
}

impl Fake {
    fn new(origin: &'static str, needed: bool) -> Fake {
        Fake {
            detection: Detection { origin, needed, ptyd_pid: Some(42), detail: None },
            busy: None,
            start: Ok(()),
            started: RefCell::new(Vec::new()),
            audited: RefCell::new(Vec::new()),
        }
    }
}

impl Host for Fake {
    fn detect(&self) -> Detection {
        self.detection.clone()
    }
    fn accessibility(&self) -> Option<bool> {
        Some(false)
    }
    fn last_run(&self) -> Option<Run> {
        None
    }
    fn busy(&self) -> Option<&'static str> {
        self.busy
    }
    fn start(&self, drain_secs: u64, by: String) -> Result<Run, &'static str> {
        self.start?;
        self.started.borrow_mut().push((drain_secs, by.clone()));
        Ok(Run { state: "draining".into(), by, ..Run::default() })
    }
    fn audit(&self, _by: &str, outcome: String, _ingress: &str) {
        self.audited.borrow_mut().push(outcome);
    }
}

fn post(host: &Fake, caller: Caller, body: &[u8]) -> (CliResponse, Value) {
    let r = handle_with(host, caller, true, body, &HashMap::new(), "test");
    let v: Value = serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("{e}: {}", r.body));
    (r, v)
}

/// The guard: a live path in a unit test refuses any home that isn't a
/// test's, and a test's is one under the temp dir.
#[test]
fn unit_tests_never_reach_a_home_that_isnt_a_tests() {
    let _env = k2_core::test_env::lock();
    let _run = run_guard();
    assert!(!is_test_home(std::path::Path::new("/Users/someone/.k5")));
    assert!(!is_test_home(std::path::Path::new("/home/someone/.k2")));
    assert!(is_test_home(&std::env::temp_dir().join("k2-unit").join(".k5")));
    assert!(is_test_home(std::path::Path::new("/tmp/k2hr-1/.k5")));
    // Two different test roots: refused (the cached ptyd home is another
    // test's), and a sentinel outside the temp dir on either side.
    let a = std::env::temp_dir().join(format!("k2-root-a-{}", std::process::id())).join(".k5");
    let b = std::env::temp_dir().join(format!("k2-root-b-{}", std::process::id())).join(".k5");
    let sentinel = std::path::Path::new("/Users/someone/.k5");
    assert!(test_homes_ok(&a, &a).is_ok());
    assert!(test_homes_ok(&a, &b).unwrap_err().contains("another home"));
    assert!(test_homes_ok(sentinel, &a).is_err());
    assert!(test_homes_ok(&a, sentinel).unwrap_err().contains("ptyd home"));
    // Whatever this process's home is, a live start acts only on a test's.
    let home = k2_core::paths::k2_home();
    if !is_test_home(&home) {
        assert_eq!(start(0, "owner".into()).unwrap_err(), "not_a_test_home", "{}", home.display());
        assert_eq!(detect_now().origin, "unknown", "a home that isn't a test's is never read");
        #[cfg(unix)]
        assert!(restart(Duration::ZERO).unwrap_err().contains("isn't a test's"));
    }
}

/// A stale host needs a restart only where it surfaces (macOS, a build that
/// receives the switch); brand k2 and Linux show nothing. A moved launcher
/// is this app's still: never stale.
#[cfg(unix)]
#[test]
fn a_stale_origin_needs_a_restart_only_where_it_surfaces() {
    use k2_core_origin::HostOrigin as O;
    for o in [O::OtherApp { app: "dev.k2.app.daemon".into() }, O::BeforeSwitch] {
        let d = detection_from(&o, Some(7), true);
        assert!(d.needed, "{o:?}: {d:?}");
        assert_eq!(d.ptyd_pid, Some(7));
        assert!(!detection_from(&o, Some(7), false).needed, "{o:?} where it doesn't surface");
    }
    for o in [O::LauncherGone { exe: "/Applications/K5.app/x".into() }, O::Unknown("no_launch_record"), O::NoHost, O::Same] {
        assert!(!detection_from(&o, Some(7), true).needed, "{o:?}");
    }
    assert_eq!(detection_from(&O::OtherApp { app: "dev.k2.app.daemon".into() }, None, true).detail.as_deref(), Some("dev.k2.app.daemon"));
}

#[test]
fn boot_status_gains_ptyd_host_only_when_a_restart_is_needed() {
    let body = json!({"version": "x", "phase": "ready"});
    let not = Detection { origin: "same_app", needed: false, ptyd_pid: Some(1), detail: None };
    assert_eq!(decorate_with(body.clone(), &not), body, "unchanged");
    let needed = Detection { origin: "before_switch", needed: true, ptyd_pid: Some(1), detail: None };
    let out = decorate_with(body, &needed);
    assert_eq!(out["ptydHost"], json!({"restartNeeded": true, "origin": "before_switch"}));
}

#[test]
fn only_main_agents_are_resumed_and_heartbeats_never() {
    assert_eq!(canonical_of(&json!({"canonical": true, "workspace_uuid": "p1", "key": "p1"})), Some("p1".into()));
    assert_eq!(canonical_of(&json!({"canonical": true, "key": "p2"})), Some("p2".into()), "the key is the project id");
    assert_eq!(canonical_of(&json!({"canonical": false, "workspace_uuid": "p1"})), None, "another tab");
    assert_eq!(canonical_of(&json!({"canonical": true, "hb_terminal": true, "workspace_uuid": "p1"})), None, "a heartbeat fires on its own");
    assert_eq!(canonical_of(&json!({})), None, "an old ptyd's meta");
    assert_eq!(canonical_of(&json!({"canonical": true, "workspace_uuid": ""})), None);
    let running = vec![
        Running { sid: "a".into(), canonical_of: Some("p1".into()) },
        Running { sid: "b".into(), canonical_of: None },
        Running { sid: "c".into(), canonical_of: Some("p2".into()) },
        Running { sid: "d".into(), canonical_of: Some("p1".into()) },
    ];
    assert_eq!(to_resume(&running), vec!["p1".to_string(), "p2".to_string()]);
}

#[test]
fn the_drain_waits_for_turns_to_end_no_longer_than_its_limit_and_stops_when_told() {
    let mut left = 3usize;
    let (cut, waited, gave_up) = drain(Duration::from_secs(5), || {
        left = left.saturating_sub(1);
        left
    }, || false, Duration::from_millis(5));
    assert_eq!((cut, gave_up), (0, false), "every turn ended");
    assert!(waited < Duration::from_secs(1), "{waited:?}");
    let (cut, waited, gave_up) = drain(Duration::from_millis(60), || 2, || false, Duration::from_millis(5));
    assert_eq!((cut, gave_up), (2, false), "two turns cut at the limit");
    assert!(waited >= Duration::from_millis(60), "{waited:?}");
    let mut calls = 0;
    let (cut, _, _) = drain(Duration::ZERO, || {
        calls += 1;
        4
    }, || false, Duration::from_millis(5));
    assert_eq!((cut, calls), (4, 1), "no drain: one look, then on");
    let mut looks = 0;
    let (_, waited, gave_up) = drain(Duration::from_secs(30), || 1, || {
        looks += 1;
        looks > 2
    }, Duration::from_millis(5));
    assert!(gave_up, "a daemon that starts to leave ends the drain");
    assert!(waited < Duration::from_secs(1), "{waited:?}");
}

#[test]
fn mid_turn_is_working_or_waiting_and_never_an_idle_scheduled_agent() {
    assert!(mid_turn("working"));
    assert!(mid_turn("waiting"), "paused at a person's prompt, mid-turn");
    assert!(!mid_turn("monitoring"), "an idle scheduled agent");
    assert!(!mid_turn("idle"));
    assert!(!mid_turn("unverifiable"));
}

#[test]
fn the_post_body_is_an_object_and_checked() {
    assert_eq!(parse_post(b"").ok(), Some((DRAIN_DEFAULT_SECS, false)));
    assert_eq!(parse_post(b"{}").ok(), Some((DRAIN_DEFAULT_SECS, false)));
    assert_eq!(parse_post(br#"{"drainSeconds": 0, "anyway": true}"#).ok(), Some((0, true)));
    assert_eq!(parse_post(br#"{"drainSeconds": 90}"#).ok(), Some((90, false)));
    for bad in [&br#"{"drainSeconds": 91}"#[..], br#"{"drainSeconds": -1}"#, br#"{"drainSeconds": "5"}"#, br#"{"anyway": "yes"}"#, b"nope", b"[]", b"123", b"true", b"null"] {
        let r = parse_post(bad).expect_err(&String::from_utf8_lossy(bad));
        assert_eq!(r.status, "400 Bad Request", "{}", String::from_utf8_lossy(bad));
    }
}

#[test]
fn only_a_person_may_and_never_a_passport() {
    assert_eq!(person(&Caller::Owner).ok().as_deref(), Some("owner"));
    let r = person(&Caller::Invalid).expect_err("invalid");
    assert_eq!(r.status, "401 Unauthorized");
    for c in [Caller::Shell { project_id: "p".into() }, Caller::WrongCredential] {
        let r = person(&c).expect_err("a passport");
        assert_eq!(r.status, "403 Forbidden");
        let v: Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(v["error"]["code"], "owner_only");
        assert!(v["error"]["hint"].as_str().unwrap().contains("host-restart"), "{v}");
    }
    let host = Fake::new("before_switch", true);
    let (r, _) = post(&host, Caller::Shell { project_id: "p".into() }, br#"{"anyway": true}"#);
    assert_eq!(r.status, "403 Forbidden");
    let r = handle_with(&host, Caller::Shell { project_id: "p".into() }, false, b"", &HashMap::new(), "test");
    assert_eq!(r.status, "403 Forbidden", "a passport doesn't read it either");
    assert!(host.started.borrow().is_empty(), "nothing started");
}

#[test]
fn a_restart_that_isnt_needed_is_refused_unless_asked_anyway() {
    let host = Fake::new("same_app", false);
    let (r, v) = post(&host, Caller::Owner, br#"{"drainSeconds": 0}"#);
    assert_eq!(r.status, "409 Conflict", "{v}");
    assert_eq!(v["error"]["code"], "not_needed");
    assert!(host.started.borrow().is_empty());
    let (r, v) = post(&host, Caller::Owner, br#"{"drainSeconds": 5, "anyway": true}"#);
    assert_eq!(r.status, "202 Accepted", "{v}");
    assert_eq!(v["drainSeconds"], 5);
    assert_eq!(*host.started.borrow(), vec![(5, "owner".to_string())]);
    assert_eq!(host.audited.borrow().len(), 1, "audited once, after it started");
    let r = handle_with(&host, Caller::Owner, false, b"", &HashMap::new(), "test");
    let v: Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!((r.status, v["restartNeeded"].clone(), v["running"].clone(), v["agentsAccessibility"].clone()), ("200 OK", json!(false), json!(false), json!(false)));
}

#[test]
fn a_needed_restart_starts_and_a_refused_one_is_not_audited() {
    let host = Fake::new("before_switch", true);
    let (r, _) = post(&host, Caller::Owner, b"");
    assert_eq!(r.status, "202 Accepted");
    assert_eq!(*host.started.borrow(), vec![(DRAIN_DEFAULT_SECS, "owner".to_string())]);
    let mut running = Fake::new("before_switch", true);
    running.start = Err("already_running");
    let (r, v) = post(&running, Caller::Owner, b"");
    assert_eq!((r.status, v["error"]["code"].clone()), ("409 Conflict", json!("already_running")));
    assert!(running.audited.borrow().is_empty(), "nothing started, nothing audited");
}

/// Review P1-1: never across a stop, a restart, a hand-off or an update.
#[test]
fn a_busy_daemon_refuses_a_host_restart() {
    let mut host = Fake::new("before_switch", true);
    host.busy = Some("an update is being applied");
    let (r, v) = post(&host, Caller::Owner, br#"{"anyway": true}"#);
    assert_eq!((r.status, v["error"]["code"].clone()), ("409 Conflict", json!("daemon_busy")));
    assert!(v["error"]["hint"].as_str().unwrap().starts_with("an update is being applied"));
    assert!(host.started.borrow().is_empty());
}

#[test]
fn the_status_names_the_run() {
    let d = Detection { origin: "before_switch", needed: true, ptyd_pid: Some(9), detail: None };
    let run = Run { state: "draining".into(), started_ms: 1, ..Run::default() };
    let v = status_body(&d, Some(false), Some(&run));
    assert_eq!(v["restartNeeded"], true);
    assert_eq!(v["origin"], "before_switch");
    assert_eq!(v["agentsAccessibility"], false);
    assert_eq!(v["running"], true);
    assert_eq!(v["run"]["state"], "draining");
    let done = Run { finished_ms: Some(2), state: "done".into(), ..run };
    assert_eq!(status_body(&d, None, Some(&done))["running"], false);
    assert!(status_body(&d, None, None)["agentsAccessibility"].is_null());
}

/// Review P1-1: the record says how far a restart got; the boot sweep resumes
/// the main agents of an unfinished one that aren't back, if it's recent.
#[test]
fn the_boot_sweep_finishes_only_a_recent_unfinished_restart() {
    let rec = Record { phase: "starting".into(), updated_ms: 1_000_000, resume: vec!["p1".into(), "p2".into()], resumed: vec!["p1".into()], ..Record::default() };
    assert_eq!(sweep_plan(&rec, 1_000_500), vec!["p2".to_string()]);
    assert!(sweep_plan(&Record { phase: "done".into(), ..rec.clone() }, 1_000_500).is_empty(), "finished");
    assert!(sweep_plan(&Record { phase: "failed".into(), ..rec.clone() }, 1_000_500).is_empty(), "failed is finished too");
    assert!(sweep_plan(&rec, 1_000_000 + SWEEP_MAX_AGE_MS + 1).is_empty(), "too old");
    for phase in ["stopping", "starting", "resuming"] {
        assert!(Record { phase: phase.into(), ..Record::default() }.unfinished(), "{phase}");
    }
}

#[cfg(unix)]
#[test]
fn the_record_round_trips() {
    let home = std::env::temp_dir().join(format!("k2-hr-record-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    assert_eq!(read_record(&home), None);
    let rec = Record { phase: "resuming".into(), started_ms: 1, updated_ms: 2, old_ptyd_pid: Some(3), old_boot_id: "b".into(), resume: vec!["p".into()], resumed: vec![], error: None };
    write_record(&home, &rec).unwrap();
    assert_eq!(read_record(&home), Some(rec));
    let _ = std::fs::remove_dir_all(&home);
}

/// A daemon that leaves waits for a boot sweep as for a restart: it would
/// start an agent after the shutdown ended the others.
#[test]
fn a_leaving_daemon_waits_for_the_boot_sweep() {
    let _g = run_guard();
    reset_run_for_tests();
    assert!(wait_for_own_work(Duration::ZERO), "nothing under way");
    SWEEPING.store(true, Ordering::Release);
    let in_time = !wait_for_own_work(Duration::from_millis(120));
    let t = Instant::now();
    let sweep = std::thread::spawn(|| {
        std::thread::sleep(Duration::from_millis(200));
        SWEEPING.store(false, Ordering::Release);
    });
    let ended = wait_for_own_work(Duration::from_secs(5));
    let waited = t.elapsed();
    sweep.join().unwrap();
    assert!(in_time, "a sweep that goes on is left behind at the limit");
    assert!(ended && waited >= Duration::from_millis(190), "waited {waited:?}");
}

fn wait_finished() -> Run {
    let t = Instant::now();
    loop {
        if let Some(r) = last_run().filter(|r| r.finished_ms.is_some()) {
            return r;
        }
        assert!(t.elapsed() < Duration::from_secs(5), "the run never ended: {:?}", last_run());
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Review P1-3: a restart that panics still ends its run (failed), so the
/// next one may start; it never sits at "running" for good.
#[cfg(unix)]
#[test]
fn a_restart_that_panics_still_ends_its_run() {
    let _g = run_guard();
    reset_run_for_tests();
    start_checked(0, "owner".into(), || None, |_| panic!("boom in the restart")).expect("started");
    let r = wait_finished();
    assert_eq!(r.state, "failed", "{r:?}");
    assert!(r.error.as_deref().unwrap_or("").contains("boom in the restart"), "{r:?}");
    assert!(!restart_running(), "nothing left running");
    start_checked(0, "owner".into(), || None, |_| Ok(())).expect("a new restart may start");
    assert_eq!(wait_finished().state, "done");
    reset_run_for_tests();
}

/// Review P2: the gate is taken before the POST answers (spawns wait from
/// then on), and one run at a time.
#[cfg(unix)]
#[test]
fn the_gate_is_held_from_the_answer_and_one_run_at_a_time() {
    let _g = run_guard();
    reset_run_for_tests();
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    start_checked(0, "owner".into(), || None, move |_| {
        let _ = rx.recv_timeout(Duration::from_secs(5));
        Ok(())
    })
    .expect("started");
    assert!(k2_core::terminal::ptyd::host_restarting(), "spawns wait from the moment it answers");
    assert!(restart_running());
    assert_eq!(start_checked(0, "owner".into(), || None, |_| Ok(())).unwrap_err(), "already_running");
    tx.send(()).unwrap();
    assert_eq!(wait_finished().state, "done");
    let t = Instant::now();
    while k2_core::terminal::ptyd::host_restarting() {
        assert!(t.elapsed() < Duration::from_secs(5), "the gate is let go");
        std::thread::sleep(Duration::from_millis(10));
    }
    reset_run_for_tests();
}

/// An update apply and a hand-off are refused while a restart runs.
#[cfg(unix)]
#[test]
fn an_update_is_refused_while_a_restart_runs() {
    let _g = run_guard();
    reset_run_for_tests();
    assert!(busy_refusal("installing the update").is_none());
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    start_checked(0, "owner".into(), || None, move |_| {
        let _ = rx.recv_timeout(Duration::from_secs(5));
        Ok(())
    })
    .expect("started");
    let r = busy_refusal("installing the update").expect("refused");
    assert_eq!(r.status, "409 Conflict");
    tx.send(()).unwrap();
    wait_finished();
    reset_run_for_tests();
}

/// The Mac's update (an app-bundle install, the desktop app's own updater)
/// is refused while a restart runs, with no job made; after it, the same
/// call starts one. It never comes through `handle_apply`, so it has its
/// own check.
#[cfg(unix)]
#[test]
fn an_app_bundles_update_is_refused_while_a_restart_runs() {
    use crate::update_routes::{clear_jobs_for_test, handle_start_on, jobs};
    let _g = run_guard();
    let _jobs = clear_jobs_for_test();
    reset_run_for_tests();
    // No version named: the app's own updater decides (a named one also has
    // to be this product's).
    let body = b"{}";
    let made = || jobs().lock().unwrap_or_else(|e| e.into_inner()).len();
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    start_checked(0, "owner".into(), || None, move |_| {
        let _ = rx.recv_timeout(Duration::from_secs(5));
        Ok(())
    })
    .expect("started");
    let r = handle_start_on("bundled-app", body, None, true, None);
    assert_eq!(r.status, "409 Conflict", "{}", r.body);
    assert!(r.body.contains("host_restart_running"), "{}", r.body);
    assert_eq!(made(), 0, "no update job was made");
    tx.send(()).unwrap();
    assert_eq!(wait_finished().state, "done");
    let r = handle_start_on("bundled-app", body, None, true, None);
    assert!(r.status.starts_with("200"), "after the restart it starts: {} {}", r.status, r.body);
    assert_eq!(made(), 1);
    reset_run_for_tests();
}

/// The other order: the Mac's update started first. While the app gets it
/// ready (downloading, checking, staged) a host restart is refused, saying
/// why; once the app has installed it, or the update failed, or an hour has
/// gone by without its install, a host restart starts again.
#[cfg(unix)]
#[test]
fn a_restart_waits_while_the_app_gets_its_update_ready() {
    use crate::update_routes::{clear_jobs_for_test, get_job, handle_app_update_progress, handle_start_on, update_job, Phase, APP_UPDATE_HOLDS_MS};
    let _g = run_guard();
    let _jobs = clear_jobs_for_test();
    reset_run_for_tests();
    let _app = crate::events::DesktopAppPresence::mark();
    let (tx, _rx) = tokio::sync::broadcast::channel::<crate::events::WireEvent>(4);
    let r = handle_start_on("bundled-app", b"{}", Some(std::sync::Arc::new(tx)), true, None);
    assert!(r.status.starts_with("200"), "{} {}", r.status, r.body);
    let id = serde_json::from_str::<serde_json::Value>(&r.body).expect("json")["job_id"].as_str().expect("job").to_string();
    assert_eq!(get_job(&id).expect("job").phase, Phase::Downloading);
    let refused = |why: &str| {
        assert_eq!(daemon_busy(), Some("the app is getting an update ready to install"), "{why}");
        assert_eq!(start_checked(0, "owner".into(), daemon_busy, |_| Ok(())).unwrap_err(), "daemon_busy", "{why}");
        assert!(last_run().is_none(), "{why}: nothing claimed");
    };
    refused("downloading");
    for phase in ["verifying", "staged"] {
        let r = handle_app_update_progress(format!(r#"{{"job_id":"{id}","phase":"{phase}"}}"#).as_bytes());
        assert!(r.status.starts_with("200"), "{}", r.body);
        refused(phase);
    }
    // A job the app never finishes holds nothing up after an hour.
    update_job(&id, |j| j.started_at_ms -= APP_UPDATE_HOLDS_MS);
    assert_eq!(daemon_busy(), None, "an hour without its install");
    update_job(&id, |j| j.started_at_ms += APP_UPDATE_HOLDS_MS);
    refused("staged again");
    // Installing (set here: the app's own report of it is kept on disk for
    // the next daemon): still refused, as an update being applied.
    update_job(&id, |j| j.phase = Phase::Applying);
    assert_eq!(daemon_busy(), Some("an update is being applied"));
    // Installed: a restart starts.
    let r = handle_app_update_progress(format!(r#"{{"job_id":"{id}","phase":"done"}}"#).as_bytes());
    assert!(r.status.starts_with("200"), "{}", r.body);
    assert_eq!(daemon_busy(), None);
    start_checked(0, "owner".into(), daemon_busy, |_| Ok(())).expect("a restart starts after the install");
    assert_eq!(wait_finished().state, "done");
    reset_run_for_tests();
}

/// Second review P1: the busy check and the claim are one step; a busy daemon
/// starts no run.
#[cfg(unix)]
#[test]
fn a_busy_daemon_starts_no_run() {
    let _g = run_guard();
    reset_run_for_tests();
    assert_eq!(start_checked(0, "owner".into(), || Some("an update is being applied"), |_| Ok(())).unwrap_err(), "daemon_busy");
    assert!(last_run().is_none(), "nothing claimed");
    assert!(!k2_core::terminal::ptyd::host_restarting());
}
