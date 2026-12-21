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

/// `close --now` doesn't wait for root's word on a VM.
#[test]
fn close_now_ends_the_wait_for_root_s_word() {
    let mut tune = quick();
    tune.end_look = Duration::from_secs(15);
    let t = start("host-close", 1, "", tune);
    t.root.st().unit = unit("active", "running", "success", 0, 0);
    let id = t.api.run(&["die"]);
    t.until("root is asked", |s| s.ops.iter().any(|o| o.starts_with("VmStatus")));
    let began = Instant::now();
    k5c_svc::kill::write(&t.dir, k5c_svc::kill::State::ClosedNow).unwrap();
    t.until("the VM is stopped", |s| s.ops.iter().any(|o| o.starts_with("VmStop")));
    assert!(began.elapsed() < Duration::from_secs(5), "{:?}", began.elapsed());
    assert_eq!(t.api.ended(&id)["billed_secs"], 60, "it had ended before the switch");
}
