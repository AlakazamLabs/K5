//! `/cli/postal/*` (prd-postal-in-k2-v1 S3 local half): off by default and
//! every route but settings, enable and link-p5 answers `postal_off` (409
//! to a person, 403 to an agent); on, a person claims an address, an agent
//! sees only its own workspace, asks on cards and tightens itself, and
//! nobody but the Owner (or an allowed Admin) answers a request, with its
//! pairing code when it carries one. The shared Postal test kit (its own
//! DB, temp HOME, a plane stub this server isn't signed in to); nothing
//! talks to the Postal network. These workspaces have no pinned Thread, so an
//! agent's ask answers `card_not_presented` here; the cards themselves are
//! `permission::actions::postal`'s tests.

use super::*;
use crate::postal_net::test_kit::PostalKit;
use serde_json::json;

fn seed_ws(tag: &str) -> Ws {
    k2_core::db::init_for_tests();
    let id = uuid::Uuid::new_v4().to_string();
    let handle = format!("{tag}{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    let path = format!("/tmp/k2-postal-{handle}");
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)", rusqlite::params![id, handle, path])
            .expect("seed project");
    }
    ws_of_id(&id).expect("ws")
}

fn call(path: &str, who: Who, post: bool, body: Value, q: &[(&str, &str)]) -> (u16, Value) {
    let params: HashMap<String, String> = q.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    let b = if post { body.to_string().into_bytes() } else { Vec::new() };
    let r = handle(path, who, post, &b, &params);
    let code: u16 = r.status.split_whitespace().next().and_then(|s| s.parse().ok()).expect("status");
    (code, serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("json {e}: {}", r.body)))
}

fn agent(ws: &Ws) -> Who {
    Who::Agent { project_id: ws.id.clone(), session_id: "sess-postal".into() }
}

fn login(role: Role) -> Who {
    Who::Login { username: format!("p{}", &uuid::Uuid::new_v4().simple().to_string()[..6]), role }
}

#[test]
fn off_by_default_every_route_answers_off_but_settings_enable_and_link_p5() {
    let _kit = PostalKit::new();
    let _off = switch_for_test(false);
    assert!(!k2_core::app_settings::AppSettings::default().postal_enabled, "the switch defaults off");
    let ws = seed_ws("poff");
    for (path, post) in [(STATUS, false), (FRIENDS, false), (CLAIM, true), (INVITE, true), (DECIDE, true), (REMOVE, true), (BLOCK, true)] {
        // A person: a 409 that says how to turn it on. An agent: a refusal
        // (403) whose hint names the card it can ask for.
        for (who, want) in [(Who::Owner, 409), (agent(&ws), 403)] {
            let (s, v) = call(path, who, post, json!({ "workspace": ws.path }), &[("workspace", &ws.path)]);
            assert_eq!((s, v["state"].as_str(), v["error"]["code"].as_str()), (want, Some("off"), Some("postal_off")), "{path}: {v}");
            if want == 403 {
                assert!(v["error"]["hint"].as_str().unwrap().contains("postal enable puts that card"), "{v}");
            }
        }
    }
    let (s, v) = call(SETTINGS, Who::Owner, false, Value::Null, &[]);
    assert_eq!((s, v["enabled"].as_bool()), (200, Some(false)), "{v}");
    // Mutating routes are POST only, off or on.
    for path in [CLAIM, INVITE, DECIDE, REMOVE, BLOCK, LINK_P5, ENABLE] {
        let (s, _) = call(path, Who::Owner, false, Value::Null, &[("workspace", &ws.path)]);
        assert_eq!(s, 405, "{path}");
    }
    let (s, _) = call(STATUS, Who::Owner, true, json!({}), &[]);
    assert_eq!(s, 405);
}

#[test]
fn only_the_owner_turns_it_on_and_the_generic_settings_route_cant() {
    let _kit = PostalKit::new();
    let _g = switch_for_test(false);
    for who in [login(Role::Admin), login(Role::Member)] {
        let (s, v) = call(SETTINGS, who, true, json!({ "enabled": true }), &[]);
        assert_eq!((s, v["error"]["code"].as_str()), (403, Some("owner_only")), "{v}");
    }
    let ws = seed_ws("pset");
    let (s, _) = call(SETTINGS, agent(&ws), true, json!({ "enabled": true }), &[]);
    assert_eq!(s, 403);
    // `k2 postal enable`: a login below the Owner is refused; an agent asks
    // on a card (no Thread here: not presented); nothing turns on.
    let (s, v) = call(ENABLE, login(Role::Admin), true, json!({}), &[]);
    assert_eq!((s, v["error"]["code"].as_str()), (403, Some("owner_only")), "{v}");
    let (s, v) = call(ENABLE, agent(&ws), true, json!({}), &[]);
    assert_eq!((s, v["error"]["code"].as_str()), (409, Some("card_not_presented")), "{v}");
    assert!(!k2_core::postal::enabled());
    let (s, v) = call(ENABLE, Who::Owner, true, json!({}), &[]);
    assert_eq!((s, v["enabled"].as_bool()), (200, Some(true)), "{v}");
    let (_, v) = call(SETTINGS, Who::Owner, true, json!({ "enabled": false }), &[]);
    assert_eq!(v["enabled"], false);
    let r = crate::settings_routes::handle_settings_update(br#"{"postalEnabled":true}"#, crate::settings_routes::SettingsActor::Owner);
    assert_eq!(r.status, "403 Forbidden", "{}", r.body);
    let (s, v) = call(SETTINGS, Who::Owner, true, json!({ "enabled": true, "adminsMayAccept": true }), &[]);
    assert_eq!((s, v["enabled"].as_bool(), v["adminsMayAccept"].as_bool()), (200, Some(true), Some(true)), "{v}");
    assert!(k2_core::postal::enabled() && k2_core::app_settings::load().postal_enabled);
    let (s, v) = call(SETTINGS, Who::Owner, true, json!({ "enabled": "yes" }), &[]);
    assert_eq!(s, 400, "{v}");
    let (_, v) = call(SETTINGS, Who::Owner, true, json!({ "enabled": false }), &[]);
    assert_eq!(v["enabled"], false);
    assert!(!k2_core::postal::enabled());
}

#[test]
fn on_a_person_claims_and_an_agent_sees_only_its_own() {
    let _kit = PostalKit::new();
    let _on = switch_for_test(true);
    let ws = seed_ws("pon");
    let other = seed_ws("poth");
    let (s, v) = call(STATUS, agent(&ws), false, Value::Null, &[]);
    assert_eq!((s, v["state"].as_str(), v["handle"].is_null()), (200, Some("on"), true), "{v}");
    assert_eq!(v["plane"]["connected"], false);
    // An agent asks for its address on a card (no Thread here: not
    // presented, nothing claimed), and can't look at another workspace.
    let addr = format!("{}::initech.postal.bot", ws.handle);
    let (s, v) = call(CLAIM, agent(&ws), true, json!({ "address": addr }), &[]);
    assert_eq!((s, v["error"]["code"].as_str()), (409, Some("card_not_presented")), "{v}");
    let (s, v) = call(CLAIM, agent(&ws), true, json!({ "address": "nope" }), &[]);
    assert_eq!((s, v["error"]["code"].as_str()), (400, Some("bad_postal_address")), "{v}");
    assert!(k2_core::db::read(|c| store::handle_for_workspace(c, &ws.id)).is_none());
    let (s, v) = call(STATUS, agent(&ws), false, Value::Null, &[("workspace", &other.path)]);
    assert_eq!((s, v["error"]["code"].as_str()), (403, Some("postal_own_workspace_only")), "{v}");
    let (s, _) = call(CLAIM, login(Role::Member), true, json!({ "workspace": ws.path, "address": addr }), &[]);
    assert_eq!(s, 403);
    let (s, v) = call(CLAIM, Who::Owner, true, json!({ "workspace": ws.path, "address": "nope" }), &[]);
    assert_eq!((s, v["error"]["code"].as_str()), (400, Some("bad_postal_address")));
    // An Admin claims; the agent sees it.
    let (s, v) = call(CLAIM, login(Role::Admin), true, json!({ "workspace": ws.path, "address": addr.to_uppercase() }), &[]);
    assert_eq!((s, v["handle"]["address"].as_str(), v["handle"]["status"].as_str()), (200, Some(addr.as_str()), Some("local")), "{v}");
    let (s, v) = call(CLAIM, Who::Owner, true, json!({ "workspace": other.path, "address": addr }), &[]);
    assert_eq!((s, v["error"]["code"].as_str()), (409, Some("postal_address_taken")), "{v}");
    let (_, v) = call(STATUS, agent(&ws), false, Value::Null, &[]);
    assert_eq!(v["handle"]["address"], addr.as_str());
    assert_eq!(v["counts"], json!({ "accepted": 0, "pendingIn": 0, "pendingOut": 0, "requestsIn": 0, "requestsOut": 0 }));
    assert_eq!((v["plane"]["connected"].as_bool(), v["plane"]["state"].as_str()), (Some(false), Some("not_available_yet")), "{v}");
    // Its own address again: no card, it has it. Another: refused before a card.
    let (s, v) = call(CLAIM, agent(&ws), true, json!({ "address": addr }), &[]);
    assert_eq!((s, v["already"].as_bool()), (200, Some(true)), "{v}");
    let (s, v) = call(CLAIM, agent(&ws), true, json!({ "address": "x::initech.postal.bot" }), &[]);
    assert_eq!((s, v["error"]["code"].as_str()), (409, Some("postal_has_address")), "{v}");
    let (s, v) = call(CLAIM, agent(&other), true, json!({ "address": addr }), &[]);
    assert_eq!((s, v["error"]["code"].as_str()), (409, Some("postal_address_taken")), "{v}");
}

#[test]
fn incoming_requests_wait_for_the_owner_and_an_agent_only_tightens() {
    let _kit = PostalKit::new();
    let _on = switch_for_test(true);
    let ws = seed_ws("pin");
    let addr = format!("{}::initech.postal.bot", ws.handle);
    call(CLAIM, Who::Owner, true, json!({ "workspace": ws.path, "address": addr }), &[]);
    let peer = k2_core::postal::parse_address("lab::gamma.postal.bot").unwrap();
    // The seam the network half calls (no Thread here, so no card goes up).
    let got = receive_request(&ws.id, &peer, Some("Dana"), Some("SHA256:k1"), Some("pr_9"), Some("hi"), None).expect("recorded");
    let id = got["friend"]["id"].as_str().expect("id").to_string();
    assert_eq!(got["friend"]["status"], "pending_in");
    let (_, v) = call(FRIENDS, agent(&ws), false, Value::Null, &[]);
    assert_eq!(v["friends"][0]["peer"], "lab::gamma.postal.bot", "{v}");
    // The agent never accepts: its accept asks for K2's card again (no
    // Thread here: not presented). A Member and an Admin (not allowed)
    // don't decide either.
    let (s, v) = call(DECIDE, agent(&ws), true, json!({ "id": id, "decision": "accept" }), &[]);
    assert_eq!((s, v["error"]["code"].as_str()), (409, Some("card_not_presented")), "{v}");
    assert_eq!(k2_core::db::read(|c| store::friend(c, &id)).unwrap().status, "pending_in");
    for role in [Role::Member, Role::Admin] {
        let (s, v) = call(DECIDE, login(role), true, json!({ "workspace": ws.path, "id": id, "decision": "accept" }), &[]);
        assert_eq!((s, v["error"]["code"].as_str()), (403, Some("postal_owner_decides")), "{v}");
    }
    let (s, _) = call(DECIDE, Who::Owner, true, json!({ "workspace": ws.path, "id": id, "decision": "maybe" }), &[]);
    assert_eq!(s, 400);
    let (s, v) = call(DECIDE, Who::Owner, true, json!({ "workspace": ws.path, "id": id, "decision": "accept" }), &[]);
    assert_eq!((s, v["friend"]["status"].as_str()), (200, Some("accepted")), "{v}");
    // The agent may tighten its own: remove, block.
    let (s, v) = call(BLOCK, agent(&ws), true, json!({ "peer": "lab::gamma.postal.bot" }), &[]);
    assert_eq!((s, v["friend"]["status"].as_str()), (200, Some("blocked")), "{v}");
    assert_eq!(receive_request(&ws.id, &peer, None, None, None, None, None).unwrap_err(), StoreError::Blocked);
    let (s, v) = call(REMOVE, login(Role::Member), true, json!({ "workspace": ws.path, "peer": "lab::gamma.postal.bot" }), &[]);
    assert_eq!((s, v["error"]["code"].as_str()), (403, Some("postal_people_only")));
    let (s, v) = call(REMOVE, agent(&ws), true, json!({ "peer": "lab::gamma.postal.bot" }), &[]);
    assert_eq!((s, v["friend"]["status"].as_str()), (200, Some("revoked")), "{v}");
    // A person's invite from the tab is recorded at once (their click is the consent).
    let (s, v) = call(INVITE, Who::Owner, true, json!({ "workspace": ws.path, "to": "ops::beta.postal.bot" }), &[]);
    assert_eq!((s, v["friend"]["status"].as_str()), (200, Some("pending_out")), "{v}");
    let (s, _) = call(INVITE, login(Role::Member), true, json!({ "workspace": ws.path, "to": "x1::beta.postal.bot" }), &[]);
    assert_eq!(s, 403);
    // An agent's invite needs a why; with one it asks its person (no Thread here: refused, nothing recorded).
    let (s, v) = call(INVITE, agent(&ws), true, json!({ "to": "x2::beta.postal.bot" }), &[]);
    assert_eq!((s, v["error"]["code"].as_str()), (400, Some("usage")), "{v}");
    let (s, v) = call(INVITE, agent(&ws), true, json!({ "to": "x2::beta.postal.bot", "why": "to review PRs" }), &[]);
    assert_eq!((s, v["error"]["code"].as_str()), (409, Some("card_not_presented")), "{v}");
    let (_, v) = call(FRIENDS, agent(&ws), false, Value::Null, &[]);
    assert!(!v["friends"].as_array().unwrap().iter().any(|f| f["peer"] == "x2::beta.postal.bot"), "{v}");
}

#[test]
fn an_agent_turns_a_request_down_itself_and_a_coded_request_waits() {
    let _kit = PostalKit::new();
    let _on = switch_for_test(true);
    let ws = seed_ws("pcode");
    call(CLAIM, Who::Owner, true, json!({ "workspace": ws.path, "address": format!("{}::initech.postal.bot", ws.handle) }), &[]);
    // Rejecting is tightening: the agent's own, queued for the SDK.
    let p1 = k2_core::postal::parse_address("spam::gamma.postal.bot").unwrap();
    let id1 = receive_request(&ws.id, &p1, None, None, Some("pr_s"), None, None).unwrap()["friend"]["id"].as_str().unwrap().to_string();
    let (s, v) = call(DECIDE, agent(&ws), true, json!({ "id": id1, "decision": "reject" }), &[]);
    assert_eq!((s, v["friend"]["status"].as_str(), v["friend"]["decidedBy"].as_str()), (200, Some("rejected"), Some(format!("agent:{}", ws.handle).as_str())), "{v}");
    assert!(matches!(k2_core::postal::gate::answers_for(&id1).last(), Some(k2_core::postal::gate::Answer::Reject { .. })));
    let (s, v) = call(DECIDE, agent(&ws), true, json!({ "id": id1, "decision": "reject" }), &[]);
    assert_eq!((s, v["error"]["code"].as_str()), (409, Some("postal_not_pending")), "{v}");
    // Another workspace's request id is not found for this agent.
    let other = seed_ws("pcod2");
    let (s, _) = call(DECIDE, agent(&other), true, json!({ "id": id1, "decision": "reject" }), &[]);
    assert_eq!(s, 404);

    // A request with a pairing code: never in the list (agents read it),
    // and it can't be accepted yet (the SDK checks the other box's code);
    // Reject still works.
    let p2 = k2_core::postal::parse_address("lab::gamma.postal.bot").unwrap();
    let got = receive_request(&ws.id, &p2, Some("Dana"), None, Some("pr_c"), None, Some("123 456")).unwrap();
    let id2 = got["friend"]["id"].as_str().unwrap().to_string();
    let (_, v) = call(FRIENDS, Who::Owner, false, Value::Null, &[("workspace", &ws.path)]);
    let row = v["friends"].as_array().unwrap().iter().find(|f| f["id"] == id2.as_str()).cloned().unwrap();
    assert_eq!(row["codeWaiting"], true, "{row}");
    assert!(!v.to_string().contains("123456") && !v.to_string().contains("123 456"), "the code is never in the list: {v}");
    // Accepting it needs the code shown on the OTHER side's screen.
    let (s, v) = call(DECIDE, Who::Owner, true, json!({ "workspace": ws.path, "id": id2, "decision": "accept", "sas": "123456" }), &[]);
    assert_eq!((s, v["error"]["code"].as_str()), (400, Some("postal_code_needed")), "{v}");
    assert!(v["error"]["hint"].as_str().unwrap().contains("other side"), "{v}");
    // A code, but no handshake on this server (never paired over the
    // network here): refused, nothing pretended.
    let (s, v) = call(DECIDE, Who::Owner, true, json!({ "workspace": ws.path, "id": id2, "decision": "accept", "code": "654 321" }), &[]);
    assert!(s == 409 || s == 503, "{s} {v}");
    assert_eq!(k2_core::db::read(|c| store::friend(c, &id2)).unwrap().status, "pending_in", "nothing pretended");
    // This server's code is a person's: an agent can't read it.
    let (s, v) = call(CODE, agent(&ws), false, Value::Null, &[("id", &id2)]);
    assert_eq!((s, v["error"]["code"].as_str()), (403, Some("postal_people_only")), "{v}");
    let (s, v) = call(CODE, Who::Owner, false, Value::Null, &[("workspace", &ws.path), ("id", &id2)]);
    assert_eq!((s, v["code"].as_str()), (200, Some("123 456")), "{v}");
    let (s, v) = call(DECIDE, Who::Owner, true, json!({ "workspace": ws.path, "id": id2, "decision": "reject" }), &[]);
    assert_eq!((s, v["friend"]["status"].as_str()), (200, Some("rejected")), "{v}");
    assert_eq!(k2_core::postal::gate::code(&id2), None, "answered: the code is gone");

    // A person's invite: recorded, never claimed as sent.
    let (s, v) = call(INVITE, Who::Owner, true, json!({ "workspace": ws.path, "to": "ops::beta.postal.bot" }), &[]);
    assert_eq!((s, v["sent"].as_bool(), v["network"].as_str()), (200, Some(false), Some("not_available_yet")), "{v}");
}

#[test]
fn the_sdk_gate_records_and_never_decides() {
    use k2_core::postal::gate::{FriendRequest, HumanGate, RekeyPending};
    use k2_core::postal::sdk::pairing::{Fingerprint, Side};
    let _kit = PostalKit::new();
    let _on = switch_for_test(true);
    let ws = seed_ws("pgate");
    let me = format!("{}::initech.postal.bot", ws.handle);
    call(CLAIM, Who::Owner, true, json!({ "workspace": ws.path, "address": me }), &[]);
    let req = FriendRequest {
        pair_id: "pr_g".into(),
        local_handle: me.clone(),
        peer: "lab::gamma.postal.bot".into(),
        peer_owner_name: Some("Dana".into()),
        side: Side::To,
        show_code: "111222".into(),
        peer_fingerprint: Fingerprint::from_bytes([7; 32]),
    };
    K2Gate.friend_request(&req);
    let f = k2_core::db::read(|c| {
        let h = store::handle_for_workspace(c, &ws.id).unwrap();
        store::friend_by_peer(c, &h.id, "lab::gamma.postal.bot").unwrap()
    });
    assert_eq!((f.status.as_str(), f.pair_id.as_deref(), f.owner_name.as_deref()), ("pending_in", Some("pr_g"), Some("Dana")));
    assert_eq!(f.peer_fingerprint.as_deref(), Some("07".repeat(32).as_str()), "the SDK's fingerprint, as hex");
    assert_eq!(k2_core::postal::gate::code(&f.id).as_deref(), Some("111222"), "this box's code, kept for people");
    // Accepting it needs the code typed from the other side's screen.
    let (s, v) = call(DECIDE, Who::Owner, true, json!({ "workspace": ws.path, "id": f.id, "decision": "accept" }), &[]);
    assert_eq!((s, v["error"]["code"].as_str()), (400, Some("postal_code_needed")), "{v}");
    // A request for an address nobody here holds is dropped, not recorded.
    K2Gate.friend_request(&FriendRequest { local_handle: "nobody::initech.postal.bot".into(), peer: "x9::gamma.postal.bot".into(), ..req.clone() });
    assert!(k2_core::db::read(|c| {
        let h = store::handle_for_workspace(c, &ws.id).unwrap();
        store::friend_by_peer(c, &h.id, "x9::gamma.postal.bot")
    })
    .is_none());
    // A friend a person accepted; then its key changes: it waits again.
    let p2 = k2_core::postal::parse_address("lab2::gamma.postal.bot").unwrap();
    let id2 = receive_request(&ws.id, &p2, None, None, None, None, None).unwrap()["friend"]["id"].as_str().unwrap().to_string();
    let (s, _) = call(DECIDE, Who::Owner, true, json!({ "workspace": ws.path, "id": id2, "decision": "accept" }), &[]);
    assert_eq!(s, 200);
    K2Gate.rekey(&RekeyPending { local_handle: me, peer: "lab2::gamma.postal.bot".into(), old_fingerprint: "a".into(), new_fingerprint: "b".into() });
    assert_eq!(k2_core::db::read(|c| store::friend(c, &id2)).unwrap().status, "rekey_pending");
}

/// A partner brand's address (`handle::label.code.postal.bot`, test code
/// zz9): claimed, invited and shown whole, code included; a handle under
/// another address than this server's is said in the status the CLI prints
/// (its note), never skipped silently; a brand code this build doesn't
/// have is said too.
#[test]
fn a_partner_address_is_claimed_and_shown_whole() {
    let kit = PostalKit::connected("initech");
    kit.stub.partner_session("x7q2", "zz9");
    let _on = switch_for_test(true);
    let ws = seed_ws("pbr");
    let other = seed_ws("pbs");
    let addr = format!("{}::x7q2.zz9.postal.bot", ws.handle);
    let (s, v) = call(CLAIM, Who::Owner, true, json!({ "workspace": ws.path, "address": addr.to_uppercase() }), &[]);
    assert_eq!((s, v["handle"]["address"].as_str()), (200, Some(addr.as_str())), "{v}");
    // The same label with no code is another address: claimed here, but
    // not this server's.
    let bare = format!("{}::x7q2.postal.bot", other.handle);
    let (s, _) = call(CLAIM, Who::Owner, true, json!({ "workspace": other.path, "address": bare }), &[]);
    assert_eq!(s, 200);
    crate::postal_net::pairing::register_handles(&crate::postal_net::net().expect("the kit's plane")).expect("registers");
    let (_, v) = call(STATUS, Who::Owner, false, Value::Null, &[("workspace", &ws.path)]);
    assert_eq!((v["handle"]["address"].as_str(), v["handle"]["status"].as_str()), (Some(addr.as_str()), Some("claimed")), "{v}");
    assert!(v["addressElsewhere"].is_null(), "{v}");
    assert_eq!(v["plane"]["address"], "x7q2.zz9.postal.bot", "{v}");
    let note = v["plane"]["note"].as_str().expect("note");
    if k2_core::postal::brand_code() != Some("zz9") {
        assert!(note.contains("This server's Postal address is x7q2.zz9.postal.bot, but this build's Postal code is"), "{note}");
    }
    let (_, v) = call(STATUS, Who::Owner, false, Value::Null, &[("workspace", &other.path)]);
    assert_eq!(v["handle"]["status"], "local", "{v}");
    let said = format!("{bare} is under x7q2.postal.bot, which isn't this server's Postal address (x7q2.zz9.postal.bot)");
    assert!(v["addressElsewhere"].as_str().expect("said").starts_with(&said), "{v}");
    assert!(v["plane"]["note"].as_str().expect("note").starts_with(&said), "the CLI prints it: {v}");
    // A friend request to a partner address keeps the whole address.
    let peer = "ops::globex.yy8.postal.bot";
    let (s, v) = call(INVITE, Who::Owner, true, json!({ "workspace": ws.path, "to": "OPS::Globex.YY8.postal.bot" }), &[]);
    assert_eq!((s, v["friend"]["peer"].as_str()), (200, Some(peer)), "{v}");
    // A code of the wrong shape is refused, naming both forms.
    let (s, v) = call(INVITE, Who::Owner, true, json!({ "workspace": ws.path, "to": "ops::globex.k5.postal.bot" }), &[]);
    assert_eq!((s, v["error"]["code"].as_str()), (400, Some("bad_postal_address")), "{v}");
    assert!(v["error"]["hint"].as_str().expect("hint").contains("handle::label.code.postal.bot"), "{v}");
}

/// Put `addr` on the Postal network, as the loop does once the plane took
/// its key.
fn registered(ws: &Ws) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let h = store::handle_for_workspace(&conn, &ws.id).expect("an address");
    store::set_handle_status(&conn, &h.id, "claimed", Some("k@fp")).expect("claimed");
}

fn note(v: &Value) -> &str {
    v["server"]["note"].as_str().unwrap_or_else(|| panic!("the status says the server's label: {v}"))
}

/// The status says this server's Postal label before an address is
/// claimed and while Postal is off, and plainly when it doesn't know one;
/// it never asks the network for it.
#[test]
fn the_status_names_this_servers_label_on_or_off() {
    let kit = PostalKit::connected("initech");
    let ws = seed_ws("plab");
    let off = switch_for_test(false);
    // Never connected: no label, who gets one and where, on and off.
    let (s, v) = call(STATUS, agent(&ws), false, Value::Null, &[]);
    let hint = v["error"]["hint"].as_str().expect("hint").to_string();
    assert_eq!((s, v["error"]["code"].as_str(), v["server"]["label"].is_null()), (403, Some("postal_off"), true), "{v}");
    assert!(hint.contains("postal enable puts that card") && hint.contains("This server has no Postal label yet"), "{hint}");
    assert!(hint.contains("connect login") && hint.contains("turns Postal on (Settings → General → Postal)"), "{hint}");
    drop(off);
    let on = switch_for_test(true);
    let (_, v) = call(STATUS, agent(&ws), false, Value::Null, &[]);
    assert!(note(&v).starts_with("no Postal label yet") && !note(&v).contains("turns Postal on"), "{v}");
    assert_eq!(kit.stub.sessions(), 0, "the status asked the network nothing");
    // Connected once: the label, with no address claimed here yet.
    crate::postal_net::net().expect("the stub").host().expect("a session");
    let (_, v) = call(STATUS, agent(&ws), false, Value::Null, &[]);
    assert_eq!((v["server"]["label"].as_str(), v["server"]["address"].as_str()), (Some("initech"), Some("initech.postal.bot")), "{v}");
    assert!(v["handle"].is_null() && v["share"].is_null(), "{v}");
    assert_eq!(note(&v), "initech is this server's Postal label: an address here is <handle>::initech.postal.bot");
    drop(on);
    let _off = switch_for_test(false);
    for (who, want) in [(Who::Owner, 409), (agent(&ws), 403)] {
        let (s, v) = call(STATUS, who, false, Value::Null, &[("workspace", &ws.path)]);
        assert_eq!((s, v["error"]["code"].as_str(), v["server"]["label"].as_str()), (want, Some("postal_off"), Some("initech")), "{v}");
        assert!(v["error"]["hint"].as_str().unwrap().contains("initech is this server's Postal label"), "{v}");
    }
}

/// After a restart the label is the last registered address's, and said
/// to be; an address nobody registered names no label.
#[test]
fn after_a_restart_the_label_is_the_last_registered_address_s() {
    let _kit = PostalKit::connected("initech");
    let _on = switch_for_test(true);
    let ws = seed_ws("prst");
    let addr = format!("{}::initech.postal.bot", ws.handle);
    let (s, v) = call(CLAIM, Who::Owner, true, json!({ "workspace": ws.path, "address": addr }), &[]);
    assert_eq!((s, v["handle"]["status"].as_str()), (200, Some("local")), "{v}");
    let (_, v) = call(STATUS, agent(&ws), false, Value::Null, &[]);
    assert!(v["server"]["label"].is_null(), "a claimed address the network never took proves no label: {v}");
    assert!(v["share"].is_null(), "nothing to send yet: a request to it can't arrive: {v}");
    registered(&ws);
    let (_, v) = call(STATUS, agent(&ws), false, Value::Null, &[]);
    assert_eq!(v["server"]["label"], "initech", "{v}");
    assert!(note(&v).contains("as of its last connection to the Postal network"), "{v}");
    // The one line to send the other agent's person.
    let share = v["share"].as_str().unwrap_or_else(|| panic!("a Share line: {v}"));
    assert!(share.contains(&format!("My Postal address is {addr}.")) && share.contains(&format!("postal invite {addr} --why")), "{share}");
    assert!(!share.contains('\n'), "one line: {share}");
}

/// Another workspace's Postal, for an agent: only when the two are
/// connected, and only its address, on or off, and a number.
#[test]
fn an_agent_sees_a_connected_workspaces_address_and_number_of_friends_only() {
    let _kit = PostalKit::new();
    let _on = switch_for_test(true);
    let (me, desk, stranger) = (seed_ws("pmgr"), seed_ws("pdesk"), seed_ws("pstr"));
    for ws in [&desk, &stranger] {
        let addr = format!("{}::initech.postal.bot", ws.handle);
        let (s, v) = call(CLAIM, Who::Owner, true, json!({ "workspace": ws.path, "address": addr }), &[]);
        assert_eq!(s, 200, "{v}");
    }
    let friend = k2_core::postal::parse_address("lab::gamma.postal.bot").expect("address");
    let asking = k2_core::postal::parse_address("ops::delta.postal.bot").expect("address");
    let got = receive_request(&desk.id, &friend, Some("Dana"), Some("SHA256:k1"), Some("pr_1"), Some("the plan"), None).expect("recorded");
    let id = got["friend"]["id"].as_str().expect("id").to_string();
    receive_request(&desk.id, &asking, Some("Robin"), Some("SHA256:k2"), Some("pr_2"), None, Some("123456")).expect("recorded");
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::decide(&conn, &id, true, "owner").expect("friends");
        conn.execute(
            "INSERT INTO workspace_relations (id, source_project_id, target_project_id, relation_type) VALUES (?1, ?2, ?3, 'peer')",
            rusqlite::params![uuid::Uuid::new_v4().to_string(), desk.id, me.id],
        )
        .expect("connect");
    }
    let (s, v) = call(STATUS, agent(&me), false, Value::Null, &[("workspace", &desk.path)]);
    let want = json!({
        "ok": true, "state": "on", "view": "connected",
        "workspace": { "id": desk.id, "handle": desk.handle },
        "handle": { "address": format!("{}::initech.postal.bot", desk.handle), "status": "local" },
        "friends": 1,
    });
    assert_eq!((s, &v), (200, &want), "exactly this, and never a name, a request or a code");
    // Not connected, and no such workspace: the same refusal.
    let (s, v) = call(STATUS, agent(&me), false, Value::Null, &[("workspace", &stranger.path)]);
    assert_eq!((s, v["error"]["code"].as_str()), (403, Some("postal_own_workspace_only")), "{v}");
    let (s2, v2) = call(STATUS, agent(&me), false, Value::Null, &[("workspace", "no-such-desk")]);
    assert_eq!((s2, &v2), (s, &v), "whether a workspace exists isn't said");
    // Connected or not, the rest stays the workspace's own.
    for (path, post) in [(FRIENDS, false), (CLAIM, true), (INVITE, true), (DECIDE, true), (REMOVE, true), (BLOCK, true), (SEND, true), (ROUTE, true), (CODE, false)] {
        let (s, v) = call(path, agent(&me), post, json!({ "workspace": desk.path }), &[("workspace", &desk.path)]);
        assert_eq!((s, v["error"]["code"].as_str()), (403, Some("postal_own_workspace_only")), "{path}: {v}");
    }
    // Its own workspace by name is the full status, as before.
    let (s, v) = call(STATUS, agent(&desk), false, Value::Null, &[("workspace", &desk.path)]);
    assert_eq!((s, v["view"].is_null(), v["counts"]["pendingIn"].as_i64()), (200, true, Some(1)), "{v}");
}

/// Our invite to `peer` went out as pairing `pair`.
fn sent_as(ws: &Ws, peer: &str, pair: &str) -> String {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let h = store::handle_for_workspace(&conn, &ws.id).expect("an address");
    let f = store::friend_by_peer(&conn, &h.id, peer).expect("our invite");
    store::set_pair_id(&conn, &f.id, pair).expect("sent");
    f.id
}

/// An invite of ours, answered by the other server, is listed and counted
/// as ours: it waits for a person here to type their code, but nobody asked us.
#[test]
fn an_answered_invite_of_ours_is_still_listed_as_ours() {
    use k2_core::postal::gate::{FriendRequest, HumanGate};
    use k2_core::postal::sdk::pairing::{Fingerprint, Side};
    let _kit = PostalKit::new();
    let _on = switch_for_test(true);
    let ws = seed_ws("pdir");
    let me = format!("{}::initech.postal.bot", ws.handle);
    call(CLAIM, Who::Owner, true, json!({ "workspace": ws.path, "address": me }), &[]);
    let (s, v) = call(INVITE, Who::Owner, true, json!({ "workspace": ws.path, "to": "lab::gamma.postal.bot", "why": "to review PRs" }), &[]);
    assert_eq!((s, v["friend"]["status"].as_str()), (200, Some("pending_out")), "{v}");
    let ask = |peer: &str, side: Side, pair: &str| {
        K2Gate.friend_request(&FriendRequest {
            pair_id: pair.into(),
            local_handle: me.clone(),
            peer: peer.into(),
            peer_owner_name: None,
            side,
            show_code: "111222".into(),
            peer_fingerprint: Fingerprint::from_bytes([7; 32]),
        })
    };
    sent_as(&ws, "lab::gamma.postal.bot", "pr_out");
    ask("lab::gamma.postal.bot", Side::From, "pr_out");
    ask("ops::delta.postal.bot", Side::To, "pr_in");
    let (_, v) = call(FRIENDS, agent(&ws), false, Value::Null, &[]);
    let row = |peer: &str| v["friends"].as_array().expect("rows").iter().find(|f| f["peer"] == peer).cloned().expect("row");
    let (ours, theirs) = (row("lab::gamma.postal.bot"), row("ops::delta.postal.bot"));
    assert_eq!((ours["status"].as_str(), ours["direction"].as_str(), ours["codeWaiting"].as_bool()), (Some("pending_in"), Some("out"), Some(true)), "{ours}");
    assert_eq!((theirs["status"].as_str(), theirs["direction"].as_str()), (Some("pending_in"), Some("in")), "{theirs}");
    let (_, v) = call(STATUS, agent(&ws), false, Value::Null, &[]);
    assert_eq!((v["counts"]["requestsIn"].as_i64(), v["counts"]["requestsOut"].as_i64()), (Some(1), Some(1)), "{v}");
}

/// A request of THEIRS never passes for our invite: it takes nothing of
/// ours (who asked, our note), and once our person typed their code it
/// doesn't touch the row at all.
#[test]
fn a_request_of_theirs_never_passes_for_our_invite() {
    use k2_core::postal::gate::{FriendRequest, HumanGate};
    use k2_core::postal::sdk::pairing::{Fingerprint, Side};
    let _kit = PostalKit::new();
    let _on = switch_for_test(true);
    let ws = seed_ws("phij");
    let me = format!("{}::initech.postal.bot", ws.handle);
    call(CLAIM, Who::Owner, true, json!({ "workspace": ws.path, "address": me }), &[]);
    let raised = |peer: &str, side: Side, pair: &str| {
        K2Gate.friend_request(&FriendRequest {
            pair_id: pair.into(),
            local_handle: me.clone(),
            peer: peer.into(),
            peer_owner_name: None,
            side,
            show_code: "111222".into(),
            peer_fingerprint: Fingerprint::from_bytes([7; 32]),
        });
        let (_, v) = call(FRIENDS, Who::Owner, false, Value::Null, &[("workspace", &ws.path)]);
        v["friends"].as_array().expect("rows").iter().find(|f| f["peer"] == peer).cloned().expect("row")
    };
    let invite = |peer: &str| {
        let (s, v) = call(INVITE, Who::Owner, true, json!({ "workspace": ws.path, "to": peer, "why": "our reason" }), &[]);
        assert_eq!(s, 200, "{v}");
    };
    // Before anyone answered ours, unsent or sent: theirs is theirs.
    for (peer, sent) in [("a1::gamma.postal.bot", false), ("a2::gamma.postal.bot", true)] {
        invite(peer);
        if sent {
            sent_as(&ws, peer, "pr_a2");
        }
        let theirs = format!("pr_{}", peer[..2].to_uppercase());
        let f = raised(peer, Side::To, &theirs);
        assert_eq!((f["direction"].as_str(), f["pairId"].as_str(), f["status"].as_str()), (Some("in"), Some(theirs.as_str()), Some("pending_in")), "{f}");
        assert!(f["askedBy"].is_null() && f["note"].is_null(), "nothing of ours is left on it: {f}");
    }
    // Our person typed the code on ours: it stays ours, exactly as it was.
    let peer = "lab::gamma.postal.bot";
    invite(peer);
    let id = sent_as(&ws, peer, "pr_1");
    assert_eq!(raised(peer, Side::From, "pr_1")["direction"], "out");
    {
        let db = k2_core::db::shared();
        store::confirmed_waiting_peer(&db.lock(), &id, "owner").expect("our person typed their code");
    }
    k2_core::postal::gate::clear_code(&id);
    let row = || k2_core::db::read(|c| store::friend(c, &id)).expect("row");
    let before = row();
    raised(peer, Side::To, "pr_2");
    assert_eq!(row(), before, "a new request of theirs changes nothing");
    assert_eq!(k2_core::postal::gate::code(&id), None, "nor puts another code up");
    // A request a person took back doesn't come back when they answer it.
    let peer = "late::gamma.postal.bot";
    invite(peer);
    sent_as(&ws, peer, "pr_late");
    call(REMOVE, Who::Owner, true, json!({ "workspace": ws.path, "peer": peer }), &[]);
    assert_eq!(raised(peer, Side::From, "pr_late")["status"], "revoked");
}

/// Asking again while our own answered invite waits for a code is the same
/// request, not "they asked first".
#[test]
fn inviting_again_while_our_answered_invite_waits_is_the_same_request() {
    use k2_core::postal::gate::{FriendRequest, HumanGate};
    use k2_core::postal::sdk::pairing::{Fingerprint, Side};
    let _kit = PostalKit::new();
    let _on = switch_for_test(true);
    let ws = seed_ws("pagn");
    let me = format!("{}::initech.postal.bot", ws.handle);
    call(CLAIM, Who::Owner, true, json!({ "workspace": ws.path, "address": me }), &[]);
    let ask = json!({ "workspace": ws.path, "to": "lab::gamma.postal.bot", "why": "to review PRs" });
    call(INVITE, Who::Owner, true, ask.clone(), &[]);
    let id = sent_as(&ws, "lab::gamma.postal.bot", "pr_1");
    K2Gate.friend_request(&FriendRequest {
        pair_id: "pr_1".into(),
        local_handle: me,
        peer: "lab::gamma.postal.bot".into(),
        peer_owner_name: None,
        side: Side::From,
        show_code: "111222".into(),
        peer_fingerprint: Fingerprint::from_bytes([7; 32]),
    });
    for who in [agent(&ws), Who::Owner] {
        let (s, v) = call(INVITE, who, true, ask.clone(), &[]);
        assert_eq!((s, v["friend"]["id"].as_str(), v["friend"]["status"].as_str()), (200, Some(id.as_str()), Some("pending_in")), "{v}");
    }
}

/// An agent that names no workspace gets its own, whatever folder it
/// stands in (the request's `project` is a folder, not a choice).
#[test]
fn an_agent_that_names_no_workspace_gets_its_own() {
    let _kit = PostalKit::new();
    let _on = switch_for_test(true);
    let (me, desk) = (seed_ws("pown"), seed_ws("pcwd"));
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO workspace_relations (id, source_project_id, target_project_id, relation_type) VALUES (?1, ?2, ?3, 'peer')",
            rusqlite::params![uuid::Uuid::new_v4().to_string(), me.id, desk.id],
        )
        .expect("connect");
    }
    for q in [vec![("project", desk.path.as_str())], vec![("workspace", ""), ("project", desk.path.as_str())]] {
        let (s, v) = call(STATUS, agent(&me), false, Value::Null, &q);
        assert_eq!((s, v["workspace"]["id"].as_str(), v["view"].is_null()), (200, Some(me.id.as_str()), true), "{v}");
    }
}

/// A person's invite from a card keeps the note as the route does: no
/// control characters, 300 characters at most.
#[test]
fn an_invite_from_a_card_keeps_its_note_clean_and_short() {
    let _kit = PostalKit::new();
    let _on = switch_for_test(true);
    let ws = seed_ws("pnote");
    let me = format!("{}::initech.postal.bot", ws.handle);
    call(CLAIM, Who::Owner, true, json!({ "workspace": ws.path, "address": me }), &[]);
    let note = format!("hi\u{1b}[31m{}", "x".repeat(400));
    let r = invite_as(&Who::Owner, &ws.id, "lab::gamma.postal.bot", Some(&note));
    assert!(r.status.starts_with("200"), "{} {}", r.status, r.body);
    let kept = k2_core::db::read(|c| {
        let h = store::handle_for_workspace(c, &ws.id).expect("an address");
        store::friend_by_peer(c, &h.id, "lab::gamma.postal.bot").expect("the request")
    })
    .note
    .expect("the note");
    assert!(!kept.chars().any(char::is_control), "{kept:?}");
    assert_eq!((kept.chars().count(), kept.starts_with("hi[31m")), (300, true), "{kept:?}");
}

/// An address under another server's label never works: refused, with the
/// right one to copy; the agent gets no card for it.
#[test]
fn a_claim_under_another_label_is_refused_with_the_right_address() {
    let _kit = PostalKit::connected("initech");
    let _on = switch_for_test(true);
    let ws = seed_ws("pwrg");
    crate::postal_net::net().expect("the stub").host().expect("a session");
    let wrong = format!("{}::in-itech.postal.bot", ws.handle);
    let right = format!("postal claim {}::initech.postal.bot", ws.handle);
    for who in [agent(&ws), Who::Owner] {
        let (s, v) = call(CLAIM, who, true, json!({ "workspace": ws.path, "address": wrong }), &[]);
        assert_eq!((s, v["error"]["code"].as_str()), (400, Some("bad_postal_address")), "{v}");
        let hint = v["error"]["hint"].as_str().expect("hint");
        assert!(hint.contains("its Postal label is initech") && hint.ends_with(&right), "{hint}");
    }
    let r = claim_as(&Who::Owner, &ws.id, &wrong);
    assert!(r.status.starts_with("400"), "nor from a card: {} {}", r.status, r.body);
    assert!(k2_core::db::read(|c| store::handle_for_workspace(c, &ws.id)).is_none(), "nothing was kept");
}

/// One claimed before this server knew its label: the status says it never
/// worked, and the right one replaces it, with the requests and the route it
/// had. An address that works is never replaced.
#[test]
fn the_right_address_replaces_one_that_never_worked() {
    let _kit = PostalKit::connected("initech");
    let _on = switch_for_test(true);
    let (ws, other) = (seed_ws("pfix"), seed_ws("pfix2"));
    let (wrong, right) = (format!("{}::in-itech.postal.bot", ws.handle), format!("{}::initech.postal.bot", ws.handle));
    let (s, v) = call(CLAIM, Who::Owner, true, json!({ "workspace": ws.path, "address": wrong }), &[]);
    assert_eq!(s, 200, "not connected yet: it can't tell: {v}");
    let (s, v) = call(INVITE, Who::Owner, true, json!({ "workspace": ws.path, "to": "lab::gamma.postal.bot" }), &[]);
    assert_eq!(s, 200, "{v}");
    crate::postal_net::net().expect("the stub").host().expect("a session");
    let (_, v) = call(STATUS, agent(&ws), false, Value::Null, &[]);
    let said = v["addressElsewhere"].as_str().unwrap_or_else(|| panic!("the status says it: {v}"));
    assert!(said.contains("it never worked") && said.contains(&format!("postal claim {right} replaces it")), "{said}");
    assert!(v["plane"]["note"].as_str().expect("note").starts_with(said), "the CLI prints it: {v}");
    assert!(v["share"].is_null(), "{v}");
    // The agent asks with the same card as a first claim (no Thread here:
    // not presented, nothing changed).
    let (s, v) = call(CLAIM, agent(&ws), true, json!({ "address": right }), &[]);
    assert_eq!((s, v["error"]["code"].as_str()), (409, Some("card_not_presented")), "{v}");
    let r = claim_as(&Who::Owner, &ws.id, &right);
    assert!(r.status.starts_with("200"), "{} {}", r.status, r.body);
    crate::postal_net::pairing::register_handles(&crate::postal_net::net().expect("the stub")).expect("registers");
    let (_, v) = call(STATUS, agent(&ws), false, Value::Null, &[]);
    assert_eq!((v["handle"]["address"].as_str(), v["handle"]["status"].as_str()), (Some(right.as_str()), Some("claimed")), "{v}");
    assert!(v["addressElsewhere"].is_null() && v["share"].is_string(), "{v}");
    assert_eq!(v["counts"]["requestsOut"], 1, "the request a person allowed is kept: {v}");
    assert!(k2_core::db::read(|c| store::address_holder(c, &wrong)).is_none(), "the wrong address is free");
    // It works now: another one is refused, and nobody else may take it.
    let (s, v) = call(CLAIM, Who::Owner, true, json!({ "workspace": ws.path, "address": "else::initech.postal.bot" }), &[]);
    assert_eq!((s, v["error"]["code"].as_str()), (409, Some("postal_has_address")), "{v}");
    let (s, v) = call(CLAIM, agent(&other), true, json!({ "address": right }), &[]);
    assert_eq!((s, v["error"]["code"].as_str()), (409, Some("postal_address_taken")), "{v}");
}
