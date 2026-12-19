//! Two invites that cross: each side asked the other before either request
//! was answered, so two pairings are open in opposite directions between
//! the same two addresses. Only one may finish here (the lower id), or the
//! two servers can hold different ones and their codes don't match. The
//! other is left to run out: never confirmed, rejected or revoked, which
//! another client could take for the end of the friendship. Against the
//! shared stub plane; the peer's half is the SDK itself.

use std::sync::Arc;

use k2_core::postal::sdk::identity::Identity;
use k2_core::postal::sdk::pairing::{Attempts, Commitment, Confirmed, Handshake, Initiator, PairContext, PublicKey, Responder, Response};
use k2_core::postal::{gate, store};
use serde_json::{json, Value};

use super::pairing;
use super::plane::Plane;
use super::test_kit::PostalKit;
use crate::caller_who::Who;
use crate::postal_routes::{self, SwitchGuard};

const PEER: &str = "ops::globex.postal.bot";
/// Ids the SDK takes (a ULID) that sort before every one made now, and after.
const LOW: &str = "0000000000000000000000000A";
const HIGH: &str = "7ZZZZZZZZZZZZZZZZZZZZZZZZZ";

/// The network reads as connected until this drops.
struct Connected;
impl Drop for Connected {
    fn drop(&mut self) {
        gate::set_network_available(false);
    }
}

/// This server, its address on the network and its approval token here.
struct Here {
    _net_on: Connected,
    _on: SwitchGuard,
    kit: PostalKit,
    net: Arc<Plane>,
    ws_path: String,
    me: String,
    handle: String,
}

/// The peer's pairings, as the SDK holds them.
struct Peer {
    key: Identity,
}

fn here(tag: &str) -> Here {
    let kit = PostalKit::connected("initech");
    let on = postal_routes::switch_for_test(true);
    gate::set_network_available(true);
    let id = uuid::Uuid::new_v4().to_string();
    let name = format!("{tag}{}", &id.replace('-', "")[..8]);
    let ws_path = format!("/tmp/k2-postal-{name}");
    let me = format!("{name}::initech.postal.bot");
    let handle = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)", rusqlite::params![id, name, ws_path]).expect("workspace");
        store::claim(&conn, &id, &k2_core::postal::parse_address(&me).expect("address"), "owner").expect("claim").id
    };
    k2_core::postal::keys::set_decide_token("initech", "k2c_pd_0123456789abcdef0123456789abcdef").expect("the approval token");
    kit.stub.script("/pairs", vec![(200, json!({ "pairs": [] }))]);
    let net = super::net().expect("the kit's plane");
    pairing::register_handles(&net).expect("on the network");
    Here { _net_on: Connected, _on: on, kit, net, ws_path, me, handle }
}

impl Here {
    /// A person allowed our invite: its pairing id, or `None` when it
    /// isn't sent.
    fn invite(&self) -> Option<String> {
        let f = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            let h = store::handle(&conn, &self.handle).expect("handle");
            store::record_outgoing(&conn, &h, &k2_core::postal::parse_address(PEER).expect("peer"), Some("to review PRs"), "owner").expect("allowed").id
        };
        pairing::send_unsent(&self.net).expect("the loop goes on");
        k2_core::db::read(|c| store::friend(c, &f)).expect("row").pair_id
    }
    /// The network lists these pairings; one sync, and what it called.
    fn sync(&self, pairs: &[&Value]) -> Vec<String> {
        self.kit.stub.script("/pairs", vec![(200, json!({ "pairs": pairs }))]);
        let before = self.kit.stub.paths().len();
        pairing::sync(&self.net).expect("sync");
        self.kit.stub.paths()[before..].iter().filter(|p| *p != "/pairs").cloned().collect()
    }
    fn answers(&self, id: &str) {
        for step in ["respond", "reveal", "revoke", "confirm"] {
            self.kit.stub.script(&format!("/pairs/{id}/{step}"), vec![(200, json!({ "ok": true }))]);
        }
    }
    fn row(&self) -> store::Friend {
        k2_core::db::read(|c| store::friend_by_peer(c, &self.handle, PEER)).expect("one row for the peer")
    }
    fn body(&self, path: &str) -> Value {
        self.kit.stub.bodies_of(path).last().cloned().unwrap_or_else(|| panic!("no call to {path}"))
    }
    fn called(&self, id: &str) -> Vec<String> {
        self.kit.stub.paths().into_iter().filter(|p| p.starts_with(&format!("/pairs/{id}/"))).collect()
    }
    fn route(&self, path: &str, body: Value) -> Value {
        let r = postal_routes::handle(path, Who::Owner, true, body.to_string().as_bytes(), &std::collections::HashMap::new());
        assert!(r.status.starts_with("200"), "{path}: {} {}", r.status, r.body);
        serde_json::from_str(&r.body).expect("json")
    }
}

fn now() -> i64 {
    pairing::now()
}

impl Peer {
    fn new() -> Self {
        Peer { key: Identity::from_seed([0x61; 32]) }
    }
    /// The peer asks us: its state and the pair as the network lists it.
    fn asks(&self, me: &str, id: &str) -> (Initiator, Value) {
        let ctx = PairContext { pair_id: id.into(), initiator: PEER.into(), responder: me.into() };
        let (init, c) = Initiator::start(ctx, self.key.public_key(), &mut Attempts::default(), now()).expect("start");
        (init, self.item(me, id, "to", "requested", json!({ "commitment": c.to_hex() })))
    }
    /// The peer answered the invite whose `POST /pairs` body is `asked`.
    fn answers(&self, me: &str, asked: &Value) -> Value {
        let id = asked["id"].as_str().expect("id");
        let ctx = PairContext { pair_id: id.into(), initiator: me.into(), responder: PEER.into() };
        let mine = PublicKey::from_pem(asked["public_key_pem"].as_str().expect("key")).expect("a key");
        let c = Commitment::from_hex(asked["commitment"].as_str().expect("commitment")).expect("hex");
        let (_, resp) = Responder::respond(ctx, mine, c, self.key.public_key(), &mut Attempts::default(), now()).expect("respond");
        self.item(me, id, "from", "responded", json!({ "commitment": c.to_hex(), "nb": resp.nb_hex() }))
    }
    fn item(&self, me: &str, id: &str, side: &str, step: &str, more: Value) -> Value {
        let mut v = json!({
            "id": id, "side": side, "handle": me, "peer": PEER, "peer_typ": null, "peer_key_pem": self.key.public_key().pem(),
            "direction": if side == "from" { "out" } else { "in" }, "status": "pending_in", "step": step, "sas_version": 2,
            "commitment": null, "nb": null, "na": null, "confirmed_by": [], "confirmations": [], "failed_reason": null,
            "rekey_of": null, "rekey_pending": false, "created_at": "t", "decided_at": null, "expires_at": "t",
        });
        for (k, x) in more.as_object().expect("an object") {
            v[k] = x.clone();
        }
        v
    }
}

fn with(v: &Value, key: &str, x: Value) -> Value {
    let mut v = v.clone();
    v[key] = x;
    v
}

/// Both requests open: one step here, never both. The lower id goes on.
#[test]
fn of_two_crossed_requests_only_the_lower_one_goes_on() {
    for (theirs_id, ours_wins) in [(LOW, false), (HIGH, true)] {
        let h = here("xone");
        let p = Peer::new();
        let ours_id = h.invite().expect("our invite went out");
        h.answers(&ours_id);
        h.answers(theirs_id);
        let ours = p.answers(&h.me, &h.body("/pairs"));
        let (_, theirs) = p.asks(&h.me, theirs_id);
        let want = if ours_wins { format!("/pairs/{ours_id}/reveal") } else { format!("/pairs/{theirs_id}/respond") };
        assert_eq!(h.sync(&[&ours, &theirs]), [want], "theirs is {theirs_id}");
        // The next pass takes no step on the other one either.
        let (o, t) = if ours_wins { (with(&ours, "step", json!("revealed")), theirs) } else { (ours, with(&theirs, "step", json!("responded"))) };
        assert_eq!(h.sync(&[&t, &o]), Vec::<String>::new(), "theirs is {theirs_id}: the other is left alone");
    }
}

/// What was done already stands, whatever the ids say: a step can't be
/// taken back, so the other server may hold that one.
#[test]
fn a_step_already_taken_stands_whatever_the_ids() {
    // Ours was revealed before theirs showed up with a lower id.
    let h = here("xrev");
    let p = Peer::new();
    let ours_id = h.invite().expect("sent");
    h.answers(&ours_id);
    h.answers(LOW);
    let ours = p.answers(&h.me, &h.body("/pairs"));
    assert_eq!(h.sync(&[&ours]), [format!("/pairs/{ours_id}/reveal")]);
    let (_, theirs) = p.asks(&h.me, LOW);
    assert_eq!(h.sync(&[&theirs, &with(&ours, "step", json!("revealed"))]), Vec::<String>::new(), "ours was revealed: theirs isn't answered");
    drop(h);
    // Theirs was answered: an invite allowed afterwards isn't a second one.
    let h = here("xans");
    h.answers(HIGH);
    let (_, theirs) = p.asks(&h.me, HIGH);
    assert_eq!(h.sync(&[&theirs]), [format!("/pairs/{HIGH}/respond")]);
    assert_eq!(h.invite(), None, "theirs covers it: no second pairing");
    assert!(h.kit.stub.bodies_of("/pairs").is_empty(), "nothing was posted");
    // Theirs ran out unanswered by its person: ours goes out after all.
    assert_eq!(h.sync(&[&with(&theirs, "status", json!("expired"))]), Vec::<String>::new());
    pairing::send_unsent(&h.net).expect("the loop goes on");
    assert_eq!(h.kit.stub.bodies_of("/pairs").len(), 1, "our invite goes out");
}

/// Theirs that can't be answered here doesn't hold ours back.
#[test]
fn a_request_this_server_wont_answer_doesnt_stop_ours() {
    let h = here("xcap");
    let p = Peer::new();
    let ours_id = h.invite().expect("sent");
    h.answers(&ours_id);
    h.answers(LOW);
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let me = store::handle(&conn, &h.handle).expect("handle");
        for i in 0..store::PENDING_IN_CAP {
            let from = k2_core::postal::parse_address(&format!("p{i}::evil.postal.bot")).expect("address");
            store::record_incoming(&conn, &me, &from, None, None, None, None).expect("under the cap");
        }
    }
    let ours = p.answers(&h.me, &h.body("/pairs"));
    let (_, theirs) = p.asks(&h.me, LOW);
    assert_eq!(h.sync(&[&ours, &theirs]), [format!("/pairs/{ours_id}/reveal")], "the queue is full: theirs waits, ours goes on");
}

/// Nor does one it can't answer: an id the SDK doesn't take (which would
/// otherwise be the lowest), or no try left with that peer this hour.
#[test]
fn a_request_this_server_cant_answer_doesnt_stop_ours() {
    for (bad, spent) in [("0000000000000000", 0), (LOW, 4)] {
        let h = here("xbad");
        let p = Peer::new();
        let ours_id = h.invite().expect("sent");
        h.answers(&ours_id);
        h.answers(bad);
        // Four answered requests that ran out, and our invite: five tries.
        for i in 0..spent {
            let id = format!("7ZZZZZZZZZZZZZZZZZZZZZZZZ{i}");
            h.answers(&id);
            let (_, theirs) = p.asks(&h.me, &id);
            assert_eq!(h.sync(&[&theirs]), [format!("/pairs/{id}/respond")]);
            h.sync(&[&with(&theirs, "status", json!("expired"))]);
        }
        let ours = p.answers(&h.me, &h.body("/pairs"));
        let (_, theirs) = p.asks(&h.me, bad);
        assert_eq!(h.sync(&[&ours, &theirs]), [format!("/pairs/{ours_id}/reveal")], "{bad}, {spent} tries spent");
    }
}

/// Theirs wins; both sides hold its code. The row, our code and the peer's
/// handshake.
fn theirs_wins(h: &Here, p: &Peer) -> (String, Value, Value, Handshake) {
    let ours_id = h.invite().expect("sent");
    h.answers(&ours_id);
    h.answers(LOW);
    let ours = p.answers(&h.me, &h.body("/pairs"));
    let (init, theirs) = p.asks(&h.me, LOW);
    assert_eq!(h.sync(&[&ours, &theirs]), [format!("/pairs/{LOW}/respond")]);
    let sent = h.body(&format!("/pairs/{LOW}/respond"));
    let resp = Response::from_parts(sent["public_key_pem"].as_str().expect("key"), sent["nb"].as_str().expect("nb")).expect("our answer");
    let (reveal, hs) = init.finish(resp, now()).expect("the peer's handshake");
    let theirs = with(&with(&theirs, "step", json!("revealed")), "na", json!(reveal.to_hex()));
    assert_eq!(h.sync(&[&ours, &theirs]), Vec::<String>::new());
    let f = h.row();
    assert_eq!((f.status.as_str(), f.pair_id.as_deref()), ("pending_in", Some(LOW)), "the row holds the pairing both servers finish");
    assert_eq!(gate::code(&f.id).as_deref(), Some(hs.code().as_str()), "one code, the same on both screens");
    (ours_id, ours, theirs, hs)
}

/// One exchange of codes makes one friendship, and the losing request is
/// only ever left to run out: never confirmed, rejected or revoked, not
/// after its end and not when the friendship itself ends later.
#[test]
fn the_losing_request_is_never_confirmed_rejected_or_revoked() {
    let h = here("xend");
    let p = Peer::new();
    let (ours_id, ours, theirs, hs) = theirs_wins(&h, &p);
    let code = hs.code().as_str().to_string();
    let Confirmed::Accept { confirmation, .. } = hs.confirm(&code, &p.key).expect("the peer's person types our code") else { panic!("the codes match") };
    let signed = json!([{ "side": "from", "decision": "accept", "transcript_sha256": confirmation.transcript_hex(), "sig": confirmation.sig_base64(), "at": "t" }]);
    let accepted = with(&with(&theirs, "confirmations", signed), "status", json!("accepted"));
    h.kit.stub.script(&format!("/pairs/{LOW}/confirm"), vec![(200, accepted.clone())]);
    h.kit.stub.script(&format!("/pairs/{LOW}"), vec![(200, accepted.clone())]);
    assert_eq!(pairing::confirm(&h.net, &h.row(), &code, "owner"), Ok(pairing::Outcome::Accepted { friends: true }));
    assert_eq!(h.row().status, "accepted");
    // The loser is still open on the network, then runs out.
    assert_eq!(h.sync(&[&ours, &accepted]), Vec::<String>::new(), "left alone while it is open");
    assert_eq!(h.sync(&[&with(&ours, "status", json!("expired")), &accepted]), Vec::<String>::new());
    let f = h.row();
    assert_eq!((f.status.as_str(), f.pair_id.as_deref()), ("accepted", Some(LOW)), "its end is not the friendship's");
    // A person ends the friendship: the pairing that made it is revoked.
    h.route(postal_routes::REMOVE, json!({ "workspace": h.ws_path, "peer": PEER }));
    assert_eq!(h.called(LOW).last(), Some(&format!("/pairs/{LOW}/revoke")));
    assert_eq!(h.called(&ours_id), Vec::<String>::new(), "nothing was ever sent for the losing request");
}

/// The same when a person says no: the reject is the winner's alone.
#[test]
fn a_persons_reject_is_never_sent_for_the_losing_request() {
    let h = here("xrej");
    let p = Peer::new();
    let (ours_id, ours, theirs, _) = theirs_wins(&h, &p);
    let id = h.row().id;
    h.route(postal_routes::DECIDE, json!({ "workspace": h.ws_path, "id": id, "decision": "reject" }));
    assert_eq!(h.called(LOW).last(), Some(&format!("/pairs/{LOW}/confirm")), "the signed reject");
    assert_eq!(h.body(&format!("/pairs/{LOW}/confirm"))["decision"], "reject");
    h.sync(&[&with(&ours, "status", json!("expired")), &with(&theirs, "status", json!("rejected"))]);
    assert_eq!(h.called(&ours_id), Vec::<String>::new(), "nothing was ever sent for the losing request");
    assert_eq!(h.row().status, "rejected");
}

/// A peer that picks its ids on purpose: the lowest there is, another key,
/// several at once. It never gets a second pairing finished against ours,
/// never passes for our invite, and nothing a person here did is undone.
#[test]
fn ids_picked_on_purpose_win_the_peer_nothing() {
    const LOWEST: &str = "00000000000000000000000000";
    const LOWER: &str = "00000000000000000000000001";
    let p = Peer::new();
    let other_key = Peer { key: Identity::from_seed([0x62; 32]) };

    // Ours is answered, revealed and typed here: any new request is left.
    let h = here("xpick");
    let ours_id = h.invite().expect("sent");
    for id in [&ours_id, LOWEST, LOWER] {
        h.answers(id);
    }
    let ours = p.answers(&h.me, &h.body("/pairs"));
    assert_eq!(h.sync(&[&ours]), [format!("/pairs/{ours_id}/reveal")]);
    let ours = with(&ours, "step", json!("revealed"));
    let (a, b) = (p.asks(&h.me, LOWEST).1, other_key.asks(&h.me, LOWER).1);
    assert_eq!(h.sync(&[&a, &b, &ours]), Vec::<String>::new(), "before our person typed the code");
    let code = gate::code(&h.row().id).expect("our code");
    h.kit.stub.script(&format!("/pairs/{ours_id}/confirm"), vec![(200, ours.clone())]);
    h.kit.stub.script(&format!("/pairs/{ours_id}"), vec![(200, ours.clone())]);
    assert_eq!(pairing::confirm(&h.net, &h.row(), &code, "owner"), Ok(pairing::Outcome::Accepted { friends: false }));
    let before = h.row();
    assert_eq!((before.status.as_str(), before.direction(), before.decided_by.as_deref()), ("pending_out", Some("out"), Some("owner")));
    // Even with ours gone from the list the row holds it.
    assert_eq!(h.sync(&[&a, &b]), Vec::<String>::new(), "after our person typed the code");
    assert_eq!(h.row(), before, "nothing our person did is undone");
    drop(h);

    // Low ids before ours was revealed: theirs goes on, as theirs, and ours
    // is never revealed, however many there are.
    let h = here("xmany");
    let ours_id = h.invite().expect("sent");
    for id in [&ours_id, LOWEST, LOWER] {
        h.answers(id);
    }
    let ours = p.answers(&h.me, &h.body("/pairs"));
    let (init, a) = p.asks(&h.me, LOWEST);
    let b = other_key.asks(&h.me, LOWER).1;
    h.sync(&[&ours, &a, &b]);
    let sent = h.body(&format!("/pairs/{LOWEST}/respond"));
    let resp = Response::from_parts(sent["public_key_pem"].as_str().expect("key"), sent["nb"].as_str().expect("nb")).expect("our answer");
    let (reveal, _) = init.finish(resp, now()).expect("the peer's handshake");
    let a = with(&with(&a, "step", json!("revealed")), "na", json!(reveal.to_hex()));
    h.sync(&[&ours, &a, &with(&b, "step", json!("responded"))]);
    let f = h.row();
    assert_eq!((f.status.as_str(), f.direction(), f.pair_id.as_deref()), ("pending_in", Some("in"), Some(LOWEST)), "a request of theirs, said to be theirs");
    assert!(f.asked_by.is_none() && f.note.is_none(), "nothing of our invite is on it: {f:?}");
    assert_eq!(h.called(&ours_id), Vec::<String>::new(), "ours was never revealed");
}

/// An id the SDK takes, between LOW and every id made now.
const LOW2: &str = "0000000000000000000000000B";

/// A request of theirs this server answered but can no longer finish (a
/// restart lost its state) holds back neither our invite nor our reveal.
#[test]
fn an_answer_this_server_lost_holds_nothing_back() {
    let h = here("xdead");
    let p = Peer::new();
    h.answers(LOW);
    let (_, theirs) = p.asks(&h.me, LOW);
    assert_eq!(h.sync(&[&theirs]), [format!("/pairs/{LOW}/respond")]);
    pairing::forget_pairs_for_test();
    let theirs = with(&theirs, "step", json!("responded"));
    h.sync(&[&theirs]);
    let ours_id = h.invite().expect("our invite goes out: theirs can't finish here");
    h.answers(&ours_id);
    let ours = p.answers(&h.me, &h.body("/pairs"));
    assert_eq!(h.sync(&[&theirs, &ours]), [format!("/pairs/{ours_id}/reveal")], "ours goes on");
}

/// The other server gave ours up (it answered ours: it restarted and lost
/// its own request, which this server answered and which is never revealed).
/// After a while ours goes on, rather than both waiting the 10 minutes out.
#[test]
fn when_the_other_side_gives_its_request_up_ours_goes_on() {
    let h = here("xgive");
    let p = Peer::new();
    let ours_id = h.invite().expect("sent");
    h.answers(&ours_id);
    h.answers(LOW);
    let mine = h.body("/pairs");
    let ours = p.item(&h.me, &ours_id, "from", "requested", json!({ "commitment": mine["commitment"] }));
    let (init, theirs) = p.asks(&h.me, LOW);
    assert_eq!(h.sync(&[&ours, &theirs]), [format!("/pairs/{LOW}/respond")], "theirs is lower: answered");
    let theirs = with(&theirs, "step", json!("responded"));
    let ours = p.answers(&h.me, &mine);
    assert_eq!(h.sync(&[&ours, &theirs]), Vec::<String>::new(), "just answered: theirs may still be revealed");
    pairing::backdate_answer_for_test(&h.me, PEER, LOW, 120);
    assert_eq!(h.sync(&[&ours, &theirs]), [format!("/pairs/{ours_id}/reveal")], "theirs was given up: ours goes on");
    assert_eq!((h.row().status.as_str(), h.row().pair_id.as_deref(), h.row().direction()), ("pending_in", Some(ours_id.as_str()), Some("out")));
    // Revealed after all (an older server, late): never a second handshake.
    let sent = h.body(&format!("/pairs/{LOW}/respond"));
    let resp = Response::from_parts(sent["public_key_pem"].as_str().expect("key"), sent["nb"].as_str().expect("nb")).expect("our answer");
    let (reveal, _) = init.finish(resp, now()).expect("the peer's handshake");
    let late = with(&with(&theirs, "step", json!("revealed")), "na", json!(reveal.to_hex()));
    h.sync(&[&with(&ours, "step", json!("revealed")), &late]);
    assert!(!pairing::handshake_waiting(LOW), "only ours waits for a code");
    assert!(pairing::handshake_waiting(&ours_id));
    assert_eq!(h.row().pair_id.as_deref(), Some(ours_id.as_str()), "the row keeps ours");
}

/// Several requests of theirs at once: one is answered, so they never use
/// up the tries with that peer in one pass.
#[test]
fn of_several_requests_of_theirs_one_is_answered() {
    let h = here("xmany2");
    let p = Peer::new();
    for id in [LOW, LOW2, HIGH] {
        h.answers(id);
    }
    let (a, b, c) = (p.asks(&h.me, HIGH).1, p.asks(&h.me, LOW2).1, p.asks(&h.me, LOW).1);
    assert_eq!(h.sync(&[&a, &b, &c]), [format!("/pairs/{LOW}/respond")], "the lowest, alone");
    assert_eq!(h.sync(&[&a, &b, &with(&c, "step", json!("responded"))]), Vec::<String>::new(), "the others wait");
}

/// A request answered here whose peer a person blocked meanwhile: when it
/// is revealed no handshake is kept for it (no card, no code).
#[test]
fn a_request_that_raises_no_card_keeps_no_handshake() {
    let h = here("xblk");
    let p = Peer::new();
    h.answers(LOW);
    let (init, theirs) = p.asks(&h.me, LOW);
    assert_eq!(h.sync(&[&theirs]), [format!("/pairs/{LOW}/respond")]);
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let me = store::handle(&conn, &h.handle).expect("handle");
        store::block(&conn, &me, &k2_core::postal::parse_address(PEER).expect("peer"), "owner").expect("blocked");
    }
    let sent = h.body(&format!("/pairs/{LOW}/respond"));
    let resp = Response::from_parts(sent["public_key_pem"].as_str().expect("key"), sent["nb"].as_str().expect("nb")).expect("our answer");
    let (reveal, _) = init.finish(resp, now()).expect("the peer's handshake");
    h.sync(&[&with(&with(&theirs, "step", json!("revealed")), "na", json!(reveal.to_hex()))]);
    assert_eq!(h.row().status, "blocked");
    assert!(!pairing::handshake_waiting(LOW), "no handshake for a request that raised no card");
}
