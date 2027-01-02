//! `vault.grant-compute` (0.46.20): an agent's `compute run --secret` on a
//! node no grant covers teaches the card; the card names the secret, its
//! description, the node and the env name, never the value; only the owner
//! allows it, on any device, with a fresh vault confirm bound to exactly
//! this ask; Allow makes the CLI's
//! own grant through the grant route, audited with the card; a node off the
//! workspace's list, another workspace's node or secret, Deny and a stale
//! card change nothing. Test vault (fake key store), test DB, temp HOME; no
//! real agent is woken (turns go to `inject`'s sink).

use std::collections::HashMap;

use k2_core::connect_users::Role;
use k2_core::permission::catalog::{ConfirmAction, Floor, Proof};
use k2_vault::{AuditQuery, Consumer, Delivery, Kind, Namespace, PutRequest, Scope, SecretBytes};
use serde_json::{json, Value};

use super::super::held::tests::{answer_as, apply_as, ask, ask_ok, below_floor, card_of, id_of, last_turn, login, refused_code, row, seed, still_open_for, view, Ws};
use super::*;
use crate::compute_secrets::{Ask, Found};
use k2_core::brand::CLI_NAME;
use k2_core::compute::store;
use crate::vault::actor::{Channel, VaultCaller};

/// The fake value: never on a card, a turn or an audit line, nor its start.
const VALUE: &str = "zq7Xv9-k2test-compute-card-NOT-REAL-4471";
const DESC: &str = "Deploy key for the staging bucket";

fn uniq(prefix: &str) -> String {
    format!("{prefix}_{}", &uuid::Uuid::new_v4().simple().to_string()[..6].to_uppercase())
}

/// A secret in `ws`'s own vault, deliverable as env, with a description.
fn ws_secret(v: &k2_vault::LocalVault, ws: &Ws, name: &str, desc: &str) -> String {
    let mut r = PutRequest::new(Namespace::User, Scope::workspace(&ws.id), name, Kind::Generic);
    r.default_delivery = Some(Delivery::Env);
    r.delivery_ceiling = Some(Delivery::Env);
    r.description = desc.to_string();
    v.put(r, SecretBytes::from_slice(VALUE.as_bytes()), &Actor::Owner).expect("put").meta.id
}

/// An active node named `name`, granted to `ws` when given. Returns its id.
fn node(name: &str, ws: Option<&Ws>) -> String {
    let id = format!("node-vgc-{}", uuid::Uuid::new_v4().simple());
    let db = k2_core::db::shared();
    let conn = db.lock();
    let labels = std::collections::BTreeMap::from([("os".to_string(), "linux".to_string())]);
    store::insert_pending_node(&conn, &id, name, &k2_core::compute::proto::crypto::sha256_hex(id.as_bytes()), "pem", &labels, "owner", "123456", 1).expect("node");
    store::confirm_node(&conn, &id, "owner", 2).expect("confirm");
    if let Some(ws) = ws {
        store::set_grant(&conn, &id, &ws.id, &store::GrantLimits::default(), "owner", 3).expect("grant");
    }
    id
}

fn set_list(ws: &Ws, nodes: Option<&[String]>) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::compute::allow::set(&conn, &ws.id, nodes, "owner", 4).expect("allow list");
}

/// The grants of `secret` to `ws`'s jobs on `node_id`.
fn compute_grants(v: &k2_vault::LocalVault, ws: &Ws, node_id: &str, secret: &str) -> Vec<k2_vault::Grant> {
    v.grants_to(&Consumer::compute(&ws.id, node_id)).expect("grants").into_iter().map(|(g, _)| g).filter(|g| g.secret_id == secret).collect()
}

/// A confirm as the confirm route mints it for `request`: bound to what
/// the card's Allow sends where (any other id: to that id as given).
fn confirm_for(v: &k2_vault::LocalVault, request: &str, stamp: &str, method: &str) -> String {
    let bound = confirm_binding(Some(request)).and_then(Result::ok).unwrap_or_else(|| request.to_string());
    v.confirm.mint(SHARE_CONFIRM, Some(&bound), stamp, method)
}

/// The whole card document as text (every word any viewer could see).
fn card_text(ws: &Ws, card: &str) -> String {
    serde_json::to_string(&k2_core::overlay::get_thread_doc(&ws.conv, card).expect("doc read").expect("card doc")).expect("doc json")
}

fn audit_lines(card: &str) -> Vec<Value> {
    k2_core::auth_audit::read_all()
        .expect("audit")
        .into_iter()
        .filter(|e| e["event"] == AUDIT_EVENT && e["outcome"].as_str().is_some_and(|o| o.contains(&format!("card={card} "))))
        .collect()
}

/// A setup: workspace, a node granted to it and on its list, a secret.
struct Fix {
    v: std::sync::Arc<k2_vault::LocalVault>,
    ws: Ws,
    node: String,
    node_id: String,
    name: String,
    secret: String,
}

fn fix(tag: &str) -> Fix {
    let v = crate::vault::ensure_test_vault();
    let ws = seed(tag);
    let node_name = format!("rig-{}", &uuid::Uuid::new_v4().simple().to_string()[..6]);
    let node_id = node(&node_name, Some(&ws));
    set_list(&ws, Some(std::slice::from_ref(&node_id)));
    let name = uniq("DEPLOY_KEY");
    let secret = ws_secret(&v, &ws, &name, DESC);
    Fix { v, ws, node: node_name, node_id, name, secret }
}

#[test]
fn the_card_is_the_owners_with_a_confirm_and_its_wall() {
    let _db = k2_core::db::scoped_for_test();
    let r = super::super::find(ACTION).expect("registered");
    k2_core::permission::catalog::validate(r.spec).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!((r.spec.floor, r.spec.proof), (Floor::Owner, Proof::SettingsConfirm { action: ConfirmAction::VaultShareService }));
    assert_eq!(r.spec.walls[0].matches, WallMatch::Code { status: 403, code: k2_core::compute::proto::secret::codes::NOT_GRANTED });
    let keys: Vec<&str> = r.spec.params.iter().map(|p| p.key).collect();
    assert_eq!(keys, ["secret", "node", "as", "envName", SHARES]);
    assert!(crate::routes::route_policy::lookup(ROUTE).and_then(|x| x.post).is_some(), "{ROUTE} has a POST row");
}

/// `compute run`'s refusal names the secret, the node and a non-default
/// env name; the walls map turns it into the exact Ask-with line.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_refusal_names_what_to_ask_for_and_teaches_the_line() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let f = fix("vgr");
    let n = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::node_by_id(&conn, &f.node_id).expect("node row")
    };
    let found = |env: Option<&str>| {
        let fd = crate::compute_secrets::find(&f.ws.id, &f.ws.handle, false, &[Ask { name: f.name.clone(), env: env.map(str::to_string) }]).expect("found");
        crate::compute_secrets::env_names(&f.ws.id, &n, &fd, &std::collections::BTreeMap::new()).expect("env names")
    };
    let resp = |envs: &[(Found, String, bool)]| -> Value {
        let r = crate::compute_secrets::not_granted(envs, &f.ws.handle, &n).expect("refused");
        serde_json::from_str(&crate::caller_who::refusal_response(&r).body).expect("json")
    };
    let teach = |e: &Value| {
        let params = HashMap::new();
        let req = crate::permission::walls::Refused { status: 403, method: "POST", path: "/cli/compute/run", params: &params, body: None, response: e, workspace_id: "" };
        crate::permission::walls::permission_for(&req).expect("teaches")
    };
    let e = resp(&found(None));
    assert_eq!(e["error"]["code"], WALL_CODE, "{e}");
    assert_eq!((e["error"]["secret"].as_str(), e["error"]["node"].as_str()), (Some(f.name.as_str()), Some(f.node.as_str())), "{e}");
    assert!(e["error"].get("envName").is_none(), "the default env name is never named: {e}");
    assert!(!e.to_string().contains(&VALUE[..6]), "never the value");
    let p = teach(&e);
    assert_eq!(p["command"], format!("{CLI_NAME} permission request vault.grant-compute node={} secret={} --why \"<what you need it for>\"", f.node, f.name), "{p}");
    assert_eq!(p["approvers"], "owner", "{p}");
    let e = resp(&found(Some("STAGING_KEY")));
    assert_eq!(e["error"]["envName"], "STAGING_KEY", "{e}");
    let p = teach(&e);
    assert_eq!(
        p["command"],
        format!("{CLI_NAME} permission request vault.grant-compute envName=STAGING_KEY node={} secret={} --why \"<what you need it for>\"", f.node, f.name),
        "{p}"
    );
}

/// The card's words: the secret, its scope and description, the node and
/// the env name; never the value, its start or its length.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_card_shows_the_secret_its_description_and_the_node_never_the_value() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let f = fix("vgw");
    let asked = ask_ok(&f.ws, ACTION, json!({ "secret": f.name, "node": f.node }));
    let (id, card) = (id_of(&asked), card_of(&asked));
    let vw = view(&f.ws, &card);
    let ws = &f.ws.handle;
    assert_eq!(vw["setting"], format!("Secret {} for {ws}'s compute jobs on {}", f.name, f.node), "{vw}");
    assert_eq!(
        vw["whatChanges"],
        format!("Let {ws}'s compute jobs on {} get the secret {} (ws:{ws}) as the environment variable {}.", f.node, f.name, f.name),
        "{vw}"
    );
    let cons = vw["consequences"].as_str().expect("consequences");
    assert!(cons.starts_with(&format!("What it's for: \"{DESC}\".")), "{cons}");
    assert!(cons.contains(&format!("Only {ws}'s own jobs, only on {}.", f.node)), "{cons}");
    assert_eq!(vw["proof"], json!({ "kind": "confirm", "action": SHARE_CONFIRM, "secretId": id }), "{vw}");
    assert_eq!(super::super::vault::confirm_reason(SHARE_CONFIRM, Some(&id)), Some(Ok(format!("send {} (ws:{ws}) to {ws}'s compute jobs on {} as {}", f.name, f.node, f.name))));
    let all = card_text(&f.ws, &card);
    for leak in [VALUE, &VALUE[..6], &VALUE[VALUE.len() - 6..]] {
        assert!(!all.contains(leak), "the card holds {leak:?}: {all}");
    }
    for w in ["characters", "bytes long", "length"] {
        assert!(!cons.contains(w), "nothing about the value's size: {cons}");
    }
    // Its confirm is the phone's too: the owner's terminal may ask the phone.
    assert!(!crate::vault_routes::phone::desk_only(SHARE_CONFIRM, Some(&id)));
    // A description that looks like a secret isn't shown.
    let g = fix("vgx");
    let odd = uniq("ODD_KEY");
    ws_secret(&g.v, &g.ws, &odd, "old token ghp_AbCdEfGhIjKlMnOp123456");
    let asked = ask_ok(&g.ws, ACTION, json!({ "secret": odd, "node": g.node }));
    let c = view(&g.ws, &card_of(&asked))["consequences"].as_str().unwrap_or_default().to_string();
    assert!(c.starts_with("Its description isn't shown here") && !c.contains("ghp_"), "{c}");
}

/// A description's braces stay its own: the card's words never fill them in.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_description_fills_in_nothing() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let f = fix("vgf");
    let name = uniq("BRACES");
    ws_secret(&f.v, &f.ws, &name, "for {node} and {ws} only");
    let asked = ask_ok(&f.ws, ACTION, json!({ "secret": name, "node": f.node }));
    let vw = view(&f.ws, &card_of(&asked));
    assert!(vw["consequences"].as_str().is_some_and(|c| c.starts_with("What it's for: \"for (node) and (ws) only\".")), "{vw}");
}

/// Only the owner, with the confirm: an Admin is below the floor; no
/// confirm, or a confirm for another card, grants nothing and leaves the
/// card open. Then the owner's Allow makes exactly the CLI's grant, audited
/// with the card and the device.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_the_owner_allows_it_and_it_is_the_clis_grant() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let f = fix("vga");
    let asked = ask_ok(&f.ws, ACTION, json!({ "secret": f.name, "node": f.node }));
    let (id, card) = (id_of(&asked), card_of(&asked));
    let none = |what: &str| assert!(compute_grants(&f.v, &f.ws, &f.node_id, &f.secret).is_empty(), "{what}: nothing granted");

    let admin = login("vgadm", Role::Admin);
    below_floor(answer_as(&admin, &f.ws, &card, json!({ "answer": "Allow", "confirmToken": confirm_for(&f.v, &id, &format!("connect:{admin}"), "local-auth") })), "owner");
    // `apply` itself refuses an Admin too (the card stays for the owner).
    let who = Answerer::Login { user: admin.clone(), role: "admin".into() };
    assert_eq!(refused_code(apply_as(&id, &who, Some("x"))), super::super::chat_cards::OWNER_IN_PERSON);
    none("an admin");

    let (s, a) = answer_as("owner", &f.ws, &card, json!({ "answer": "Allow" }));
    assert_eq!((s.as_str(), &a["error"]["code"]), ("403 Forbidden", &json!("vault_confirm_required")), "{a}");
    let (s, a) = answer_as("owner", &f.ws, &card, json!({ "answer": "Allow", "confirmToken": confirm_for(&f.v, "pr_another", "owner", "local-auth") }));
    assert_eq!((s.as_str(), &a["error"]["code"]), ("403 Forbidden", &json!("vault_confirm_required")), "{a}");
    none("no confirm for this card");
    assert!(row(&id).is_answerable(), "the card stays open");

    // The owner at the desktop.
    let (s, a) = answer_as("owner", &f.ws, &card, json!({ "answer": "Allow", "confirmToken": confirm_for(&f.v, &id, "owner", "local-auth") }));
    assert_eq!(s, "200 OK", "{a}");
    assert_eq!(a["action"]["result"]["outcome"], "approved", "{a}");
    assert_eq!(row(&id).state.as_str(), "approved");
    let made = compute_grants(&f.v, &f.ws, &f.node_id, &f.secret);
    assert_eq!(made.len(), 1, "{made:?}");
    let g = &made[0];

    // The CLI's own grant, for the same secret on a second node, as the
    // owner token from the owner's terminal (`k2 vault grant NAME --scope
    // ws:<ws> --to compute:<ws>/<node> --as env --env-name NAME`).
    let node2 = format!("rig-{}", &uuid::Uuid::new_v4().simple().to_string()[..6]);
    let node2_id = node(&node2, Some(&f.ws));
    let tok = f.v.confirm.mint(crate::vault_routes::GRANT_READ_CONFIRM_ACTION, Some(&f.secret), "owner", "local-auth");
    let body = json!({
        "scope": "workspace", "workspace": f.ws.handle, "name": f.name,
        "to": format!("compute:{}/{node2}", f.ws.handle), "as": "env", "envName": f.name, "confirmToken": tok,
    });
    let owner = VaultCaller { actor: Actor::Owner, channel: Channel::Plain, session_id: None };
    let r = crate::vault_routes::handle_on(&f.v, ROUTE, Ok(owner), body.to_string().as_bytes(), &HashMap::new(), "test", None);
    assert!(r.status.starts_with("200"), "{}", r.body);
    let by_cli = compute_grants(&f.v, &f.ws, &node2_id, &f.secret);
    assert_eq!(by_cli.len(), 1, "{by_cli:?}");
    let c = &by_cli[0];
    assert_eq!(
        (g.consumer.kind, &g.version_selector, g.delivery, &g.env_name, &g.file_name, &g.hosts_narrowed, &g.granted_by, &g.expires_at),
        (c.consumer.kind, &c.version_selector, c.delivery, &c.env_name, &c.file_name, &c.hosts_narrowed, &c.granted_by, &c.expires_at),
        "the card's grant is the CLI's"
    );
    assert_eq!(g.consumer, Consumer::compute(&f.ws.id, &f.node_id), "only the asking workspace's jobs, only on that node");

    // Audited: the vault's own grant row, as for the CLI's, plus the card's line.
    let rows = f.v.audit(&AuditQuery { secret_id: Some(f.secret.clone()), ..Default::default() }, &Actor::Owner).expect("vault audit");
    let grants: Vec<&k2_vault::AuditRow> = rows.iter().filter(|r| r.action == "grant" && r.outcome == "ok").collect();
    assert_eq!(grants.len(), 2, "one vault grant row each (card, CLI): {rows:?}");
    assert!(grants.iter().all(|r| r.actor == grants[0].actor), "the same actor on both: {grants:?}");
    let lines = audit_lines(&id);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0]["user"], "owner", "{lines:?}");
    assert_eq!(
        lines[0]["outcome"],
        format!(
            "ok {} (ws:{}) to compute:{}/{} as env envName={} card={id} via=permission-card on=desktop confirm=local-auth",
            f.name, f.ws.handle, f.ws.handle, f.node, f.name
        ),
        "{lines:?}"
    );
    let turn = last_turn(&f.ws);
    assert!(turn.contains("approved by owner") && turn.contains("run your job again"), "{turn}");
    assert!(!turn.contains("once,"), "a grant that stays never reads as once: {turn}");
    assert!(!turn.contains(&VALUE[..6]) && !lines[0].to_string().contains(&VALUE[..6]), "never the value");
    // Asked again: already done, no card.
    let (s, v) = ask(&f.ws, ACTION, json!({ "secret": f.name, "node": f.node }));
    assert_eq!((s.as_str(), v["status"].as_str()), ("200 OK", Some("already_done")), "{v}");
}

/// An Allow that applies nothing (no confirm, or one that has run out)
/// leaves the card as the owner saw it: open, with its buttons, and they
/// still work.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_allow_without_a_live_confirm_leaves_the_card_open_with_its_buttons() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let f = fix("vgo");
    let asked = ask_ok(&f.ws, ACTION, json!({ "secret": f.name, "node": f.node }));
    let (id, card) = (id_of(&asked), card_of(&asked));
    still_open_for("owner", &f.ws, &card);

    let (s, a) = answer_as("owner", &f.ws, &card, json!({ "answer": "Allow" }));
    assert_eq!((s.as_str(), &a["error"]["code"]), ("403 Forbidden", &json!("vault_confirm_required")), "no confirm: {a}");
    still_open_for("owner", &f.ws, &card);

    let late = confirm_for(&f.v, &id, "owner", "local-auth");
    f.v.confirm.expire_all();
    let (s, a) = answer_as("owner", &f.ws, &card, json!({ "answer": "Allow", "confirmToken": late }));
    assert_eq!((s.as_str(), &a["error"]["code"]), ("403 Forbidden", &json!("vault_confirm_required")), "a confirm that ran out: {a}");
    still_open_for("owner", &f.ws, &card);
    assert!(compute_grants(&f.v, &f.ws, &f.node_id, &f.secret).is_empty(), "nothing granted");
    assert!(row(&id).is_answerable(), "the request is open too");

    let (s, a) = answer_as("owner", &f.ws, &card, json!({ "answer": "Allow", "confirmToken": confirm_for(&f.v, &id, "owner", "local-auth") }));
    assert_eq!(s, "200 OK", "{a}");
    assert_eq!(compute_grants(&f.v, &f.ws, &f.node_id, &f.secret).len(), 1, "granted from the same card");
}

/// The phone's own requests, as the 5.0 and 5.1 apps send them: the confirm
/// sheet's start and finish (`{action, secretId}`, then `{action, secretId,
/// method, password}`) and the card answer (`{answer, confirmToken}`).
fn phone_confirm(v: &std::sync::Arc<k2_vault::LocalVault>, user: &str, request: &str, password: &str) -> (u16, Value) {
    let me = VaultCaller { actor: Actor::Login { username: user.into(), role: k2_vault::Role::Owner }, channel: Channel::Login, session_id: None };
    let call = |path: &str, body: Value| {
        let r = crate::vault_routes::handle_on(v, path, Ok(me.clone()), body.to_string().as_bytes(), &HashMap::new(), "test", None);
        (r.status[..3].parse::<u16>().expect("status"), serde_json::from_str::<Value>(&r.body).unwrap_or_else(|e| panic!("{e}: {}", r.body)))
    };
    let (s, start) = call(crate::vault_routes::CONFIRM_START, json!({ "action": SHARE_CONFIRM, "secretId": request }));
    assert_eq!(s, 200, "{start}");
    assert!(start["methods"].as_array().expect("methods").contains(&json!("connect-password")), "{start}");
    call(crate::vault_routes::CONFIRM_FINISH, json!({ "action": SHARE_CONFIRM, "secretId": request, "method": "connect-password", "password": password }))
}

fn on_phone(user: &str, device: &str, f: impl FnOnce() -> (String, Value)) -> (String, Value) {
    let phone = crate::agent_access::Phone { username: user.to_string(), session_id: format!("s-{device}"), device_id: device.to_string() };
    crate::agent_access::presence::with_answer_phone(Some(phone), f)
}

/// The owner's paired phone answers the card with the owner login's own
/// fresh password, in the phone's own requests: it grants, and the audit
/// line names the phone. The proof is bound to exactly that ask and works
/// once: no proof, a wrong password, a proof for another card, a replay, a
/// proof bound to the card alone or to another secret, node or env name,
/// another login's proof and a phone paired to an Admin all grant nothing
/// and leave the card open.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_owners_phone_allows_it_with_its_own_fresh_proof_bound_to_this_ask() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let f = fix("vgp");
    let owner_login = login("vgown", Role::Owner);
    let asked = ask_ok(&f.ws, ACTION, json!({ "secret": f.name, "node": f.node }));
    let (id, card) = (id_of(&asked), card_of(&asked));
    let none = |what: &str| {
        assert!(compute_grants(&f.v, &f.ws, &f.node_id, &f.secret).is_empty(), "{what}: nothing granted");
        assert!(row(&id).is_answerable(), "{what}: the card stays open");
    };
    let allow = |token: Option<&str>| {
        let mut body = json!({ "answer": "Allow" });
        if let Some(t) = token {
            body["confirmToken"] = json!(t);
        }
        on_phone(&owner_login, "dev-a", || answer_as(&owner_login, &f.ws, &card, body))
    };
    let refused = |r: (String, Value), what: &str| {
        assert_eq!((r.0.as_str(), &r.1["error"]["code"]), ("403 Forbidden", &json!("vault_confirm_required")), "{what}: {}", r.1);
    };

    // The session alone, with no proof: refused.
    refused(allow(None), "no proof");
    none("no proof");
    // A wrong password mints nothing.
    let (s, v) = phone_confirm(&f.v, &owner_login, &id, "not the password");
    assert_ne!(s, 200, "a wrong password: {v}");
    assert!(v.get("token").is_none(), "{v}");
    // A proof for another card, and one bound to this card alone (not to
    // what it sends where).
    refused(allow(Some(&confirm_for(&f.v, "pr_another", &format!("connect:{owner_login}"), "connect-password"))), "another card's proof");
    let loose = f.v.confirm.mint(SHARE_CONFIRM, Some(&id), &format!("connect:{owner_login}"), "connect-password");
    refused(allow(Some(&loose)), "a proof bound to the card alone");
    // Another login's proof (a session of someone else's).
    let other = login("vgoth", Role::Owner);
    refused(allow(Some(&confirm_for(&f.v, &id, &format!("connect:{other}"), "connect-password"))), "another login's proof");
    none("the wrong proofs");

    // A phone paired to an Admin login: below the owner, before any proof.
    let admin = login("vgpad", Role::Admin);
    let who = Answerer::Login { user: admin.clone(), role: "admin".into() };
    let phone = crate::agent_access::Phone { username: admin.clone(), session_id: "s".into(), device_id: "dev-b".into() };
    let r = crate::agent_access::presence::with_answer_phone(Some(phone), || apply_as(&id, &who, Some("x")));
    assert_eq!(refused_code(r), super::super::chat_cards::OWNER_IN_PERSON);
    none("an admin's phone");

    // A proof for this card but another secret, node or env name (what a
    // proof made before the secret was replaced, or the node changed, is).
    let stamp = format!("connect:{owner_login}");
    let bound = confirm_binding(Some(&id)).expect("this card's").expect("bound");
    assert_eq!(bound, format!("{id}|{ACTION}|{}|{}|{}", f.secret, f.node_id, f.name), "the request, the action, the secret, the node and the env name");
    for wrong in [
        format!("{id}|{ACTION}|sec_another|{}|{}", f.node_id, f.name),
        format!("{id}|{ACTION}|{}|node-another|{}", f.secret, f.name),
        format!("{id}|{ACTION}|{}|{}|OTHER_NAME", f.secret, f.node_id),
        format!("{id}|vault.grant-server|{}|{}|{}", f.secret, f.node_id, f.name),
    ] {
        refused(allow(Some(&f.v.confirm.mint(SHARE_CONFIRM, Some(&wrong), &stamp, "connect-password"))), &wrong);
    }
    none("a proof for something else");

    // The owner's phone, its own fresh proof, its own requests: granted.
    let (s, v) = phone_confirm(&f.v, &owner_login, &id, "password123");
    assert_eq!(s, 200, "{v}");
    let token = v["token"].as_str().expect("token").to_string();
    let (s, a) = allow(Some(&token));
    assert_eq!(s, "200 OK", "{a}");
    assert_eq!(row(&id).state.as_str(), "approved", "{a}");
    assert_eq!(compute_grants(&f.v, &f.ws, &f.node_id, &f.secret).len(), 1, "granted");
    let lines = audit_lines(&id);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0]["user"], format!("login:{owner_login}"), "{lines:?}");
    assert!(lines[0]["outcome"].as_str().is_some_and(|o| o.ends_with(" on=phone:dev-a confirm=connect-password")), "{lines:?}");

    // A replay of that proof on the same secret for another node: refused.
    let node2 = format!("rig-{}", &uuid::Uuid::new_v4().simple().to_string()[..6]);
    let node2_id = node(&node2, Some(&f.ws));
    set_list(&f.ws, Some(&[f.node_id.clone(), node2_id.clone()]));
    let again = ask_ok(&f.ws, ACTION, json!({ "secret": f.name, "node": node2 }));
    let r = on_phone(&owner_login, "dev-a", || answer_as(&owner_login, &f.ws, &card_of(&again), json!({ "answer": "Allow", "confirmToken": token })));
    assert_eq!((r.0.as_str(), &r.1["error"]["code"]), ("403 Forbidden", &json!("vault_confirm_required")), "a replay: {}", r.1);
    assert!(compute_grants(&f.v, &f.ws, &node2_id, &f.secret).is_empty(), "a replay grants nothing");
    assert!(row(&id_of(&again)).is_answerable(), "the second card stays open");
}

/// The confirm route itself keeps the card's floor and its target: an Admin
/// gets `owner_only` before anything about the card is looked up (with no
/// method, and with their own good password); a card whose node left the
/// list answers `stale`. A web login's Allow is audited as a login session.
/// A destroyed secret's name can't be taken again, so a proof made before
/// it was destroyed can never fit a new secret under that name.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_confirm_route_keeps_the_floor_and_the_target() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let f = fix("vgr");
    let asked = ask_ok(&f.ws, ACTION, json!({ "secret": f.name, "node": f.node }));
    let (id, card) = (id_of(&asked), card_of(&asked));
    let finish = |c: &VaultCaller, body: Value| {
        let r = crate::vault_routes::handle_on(&f.v, crate::vault_routes::CONFIRM_FINISH, Ok(c.clone()), body.to_string().as_bytes(), &HashMap::new(), "test", None);
        (r.status[..3].parse::<u16>().expect("status"), serde_json::from_str::<Value>(&r.body).unwrap_or_else(|e| panic!("{e}: {}", r.body)))
    };
    let admin = login("vgra", Role::Admin);
    let as_admin = VaultCaller { actor: Actor::Login { username: admin.clone(), role: k2_vault::Role::Admin }, channel: Channel::Login, session_id: None };
    for body in [
        json!({ "action": SHARE_CONFIRM, "secretId": id, "method": "" }),
        json!({ "action": SHARE_CONFIRM, "secretId": id, "method": "connect-password", "password": "password123" }),
    ] {
        let (s, v) = finish(&as_admin, body.clone());
        assert_eq!((s, v["error"]["code"].as_str()), (403, Some("owner_only")), "{body}: {v}");
        assert!(v.get("token").is_none() && !v.to_string().contains(&f.node) && !v.to_string().contains(&f.name), "nothing about the card: {v}");
    }

    // A web login (no paired phone): audited as a login session.
    let owner_login = login("vgrw", Role::Owner);
    let (s, v) = phone_confirm(&f.v, &owner_login, &id, "password123");
    assert_eq!(s, 200, "{v}");
    let (s, a) = answer_as(&owner_login, &f.ws, &card, json!({ "answer": "Allow", "confirmToken": v["token"] }));
    assert_eq!(s, "200 OK", "{a}");
    assert!(audit_lines(&id)[0]["outcome"].as_str().is_some_and(|o| o.ends_with(" on=login-session confirm=connect-password")), "{:?}", audit_lines(&id));

    // The node left the list: the confirm itself answers stale.
    let g = fix("vgr2");
    let asked = ask_ok(&g.ws, ACTION, json!({ "secret": g.name, "node": g.node }));
    let other = node(&format!("rig-{}", &uuid::Uuid::new_v4().simple().to_string()[..6]), Some(&g.ws));
    set_list(&g.ws, Some(std::slice::from_ref(&other)));
    let me = VaultCaller { actor: Actor::Login { username: owner_login.clone(), role: k2_vault::Role::Owner }, channel: Channel::Login, session_id: None };
    let (s, v) = finish(&me, json!({ "action": SHARE_CONFIRM, "secretId": id_of(&asked), "method": "connect-password", "password": "password123" }));
    assert_eq!((s, v["error"]["code"].as_str()), (409, Some("stale")), "{v}");

    // A proof, then the secret destroyed: its name can't be taken again, and
    // the proof grants nothing.
    let h = fix("vgr3");
    let asked = ask_ok(&h.ws, ACTION, json!({ "secret": h.name, "node": h.node }));
    let (hid, hcard) = (id_of(&asked), card_of(&asked));
    let (s, v) = phone_confirm(&h.v, &owner_login, &hid, "password123");
    assert_eq!(s, 200, "{v}");
    h.v.destroy(&Selector::Id(h.secret.clone()), &Actor::Owner).expect("destroy");
    let mut again = PutRequest::new(Namespace::User, Scope::workspace(&h.ws.id), &h.name, Kind::Generic);
    again.default_delivery = Some(Delivery::Env);
    let e = h.v.put(again, SecretBytes::from_slice(VALUE.as_bytes()), &Actor::Owner).expect_err("a destroyed name stays retired");
    assert_eq!(e.code, "secret_destroyed", "{e:?}");
    let (s, a) = answer_as(&owner_login, &h.ws, &hcard, json!({ "answer": "Allow", "confirmToken": v["token"] }));
    assert_eq!(s, "200 OK", "{a}");
    assert_eq!(row(&hid).state.as_str(), "stale", "{a}");
    assert!(compute_grants(&h.v, &h.ws, &h.node_id, &h.secret).is_empty(), "nothing granted");
}

/// The owner's terminal step answered on the phone (a token the phone card
/// released, `phone`) counts like any other fresh proof of the owner.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_owners_phone_approval_of_the_terminal_step_allows_it() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let f = fix("vgt");
    let asked = ask_ok(&f.ws, ACTION, json!({ "secret": f.name, "node": f.node }));
    let id = id_of(&asked);
    let (s, a) = answer_as("owner", &f.ws, &card_of(&asked), json!({ "answer": "Allow", "confirmToken": confirm_for(&f.v, &id, "owner", crate::vault_routes::phone::METHOD) }));
    assert_eq!(s, "200 OK", "{a}");
    assert_eq!(row(&id).state.as_str(), "approved", "{a}");
    assert_eq!(compute_grants(&f.v, &f.ws, &f.node_id, &f.secret).len(), 1);
    assert!(audit_lines(&id)[0]["outcome"].as_str().is_some_and(|o| o.ends_with(" on=desktop confirm=phone")), "{:?}", audit_lines(&id));
}

/// No card for a node it may not use, another workspace's node or secret,
/// or a workspace in `node=`; the refusal says why.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nodes_and_secrets_it_may_not_use_are_refused_with_no_card() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let f = fix("vgn");
    let refused = |params: Value| -> String {
        let (s, v) = ask(&f.ws, ACTION, params);
        assert_eq!((s.as_str(), &v["error"]["code"]), ("400 Bad Request", &json!("bad_params")), "{v}");
        assert!(v.get("card").is_none(), "{v}");
        v["error"]["hint"].as_str().expect("hint").to_string()
    };
    // Granted to it but off its node list.
    let off_name = format!("rig-{}", &uuid::Uuid::new_v4().simple().to_string()[..6]);
    let off_id = node(&off_name, Some(&f.ws));
    let h = refused(json!({ "secret": f.name, "node": off_name }));
    assert!(h.contains("is not on workspace") && h.contains(&format!("compute.allow-nodes nodes={off_name}")), "{h}");
    // On no list but not granted to it (another workspace's node).
    let other = seed("vgo");
    let theirs = format!("rig-{}", &uuid::Uuid::new_v4().simple().to_string()[..6]);
    node(&theirs, Some(&other));
    let h = refused(json!({ "secret": f.name, "node": theirs }));
    assert!(h.contains("isn't granted to workspace"), "{h}");
    // A workspace (or a lane, or every node) in node=.
    for bad in [format!("{}/{}", other.handle, f.node), format!("{}/*", f.ws.handle), "*".to_string(), format!("lane:x/{}", f.node)] {
        let h = refused(json!({ "secret": f.name, "node": bad }));
        assert!(h.contains("own compute jobs, on one node"), "{bad}: {h}");
    }
    // Another workspace's secret reads like a missing one.
    let theirs_secret = uniq("THEIR_KEY");
    ws_secret(&f.v, &other, &theirs_secret, "x");
    let a = refused(json!({ "secret": format!("k2v://ws/{}/{theirs_secret}", other.handle), "node": f.node }));
    let b = refused(json!({ "secret": format!("k2v://ws/{}/NO_SUCH_KEY", other.handle), "node": f.node }));
    assert_eq!(a.replace(&theirs_secret, "X"), b.replace("NO_SUCH_KEY", "X"), "the same words whether or not it exists");
    assert!(compute_grants(&f.v, &f.ws, &off_id, &f.secret).is_empty());
}

/// Deny, and every stale click, change nothing and say why.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deny_and_stale_cards_change_nothing() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let allow = |f: &Fix, id: &str, card: &str| answer_as("owner", &f.ws, card, json!({ "answer": "Allow", "confirmToken": confirm_for(&f.v, id, "owner", "local-auth") }));

    // Deny.
    let f = fix("vgd");
    let asked = ask_ok(&f.ws, ACTION, json!({ "secret": f.name, "node": f.node }));
    let (s, a) = answer_as("owner", &f.ws, &card_of(&asked), json!({ "answer": "Deny", "reason": "use the read-only key" }));
    assert_eq!(s, "200 OK", "{a}");
    assert_eq!(row(&id_of(&asked)).state.as_str(), "denied");
    assert!(compute_grants(&f.v, &f.ws, &f.node_id, &f.secret).is_empty(), "deny grants nothing");
    assert!(audit_lines(&id_of(&asked)).is_empty());

    // The node left the list.
    let f = fix("vgl");
    let asked = ask_ok(&f.ws, ACTION, json!({ "secret": f.name, "node": f.node }));
    let other = node(&format!("rig-{}", &uuid::Uuid::new_v4().simple().to_string()[..6]), Some(&f.ws));
    set_list(&f.ws, Some(std::slice::from_ref(&other)));
    let (s, a) = allow(&f, &id_of(&asked), &card_of(&asked));
    assert_eq!(s, "200 OK", "{a}");
    let r = row(&id_of(&asked));
    assert_eq!(r.state.as_str(), "stale", "{a}");
    assert!(r.result_message.as_deref().unwrap_or_default().contains("is not on workspace"), "{:?}", r.result_message);
    assert!(compute_grants(&f.v, &f.ws, &f.node_id, &f.secret).is_empty(), "nothing granted");

    // The secret was deleted.
    let f = fix("vgs");
    let asked = ask_ok(&f.ws, ACTION, json!({ "secret": f.name, "node": f.node }));
    f.v.destroy(&Selector::Id(f.secret.clone()), &Actor::Owner).expect("destroy");
    let (s, a) = allow(&f, &id_of(&asked), &card_of(&asked));
    assert_eq!(s, "200 OK", "{a}");
    let r = row(&id_of(&asked));
    assert_eq!(r.state.as_str(), "stale", "{a}");
    assert!(r.result_message.as_deref().unwrap_or_default().contains("is disabled or destroyed"), "{:?}", r.result_message);
    assert!(audit_lines(&id_of(&asked)).is_empty());

    // A grant is already there (a person ran the command meanwhile).
    let f = fix("vgg");
    let asked = ask_ok(&f.ws, ACTION, json!({ "secret": f.name, "node": f.node }));
    f.v.grant(
        k2_vault::GrantRequest {
            selector: Selector::Id(f.secret.clone()),
            consumer: Consumer::compute(&f.ws.id, &f.node_id),
            delivery: Delivery::Env,
            env_name: None,
            file_name: None,
            hosts_narrowed: None,
            expires_at: None,
            version: None,
        },
        &Actor::Owner,
    )
    .expect("the owner's grant");
    let (s, a) = allow(&f, &id_of(&asked), &card_of(&asked));
    assert_eq!(s, "200 OK", "{a}");
    assert_eq!(row(&id_of(&asked)).state.as_str(), "already_done", "{a}");
    assert_eq!(compute_grants(&f.v, &f.ws, &f.node_id, &f.secret).len(), 1, "no second grant");
    assert!(audit_lines(&id_of(&asked)).is_empty());
}

/// The ask keeps the ids of the node and the secret it named, an agent can't
/// send them itself, they aren't shown as values, and a card without them
/// allows nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_card_keeps_the_ids_it_was_asked_with() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let f = fix("vgk");
    let asked = ask_ok(&f.ws, ACTION, json!({ "secret": f.name, "node": f.node }));
    let (id, card) = (id_of(&asked), card_of(&asked));
    let r = row(&id);
    assert_eq!(r.params[PINNED], json!([[f.secret, f.node_id, f.name]]), "{}", r.params);
    let shown = view(&f.ws, &card);
    let keys: Vec<&str> = shown["values"].as_array().expect("values").iter().filter_map(|v| v["key"].as_str()).collect();
    assert_eq!(keys, ["workspace", "secret", "node"], "{shown}");

    let (s, v) = ask(&f.ws, ACTION, json!({ "secret": f.name, "node": f.node, PINNED: "x" }));
    assert_eq!((s.as_str(), &v["error"]["code"]), ("400 Bad Request", &json!("bad_params")), "{v}");
    let mut ctx = crate::permission::present::ctx_of(&r);
    assert!(matches!(check(&ctx), Check::Needed), "as asked");
    ctx.params.remove(PINNED);
    assert!(matches!(check(&ctx), Check::Moved(_)), "without them");
    let (s, a) = answer_as("owner", &f.ws, &card, json!({ "answer": "Allow", "confirmToken": confirm_for(&f.v, &id, "owner", "local-auth") }));
    assert_eq!(s, "200 OK", "{a}");
    assert_eq!(compute_grants(&f.v, &f.ws, &f.node_id, &f.secret).len(), 1, "the one it was asked for");
}

// ── a whole list on one card ─────────────────────────────────────────

/// Three secrets for two nodes and a fourth for one of them.
struct ListFix {
    v: std::sync::Arc<k2_vault::LocalVault>,
    ws: Ws,
    nodes: [(String, String); 2],
    secrets: Vec<(String, String)>,
}

fn list_fix(tag: &str) -> ListFix {
    let v = crate::vault::ensure_test_vault();
    let ws = seed(tag);
    let rig = || {
        let name = format!("rig-{}", &uuid::Uuid::new_v4().simple().to_string()[..6]);
        let id = node(&name, Some(&ws));
        (name, id)
    };
    let nodes = [rig(), rig()];
    set_list(&ws, Some(&[nodes[0].1.clone(), nodes[1].1.clone()]));
    let secrets = ["A_ACCESS_TOKEN", "B_KEY", "C_KEY", "D_KEY"].iter().map(|n| (n.to_string(), ws_secret(&v, &ws, n, "x {node} {ws}"))).collect();
    ListFix { v, ws, nodes, secrets }
}

impl ListFix {
    fn asked(&self) -> Value {
        let (a, b) = (&self.nodes[0].0, &self.nodes[1].0);
        json!([format!("A_ACCESS_TOKEN,B_KEY,C_KEY@{a},{b}"), format!("D_KEY=DEPLOY@{a}")])
    }
    fn made(&self) -> usize {
        self.secrets.iter().map(|(_, id)| self.nodes.iter().map(|(_, n)| compute_grants(&self.v, &self.ws, n, id).len()).sum::<usize>()).sum()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_card_and_one_proof_share_a_whole_list() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let f = list_fix("vll");
    let asked = ask_ok(&f.ws, ACTION, json!({ SHARES: f.asked() }));
    let (id, card) = (id_of(&asked), card_of(&asked));
    let vw = view(&f.ws, &card);
    assert!(vw["whatChanges"].as_str().is_some_and(|w| w.contains("4 secrets on 2 machines, 7 shares")), "{vw}");
    // Every share is in the card's own words, one line per secret.
    let words = vw["consequences"].as_str().expect("words");
    let (a, b) = (&f.nodes[0].0, &f.nodes[1].0);
    let both = if a < b { format!("{a}, {b}") } else { format!("{b}, {a}") };
    for (i, line) in [
        format!("A_ACCESS_TOKEN (vault ws:{}): {both}.", f.ws.handle),
        format!("B_KEY (vault ws:{}): {both}.", f.ws.handle),
        format!("C_KEY (vault ws:{}): {both}.", f.ws.handle),
        format!("D_KEY (vault ws:{}, as $DEPLOY): {a}.", f.ws.handle),
    ]
    .iter()
    .enumerate()
    {
        assert!(words.lines().any(|l| l == format!("{}. {line}", i + 1)), "{line}: {words}");
    }
    let keys: Vec<&str> = vw["values"].as_array().expect("values").iter().filter_map(|v| v["key"].as_str()).collect();
    assert_eq!(keys, ["workspace"], "nothing said twice: {vw}");
    assert!(!card_text(&f.ws, &card).contains(&VALUE[..6]), "never a value");

    // The same list typed another way is the same ask.
    let again = json!([format!("D_KEY=DEPLOY@{a}"), format!("C_KEY,B_KEY,A_ACCESS_TOKEN@{b},{a}"), format!("B_KEY@{a}")]);
    let (_, v) = ask(&f.ws, ACTION, json!({ SHARES: again }));
    assert_eq!((v["status"].as_str(), v["id"].as_str()), (Some("already_pending"), Some(id.as_str())), "{v}");

    // No proof, a proof for the card alone, and one for another list: nothing.
    let allow = |t: Option<String>| answer_as("owner", &f.ws, &card, json!({ "answer": "Allow", "confirmToken": t }));
    let other = format!("{id}|{ACTION}|list|{}", "0".repeat(64));
    for t in [None, Some(f.v.confirm.mint(SHARE_CONFIRM, Some(&id), "owner", "local-auth")), Some(f.v.confirm.mint(SHARE_CONFIRM, Some(&other), "owner", "local-auth"))] {
        let (s, a) = allow(t);
        assert_eq!((s.as_str(), &a["error"]["code"]), ("403 Forbidden", &json!("vault_confirm_required")), "{a}");
        assert_eq!(f.made(), 0);
    }
    still_open_for("owner", &f.ws, &card);
    // The confirm says how much and which list, short enough for a sheet.
    let start = crate::vault_routes::handle_on(
        &f.v,
        crate::vault_routes::CONFIRM_START,
        Ok(super::super::vault::caller_of(&Answerer::Login { user: login("vllo", Role::Owner), role: "owner".into() })),
        json!({ "action": SHARE_CONFIRM, "secretId": id }).to_string().as_bytes(),
        &HashMap::new(),
        "test",
        None,
    );
    let start: Value = serde_json::from_str(&start.body).expect("json");
    let text = start["confirmText"].as_str().unwrap_or_else(|| panic!("{start}"));
    assert!(text.contains("4 secrets on 2 machines, 7 shares") && text.chars().count() <= 160, "{text}");

    let (s, a) = allow(Some(confirm_for(&f.v, &id, "owner", "local-auth")));
    assert_eq!(s, "200 OK", "{a}");
    assert_eq!(row(&id).state.as_str(), "approved", "{a}");
    assert_eq!(f.made(), 7);
    let d = compute_grants(&f.v, &f.ws, &f.nodes[0].1, &f.secrets[3].1);
    assert_eq!(d[0].env_name.as_deref(), Some("DEPLOY"));
    let lines = audit_lines(&id);
    assert_eq!(lines.len(), 7, "one line per share: {lines:?}");
    // Asked again: all there, no card.
    let (_, v) = ask(&f.ws, ACTION, json!({ SHARES: f.asked() }));
    assert_eq!(v["status"], "already_done", "{v}");
}

/// What is there leaves the list; a share that ends, or under another name,
/// isn't "there".
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_list_holds_only_what_an_allow_would_add() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let f = list_fix("vlm");
    let give = |secret: usize, env: Option<&str>, ends: Option<&str>| {
        f.v.grant(
            k2_vault::GrantRequest {
                selector: Selector::Id(f.secrets[secret].1.clone()),
                consumer: Consumer::compute(&f.ws.id, &f.nodes[0].1),
                delivery: Delivery::Env,
                env_name: env.map(str::to_string),
                file_name: None,
                hosts_narrowed: None,
                expires_at: ends.map(str::to_string),
                version: None,
            },
            &Actor::Owner,
        )
        .expect("the owner's share");
    };
    give(0, None, None);
    give(1, None, Some("2099-01-01T00:00:00Z"));
    give(2, Some("OTHER"), None);
    let asked = ask_ok(&f.ws, ACTION, json!({ SHARES: [format!("A_ACCESS_TOKEN,B_KEY,C_KEY@{}", f.nodes[0].0)] }));
    let id = id_of(&asked);
    assert_eq!(row(&id).params[SHARES], json!([format!("B_KEY@{}", f.nodes[0].0), format!("C_KEY@{}", f.nodes[0].0)]));
    // What an Allow takes the place of is on its line.
    let vw = view(&f.ws, &card_of(&asked));
    let words = vw["consequences"].as_str().expect("words");
    assert!(words.contains("(replaces the share ending 2099-01-01T00:00:00Z)") && words.contains("(replaces the share as $OTHER)"), "{words}");
    let (s, a) = answer_as("owner", &f.ws, &card_of(&asked), json!({ "answer": "Allow", "confirmToken": confirm_for(&f.v, &id, "owner", "local-auth") }));
    assert_eq!(s, "200 OK", "{a}");
    let b = compute_grants(&f.v, &f.ws, &f.nodes[0].1, &f.secrets[1].1);
    assert_eq!((b.len(), b[0].expires_at.as_deref()), (1, None), "it has no end now");
}

/// Names by their form: one that says "token" or is long is a name; a token
/// itself never goes on a card. Both forms at once, a lane, `*`, too many:
/// refused with no card.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_list_is_refused_with_no_card_when_one_share_cant_be() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let f = list_fix("vlr");
    let n = &f.nodes[0].0;
    let refused = |params: Value| {
        let (s, v) = ask(&f.ws, ACTION, params.clone());
        assert_eq!((s.as_str(), &v["error"]["code"]), ("400 Bad Request", &json!("bad_params")), "{params}: {v}");
        v["error"]["hint"].as_str().expect("hint").to_string()
    };
    let one = |x: String| refused(json!({ SHARES: [x] }));
    assert!(one(format!("NO_SUCH_KEY@{n}")).contains("no such secret"));
    assert!(one(format!("B_KEY@{n},no-such-rig")).contains("no compute node 'no-such-rig'"));
    for bad in ["B_KEY@*", "B_KEY@other/rig", "B_KEY", "B_KEY=LD_PRELOAD@rig", "B KEY@rig", "=X@rig"] {
        one(bad.to_string());
    }
    let token = format!("ghp_{}", "a1B2".repeat(9));
    assert!(!one(format!("{token}@{n}")).contains(&token), "the refusal doesn't repeat it");
    assert!(!refused(json!({ "secret": token, "node": n })).contains(&token));
    refused(json!({ SHARES: [format!("B_KEY@{n}")], "secret": "B_KEY" }));
    assert!(one(format!("B_KEY=ONE,C_KEY=ONE@{n}")).contains("both arrive as $ONE"));
    let many: Vec<String> = (0..33).map(|i| format!("K{i}@{n}")).collect();
    assert!(refused(json!({ SHARES: many })).contains("at most 32"));
    // The single form takes such names too, and a reason may mention one.
    let long = format!("DEPLOY_{}", "KEY_".repeat(10));
    ws_secret(&f.v, &f.ws, &long, "x");
    for name in ["A_ACCESS_TOKEN", long.as_str()] {
        let body = json!({ "action": ACTION, "params": { "secret": name, "node": n }, "why": format!("the release job needs {name}") });
        let r = crate::permission::routes::handle_gated(crate::permission::routes::REQUEST, &super::super::held::tests::agent(&f.ws), true, body.to_string().as_bytes(), &HashMap::new());
        assert!(r.status.starts_with("200"), "{name}: {}", r.body);
    }
}

/// Two asks in a row are two cards, each read and allowed by itself.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_list_is_never_batched() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let f = list_fix("vlb");
    let n = &f.nodes[0].0;
    let first = card_of(&ask_ok(&f.ws, ACTION, json!({ SHARES: [format!("A_ACCESS_TOKEN,B_KEY@{n}")] })));
    let second = card_of(&ask_ok(&f.ws, ACTION, json!({ "secret": "C_KEY", "node": n })));
    assert_ne!(first, second);
    for c in [&first, &second] {
        assert_eq!(view(&f.ws, c)["kind"], "permission", "never a batch");
    }
}

/// The vault closed at the click: nothing is decided, and the same card works
/// once it is open. A node lost from the list meanwhile: stale, none is made.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_closed_vault_keeps_the_card_and_a_lost_node_ends_it() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let f = list_fix("vlc");
    let asked = ask_ok(&f.ws, ACTION, json!({ SHARES: f.asked() }));
    let (id, card) = (id_of(&asked), card_of(&asked));
    let token = confirm_for(&f.v, &id, "owner", "local-auth");
    crate::vault::close_for_test();
    let (s, a) = answer_as("owner", &f.ws, &card, json!({ "answer": "Allow", "confirmToken": token }));
    assert_eq!((s.as_str(), &a["error"]["code"]), ("503 Service Unavailable", &json!("vault_not_open")), "{a}");
    assert!(row(&id).is_answerable(), "the card waits");
    crate::vault::ensure_test_vault();

    let token = confirm_for(&f.v, &id, "owner", "local-auth");
    {
        let db = k2_core::db::shared();
        store::revoke_grant(&db.lock(), &f.nodes[1].1, &f.ws.id).expect("the node is taken");
    }
    let (s, a) = answer_as("owner", &f.ws, &card, json!({ "answer": "Allow", "confirmToken": token }));
    assert_eq!(s, "200 OK", "{a}");
    assert_eq!(row(&id).state.as_str(), "stale", "{a}");
    assert_eq!(f.made(), 0, "not even the shares on the other node");
}

/// A run that lacks several secrets prints one ask for all of them, and that
/// line, sent as printed, makes the card.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_that_lacks_several_asks_for_all_on_one_card() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let f = list_fix("vlw");
    let n = store::node_by_id(&k2_core::db::shared().lock(), &f.nodes[0].1).expect("node");
    let found = crate::compute_secrets::find(&f.ws.id, &f.ws.handle, false, &[Ask { name: "B_KEY".into(), env: None }, Ask { name: "D_KEY".into(), env: Some("DEPLOY".into()) }]).expect("found");
    let envs: Vec<(Found, String, bool)> = crate::compute_secrets::env_names(&f.ws.id, &n, &found, &std::collections::BTreeMap::new()).expect("env names");
    let r = crate::compute_secrets::not_granted(&envs, &f.ws.handle, &n).expect("refused");
    let shares = r.extra.as_ref().and_then(|e| e["shares"].as_str()).expect("shares").to_string();
    assert_eq!(shares, format!("B_KEY@{0},D_KEY=DEPLOY@{0}", n.name));
    let asked = ask_ok(&f.ws, ACTION, json!({ SHARES: shares }));
    assert_eq!(row(&id_of(&asked)).params[SHARES], json!([format!("B_KEY@{}", n.name), format!("D_KEY=DEPLOY@{}", n.name)]));
}

/// Everything of the list shared by somebody else between the click and the
/// lock: the card is done, not failed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_list_shared_meanwhile_is_done() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let f = list_fix("vlz");
    let asked = ask_ok(&f.ws, ACTION, json!({ SHARES: [format!("B_KEY@{}", f.nodes[0].0)] }));
    let (id, ctx) = (id_of(&asked), crate::permission::present::ctx_of(&row(&id_of(&asked))));
    let token = confirm_for(&f.v, &id, "owner", "local-auth");
    let l = target(&ctx).expect("as asked");
    {
        let _lock = crate::compute_node_taken::hold();
        f.v.grant_many(l.entries.iter().map(|e| e.request(&l.ws_id)).collect(), &Actor::Owner).expect("somebody else");
    }
    let done = crate::permission::answer::with_request_for_test(&id, || apply(&ctx, &Answerer::OwnerToken, Some(&token)));
    assert!(matches!(&done, Applied::Done { message } if message.contains("shared already")), "{done:?}");
}

/// `--why` may name the secrets asked for, also one that is shared already,
/// but takes nothing else along: not a longer word that holds a name, and no
/// variable the agent made up.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reason_names_secrets_and_holds_none() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let f = list_fix("vly");
    let n = &f.nodes[0].0;
    f.v.grant(crate::compute_secret_shares::resolve(&f.ws.id, &f.ws.handle, false, &shares::parse(&[format!("A_ACCESS_TOKEN@{n}")]).expect("item")).expect("list").entries[0].request(&f.ws.id), &Actor::Owner).expect("there");
    let ask_why = |params: Value, why: String| {
        let body = json!({ "action": ACTION, "params": params, "why": why, "dryRun": true });
        let r = crate::permission::routes::handle_gated(crate::permission::routes::REQUEST, &super::super::held::tests::agent(&f.ws), true, body.to_string().as_bytes(), &HashMap::new());
        let v: Value = serde_json::from_str(&r.body).expect("json");
        (r.status, v["error"]["code"].as_str().unwrap_or_default().to_string())
    };
    let both = json!({ SHARES: [format!("A_ACCESS_TOKEN@{n}"), format!("B_KEY@{n}")] });
    let (s, c) = ask_why(both, "the job needs A_ACCESS_TOKEN.".into());
    assert!(s.starts_with("200"), "{s} {c}");
    let raw = "Q7WZ".repeat(11);
    let bad = [
        (json!({ "secret": "B_KEY", "node": n, "envName": "BEARER" }), format!("BEARER {}", "q7wz".repeat(6))),
        (json!({ "secret": "B_KEY", "node": n, "envName": "Q7WZ" }), format!("use {raw}")),
        (json!({ "secret": "B_KEY", "node": n }), format!("B_KEY{raw}")),
        (json!({ "secret": "B_KEY", "node": n }), "see /k2sk_12345678".into()),
    ];
    for (params, why) in bad {
        assert_eq!(ask_why(params, why.clone()).1, "bad_why", "{why}");
    }
    assert_eq!(ask_why(json!({ "secret": "B_KEY", "node": n, "envName": raw }), "x".into()).1, "bad_params");
}
