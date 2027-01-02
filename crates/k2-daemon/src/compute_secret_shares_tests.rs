//! What people type for a list of shares, and the one form it has.

use super::*;

fn texts(groups: &[&str]) -> Result<Vec<String>, String> {
    parse(&groups.iter().map(|g| g.to_string()).collect::<Vec<_>>()).map(|l| l.iter().map(Item::text).collect())
}

#[test]
fn groups_name_every_share_once() {
    assert_eq!(texts(&["A,B=X@n1,n2", "C@n1", "A@n1"]).expect("a list"), ["A@n1", "B=X@n1", "A@n2", "B=X@n2", "C@n1"]);
    assert_eq!(texts(&["k2v://server/NPM=TOKEN@n1"]).expect("a reference"), ["k2v://server/NPM=TOKEN@n1"]);
    assert_eq!(texts(&[" A , B @ n1 "]).expect("spaces"), ["A@n1", "B@n1"]);
}

#[test]
fn what_isnt_a_share_is_refused() {
    for bad in ["", "A", "@n1", "A@", "A@n1,", ",A@n1", "A@N1", "A@n 1", "A=@n1", "A=B=C@n1", "A@*", "A@ws/n1", "A@lane:x", "A/B@n1", "A@n1\nB@n2"] {
        assert!(texts(&[bad]).is_err(), "{bad:?}");
    }
    assert!(texts(&[]).is_err());
    let many = (0..MAX_SHARES).map(|i| format!("K{i}")).collect::<Vec<_>>().join(",");
    assert_eq!(texts(&[&format!("{many}@n1")]).expect("as many as it holds").len(), MAX_SHARES);
    assert!(texts(&[&format!("{many}@n1"), "ONE_MORE@n1"]).is_err());
    // Repeats count as typed, so nothing long is ever multiplied out.
    let same = |n: usize, x: &str| vec![x; n].join(",");
    for long in [vec![format!("{}@n1", same(33, "A"))], vec![format!("A@{}", same(33, "n1"))], vec!["A@n1".to_string(); 33], vec![format!("{}@{}", same(200_000, "a"), same(200_000, "n"))]] {
        assert!(parse(&long).expect_err("too long").contains("at most 32"));
    }
}

#[test]
fn a_name_is_judged_by_its_form() {
    for ok in ["GH_ACCESS_TOKEN", "REFRESH_TOKEN", &"K".repeat(64), "a.b-c_1", "k2v://server/NPM"] {
        assert!(name_ok(ok), "{ok}");
    }
    for (env, ok) in [("DEPLOY_ACCESS_TOKEN", true), ("A_LONG_NAME_OF_MANY_WORDS_FOR_ONE_KEY_OF_OURS", true), (&"A1B2".repeat(10), false), ("lower", false)] {
        assert_eq!(env_ok(env).is_ok(), ok, "{env}");
    }
    for bad in ["", "A B", &"K".repeat(65), "A{ws}", &format!("ghp_{}", "a1B2".repeat(9)), &format!("sk-ant-{}", "a1B2".repeat(9))] {
        assert!(!name_ok(bad), "{bad}");
    }
}

/// A run that lacks several secrets is told the one list that asks for all
/// of them, as `parse` takes it; one that lacks one, its own line.
#[test]
fn a_refused_run_names_every_missing_share() {
    use crate::compute_secrets::{not_granted, Ask, Found};
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let n = crate::compute_node_taken::tests::node("lack-n1", "fp-lack-1", &[]);
    let found = |name: &str, env: &str, there: bool| {
        let f = Found { ask: Ask { name: name.into(), env: None }, secret_id: format!("id-{name}"), secret_name: name.into(), scope_arg: "ws:shop".into() };
        (f, env.to_string(), there)
    };
    let all = [found("GH", "GH_ENV", false), found("THERE", "THERE", true), found("NPM", "NPM", false)];
    let shares = |lacks: &[(Found, String, bool)]| not_granted(lacks, "shop", &n).expect("refused").extra.expect("fields").get("shares").and_then(|v| v.as_str().map(str::to_string));
    let list = shares(&all).expect("a list");
    assert_eq!(list, "GH=GH_ENV@lack-n1,NPM@lack-n1");
    // The card's values are split at the commas.
    assert_eq!(texts(&list.split(',').collect::<Vec<_>>()).expect("it can be asked"), ["GH=GH_ENV@lack-n1", "NPM@lack-n1"]);
    assert_eq!(shares(&all[..2]), None);
}

/// A machine nobody confirmed here gets no share, nor does a removed one.
#[test]
fn only_a_confirmed_machine_is_shared_with() {
    use crate::compute_node_taken::tests::{node, ws};
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    crate::vault::ensure_test_vault();
    let (a, _) = ws("ngk");
    let (known, lost) = (node("gone-n10", "fp-gone-10", &[&a]), node("gone-n11", "fp-gone-11", &[&a]));
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::insert_pending_node(&conn, "waits", "gone-n12", "fp-gone-12", "pem", &std::collections::BTreeMap::new(), "owner", "123456", 1).expect("node");
    }
    crate::compute_routes::remove_now("owner", &lost).expect("removed");
    let may = |node: &str| crate::compute_secrets::share_lock(&a, &Consumer::compute(&a, node)).map(|_| ()).map_err(|e| e.code);
    assert_eq!((may(&known.id), may("*")), (Ok(()), Ok(())));
    let gone = crate::compute_secrets::share_lock("no-such-workspace", &Consumer::compute("no-such-workspace", &known.id)).map(|_| ());
    assert_eq!(gone.expect_err("its workspace is gone").status, 404);
    assert_eq!((may("waits"), may(&lost.id)), (Err("not_active"), Err("not_active")));
}

/// What the node last said of itself counts while it is away: one that takes
/// no secrets is refused, and so is another owner's that takes them only
/// under a lane. Another owner's machine that takes them is fine, with one
/// line saying whose it is.
#[test]
fn a_machine_that_would_not_take_it_is_refused() {
    use crate::compute_node_taken::tests::{node, ws};
    use k2_core::compute::proto::frames;
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let (a, handle) = ws("cso");
    let said = |id: &str, features: &[&str]| {
        let offer = frames::Offer {
            share: None,
            revision: 1,
            control: frames::Control::Active,
            control_by: None,
            control_at: None,
            availability: frames::Availability { ok: true, reasons: vec![] },
            caps: frames::Caps { cpu_millis: 8000, mem_bytes: 8 << 30, disk_budget_bytes: 100 << 30, hard: true, gpus: 0 },
            free: frames::Free { cpu_millis: 8000, mem_bytes: 8 << 30, disk_free_bytes: 500 << 30, gpus: 0 },
            slots: vec![],
            running: 0,
            parallel_max: 1,
            refusal: None,
            labels: [("os".to_string(), "linux".to_string())].into(),
            tools: BTreeMap::new(),
            protocol: 9,
            boot_id: "b".into(),
            ledger_id: "l".into(),
            node_version: "0.47.9".into(),
            features: features.iter().map(|f| f.to_string()).collect(),
            host: None,
            pkg: None,
            sim: None,
        };
        store::store_offer(&k2_core::db::shared().lock(), id, &offer, 5);
    };
    let (own, theirs) = (node("say-n1", "fp-say-1", &[&a]), node("say-n2", "fp-say-2", &[&a]));
    k2_core::db::shared().lock().execute("UPDATE compute_nodes SET role = 'tenant', owner_label = 'host.example' WHERE id = ?1", [&theirs.id]).expect("another owner's");
    let may = |name: &str| usable_node(&a, &handle, name);
    for n in [&own, &theirs] {
        said(&n.id, &["job-wall"]);
        assert!(may(&n.name).expect_err("takes none").contains("takes no secrets from this server"));
        said(&n.id, &[psecret::FEATURE_SECRET_ENV]);
        may(&n.name).expect("takes them");
    }
    said(&theirs.id, &[psecret::FEATURE_SECRET_ENV, FEATURE_LANE_SECRETS]);
    assert!(may("say-n2").is_err(), "only under a lane");
    let all = [may("say-n1").expect("own"), store::node_by_id(&k2_core::db::shared().lock(), &theirs.id).expect("row")];
    assert_eq!(owners_line(all.iter()).as_deref(), Some("Another owner's machines: say-n2 (host.example). Their owner can see what runs there."));
    assert_eq!(owners_line(all[..1].iter()), None);
}

/// A machine's id means that machine, also when another one is named like it
/// (no new one can be).
#[test]
fn an_id_never_means_another_machine() {
    use crate::compute_node_taken::tests::{node, ws};
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let (a, _) = ws("csq");
    let (right, wrong) = (node("idn-1", "fp-idn-1", &[&a]), node("idn-2", "fp-idn-2", &[&a]));
    k2_core::db::shared().lock().execute("UPDATE compute_nodes SET name = ?2 WHERE id = ?1", [&wrong.id, &right.id]).expect("named so before");
    let c = crate::compute_secrets::consumer(&format!("{a}/{}", right.id), None).expect("found");
    assert_eq!(c.compute_parts().map(|(_, n)| n.to_string()), Some(right.id.clone()));
    let e = crate::compute_node_taken::node_rename(&crate::caller_who::Who::Owner, json!({ "node": "idn-1", "name": right.id }).to_string().as_bytes(), None);
    assert!(e.is_err());
}
