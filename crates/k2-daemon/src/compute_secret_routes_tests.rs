//! `k2 compute secrets`: the owner's two calls with one confirm between
//! them, what an agent may see and take back, and who may do neither.
//! Temp HOME, test DB and vault.

use k2_core::connect_users::Role;

use super::*;
use crate::compute_node_taken::tests::{node, secret, share, shared, ws};

fn call(path: &str, who: &Who, body: Value) -> R<Value> {
    handle(path, who, body.to_string().as_bytes(), &HashMap::new())
}

fn listed(who: &Who, q: &[(&str, &str)]) -> R<Value> {
    handle(LIST, who, b"", &q.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect())
}

fn agent(ws: &str) -> Who {
    Who::Agent { project_id: ws.into(), session_id: "s-1".into() }
}

fn proof(plan: &Value, actor: &Actor) -> String {
    let (bound, words, whole) = confirm_step(actor, plan["plan"].as_str()).expect("waits");
    assert!(words.chars().count() <= 160 && whole.starts_with(&words), "{words}");
    for row in plan["list"].as_array().expect("list") {
        assert!(whole.contains(row.as_str().expect("row")), "the phone's card names {row}: {whole}");
    }
    crate::vault::get().expect("vault").confirm.mint(CONFIRM, Some(&bound), &actor.stamp(), "local-auth")
}

#[test]
fn the_owner_confirms_a_whole_list_once() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    crate::vault::ensure_test_vault();
    let (a, handle_a) = ws("csa");
    let (n1, n2) = (node("sec-n1", "fp-sec-1", &[&a]), node("sec-n2", "fp-sec-2", &[&a]));
    for s in ["KEY_A", "KEY_B", "KEY_C"] {
        secret(&a, s);
    }
    let want = json!({ "workspace": handle_a, "shares": ["KEY_A,KEY_B@sec-n1,sec-n2", "KEY_C@sec-n1"] });
    let plan = call(ADD, &Who::Owner, want.clone()).expect("a plan");
    assert_eq!((&plan["size"], plan["list"].as_array().map(Vec::len)), (&json!("3 secrets on 2 machines, 5 shares"), Some(3)), "{plan}");
    assert!(shared(&a, &n1.id).is_empty(), "nothing yet");
    let id = plan["plan"].as_str().expect("id").to_string();

    // Without a proof, or with one for something else: nothing. A wrong
    // proof uses the plan up.
    assert_eq!(call(ADD, &Who::Owner, json!({ "plan": id })).expect_err("no proof").code, "vault_confirm_required");
    let wrong = crate::vault::get().expect("vault").confirm.mint(CONFIRM, Some(&id), "owner", "local-auth");
    assert_eq!(call(ADD, &Who::Owner, json!({ "plan": id, "confirmToken": wrong })).expect_err("not this list's").code, "vault_confirm_required");
    let late = crate::vault::get().expect("vault").confirm.mint(CONFIRM, Some(&id), "owner", "local-auth");
    assert_eq!(call(ADD, &Who::Owner, json!({ "plan": id, "confirmToken": late })).expect_err("used up").code, "plan_gone");
    assert!(shared(&a, &n1.id).is_empty());

    let plan = call(ADD, &Who::Owner, want.clone()).expect("a plan");
    let token = proof(&plan, &Actor::Owner);
    let done = call(ADD, &Who::Owner, json!({ "plan": plan["plan"], "confirmToken": token })).expect("shared");
    assert_eq!(done["made"], 5, "{done}");
    assert_eq!((shared(&a, &n1.id), shared(&a, &n2.id)), (vec!["KEY_A".into(), "KEY_B".into(), "KEY_C".into()], vec!["KEY_A".to_string(), "KEY_B".into()]));
    let lines = k2_core::auth_audit::read_all().expect("audit").into_iter().filter(|e| e["event"] == AUDIT_EVENT).count();
    assert_eq!(lines, 5, "one line per share");
    let again = call(ADD, &Who::Owner, want).expect("all there");
    assert_eq!((&again["made"], again.get("plan")), (&json!(0), None), "{again}");
}

/// A plan is its caller's: another person, or the same login in another
/// session, neither confirms nor uses it. An Admin and an agent make none.
#[test]
fn a_list_is_its_owners_alone() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    crate::vault::ensure_test_vault();
    let (a, handle_a) = ws("csb");
    node("sec-n3", "fp-sec-3", &[&a]);
    secret(&a, "KEY_A");
    let want = json!({ "workspace": handle_a, "shares": ["KEY_A@sec-n3"] });
    let (ada, adam) = (Who::Login { username: "ada".into(), role: Role::Owner }, Who::Login { username: "adam".into(), role: Role::Admin });
    let actor = Actor::Login { username: "ada".into(), role: k2_vault::Role::Owner };
    let peer = |b: &str| request_peer::Peer { bind: format!("@login:{b}"), asker: None };
    let plan = request_peer::scoped(peer("one"), || call(ADD, &ada, want.clone())).expect("a plan");
    let id = plan["plan"].as_str();
    assert!(confirm_step(&Actor::Owner, id).is_err(), "the owner token isn't ada");
    assert!(request_peer::scoped(peer("two"), || confirm_step(&actor, id)).is_err(), "another session");
    let token = request_peer::scoped(peer("one"), || proof(&plan, &actor));
    assert_eq!(request_peer::scoped(peer("two"), || call(ADD, &ada, json!({ "plan": id, "confirmToken": token }))).expect_err("another session").code, "plan_gone");
    request_peer::scoped(peer("one"), || call(ADD, &ada, json!({ "plan": id, "confirmToken": token }))).expect("her own");

    assert_eq!(call(ADD, &adam, want.clone()).expect_err("an Admin").status, 403);
    assert_eq!(confirm_step(&Actor::Login { username: "adam".into(), role: k2_vault::Role::Admin }, id).expect_err("an Admin").code, "owner_only");
    assert_eq!(call(ADD, &agent(&a), want).expect_err("cards are off").code, "compute_secrets_needs_person");
}

/// A name that means another machine by the second call: nothing is shared.
#[test]
fn a_machine_removed_after_the_list_was_shown_ends_it() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    crate::vault::ensure_test_vault();
    let (a, handle_a) = ws("csc");
    let (n, other) = (node("sec-n4", "fp-sec-4", &[&a]), node("sec-n5", "fp-sec-5", &[&a]));
    secret(&a, "KEY_A");
    let plan = call(ADD, &Who::Owner, json!({ "workspace": handle_a, "shares": ["KEY_A@sec-n4,sec-n5"] })).expect("a plan");
    let token = proof(&plan, &Actor::Owner);
    crate::compute_routes::remove_now("owner", &n).expect("removed");
    let e = call(ADD, &Who::Owner, json!({ "plan": plan["plan"], "confirmToken": token })).expect_err("gone");
    assert_eq!((e.status, e.code), (409, "stale"));
    assert!(shared(&a, &other.id).is_empty(), "not the other one either");
}

#[test]
fn an_agent_sees_and_takes_back_its_own_only() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    crate::vault::ensure_test_vault();
    let ((a, _), (b, handle_b)) = (ws("csd"), ws("cse"));
    let n = node("sec-n6", "fp-sec-6", &[&a, &b]);
    let (ka, kb) = (secret(&a, "KEY_A"), secret(&b, "KEY_B"));
    let server = {
        let mut r = k2_vault::PutRequest::new(k2_vault::Namespace::User, k2_vault::Scope::server(), format!("SRV_{}", &uuid::Uuid::new_v4().simple().to_string()[..6]).to_uppercase(), k2_vault::Kind::Generic);
        r.delivery_ceiling = Some(k2_vault::Delivery::Env);
        crate::vault::get().expect("vault").put(r, k2_vault::SecretBytes::from_slice(b"k2test-NOT-REAL"), &Actor::Owner).expect("put").meta
    };
    share(&ka, &a, &n.id);
    share(&ka, &a, "*");
    share(&server.id, &a, &n.id);
    share(&kb, &b, &n.id);

    let v = listed(&agent(&a), &[]).expect("its own");
    let got: Vec<(&str, &str)> = v["shares"].as_array().expect("shares").iter().map(|r| (r["secret"].as_str().expect("s"), r["node"].as_str().expect("n"))).collect();
    assert_eq!(got, [("KEY_A", "*"), ("KEY_A", "sec-n6"), (server.name.as_str(), "sec-n6")], "{v}");
    assert!(!v.to_string().contains("NOT-REAL"), "never a value");
    assert_eq!(listed(&agent(&a), &[("workspace", &handle_b)]).expect_err("another's").status, 403);
    assert!(listed(&Who::Login { username: "mia".into(), role: Role::Member }, &[("workspace", &handle_b)]).is_err(), "a Member");

    // One it doesn't have, its own or another's: nothing goes, and both
    // read the same.
    for no in ["KEY_B", "NO_KEY"] {
        let e = call(REMOVE, &agent(&a), json!({ "shares": [format!("KEY_A,{no}@sec-n6")] })).expect_err("not shared");
        assert_eq!((e.status, e.code), (404, "not_shared"));
        assert!(e.hint.contains(&format!("for {no}@sec-n6 (")), "{}", e.hint);
    }
    assert_eq!(shared(&a, &n.id).len(), 2);
    let out = call(REMOVE, &agent(&a), json!({ "shares": [format!("KEY_A,k2v://server/{}@sec-n6", server.name)] })).expect("its own");
    assert_eq!(out["removed"].as_array().map(Vec::len), Some(2), "{out}");
    assert!(shared(&a, &n.id).is_empty());
    assert_eq!((shared(&a, "*"), shared(&b, &n.id)), (vec!["KEY_A".to_string()], vec!["KEY_B".to_string()]), "never the one for every machine, nor another's");
}

/// Few lists wait at a time: a caller's next one takes the place of its own
/// oldest, and a full store turns a newcomer away instead of dropping
/// somebody's.
#[test]
fn the_lists_that_wait_are_few() {
    // Alone with the one store: TempHome lets one such test run at a time.
    let _home = crate::test_support::TempHome::new();
    plans().clear();
    let list = || List { ws_id: "w".into(), ws_handle: "w".into(), entries: vec![] };
    let of = |caller: &str| plans().values().filter(|p| p.caller == caller).count();
    for _ in 0..=PLANS_PER_CALLER {
        keep("one", vec![], list()).expect("kept");
    }
    assert_eq!(of("one"), PLANS_PER_CALLER);
    for i in 0..PLANS_MAX - PLANS_PER_CALLER {
        keep(&format!("other-{i}"), vec![], list()).expect("kept");
    }
    assert_eq!(keep("late", vec![], list()).expect_err("full").code, "too_many_plans");
    assert_eq!(plans().len(), PLANS_MAX);
    assert_eq!(of("one"), PLANS_PER_CALLER);
    for p in plans().values_mut() {
        p.expires = 0;
    }
    keep("late", vec![], list()).expect("the old ones ran out");
    assert_eq!(plans().len(), 1);
    plans().clear();
}

/// Who else sees and takes back: the owner and an Admin any workspace's, a
/// Member none; one machine's alone when asked.
#[test]
fn people_see_and_take_back_any_workspaces() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    crate::vault::ensure_test_vault();
    let (a, handle) = ws("csf");
    let (n7, n8) = (node("sec-n7", "fp-sec-7", &[&a]), node("sec-n8", "fp-sec-8", &[&a]));
    let (ka, kb) = (secret(&a, "KEY_A"), secret(&a, "KEY_B"));
    for (k, n) in [(&ka, &n7), (&kb, &n7), (&ka, &n8)] {
        share(k, &a, &n.id);
    }
    let login = |name: &str, role| Who::Login { username: name.into(), role };
    let (admin, member) = (login("adam", Role::Admin), login("mia", Role::Member));
    let q = [("workspace", handle.as_str()), ("node", "sec-n7")];
    for who in [&Who::Owner, &admin] {
        assert_eq!(listed(who, &q).expect("any").get("shares").and_then(Value::as_array).map(Vec::len), Some(2));
    }
    let gone = |x: &str| json!({ "workspace": handle, "shares": [x] });
    assert_eq!(listed(&member, &q).expect_err("a Member").status, 403);
    assert_eq!(call(REMOVE, &member, gone("KEY_A@sec-n7")).expect_err("a Member").status, 403);
    call(REMOVE, &admin, gone("KEY_A@sec-n7")).expect("an Admin");
    call(REMOVE, &Who::Owner, gone("KEY_B@sec-n7")).expect("the owner");
    assert_eq!((shared(&a, &n7.id).len(), shared(&a, &n8.id)), (0, vec!["KEY_A".to_string()]));
}

/// The vault is replaced while the second call waits for its turn: its proof
/// was for the vault that went, so nothing is shared.
#[test]
fn a_list_waits_for_a_vault_being_replaced() {
    let _home = crate::test_support::TempHome::new();
    let db = k2_core::db::scoped_for_test();
    crate::vault::ensure_test_vault();
    let (a, handle) = ws("csg");
    let n = node("sec-n9", "fp-sec-9", &[&a]);
    secret(&a, "KEY_A");
    let plan = call(ADD, &Who::Owner, json!({ "workspace": handle, "shares": ["KEY_A@sec-n9"] })).expect("a plan");
    let second = json!({ "plan": plan["plan"], "confirmToken": proof(&plan, &Actor::Owner) });
    let lock = crate::compute_node_taken::hold();
    let handle = db.handle();
    let t = std::thread::spawn(move || k2_core::db::with_scoped_handle(handle, || call(ADD, &Who::Owner, second).map_err(|e| e.code)));
    std::thread::sleep(std::time::Duration::from_millis(300));
    crate::compute_node_taken::tests::put_in_place();
    drop(lock);
    assert_eq!(t.join().expect("thread").expect_err("not with the old proof"), "vault_confirm_required");
    assert!(shared(&a, &n.id).is_empty());
}

/// The vault can't let go of an earlier share when the second call comes: the
/// list and its proof stay good for the next try.
#[test]
fn a_list_that_has_to_wait_keeps_its_proof() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    crate::vault::ensure_test_vault();
    let (a, handle) = ws("csh");
    let n = node("sec-n10", "fp-sec-10", &[&a]);
    secret(&a, "KEY_A");
    let plan = call(ADD, &Who::Owner, json!({ "workspace": handle, "shares": ["KEY_A@sec-n10"] })).expect("a plan");
    let second = json!({ "plan": plan["plan"], "confirmToken": proof(&plan, &Actor::Owner) });
    let marks = k2_core::compute::compute_dir().join("shares-to-remove.json");
    std::fs::create_dir_all(marks.parent().expect("dir")).expect("dir");
    std::fs::write(&marks, b"not json").expect("unreadable");
    assert_eq!(call(ADD, &Who::Owner, second.clone()).expect_err("it waits").code, crate::compute_node_taken::LEFT);
    std::fs::remove_file(&marks).expect("readable again");
    assert_eq!(call(ADD, &Who::Owner, second).expect("the same again")["made"], 1);
    assert_eq!(shared(&a, &n.id), ["KEY_A"]);
}
