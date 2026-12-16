use super::*;
use serde_json::json;

fn origin(code: &str) -> k2_core_origin::HostOrigin {
    use k2_core_origin::HostOrigin as O;
    match code {
        "other" => O::OtherApp { app: "dev.k2.app.daemon".into() },
        "gone" => O::LauncherGone { exe: "/Applications/K2SO.app/x".into() },
        "unknown" => O::Unknown("no_launch_record"),
        #[cfg(unix)]
        "before" => O::BeforeSwitch,
        #[cfg(unix)]
        "same" => O::Same,
        _ => O::NoHost,
    }
}

/// A stale host needs a restart only where it surfaces (macOS, a build that
/// receives the switch); brand k2 and Linux show nothing.
#[test]
fn a_stale_origin_needs_a_restart_only_where_it_surfaces() {
    #[cfg(unix)]
    let stale = ["other", "gone", "before"];
    #[cfg(not(unix))]
    let stale: [&str; 0] = [];
    for code in stale {
        let d = detection_from(&origin(code), Some(7), true);
        assert!(d.needed, "{code}: {d:?}");
        assert_eq!(d.ptyd_pid, Some(7));
        let d = detection_from(&origin(code), Some(7), false);
        assert!(!d.needed, "{code} where it doesn't surface: {d:?}");
    }
    for code in ["unknown", "no_host", "same"] {
        assert!(!detection_from(&origin(code), Some(7), true).needed, "{code}");
    }
    assert_eq!(detection_from(&origin("other"), None, true).detail.as_deref(), Some("dev.k2.app.daemon"));
}

#[test]
fn boot_status_is_untouched_unless_a_restart_is_needed() {
    // This test process has no ptyd: nothing to add.
    let body = json!({"version": "x", "phase": "ready"});
    if !detection().needed {
        assert_eq!(decorate_boot_status(body.clone()), body);
    }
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
fn the_drain_waits_for_turns_to_end_and_no_longer_than_its_limit() {
    let mut left = 3usize;
    let (cut, waited) = drain(Duration::from_secs(5), || {
        left = left.saturating_sub(1);
        left
    }, Duration::from_millis(5));
    assert_eq!(cut, 0, "every turn ended");
    assert!(waited < Duration::from_secs(1), "{waited:?}");
    let (cut, waited) = drain(Duration::from_millis(60), || 2, Duration::from_millis(5));
    assert_eq!(cut, 2, "two turns cut at the limit");
    assert!(waited >= Duration::from_millis(60), "{waited:?}");
    let mut calls = 0;
    let (cut, _) = drain(Duration::ZERO, || {
        calls += 1;
        4
    }, Duration::from_millis(5));
    assert_eq!((cut, calls), (4, 1), "no drain: one look, then on");
}

#[test]
fn the_post_body_is_checked() {
    assert_eq!(parse_post(b"").ok(), Some((DRAIN_DEFAULT_SECS, false)));
    assert_eq!(parse_post(b"{}").ok(), Some((DRAIN_DEFAULT_SECS, false)));
    assert_eq!(parse_post(br#"{"drainSeconds": 0, "anyway": true}"#).ok(), Some((0, true)));
    assert_eq!(parse_post(br#"{"drainSeconds": 90}"#).ok(), Some((90, false)));
    for bad in [&br#"{"drainSeconds": 91}"#[..], br#"{"drainSeconds": -1}"#, br#"{"drainSeconds": "5"}"#, br#"{"anyway": "yes"}"#, b"nope"] {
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
    // A passport is refused before the body is read or anything starts.
    let r = handle(Caller::Shell { project_id: "p".into() }, true, br#"{"anyway": true}"#, &HashMap::new());
    assert_eq!(r.status, "403 Forbidden");
    assert!(last_run().is_none(), "nothing started");
}

#[test]
fn a_restart_that_isnt_needed_is_refused_unless_asked_anyway() {
    // This test process has no ptyd, so the host is never stale here.
    let r = handle(Caller::Owner, true, br#"{"drainSeconds": 0}"#, &HashMap::new());
    assert_eq!(r.status, "409 Conflict", "{}", r.body);
    let v: Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(v["error"]["code"], "not_needed");
    let r = handle(Caller::Owner, false, b"", &HashMap::new());
    assert_eq!(r.status, "200 OK");
    let v: Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(v["restartNeeded"], false);
    assert_eq!(v["running"], false);
    assert!(v.get("agentsAccessibility").is_some(), "{v}");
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

static RUN_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// P1-3: a restart that panics still ends its run (failed), so the next
/// one may start; it never sits at "running" for good.
#[cfg(unix)]
#[test]
fn a_restart_that_panics_still_ends_its_run() {
    let _g = RUN_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    reset_run_for_tests();
    start_with(0, "owner".into(), |_| panic!("boom in the restart")).expect("started");
    let t = Instant::now();
    while !last_run().is_some_and(|r| r.finished_ms.is_some()) {
        assert!(t.elapsed() < Duration::from_secs(5), "the run never ended: {:?}", last_run());
        std::thread::sleep(Duration::from_millis(20));
    }
    let r = last_run().unwrap();
    assert_eq!(r.state, "failed", "{r:?}");
    assert!(r.error.as_deref().unwrap_or("").contains("boom in the restart"), "{r:?}");
    start_with(0, "owner".into(), |_| Ok(())).expect("a new restart may start");
    let t = Instant::now();
    while !last_run().is_some_and(|r| r.finished_ms.is_some()) {
        assert!(t.elapsed() < Duration::from_secs(5), "{:?}", last_run());
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(last_run().unwrap().state, "done");
    reset_run_for_tests();
}
