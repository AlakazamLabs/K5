//! Root's limit on VMs at once (`[microvm] max_vms`, default 32): never
//! asked past it, and a start it refuses for want of a seat
//! (`vm_host_full`) puts the run back in line instead of failing it.
#![cfg(unix)]

mod common;

use std::collections::BTreeSet;

use common::*;
use serde_json::json;

#[test]
fn never_more_vms_at_once_than_root_s_max_vms() {
    // Memory for 40 S VMs: root's default of 32 is the limit.
    for (vms, extra, max) in [(40, "", 32), (10, "max_vms = 2\n", 2)] {
        let t = start("full-max", vms, &format!("{extra}[limits]\nrunning = 100\nqueued = 100\nrequests_per_min = 100000"), quick());
        let ids: Vec<String> = (0..vms).map(|_| t.api.run(&["hang"])).collect();
        t.until("the host is as full as it may be", |s| s.vms.len() >= max);
        std::thread::sleep(std::time::Duration::from_millis(500));
        assert_eq!(t.root.st().max_vms, max, "{extra:?}");
        assert_eq!(t.api.see(&ids[vms as usize - 1])["state"], "queued");
        for id in &ids {
            t.api.call("POST", &format!("/v1/runs/{id}/cancel"), b"");
        }
        for id in &ids {
            t.api.ended(id);
        }
        t.until("all released", |s| s.vms.is_empty());
    }
}

#[test]
fn a_full_host_puts_the_run_back_first_in_line_with_a_fresh_grant() {
    let t = start("full-refused", 1, "", quick());
    t.root.st().full = 2;
    let a = t.api.run(&["exit", "0"]);
    let b = t.api.run(&["exit", "0"]);
    let (ea, eb) = (t.api.ended(&a), t.api.ended(&b));
    assert_eq!((&ea["outcome"], &ea["reason"], &eb["outcome"]), (&json!("exit"), &json!(null), &json!("exit")), "{ea}");
    t.until("all released", |s| s.vms.is_empty());
    let st = t.root.st();
    let starts: Vec<&String> = st.ops.iter().filter(|o| o.starts_with("VmStart")).collect();
    assert_eq!(starts.len(), 4, "two refused, then a and b: {:?}", st.ops);
    assert_eq!(starts.iter().collect::<BTreeSet<_>>().len(), 4, "a fresh grant each time");
    assert!(st.bad_grants.is_empty(), "{:?}", st.bad_grants);
    // Nothing was made for a refused start: no stop or release of it.
    for refused in &starts[..2] {
        let key = refused.strip_prefix("VmStart ").unwrap();
        assert!(!st.ops.iter().any(|o| o != *refused && o.ends_with(key)), "{key}: {:?}", st.ops);
    }
    drop(st);
    // a stayed first: it started before b.
    let started: Vec<String> = t.svc.store.raw(|x| x.prepare("SELECT run_id FROM ledger WHERE kind = 'start' ORDER BY seq")?.query_map([], |r| r.get(0))?.collect()).unwrap();
    assert_eq!(started, [a, b]);
}

/// With room for many VMs here and none at root, one run asks root at a time,
/// not every run that would fit, and the one that asks is the first that was
/// taken.
#[test]
fn a_full_host_is_asked_by_one_run_at_a_time_and_the_order_holds() {
    let ms = std::time::Duration::from_millis;
    let t = start("full-probe", 4, "", k5c_svc::service::Tuning { host_full: ms(300), ..quick() });
    let blockers: Vec<String> = (0..4).map(|_| t.api.run(&["hang"])).collect();
    t.until("the host is taken", |s| s.vms.len() == 4);
    let (a, b) = (t.account("probe-a"), t.account("probe-b"));
    let ids: Vec<(&Client, String)> = [&a, &a, &b, &b].into_iter().map(|c| (c, c.run(&["exit", "0"]))).collect();
    {
        // Slow answers: every run that fits asks before the first refusal,
        // so all four are put back.
        let mut st = t.root.st();
        (st.full, st.start_delay) = (1000, ms(300));
    }
    for id in &blockers {
        t.api.call("POST", &format!("/v1/runs/{id}/cancel"), b"");
    }
    let me = a.get("/v1/me").json()["account"].as_str().unwrap().replace('_', "-");
    // Every ask of that first round is answered, and one more: the starter
    // may have been about to send it when the refusals came.
    t.until("the first round is refused", |s| s.vms.is_empty() && s.full < 1000 && s.asking == 0);
    let round = t.root.st().asked.len();
    t.until("one more ask", |s| s.asked.len() > round && s.asking == 0);
    let from = {
        let mut st = t.root.st();
        (st.start_delay, st.max_asking) = (ms(50), 0);
        st.asked.len()
    };
    t.until("some more asks", |s| s.asked.len() >= from + 4);
    let started = {
        let mut st = t.root.st();
        assert_eq!(st.max_asking, 1, "one run asks at a time");
        assert!(st.asked[from..].iter().all(|x| *x == me), "always the first that was taken: {:?}, not {me}", &st.asked[from..]);
        st.full = 0;
        st.starts.len()
    };
    for (c, id) in &ids {
        assert_eq!(c.ended(id)["outcome"], "exit");
    }
    assert_eq!(t.root.st().starts[started].account, me, "the first taken starts first");
    assert!(t.root.st().bad_grants.is_empty());
}
