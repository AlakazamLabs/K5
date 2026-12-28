//! A request of an admin agent that ends without a change, whatever refused
//! it: one row a day with a count, and a loop of them sets off the emergency
//! stop. And a person's own change never waits for one.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use serde_json::json;

use super::super::fixture_tests::*;
use super::super::provenance::{self, Input};
use super::*;

/// Every refusal the routes an admin agent acts through can give, as the
/// sources name it. A new one belongs here: then it is known to be counted.
const OUTCOMES: &[(&str, &str)] = &[
    ("NEEDS_FENCE", NEEDS_FENCE),
    ("UNREADABLE", UNREADABLE),
    ("code::BURST", code::BURST),
    ("code::CAP", code::CAP),
    ("code::NOTHING_TO_RESUME", code::NOTHING_TO_RESUME),
    ("code::NO_CARD", code::NO_CARD),
    ("code::POLICY_UNKNOWN", code::POLICY_UNKNOWN),
    ("code::RECOMMEND_CAP", code::RECOMMEND_CAP),
    ("code::REMOTE_TARGET", code::REMOTE_TARGET),
    ("code::SOURCE_NOT_PERSON", code::SOURCE_NOT_PERSON),
    ("code::SOURCE_REQUIRED", code::SOURCE_REQUIRED),
    ("codes::NEEDS_IDENTITY", codes::NEEDS_IDENTITY),
    ("codes::NOT_AVAILABLE", codes::NOT_AVAILABLE),
    ("codes::NO_READ", codes::NO_READ),
    ("codes::OFF", codes::OFF),
    ("codes::PERSON_ONLY", codes::PERSON_ONLY),
    ("codes::TARGET_IS_ADMIN", codes::TARGET_IS_ADMIN),
    ("codes::UNKNOWN_KEY", codes::UNKNOWN_KEY),
    ("admin_agent_cap", "admin_agent_cap"),
    ("admin_agent_nothing_to_resume", "admin_agent_nothing_to_resume"),
    ("admin_agent_policy_unknown", "admin_agent_policy_unknown"),
    ("admin_hire_name_held", "admin_hire_name_held"),
    ("admin_hire_nested", "admin_hire_nested"),
    ("agent_retired", "agent_retired"),
    ("bad_note", "bad_note"),
    ("bad_request", "bad_request"),
    ("burst", "burst"),
    ("connection", "connection"),
    ("hire", "hire"),
    ("method_not_allowed", "method_not_allowed"),
    ("name_held", "name_held"),
    ("nested", "nested"),
    ("not_found", "not_found"),
    ("note_too_long", "note_too_long"),
    ("refresh", "refresh"),
    ("request_not_pending", "request_not_pending"),
    ("resume", "resume"),
    ("retire", "retire"),
    ("retired", "retired"),
    ("target_is_admin_agent", "target_is_admin_agent"),
    ("usage", "usage"),
    ("workspace_not_found", "workspace_not_found"),
];

const SOURCES: &[(&str, &str)] = &[
    ("act.rs", include_str!("act.rs")),
    ("verbs.rs", include_str!("verbs.rs")),
    ("mod.rs", include_str!("mod.rs")),
];

fn word(piece: &str) -> Option<String> {
    let w = piece.trim().trim_matches('"');
    (!w.is_empty() && w.chars().all(|c| c.is_ascii_alphanumeric() || "_:".contains(c))).then(|| w.to_string())
}

fn status(piece: &str) -> bool {
    let p = piece.trim();
    p.len() == 3 && p.chars().all(|c| c.is_ascii_digit())
}

/// The refusals a source names: what follows a status in a refusal or a
/// tuple, what is logged as `refused:…`, and a `code()` table.
fn named_in(source: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let after = |mark: &'static str| source.match_indices(mark).map(move |(i, _)| &source[i + mark.len()..]);
    for call in ["Refusal::new(", "refuse(", ".refused(", "=> (", "return (", "hint) = ("] {
        for rest in after(call) {
            let pieces: Vec<&str> = rest.splitn(5, ',').collect();
            if let Some(at) = pieces.iter().take(3).position(|p| status(p)) {
                out.extend(pieces.get(at + 1).and_then(|p| word(p)));
            }
        }
    }
    for rest in after("\"refused:") {
        out.extend(rest.split('"').next().and_then(word));
    }
    for rest in after("\"refused:{}\", ") {
        out.extend(rest.split(')').next().and_then(word));
    }
    if let Some(table) = after("pub fn code(&self)").next() {
        let table = table.split("pub fn ").next().unwrap_or(table);
        out.extend(table.match_indices("=> \"").filter_map(|(i, _)| word(table[i + 4..].split('"').next()?)));
    }
    out
}

/// Bite: refuse with a new code somewhere, and leave it out of the list.
#[test]
fn the_list_has_every_refusal_the_sources_name() {
    let listed: BTreeSet<String> = OUTCOMES.iter().map(|(name, _)| name.to_string()).collect();
    let mut named = BTreeSet::new();
    for (file, source) in SOURCES {
        let here = named_in(source);
        let new: Vec<_> = here.difference(&listed).collect();
        assert!(new.is_empty(), "{file} refuses with {new:?}: add it to OUTCOMES, so that it is known to be counted");
        named.extend(here);
    }
    let gone: Vec<_> = listed.difference(&named).collect();
    assert!(gone.is_empty(), "nothing refuses with {gone:?} any more");
    assert!(named_in("return Err(Refusal::new(409, \"brand_new\", format!(").contains("brand_new"), "the scan sees a new one");
}

fn rows(t: &Team) -> Vec<core::Action> {
    core::actions_of(&k2_core::db::shared().lock(), t.me.workspace_id(), None, 100).expect("records")
}

fn forget(t: &Team) {
    k2_core::db::shared().lock().execute("DELETE FROM admin_agent_actions WHERE admin_ws = ?1", [t.me.workspace_id()]).expect("forget");
}

/// Each of them, through each route that may change something, is one row
/// with a count. Bites: count only the ones a step logs itself; leave a route
/// out of `watched`.
#[test]
fn every_refusal_is_one_row_with_a_count() {
    let t = team();
    for (name, code) in OUTCOMES {
        for route in [SET, RETIRE, ANSWER] {
            for _ in 0..3 {
                let r = watched(&t.me, route, || Refusal::new(409, code, "no").response());
                assert!(r.status.starts_with("409"), "{name}: {}", r.body);
            }
            let got = rows(&t);
            assert_eq!(got.iter().map(|a| (a.outcome.clone(), a.writer.as_str(), a.facts.again.count)).collect::<Vec<_>>(), [(format!("refused:{code}"), route, 2)], "{name}");
            forget(&t);
        }
    }
    for body in [json!({ "ok": true, "changed": false }), json!({ "ok": true, "a later form": 1 })] {
        for _ in 0..2 {
            watched(&t.me, CONNECT, || ok(body.clone()));
        }
        assert_eq!(rows(&t).iter().map(|a| (a.outcome.as_str(), a.facts.again.count)).collect::<Vec<_>>(), [(core::ALREADY, 1)], "a 200 that changed nothing: {body}");
        forget(&t);
    }
    watched(&t.me, POLICY_PROPOSE, || ok(json!({ "ok": true })));
    watched(&t.me, SET, || {
        t.logs(core::NewAction { target: &t.b, kind: core::kind::LOOSEN, writer: "access:sim", outcome: "applied", at: now(), ..Default::default() });
        ok(json!({ "ok": true }))
    });
    assert_eq!(rows(&t).len(), 1, "a change is only its own row, a proposal none");
}

/// The real requests, as the agent sends them, until the stop: each ends at
/// three times its number, with one row for all of it. Bite: log the refusal
/// of a missing source before anything counts it, which is the old code.
#[test]
fn a_loop_of_any_refused_request_ends_in_the_stop() {
    let d = core::Caps::default();
    let of_agent = 3 * d.loosen_per_target_hour;
    let of_all = 90;
    for (what, route, body, code, stop) in [
        ("no source", SET, json!({ "switch": "sim", "value": true, "why": "x" }), code::SOURCE_REQUIRED, of_agent),
        ("not its person's words", RESUME, json!({ "why": "x", "source": "person" }), code::SOURCE_NOT_PERSON, of_agent),
        ("an unknown switch", SET, json!({ "switch": "everything", "value": true, "why": "x" }), "bad_request", of_all),
        ("an unknown field", PAUSE, json!({ "why": "x", "force": true }), codes::UNKNOWN_KEY, of_all),
        ("no such agent", SET, json!({ "workspace": "nobody-here", "switch": "sim", "value": true, "why": "x" }), "workspace_not_found", of_all),
        ("on another server", SET, json!({ "workspace": "sales::other.k2.dev", "switch": "sim", "value": true, "why": "x" }), code::REMOTE_TARGET, of_all),
        ("itself", RETIRE, json!({ "workspace": "ITSELF", "why": "x" }), codes::PERSON_ONLY, of_all),
        ("a fence off", SET, json!({ "switch": "fence", "value": false, "why": "x" }), codes::PERSON_ONLY, of_agent),
        ("no reason", CONNECT, json!({}), "usage", of_all),
    ] {
        let t = team();
        provenance::set_for_tests(t.me.session_id(), Input::Reader);
        let mut body = body;
        match body.get("workspace").and_then(Value::as_str) {
            Some("ITSELF") => body["workspace"] = json!(t.me.workspace_id()),
            Some(_) => {}
            None => body["workspace"] = json!(t.b),
        }
        let ask = || {
            let r = watched(&t.me, route, || answer_to(&t.me, route, body.to_string().as_bytes(), ""));
            serde_json::from_str::<Value>(&r.body).expect("json")
        };
        for n in 1..stop {
            let v = ask();
            assert_eq!(v["error"]["code"], json!(code), "{what}, {n}: {v}");
            assert!(stored_server(), "{what}: {n} of {stop}");
        }
        let v = ask();
        assert_eq!(v["error"]["code"], json!(code::BURST), "{what}: {v}");
        assert!(!stored_server(), "{what}: Admin Agents are off");
        let got = rows(&t);
        assert_eq!(got.iter().map(|a| (a.kind == core::kind::BURST, a.facts.again.count)).collect::<Vec<_>>(), [(true, 0), (false, stop - 1)], "{what}: {got:?}");
        let words = super::super::history::words(&got[1]);
        assert!(words.starts_with("Asked to ") && words.ends_with(&format!("({stop} times)")) && !words.contains("can't name"), "{what}: {words}");
    }
}

/// "Make sure every agent has this": 30 agents, 5 switches, all on already, as
/// the agent sends it. 150 requests, 150 rows, and nothing stops. Then one of
/// them over and over does. Bite: count what is so already from the first.
#[test]
fn making_sure_all_agents_have_it_is_no_loop() {
    let t = team();
    let agents: Vec<String> = (0..30).map(|n| seed(&t.e, &format!("a{n}")).0).collect();
    let switches = ["sim", "desktop", "gardens_manage", "projects_manage", "agents_manage"];
    let columns = ["agents_can_use_sim", "agents_can_use_desktop", "agents_can_manage_gardens", "agents_can_manage_projects", "agents_can_manage_agents"];
    k2_core::db::shared().lock().execute(&format!("UPDATE projects SET {} = 1", columns.join(" = 1, ")), []).expect("on");
    let ask = |agent: &str, switch: &str| {
        let body = json!({ "workspace": agent, "switch": switch, "value": true, "why": "all of them need it", "source": "person" }).to_string();
        let r = watched(&t.me, SET, || answer_to(&t.me, SET, body.as_bytes(), ""));
        serde_json::from_str::<Value>(&r.body).expect("json")
    };
    for agent in &agents {
        for switch in switches {
            let v = ask(agent, switch);
            assert_eq!(v["already"], json!(true), "{switch}: {v}");
        }
    }
    assert!(stored_server(), "150 different ones are no loop");
    let n: i64 = k2_core::db::shared().lock().query_row("SELECT COUNT(*) FROM admin_agent_actions WHERE outcome = 'already'", [], |r| r.get(0)).expect("rows");
    assert_eq!(n, 150);
    let stopped = (1..=90).find(|_| ask(&agents[0], "sim")["error"]["code"] == json!(code::BURST));
    assert_eq!(stopped, Some(3 * core::Caps::default().loosen_per_target_hour), "one step again and again");
    assert!(!stored_server());
}

/// A person's change of a switch waits for a step under way, but not
/// noticeably: then it goes through all the same. Bite: wait as an agent does.
#[test]
fn a_persons_change_never_waits_long_for_a_step() {
    let t = team();
    let body = json!({ "toggle": "sim", "workspace": t.b, "value": false }).to_string();
    let sim = || k2_core::db::shared().lock().query_row("SELECT agents_can_use_sim FROM projects WHERE id = ?1", [&t.b], |r| r.get::<_, i64>(0)).expect("sim");
    k2_core::db::shared().lock().execute("UPDATE projects SET agents_can_use_sim = 1 WHERE id = ?1", [&t.b]).expect("on");
    let (held, hold) = std::sync::mpsc::channel();
    let step = std::thread::spawn(move || {
        let _one = undo::one_at_a_time();
        held.send(()).expect("held");
        std::thread::sleep(Duration::from_secs(4));
    });
    hold.recv().expect("a step is under way");
    let began = Instant::now();
    let r = crate::agent_access::set_route(Caller::Owner, None, body.as_bytes(), "test");
    let took = began.elapsed();
    assert!(r.status.starts_with("200"), "{}", r.body);
    assert_eq!(sim(), 0, "the change is made");
    assert!(took >= Duration::from_millis(250), "it gives the step its chance: {took:?}");
    assert!(took < Duration::from_secs(3) && !step.is_finished(), "it doesn't wait for the step's end: {took:?}");
    step.join().expect("the step");
}

/// A made-up core never makes the same request look like a new one: it is
/// refused before anything is written of it, each time counts, and the stop
/// comes. A real core goes through. Bites: check it only for `app_core`; or
/// not at all, which is the old code.
#[test]
fn a_made_up_core_is_refused_and_counted_as_one() {
    for switch in ["sim", "app_core"] {
        let t = team();
        let ask = |core: &str| {
            let body = json!({ "workspace": t.b, "switch": switch, "value": false, "why": "x", "core": core }).to_string();
            let r = watched(&t.me, SET, || answer_to(&t.me, SET, body.as_bytes(), ""));
            serde_json::from_str::<Value>(&r.body).expect("json")
        };
        for n in 1..90 {
            let v = ask(&format!("made-up-{n}"));
            assert_eq!(v["error"]["code"], json!("bad_request"), "{switch}, {n}: {v}");
        }
        let got = rows(&t);
        assert_eq!(got.iter().map(|a| a.facts.again.count).collect::<Vec<_>>(), [88], "{switch}: one row: {got:?}");
        assert!(!format!("{got:?}").contains("made-up"), "{switch}: nothing of its text is kept");
        assert_eq!(ask("one-more")["error"]["code"], json!(code::BURST), "{switch}");
    }
    let t = team();
    let (s, v) = t.does(set, json!({ "workspace": t.b, "switch": "app_core", "value": false, "why": "x", "core": "mail" }));
    assert_eq!((s, &v["already"]), (200, &json!(true)), "{v}");
}
