//! The admin agent's `resume`, `connect` and `disconnect`: a source where
//! they loosen, only what is its own to change, and a way back.

use k2_core::connect_users::Role as R;
use serde_json::Value;

use super::super::fixture_tests::*;
use super::super::provenance::{self, Input};
use super::super::{act, routes};
use super::*;

fn on(me: &AdminAgentCaller, body: &[u8]) -> Result<CliResponse, CliResponse> {
    connect(me, body, true)
}

fn off(me: &AdminAgentCaller, body: &[u8]) -> Result<CliResponse, CliResponse> {
    connect(me, body, false)
}

fn undo_step(id: &Value) -> (u16, Value) {
    call(routes::UNDO, Caller::Owner, true, json!({ "action": id }))
}

/// `resume` turns on what its own pause turned off, needs a source, and has
/// nothing to do twice or for an agent it never paused; it has no undo of
/// its own. Bites: ask no source; forget the last resume in
/// `pauses_to_resume`.
#[test]
fn resume_ends_only_its_own_pause() {
    let t = team();
    heartbeat(&t.b, "daily");
    heartbeat(&t.b, "was-off");
    let r = crate::heartbeat_other::handle(None, Some(&t.b), "was-off", false, &Caller::Owner, "test");
    assert!(r.status.starts_with("200"), "{}", r.body);
    let body = |ws: &str, src: Option<&str>| json!({ "workspace": ws, "why": "fixed", "source": src });
    let (s, v) = t.does(resume, body(&t.b, Some("person")));
    assert_eq!((s, code(&v)), (409, act::code::NOTHING_TO_RESUME), "{v}");
    let (s, v) = t.does(act::pause, json!({ "workspace": t.b, "why": "x" }));
    assert_eq!(s, 200, "{v}");
    let (s, v) = t.does(resume, json!({ "workspace": t.b, "why": "fixed" }));
    assert_eq!((s, code(&v)), (400, act::code::SOURCE_REQUIRED), "{v}");
    assert!(beating(&t.b).is_empty());
    let (s, v) = t.does(resume, body(&t.b, Some("person")));
    assert_eq!((s, &v["heartbeatsResumed"]), (200, &json!(["daily"])), "{v}");
    assert_eq!(beating(&t.b), ["daily"]);
    assert!(told(&t.b).last().expect("told").0.contains("heartbeats on again"));
    // No undo of its own: a person turns them off by hand.
    let (s, u) = undo_step(&v["action"]);
    assert_eq!((s, code(&u)), (409, "cant_undo"), "{u}");
    assert_eq!(beating(&t.b), ["daily"]);
}

/// A person's own change of a heartbeat since the pause stands.
#[test]
fn resume_leaves_what_a_person_changed() {
    let t = team();
    heartbeat(&t.b, "daily");
    t.does(act::pause, json!({ "workspace": t.b, "why": "x" }));
    for v in [true, false] {
        let r = crate::heartbeat_other::handle(None, Some(&t.b), "daily", v, &Caller::Owner, "test");
        assert!(r.status.starts_with("200"), "{}", r.body);
    }
    let (s, v) = t.does(resume, json!({ "workspace": t.b, "why": "fixed", "source": "person" }));
    assert_eq!((s, code(&v)), (409, act::code::NOTHING_TO_RESUME), "{v}");
    assert!(beating(&t.b).is_empty(), "off, as the person left it");
}

/// Two agents it manages are connected (with a source) and disconnected
/// (without one), and a person turns each back. Bite: connect without the
/// source.
#[test]
fn two_managed_agents_are_connected_and_disconnected() {
    let t = team();
    let peers = || k2_core::connections::are_local_peers(&t.b, &t.c);
    let body = json!({ "workspace": t.b, "with": t.c, "why": "they hand work over" });
    let (s, v) = t.does(on, body.clone());
    assert_eq!((s, code(&v)), (400, act::code::SOURCE_REQUIRED), "{v}");
    let mut with = body.clone();
    with["source"] = json!("person");
    let (s, v) = t.does(on, with.clone());
    assert_eq!((s, &v["connected"], peers()), (200, &json!(true), true), "{v}");
    let (s, again) = t.does(on, with);
    assert_eq!((s, &again["changed"]), (200, &json!(false)), "{again}");
    // Named the other way round: still the one connection.
    let (s, d) = t.does(off, json!({ "workspace": t.c, "with": t.b, "why": "done" }));
    assert_eq!((s, peers()), (200, false), "{d}");
    // No undo of its own: a person connects them again by hand.
    for step in [&v["action"], &d["action"]] {
        let (s, u) = undo_step(step);
        assert_eq!((s, code(&u), peers()), (409, "cant_undo", false), "{u}");
    }
}

/// Never itself, another admin agent, a Member's agent, a retired one or one
/// on another server, whichever side names it; a rule must cover both.
/// Bites: check only `workspace`; ask the rule for one agent.
#[test]
fn a_connection_is_only_between_agents_it_manages() {
    let t = team();
    let [adm, members, retired] = ["adm", "mem", "ret"].map(|n| seed(&t.e, n).0);
    flag(&adm, true);
    login("mem", R::Member);
    hire("user:mem", &members);
    let me = t.me.workspace_id().to_string();
    for (other, status, want) in [
        (me.as_str(), 403, codes::PERSON_ONLY),
        (adm.as_str(), 403, codes::TARGET_IS_ADMIN),
        (members.as_str(), 403, codes::NO_READ),
        ("sales::other.k2.dev", 403, act::code::REMOTE_TARGET),
        (t.b.as_str(), 400, "bad_request"),
    ] {
        for (a, b) in [(t.b.as_str(), other), (other, t.b.as_str())] {
            for f in [on, off] {
                let (s, v) = t.does(f, json!({ "workspace": a, "with": b, "why": "x", "source": "person" }));
                assert_eq!((s, code(&v)), (status, want), "{a} {b}: {v}");
            }
        }
    }
    let r = crate::agent_retirement_routes::handle_set(Caller::Owner, true, json!({ "q": retired }).to_string().as_bytes(), "test");
    assert!(r.status.starts_with("200"), "{}", r.body);
    let (s, v) = t.does(on, json!({ "workspace": t.b, "with": retired, "why": "x", "source": "person" }));
    assert_eq!((s, code(&v)), (409, "agent_retired"), "{v}");
    // A rule for one of the two isn't enough.
    provenance::set_for_tests(t.me.session_id(), Input::Reader);
    let rule = |agents: Vec<String>| {
        let scope = core::Scope { effect: "allow".into(), switches: vec!["connect".into()], agents, direction: "on".into() };
        core::add_rule(&k2_core::db::shared().lock(), &me, "connect them", &scope, "owner", 1).expect("rule")
    };
    let (one, both) = (rule(vec![t.b.clone()]), rule(vec![t.b.clone(), t.c.clone()]));
    let ask = |id: i64| t.does(on, json!({ "workspace": t.b, "with": t.c, "why": "x", "source": format!("policy:{id}") }));
    let (s, v) = ask(one);
    assert_eq!((s, code(&v)), (409, act::code::POLICY_UNKNOWN), "{v}");
    assert!(!k2_core::connections::are_local_peers(&t.b, &t.c));
    let (s, v) = ask(both);
    assert_eq!(s, 200, "{v}");
}

/// The limits hold for the second agent of a connection as for the first: past
/// one it is refused, and at three times one Admin Agents go off for the
/// server. Bite: answer the burst as a limit.
#[test]
fn a_burst_on_the_second_agent_turns_admin_agents_off_too() {
    let t = team();
    let cap = core::Caps::default().loosen_per_target_hour;
    let step = |outcome: &'static str| core::NewAction { target: &t.c, kind: core::kind::LOOSEN, writer: "access:sim", outcome, why: "w", at: now(), ..Default::default() };
    let ask = |f: fn(&AdminAgentCaller, &[u8]) -> Result<CliResponse, CliResponse>| t.does(f, json!({ "workspace": t.b, "with": t.c, "why": "x", "source": "person" }));
    for _ in 0..cap {
        t.logs(step("applied"));
    }
    let (s, v) = ask(on);
    assert_eq!((s, code(&v)), (429, act::code::CAP), "{v}");
    assert!(stored_server(), "one past a limit only refuses");
    for _ in 0..2 * cap {
        t.logs(step("refused:x"));
    }
    let (s, v) = ask(off);
    assert_eq!((s, &v["changed"]), (200, &json!(false)), "taking a connection away has no limit for each agent: {v}");
    assert!(stored_server());
    let (s, v) = ask(on);
    assert_eq!((s, code(&v)), (429, act::code::BURST), "{v}");
    assert!(!stored_server() && !core::server_on(), "the server switch is off");
    assert!(!k2_core::connections::are_local_peers(&t.b, &t.c));
}
