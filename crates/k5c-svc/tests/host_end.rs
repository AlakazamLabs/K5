//! Who pays when a VM ends without its command's exit: the run, unless root
//! says the host ended the VM, soon enough that no guest can have brought
//! that answer about.
#![cfg(unix)]

mod common;

use std::time::{Duration, Instant};

use common::*;
use k2_node::admin::jobs::UnitStatus;
use serde_json::{json, Value};

/// Outcome, reason, billed seconds.
fn end(t: &Test, argv: &[&str]) -> (String, String, u64) {
    let e = t.api.ended(&t.api.run(argv));
    let s = |k: &str| e[k].as_str().unwrap_or("-").to_string();
    (s("outcome"), s("reason"), e["billed_secs"].as_u64().unwrap())
}

fn is(reason: &str, billed: u64) -> (String, String, u64) {
    ("failed".into(), reason.into(), billed)
}

#[test]
fn a_vm_the_host_ended_is_not_billed_and_one_a_guest_can_end_is() {
    let t = start("host-end", 4, "[prices]\ns = 3600", quick());
    let failed = |result: &str, code: i32, status: i32| unit("failed", "failed", result, code, status);
    for (what, u, reason, billed) in [
        ("powered off", unit("active", "exited", "success", 1, 0), "guest_lost", 60),
        ("closed its stream and went on", unit("active", "running", "success", 0, 0), "guest_lost", 60),
        ("root's time limit", failed("timeout", 1, 0), "host_fault", 0),
        ("killed", failed("signal", 2, 9), "host_fault", 0),
        ("stopped by a signal", failed("signal", 2, 15), "host_fault", 0),
        ("gone, no end kept", UnitStatus::default(), "host_fault", 0),
        ("being stopped, its VMM still there", unit("deactivating", "stop-sigterm", "success", 0, 0), "host_fault", 0),
        ("out of memory", failed("oom-kill", 2, 9), "vm_out_of_memory", 60),
        ("out of memory, named a signal", UnitStatus { oom_kills: 1, ..failed("signal", 2, 9) }, "vm_out_of_memory", 60),
        ("the VMM gave up", failed("exit-code", 1, 1), "vm_crashed", 60),
        ("the VMM crashed", failed("signal", 2, 11), "vm_crashed", 60),
        ("a core dump", failed("core-dump", 3, 6), "vm_crashed", 60),
    ] {
        t.root.st().unit = u;
        assert_eq!(end(&t, &["die"]), is(reason, billed), "{what}");
    }
    let bill = t.api.get("/v1/usage").json();
    assert_eq!((&bill["runs"], &bill["cost_microusd"]), (&json!(7), &json!(420)), "the ledger too");
    let runs = t.api.get("/v1/runs").json();
    let free: Vec<&Value> = runs["runs"].as_array().unwrap().iter().filter(|r| r["reason"] == "host_fault").collect();
    assert!(free.len() == 5 && free.iter().all(|r| r["ready_at"].is_i64() && r["message"].as_str().is_some_and(|m| m.contains("host"))), "{free:?}");
}

/// Start `argv` with a time limit of `secs`.
fn limited(t: &Test, argv: &[&str], secs: u64) -> String {
    let r = t.api.post(&json!({ "argv": argv, "size": "s", "timeout_secs": secs }));
    assert_eq!(r.status, 201, "{r:?}");
    r.json()["id"].as_str().unwrap().to_string()
}

/// Its outcome, reason and billed seconds.
fn how(e: &Value) -> (&str, &str, u64) {
    (e["outcome"].as_str().unwrap(), e["reason"].as_str().unwrap_or("-"), e["billed_secs"].as_u64().unwrap())
}

/// A guest that doesn't end at its time limit is ended for it by someone,
/// and that may be root's own limit. A run that had its whole time is its
/// timeout, whatever the unit says; the same end before that is the host's.
#[test]
fn a_run_that_had_its_whole_time_is_its_timeout_whoever_ends_it() {
    let mut tune = quick();
    tune.grace = Duration::from_secs(8);
    let t = start("host-full", 2, "[prices]\ns = 3600", tune);
    for (what, u) in [
        ("root's time limit", unit("failed", "failed", "timeout", 1, 0)),
        ("root's time limit, its VMM still there", unit("deactivating", "stop-sigterm", "timeout", 0, 0)),
        ("killed", unit("failed", "failed", "signal", 2, 9)),
        ("gone, no end kept", UnitStatus::default()),
    ] {
        t.root.st().unit = u;
        let (whole, part) = (limited(&t, &["dieafter", "1600"], 1), limited(&t, &["dieafter", "300"], 1));
        assert_eq!(how(&t.api.ended(&part)), ("failed", "host_fault", 0), "{what}, before the time was up");
        assert_eq!(how(&t.api.ended(&whole)), ("timeout", "-", 60), "{what}, after it");
    }
    // The kill switch the same.
    let id = limited(&t, &["hang"], 1);
    t.api.until_state(&id, "running");
    std::thread::sleep(Duration::from_millis(1600));
    k5c_svc::kill::write(&t.dir, k5c_svc::kill::State::ClosedNow).unwrap();
    assert_eq!(how(&t.api.ended(&id)), ("timeout", "-", 60), "closed after its time");
}

/// And so is a restart.
#[test]
fn a_restart_after_a_run_had_its_whole_time_leaves_it_its_timeout() {
    let t = start_on("host-restart", 1, "", quick(), |cfg| {
        left_running(cfg, "r_00000000000000aa", 100).heartbeat(&[("r_00000000000000aa".into(), 100_000)]).unwrap();
        left_running(cfg, "r_00000000000000bb", 100).heartbeat(&[("r_00000000000000bb".into(), 99_999)]).unwrap();
    });
    let of = |id: &str| {
        let row = |x: &rusqlite::Transaction| x.query_row("SELECT outcome, coalesce(reason, '-'), billed_secs FROM ledger WHERE kind = 'end' AND run_id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)));
        t.svc.store.raw(row).unwrap()
    };
    assert_eq!(of("r_00000000000000aa"), ("timeout".to_string(), "-".to_string(), 100));
    assert_eq!(of("r_00000000000000bb"), ("failed".to_string(), "service_restarted".to_string(), 0));
}

/// The boot and time limits hold while the database is locked and the
/// heartbeat waits for it, with a guest that does nothing for itself (its
/// PID 1 frozen): they come long before the session's own last resort.
#[test]
fn the_time_limits_don_t_wait_for_the_database() {
    let t = start("host-frozen", 2, "", quick());
    for (guest, want) in [("hang", ("timeout", "-", 60)), ("mute", ("failed", "no_boot", 0))] {
        t.root.st().ops.clear();
        let id = limited(&t, &[guest], 1);
        t.until("root started its VM", |s| s.ops.iter().any(|o| o.starts_with("VmStart")));
        if guest == "hang" {
            t.api.until_state(&id, "running");
        }
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        std::thread::scope(|s| {
            let svc = &t.svc;
            s.spawn(move || {
                let hold = |_: &rusqlite::Transaction| {
                    let _ = rx.recv_timeout(Duration::from_secs(25));
                    Ok(())
                };
                svc.store.raw(hold).unwrap();
            });
            let began = Instant::now();
            t.until("the VM is stopped", |s| s.ops.iter().any(|o| o.starts_with("VmStop")));
            let took = began.elapsed();
            tx.send(()).unwrap();
            assert!(took < Duration::from_secs(4), "{guest}: {took:?}");
        });
        assert_eq!(how(&t.api.ended(&id)), want, "{guest}");
        t.until("released", |s| s.vms.is_empty());
    }
}

/// Root is asked before its VM is stopped, and only when the guest said
/// nothing.
#[test]
fn root_is_asked_only_when_the_guest_said_nothing_and_before_the_stop() {
    let t = start("host-ask", 4, "", quick());
    t.root.st().unit = UnitStatus::default();
    for (argv, outcome, reason) in [
        (vec!["exit", "0"], "exit", "-"),
        (vec!["badsource"], "failed", "source_bad"),
        (vec!["garbage"], "failed", "guest_protocol"),
        (vec!["noready"], "failed", "guest_lost"),
    ] {
        let e = end(&t, &argv);
        assert_eq!((e.0.as_str(), e.1.as_str()), (outcome, reason), "{argv:?}");
    }
    let id = t.api.run(&["hang"]);
    t.api.until_state(&id, "running");
    t.api.call("POST", &format!("/v1/runs/{id}/cancel"), b"");
    assert_eq!(t.api.ended(&id)["outcome"], "cancelled");
    t.until("released", |s| s.vms.is_empty());
    assert!(!t.root.st().ops.iter().any(|o| o.starts_with("VmStatus")), "{:?}", t.root.st().ops);

    t.root.st().ops.clear();
    assert_eq!(end(&t, &["die"]), is("host_fault", 0));
    t.until("released", |s| s.vms.is_empty());
    let ops: Vec<String> = t.root.st().ops.iter().map(|o| o.split(' ').next().unwrap().to_string()).collect();
    assert_eq!(ops, ["VmStart", "VmStatus", "VmStop", "VmRelease"]);
}

/// Without a clear answer in time the run is billed: later, the unit may
/// show root's own stop of a guest that went on.
#[test]
fn an_answer_that_comes_late_or_not_at_all_is_not_the_host_s() {
    let t = start("host-late", 4, "", quick());
    t.root.st().unit = UnitStatus::default();
    t.root.st().unit_delay = Duration::from_millis(600);
    assert_eq!(end(&t, &["die"]), is("guest_lost", 60), "late");
    {
        let mut st = t.root.st();
        (st.unit_delay, st.unit_refused) = (Duration::ZERO, true);
    }
    let began = Instant::now();
    assert_eq!(end(&t, &["die"]), is("guest_lost", 60), "refused");
    assert!(began.elapsed() < Duration::from_secs(5), "bounded: {:?}", began.elapsed());
}

/// Root stops a VM that ended by itself, and its unit is loaded a moment
/// longer: that isn't the host's stop. Root's next answer says which.
#[test]
fn a_unit_about_to_go_is_asked_about_again() {
    let mut tune = quick();
    tune.end_look = Duration::from_secs(10);
    let t = start("host-going", 4, "", tune);
    let going = unit("inactive", "dead", "success", 1, 0);
    for (then, reason, billed) in [(unit("active", "exited", "success", 1, 0), "guest_lost", 60), (UnitStatus::default(), "host_fault", 0)] {
        {
            let mut st = t.root.st();
            st.unit = going.clone();
            st.ops.clear();
        }
        let id = t.api.run(&["die"]);
        t.until("asked twice", |s| s.ops.iter().filter(|o| o.starts_with("VmStatus")).count() >= 2);
        t.root.st().unit = then;
        let e = t.api.ended(&id);
        assert_eq!((&e["reason"], &e["billed_secs"]), (&json!(reason), &json!(billed)), "{e}");
    }
}

/// The time counts from when the stream was last open. Here the service
/// reads its end long after: by then a unit that is gone may be one root
/// stopped because the guest had closed its stream and stayed up.
#[test]
fn a_stream_read_late_can_t_make_an_end_the_host_s() {
    let t = start("host-behind", 4, "", quick());
    t.root.st().unit = UnitStatus::default();
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    // Time to hold the database between the start and the Ready.
    t.root.st().start_delay = Duration::from_millis(500);
    let id = t.api.run(&["die"]);
    t.until("root is asked to start it", |s| s.asking == 1);
    // Its Ready can't be written while the database is held, so the session
    // stands still with the stream's end unread.
    std::thread::scope(|s| {
        let svc = &t.svc;
        s.spawn(move || {
            let hold = |_: &rusqlite::Transaction| {
                let _ = rx.recv_timeout(Duration::from_secs(20));
                Ok(())
            };
            svc.store.raw(hold).unwrap();
        });
        t.until("the VM closed its stream", |s| s.closed > 0);
        std::thread::sleep(Duration::from_millis(1000));
        tx.send(()).unwrap();
    });
    let e = t.api.ended(&id);
    assert_eq!((&e["reason"], &e["billed_secs"]), (&json!("guest_lost"), &json!(60)), "{e}");
}

/// A guest's own code never reads as one of the service's reasons.
#[test]
fn a_guest_can_t_name_a_reason_of_the_service_s() {
    let t = start("host-names", 4, "", quick());
    for code in k5c_svc::service::REASONS {
        assert_eq!(end(&t, &["failwith", code]), is("guest_fail", 60), "{code}");
    }
    assert_eq!(end(&t, &["failwith", "source_bad"]), is("source_bad", 60));
}

/// A stop that comes after the VM's stream ended didn't end the run: how the
/// VM ended decides, and root is still asked, for as long as ever. Without
/// an answer the service's own closing is free, and a cancel changes nothing.
#[test]
fn a_stop_after_the_vm_s_end_doesn_t_decide_who_pays() {
    let mut tune = quick();
    tune.end_look = Duration::from_secs(2);
    let t = start("host-stop", 1, "", tune);
    let going = unit("inactive", "dead", "success", 1, 0);
    let (host, guest, memory) = (UnitStatus::default(), unit("active", "exited", "success", 1, 0), unit("failed", "failed", "oom-kill", 2, 9));
    for (stop, then, reason, billed) in [
        ("close", &host, "host_fault", 0),
        ("close", &guest, "guest_lost", 60),
        ("close", &memory, "vm_out_of_memory", 60),
        ("close", &going, "service_closed", 0),
        ("cancel", &host, "host_fault", 0),
        ("cancel", &guest, "guest_lost", 60),
        ("cancel", &going, "guest_lost", 60),
    ] {
        {
            let mut st = t.root.st();
            st.unit = going.clone();
            st.ops.clear();
        }
        let id = t.api.run(&["die"]);
        t.until("root is asked", |s| s.ops.iter().any(|o| o.starts_with("VmStatus")));
        let began = Instant::now();
        if stop == "close" {
            k5c_svc::kill::write(&t.dir, k5c_svc::kill::State::ClosedNow).unwrap();
        } else {
            assert_eq!(t.api.call("POST", &format!("/v1/runs/{id}/cancel"), b"").status, 202);
        }
        // Some looks at the switch, and some questions to root.
        std::thread::sleep(Duration::from_millis(300));
        t.root.st().unit = then.clone();
        t.until("the VM is stopped", |s| s.ops.iter().any(|o| o.starts_with("VmStop")));
        assert!(began.elapsed() < Duration::from_secs(5), "bounded: {:?}", began.elapsed());
        assert_eq!(how(&t.api.ended(&id)), ("failed", reason, billed), "{stop}, then {}", then.result);
        k5c_svc::kill::write(&t.dir, k5c_svc::kill::State::Open).unwrap();
        t.until("released", |s| s.vms.is_empty());
    }
}

/// The same when the service reads the stream's end only after the stop: the
/// time limit, or the kill switch, came upon a VM that was gone.
#[test]
fn a_stop_that_comes_before_the_end_is_read_doesn_t_decide_either() {
    let mut tune = quick();
    tune.end_look = Duration::from_secs(12);
    let t = start("host-unread", 1, "", tune);
    t.root.st().start_delay = Duration::from_millis(500);
    for (secs, u, want) in [(1, UnitStatus::default(), ("failed", "host_fault", 0)), (600, unit("active", "exited", "success", 1, 0), ("failed", "guest_lost", 60))] {
        {
            let mut st = t.root.st();
            (st.unit, st.closed) = (u, 0);
        }
        let id = limited(&t, &["die"], secs);
        t.until("root is asked to start it", |s| s.asking == 1);
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        std::thread::scope(|s| {
            let svc = &t.svc;
            // Its Ready can't be written, so the stream's end stays unread.
            s.spawn(move || {
                let hold = |_: &rusqlite::Transaction| {
                    let _ = rx.recv_timeout(Duration::from_secs(20));
                    Ok(())
                };
                svc.store.raw(hold).unwrap();
            });
            t.until("the VM closed its stream", |s| s.closed > 0);
            if secs == 1 {
                std::thread::sleep(Duration::from_millis(2000));
            } else {
                k5c_svc::kill::write(&t.dir, k5c_svc::kill::State::ClosedNow).unwrap();
                std::thread::sleep(Duration::from_millis(300));
            }
            tx.send(()).unwrap();
        });
        assert_eq!(how(&t.api.ended(&id)), want);
        t.until("released", |s| s.vms.is_empty());
    }
}
