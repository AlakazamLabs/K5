//! An admin agent's caps, read by Owners and Admins and set by the Owner.

use k2_core::connect_users::Role as R;

use super::super::fixture_tests::*;
use super::*;
use crate::sidecar_routes::Caller;

fn cap(v: &Value, key: &str) -> Value {
    v["caps"].as_array().expect("caps").iter().find(|c| c["key"] == key).unwrap_or_else(|| panic!("no {key}: {v}")).clone()
}

/// Every cap has a label, its number, its most and what is used; the Owner
/// lowers one, and it counts at once; 0 is a number too. Bites: read the
/// defaults in `document`; leave `used` at 0.
#[test]
fn the_owner_reads_and_sets_the_caps() {
    let t = team();
    let me = t.me.workspace_id().to_string();
    let get = |who| read(routes::CAPS, who, &format!("workspace={me}"));
    let set = |who, caps: Value| call(routes::CAPS, who, true, json!({ "workspace": me, "caps": caps }));
    let (s, v) = get(Caller::Owner);
    assert_eq!(s, 200, "{v}");
    let most = numbers(&Caps::default()).expect("caps");
    assert_eq!(v["caps"].as_array().map(Vec::len), Some(most.len()), "every cap is there: {v}");
    for c in v["caps"].as_array().expect("caps") {
        assert!(c["max"].is_u64() && c["value"] == c["max"] && c["used"] == 0 && !c["label"].as_str().expect("label").is_empty(), "{c}");
    }
    for ws in [&t.b, &t.b, &t.c] {
        t.logs(core::NewAction { target: ws, kind: kind::LOOSEN, writer: "access:sim", value: Some(true), outcome: "applied", at: routes::now(), ..Default::default() });
    }
    let (s, v) = set(login("own", R::Owner), json!({ "loosenPerHour": 3, "hiresPerDay": 0 }));
    assert_eq!(s, 200, "{v}");
    assert_eq!(cap(&v, "loosenPerHour"), json!({ "key": "loosenPerHour", "label": "Permissions it turns on, per hour", "value": 3, "max": 10, "used": 3 }));
    assert_eq!(cap(&v, "loosenPerTargetHour")["used"], 2, "the most on any one agent");
    assert_eq!(cap(&v, "hiresPerDay")["value"], 0);
    assert_eq!(cap(&v, "tightenPerHour")["value"], 30, "the others stay");
    let (s, v) = t.does(super::super::act::set, json!({ "workspace": t.c, "switch": "desktop", "value": true, "why": "x", "source": "person" }));
    assert_ne!((s, &v["applied"]), (200, &json!(true)), "it counts at once: {v}");
    // An Admin reads, and sets nothing.
    let adm = login("adm", R::Admin);
    assert_eq!(get(adm.clone()).0, 200);
    let (s, v) = set(adm, json!({ "loosenPerHour": 10 }));
    assert_eq!((s, code(&v)), (403, codes::OWNER_ONLY), "{v}");
}

/// A cap above the most, an unknown one or no number changes nothing, also
/// where another one in the same request is fine. Bite: clamp instead of
/// refusing.
#[test]
fn a_cap_that_cant_be_changes_nothing() {
    let t = team();
    let me = t.me.workspace_id().to_string();
    for (caps, status, want) in [
        (json!({ "hiresPerHour": 1, "loosenPerHour": 11 }), 400, CAP_TOO_HIGH),
        (json!({ "hiresPerHour": 1, "everything": 1 }), 400, codes::UNKNOWN_KEY),
        (json!({ "hiresPerHour": -1 }), 400, "bad_request"),
        (json!({ "hiresPerHour": "1" }), 400, "bad_request"),
        (json!({}), 400, "bad_request"),
    ] {
        let (s, v) = call(routes::CAPS, Caller::Owner, true, json!({ "workspace": me, "caps": caps }));
        assert_eq!((s, code(&v)), (status, want), "{v}");
    }
    let stored = core::caps_stored(&k2_core::db::shared().lock(), &me).expect("read");
    assert_eq!(stored, Caps::default());
    let (s, v) = call(routes::CAPS, Caller::Owner, true, json!({ "workspace": t.b, "caps": { "hiresPerHour": 1 } }));
    assert_eq!((s, code(&v)), (409, NOT_ADMIN_AGENT), "{v}");
}

/// Caps that can't be read allow nothing, say so, and can be set again.
/// Bite: fall back to the defaults.
#[test]
fn unreadable_caps_allow_nothing_and_say_so() {
    let t = team();
    let me = t.me.workspace_id().to_string();
    k2_core::db::shared().lock().execute("UPDATE admin_agents SET caps_json = 'no json' WHERE workspace_id = ?1", [&me]).expect("break");
    let (s, v) = read(routes::CAPS, Caller::Owner, &format!("workspace={me}"));
    assert_eq!((s, &v["unreadable"]), (200, &json!(true)), "{v}");
    assert_eq!(cap(&v, "loosenPerHour")["value"], 0);
    let (s, v) = t.does(super::super::act::set, json!({ "workspace": t.b, "switch": "sim", "value": true, "why": "x", "source": "person" }));
    assert_ne!((s, &v["applied"]), (200, &json!(true)), "{v}");
    let (s, v) = call(routes::CAPS, Caller::Owner, true, json!({ "workspace": me, "caps": { "loosenPerHour": 5 } }));
    assert_eq!((s, v.get("unreadable"), &cap(&v, "loosenPerHour")["value"]), (200, None, &json!(5)), "{v}");
}

/// An Owner's 0 refuses every try, says who set it, and leaves the admin
/// agents of this server on; what turns a permission on goes to a person,
/// with the same words. Bites: measure the stop by the lowered cap; leave
/// out `with_limit`.
#[test]
fn a_cap_an_owner_set_to_0_refuses_and_says_who_set_it() {
    let t = team();
    let me = t.me.workspace_id().to_string();
    let (s, v) = call(routes::CAPS, Caller::Owner, true, json!({ "workspace": me, "caps": { "tightenPerHour": 0, "loosenPerHour": 0, "retiresPerDay": 0 } }));
    assert_eq!(s, 200, "{v}");
    k2_core::db::shared().lock().execute("UPDATE projects SET agents_can_use_sim = 1 WHERE id = ?1", [&t.b]).expect("something to turn off");
    let hint = |v: &Value| v["error"]["hint"].as_str().unwrap_or("").to_string();
    for n in 1..=5 {
        let (s, v) = t.does(super::super::act::set, json!({ "workspace": t.b, "switch": "sim", "value": false, "why": "x" }));
        assert_eq!((s, code(&v)), (429, super::super::act::code::CAP), "try {n}: {v}");
        assert!(hint(&v).contains("an Owner set your limit tightenPerHour to 0"), "{v}");
        let (_, v) = t.does(super::super::act::set, json!({ "workspace": t.c, "switch": "sim", "value": true, "why": "x", "source": "person" }));
        assert_ne!(v["applied"], json!(true), "try {n}: {v}");
        assert!(v["limit"].as_str().is_some_and(|l| l.contains("an Owner set your limit loosenPerHour to 0")), "try {n}: {v}");
    }
    assert!(stored_server(), "refused tries at a cap of 0 are no emergency");
}

/// A cap nobody lowered isn't blamed on an Owner, and one that can't be read
/// says so. Bite: `CapSetBy::Owner` for every cap.
#[test]
fn a_cap_names_who_set_it() {
    let words = |caps: &str| {
        let t = team();
        let me = t.me.workspace_id().to_string();
        let db = k2_core::db::shared();
        db.lock().execute("UPDATE admin_agents SET caps_json = ?1 WHERE workspace_id = ?2", [caps, me.as_str()]).expect("caps");
        for _ in 0..3 {
            t.logs(core::NewAction { target: &t.b, kind: kind::HIRE, writer: "agent.hire", value: Some(true), outcome: "applied", at: 10_000, ..Default::default() });
        }
        let check = core::check_caps(&db.lock(), &me, &t.c, kind::HIRE, 10_000);
        match check {
            core::CapCheck::Over(l) => l.words(),
            other => panic!("{caps}: {other:?}"),
        }
    };
    let standard = words("{}");
    assert!(standard.contains("hiresPerHour, which is 3 for every") && !standard.contains("Owner"), "{standard}");
    let lowered = words(r#"{"hiresPerHour": 2}"#);
    assert!(lowered.contains("which an Owner set to 2"), "{lowered}");
    let broken = words("no json");
    assert!(broken.contains("can't be read") && !broken.contains("Owner"), "{broken}");
}
