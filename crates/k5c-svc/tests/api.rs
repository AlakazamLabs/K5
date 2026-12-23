//! The API end to end: real HTTP, the real store and queue, and a stand-in
//! for root that checks every grant as root does.
#![cfg(unix)]

mod common;

use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::time::{Duration, Instant};

use common::*;
use k2_node::admin::vm::{VmNetwork, VmSize};
use k5c_svc::kill;
use k5c_svc::store::End;
use serde_json::{json, Value};

const RUN_FIELDS: [&str; 17] = [
    "id", "state", "outcome", "exit_code", "signal", "reason", "message", "size", "network", "label", "argv", "created_at", "ready_at", "ended_at", "billed_secs", "cost_microusd", "queue_position",
];

#[test]
fn a_run_from_the_ask_to_the_release() {
    let t = start("api-run", 4, "[prices]\ns = 36000", quick());
    let r = t.api.post(&json!({ "argv": ["print", "hello\n", "warn\n"], "env": { "CI": "1" }, "size": "s", "network": "none", "timeout_secs": 5, "label": "first" }));
    assert_eq!(r.status, 201, "{r:?}");
    let new = r.json();
    assert_eq!(new["state"], "queued");
    let fields: BTreeSet<&str> = new.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(fields, BTreeSet::from(RUN_FIELDS), "the contract's Run, exactly");
    let id = new["id"].as_str().unwrap();
    assert!(id.len() == 18 && id.starts_with("r_"), "{id}");
    let e = t.api.ended(id);
    assert_eq!((&e["outcome"], &e["exit_code"], &e["signal"], &e["reason"]), (&json!("exit"), &json!(0), &Value::Null, &Value::Null));
    assert_eq!((&e["billed_secs"], &e["cost_microusd"]), (&json!(60), &json!(600)), "the one-minute minimum");
    assert_eq!((&e["size"], &e["network"], &e["label"], &e["argv"][0]), (&json!("s"), &json!("none"), &json!("first"), &json!("print")));
    let at = |k: &str| e[k].as_i64().unwrap();
    assert!(at("created_at") <= at("ready_at") && at("ready_at") <= at("ended_at"));
    let logs = t.api.logs(id);
    assert_eq!((logs["out"].as_str(), logs["err"].as_str(), logs.len()), ("hello\n", "warn\n", 2));
    // Root: the grant passed its real check, then a stop and a release.
    t.until("the release", |s| s.vms.is_empty());
    let st = t.root.st();
    let ops: Vec<&str> = st.ops.iter().map(|o| o.split(' ').next().unwrap()).collect();
    assert_eq!(ops, ["VmStart", "VmStop", "VmRelease"]);
    let vm = &st.starts[0];
    assert_eq!((vm.size, vm.network, vm.max_secs, vm.secrets, vm.image.as_str()), (VmSize::S, VmNetwork::None, 60, false, "2026.12.17-1"));
    assert!(st.bad_grants.is_empty());
}

#[test]
fn the_defaults_are_m_public_two_hours() {
    let t = start("api-defaults", 4, "", quick());
    let r = t.api.post(&json!({ "argv": ["exit", "0"] })).json();
    assert_eq!((&r["size"], &r["network"], &r["label"]), (&json!("m"), &json!("public"), &json!("")));
    t.api.ended(r["id"].as_str().unwrap());
    assert_eq!(t.root.st().starts[0].max_secs, 7200);
}

/// The env and an empty source reach the guest; a source does too.
#[test]
fn the_source_and_the_env_reach_the_guest() {
    let t = start("api-source", 4, "[limits]\nsource_bytes = 100000", quick());
    let r = t.api.post(&json!({ "argv": ["env", "KEY"], "size": "s", "env": { "KEY": "four" } })).json();
    let id = r["id"].as_str().unwrap();
    t.api.ended(id);
    assert_eq!(t.api.logs(id)["out"], "4 bytes");

    let r = t.api.post(&json!({ "argv": ["source"], "size": "s", "source": true })).json();
    let (id, path) = (r["id"].as_str().unwrap(), format!("/v1/runs/{}/source", r["id"].as_str().unwrap()));
    assert_eq!((&r["state"], &r["queue_position"]), (&json!("awaiting_source"), &Value::Null));
    // Too big, said up front and found while reading: 413, and the run
    // still waits.
    let s = t.api.open("PUT", &path, "Content-Length: 100001\r\n");
    assert_eq!(Client::finish(s).code(), (413, "source_too_big".into()));
    let mut s = t.api.open("PUT", &path, "Transfer-Encoding: chunked\r\n");
    let _ = write!(s, "{:x}\r\n{}\r\n0\r\n\r\n", 100_001, "x".repeat(100_001));
    assert_eq!(Client::finish(s).code(), (413, "source_too_big".into()));
    // One that breaks off leaves nothing. While it comes, it is ours alone.
    let mut s = t.api.open("PUT", &path, "Content-Length: 5000\r\n");
    s.write_all(&[1; 100]).unwrap();
    let part = t.dir.join("src").join(format!("{id}.part"));
    wait_for("the upload's file", || part.exists());
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(&part).unwrap().permissions().mode() & 0o777, 0o600);
    s.shutdown(std::net::Shutdown::Write).unwrap();
    let mut raw = vec![];
    let _ = s.read_to_end(&mut raw);
    wait_for("the part is gone", || !t.dir.join("src").join(format!("{id}.part")).exists());
    assert_eq!(t.api.see(id)["state"], "awaiting_source");

    let r = t.api.call("PUT", &path, &vec![7u8; 100_000]);
    assert_eq!(r.status, 200, "{r:?}");
    assert_eq!(r.json()["state"], "queued", "as it was taken, not what came next");
    assert_eq!(t.api.ended(id)["outcome"], "exit");
    assert_eq!(t.api.logs(id)["out"], "100000");
    assert_eq!(t.api.call("PUT", &path, b"x").code(), (409, "run_state".into()));
    // The VM has it: nothing reads it again.
    assert!(!t.dir.join("src").join(format!("{id}.tar")).exists(), "the source outlived its send");

    // The log goes once it's old.
    let log = t.dir.join("logs").join(id);
    t.svc.sweep(k2_node::util::now() + 24 * 3600 - 100).unwrap();
    assert!(log.exists(), "not old yet");
    t.svc.sweep(k2_node::util::now() + 24 * 3600 + 100).unwrap();
    assert!(!log.exists());
    assert_eq!(t.api.get(&format!("/v1/runs/{id}/logs?from=5")).lines().len(), 0);
    assert_eq!(t.api.see(id)["exit_code"], 0, "the run stays");
}

/// The program that runs inside the VM, at the other end: its Ready comes
/// before the source is through, and its own timeout, cancel and refusals
/// are the ones this service reads.
#[test]
fn it_speaks_with_the_real_guest() {
    let mut tune = quick();
    tune.grace = Duration::from_secs(5);
    let t = start("api-guest", 4, "", tune);
    t.root.st().real_guest = Some(k2_node::util::temp_dir("api-guest-src"));
    let sh = |cmd: &str, timeout: u64, source: Option<&[u8]>| {
        let r = t.api.post(&json!({ "argv": ["/bin/sh", "-c", cmd], "size": "s", "cwd": if source.is_some() { "sub" } else { "" }, "env": { "WHO": "world" }, "timeout_secs": timeout, "source": source.is_some() }));
        let id = r.json()["id"].as_str().unwrap().to_string();
        if let Some(b) = source {
            assert_eq!(t.api.call("PUT", &format!("/v1/runs/{id}/source"), b).status, 200);
        }
        id
    };
    let mut tar = tar::Builder::new(Vec::new());
    let big = vec![b'z'; 3 << 20];
    for (name, body) in [("sub/f.txt", &b"from the source"[..]), ("sub/big", &big[..])] {
        let mut h = tar::Header::new_gnu();
        h.set_size(body.len() as u64);
        h.set_mode(0o644);
        tar.append_data(&mut h, name, body).unwrap();
    }
    let id = sh("cat f.txt; wc -c < big; echo \"hello $WHO\" >&2; exit 4", 60, Some(&tar.into_inner().unwrap()));
    let e = t.api.ended(&id);
    assert_eq!((&e["outcome"], &e["exit_code"], &e["billed_secs"]), (&json!("exit"), &json!(4), &json!(60)), "{e}");
    let logs = t.api.logs(&id);
    assert!(logs["out"].starts_with("from the source") && logs["out"].contains("3145728"), "{logs:?}");
    assert_eq!(logs["err"], "hello world\n");
    // The guest's word after its Ready: billed.
    let e = t.api.ended(&sh("exit 0", 60, Some(b"not a tar, and long enough to be read as a header".repeat(20).as_slice())));
    assert_eq!((&e["outcome"], &e["reason"], &e["billed_secs"]), (&json!("failed"), &json!("source_bad"), &json!(60)), "{e}");
    let e = t.api.ended(&sh("sleep 20", 1, None));
    assert_eq!((&e["outcome"], &e["billed_secs"]), (&json!("timeout"), &json!(60)), "{e}");
    let id = sh("echo up; sleep 20", 60, None);
    wait_for("its output", || t.api.logs(&id).contains_key("out"));
    t.api.call("POST", &format!("/v1/runs/{id}/cancel"), b"");
    assert_eq!(t.api.ended(&id)["outcome"], "cancelled");
}

/// An upload going on when the source's wait runs out is not cut off; a
/// source whose run can't be queued isn't kept; of uploads at once to one
/// run, one is taken.
#[test]
fn source_uploads_and_their_races() {
    let mut tune = quick();
    tune.source_wait = Duration::from_millis(300);
    let t = start("api-src-race", 4, "[limits]\nrequests_per_min = 100000", tune);
    let waiting = || t.api.post(&json!({ "argv": ["source"], "size": "s", "source": true })).json()["id"].as_str().unwrap().to_string();
    let id = waiting();
    let mut s = t.api.open("PUT", &format!("/v1/runs/{id}/source"), "Content-Length: 200\r\n");
    s.write_all(&[1; 100]).unwrap();
    std::thread::sleep(Duration::from_millis(700));
    s.write_all(&[1; 100]).unwrap();
    assert_eq!(Client::finish(s).status, 200, "the wait ran out during the upload");
    t.api.ended(&id);
    assert_eq!(t.api.logs(&id)["out"], "200");

    // Uploads at once: one is taken, the others are refused.
    let mut tune = quick();
    tune.source_wait = Duration::from_secs(60);
    let t = start("api-src-race2", 4, "[limits]\nrequests_per_min = 100000", tune);
    let id = t.api.post(&json!({ "argv": ["source"], "size": "s", "source": true })).json()["id"].as_str().unwrap().to_string();
    let codes: Vec<u16> = std::thread::scope(|sc| {
        let hs: Vec<_> = (0..8).map(|i| { let (c, id) = (t.api.clone(), id.clone()); sc.spawn(move || c.call("PUT", &format!("/v1/runs/{id}/source"), &vec![1u8; 1000 + i]).status) }).collect();
        hs.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert_eq!(codes.iter().filter(|c| **c == 200).count(), 1, "{codes:?}");
    assert!(codes.iter().all(|c| [200, 409].contains(c)), "{codes:?}");
    t.api.ended(&id);
    let n: usize = t.api.logs(&id)["out"].parse().unwrap();
    assert!((1000..1008).contains(&n), "one whole source: {n}");

    // The run can't be queued: its source isn't kept.
    let id = t.api.post(&json!({ "argv": ["source"], "size": "s", "source": true })).json()["id"].as_str().unwrap().to_string();
    t.svc.store.raw(|x| x.execute_batch("CREATE TRIGGER planted BEFORE UPDATE OF state ON runs WHEN NEW.state = 'queued' BEGIN SELECT RAISE(ABORT, 'planted'); END;")).unwrap();
    assert_eq!(t.api.call("PUT", &format!("/v1/runs/{id}/source"), &[1; 10]).code(), (500, "internal".into()));
    assert!(std::fs::read_dir(t.dir.join("src")).unwrap().next().is_none(), "no source without its run queued");
    t.svc.store.raw(|x| x.execute_batch("DROP TRIGGER planted")).unwrap();
    assert_eq!(t.api.call("PUT", &format!("/v1/runs/{id}/source"), &[1; 10]).status, 200);
}

#[test]
fn a_run_without_its_source_is_dropped() {
    let mut tune = quick();
    tune.source_wait = Duration::from_millis(200);
    let t = start("api-nosource", 4, "", tune);
    let id = t.api.post(&json!({ "argv": ["source"], "source": true })).json()["id"].as_str().unwrap().to_string();
    let e = t.api.ended(&id);
    assert_eq!((&e["outcome"], &e["reason"], &e["billed_secs"]), (&json!("cancelled"), &json!("source_timeout"), &json!(0)));
    assert!(t.root.st().starts.is_empty());
}

/// Every way a run ends, and what each costs.
#[test]
fn outcomes_and_their_bills() {
    let t = start("api-outcomes", 8, "[prices]\ns = 3600", quick());
    let case = |argv: &[&str], timeout: u64| {
        let id = t.api.post(&json!({ "argv": argv, "size": "s", "timeout_secs": timeout })).json()["id"].as_str().unwrap().to_string();
        let e = t.api.ended(&id);
        let s = |k: &str| e[k].as_str().unwrap_or("-").to_string();
        (s("outcome"), e["exit_code"].as_i64(), e["signal"].as_i64(), s("reason"), e["billed_secs"].as_u64().unwrap(), e["cost_microusd"].as_u64().unwrap())
    };
    let want = |o: &str, c: Option<i64>, s: Option<i64>, r: &str, b: u64| (o.to_string(), c, s, r.to_string(), b, b);
    assert_eq!(case(&["exit", "3"], 60), want("exit", Some(3), None, "-", 60));
    assert_eq!(case(&["signal", "9"], 60), want("exit", None, Some(9), "-", 60));
    assert_eq!(case(&["oom"], 60), want("oom", Some(137), None, "-", 60));
    assert_eq!(case(&["selftimeout"], 60), want("timeout", None, Some(15), "-", 60));
    // The guest never reports: the service's own limit.
    assert_eq!(case(&["hang"], 1), want("timeout", None, None, "-", 60));
    assert!(t.root.st().cancels >= 1, "the guest was asked to stop");
    // Never Ready, or our side: no bill.
    assert_eq!(case(&["noready"], 60), want("failed", None, None, "guest_lost", 0));
    assert_eq!(case(&["mute"], 60), want("failed", None, None, "no_boot", 0));
    // The guest's side after its Ready, whatever it does: billed (power off,
    // PID 1 killed, a stream that breaks, a Fail).
    assert_eq!(case(&["die"], 60), want("failed", None, None, "guest_lost", 60));
    assert_eq!(case(&["garbage"], 60), want("failed", None, None, "guest_protocol", 60));
    assert_eq!(case(&["badsource"], 60), want("failed", None, None, "source_bad", 60));
    t.root.st().refuse = Some("vm_key_in_use");
    assert_eq!(case(&["exit", "0"], 60), want("failed", None, None, "vm_start_failed", 0));
    let runs = t.api.get("/v1/runs").json();
    let last = &runs["runs"][0];
    assert_eq!(last["message"], "the VM didn't start (vm_key_in_use)", "root's text stays here");
    assert!(!runs.to_string().contains("/srv/jailer") && !runs.to_string().contains("\\u001b"));
    t.until("every VM is released", |s| s.vms.is_empty());

    let month = k5c_svc::store::month_of(k2_node::util::now());
    let u = t.api.get("/v1/usage").json();
    assert_eq!(u, json!({ "month": month, "runs": 8, "billed_secs": { "s": 480, "m": 0, "l": 0, "xl": 0 }, "cost_microusd": 480 }));
    assert_eq!(t.api.get("/v1/usage?month=2020-01").json()["runs"], 0);
}

#[test]
fn cancel_at_every_stage() {
    let t = start("api-cancel", 1, "", quick());
    let cancel = |id: &str| t.api.call("POST", &format!("/v1/runs/{id}/cancel"), b"");
    let a = t.api.run(&["hang"]);
    t.api.until_state(&a, "running");
    let b = t.api.run(&["exit", "0"]);
    let c = t.api.post(&json!({ "argv": ["source"], "size": "s", "source": true })).json()["id"].as_str().unwrap().to_string();
    assert_eq!(t.api.see(&b)["queue_position"], 1);
    for id in [&b, &c] {
        let r = cancel(id);
        assert_eq!((r.status, &r.json()["state"], &r.json()["outcome"]), (202, &json!("ended"), &json!("cancelled")));
    }
    assert_eq!(t.api.call("PUT", &format!("/v1/runs/{c}/source"), b"x").code(), (409, "run_state".into()));
    assert_eq!(cancel(&a).status, 202);
    let e = t.api.ended(&a);
    assert_eq!((&e["outcome"], &e["reason"], &e["billed_secs"]), (&json!("cancelled"), &json!("cancelled"), &json!(60)));
    let again = cancel(&a);
    assert_eq!((again.status, again.json()), (200, e), "an ended run is unchanged");
    t.until("the release", |s| s.vms.is_empty());
    assert_eq!(t.root.st().starts.len(), 1, "the queued ones never started");
}

// ── Refusals ──────────────────────────────────────────────────────────

#[test]
fn every_code_of_the_contract() {
    let t = start("api-codes", 2, "[limits]\nqueued = 2\nsource_bytes = 10\n[prices]\ns = 36000", quick());
    let acct = t.account_id();
    let s = |argv: &str| json!({ "argv": [argv], "size": "s" });
    let mut seen = BTreeSet::new();
    let mut is = |r: Resp, status: u16, code: &str| {
        assert_eq!(r.code(), (status, code.to_string()), "{r:?}");
        assert!(r.json()["error"]["message"].is_string());
        seen.insert(code.to_string());
    };
    for bad in [
        json!({ "argv": [] }),
        json!({ "argv": ["x"], "surprise": 1 }),
        json!({ "argv": ["x"], "size": "xxl" }),
        json!({ "argv": ["x"], "network": "lan" }),
        json!({ "argv": ["x"], "timeout_secs": 0 }),
        json!({ "argv": ["x"], "timeout_secs": 7201 }),
        json!({ "argv": ["x"], "label": "x".repeat(121) }),
        json!({ "argv": ["x"], "label": "a\nb" }),
        json!({ "argv": ["x"], "cwd": "../up" }),
        json!({ "argv": ["x".repeat(32 * 1024 - 3)] }),
        // Quotes count as they are stored, escaped.
        json!({ "argv": ["\"".repeat(17 * 1024)] }),
        json!({ "argv": ["x"], "cwd": "/abs" }),
        json!({ "argv": ["x"], "env": { "A=B": "1" } }),
        json!({ "argv": ["x\u{0}"] }),
        json!({ "env": {} }),
        json!([]),
    ] {
        is(t.api.post(&bad), 400, "bad_request");
    }
    assert_eq!(t.api.post(&json!({ "argv": ["exit", "0"], "size": "s", "label": "é".repeat(120) })).status, 201, "120 characters, not bytes");
    is(t.api.call("POST", "/v1/runs", &vec![b' '; (1 << 20) + 1]), 400, "bad_request");
    // The longest argv: 32 KiB as JSON, brackets, commas and quotes too.
    assert_eq!(t.account("codes-argv").post(&json!({ "argv": ["exit", "0", "x".repeat(32 * 1024 - 15)], "size": "s" })).status, 201);
    is(t.api.get("/v1/runs?limit=0"), 400, "bad_request");
    is(t.api.get("/v1/runs?before="), 400, "bad_request");
    is(t.api.get("/v1/runs/r_0000000000000000/logs?follow=true"), 400, "bad_request");
    is(t.api.get("/v1/usage?month=2026-13"), 400, "bad_request");
    is(Client { token: "nope".into(), ..t.api.clone() }.get("/v1/me"), 401, "token_bad");
    is(t.mint(&acct, "run", Some(599), None, VmSize::L).post(&s("x")), 402, "cap_reached");
    is(t.mint(&acct, "read", None, None, VmSize::L).post(&s("x")), 403, "token_scope");
    is(t.mint(&acct, "run", None, None, VmSize::S).post(&json!({ "argv": ["x"], "size": "m" })), 403, "size_too_big");
    is(t.api.post(&json!({ "argv": ["x"], "size": "l" })), 403, "size_too_big");
    is(t.api.get("/v1/nope"), 404, "not_found");
    is(t.api.get("/v1/runs/r_0000000000000000"), 404, "not_found");
    let id = t.api.post(&json!({ "argv": ["source"], "size": "s", "source": true })).json()["id"].as_str().unwrap().to_string();
    is(t.api.call("PUT", &format!("/v1/runs/{id}/source"), &[0; 11]), 413, "source_too_big");
    assert_eq!(t.api.call("PUT", &format!("/v1/runs/{id}/source"), &[0; 10]).status, 200);
    is(t.api.call("PUT", &format!("/v1/runs/{id}/source"), &[0; 10]), 409, "run_state");
    t.api.ended(&id);

    for _ in 0..2 {
        assert_eq!(t.api.post(&json!({ "argv": ["source"], "size": "s", "source": true })).status, 201);
    }
    let r = t.api.post(&s("x"));
    assert!(r.json()["error"]["retry_after_secs"].is_u64());
    is(r, 429, "queue_full");

    let other = t.account("codes-2");
    let acct2 = other.get("/v1/me").json()["account"].as_str().unwrap().to_string();
    t.svc.store.account_hold(&acct2, true).unwrap();
    is(other.post(&s("x")), 403, "account_held");
    assert_eq!(other.get("/v1/runs").status, 200, "a held account still reads");
    t.svc.store.account_hold(&acct2, false).unwrap();
    t.root.st().ready.as_mut().unwrap().sizes = vec![VmSize::M];
    is(other.post(&s("x")), 503, "not_ready");
    t.root.st().ready = Some(ready_vm());
    t.root.st().ready.as_mut().unwrap().networks = vec![VmNetwork::None];
    is(other.post(&s("x")), 503, "not_ready");
    assert_eq!(other.post(&json!({ "argv": ["exit", "0"], "size": "s", "network": "none" })).status, 201);
    t.root.st().ready.as_mut().unwrap().ready = false;
    is(other.post(&json!({ "argv": ["x"], "size": "s", "network": "none" })), 503, "not_ready");
    t.root.st().ready = Some(k2_node::admin::vm::ReadyMicroVm { grant_kids: vec!["other".into()], ..ready_vm() });
    is(other.post(&s("x")), 503, "not_ready");
    t.root.st().ready = None;
    is(other.post(&s("x")), 503, "not_ready");
    kill::write(&t.dir, kill::State::Closed).unwrap();
    is(other.post(&s("x")), 503, "closed");

    // The sources' disk budget: 10 per account, 15 in all. Root stops being
    // ready once the runs are in, so their sources stay.
    let tight = start("api-codes-disk", 2, "[limits]\nsource_bytes = 10\nsource_disk_per_account = 10\nsource_disk_bytes = 15", quick());
    let tight_b = tight.account("codes-disk-b");
    let wait_src = |c: &Client| c.post(&json!({ "argv": ["source"], "size": "s", "source": true })).json()["id"].as_str().unwrap().to_string();
    let (a1, a2, b1) = (wait_src(&tight.api), wait_src(&tight.api), wait_src(&tight_b));
    tight.root.st().ready.as_mut().unwrap().ready = false;
    assert_eq!(tight.api.call("PUT", &format!("/v1/runs/{a1}/source"), &[0; 10]).status, 200);
    let r = tight.api.call("PUT", &format!("/v1/runs/{a2}/source"), &[0; 10]);
    assert_eq!(r.json()["error"]["retry_after_secs"], 60);
    is(r, 429, "source_quota");
    is(tight_b.call("PUT", &format!("/v1/runs/{b1}/source"), &[0; 10]), 503, "no_space");

    let slow = start("api-rate", 1, "[limits]\nrequests_per_min = 2", quick());
    // Five, in case a minute turns in between.
    let answers: Vec<Resp> = (0..5).map(|_| slow.api.get("/v1/me")).collect();
    is(answers.into_iter().find(|r| r.status != 200).expect("a limit"), 429, "rate");

    let contract: BTreeSet<String> = k5c_svc::service::CODES.iter().map(|(c, _)| c.to_string()).filter(|c| c != "internal").collect();
    assert_eq!(seen, contract, "each code once, at least");
}

#[test]
fn another_account_s_run_is_not_found() {
    let t = start("api-other", 4, "", quick());
    let id = t.api.run(&["print", "mine\n"]);
    t.api.ended(&id);
    let waiting = t.api.post(&json!({ "argv": ["source"], "size": "s", "source": true })).json()["id"].as_str().unwrap().to_string();
    let other = t.account("u2");
    for id in [&id, &waiting] {
        for (m, p) in [("GET", ""), ("GET", "/logs"), ("GET", "/logs?follow=1"), ("POST", "/cancel"), ("PUT", "/source")] {
            let r = other.call(m, &format!("/v1/runs/{id}{p}"), b"");
            let unknown = other.call(m, &format!("/v1/runs/r_0000000000000000{p}"), b"");
            assert_eq!(r.code(), (404, "not_found".into()), "{m} {p}");
            assert_eq!(r.body, unknown.body, "the same as a run that never was: {m} {p}");
        }
    }
    assert_eq!(other.get("/v1/runs").json(), json!({ "runs": [], "more": false }));
    assert_eq!(other.get(&format!("/v1/runs?before={waiting}")).json(), json!({ "runs": [], "more": false }));
    assert_eq!(t.api.see(&waiting)["state"], "awaiting_source", "untouched");
}

/// A run's record goes 30 days after its end, and then it is a run that never
/// was. The bill stays as it was.
#[test]
fn a_run_record_goes_after_keep_run_days_and_its_bill_stays() {
    let t = start("api-forget", 4, "[prices]\ns = 3600", quick());
    let id = t.api.run(&["print", "mine\n"]);
    t.api.ended(&id);
    t.until("the release", |s| s.vms.is_empty());
    let open = t.api.run(&["hang"]);
    t.api.until_state(&open, "running");
    let usage = t.api.get("/v1/usage").json();
    assert_eq!(usage["runs"], 1);
    let ledger = || t.svc.store.raw(|x| x.query_row("SELECT COUNT(*) FROM ledger", [], |r| r.get::<_, u64>(0))).unwrap();
    let rows = ledger();
    let days = 30 * 86_400;
    t.svc.sweep(k2_node::util::now() + days - 100).unwrap();
    assert_eq!(t.api.see(&id)["exit_code"], 0, "not 30 days yet");
    t.svc.sweep(k2_node::util::now() + days + 100).unwrap();
    for (m, p) in [("GET", ""), ("GET", "/logs"), ("GET", "/logs?follow=1"), ("POST", "/cancel"), ("PUT", "/source")] {
        let r = t.api.call(m, &format!("/v1/runs/{id}{p}"), b"");
        let unknown = t.api.call(m, &format!("/v1/runs/r_0000000000000000{p}"), b"");
        assert_eq!(r.code(), (404, "not_found".into()), "{m} {p}");
        assert_eq!(r.body, unknown.body, "the same as a run that never was: {m} {p}");
    }
    let listed: Vec<Value> = t.api.get("/v1/runs").json()["runs"].as_array().unwrap().iter().map(|r| r["id"].clone()).collect();
    assert_eq!(listed, [json!(open)], "an open run is never old");
    assert!(!t.dir.join("logs").join(&id).exists(), "its files went first");
    assert_eq!(t.api.get("/v1/usage").json(), usage, "usage comes from the ledger alone");
    assert_eq!(ledger(), rows, "the ledger is never deleted");
    t.api.call("POST", &format!("/v1/runs/{open}/cancel"), b"");
    t.api.ended(&open);
}

/// One sweep deletes the files of every run old enough, however many there
/// are.
#[test]
fn a_sweep_deletes_the_files_of_every_old_run() {
    let t = start("api-sweep-all", 1, "", quick());
    let id = t.api.run(&["print", "x\n"]);
    t.api.ended(&id);
    // 2500 more such runs, each with a log.
    t.svc
        .store
        .raw(|x| {
            x.execute(
                "WITH RECURSIVE c(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM c WHERE i < 2500)
                 INSERT INTO runs (id, account_id, token_id, state, outcome, exit_code, size, network, label, argv, timeout_secs, created_at, ended_at, price, max_cost)
                 SELECT 'r_more' || i, account_id, token_id, state, outcome, exit_code, size, network, label, argv, timeout_secs, created_at, ended_at, price, max_cost FROM c, runs WHERE id = ?1",
                [&id],
            )
        })
        .unwrap();
    let logs = t.dir.join("logs");
    for i in 1..=2500 {
        std::fs::write(logs.join(format!("r_more{i}")), b"x").unwrap();
    }
    let kept = || t.svc.store.raw(|x| x.query_row("SELECT COUNT(*) FROM runs WHERE files_gone = 0", [], |r| r.get::<_, u64>(0))).unwrap();
    assert_eq!(kept(), 2501);
    t.svc.sweep(k2_node::util::now() + 24 * 3600 + 100).unwrap();
    assert_eq!(kept(), 0, "all of them in one sweep");
    assert_eq!(std::fs::read_dir(&logs).unwrap().count(), 0);
    assert_eq!(t.api.see(&id)["exit_code"], 0, "the records stay");
}

/// An account keeps its `keep_runs` newest ended runs, so runs that cost
/// nothing (created and cancelled) can't fill the database; what goes takes
/// its log with it, and the bill stays.
#[test]
fn an_account_keeps_its_newest_run_records_only() {
    let t = start("api-keep-runs", 4, "[limits]\nkeep_runs = 3\n[prices]\ns = 3600", quick());
    let ran = t.api.run(&["print", "mine\n"]);
    t.api.ended(&ran);
    t.until("the release", |s| s.vms.is_empty());
    let other = t.account("keep-2");
    let theirs = other.run(&["print", "theirs\n"]);
    other.ended(&theirs);
    let open = t.api.run(&["hang"]);
    t.api.until_state(&open, "running");
    let free: Vec<String> = (0..5)
        .map(|_| {
            let id = t.api.post(&json!({ "argv": ["source"], "size": "s", "source": true })).json()["id"].as_str().unwrap().to_string();
            assert_eq!(t.api.call("POST", &format!("/v1/runs/{id}/cancel"), b"").status, 202);
            id
        })
        .collect();
    let usage = t.api.get("/v1/usage").json();
    t.svc.sweep(k2_node::util::now()).unwrap();
    let left: Vec<String> = t.api.get("/v1/runs").json()["runs"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap().to_string()).collect();
    assert_eq!(left, [&free[4], &free[3], &free[2], &open].map(String::clone), "the 3 newest, and what is open");
    assert_eq!(t.api.get(&format!("/v1/runs/{ran}")).status, 404);
    assert!(!t.dir.join("logs").join(&ran).exists(), "its log went with it");
    assert_eq!(t.api.get("/v1/usage").json(), usage, "billed all the same");
    assert_eq!(other.see(&theirs)["state"], "ended", "each account has its own");
    t.api.call("POST", &format!("/v1/runs/{open}/cancel"), b"");
}

/// A list holds at most about 1 MiB of argv and says when there is more;
/// `before` goes on from there.
#[test]
fn a_list_of_long_runs_stops_early_and_says_so() {
    let t = start("api-list-long", 1, "[limits]\nqueued = 100", quick());
    let ids: Vec<String> = (0..50)
        .map(|_| t.api.post(&json!({ "argv": ["source", "x".repeat(32_000)], "size": "s", "source": true })).json()["id"].as_str().unwrap().to_string())
        .collect();
    let mut seen: Vec<String> = vec![];
    let mut pages = 0;
    loop {
        let q = seen.last().map_or(String::new(), |id| format!("&before={id}"));
        let r = t.api.get(&format!("/v1/runs?limit=200{q}"));
        assert!(r.body.len() < 1_200_000, "{}", r.body.len());
        let v = r.json();
        seen.extend(v["runs"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap().to_string()));
        pages += 1;
        if v["more"] == false {
            break;
        }
    }
    assert_eq!((pages, seen), (2, ids.into_iter().rev().collect::<Vec<_>>()));
}

/// Zero retention: the source and log go once a follower read the log to
/// its end, or 10 minutes after the run's end; the record stays.
#[test]
fn zero_retention_deletes_the_files_once_the_log_is_followed_to_the_end() {
    let t = start("api-zero", 4, "", quick());
    let normal = t.api.run(&["print", "kept\n"]);
    let z = t.account("u2");
    let zid = z.get("/v1/me").json()["account"].as_str().unwrap().to_string();
    assert!(t.svc.store.account_zero_retention(&zid, true).unwrap());
    let files = |id: &str| [t.dir.join("logs").join(id), t.dir.join("src").join(format!("{id}.tar"))];
    let gone = |id: &str| files(id).iter().all(|p| !p.exists());

    // Followed to the end: gone at once, after the follower got it all.
    let id = z.post(&json!({ "argv": ["source"], "size": "s", "source": true })).json()["id"].as_str().unwrap().to_string();
    assert_eq!(z.call("PUT", &format!("/v1/runs/{id}/source"), &[7u8; 1000]).status, 200);
    let lines = z.get(&format!("/v1/runs/{id}/logs?follow=1")).lines();
    let out: Vec<&Value> = lines.iter().filter(|l| l["s"] == "out").collect();
    assert_eq!((out.len(), &lines.last().unwrap()["end"]["exit_code"]), (1, &json!(0)), "{lines:?}");
    wait_for("its files are deleted", || gone(&id));
    assert_eq!(z.see(&id)["exit_code"], 0, "the record stays");
    assert!(z.get(&format!("/v1/runs/{id}/logs")).lines().is_empty(), "an empty log, not an error");
    let again = z.get(&format!("/v1/runs/{id}/logs?follow=1")).lines();
    assert_eq!((again.len(), &again[0]["end"]["id"]), (1, &json!(id)));

    // Read without follow: nothing happens until the 10 minutes are up.
    let id2 = z.run(&["print", "x\n"]);
    z.ended(&id2);
    assert_eq!(z.logs(&id2)["out"], "x\n");
    t.api.ended(&normal);
    assert_eq!(t.api.get(&format!("/v1/runs/{normal}/logs?follow=1")).lines().len(), 2, "out and end");
    std::thread::sleep(Duration::from_millis(300));
    assert!(files(&id2)[0].exists() && files(&normal)[0].exists(), "not followed / not zero retention");
    let now = k2_node::util::now();
    t.svc.sweep(now + 500).unwrap();
    assert!(files(&id2)[0].exists(), "not 10 minutes yet");
    t.svc.sweep(now + 600).unwrap();
    assert!(gone(&id2), "10 minutes after its end at most");
    assert!(files(&normal)[0].exists(), "another account keeps keep_hours");
    assert_eq!(z.see(&id2)["exit_code"], 0);
}

#[test]
fn every_bad_token_gets_one_answer() {
    let t = start("api-token", 1, "", quick());
    let acct = t.account_id();
    let good = t.api.token.clone();
    let gone = t.mint(&acct, "read", None, None, VmSize::L);
    let r = gone.call("DELETE", "/v1/tokens/self", b"");
    assert_eq!(r.status, 200);
    let expired = t.mint(&acct, "read", None, Some(k2_node::util::now() - 1), VmSize::L);
    let wrong = format!("{}{}", &good[..good.len() - 1], if good.ends_with('0') { '1' } else { '0' });
    let unknown = format!("k5c_{}{}", "0".repeat(16), &good[20..]);
    let mut answers = BTreeSet::new();
    for bad in [gone.token.clone(), expired.token.clone(), wrong, unknown, "".into(), "x".into()] {
        let r = Client { token: bad, ..t.api.clone() }.get("/v1/me");
        assert_eq!(r.status, 401);
        answers.insert(r.body);
    }
    assert_eq!(answers.len(), 1);
    // No token, no route: still 401.
    assert_eq!(Client { token: "x".into(), ..t.api.clone() }.get("/v1/nope").status, 401);
    let me = t.api.get("/v1/me").json();
    assert_eq!(me["limits"], json!({ "running": 7, "queued": 50 }));
    assert_eq!((&me["token"]["scopes"], &me["token"]["max_size"], &me["token"]["cap_microusd"], &me["token"]["expires_at"]), (&json!(["run", "read", "usage"]), &json!("l"), &Value::Null, &Value::Null));
    // Each scope opens its own.
    let read = t.mint(&acct, "read", None, None, VmSize::L);
    let usage = t.mint(&acct, "usage", None, None, VmSize::L);
    assert_eq!((read.get("/v1/runs").status, read.get("/v1/usage").status), (200, 403));
    assert_eq!((usage.get("/v1/runs").status, usage.get("/v1/usage").status, usage.get("/v1/me").status), (403, 200, 200));
}

// ── The queue ─────────────────────────────────────────────────────────

/// 40 runs at once from 4 accounts on room for 3 VMs, with releases that
/// take a while: root never sees more memory than the cap, and all of them
/// run.
#[test]
fn a_burst_never_oversells_memory() {
    let t = start("api-burst", 3, "[limits]\nqueued = 100\nrequests_per_min = 100000", quick());
    t.root.st().stopping = 3;
    let clients: Vec<Client> = (0..4).map(|i| t.account(&format!("burst-{i}"))).collect();
    let ids: Vec<(Client, String)> = std::thread::scope(|s| {
        let hs: Vec<_> = (0..40).map(|i| (clients[i % 4].clone(), i)).map(|(c, i)| s.spawn(move || (c.clone(), c.run(&["sleep", &(i % 7 * 5).to_string()])))).collect();
        hs.into_iter().map(|h| h.join().unwrap()).collect()
    });
    for (c, id) in &ids {
        assert_eq!(c.ended(id)["outcome"], "exit");
    }
    t.until("all released", |s| s.vms.is_empty());
    let st = t.root.st();
    assert_eq!(st.starts.len(), 40);
    assert_eq!(st.max_vms, 3, "and it uses the room it has");
    assert!(st.max_mem <= 3 * (4096 + OVERHEAD), "{}", st.max_mem);
    assert!(st.bad_grants.is_empty(), "{:?}", st.bad_grants);
}

/// Root's word on each size's memory sets the room: what may ever start,
/// and how many start at once. A root that doesn't say it leaves the
/// configured overhead to count.
#[test]
fn root_s_memory_sets_the_room() {
    // Room for 3 S, or one M, by the configured overhead.
    let t = start("api-rootmem", 3, "", quick());
    // Root says an S's overhead is 2048 and an M's 8192: an M never fits,
    // 2 S at once.
    let mut m = memory(2048);
    m[1].overhead_mib = 8192;
    t.root.st().ready.as_mut().unwrap().memory = m;
    let m = t.api.post(&json!({ "argv": ["x"], "size": "m" }));
    assert_eq!(m.code(), (403, "size_too_big".to_string()), "{m:?}");
    let ids: Vec<String> = (0..3).map(|_| t.api.run(&["hang"])).collect();
    t.api.until_state(&ids[1], "running");
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!((&t.api.see(&ids[2])["state"], &t.api.see(&ids[2])["queue_position"]), (&json!("queued"), &json!(1)));
    assert_eq!(t.root.st().max_vms, 2);
    // Root says nothing (an older root): the config's overhead, room for 3.
    t.root.st().ready.as_mut().unwrap().memory = vec![];
    t.api.until_state(&ids[2], "running");
    assert_eq!(t.root.st().max_vms, 3);
    for id in &ids {
        t.api.call("POST", &format!("/v1/runs/{id}/cancel"), b"");
    }
    t.until("all released", |s| s.vms.is_empty());
    // An M fits by the config's overhead.
    let m = t.api.post(&json!({ "argv": ["exit", "0"], "size": "m" }));
    assert_eq!(m.status, 201, "{m:?}");
}

#[test]
fn accounts_take_turns_and_each_is_first_in_first_out() {
    let t = start("api-fair", 1, "", quick());
    let (a, b) = (t.account("fair-a"), t.account("fair-b"));
    let first = t.api.run(&["hang"]);
    t.api.until_state(&first, "running");
    let a_ids: Vec<String> = (0..3).map(|_| a.run(&["exit", "0"])).collect();
    let b_ids: Vec<String> = (0..2).map(|_| b.run(&["exit", "0"])).collect();
    let position = |c: &Client, id: &String| c.see(id)["queue_position"].as_u64().unwrap();
    assert_eq!(a_ids.iter().map(|i| position(&a, i)).collect::<Vec<_>>(), [1, 3, 5]);
    assert_eq!(b_ids.iter().map(|i| position(&b, i)).collect::<Vec<_>>(), [2, 4]);
    t.api.call("POST", &format!("/v1/runs/{first}/cancel"), b"");
    for (c, id) in a_ids.iter().map(|i| (&a, i)).chain(b_ids.iter().map(|i| (&b, i))) {
        c.ended(id);
    }
    let acct = |c: &Client| c.get("/v1/me").json()["account"].as_str().unwrap().replace('_', "-");
    let (aa, bb) = (acct(&a), acct(&b));
    let order: Vec<String> = t.root.st().starts[1..].iter().map(|s| s.account.clone()).collect();
    assert_eq!(order, [&aa, &bb, &aa, &bb, &aa].map(String::clone));
    // First in, first out: by the time each was ready.
    let started: Vec<String> = t.svc.store.raw(|x| x.prepare("SELECT run_id FROM ledger WHERE kind = 'start' ORDER BY seq")?.query_map([], |r| r.get(0))?.collect()).unwrap();
    assert_eq!(started.iter().filter(|i| a_ids.contains(i)).cloned().collect::<Vec<_>>(), a_ids);
}

#[test]
fn an_account_s_running_limit_leaves_room_to_others() {
    let t = start("api-limit", 10, "[limits]\nrunning = 2", quick());
    let ids: Vec<String> = (0..3).map(|_| t.api.run(&["hang"])).collect();
    t.api.until_state(&ids[1], "running");
    let other = t.account("limit-2");
    let o = other.run(&["exit", "0"]);
    other.ended(&o);
    assert_eq!(t.api.see(&ids[2])["state"], "queued");
    t.api.call("POST", &format!("/v1/runs/{}/cancel", ids[0]), b"");
    t.api.until_state(&ids[2], "running");
}

/// What was admitted waits while root isn't ready, doesn't offer its
/// network, or its account is held.
#[test]
fn nothing_starts_without_root_s_ready() {
    let t = start("api-ready", 4, "", quick());
    let first: Vec<String> = (0..4).map(|_| t.api.run(&["hang"])).collect();
    t.api.until_state(&first[3], "running");
    let id = t.api.run(&["exit", "0"]);
    let cancel_all = || first.iter().for_each(|i| drop(t.api.call("POST", &format!("/v1/runs/{i}/cancel"), b"")));
    t.root.st().ready.as_mut().unwrap().ready = false;
    cancel_all();
    t.until("released", |s| s.vms.is_empty());
    std::thread::sleep(Duration::from_millis(1200));
    assert_eq!(t.api.see(&id)["state"], "queued");
    *t.root.st().ready.as_mut().unwrap() = k2_node::admin::vm::ReadyMicroVm { networks: vec![VmNetwork::None], ..ready_vm() };
    std::thread::sleep(Duration::from_millis(1200));
    assert_eq!(t.api.see(&id)["state"], "queued", "its network isn't offered");
    *t.root.st().ready.as_mut().unwrap() = k2_node::admin::vm::ReadyMicroVm { sizes: vec![VmSize::M], ..ready_vm() };
    std::thread::sleep(Duration::from_millis(1200));
    assert_eq!(t.api.see(&id)["state"], "queued", "its size isn't offered");
    let acct = t.account_id();
    t.svc.store.account_hold(&acct, true).unwrap();
    t.root.st().ready = Some(ready_vm());
    std::thread::sleep(Duration::from_millis(1200));
    assert_eq!(t.api.see(&id)["state"], "queued", "its account is held");
    assert_eq!(t.root.st().starts.len(), 4);
    t.svc.store.account_hold(&acct, false).unwrap();
    assert_eq!(t.api.ended(&id)["outcome"], "exit");
}

/// A run asked for just before the switch closed isn't taken after it,
/// however long root took to answer.
#[test]
fn a_run_isn_t_taken_after_the_switch_closed() {
    let t = start("api-close-create", 1, "", quick());
    t.root.st().ready_delay = Duration::from_millis(1000);
    let c = t.api.clone();
    let asked = std::thread::spawn(move || c.post(&json!({ "argv": ["exit", "0"], "size": "s" })));
    std::thread::sleep(Duration::from_millis(400));
    kill::write(&t.dir, kill::State::Closed).unwrap();
    assert_eq!(asked.join().unwrap().code(), (503, "closed".into()));
    assert_eq!(t.api.get("/v1/runs").json()["runs"], json!([]));
}

/// A root slow to answer the starter doesn't hold up runs that may use its
/// last answer.
#[test]
fn a_young_answer_of_root_s_is_used_while_it_is_asked_again() {
    let mut tune = quick();
    tune.ready_age = Duration::from_secs(60);
    let t = start("api-ready-slow", 1, "", tune);
    let blocker = t.api.run(&["hang"]);
    t.api.until_state(&blocker, "running");
    // One that waits: the starter asks root about every second.
    let waits = t.api.run(&["exit", "0"]);
    t.root.st().ready_delay = Duration::from_secs(4);
    std::thread::sleep(Duration::from_millis(1500));
    for _ in 0..3 {
        let began = Instant::now();
        assert_eq!(t.api.post(&json!({ "argv": ["source"], "size": "s", "source": true })).status, 201);
        assert!(began.elapsed() < Duration::from_secs(1), "{:?}", began.elapsed());
    }
    t.root.st().ready_delay = Duration::ZERO;
    t.api.call("POST", &format!("/v1/runs/{blocker}/cancel"), b"");
    t.api.ended(&waits);
}

#[test]
fn the_kill_switch_closes_holds_and_stops() {
    let t = start("api-kill", 1, "", quick());
    let a = t.api.run(&["hang"]);
    t.api.until_state(&a, "running");
    let b = t.api.run(&["exit", "0"]);
    kill::write(&t.dir, kill::State::Closed).unwrap();
    assert_eq!(t.api.post(&json!({ "argv": ["x"], "size": "s" })).code(), (503, "closed".into()));
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(t.api.see(&a)["state"], "running", "closed lets it go on");
    kill::write(&t.dir, kill::State::ClosedNow).unwrap();
    let e = t.api.ended(&a);
    assert_eq!((&e["outcome"], &e["reason"], &e["billed_secs"]), (&json!("failed"), &json!("service_closed"), &json!(0)));
    t.until("every VM is gone", |s| s.vms.is_empty());
    std::thread::sleep(Duration::from_millis(1200));
    assert_eq!(t.api.see(&b)["state"], "queued", "the queue is held");
    // Anything unreadable is closed.
    std::fs::write(kill::path(&t.dir), "maybe").unwrap();
    assert_eq!(t.api.post(&json!({ "argv": ["x"], "size": "s" })).code(), (503, "closed".into()));
    kill::write(&t.dir, kill::State::Open).unwrap();
    assert_eq!(t.api.ended(&b)["outcome"], "exit");
}

/// The spend cap holds whatever the guest does. A guest that powers off after
/// its Ready is billed, so its run counts against the cap as any other.
#[test]
fn a_guest_that_ends_its_own_run_still_fills_the_cap() {
    // 6000 micro-dollars an hour: a minute is 100, a 120 s run at most 200.
    let t = start("api-cap-guest", 4, "[prices]\ns = 6000", quick());
    let capped = t.mint(&t.account_id(), "run,read", Some(400), None, k2_node::admin::vm::VmSize::S);
    let ask = |argv: &[&str]| capped.post(&json!({ "argv": argv, "size": "s", "timeout_secs": 120 }));
    for _ in 0..2 {
        let r = ask(&["die"]);
        assert_eq!(r.status, 201, "{r:?}");
        let e = capped.ended(r.json()["id"].as_str().unwrap());
        assert_eq!((&e["reason"], &e["billed_secs"], &e["cost_microusd"]), (&json!("guest_lost"), &json!(60), &json!(100)), "{e}");
    }
    // 200 spent: one more 120 s run may cost 200, and that is the cap.
    let r = ask(&["garbage"]);
    assert_eq!(r.status, 201, "{r:?}");
    assert_eq!(capped.ended(r.json()["id"].as_str().unwrap())["cost_microusd"], 100);
    assert_eq!(ask(&["exit", "0"]).code(), (402, "cap_reached".into()), "300 spent, 200 more could pass 400");
}

/// A source goes once its VM has it, or when its run ends without it; what
/// sources hold on disk stays within the budget, in all and per account, said
/// up front or not; and below the free-space floor nothing new is taken.
#[test]
fn sources_go_once_used_and_stay_within_their_budget() {
    let t = start("api-src-disk", 1, "[limits]\nsource_bytes = 1000\nsource_disk_per_account = 1500\nsource_disk_bytes = 2500\nrequests_per_min = 100000", quick());
    let acct = t.account_id();
    let src = |id: &str| t.dir.join("src").join(format!("{id}.tar"));
    let put = |c: &Client, id: &str, n: usize| c.call("PUT", &format!("/v1/runs/{id}/source"), &vec![7u8; n]);
    let waiting = |c: &Client, argv: &str| c.post(&json!({ "argv": [argv], "size": "s", "source": true })).json()["id"].as_str().unwrap().to_string();
    let cancel = |c: &Client, id: &str| c.call("POST", &format!("/v1/runs/{id}/cancel"), b"");

    // Sent: gone while the run goes on, and not counted.
    let first = waiting(&t.api, "hang");
    assert_eq!(put(&t.api, &first, 1000).status, 200);
    t.api.until_state(&first, "running");
    wait_for("the sent source is deleted", || !src(&first).exists() && t.svc.sources_used(&acct) == (0, 0));

    // The VM is taken: these wait, and their sources with them.
    let a1 = waiting(&t.api, "source");
    assert_eq!(put(&t.api, &a1, 1000).status, 200);
    assert!(src(&a1).exists());
    let a2 = waiting(&t.api, "source");
    assert_eq!(put(&t.api, &a2, 1000).code(), (429, "source_quota".into()), "1500 per account, said up front");
    let mut s = t.api.open("PUT", &format!("/v1/runs/{a2}/source"), "Transfer-Encoding: chunked\r\n");
    let _ = write!(s, "{:x}\r\n{}\r\n0\r\n\r\n", 1000, "x".repeat(1000));
    assert_eq!(Client::finish(s).code(), (429, "source_quota".into()), "and found while reading");
    assert!(!t.dir.join("src").join(format!("{a2}.part")).exists());
    assert_eq!(put(&t.api, &a2, 500).status, 200, "the rest of the share");
    let b = t.account("src-b");
    let b1 = waiting(&b, "source");
    assert_eq!(put(&b, &b1, 1000).status, 200, "2500 in all");
    let b2 = waiting(&b, "source");
    let r = put(&b, &b2, 10);
    assert_eq!((r.code(), &r.json()["error"]["retry_after_secs"]), ((503, "no_space".into()), &json!(60)), "past 2500 in all");

    // A cancelled run's source goes at once, and its room with it.
    assert_eq!(cancel(&t.api, &a1).status, 202);
    assert!(!src(&a1).exists(), "a cancelled run's source");
    assert_eq!(put(&b, &b2, 10).status, 200);

    // Everything runs; no source is left.
    cancel(&t.api, &first);
    for (c, id) in [(&t.api, &a2), (&b, &b1), (&b, &b2)] {
        assert_eq!(c.ended(id)["outcome"], "exit");
    }
    let left = || std::fs::read_dir(t.dir.join("src")).unwrap().count();
    wait_for("no source is left", || left() == 0);
    assert_eq!(t.svc.sources_used(&acct), (0, 0));

    // Cancelled during its upload: the bytes stay counted while the open
    // file holds them, and the upload stops at its next bytes.
    let c1 = waiting(&t.api, "source");
    let mut s = t.api.open("PUT", &format!("/v1/runs/{c1}/source"), "Content-Length: 1000\r\n");
    s.write_all(&[1; 600]).unwrap();
    wait_for("its bytes are counted", || t.svc.sources_used(&acct) == (600, 600));
    cancel(&t.api, &c1);
    t.svc.sweep(k2_node::util::now()).unwrap();
    assert_eq!(t.svc.sources_used(&acct), (600, 600), "the open file still holds them");
    s.write_all(&[1; 10]).unwrap();
    assert_eq!(Client::finish(s).code(), (409, "run_state".into()));
    wait_for("nothing is counted", || t.svc.sources_used(&acct) == (0, 0));
    assert_eq!(left(), 0);

    // Below the free-space floor nothing new is taken.
    let full = start("api-src-floor", 1, "[limits]\nmin_free_bytes = 4611686018427387904", quick());
    assert_eq!(full.api.post(&json!({ "argv": ["x"], "size": "s" })).code(), (503, "no_space".into()));
}

/// A database someone holds doesn't hold the kill switch.
#[test]
fn close_now_stops_the_vm_while_the_database_is_held() {
    let t = start("api-kill-held", 1, "", quick());
    let a = t.api.run(&["hang"]);
    t.api.until_state(&a, "running");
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
        // The keeper's next heartbeat (100 ms) waits for it now.
        std::thread::sleep(Duration::from_millis(400));
        kill::write(&t.dir, kill::State::ClosedNow).unwrap();
        t.until("the VM is stopped", |s| s.ops.iter().any(|o| o.starts_with("VmStop")));
        tx.send(()).unwrap();
    });
    assert_eq!(t.api.ended(&a)["reason"], "service_closed");
}

/// `close --now` stops a VM even while the database won't take the run's end;
/// the end is written once it will.
#[test]
fn close_now_stops_the_vm_while_the_database_fails() {
    let t = start("api-kill-db", 1, "", quick());
    let a = t.api.run(&["hang"]);
    t.api.until_state(&a, "running");
    t.svc.store.raw(|x| x.execute_batch("CREATE TRIGGER planted BEFORE UPDATE OF state ON runs WHEN NEW.state = 'ended' BEGIN SELECT RAISE(ABORT, 'planted'); END;")).unwrap();
    kill::write(&t.dir, kill::State::ClosedNow).unwrap();
    t.until("the VM is stopped", |s| s.ops.iter().any(|o| o.starts_with("VmStop")));
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(t.api.see(&a)["state"], "running", "its end isn't written yet");
    t.svc.store.raw(|x| x.execute_batch("DROP TRIGGER planted")).unwrap();
    let e = t.api.ended(&a);
    assert_eq!((&e["reason"], &e["billed_secs"]), (&json!("service_closed"), &json!(0)));
    t.until("released", |s| s.vms.is_empty());
}

/// An upload is let in by its token, its account and the switch as they are
/// when it ends, not only as they were when it began.
#[test]
fn an_upload_is_refused_if_its_token_its_account_or_the_switch_changed_meanwhile() {
    let t = start("api-upload-recheck", 1, "", quick());
    let acct = t.account_id();
    let waiting = |c: &Client| c.post(&json!({ "argv": ["source"], "size": "s", "source": true })).json()["id"].as_str().unwrap().to_string();
    let files = |id: &str| ["tar", "part"].map(|x| t.dir.join("src").join(format!("{id}.{x}")));
    let slow_put = |c: &Client, id: &str, change: &dyn Fn()| {
        let mut s = c.open("PUT", &format!("/v1/runs/{id}/source"), "Content-Length: 200\r\n");
        s.write_all(&[1; 100]).unwrap();
        wait_for("the upload began", || files(id)[1].exists());
        change();
        s.write_all(&[1; 100]).unwrap();
        Client::finish(s)
    };
    let id = waiting(&t.api);
    let r = slow_put(&t.api, &id, &|| assert!(t.svc.store.account_hold(&acct, true).unwrap()));
    assert_eq!(r.code(), (403, "account_held".into()));
    t.svc.store.account_hold(&acct, false).unwrap();
    let r = slow_put(&t.api, &id, &|| kill::write(&t.dir, kill::State::Closed).unwrap());
    assert_eq!(r.code(), (503, "closed".into()));
    kill::write(&t.dir, kill::State::Open).unwrap();
    let other = t.mint(&acct, "run,read", None, None, VmSize::L);
    let token_id = other.get("/v1/me").json()["token"]["id"].as_str().unwrap().to_string();
    let r = slow_put(&other, &id, &|| assert!(t.svc.store.token_revoke(&token_id).unwrap()));
    assert_eq!(r.code(), (401, "token_bad".into()));
    assert_eq!(t.api.see(&id)["state"], "awaiting_source", "it still waits");
    assert!(files(&id).iter().all(|f| !f.exists()), "nothing of a refused upload is kept");
    assert_eq!(t.api.call("PUT", &format!("/v1/runs/{id}/source"), &[1; 200]).status, 200);
    assert_eq!(t.api.ended(&id)["outcome"], "exit");
}

/// An upload under way ends soon after its token, its account or the switch
/// stops letting it in, whether bytes still come or none do; what it held on
/// disk is free then. One that is still let in goes on.
#[test]
fn an_upload_under_way_ends_once_it_isn_t_let_in() {
    let mut tune = quick();
    tune.stream_check = Duration::from_millis(200);
    let t = start("api-upload-ends", 1, "", tune);
    let acct = t.account_id();
    let id = t.api.post(&json!({ "argv": ["source"], "size": "s", "source": true })).json()["id"].as_str().unwrap().to_string();
    let part = t.dir.join("src").join(format!("{id}.part"));
    let other = t.mint(&acct, "run,read", None, None, VmSize::L);
    let token_id = other.get("/v1/me").json()["token"]["id"].as_str().unwrap().to_string();
    let close = |s: kill::State| move |t: &Test| kill::write(&t.dir, s).unwrap();
    let hold = |on: bool| {
        let acct = acct.clone();
        move |t: &Test| assert!(t.svc.store.account_hold(&acct, on).unwrap())
    };
    let revoke = move |t: &Test| assert!(t.svc.store.token_revoke(&token_id).unwrap());
    let nothing = |_: &Test| {};
    type Change<'a> = Box<dyn Fn(&Test) + 'a>;
    let changes: Vec<(&Client, Change, Change, (u16, &str))> = vec![
        (&t.api, Box::new(close(kill::State::ClosedNow)), Box::new(close(kill::State::Open)), (503, "closed")),
        (&t.api, Box::new(close(kill::State::Closed)), Box::new(close(kill::State::Open)), (503, "closed")),
        (&t.api, Box::new(hold(true)), Box::new(hold(false)), (403, "account_held")),
        (&other, Box::new(revoke), Box::new(nothing), (401, "token_bad")),
    ];
    for (i, (c, change, back, (status, code))) in changes.iter().enumerate() {
        let mut s = c.open("PUT", &format!("/v1/runs/{id}/source"), "Content-Length: 100000\r\n");
        s.write_all(&[1; 100]).unwrap();
        wait_for("the upload began", || part.exists());
        // Looked at a few times, and let go on.
        std::thread::sleep(Duration::from_millis(700));
        assert!(part.exists() && t.svc.sources_used(&acct).0 == 100, "{code}: it goes on");
        change(&t);
        let began = Instant::now();
        // The first one keeps sending, a byte at a time; the others go quiet.
        while i == 0 && part.exists() && began.elapsed() < Duration::from_secs(10) {
            let _ = s.write_all(&[1]);
            std::thread::sleep(Duration::from_millis(20));
        }
        wait_for("the upload is dropped", || !part.exists());
        assert!(began.elapsed() < Duration::from_secs(5), "{code}: {:?}", began.elapsed());
        assert_eq!(t.svc.sources_used(&acct), (0, 0), "{code}");
        if i > 0 {
            assert_eq!(Client::finish(s).code(), (*status, code.to_string()));
        }
        back(&t);
        assert_eq!(t.api.see(&id)["state"], "awaiting_source", "{code}: it still waits");
    }
    assert_eq!(t.api.call("PUT", &format!("/v1/runs/{id}/source"), &[1; 200]).status, 200);
    assert_eq!(t.api.ended(&id)["outcome"], "exit");
}

/// A run whose token is revoked while it waits never starts.
#[test]
fn a_run_whose_token_was_revoked_while_it_waited_does_not_start() {
    let t = start("api-revoked-waits", 1, "", quick());
    let blocker = t.api.run(&["hang"]);
    t.api.until_state(&blocker, "running");
    let other = t.mint(&t.account_id(), "run,read", None, None, VmSize::L);
    let id = other.run(&["exit", "0"]);
    let token_id = other.get("/v1/me").json()["token"]["id"].as_str().unwrap().to_string();
    assert!(t.svc.store.token_revoke(&token_id).unwrap());
    t.api.call("POST", &format!("/v1/runs/{blocker}/cancel"), b"");
    let e = t.api.ended(&id);
    assert_eq!((&e["outcome"], &e["reason"], &e["billed_secs"]), (&json!("cancelled"), &json!("token_bad"), &json!(0)));
    t.until("released", |s| s.vms.is_empty());
    assert_eq!(t.root.st().starts.len(), 1, "only the blocker started");
}

/// A start that can't be written to the ledger doesn't go on unrecorded.
#[test]
fn a_run_whose_start_can_t_be_recorded_is_stopped() {
    let t = start("api-ledger", 2, "", quick());
    t.svc.store.raw(|x| x.execute_batch("CREATE TRIGGER planted BEFORE INSERT ON ledger BEGIN SELECT RAISE(ABORT, 'planted'); END;")).unwrap();
    // Also when the guest's Exit comes in the same read as its Ready: the
    // stop of ours wins over the guest's word.
    for argv in [["hang"], ["readyexit"]] {
        let id = t.api.run(&argv);
        let e = t.api.ended(&id);
        assert_eq!((&e["outcome"], &e["reason"], &e["ready_at"], &e["billed_secs"]), (&json!("failed"), &json!("internal"), &Value::Null, &json!(0)), "{argv:?}");
    }
    t.until("the release", |s| s.vms.is_empty());
}

// ── Lists and logs ────────────────────────────────────────────────────

#[test]
fn the_list_is_newest_first_and_pages() {
    let t = start("api-list", 4, "", quick());
    let ids: Vec<String> = (0..5).map(|_| t.api.run(&["exit", "0"])).collect();
    let page = |q: &str| t.api.get(&format!("/v1/runs{q}")).json()["runs"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    let newest: Vec<String> = ids.iter().rev().cloned().collect();
    assert_eq!(page(""), newest);
    assert_eq!(page("?limit=2"), newest[..2]);
    assert_eq!(page(&format!("?limit=2&before={}", newest[1])), newest[2..4]);
}

#[test]
fn logs_go_on_from_any_offset_and_follow_to_the_end() {
    let mut tune = quick();
    tune.ping = Duration::from_millis(100);
    let t = start("api-logs", 4, "", tune);
    let id = t.api.run(&["slow", "600"]);
    let path = format!("/v1/runs/{id}/logs?follow=1");
    // The first line comes long before the run ends.
    let mut s = t.api.open("GET", &path, "");
    let (mut raw, began) = (vec![], Instant::now());
    let mut first = None;
    let mut buf = [0u8; 4096];
    while let Ok(n) = s.read(&mut buf) {
        if n == 0 {
            break;
        }
        raw.extend_from_slice(&buf[..n]);
        let seen = split(&raw).is_some_and(|r| r.lines().iter().any(|l| l["s"] == "out"));
        if seen && first.is_none() {
            first = Some(began.elapsed());
        }
    }
    assert!(began.elapsed() - first.unwrap() > Duration::from_millis(400), "{first:?} of {:?}", began.elapsed());
    let r = split(&raw).unwrap();
    assert!(r.head.contains("application/x-ndjson"), "{}", r.head);
    let lines = r.lines();
    assert!(lines.contains(&json!({ "ping": 1 })), "an idle stream pings");
    let end = &lines.last().unwrap()["end"];
    assert_eq!((&end["id"], &end["state"], &end["exit_code"]), (&json!(id), &json!("ended"), &json!(0)));
    let out: Vec<&Value> = lines.iter().filter(|l| l["s"] == "out").collect();
    assert_eq!((out.len(), &out[0]["o"], &out[1]["o"]), (2, &json!(6), &json!(13)));
    // On from the last `o`, and from inside a line.
    let from = |n: u64| t.api.get(&format!("/v1/runs/{id}/logs?from={n}"));
    assert_eq!(from(6).lines(), [out[1].clone()]);
    assert_eq!(k2_node_proto::crypto::unb64(from(3).lines()[0]["d"].as_str().unwrap()).unwrap(), b"st\n");
    assert!(from(13).lines().is_empty());
    assert_eq!(from(14).code(), (400, "bad_request".into()));
    let done = t.api.get(&format!("{path}&from=13")).lines();
    assert_eq!((done.len(), &done[0]["end"]["id"]), (1, &json!(id)), "a followed, ended run: its end at once");
}

#[test]
fn a_flood_is_cut_at_the_cap_and_the_run_keeps_its_exit() {
    let t = start("api-flood", 4, "[limits]\nlog_bytes = 50000", quick());
    let id = t.api.run(&["flood", "500"]);
    let e = t.api.ended(&id);
    assert_eq!((&e["outcome"], &e["exit_code"]), (&json!("exit"), &json!(3)));
    let logs = t.api.logs(&id);
    let kept = logs["out"].len();
    assert!(kept > 40_000 && kept < 50_000, "{kept}");
    assert!(logs["sys"].contains(&format!("{} bytes dropped", 500_000 - kept)), "{}", logs["sys"]);
}

/// Logs hold at most their budget, in all and per account; the oldest ended
/// runs' logs go first, the account that keeps the most before others.
#[test]
fn old_logs_make_room_within_the_log_budget() {
    let t = start("api-log-disk", 4, "[limits]\nlog_bytes = 50000\nlog_disk_per_account = 120000\nlog_disk_bytes = 200000", quick());
    // 40,200 bytes with their headers: ten blocks.
    let flood = |c: &Client| {
        let id = c.run(&["flood", "40"]);
        assert_eq!(c.ended(&id)["exit_code"], 3);
        id
    };
    let kept = |c: &Client, id: &str| c.logs(id).get("out").map_or(0, String::len);
    let (a, b, c) = (t.account("log-a"), t.account("log-b"), t.account("log-c"));
    let b1 = flood(&b);
    let (a1, a2) = (flood(&a), flood(&a));
    assert_eq!((kept(&a, &a1), kept(&a, &a2)), (40_000, 40_000));
    let a3 = flood(&a);
    assert_eq!([&a1, &a2, &a3].map(|i| kept(&a, i)), [0, 40_000, 40_000], "a's share: its oldest went");
    assert!(!t.dir.join("logs").join(&a1).exists());
    let r = a.get(&format!("/v1/runs/{a1}/logs?from=5"));
    assert_eq!((r.status, r.body.len()), (200, 0), "gone, not an error");
    assert_eq!(a.see(&a1)["exit_code"], 3, "its record stays");
    let (c1, c2) = (flood(&c), flood(&c));
    assert_eq!((kept(&b, &b1), kept(&c, &c1), kept(&c, &c2)), (40_000, 40_000, 40_000));
    assert_eq!([&a2, &a3].map(|i| kept(&a, i)), [0, 40_000], "in all: the oldest of the one with the most, not b's");
    assert!(t.svc.logs_used("").0 <= 200_000);
    wait_for("it's written down", || t.svc.run_row(a.get("/v1/me").json()["account"].as_str().unwrap(), &a1).unwrap().files_gone);
}

/// A run whose log can't grow goes on, and its log says so at once; a run
/// that goes on never loses its log.
#[test]
fn a_run_goes_on_when_its_log_can_t_grow() {
    let t = start("api-log-full", 4, "[limits]\nlog_bytes = 50000\nlog_disk_per_account = 50000\nlog_disk_bytes = 200000", quick());
    let first = t.api.run(&["floodtwice", "20", "1500"]);
    wait_for("its first output", || t.api.logs(&first).get("out").is_some_and(|o| o.len() == 20_000));
    let second = t.api.run(&["flood", "10"]);
    let e = t.api.ended(&second);
    assert_eq!((&e["outcome"], &e["exit_code"]), (&json!("exit"), &json!(3)), "{e}");
    let l = t.api.logs(&second);
    assert!(!l.contains_key("out") && l["sys"].contains("not kept from here on") && l["sys"].contains("10000 bytes of output weren't kept"), "{l:?}");
    t.api.ended(&first);
    assert_eq!(t.api.logs(&first)["out"].len(), 40_000, "all of it");
}

/// Sources that an earlier service left go before a start is through, and
/// don't wait for a sweep: here every sweep fails at an old run before it
/// gets to them.
#[test]
fn sources_left_behind_go_at_the_start_whatever_the_sweeper_does() {
    let t = start_on("api-left", 1, "", quick(), |cfg| {
        let store = left_running(cfg, "r_00000000000000aa", 60);
        store.run_end("r_00000000000000aa", &End { outcome: "exit", at: 0, ..Default::default() }).unwrap();
        store.raw(|x| x.execute_batch("CREATE TRIGGER planted BEFORE UPDATE OF files_gone ON runs BEGIN SELECT RAISE(ABORT, 'planted'); END;")).unwrap();
        for name in ["r_00000000000000bb.tar", "r_00000000000000bb.part"] {
            std::fs::write(cfg.data_dir.join("src").join(name), b"left").unwrap();
        }
    });
    assert!(t.svc.sweep(k2_node::util::now()).unwrap_err().contains("planted"));
    assert_eq!(std::fs::read_dir(t.dir.join("src")).unwrap().count(), 0);
}

/// An upload in many small chunks is counted and written in parts, not a
/// chunk at a time; bytes that wait for more are written soon all the same,
/// and the file never holds a byte not counted.
#[test]
fn an_upload_in_small_chunks_is_counted_in_parts() {
    let tune = quick();
    let looks = tune.space_looks.clone();
    let t = start("api-src-chunks", 1, "[limits]\nsource_bytes = 1000000", tune);
    let acct = t.account_id();
    let id = t.api.post(&json!({ "argv": ["source"], "size": "s", "source": true })).json()["id"].as_str().unwrap().to_string();
    let part = t.dir.join("src").join(format!("{id}.part"));
    let before = looks.load(std::sync::atomic::Ordering::SeqCst);
    let mut s = t.api.open("PUT", &format!("/v1/runs/{id}/source"), "Transfer-Encoding: chunked\r\n");
    s.write_all("1\r\nx\r\n".repeat(1000).as_bytes()).unwrap();
    wait_for("the first chunks are written", || std::fs::metadata(&part).is_ok_and(|m| m.len() == 1000));
    assert_eq!(t.svc.sources_used(&acct), (1000, 1000), "and counted");
    let n = 400_000;
    s.write_all(("1\r\nx\r\n".repeat(n - 1000) + "0\r\n\r\n").as_bytes()).unwrap();
    let r = Client::finish(s);
    assert_eq!(r.status, 200, "{r:?}");
    let looked = looks.load(std::sync::atomic::Ordering::SeqCst) - before;
    assert!(looked <= 100, "{looked} looks at the free space for {n} chunks");
    assert_eq!(t.api.ended(&id)["outcome"], "exit");
    assert_eq!(t.api.logs(&id)["out"], n.to_string(), "every byte");
}

/// An upload stops when the disk runs short under it.
#[test]
fn an_upload_doesn_t_grow_into_the_free_space_floor() {
    let tune = quick();
    let used = tune.used_elsewhere.clone();
    let t = start("api-src-short", 1, "[limits]\nmin_free_bytes = 1", tune);
    let id = t.api.post(&json!({ "argv": ["source"], "size": "s", "source": true })).json()["id"].as_str().unwrap().to_string();
    let part = t.dir.join("src").join(format!("{id}.part"));
    let mut s = t.api.open("PUT", &format!("/v1/runs/{id}/source"), "Content-Length: 200\r\n");
    s.write_all(&[1; 100]).unwrap();
    wait_for("its first bytes", || std::fs::metadata(&part).is_ok_and(|m| m.len() == 100));
    used.store(u64::MAX, std::sync::atomic::Ordering::SeqCst);
    s.write_all(&[1; 100]).unwrap();
    assert_eq!(Client::finish(s).code(), (503, "no_space".into()));
    assert!(!part.exists() && t.svc.sources_used("").0 == 0);
}

/// The free space the disk must keep holds for the logs of runs taken in
/// before it ran short.
#[test]
fn logs_don_t_grow_into_the_free_space_floor() {
    let tune = quick();
    let used = tune.used_elsewhere.clone();
    let t = start("api-log-floor", 1, "[limits]\nmin_free_bytes = 1", tune);
    let blocker = t.api.run(&["hang"]);
    t.api.until_state(&blocker, "running");
    let id = t.api.run(&["flood", "10"]);
    used.store(u64::MAX, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(t.api.post(&json!({ "argv": ["x"], "size": "s" })).code(), (503, "no_space".into()));
    t.api.call("POST", &format!("/v1/runs/{blocker}/cancel"), b"");
    let e = t.api.ended(&id);
    assert_eq!((&e["outcome"], &e["exit_code"]), (&json!("exit"), &json!(3)), "{e}");
    let l = t.api.logs(&id);
    assert!(!l.contains_key("out") && l["sys"].contains("not kept from here on"), "{l:?}");
}

/// A revoked or expired token's open stream ends, idle or not, without the
/// run's end; another token's goes on.
#[test]
fn a_stream_ends_when_its_token_does() {
    let mut tune = quick();
    tune.ping = Duration::from_millis(50);
    tune.stream_check = Duration::from_millis(200);
    let t = start("api-stream-token", 2, "", tune);
    let acct = t.account_id();
    let id = t.api.run(&["hang"]);
    t.api.until_state(&id, "running");
    let revoked = t.mint(&acct, "read", None, None, VmSize::L);
    let expires = t.mint(&acct, "read", None, Some(k2_node::util::now() + 3), VmSize::L);
    let token_id = revoked.get("/v1/me").json()["token"]["id"].as_str().unwrap().to_string();
    let path = format!("/v1/runs/{id}/logs?follow=1");
    let streams: Vec<_> = [&revoked, &expires, &t.api].map(|c| c.open("GET", &path, "")).into();
    let mut ends = streams.into_iter().map(|s| std::thread::spawn(move || Client::finish(s)));
    let (a, b, c) = (ends.next().unwrap(), ends.next().unwrap(), ends.next().unwrap());
    std::thread::sleep(Duration::from_millis(500));
    assert!(!a.is_finished(), "a good token's stream goes on");
    // Held: it still reads.
    t.svc.store.account_hold(&acct, true).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    assert!(!a.is_finished());
    t.svc.store.account_hold(&acct, false).unwrap();
    assert!(t.svc.store.token_revoke(&token_id).unwrap());
    for (h, who) in [(a, &revoked), (b, &expires)] {
        wait_for("its stream ends", || h.is_finished());
        let r = h.join().unwrap();
        assert_eq!(r.status, 200);
        assert!(!r.lines().iter().any(|l| l.get("end").is_some()), "{r:?}");
        assert_eq!(who.get(&path).status, 401);
    }
    assert!(!c.is_finished(), "the third one goes on");
    t.api.call("POST", &format!("/v1/runs/{id}/cancel"), b"");
    assert!(c.join().unwrap().lines().last().unwrap().get("end").is_some());
}

// ── Slow and many clients ─────────────────────────────────────────────

#[test]
fn slow_clients_are_cut_off() {
    let mut tune = quick();
    tune.header_read = Duration::from_millis(300);
    tune.stall = Duration::from_millis(300);
    let t = start("api-slow", 4, "", tune);
    let closes = |mut s: std::net::TcpStream| {
        let began = Instant::now();
        let mut raw = vec![];
        let _ = s.read_to_end(&mut raw);
        assert!(began.elapsed() < Duration::from_secs(5), "cut off after {:?}", began.elapsed());
        split(&raw)
    };
    // Half a head.
    let mut s = std::net::TcpStream::connect(t.api.addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    s.write_all(b"GET /v1/me HTTP/1.1\r\nHost:").unwrap();
    assert!(closes(s).is_none_or(|r| r.status == 408));
    // Nothing at all, and nothing more after a first request.
    closes(std::net::TcpStream::connect(t.api.addr).unwrap());
    let mut s = std::net::TcpStream::connect(t.api.addr).unwrap();
    write!(s, "GET /v1/me HTTP/1.1\r\nHost: t\r\nAuthorization: Bearer {}\r\n\r\n", t.api.token).unwrap();
    assert_eq!(closes(s).unwrap().status, 200);
    // Half a body.
    let mut s = t.api.open("POST", "/v1/runs", "Content-Length: 50\r\n");
    s.write_all(b"{").unwrap();
    assert_eq!(closes(s).unwrap().code(), (400, "bad_request".into()));
    // Half a source; the run still waits for one.
    let id = t.api.post(&json!({ "argv": ["source"], "size": "s", "source": true })).json()["id"].as_str().unwrap().to_string();
    let mut s = t.api.open("PUT", &format!("/v1/runs/{id}/source"), "Content-Length: 50\r\n");
    s.write_all(b"x").unwrap();
    assert_eq!(closes(s).unwrap().code(), (400, "bad_request".into()));
    assert_eq!(t.api.call("PUT", &format!("/v1/runs/{id}/source"), b"x").status, 200);
}

/// A client that asks for a big log and reads none of it loses its
/// connection, so it can't hold one of the service's.
#[test]
fn a_reader_that_stops_reading_is_cut_off() {
    let mut tune = quick();
    tune.stall = Duration::from_millis(300);
    let t = start("api-noread", 4, "[limits]\nmax_connections = 1", tune);
    let id = t.api.run(&["flood", "30000"]);
    t.api.ended(&id);
    let s = t.api.open("GET", &format!("/v1/runs/{id}/logs?follow=1"), "");
    std::thread::sleep(Duration::from_millis(100));
    wait_for("the one connection is free again", || {
        let mut c = std::net::TcpStream::connect(t.api.addr).unwrap();
        let _ = c.set_read_timeout(Some(Duration::from_secs(5)));
        let _ = write!(c, "GET /v1/me HTTP/1.1\r\nHost: t\r\nConnection: close\r\nAuthorization: Bearer {}\r\n\r\n", t.api.token);
        let mut raw = vec![];
        let _ = c.read_to_end(&mut raw);
        split(&raw).is_some_and(|r| r.status == 200)
    });
    drop(s);
}

/// One account holds at most `streams_per_account` long requests (log
/// streams, uploads) at once, so it can't take every connection; another
/// account still gets its own.
#[test]
fn one_account_can_t_hold_every_stream() {
    let mut tune = quick();
    tune.ping = Duration::from_millis(100);
    let t = start("api-streams", 2, "[limits]\nstreams_per_account = 2", tune);
    let id = t.api.run(&["hang"]);
    t.api.until_state(&id, "running");
    let follow = format!("/v1/runs/{id}/logs?follow=1");
    let head = |s: &mut std::net::TcpStream| {
        let (mut raw, mut b) = (vec![], [0u8; 1024]);
        while !raw.windows(4).any(|w| w == b"\r\n\r\n") {
            let n = s.read(&mut b).unwrap();
            if n == 0 {
                break;
            }
            raw.extend_from_slice(&b[..n]);
        }
        String::from_utf8_lossy(&raw).split(' ').nth(1).unwrap_or("-").to_string()
    };
    let mut held: Vec<std::net::TcpStream> = (0..2).map(|_| t.api.open("GET", &follow, "")).collect();
    for s in &mut held {
        assert_eq!(head(s), "200");
    }
    let r = t.api.get(&format!("/v1/runs/{id}/logs"));
    assert_eq!((r.code(), &r.json()["error"]["retry_after_secs"]), ((429, "rate".into()), &json!(15)));
    let waits = t.api.post(&json!({ "argv": ["source"], "size": "s", "source": true })).json()["id"].as_str().unwrap().to_string();
    assert_eq!(t.api.call("PUT", &format!("/v1/runs/{waits}/source"), b"x").code(), (429, "rate".into()), "an upload counts too");
    assert_eq!(t.api.get("/v1/me").status, 200, "short requests aren't streams");
    let other = t.account("streams-2");
    let mine = other.run(&["print", "x\n"]);
    other.ended(&mine);
    assert_eq!(other.logs(&mine)["out"], "x\n", "another account's stream");
    // One ends: room again.
    drop(held.pop());
    wait_for("a stream is free", || t.api.get(&format!("/v1/runs/{id}/logs")).status == 200);
    t.api.call("POST", &format!("/v1/runs/{id}/cancel"), b"");
}

/// An account's connections are bounded whatever it asks, or never finishes
/// asking; others still get in.
#[test]
fn one_account_can_t_hold_every_connection() {
    let t = start("api-conns-acct", 2, "[limits]\nconnections_per_account = 3\nmax_connections = 20", quick());
    let other = t.account("conns-2");
    // Three that say a body comes and send none, one of them of a token of
    // its own.
    let acct = t.account_id();
    let second = t.mint(&acct, "run", None, None, VmSize::L);
    let mut held = vec![];
    wait_for("the last request's connection is closed", || t.svc.connections_used(&acct) == 0);
    for (i, c) in [&t.api, &t.api, &second].into_iter().enumerate() {
        held.push(c.open("POST", "/v1/runs", "Content-Length: 100\r\n"));
        wait_for("it is counted", || t.svc.connections_used(&acct) == i + 1);
    }
    let r = t.api.get("/v1/me");
    assert_eq!((r.code(), &r.json()["error"]["retry_after_secs"]), ((429, "rate".into()), &json!(15)));
    assert_eq!(t.api.get("/v1/runs").code(), (429, "rate".into()), "every route");
    for _ in 0..5 {
        assert_eq!(other.get("/v1/me").status, 200, "another account's");
    }
    drop(held.pop());
    wait_for("room again", || t.api.get("/v1/me").status == 200);

    // One that was answered and stays open counts as well.
    wait_for("the last request's connection is closed", || t.svc.connections_used(&acct) == 2);
    let mut b = [0u8; 4096];
    let mut idle = std::net::TcpStream::connect(t.api.addr).unwrap();
    write!(idle, "GET /v1/me HTTP/1.1\r\nHost: t\r\nAuthorization: Bearer {}\r\n\r\n", t.api.token).unwrap();
    let n = idle.read(&mut b).unwrap();
    assert!(b[..n].starts_with(b"HTTP/1.1 200"));
    assert_eq!(t.api.get("/v1/me").status, 429, "an idle one");
    // And moves on with who uses it.
    write!(idle, "GET /v1/me HTTP/1.1\r\nHost: t\r\nAuthorization: Bearer {}\r\n\r\n", other.token).unwrap();
    assert!(idle.read(&mut b).unwrap() > 0);
    assert_eq!(t.api.get("/v1/me").status, 200, "it is the other account's now");
}

/// Only a few tokens are checked at once; the rest wait their turn, and not
/// for long.
#[test]
fn few_tokens_are_checked_at_once() {
    let mut tune = quick();
    tune.auth_wait = Duration::from_millis(500);
    let t = start("api-auth-many", 1, "", tune);
    let bad = Client { token: "k5c_0000000000000000_".to_string() + &"0".repeat(64), ..t.api.clone() };
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    std::thread::scope(|s| {
        let svc = &t.svc;
        s.spawn(move || {
            svc.store
                .raw(|_| {
                    let _ = rx.recv_timeout(Duration::from_secs(20));
                    Ok(())
                })
                .unwrap()
        });
        std::thread::sleep(Duration::from_millis(200));
        let hs: Vec<_> = (0..20).map(|_| s.spawn(|| (bad.get("/v1/me").status, Instant::now()))).collect();
        std::thread::sleep(Duration::from_millis(2000));
        let released = Instant::now();
        tx.send(()).unwrap();
        let got: Vec<(u16, Instant)> = hs.into_iter().map(|h| h.join().unwrap()).collect();
        let turned_away = got.iter().filter(|(c, at)| *c == 429 && *at < released).count();
        assert_eq!((turned_away, got.iter().filter(|(c, _)| *c == 401).count()), (12, 8), "{got:?}");
    });
    assert_eq!(t.api.get("/v1/me").status, 200);
}

#[test]
fn connections_past_the_limit_are_closed() {
    let t = start("api-conns", 4, "[limits]\nmax_connections = 2", quick());
    let hold: Vec<_> = (0..2).map(|_| std::net::TcpStream::connect(t.api.addr).unwrap()).collect();
    std::thread::sleep(Duration::from_millis(100));
    let mut s = t.api.open("GET", "/v1/me", "");
    let mut raw = vec![];
    let _ = s.read_to_end(&mut raw);
    assert!(raw.is_empty(), "{:?}", String::from_utf8_lossy(&raw));
    drop(hold);
    wait_for("room again", || {
        let mut s = t.api.open("GET", "/v1/me", "");
        let mut raw = vec![];
        let _ = s.read_to_end(&mut raw);
        split(&raw).is_some_and(|r| r.status == 200)
    });
}

/// XL: only with a token minted for it, only while root's Ready offers it,
/// at twice L's price, and no more at once than `max_xl`. An XL waiting for
/// that cap keeps its place, and the smaller sizes pass it.
#[test]
fn xl_needs_its_token_root_s_offer_and_a_seat_under_the_cap() {
    let t = start("api-xl", 20, "max_xl = 1\n[prices]\ns = 3600\nm = 7200\nl = 14400", quick());
    let acct = t.account_id();
    let xl = |c: &Client, argv: &[&str]| c.post(&json!({ "argv": argv, "size": "xl", "network": "none" }));
    assert_eq!(xl(&t.api, &["exit", "0"]).code(), (403, "size_too_big".to_string()), "the usual token's largest is l");
    let big = t.mint(&acct, "run,read,usage", None, None, VmSize::Xl);
    assert_eq!(big.get("/v1/me").json()["token"]["max_size"], "xl");
    assert_eq!(xl(&big, &["exit", "0"]).code(), (503, "not_ready".to_string()), "root doesn't offer xl");
    t.root.st().ready.as_mut().unwrap().sizes = VmSize::ALL.to_vec();
    let r = xl(&big, &["hang"]);
    assert_eq!(r.status, 201, "{r:?}");
    let first = r.json()["id"].as_str().unwrap().to_string();
    big.until_state(&first, "running");
    let second = xl(&big, &["exit", "0"]).json()["id"].as_str().unwrap().to_string();
    // Another account's S passes the XL waiting for its seat.
    let other = t.account("xl-other");
    let small = other.run(&["exit", "0"]);
    assert_eq!(other.ended(&small)["outcome"], "exit");
    let w = big.see(&second);
    assert_eq!((&w["state"], &w["queue_position"]), (&json!("queued"), &json!(1)), "{w}");
    assert_eq!(t.root.st().starts.len(), 2);
    assert_eq!(big.call("POST", &format!("/v1/runs/{first}/cancel"), b"").status, 202);
    let e = big.ended(&second);
    assert_eq!((&e["outcome"], &e["size"], &e["billed_secs"], &e["cost_microusd"]), (&json!("exit"), &json!("xl"), &json!(60), &json!(480)), "60 s at 28800 a hour: {e}");
    t.until("all released", |s| s.vms.is_empty());
    let st = t.root.st();
    assert_eq!(st.starts.iter().filter(|s| s.size == VmSize::Xl).count(), 2);
    assert!(st.bad_grants.is_empty(), "{:?}", st.bad_grants);
    drop(st);
    let month = k5c_svc::store::month_of(k2_node::util::now());
    let u = big.get(&format!("/v1/usage?month={month}")).json();
    assert_eq!(u["billed_secs"]["xl"].as_u64().unwrap(), 60 + big.see(&first)["billed_secs"].as_u64().unwrap(), "{u}");
}
