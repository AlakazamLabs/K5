//! `compute.userns` / `compute.userns-off` (0.47.6) on the real routes: an
//! agent asks through `/cli/permission/request`, a person answers through
//! `POST /cli/thread/answer`, and Allow writes the grant through `POST
//! /cli/compute/grants/set` as that person. Jobs go through `POST
//! /cli/compute/run` against fake node sessions (`compute_ws::test_attach`).
//! Compute is turned on for the permission seam on this thread and for the
//! compute routes under the one env lock (put back on drop). Names are
//! placeholders (node-a…, other-server.example).

use std::collections::{BTreeMap, HashMap};

use k2_core::brand::CLI_NAME;
use k2_core::compute::proto::crypto;
use k2_core::compute::proto::frames::Offer;
use k2_core::compute::store;
use k2_core::connect_users::Role;
use k2_core::permission::catalog::{Direction, Floor, Grant, Proof, Undo, WallCoverage};
use k2_core::permission::request::RequestState;
use serde_json::{json, Value};

use super::super::held::tests::{agent, answer_as, apply_as, ask, ask_ok, below_floor, card_of, id_of, last_turn, login, refused_code, row, seed, view, Ws};
use super::super::Answerer;
use crate::caller_who::Who;

const ON: &str = "compute.userns";
const OFF: &str = "compute.userns-off";
const GB: u64 = 1 << 30;

/// Compute on: the permission seam on this thread, and the compute routes
/// process-wide under the env lock. Fields drop in order: the seam, the
/// home, the DB, then the env lock (which puts the switch back).
struct Env {
    _seam: Seam,
    _home: crate::test_support::TempHome,
    _db: k2_core::db::TestDbGuard,
    _env: k2_core::test_env::EnvLock,
}

struct Seam;
impl Drop for Seam {
    fn drop(&mut self) {
        super::super::compute::test_seams::COMPUTE_ON.with(|c| c.set(None));
    }
}

fn env() -> Env {
    let lock = k2_core::test_env::lock();
    k2_core::compute::set_enabled(true);
    let db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    super::super::compute::test_seams::COMPUTE_ON.with(|c| c.set(Some(true)));
    Env { _seam: Seam, _home: home, _db: db, _env: lock }
}

/// A workspace whose agent may use compute nodes (the run route's switch).
fn ws(tag: &str) -> Ws {
    let w = seed(tag);
    let db = k2_core::db::shared();
    store::set_agents_can_use_compute(&db.lock(), &w.id, true).expect("the compute switch");
    w
}

/// An active node with a unique name, granted to `w` (default limits, no
/// `--userns`). `tenant`: shared to this server by another server.
fn node(w: &Ws, tag: &str, tenant: bool) -> (String, String) {
    let id = format!("node-un-{}", crypto::random_id().expect("id"));
    let name = format!("{tag}-{}", &crypto::random_id().expect("id")[..6]);
    let db = k2_core::db::shared();
    let conn = db.lock();
    let labels = BTreeMap::from([("os".to_string(), "linux".to_string())]);
    store::insert_pending_node(&conn, &id, &name, &crypto::sha256_hex(id.as_bytes()), "pem", &labels, "owner", "123456", 5).expect("enroll");
    store::confirm_node(&conn, &id, "owner", 6).expect("confirm");
    if tenant {
        store::set_tenant_of(&conn, &id, "other-server.example").expect("tenant");
    }
    store::set_grant(&conn, &id, &w.id, &Default::default(), "owner", 7).expect("grant");
    (id, name)
}

fn grant_of(node_id: &str, w: &Ws) -> store::GrantRow {
    let db = k2_core::db::shared();
    let conn = db.lock();
    store::grant(&conn, node_id, &w.id).expect("the grant row")
}

/// A Linux node online that runs `--network none`, `--userns` and
/// `--no-addr-filter` jobs. Detached on drop.
struct Online(String, #[allow(dead_code)] crate::compute_ws::TestConn);
impl Online {
    fn attach(node_id: &str) -> Online {
        use k2_core::compute::proto::frames::{Availability, Caps, Control, Free};
        let offer = Offer {
            share: None,
            revision: 1,
            control: Control::Active,
            control_by: None,
            control_at: None,
            availability: Availability { ok: true, reasons: vec![] },
            caps: Caps { cpu_millis: 8000, mem_bytes: 32 * GB, disk_budget_bytes: 100 * GB, hard: true, gpus: 0 },
            free: Free { cpu_millis: 8000, mem_bytes: 30 * GB, disk_free_bytes: 500 * GB, gpus: 0 },
            slots: vec![],
            running: 0,
            parallel_max: 4,
            refusal: None,
            labels: [("os".to_string(), "linux".to_string())].into(),
            tools: Default::default(),
            protocol: 8,
            boot_id: "b".into(),
            ledger_id: "l".into(),
            node_version: "0.46.18".into(),
            features: vec![
                "artifacts".into(),
                "stall".into(),
                k2_core::compute::proto::jobnet::FEATURE_JOB_NETWORK.into(),
                k2_core::compute::proto::userns::FEATURE_JOB_USERNS.into(),
                k2_core::compute::proto::userns::FEATURE_NO_ADDR_FILTER.into(),
            ],
            host: None,
            pkg: None,
            sim: None,
        };
        Online(node_id.to_string(), crate::compute_ws::test_attach(node_id, offer))
    }
}
impl Drop for Online {
    fn drop(&mut self) {
        crate::compute_ws::test_detach(&self.0);
    }
}

/// `k2 compute run` as the workspace's agent: `extra` beside a trivial
/// job with no source. `(status, body)`.
fn run(w: &Ws, extra: Value) -> (u16, Value) {
    let mut b = json!({
        "argv": ["true"],
        "noSource": true,
        "workspace": w.id,
        "clientJobId": uuid::Uuid::new_v4().simple().to_string(),
        "memBytes": 2 * GB,
    });
    for (k, v) in extra.as_object().expect("an object") {
        b[k] = v.clone();
    }
    let r = crate::compute_routes::handle("/cli/compute/run", agent(w), b.to_string().as_bytes(), &HashMap::new());
    let status: u16 = r.status.split_whitespace().next().and_then(|s| s.parse().ok()).expect("a status");
    (status, serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("{e}: {}", r.body)))
}

fn code_of(v: &Value) -> &str {
    v["error"]["code"].as_str().unwrap_or_else(|| panic!("no error.code: {v}"))
}

fn jobs_of(w: &Ws) -> i64 {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row("SELECT COUNT(*) FROM compute_jobs WHERE workspace_id = ?1", [&w.id], |r| r.get(0)).expect("count")
}

/// The answer rows the card record holds for `w`'s asks of `action`.
fn record(w: &Ws, action: &str) -> Vec<k2_core::card_answers::NewRow> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::card_answers::page(&conn, &k2_core::card_answers::Filter { limit: 500, workspace: Some(w.id.clone()), ..Default::default() })
        .expect("page")
        .into_iter()
        .map(|r| r.data)
        .filter(|d| d.action.as_deref() == Some(action))
        .collect()
}

/// The asking agent's own passport on the Thread answer route.
fn answer_as_the_agent(w: &Ws, card: &str, answer: &str) -> String {
    let passport: HashMap<String, String> = [
        (crate::caller_workspace::PRINCIPAL_BOUND_KEY.to_string(), "1".to_string()),
        ("project_id".to_string(), w.id.clone()),
        ("from".to_string(), w.id.clone()),
    ]
    .into();
    let body = json!({ "addr": w.handle, "id": card, "answer": answer }).to_string();
    crate::overlay_routes::dispatch_post("/cli/thread/answer", &passport, body.as_bytes()).status.to_string()
}

/// The walls map's answer for an agent's refused request.
fn teach(path: &str, w: &Ws, body: &Value, refused: &Value) -> Value {
    let params = HashMap::new();
    crate::permission::walls::permission_for(&crate::permission::walls::Refused {
        status: 403,
        method: "POST",
        path,
        params: &params,
        body: Some(body),
        response: refused,
        workspace_id: &w.id,
    })
    .expect("a passport's refusal always carries a permission object")
}

fn line(params: &str) -> String {
    format!("{CLI_NAME} permission request compute.userns {params} --why \"<what you need it for>\"")
}

#[test]
fn both_cards_are_admin_cards_with_a_click_and_the_on_card_has_the_walls() {
    let _db = k2_core::db::scoped_for_test();
    for id in [ON, OFF] {
        let r = super::super::find(id).unwrap_or_else(|| panic!("{id} registered"));
        k2_core::permission::catalog::validate(r.spec).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!((r.spec.floor, r.spec.proof, r.spec.grant), (Floor::Admin, Proof::Click, Grant::Standing), "{id}");
        assert!(super::super::not_cardable().iter().all(|n| n.id != id), "{id} is a card");
    }
    let on = super::super::find(ON).expect("on").spec;
    assert_eq!((on.direction, on.undo), (Direction::Loosen, Undo::Twin { action: OFF }));
    assert_eq!(on.coverage, WallCoverage::Code);
    let keys: Vec<&str> = on.params.iter().map(|p| p.key).collect();
    assert_eq!(keys, ["node", "no-addr-filter"]);
    let off = super::super::find(OFF).expect("off").spec;
    assert_eq!((off.direction, off.coverage), (Direction::Tighten, WallCoverage::None));
    assert_eq!(off.params.iter().map(|p| p.key).collect::<Vec<_>>(), ["node"], "the off card takes the node alone");
    assert!(crate::routes::route_policy::lookup(super::GRANT_ROUTE).and_then(|x| x.post).is_some(), "the route the cards call");
}

/// Spec 1: the agent can't answer its own card (Allow or Deny), a Member
/// can't, and an Admin demoted to Member after the ask can't: the role is
/// read at the click. Nothing is granted until a person at the floor
/// allows it.
#[test]
fn only_the_owner_or_an_admin_answers_never_the_agent_or_a_member() {
    let _e = env();
    let w = ws("unself");
    let (node_id, name) = node(&w, "node-a", false);
    let v = ask_ok(&w, ON, json!({ "node": name }));
    let card = card_of(&v);
    let vw = view(&w, &card);
    assert_eq!(vw["approvers"]["floor"], "admin", "{vw}");
    assert_eq!(vw["direction"], "loosen", "{vw}");
    assert_eq!(vw["whatChanges"], format!("Let {}'s jobs on {name} make user namespaces (--userns).", w.handle), "{vw}");
    let cons = vw["consequences"].as_str().expect("consequences");
    for must in ["By default a compute job can't make user namespaces", "unshare -U, bubblewrap, Chromium's sandbox", "a kernel bug is easier to reach", "never on one shared to it"] {
        assert!(cons.contains(must), "{must}: {cons}");
    }
    assert!(!cons.contains("--no-addr-filter"), "not asked: {cons}");

    for answer in ["Allow", "Deny"] {
        assert_eq!(answer_as_the_agent(&w, &card, answer), "403 Forbidden", "{answer}: the agent never answers its own card");
    }
    let mel = login("unm", Role::Member);
    below_floor(answer_as(&mel, &w, &card, json!({ "answer": "Allow" })), "admin");
    let ada = login("una", Role::Admin);
    k2_core::connect_users::set_role(&ada, Role::Member).expect("demoted after the ask");
    below_floor(answer_as(&ada, &w, &card, json!({ "answer": "Allow" })), "admin");
    assert_eq!(row(&id_of(&v)).state, RequestState::Pending, "still waiting");
    assert!(!grant_of(&node_id, &w).allow_userns, "nothing granted");
    assert!(record(&w, ON).iter().all(|r| r.event != "answered"), "no answer recorded");
}

/// Spec 1, the bite's test: the apply reads the answerer's role again
/// from the user store, never the role the click carried. A login that
/// was an Admin when it clicked and is a Member when the grant is
/// written is refused, and nothing is written.
#[test]
fn the_role_is_read_again_when_the_grant_is_written() {
    let _e = env();
    let w = ws("unrole");
    let (node_id, name) = node(&w, "node-b", false);
    let v = ask_ok(&w, ON, json!({ "node": name }));
    let ada = login("unr", Role::Admin);
    k2_core::connect_users::set_role(&ada, Role::Member).expect("demoted");
    let stale = Answerer::Login { user: ada.clone(), role: "admin".into() };
    assert_eq!(refused_code(apply_as(&id_of(&v), &stale, None)), "role_required");
    assert!(!grant_of(&node_id, &w).allow_userns, "nothing written");
    // The owner token always passes.
    assert!(matches!(apply_as(&id_of(&v), &Answerer::OwnerToken, None), super::super::Applied::Done { .. }));
    assert!(grant_of(&node_id, &w).allow_userns);
}

/// Spec 2: one node per card, and only a node this server owns. A node
/// shared to this server by another server is refused at the ask with the
/// plain reason, and a node that turns shared before the click is stale.
#[test]
fn a_node_shared_to_this_server_is_refused() {
    let _e = env();
    let w = ws("unten");
    let (ten_id, ten) = node(&w, "node-t", true);
    let (s, v) = ask(&w, ON, json!({ "node": ten }));
    assert_eq!((s.as_str(), code_of(&v)), ("409 Conflict", "userns_owner_only"), "{v}");
    let hint = v["error"]["hint"].as_str().expect("hint");
    assert!(hint.contains(&format!("this server is a tenant of {ten}, so its jobs can't make user namespaces there")), "{hint}");
    // One node per card: a list is no node.
    let (_, other) = node(&w, "node-o", false);
    let (s, v) = ask(&w, ON, json!({ "node": format!("{other},{ten}") }));
    assert_eq!((s.as_str(), code_of(&v)), ("400 Bad Request", "bad_params"), "{v}");
    let stored: i64 = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.query_row("SELECT COUNT(*) FROM permission_requests WHERE workspace_id = ?1", [&w.id], |r| r.get(0)).expect("count")
    };
    assert_eq!(stored, 0, "a refused ask stores no request");

    // Owned at the ask, shared by the click: stale, nothing written.
    let (own_id, own) = node(&w, "node-c", false);
    let v = ask_ok(&w, ON, json!({ "node": own }));
    {
        let db = k2_core::db::shared();
        store::set_tenant_of(&db.lock(), &own_id, "other-server.example").expect("tenant");
    }
    let (s, a) = answer_as("owner", &w, &card_of(&v), json!({ "answer": "Allow" }));
    assert_eq!(s, "200 OK", "{a}");
    assert_eq!(row(&id_of(&v)).state, RequestState::Stale);
    assert!(!grant_of(&own_id, &w).allow_userns && !grant_of(&ten_id, &w).allow_userns, "nothing written");
}

/// Spec 3: `no-addr-filter` only with `--userns`: the card always grants
/// both, the off card takes no `no-addr-filter=`, the grant route refuses
/// it alone. And a job may use it only with `--network none`, checked at
/// submit by the controller even with the grant in place: alone, with
/// `--userns` but the default network, with a network other than none,
/// or with dummy interfaces, each is refused and no job is stored.
#[test]
fn no_addr_filter_goes_only_with_userns_and_network_none() {
    let _e = env();
    let w = ws("unnaf");
    let (node_id, name) = node(&w, "node-d", false);
    let _live = Online::attach(&node_id);
    for (action, params) in [(OFF, json!({ "node": name, "no-addr-filter": "on" })), (ON, json!({ "node": name, "no-addr-filter": "off" }))] {
        let (s, v) = ask(&w, action, params.clone());
        assert_eq!((s.as_str(), code_of(&v)), ("400 Bad Request", "bad_params"), "{action} {params}: {v}");
    }
    let r = crate::compute_routes::handle(
        super::GRANT_ROUTE,
        Who::Owner,
        json!({ "node": name, "workspace": w.id, "allowNoAddrFilter": true }).to_string().as_bytes(),
        &HashMap::new(),
    );
    assert!(r.status.starts_with("400") && r.body.contains("no_addr_filter_invalid"), "{} {}", r.status, r.body);
    assert!(!grant_of(&node_id, &w).allow_no_addr_filter);

    // Allow on the card: both, together.
    let v = ask_ok(&w, ON, json!({ "node": name, "no-addr-filter": "on" }));
    let vw = view(&w, &card_of(&v));
    let cons = vw["consequences"].as_str().expect("consequences");
    for must in ["without its per-job address filter, but only with --network none", "loopback only", "not this server, not the node's other jobs and not the internet"] {
        assert!(cons.contains(must), "{must}: {cons}");
    }
    let (s, a) = answer_as("owner", &w, &card_of(&v), json!({ "answer": "Allow" }));
    assert_eq!((s.as_str(), &a["action"]["result"]["outcome"]), ("200 OK", &json!("approved")), "{a}");
    let g = grant_of(&node_id, &w);
    assert!(g.allow_userns && g.allow_no_addr_filter, "both granted");

    // At submit, the grant in place: never without --userns and --network none.
    for (extra, want) in [
        (json!({ "node": name, "noAddrFilter": true }), "no_addr_filter_invalid"),
        (json!({ "node": name, "noAddrFilter": true, "network": "none" }), "no_addr_filter_invalid"),
        (json!({ "node": name, "userns": true, "noAddrFilter": true }), "no_addr_filter_invalid"),
        (json!({ "node": name, "userns": true, "noAddrFilter": true, "network": "full" }), "job_network_invalid"),
        (json!({ "node": name, "userns": true, "noAddrFilter": true, "network": "none", "netnsDummies": ["lane0=10.254.254.1/32"] }), "no_addr_filter_invalid"),
    ] {
        let (s, v) = run(&w, extra.clone());
        assert_eq!((s, code_of(&v)), (400, want), "{extra}: {v}");
    }
    assert_eq!(jobs_of(&w), 0, "no refused job is stored");
    // With both: it runs there, the asks in its plan.
    let (s, v) = run(&w, json!({ "node": name, "userns": true, "noAddrFilter": true, "network": "none" }));
    assert_eq!(s, 200, "{v}");
    let job = v["job"]["id"].as_str().expect("a job").to_string();
    let plan = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::job_by_id(&conn, &job).expect("job row").plan().expect("a plan")
    };
    assert!(plan.userns && plan.no_addr_filter);
}

/// Spec 4: every answer writes a `card_answers` row with its tier (a Deny
/// too), Allow writes the grant as the person who tapped (its row, a
/// `grant` event) and `k2 compute grants` shows it. Asked again: already
/// done.
#[test]
fn each_answer_is_recorded_and_the_grant_shows_in_compute_grants() {
    let _e = env();
    let w = ws("unrec");
    let (node_id, name) = node(&w, "node-e", false);
    let ada = login("unadm", Role::Admin);
    let admin_id = k2_core::connect_users::user_uuid(&ada).expect("user id").expect("the Admin has an id");

    let v = ask_ok(&w, ON, json!({ "node": name }));
    let (s, a) = answer_as(&ada, &w, &card_of(&v), json!({ "answer": "Deny", "reason": "not this week" }));
    assert_eq!(s, "200 OK", "{a}");
    assert_eq!(row(&id_of(&v)).state, RequestState::Denied);
    assert!(!grant_of(&node_id, &w).allow_userns, "a Deny changes nothing");

    let v = ask_ok(&w, ON, json!({ "node": name, "no-addr-filter": "on" }));
    let (s, a) = answer_as(&ada, &w, &card_of(&v), json!({ "answer": "Allow" }));
    assert_eq!((s.as_str(), &a["action"]["result"]["outcome"]), ("200 OK", &json!("approved")), "{a}");
    let turn = last_turn(&w);
    assert!(turn.contains(" approved by ") && turn.contains(": Allow user namespaces in compute jobs (") && turn.contains(&format!("is now on for {} on {name}", w.handle)), "{turn}");
    assert_eq!(
        row(&id_of(&v)).result_message.as_deref(),
        Some(format!("{}'s jobs on {name} may make user namespaces now (--userns), and drop their address filter with --network none (--no-addr-filter).", w.handle).as_str())
    );

    let rows = record(&w, ON);
    let decisions: Vec<(&str, &str, &str, &str)> =
        rows.iter().map(|r| (r.event.as_str(), r.tier.as_str(), r.decision.as_str(), r.approver_id.as_str())).collect();
    assert!(decisions.contains(&("answered", "admin", "denied", admin_id.as_str())), "{decisions:?}");
    assert!(decisions.contains(&("answered", "admin", "approved_standing", admin_id.as_str())) || decisions.contains(&("answered", "admin", "approved", admin_id.as_str())), "{decisions:?}");
    assert!(rows.iter().all(|r| r.tier == "admin" && r.kind == "permission"), "{decisions:?}");

    let g = grant_of(&node_id, &w);
    assert!(g.allow_userns && g.allow_no_addr_filter);
    assert_eq!(g.granted_by, format!("login:{ada}"), "the person who tapped");
    let event: Value = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let (by, detail): (String, String) = conn
            .query_row("SELECT actor, detail_json FROM compute_events WHERE kind = 'grant' AND node_id = ?1 ORDER BY id DESC LIMIT 1", [&node_id], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .expect("a grant event");
        assert_eq!(by, format!("login:{ada}"));
        serde_json::from_str(&detail).expect("json")
    };
    assert_eq!((&event["allowUserns"], &event["allowNoAddrFilter"]), (&json!(true), &json!(true)), "{event}");
    let p: HashMap<String, String> = [("node".to_string(), name.clone()), ("workspace".to_string(), w.id.clone())].into();
    let r = crate::compute_routes::handle("/cli/compute/grants", Who::Owner, b"", &p);
    let listed: Value = serde_json::from_str(&r.body).expect("json");
    assert_eq!((&listed["grants"][0]["allowUserns"], &listed["grants"][0]["allowNoAddrFilter"]), (&json!(true), &json!(true)), "{listed}");

    let (s, again) = ask(&w, ON, json!({ "node": name, "no-addr-filter": "on" }));
    assert_eq!((s.as_str(), &again["status"]), ("200 OK", &json!("already_done")), "{again}");
    let (s, again) = ask(&w, ON, json!({ "node": name }));
    assert_eq!((s.as_str(), &again["status"]), ("200 OK", &json!("already_done")), "--userns alone is in it: {again}");
}

/// Spec 5: the off card revokes it, and the next job is refused at once.
#[test]
fn the_off_card_revokes_it_and_the_next_job_is_refused() {
    let _e = env();
    let w = ws("unoff");
    let (node_id, name) = node(&w, "node-f", false);
    let _live = Online::attach(&node_id);
    // Nothing to turn off yet.
    let (s, v) = ask(&w, OFF, json!({ "node": name }));
    assert_eq!((s.as_str(), &v["status"]), ("200 OK", &json!("already_done")), "{v}");

    let v = ask_ok(&w, ON, json!({ "node": name, "no-addr-filter": "on" }));
    let (s, a) = answer_as("owner", &w, &card_of(&v), json!({ "answer": "Allow" }));
    assert_eq!(s, "200 OK", "{a}");
    let (s, j) = run(&w, json!({ "node": name, "userns": true }));
    assert_eq!(s, 200, "granted: {j}");

    let v = ask_ok(&w, OFF, json!({ "node": name }));
    let vw = view(&w, &card_of(&v));
    assert_eq!(vw["direction"], "tighten", "{vw}");
    assert_eq!(vw["approvers"]["floor"], "admin", "{vw}");
    assert_eq!(answer_as_the_agent(&w, &card_of(&v), "Allow"), "403 Forbidden", "not even the off card");
    let (s, a) = answer_as("owner", &w, &card_of(&v), json!({ "answer": "Allow" }));
    assert_eq!((s.as_str(), &a["action"]["result"]["outcome"]), ("200 OK", &json!("approved")), "{a}");
    let g = grant_of(&node_id, &w);
    assert!(!g.allow_userns && !g.allow_no_addr_filter, "both off");
    assert_eq!((g.max_job_secs, g.max_parallel), (k2_core::compute::DEFAULT_MAX_JOB_SECS, k2_core::compute::DEFAULT_MAX_PARALLEL), "limits as they were");
    assert!(record(&w, OFF).iter().any(|r| r.event == "answered" && r.tier == "admin"), "the off answer is recorded");

    let before = jobs_of(&w);
    for extra in [json!({ "node": name, "userns": true }), json!({ "userns": true }), json!({ "userns": true, "network": "none", "noAddrFilter": true })] {
        let (s, v) = run(&w, extra.clone());
        assert_eq!((s, code_of(&v)), (403, "userns_not_granted"), "{extra}: {v}");
    }
    assert_eq!(jobs_of(&w), before, "no new job");
    let (s, v) = run(&w, json!({ "node": name }));
    assert_eq!(s, 200, "a job without --userns still runs: {v}");
}

/// Spec 6: the refusal a `--userns` job gets (named node or placed, with
/// or without `--no-addr-filter`) teaches exactly this card: the node, and
/// `no-addr-filter=on` when the job asked for it. The printed values ask
/// for exactly that card. The agent's own `k2 compute grant <node>
/// --userns [--no-addr-filter]` teaches the same; a limit beside it, or
/// another workspace's grant, does not.
#[test]
fn the_refusal_fills_the_card_in() {
    let _e = env();
    let w = ws("unwall");
    let other = ws("unwallo");
    let (node_id, name) = node(&w, "node-g", false);
    let _live = Online::attach(&node_id);
    let mut taught: Vec<Value> = Vec::new();
    for (extra, params) in [
        (json!({ "node": name, "userns": true }), format!("node={name}")),
        (json!({ "userns": true }), format!("node={name}")),
        (json!({ "node": name, "userns": true, "network": "none", "noAddrFilter": true }), format!("no-addr-filter=on node={name}")),
        (json!({ "userns": true, "network": "none", "noAddrFilter": true }), format!("no-addr-filter=on node={name}")),
    ] {
        let mut sent = extra.clone();
        sent["workspace"] = json!(w.id);
        let (s, refused) = run(&w, extra.clone());
        assert_eq!((s, code_of(&refused)), (403, "userns_not_granted"), "{extra}: {refused}");
        assert_eq!(refused["error"]["node"], json!(name), "{refused}");
        let naf = extra.get("noAddrFilter").is_some();
        assert_eq!(refused["error"].get("noAddrFilter"), naf.then_some(&json!(true)), "said only when asked: {refused}");
        let p = teach("/cli/compute/run", &w, &sent, &refused);
        assert_eq!(p["action"], ON, "{extra}: {p}");
        assert_eq!(p["approvers"], "owner or admin", "{p}");
        assert_eq!(p["command"], line(&params), "{extra}: {p}");
        if !taught.contains(&p["params"]) {
            taught.push(p["params"].clone());
        }
    }
    // The values it prints ask for exactly that card.
    assert_eq!(taught.len(), 2, "{taught:?}");
    for params in taught {
        let asked = ask_ok(&w, ON, params.clone());
        let r = row(&id_of(&asked));
        assert_eq!(r.action, ON);
        assert_eq!(r.params.get("node"), Some(&json!(name)), "{params}");
        assert_eq!(r.params.get("no-addr-filter"), params.get("no-addr-filter"), "{params}");
    }

    // The agent's own grant change (refused owner_only before the body is read).
    let refused = json!({ "ok": false, "error": { "code": "owner_only", "hint": "x" } });
    for (body, params) in [
        (json!({ "node": name, "allowUserns": true }), format!("node={name}")),
        (json!({ "node": name, "workspace": w.handle, "allowUserns": true, "allowNoAddrFilter": true }), format!("no-addr-filter=on node={name}")),
        (json!({ "node": name, "workspace": w.id, "allowUserns": true, "allowNoAddrFilter": false }), format!("node={name}")),
    ] {
        let p = teach(super::GRANT_ROUTE, &w, &body, &refused);
        assert_eq!(p["command"], line(&params), "{body}: {p}");
    }
    for body in [
        json!({ "node": name, "workspace": other.handle, "allowUserns": true }),
        json!({ "node": name, "allowUserns": true, "maxJobSecs": 14_400 }),
        json!({ "node": name, "allowUserns": true, "allowGpu": true }),
        json!({ "node": name, "allowUserns": false }),
        json!({ "node": name, "allowNoAddrFilter": true }),
    ] {
        let p = teach(super::GRANT_ROUTE, &w, &body, &refused);
        assert_ne!(p["action"], ON, "{body}: {p}");
    }
    // A tenant node's refusal is no card's.
    let (ten_id, ten) = node(&w, "node-u", true);
    let _ten_live = Online::attach(&ten_id);
    let body = json!({ "node": ten, "userns": true });
    let (s, refused) = run(&w, body.clone());
    assert_eq!((s, code_of(&refused)), (403, "userns_owner_only"), "{refused}");
    let p = teach("/cli/compute/run", &w, &body, &refused);
    assert_ne!(p["action"], ON, "{p}");
}

/// No grant row on the node, the workspace's "Let this agent use compute
/// nodes" on: Allow gives it a grant with the default limits plus
/// `--userns`, and `--no-addr-filter` only when the card asked. With the
/// switch off there is nothing to give it a grant from: the ask is refused
/// with the plain reason, and a card asked while it was on goes stale at
/// the click with the same reason, writing nothing.
#[test]
fn allow_with_no_grant_row_gives_one_with_the_default_limits() {
    let _e = env();
    let w = ws("unnew");
    let (a_id, a) = node(&w, "node-h", false);
    let (b_id, b) = node(&w, "node-i", false);
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        assert!(store::revoke_grant(&conn, &a_id, &w.id).expect("revoke") && store::revoke_grant(&conn, &b_id, &w.id).expect("revoke"));
    }
    let no_grant = |id: &str| {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::grant(&conn, id, &w.id).is_none()
    };
    assert!(no_grant(&a_id) && no_grant(&b_id));

    for (id, name, params, naf) in [(&a_id, &a, json!({ "node": a }), false), (&b_id, &b, json!({ "node": b, "no-addr-filter": "on" }), true)] {
        let v = ask_ok(&w, ON, params.clone());
        let cons = view(&w, &card_of(&v))["consequences"].as_str().expect("consequences").to_string();
        assert!(cons.contains(&format!("{} has no grant on {name} yet: this gives it one, with the default limits.", w.handle)), "{cons}");
        let (s, ans) = answer_as("owner", &w, &card_of(&v), json!({ "answer": "Allow" }));
        assert_eq!((s.as_str(), &ans["action"]["result"]["outcome"]), ("200 OK", &json!("approved")), "{params}: {ans}");
        let g = grant_of(id, &w);
        assert_eq!(g.max_job_secs, k2_core::compute::DEFAULT_MAX_JOB_SECS, "{params}");
        assert!(g.max_disk_gb >= 1, "{params}: disk {}", g.max_disk_gb);
        assert_eq!((g.max_parallel, g.max_queued), (k2_core::compute::DEFAULT_MAX_PARALLEL, k2_core::compute::DEFAULT_MAX_QUEUED), "{params}");
        assert!(g.allow_userns, "{params}");
        assert_eq!(g.allow_no_addr_filter, naf, "{params}: --no-addr-filter only when asked");
        assert!(!g.allow_ci && !g.allow_gpu, "{params}: nothing else");
        assert_eq!(g.granted_by, "owner");
    }

    // The switch off, no grant row: refused at the ask, with the reason.
    let (c_id, c) = node(&w, "node-j", false);
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        assert!(store::revoke_grant(&conn, &c_id, &w.id).expect("revoke"));
        store::set_agents_can_use_compute(&conn, &w.id, false).expect("switch off");
    }
    let reason = format!("{} has no grant on '{c}' and can't use compute nodes: ask for that first ({CLI_NAME} permission request compute.use", w.handle);
    let (s, v) = ask(&w, ON, json!({ "node": c }));
    assert_eq!((s.as_str(), code_of(&v)), ("400 Bad Request", "bad_params"), "{v}");
    assert!(v["error"]["hint"].as_str().expect("hint").contains(&reason), "{v}");

    // Asked while it was on, turned off before the click: stale, nothing written.
    {
        let db = k2_core::db::shared();
        store::set_agents_can_use_compute(&db.lock(), &w.id, true).expect("switch on");
    }
    let v = ask_ok(&w, ON, json!({ "node": c }));
    {
        let db = k2_core::db::shared();
        store::set_agents_can_use_compute(&db.lock(), &w.id, false).expect("switch off");
    }
    let (s, ans) = answer_as("owner", &w, &card_of(&v), json!({ "answer": "Allow" }));
    assert_eq!(s, "200 OK", "{ans}");
    let r = row(&id_of(&v));
    assert_eq!(r.state, RequestState::Stale);
    let turn = last_turn(&w);
    assert!(turn.contains(" stale: ") && turn.contains(&reason) && turn.contains("Nothing was applied."), "{turn}");
    assert!(no_grant(&c_id), "no grant written");
}
