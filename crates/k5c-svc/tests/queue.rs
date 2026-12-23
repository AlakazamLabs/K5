//! The line of runs that wait: what the API says of it, and how a host
//! that's full is handled.
#![cfg(unix)]

mod common;

use common::*;
use k2_node::admin::vm::{VmNetwork, VmSize};
use k5c_svc::sched::{Capacity, Item, Sched};
use serde_json::{json, Value};

fn item(id: &str) -> Item {
    Item { id: id.into(), size: VmSize::S, network: VmNetwork::None }
}

/// A run that can start now has no place in line; a run that waits for
/// room has, counted among the ones that wait.
#[test]
fn only_a_run_that_waits_has_a_place_in_line() {
    let mut s = Sched::new(Capacity { mem_mib: 2 * (4096 + OVERHEAD), vcpus: 1000, overhead_mib: OVERHEAD, max_vms: 32, max_xl: 4 }, 9);
    for id in ["a1", "a2", "a3", "a4"] {
        s.push("a", item(id));
    }
    s.push("b", item("b1"));
    // Room for two: a1 and b1 (the accounts take turns) start now.
    let at: Vec<Option<usize>> = ["a1", "b1", "a2", "a3", "a4"].iter().map(|id| s.position(id)).collect();
    assert_eq!(at, [None, None, Some(1), Some(2), Some(3)]);

    let t = start("queue-position", 2, "", quick());
    let a = t.api.post(&json!({ "argv": ["hang"], "size": "s" })).json();
    assert_eq!(a["queue_position"], Value::Null, "room for it: it starts now");
    let b = t.api.run(&["hang"]);
    let c = t.api.run(&["hang"]);
    assert_eq!(t.api.see(&c)["queue_position"], 1);
    t.api.until_state(&b, "running");
    let list = t.api.get("/v1/runs").json();
    let at: Vec<&Value> = list["runs"].as_array().unwrap().iter().map(|r| &r["queue_position"]).collect();
    assert_eq!(at, [&json!(1), &Value::Null, &Value::Null], "newest first");
    for id in [a["id"].as_str().unwrap(), &b, &c] {
        t.api.call("POST", &format!("/v1/runs/{id}/cancel"), b"");
    }
}
