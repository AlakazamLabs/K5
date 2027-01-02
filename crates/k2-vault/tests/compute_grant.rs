//! Compute secret-env (prd-compute-secret-env-v1 SE10, SE13–SE15): a
//! `compute:<ws>/<node>` grant reaches that workspace's jobs on that node;
//! `compute:<ws>/*` only nodes this server owns; never an implicit
//! workspace grant; env delivery only; people-only grants; one audit row
//! per release, written at once. Fake secrets only.

use std::sync::Arc;

use k2_vault::confirm::KdfCost;
use k2_vault::fsutil::TestDir;
use k2_vault::keystore::fake::FakeKeyStore;
use k2_vault::keystore::KeyStore;
use k2_vault::*;

const VALUE: &str = "k2test-secret-COMPUTE-9f8e7d6c5b4a3210";

fn open(t: &TestDir) -> LocalVault {
    let ks = Arc::new(FakeKeyStore::new());
    LocalVault::open(t.path().join("vault"), ks as Arc<dyn KeyStore>, OpenOptions { kdf: KdfCost::Floor }).expect("open vault")
}

fn agent(ws: &str, manage: bool) -> Actor {
    Actor::Agent(AgentActor { workspace_id: ws.into(), session_id: Some("s1".into()), shell: false, vault_manage: manage })
}

fn compute(ws: &str, node: &str, gen: u32, owned: bool) -> Requester {
    Requester::Compute { workspace_id: ws.into(), node_id: node.into(), job_id: "job-1".into(), generation: gen, owned_node: owned, lane_seat: None }
}

/// A release the controller checked against the lane seat `seat` (V25).
fn compute_on_seat(ws: &str, node: &str, seat: Option<&str>) -> Requester {
    Requester::Compute { workspace_id: ws.into(), node_id: node.into(), job_id: "job-1".into(), generation: 1, owned_node: false, lane_seat: seat.map(str::to_string) }
}

fn grant(v: &LocalVault, sel: Selector, consumer: Consumer, d: Delivery, env: Option<&str>, by: &Actor) -> Result<Grant> {
    v.grant(
        GrantRequest {
            selector: sel,
            consumer,
            delivery: d,
            env_name: env.map(str::to_string),
            file_name: None,
            hosts_narrowed: None,
            expires_at: None,
            version: None,
        },
        by,
    )
}

fn put_ws_secret(v: &LocalVault) -> (Selector, String) {
    let mut r = PutRequest::new(Namespace::User, Scope::workspace("ws-rel"), "GMAIL_CLIENT_SECRET", Kind::ApiKey);
    r.default_delivery = Some(Delivery::Fetch);
    r.delivery_ceiling = Some(Delivery::Env);
    r.hosts = vec!["oauth2.googleapis.com".into()];
    let m = v.put(r, SecretBytes::from_slice(VALUE.as_bytes()), &Actor::Owner).expect("put").meta;
    (Selector::user(Scope::workspace("ws-rel"), "GMAIL_CLIENT_SECRET"), m.id)
}

fn compute_rows(v: &LocalVault, secret_id: &str) -> Vec<AuditRow> {
    v.audit(&AuditQuery { secret_id: Some(secret_id.into()), ..Default::default() }, &Actor::Owner)
        .expect("audit")
        .into_iter()
        .filter(|r| r.actor.starts_with("compute:"))
        .collect()
}

#[test]
fn a_named_node_grant_reaches_that_node_only() {
    let t = TestDir::new("compute-grant");
    let v = open(&t);
    let (sel, id) = put_ws_secret(&v);

    // No grant: the workspace's implicit right never reaches a node.
    let e = v.resolve(&sel, Use::Env, &compute("ws-rel", "node-a", 1, true)).err().expect("no implicit grant");
    assert_eq!(e.code, "delivery_not_granted");
    // An explicit workspace grant isn't a compute grant either.
    grant(&v, sel.clone(), Consumer::workspace("ws-rel"), Delivery::Env, None, &Actor::Owner).expect("ws grant");
    assert!(v.resolve(&sel, Use::Env, &compute("ws-rel", "node-a", 1, true)).is_err());

    grant(&v, sel.clone(), Consumer::compute("ws-rel", "node-a"), Delivery::Env, Some("BUILD_GMAIL_CLIENT_SECRET"), &Actor::Owner).expect("owner grants");
    let got = v.resolve(&sel, Use::Env, &compute("ws-rel", "node-a", 1, false)).expect("named node resolves, owned or not");
    assert_eq!(got.value.expose(), VALUE.as_bytes());
    assert_eq!(got.env_name.as_deref(), Some("BUILD_GMAIL_CLIENT_SECRET"));
    // Another node, another workspace on that node: nothing.
    assert!(v.resolve(&sel, Use::Env, &compute("ws-rel", "node-b", 1, true)).is_err());
    assert!(v.resolve(&sel, Use::Env, &compute("ws-x", "node-a", 1, true)).is_err());
    // Only env: a compute requester never gets api.
    assert!(v.resolve(&sel, Use::Api, &compute("ws-rel", "node-a", 1, true)).is_err());

    // One audit row per release, at once (no rollup flush in between),
    // naming the node, the job and the attempt; never the value.
    let rows = compute_rows(&v, &id);
    let ok: Vec<_> = rows.iter().filter(|r| r.outcome == "ok").collect();
    assert_eq!(ok.len(), 1, "{rows:?}");
    assert_eq!(ok[0].actor, "compute:ws-rel/node-a");
    assert_eq!(ok[0].consumer.as_deref(), Some("compute:ws-rel/node-a job job-1 gen 1"));
    assert_eq!(ok[0].count, 1);
    // A retry is a new generation: a second row of its own.
    v.resolve(&sel, Use::Env, &compute("ws-rel", "node-a", 2, false)).expect("retry");
    let ok2 = compute_rows(&v, &id).into_iter().filter(|r| r.outcome == "ok").count();
    assert_eq!(ok2, 2);
    // Denials are audited too.
    assert!(compute_rows(&v, &id).iter().any(|r| r.outcome.starts_with("deny:")), "denials are audited");
    for r in compute_rows(&v, &id) {
        let all = format!("{r:?}");
        assert!(!all.contains(VALUE), "audit row carries the value: {all}");
    }
    // Revoked: the next attempt is refused.
    let g = v.grants_to(&Consumer::compute("ws-rel", "node-a")).expect("grants_to");
    assert_eq!(g.len(), 1);
    assert_eq!(g[0].1, "GMAIL_CLIENT_SECRET");
    v.revoke(&g[0].0.id, &Actor::Owner).expect("revoke");
    assert!(v.resolve(&sel, Use::Env, &compute("ws-rel", "node-a", 3, false)).is_err());
}

#[test]
fn star_covers_only_nodes_this_server_owns() {
    let t = TestDir::new("compute-grant-star");
    let v = open(&t);
    let (sel, _) = put_ws_secret(&v);
    grant(&v, sel.clone(), Consumer::compute("ws-rel", "*"), Delivery::Env, None, &Actor::Owner).expect("owner grants *");
    let got = v.resolve(&sel, Use::Env, &compute("ws-rel", "node-own", 1, true)).expect("owned node");
    assert_eq!(got.env_name.as_deref(), Some("GMAIL_CLIENT_SECRET"), "the default env name");
    let e = v.resolve(&sel, Use::Env, &compute("ws-rel", "node-tenant", 1, false)).err().expect("a tenant node needs a named grant");
    assert_eq!(e.code, "delivery_not_granted");
    assert!(v.resolve(&sel, Use::Env, &compute("ws-x", "node-own", 1, true)).is_err());
}

#[test]
fn compute_grants_are_env_only_user_only_and_people_only() {
    let t = TestDir::new("compute-grant-rules");
    let v = open(&t);
    let (sel, _) = put_ws_secret(&v);
    for d in [Delivery::Fetch, Delivery::File, Delivery::Api] {
        let e = grant(&v, sel.clone(), Consumer::compute("ws-rel", "node-a"), d, None, &Actor::Owner).expect_err("not env");
        assert!(e.code == "bad_delivery" || e.code == "delivery_above_ceiling", "{d:?}: {}", e.code);
    }
    let bad = Consumer { kind: ConsumerKind::Compute, id: "no-slash".into() };
    assert_eq!(grant(&v, sel.clone(), bad, Delivery::Env, None, &Actor::Owner).expect_err("bad id").code, "bad_consumer");
    // The env name passes the vault's deny list.
    assert!(grant(&v, sel.clone(), Consumer::compute("ws-rel", "node-a"), Delivery::Env, Some("LD_PRELOAD"), &Actor::Owner).is_err());
    // Agents: refused, the workspace's own agent and an IT agent alike (SV7).
    let e = grant(&v, sel.clone(), Consumer::compute("ws-rel", "node-a"), Delivery::Env, None, &agent("ws-rel", false)).expect_err("own agent");
    assert_eq!(e.code, "vault_owner_confirm_required");
    let mut r = PutRequest::new(Namespace::User, Scope::server(), "FLEET_KEY", Kind::ApiKey);
    r.hosts = vec!["api.example.com".into()];
    r.delivery_ceiling = Some(Delivery::Env);
    v.put(r, SecretBytes::from_slice(VALUE.as_bytes()), &Actor::Owner).expect("put server secret");
    let srv = Selector::user(Scope::server(), "FLEET_KEY");
    let e = grant(&v, srv.clone(), Consumer::compute("ws-sales", "*"), Delivery::Env, None, &agent("ws-it", true)).expect_err("IT agent");
    assert_eq!(e.code, "vault_owner_confirm_required");
    assert!(v.grants_to(&Consumer::compute("ws-sales", "*")).expect("grants").is_empty());
    // A system-namespace secret never goes to compute.
    let mut s = PutRequest::new(Namespace::System, Scope::engine("stalwart"), "SYS_KEY", Kind::ApiKey);
    s.delivery_ceiling = Some(Delivery::Env);
    v.put(s, SecretBytes::from_slice(VALUE.as_bytes()), &Actor::System("mail".into())).expect("system put");
    let e = grant(&v, Selector::system(Scope::engine("stalwart"), "SYS_KEY"), Consumer::compute("ws-rel", "*"), Delivery::Env, None, &Actor::System("mail".into()))
        .expect_err("system secret");
    assert_eq!(e.code, "bad_consumer");
}

/// C3b (V25/V26): a lane grant `<ws>/@lane-<seat>` reaches a job only when
/// the controller checked the node against that seat (`lane_seat`); never
/// another seat, another workspace, or a release with no seat. It is env
/// only and people only like a node grant, and it is never read as a node
/// grant (an older daemon's `compute_parts` refuses the `@`).
#[test]
fn a_lane_grant_reaches_only_a_release_checked_against_its_seat() {
    let t = TestDir::new("compute-grant-lane");
    let v = open(&t);
    let (sel, id) = put_ws_secret(&v);
    let lane = Consumer::compute_lane("ws-rel", "seat-1");
    assert_eq!(lane.compute_parts(), None, "older daemons fail closed on it");
    // People only, env only.
    let e = grant(&v, sel.clone(), lane.clone(), Delivery::Env, None, &agent("ws-rel", true)).expect_err("agents never grant to compute");
    assert_eq!(e.code, "vault_owner_confirm_required");
    assert!(grant(&v, sel.clone(), lane.clone(), Delivery::Fetch, None, &Actor::Owner).is_err(), "env only");
    grant(&v, sel.clone(), lane.clone(), Delivery::Env, Some("BUILD_GMAIL_CLIENT_SECRET"), &Actor::Owner).expect("owner grants to the lane");

    // No seat checked: nothing, on any node.
    let e = v.resolve(&sel, Use::Env, &compute_on_seat("ws-rel", "node-a", None)).err().expect("no seat checked");
    assert_eq!(e.code, "delivery_not_granted");
    assert!(v.resolve(&sel, Use::Env, &compute("ws-rel", "node-a", 1, true)).is_err(), "an owned node isn't on a lane by itself");
    // Another seat, another workspace: nothing.
    assert!(v.resolve(&sel, Use::Env, &compute_on_seat("ws-rel", "node-a", Some("seat-2"))).is_err());
    assert!(v.resolve(&sel, Use::Env, &compute_on_seat("ws-x", "node-a", Some("seat-1"))).is_err());
    // The seat the controller checked: any node of it.
    for node in ["node-a", "node-b"] {
        let got = v.resolve(&sel, Use::Env, &compute_on_seat("ws-rel", node, Some("seat-1"))).expect("on the seat");
        assert_eq!(got.value.expose(), VALUE.as_bytes());
        assert_eq!(got.env_name.as_deref(), Some("BUILD_GMAIL_CLIENT_SECRET"));
    }
    // Audit rows name the node and the job, never the value.
    let ok: Vec<_> = compute_rows(&v, &id).into_iter().filter(|r| r.outcome == "ok").collect();
    assert_eq!(ok.len(), 2, "{ok:?}");
    for r in compute_rows(&v, &id) {
        assert!(!format!("{r:?}").contains(VALUE), "audit row carries the value");
    }
    // A node grant elsewhere doesn't make a lane grant match, nor the reverse.
    let g = v.grants_to(&lane).expect("grants_to lane");
    assert_eq!(g.len(), 1);
    assert!(v.grants_to(&Consumer::compute("ws-rel", "*")).expect("star").is_empty());
    v.revoke(&g[0].0.id, &Actor::Owner).expect("revoke");
    assert!(v.resolve(&sel, Use::Env, &compute_on_seat("ws-rel", "node-a", Some("seat-1"))).is_err(), "revoked");
    // A malformed lane id is refused as a consumer.
    let bad = Consumer { kind: ConsumerKind::Compute, id: "ws-rel/@lane-Bad Seat".into() };
    assert_eq!(grant(&v, sel, bad, Delivery::Env, None, &Actor::Owner).expect_err("bad lane id").code, "bad_consumer");
}

#[test]
fn the_compute_kind_is_known_and_last() {
    // R3: new consumer kinds go last; an older build (0.46.3) doesn't know
    // `compute` and skips such rows (R2, row_tolerance.rs proves the skip
    // with a made-up kind).
    assert_eq!(ConsumerKind::parse("compute").expect("known"), ConsumerKind::Compute);
    assert_eq!(ConsumerKind::Compute.code() as usize, ConsumerKind::ALL.len() - 1);
    assert_eq!(compute("w", "n", 1, true).label(), "compute:w/n");
}

// ── several shares at once ───────────────────────────────────────────

fn ask(sel: &Selector, node: &str, env: Option<&str>) -> GrantRequest {
    GrantRequest {
        selector: sel.clone(),
        consumer: Consumer::compute("ws-rel", node),
        delivery: Delivery::Env,
        env_name: env.map(str::to_string),
        file_name: None,
        hosts_narrowed: None,
        expires_at: None,
        version: None,
    }
}

fn env_secret(v: &LocalVault, name: &str) -> (Selector, String) {
    let mut r = PutRequest::new(Namespace::User, Scope::workspace("ws-rel"), name, Kind::Generic);
    r.default_delivery = Some(Delivery::Env);
    r.delivery_ceiling = Some(Delivery::Env);
    let id = v.put(r, SecretBytes::from_slice(VALUE.as_bytes()), &Actor::Owner).expect("put").meta.id;
    (Selector::Id(id.clone()), id)
}

/// The vault's `grant` rows with this outcome, as (secret id, consumer).
fn grant_rows(v: &LocalVault, outcome: &str) -> Vec<(String, String)> {
    let mut rows: Vec<(String, String)> = v
        .audit(&AuditQuery { limit: Some(500), ..Default::default() }, &Actor::Owner)
        .expect("audit")
        .into_iter()
        .filter(|r| r.action == "grant" && r.outcome == outcome)
        .map(|r| (r.secret_id.expect("a secret"), r.consumer.expect("a consumer")))
        .collect();
    rows.sort();
    rows
}

/// Three secrets on four nodes and one secret on one of them: thirteen
/// shares in one go, one audit row each.
#[test]
fn an_uneven_list_of_shares_is_made_together() {
    let t = TestDir::new("grant-many");
    let v = open(&t);
    let secrets: Vec<(Selector, String)> = ["KEY_A", "KEY_B", "KEY_C"].iter().map(|n| env_secret(&v, n)).collect();
    let (one, one_id) = env_secret(&v, "KEY_D");
    let nodes = ["node-a", "node-b", "node-c", "node-d"];
    let mut list: Vec<GrantRequest> = secrets.iter().flat_map(|(s, _)| nodes.iter().map(move |n| ask(s, n, None))).collect();
    list.push(ask(&one, "node-a", Some("OTHER_NAME")));
    let made = v.grant_many(list, &Actor::Owner).expect("all of them");
    assert_eq!(made.len(), 13);
    for n in nodes {
        let got = v.grants_to(&Consumer::compute("ws-rel", n)).expect("grants");
        assert_eq!(got.len(), if n == "node-a" { 4 } else { 3 }, "{n}: {got:?}");
    }
    assert_eq!(made[12].env_name.as_deref(), Some("OTHER_NAME"));
    let mut want: Vec<(String, String)> = secrets.iter().flat_map(|(_, id)| nodes.iter().map(move |n| (id.clone(), format!("compute:ws-rel/{n}")))).collect();
    want.push((one_id, "compute:ws-rel/node-a".into()));
    want.sort();
    assert_eq!(grant_rows(&v, "ok"), want, "one row per share");
    v.verify_audit_chain().expect("the log's chain holds");
    // Each one works like a share made alone.
    let got = v.resolve(&one, Use::Env, &compute("ws-rel", "node-a", 1, false)).expect("reaches the node");
    assert_eq!(got.value.expose(), VALUE.as_bytes());
    assert!(v.resolve(&one, Use::Env, &compute("ws-rel", "node-b", 1, false)).is_err(), "only the node it names");
}

/// One share that can't be made: none is, and what was there stays.
#[test]
fn one_refused_share_leaves_the_vault_as_it_was() {
    let t = TestDir::new("grant-many-none");
    let v = open(&t);
    let (a, a_id) = env_secret(&v, "KEY_A");
    let (off, off_id) = env_secret(&v, "KEY_OFF");
    v.disable(&off, &Actor::Owner).expect("disable");
    let before = v.grant(ask(&a, "node-a", Some("FIRST_NAME")), &Actor::Owner).expect("there before");
    let rows = grant_rows(&v, "ok");

    let list = |bad: GrantRequest| vec![ask(&a, "node-a", Some("SECOND_NAME")), ask(&a, "node-b", None), bad, ask(&a, "node-c", None)];
    for (bad, code) in [
        (ask(&off, "node-b", None), "secret_not_active"),
        (ask(&Selector::Id("no-such-secret".into()), "node-b", None), "not_found"),
        (ask(&a, "node-d", Some("LD_PRELOAD")), ""),
        (ask(&a, "node-b", Some("AGAIN")), "share_twice"),
        (GrantRequest { expires_at: Some("tomorrow".into()), ..ask(&a, "node-d", None) }, "bad_expiry"),
    ] {
        let e = v.grant_many(list(bad), &Actor::Owner).expect_err("refused");
        assert!(code.is_empty() || e.code == code, "{code}: {}", e.code);
        let here = v.grants_to(&Consumer::compute("ws-rel", "node-a")).expect("grants");
        assert_eq!(here.iter().map(|(g, _)| g.clone()).collect::<Vec<_>>(), vec![before.clone()], "{code}: the earlier share is untouched");
        for n in ["node-b", "node-c", "node-d"] {
            assert!(v.grants_to(&Consumer::compute("ws-rel", n)).expect("grants").is_empty(), "{code}: nothing on {n}");
        }
        assert_eq!(grant_rows(&v, "ok"), rows, "{code}: no row says a share was made");
    }
    assert_eq!(v.grant_many(Vec::new(), &Actor::Owner).expect_err("empty").code, "no_shares");

    // A refusal by policy is in the log, once, and names what was refused.
    let e = v.grant_many(list(ask(&a, "node-d", None)), &agent("ws-rel", false)).expect_err("people only");
    assert_eq!(e.code, "vault_owner_confirm_required");
    assert_eq!(grant_rows(&v, "deny:vault_owner_confirm_required"), vec![(a_id, "compute:ws-rel/node-a".to_string())]);
    assert!(v.grants_to(&Consumer::compute("ws-rel", "node-b")).expect("grants").is_empty());
    assert!(!rows.iter().any(|(id, _)| *id == off_id));
    v.verify_audit_chain().expect("the log's chain holds");
}

/// A node's shares go together, in every workspace or in one; a `*`, a lane
/// and another node's share stay, and one audit row says each.
#[test]
fn a_nodes_shares_go_together() {
    let t = TestDir::new("node-shares");
    let v = open(&t);
    let (a, a_id) = env_secret(&v, "KEY_A");
    let (b, _) = env_secret(&v, "KEY_B");
    let to = |sel: &Selector, c: Consumer| GrantRequest { consumer: c, ..ask(sel, "x", None) };
    let star = Consumer::compute("ws-rel", "*");
    let lane = Consumer::compute_lane("ws-rel", "node-a");
    v.grant_many(
        vec![
            ask(&a, "node-a", None),
            ask(&b, "node-a", None),
            ask(&a, "node-ab", None),
            to(&a, star.clone()),
            to(&a, lane.clone()),
            to(&a, Consumer::compute("ws-two", "node-a")),
            to(&a, Consumer::workspace("ws-rel")),
        ],
        &Actor::Owner,
    )
    .expect("shares");
    let names = |c: &Consumer| v.grants_to(c).expect("grants").into_iter().map(|(_, n)| n).collect::<Vec<_>>();
    let by = Actor::System("compute".into());
    let stays = || {
        for c in [&star, &lane, &Consumer::compute("ws-rel", "node-ab"), &Consumer::workspace("ws-rel")] {
            assert_eq!(names(c), ["KEY_A"], "{c:?} stays");
        }
    };

    // Nothing there, and `*` is no node.
    for node in ["node-z", "*", ""] {
        assert!(v.drop_node_shares(node, None, &by).expect("none").is_empty(), "{node:?}");
    }
    stays();

    let mut gone: Vec<String> = v.drop_node_shares("node-a", Some("ws-rel"), &by).expect("one workspace's").into_iter().map(|(_, n)| n).collect();
    gone.sort();
    assert_eq!(gone, ["KEY_A", "KEY_B"]);
    assert!(names(&Consumer::compute("ws-rel", "node-a")).is_empty());
    assert_eq!(names(&Consumer::compute("ws-two", "node-a")), ["KEY_A"], "another workspace keeps its own");
    stays();

    let gone = v.drop_node_shares("node-a", None, &by).expect("everybody's");
    assert_eq!(gone.len(), 1);
    assert_eq!(gone[0].0.consumer, Consumer::compute("ws-two", "node-a"));
    stays();

    let rows: Vec<String> = v
        .audit(&AuditQuery { secret_id: Some(a_id), ..Default::default() }, &Actor::Owner)
        .expect("audit")
        .into_iter()
        .filter(|r| r.action == "revoke" && r.outcome == "ok" && r.actor == "system:compute")
        .filter_map(|r| r.consumer)
        .collect();
    assert_eq!(rows.len(), 2, "{rows:?}");
    for c in ["compute:ws-rel/node-a", "compute:ws-two/node-a"] {
        assert!(rows.iter().any(|r| r == c), "{c}: {rows:?}");
    }
    v.verify_audit_chain().expect("the log's chain holds");
}

/// A workspace's compute shares go together, a node's, the `*` and a lane's
/// alike; what it was given otherwise, and other workspaces' shares, stay.
#[test]
fn a_workspaces_compute_shares_go_together() {
    let t = TestDir::new("workspace-shares");
    let v = open(&t);
    let (a, _) = env_secret(&v, "KEY_A");
    let to = |c: Consumer| GrantRequest { consumer: c, ..ask(&a, "x", None) };
    let goes = [Consumer::compute("ws-rel", "node-a"), Consumer::compute("ws-rel", "*"), Consumer::compute_lane("ws-rel", "seat-1")];
    let stays = [Consumer::compute("ws-rel-2", "node-a"), Consumer::workspace("ws-rel"), Consumer::job("ws-rel", "job-1")];
    v.grant_many(goes.iter().chain(&stays).cloned().map(to).collect(), &Actor::Owner).expect("shares");
    let by = Actor::System("compute".into());
    assert!(v.drop_workspace_shares("ws-none", &by).expect("none").is_empty());
    assert_eq!(v.drop_workspace_shares("ws-rel", &by).expect("dropped").len(), 3);
    for c in &goes {
        assert!(v.grants_to(c).expect("grants").is_empty(), "{c:?} went");
    }
    for c in &stays {
        assert_eq!(v.grants_to(c).expect("grants").len(), 1, "{c:?} stays");
    }
    v.verify_audit_chain().expect("the log's chain holds");
}

/// Several shares are taken back together or not at all; an agent takes back
/// what its own jobs got on a node, a server secret too, and nothing else of
/// a secret that isn't its workspace's.
#[test]
fn shares_are_taken_back_together() {
    let t = TestDir::new("revoke-many");
    let v = open(&t);
    let (own, _) = env_secret(&v, "KEY_OWN");
    let mut r = PutRequest::new(Namespace::User, Scope::server(), "KEY_SRV", Kind::Generic);
    r.delivery_ceiling = Some(Delivery::Env);
    let srv = Selector::Id(v.put(r, SecretBytes::from_slice(VALUE.as_bytes()), &Actor::Owner).expect("put").meta.id);
    let to = |sel: &Selector, c: Consumer| GrantRequest { consumer: c, ..ask(sel, "x", None) };
    let made = v
        .grant_many(
            vec![
                ask(&own, "node-a", None),
                ask(&srv, "node-a", None),
                to(&srv, Consumer::compute("ws-rel", "*")),
                to(&srv, Consumer::compute("ws-two", "node-a")),
            ],
            &Actor::Owner,
        )
        .expect("shares");
    let ids = |which: &[usize]| which.iter().map(|i| made[*i].id.clone()).collect::<Vec<_>>();
    let left = || made.iter().filter(|g| v.grant_info(&g.id).is_some()).count();
    let me = agent("ws-rel", false);
    for bad in [ids(&[0, 1, 2]), ids(&[0, 3]), vec![made[0].id.clone(), "no-such-grant".into()], ids(&[0, 0])] {
        v.revoke_many(&bad, &me).expect_err("refused");
        assert_eq!(left(), 4, "none went: {bad:?}");
    }
    assert_eq!(v.revoke_many(&ids(&[0, 1]), &me).expect("its own jobs' shares").len(), 2);
    assert_eq!(left(), 2);
    assert_eq!(v.compute_shares("ws-rel").expect("list").into_iter().map(|(g, n)| (g.id, n)).collect::<Vec<_>>(), [(made[2].id.clone(), "KEY_SRV".to_string())]);
    v.revoke_many(&ids(&[2, 3]), &Actor::Owner).expect("the owner any");
    assert_eq!(left(), 0);
    v.verify_audit_chain().expect("the log's chain holds");
}
