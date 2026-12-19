//! Pairing over the plane (prd-postal-in-k2-v1 S3, network half): postal-sdk's
//! SAS v2 state machines, driven from the plane's pair rows, with K2's
//! handshake object holding each one in memory.
//!
//! The steps, each box doing only its own:
//! 1. **Ask** (this box, `from`): a person allowed the invite (a card, or
//!    the tab), so the request row waits `pending_out` with no pair id.
//!    [`send_unsent`] makes the commitment and `POST /pairs`, once this
//!    box holds the owner's decide token (so it can confirm the answer).
//! 2. **Respond** (the other box, `to`): K2 answers a request for a claimed
//!    handle by itself (its key and nonce only; nothing is trusted yet),
//!    unless the peer is blocked or the handle has too many waiting.
//! 3. **Reveal** (`from`), then each box has the handshake and its own six
//!    digits. K2's `HumanGate` records the request and puts the
//!    `postal.pair.accept` card up **on both boxes**; the code is kept for
//!    people only (the Postal tab, the card's own form), never an agent.
//! 4. **Confirm**: the person types the code shown on the OTHER box.
//!    [`confirm`] checks it here (the SDK, in constant time) and only then
//!    signs `accept` with the handle key; the daemon posts it with the
//!    owner's decide token (`owner_required` for any box credential). A
//!    code that doesn't match signs `mismatch`, and the pair fails on both.
//! 5. **Pin**: when the plane says `accepted`, the other side's signed
//!    accept is checked against the peer key over THIS box's transcript;
//!    only then is the friend `accepted`, with its key pinned.
//!
//! **Two invites that cross** (each side asked before either request was
//! answered): two pairings are open in opposite directions, and two servers
//! that end up holding different ones show codes that don't match. So this
//! server never both reveals its own and answers theirs ([`left_to_expire`]):
//! the lower pairing id goes on, whatever the other server does, and the
//! other one is only ever left to run out. It is never confirmed, rejected
//! or revoked: another client could take that for the friendship's end.
//!
//! The handshake lives in memory (the SDK's states can't be stored, by
//! design: the nonces are secrets). A restart mid-pairing loses it; the
//! request then starts again or expires on the plane (600 s).

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use k2_core::postal::sdk::address::Address;
use k2_core::postal::sdk::pairing::{
    Attempts, Commitment, Confirmed, Decision, Handshake, Initiator, PairContext, PublicKey, Responder, Response, Reveal, Side, ATTEMPT_WINDOW_SECS,
    MAX_ATTEMPTS,
};
use k2_core::postal::sdk::plane::{self, PairItem, PairList, PairStatus, Typ};
use k2_core::postal::sdk::wire;
use k2_core::postal::store;

use super::plane::{CallError, Plane};

/// One pairing's state in this process.
enum State {
    Initiator(Initiator),
    Responder(Responder),
    Handshake(Handshake),
    Awaiting(Box<k2_core::postal::sdk::pairing::AwaitingPeer>),
}

/// One pairing held here: its state, when it was first held, and this
/// box's address it belongs to.
struct Held {
    state: State,
    at: i64,
    local: String,
}

/// When and for whom a held pairing was first held (kept when a state is
/// put back).
struct Since {
    at: i64,
    local: String,
}

static PAIRS: Mutex<Option<HashMap<String, Held>>> = Mutex::new(None);

/// A pairing is held at most this long: the plane ends every pairing within
/// 10 minutes, so anything older is dead weight.
const HELD_MAX_SECS: i64 = 2 * 600;

/// How long a request of theirs this server answered may stay unrevealed
/// while they answered ours, before this server takes theirs as given up
/// (they lost it in a restart) and lets ours go on. A server that still has
/// its request reveals it in the same pass as it answers ours.
pub(crate) const GIVE_UP_SECS: i64 = 90;

fn with_pairs<T>(f: impl FnOnce(&mut HashMap<String, Held>) -> T) -> T {
    let mut g = PAIRS.lock().unwrap_or_else(|p| p.into_inner());
    f(g.get_or_insert_with(HashMap::new))
}

/// Hold a new state for `id`, for this box's address `local`.
fn put(id: &str, s: State, local: &str) {
    with_pairs(|m| m.insert(id.to_string(), Held { state: s, at: now(), local: local.to_string() }));
}

/// Put a taken state back, as it was first held.
fn restore(id: &str, s: State, since: Since) {
    with_pairs(|m| m.insert(id.to_string(), Held { state: s, at: since.at, local: since.local }));
}

fn take(id: &str) -> Option<(State, Since)> {
    with_pairs(|m| m.remove(id)).map(|h| (h.state, Since { at: h.at, local: h.local }))
}

/// Requests of theirs to `local` answered here and not revealed yet: they
/// count against the queue's limit like the ones a person is asked about.
fn answering(local: &str) -> i64 {
    with_pairs(|m| m.values().filter(|h| h.local == local && matches!(h.state, State::Responder(_))).count() as i64)
}

/// Drop what is held longer than any pairing can live.
fn evict_old() {
    let t = now();
    with_pairs(|m| m.retain(|_, h| t.saturating_sub(h.at) < HELD_MAX_SECS));
}

fn has(id: &str) -> bool {
    with_pairs(|m| m.contains_key(id))
}

/// Tests: forget every pairing held here (a test may reuse an id).
#[cfg(test)]
pub(crate) fn forget_pairs_for_test() {
    with_pairs(HashMap::clear);
}

/// Tests: say this server answered `pair_id` `secs` earlier than it did.
#[cfg(test)]
pub(crate) fn backdate_answer_for_test(local: &str, peer: &str, pair_id: &str, secs: i64) {
    let log = attempts_for(local, peer).log().iter().map(|(at, id)| (if id == pair_id { at - secs } else { *at }, id.clone())).collect();
    save_attempts(local, peer, &Attempts::from_log(log));
}

/// Tests: hold a finished handshake for `pair_id`, as step 3 or 4 would.
#[cfg(test)]
pub(crate) fn hold_handshake_for_test(pair_id: &str, hs: Handshake) {
    put(pair_id, State::Handshake(hs), "");
}

/// Is a handshake waiting for this pair's person (the code check)?
pub fn handshake_waiting(pair_id: &str) -> bool {
    with_pairs(|m| matches!(m.get(pair_id).map(|h| &h.state), Some(State::Handshake(_))))
}

pub(crate) fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

// ---------------------------------------------------------------- attempts (B3)

fn attempts_path() -> std::path::PathBuf {
    k2_core::paths::k2_home().join("postal-attempts.json")
}

/// The box's own count of pairing attempts per (local handle, peer),
/// persisted (the plane's limit is not the only one, rule B3).
fn attempts_for(local: &str, peer: &str) -> Attempts {
    let key = format!("{local} {peer}");
    let all: HashMap<String, Vec<(i64, String)>> =
        std::fs::read(attempts_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    Attempts::from_log(all.get(&key).cloned().unwrap_or_default())
}

fn save_attempts(local: &str, peer: &str, a: &Attempts) {
    let key = format!("{local} {peer}");
    let mut all: HashMap<String, Vec<(i64, String)>> =
        std::fs::read(attempts_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    all.insert(key, a.log().to_vec());
    if let Ok(bytes) = serde_json::to_vec(&all) {
        let _ = k2_core::fs_atomic::atomic_write_private(&attempts_path(), &bytes);
    }
}

fn new_pair_id() -> String {
    k2_core::postal::new_id()
}

fn identity_of(address: &str) -> Result<k2_core::postal::sdk::identity::Identity, CallError> {
    k2_core::postal::keys::identity(address)
        .map_err(CallError::NoConnect)?
        .ok_or_else(|| CallError::NoConnect(format!("{address} has no Postal key on this server yet")))
}

fn db<T>(f: impl FnOnce(&rusqlite::Connection) -> T) -> T {
    let shared = k2_core::db::shared();
    let conn = shared.lock();
    f(&conn)
}

// ---------------------------------------------------------------- handles

/// Register every local handle on this box's Postal address with the
/// plane (`PUT /me` with its key): `local` → `claimed`. A handle is this
/// box's only when its whole host (label and code) is the session's: the
/// same label under another code, or none, is another server's address.
/// Such a handle isn't registered (a `local` one stays `local`), and
/// [`elsewhere`] says so for the status instead of skipping it silently.
pub fn register_handles(net: &Plane) -> Result<(), CallError> {
    let me = net.host()?;
    let mut off_host = Vec::new();
    for h in db(store::handles) {
        let Some(addr) = k2_core::postal::parse_address(&h.address) else { continue };
        if addr.host_name() != me.name() {
            off_host.push(h.address.clone());
            continue;
        }
        let ident = k2_core::postal::keys::identity_or_create(&h.address).map_err(CallError::NoConnect)?;
        let fp = ident.fingerprint().to_hex();
        let key_name = format!("{}@{fp}", k2_core::postal::keys::identity_name(&h.address));
        if h.status == "claimed" && h.key_name.as_deref() == Some(key_name.as_str()) {
            continue;
        }
        let sdk_addr = Address::parse(&h.address).map_err(|_| CallError::NoConnect(format!("{} isn't a Postal address", h.address)))?;
        let req = plane::me_put(&sdk_addr, &ident.public_key(), Typ::Session);
        let (s, b) = net.box_call(&req)?;
        plane::parse::<serde_json::Value>(s, &b).map_err(CallError::Plane)?;
        db(|c| store::set_handle_status(c, &h.id, "claimed", Some(&key_name))).map_err(|e| CallError::NoConnect(e.hint()))?;
        k2_core::log_debug!("[postal] {} is on the Postal network (key {})", h.address, &fp[..16]);
    }
    set_elsewhere(&me, off_host);
    Ok(())
}

/// The handles the last [`register_handles`] found under another address
/// than this server's, and this server's host.
static ELSEWHERE: Mutex<Option<(String, Vec<String>)>> = Mutex::new(None);

fn set_elsewhere(me: &super::plane::PostalHost, addresses: Vec<String>) {
    for a in &addresses {
        k2_core::log_debug!("[postal] {a} isn't under this server's Postal address {}: kept here, not registered", me.host());
    }
    *ELSEWHERE.lock().unwrap_or_else(|p| p.into_inner()) = Some((me.host(), addresses));
}

/// When `address` (a handle here) is under another Postal address than
/// this server's: what the status says. None while it is this server's,
/// or before the network has been reached.
pub fn elsewhere(address: &str) -> Option<String> {
    let g = ELSEWHERE.lock().unwrap_or_else(|p| p.into_inner());
    let (server, list) = g.as_ref()?;
    list.iter().any(|a| a == address).then(|| {
        let host = k2_core::postal::parse_address(address).map(|a| a.host()).unwrap_or_default();
        format!(
            "{address} is under {host}, which isn't this server's Postal address ({server}), so it stays off the Postal network: a person claims an address under {server} for this workspace."
        )
    })
}

/// Tests: forget what [`register_handles`] found.
#[cfg(test)]
pub(crate) fn forget_elsewhere_for_test() {
    *ELSEWHERE.lock().unwrap_or_else(|p| p.into_inner()) = None;
}

/// The fingerprint this box registered for a handle (from `key_name`).
pub fn registered_fingerprint(h: &store::Handle) -> Option<String> {
    h.key_name.as_deref()?.rsplit_once('@').map(|(_, fp)| fp.to_string())
}

// ---------------------------------------------------------------- 1. ask

/// The requests of theirs the last [`sync`] found open and answered (or
/// about to be): `(this box's address, theirs)`. An invite of ours to one of
/// them isn't sent: theirs makes the same friendship.
static THEIRS_OPEN: Mutex<Option<HashSet<(String, String)>>> = Mutex::new(None);

/// Is a request of `peer`'s to `local` open here ([`THEIRS_OPEN`])?
pub fn theirs_open(local: &str, peer: &str) -> bool {
    let g = THEIRS_OPEN.lock().unwrap_or_else(|p| p.into_inner());
    g.as_ref().is_some_and(|s| s.contains(&(local.to_string(), peer.to_string())))
}

/// Forget what [`sync`] found (the network is gone, or Postal is off): no
/// invite waits on a request nobody can see any more.
pub(crate) fn forget_theirs_open() {
    *THEIRS_OPEN.lock().unwrap_or_else(|p| p.into_inner()) = None;
}

/// Tests: forget what [`sync`] found.
#[cfg(test)]
pub(crate) fn forget_theirs_open_for_test() {
    *THEIRS_OPEN.lock().unwrap_or_else(|p| p.into_inner()) = None;
}

/// Send every request a person allowed that isn't on the plane yet, and
/// only once this server can accept the answer: with no approval token
/// here it is asked for first (unattended, so it waits after a failure);
/// still none, nothing goes out and the requests wait here (if an invite
/// can be sent, it can be accepted). One to a peer whose own request is
/// open here waits too ([`THEIRS_OPEN`]), and goes out if theirs runs out.
pub fn send_unsent(net: &Plane) -> Result<(), CallError> {
    let unsent = db(store::unsent_outgoing);
    if unsent.is_empty() {
        return Ok(());
    }
    if let Err(e) = super::decide_token::ready(net, super::decide_token::Why::Invite { person: false }, "server") {
        k2_core::log_debug!("[postal] {} friend request(s) wait: no approval token here ({})", unsent.len(), e.code());
        return Ok(());
    }
    for f in unsent {
        let Some(h) = db(|c| store::handle(c, &f.handle_id)) else { continue };
        if h.status != "claimed" || theirs_open(&h.address, &f.peer_address) {
            continue;
        }
        let (Ok(from), Ok(to)) = (Address::parse(&h.address), Address::parse(&f.peer_address)) else { continue };
        let ident = identity_of(&h.address)?;
        let id = new_pair_id();
        let ctx = PairContext { pair_id: id.clone(), initiator: h.address.clone(), responder: f.peer_address.clone() };
        let mut attempts = attempts_for(&h.address, &f.peer_address);
        let (init, c) = match Initiator::start(ctx, ident.public_key(), &mut attempts, now()) {
            Ok(x) => x,
            Err(e) => {
                k2_core::log_debug!("[postal] request to {} not sent: {e}", f.peer_address);
                continue;
            }
        };
        save_attempts(&h.address, &f.peer_address, &attempts);
        let req = plane::pair_create(&id, &from, &to, Typ::Session, &ident.public_key(), &c).map_err(CallError::Plane)?;
        let (s, b) = net.box_call(&req)?;
        match plane::parse::<serde_json::Value>(s, &b) {
            Ok(v) if v["existing"].as_bool() == Some(true) => {
                // Already friends on the plane with this very key.
                k2_core::log_debug!("[postal] {} → {}: an accepted pair exists already", h.address, f.peer_address);
            }
            Ok(_) => {
                db(|c| store::set_pair_id(c, &f.id, &id)).map_err(|e| CallError::NoConnect(e.hint()))?;
                put(&id, State::Initiator(init), &h.address);
            }
            Err(e) if e.is_retryable() => return Err(CallError::Plane(e)),
            Err(e) => {
                // A request the plane will never take (no such address, …).
                k2_core::log_debug!("[postal] request to {} refused by the plane: {e}", f.peer_address);
                let _ = db(|c| store::network_status(c, &f.id, "rejected"));
                crate::permission::actions::postal::close_pair_cards_by_network(&h.workspace_id, &f.id, "refused by the Postal network");
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- 2–5. drive

/// Walk every SAS v2 pair the plane has for this box and take this box's
/// next step on each.
pub fn sync(net: &Plane) -> Result<(), CallError> {
    let list: PairList = net.box_json(&plane::pairs_list())?;
    let pairs: Vec<PairItem> = list.pairs.into_iter().filter(|p| p.sas_version == 2).collect();
    evict_old();
    let theirs: HashSet<(String, String)> = pairs
        .iter()
        .filter(|p| is_theirs(p) && is_open(p) && will_answer(p))
        .map(|p| (normal(&p.handle), normal(&p.peer)))
        .collect();
    *THEIRS_OPEN.lock().unwrap_or_else(|p| p.into_inner()) = Some(theirs);
    for item in &pairs {
        if let Err(e) = step(net, item, &pairs) {
            if !e.is_retryable() {
                k2_core::log_debug!("[postal] pair {}: {}", item.id, e.code());
            } else {
                return Err(e);
            }
        }
    }
    Ok(())
}

/// An address as the store keeps it (lowercase); as it is when it isn't one.
fn normal(address: &str) -> String {
    k2_core::postal::parse_address(address).map(|a| a.as_string()).unwrap_or_else(|| address.to_string())
}

/// Is a pairing attempt left for this request (the SDK's own count,
/// [`Attempts`], which answering takes one of)?
fn try_left(p: &PairItem) -> bool {
    let tried = attempts_for(&normal(&p.handle), &p.peer);
    let recent = tried.log().iter().filter(|(at, _)| now().checked_sub(*at).is_none_or(|age| age < ATTEMPT_WINDOW_SECS)).count();
    recent < MAX_ATTEMPTS && !tried.log().iter().any(|(_, id)| *id == p.id)
}

fn is_theirs(p: &PairItem) -> bool {
    p.side.as_deref() == Some("to")
}

/// Open on the plane: waiting for one of the two sides. A status this
/// version doesn't know is not counted open.
fn is_open(p: &PairItem) -> bool {
    matches!(p.status, PairStatus::PendingIn | PairStatus::PendingOut)
}

fn revealed(p: &PairItem) -> bool {
    p.step.as_deref() == Some("revealed")
}

/// Can this server answer a request of theirs? Answered here and still held
/// (a restart forgets it, and the plane's step alone proves nothing), or
/// waiting for an answer that this server would give: an id, key and
/// commitment the SDK takes, a try left with that peer, its address here on
/// the network, not blocked, and room in the queue (with the ones being
/// answered). The plane expires one it doesn't answer, and one it can't
/// answer never holds back a request of ours.
fn will_answer(p: &PairItem) -> bool {
    if has(&p.id) {
        return true;
    }
    let waiting_here = p.step.as_deref() == Some("requested") && p.status == PairStatus::PendingIn;
    if !waiting_here || k2_core::postal::parse_address(&p.peer).is_none() {
        return false;
    }
    let readable = wire::is_canonical_ulid(&p.id)
        && p.peer_key_pem.as_deref().is_some_and(|k| PublicKey::from_pem(k).is_ok())
        && p.commitment.as_deref().is_some_and(|c| Commitment::from_hex(c).is_ok());
    if !readable || !try_left(p) {
        return false;
    }
    let (local, peer) = (normal(&p.handle), normal(&p.peer));
    db(|c| {
        let Some(h) = store::handle_by_address(c, &local).filter(|h| h.status == "claimed") else { return false };
        let blocked = store::friend_by_peer(c, &h.id, &peer).is_some_and(|f| f.status == "blocked");
        let (_, waiting, _) = store::counts(c, &h.id);
        !blocked && waiting + answering(&h.address) < store::PENDING_IN_CAP
    })
}

/// When this server answered `p` (its own count of tries keeps the time).
fn answered_at(p: &PairItem) -> Option<i64> {
    attempts_for(&normal(&p.handle), &p.peer).log().iter().find(|(_, id)| *id == p.id).map(|(at, _)| *at)
}

/// Has the other side given up `theirs`, a request of theirs this server
/// answered, so that `ours` (which they answered) goes on? They answered
/// ours while theirs stayed unrevealed for [`GIVE_UP_SECS`] after this
/// server's answer: a server that still had theirs would have revealed it.
fn given_up(theirs: &PairItem, ours: &PairItem) -> bool {
    ours.step.as_deref() == Some("responded")
        && theirs.step.as_deref() == Some("responded")
        && has(&theirs.id)
        && answered_at(theirs).is_some_and(|at| now().saturating_sub(at) >= GIVE_UP_SECS)
}

/// Is `item` one this server takes no step on, so it runs out by itself?
/// - Its peer is a friend here already (the same key) through another
///   pairing, or a person here is being asked about that one or has accepted
///   it: what is left of a crossing, or one more request that adds nothing.
///   No id the peer picks gets past this.
/// - Two requests cross. A pairing gives a code only after one side
///   answers it and the other reveals it, so never doing both of ours keeps
///   one of the two from ever finishing, whatever the other server does. A
///   step already taken stands (it can't be taken back); before that, the
///   lower id goes on, which the other server reads the same way. A peer
///   that picks low ids on purpose only makes its own request go on, which a
///   person here still accepts with a code, as theirs. A request
///   of ours whose state a restart lost, or one of theirs this server won't
///   answer, can't finish and doesn't count.
fn left_to_expire(item: &PairItem, all: &[PairItem], h: &store::Handle) -> bool {
    let settled = db(|c| store::friend_by_peer(c, &h.id, &normal(&item.peer))).is_some_and(|f| {
        f.pair_id.as_deref() != Some(item.id.as_str())
            && match f.status.as_str() {
                "pending_in" | "accepted" | "rekey_pending" => true,
                "pending_out" => f.decided_by.is_some(),
                _ => false,
            }
    });
    let beside = |o: &&PairItem| o.id != item.id && is_open(o) && normal(&o.handle) == normal(&item.handle) && normal(&o.peer) == normal(&item.peer);
    settled
        || all.iter().filter(beside).any(|o| match (is_theirs(item), is_theirs(o)) {
            // Theirs, beside ours: ours goes on once revealed, or while it is
            // the lower one; only while this server still holds it.
            (true, false) => has(&o.id) && (revealed(o) || o.id < item.id),
            // Theirs beside theirs: one at a time, the lowest first, so a
            // peer never uses up its tries here in one pass.
            (true, true) => will_answer(o) && (has(&o.id) || o.id < item.id),
            // Ours beside theirs: theirs goes on when answered here or lower,
            // unless they gave it up.
            (false, true) => will_answer(o) && (has(&o.id) || o.id < item.id) && !given_up(o, item),
            // Ours beside ours (one asked again after a lost one): nothing to choose.
            (false, false) => false,
        })
}

fn step(net: &Plane, item: &PairItem, all: &[PairItem]) -> Result<(), CallError> {
    let local = db(|c| store::handle_by_address(c, &item.handle));
    let Some(h) = local.filter(|h| h.status == "claimed") else { return Ok(()) };
    let friend = db(|c| store::friend_by_pair(c, &item.id));
    match item.status {
        PairStatus::Accepted => return pin(item, &h, friend),
        PairStatus::Rejected | PairStatus::Failed | PairStatus::Expired => return ended(item, &h, friend, "rejected"),
        PairStatus::Revoked => return ended(item, &h, friend, "revoked"),
        PairStatus::PendingIn | PairStatus::PendingOut | PairStatus::Unknown => {}
    }
    let side = item.side.as_deref();
    let step = item.step.as_deref();
    match (side, step, item.status.clone()) {
        // B: answer a request for one of this box's handles.
        (Some("to"), Some("requested"), PairStatus::PendingIn) if !has(&item.id) && !left_to_expire(item, all, &h) => respond(net, item, &h),
        // A: the other box answered; reveal and get the handshake.
        (Some("from"), Some("responded"), PairStatus::PendingIn) if !left_to_expire(item, all, &h) => reveal(net, item, &h, friend),
        // B: A revealed; check it against the commitment kept in step 2.
        (Some("to"), Some("revealed"), PairStatus::PendingIn) => finish_responder(item, &h),
        _ => Ok(()),
    }
}

fn respond(net: &Plane, item: &PairItem, h: &store::Handle) -> Result<(), CallError> {
    if k2_core::postal::parse_address(&item.peer).is_none() {
        return Ok(());
    }
    // Blocked, or too many waiting: no answer (the plane expires it).
    if !will_answer(item) {
        return Ok(());
    }
    let (Some(pem), Some(c_hex)) = (item.peer_key_pem.as_deref(), item.commitment.as_deref()) else { return Ok(()) };
    let (Ok(peer_key), Ok(c)) = (PublicKey::from_pem(pem), Commitment::from_hex(c_hex)) else { return Ok(()) };
    let ident = identity_of(&h.address)?;
    let ctx = PairContext { pair_id: item.id.clone(), initiator: item.peer.clone(), responder: h.address.clone() };
    let mut attempts = attempts_for(&h.address, &item.peer);
    let (state, resp) = match Responder::respond(ctx, peer_key, c, ident.public_key(), &mut attempts, now()) {
        Ok(x) => x,
        Err(e) => {
            k2_core::log_debug!("[postal] request {} not answered: {e}", item.id);
            return Ok(());
        }
    };
    save_attempts(&h.address, &item.peer, &attempts);
    let req = plane::pair_respond(&item.id, &resp, Typ::Session).map_err(CallError::Plane)?;
    let (s, b) = net.box_call(&req)?;
    plane::parse::<serde_json::Value>(s, &b).map_err(CallError::Plane)?;
    put(&item.id, State::Responder(state), &h.address);
    Ok(())
}

fn reveal(net: &Plane, item: &PairItem, h: &store::Handle, friend: Option<store::Friend>) -> Result<(), CallError> {
    let Some((State::Initiator(init), since)) = take(&item.id) else {
        // A restart lost the commitment's nonce: ask again with a new id.
        if let Some(f) = friend.filter(|f| f.status == "pending_out" && f.decided_by.is_none()) {
            let _ = db(|c| c.execute("UPDATE postal_friends SET pair_id = NULL WHERE id = ?1", rusqlite::params![f.id]));
        }
        return Ok(());
    };
    let (Some(pem), Some(nb)) = (item.peer_key_pem.as_deref(), item.nb.as_deref()) else {
        restore(&item.id, State::Initiator(init), since);
        return Ok(());
    };
    let Ok(resp) = Response::from_parts(pem, nb) else { return Ok(()) };
    let (rv, hs) = match init.finish(resp, now()) {
        Ok(x) => x,
        Err(e) => {
            k2_core::log_debug!("[postal] pair {}: {e}", item.id);
            return Ok(());
        }
    };
    let req = plane::pair_reveal(&item.id, &rv).map_err(CallError::Plane)?;
    let (s, b) = net.box_call(&req)?;
    plane::parse::<serde_json::Value>(s, &b).map_err(CallError::Plane)?;
    raise(&hs, h, item);
    keep_if_raised(&item.id, hs, h);
    Ok(())
}

fn finish_responder(item: &PairItem, h: &store::Handle) -> Result<(), CallError> {
    if handshake_waiting(&item.id) || with_pairs(|m| matches!(m.get(&item.id).map(|h| &h.state), Some(State::Awaiting(_)))) {
        return Ok(());
    }
    let Some((State::Responder(r), since)) = take(&item.id) else { return Ok(()) };
    let Some(Ok(rv)) = item.na.as_deref().map(Reveal::from_hex) else {
        restore(&item.id, State::Responder(r), since);
        return Ok(());
    };
    match r.finish(rv, now()) {
        Ok(hs) => {
            raise(&hs, h, item);
            keep_if_raised(&item.id, hs, h);
        }
        // The reveal doesn't open the commitment kept in step 2: a plane
        // that steered the code. Nothing is raised; the pair dies.
        Err(e) => k2_core::log_debug!("[postal] pair {}: the reveal was refused ({e})", item.id),
    }
    Ok(())
}

/// Keep the handshake only when [`raise`] recorded this very pairing as the
/// request a person answers (its row, waiting): a blocked peer, a full queue
/// or a row that holds another pairing raises no card, and a code nobody can
/// type is never kept.
fn keep_if_raised(pair_id: &str, hs: Handshake, h: &store::Handle) {
    if db(|c| store::friend_by_pair(c, pair_id)).is_some_and(|f| f.status == "pending_in") {
        put(pair_id, State::Handshake(hs), &h.address);
    } else {
        k2_core::log_debug!("[postal] pair {pair_id}: no card was raised for it; its handshake isn't kept");
    }
}

/// The SDK's human gate, on both boxes: record the request and put the
/// card up; the code is kept for people only.
fn raise(hs: &Handshake, h: &store::Handle, item: &PairItem) {
    let req = k2_core::postal::gate::FriendRequest {
        pair_id: item.id.clone(),
        local_handle: h.address.clone(),
        peer: item.peer.clone(),
        peer_owner_name: None,
        side: hs.side(),
        show_code: hs.code().as_str().to_string(),
        peer_fingerprint: hs.peer_key().fingerprint(),
    };
    use k2_core::postal::gate::HumanGate;
    crate::postal_routes::K2Gate.friend_request(&req);
}

fn pin(item: &PairItem, h: &store::Handle, friend: Option<store::Friend>) -> Result<(), CallError> {
    let Some(f) = friend else { return Ok(()) };
    if f.status == "accepted" {
        return Ok(());
    }
    let Some((State::Awaiting(w), since)) = take(&item.id) else {
        // Accepted on the plane, but this box can't check the other
        // side's signature (no transcript: a restart, or never confirmed
        // here). Not a friend; the person pairs again.
        return Ok(());
    };
    let Some(pc) = item.peer_confirmation() else {
        restore(&item.id, State::Awaiting(w), since);
        return Ok(());
    };
    let Some(decision) = Decision::parse(&pc.decision) else {
        // Not a decision this SDK knows: nothing to verify yet.
        k2_core::log_debug!("[postal] pair {}: the other side's decision isn't one this server knows", item.id);
        restore(&item.id, State::Awaiting(w), since);
        return Ok(());
    };
    match w.peer_confirmation(decision, pc.sig.as_deref().unwrap_or("")) {
        Ok(pinned) => {
            let fp = pinned.key.fingerprint().to_hex();
            let f = db(|c| store::pin_accepted(c, &f.id, &fp, pinned.key.pem())).map_err(|e| CallError::NoConnect(e.hint()))?;
            k2_core::log_debug!("[postal] {} and {} are friends (key {})", h.address, f.peer_address, &fp[..16]);
            crate::permission::actions::postal::close_pair_cards_by_network(&h.workspace_id, &f.id, "friends now");
        }
        Err(e) => {
            k2_core::log_debug!("[postal] pair {}: the other side's accept didn't verify ({e}); not a friend", item.id);
            let _ = db(|c| store::network_status(c, &f.id, "rejected"));
        }
    }
    Ok(())
}

fn ended(item: &PairItem, h: &store::Handle, friend: Option<store::Friend>, status: &str) -> Result<(), CallError> {
    let _ = take(&item.id);
    let Some(f) = friend else { return Ok(()) };
    let live = match status {
        "revoked" => matches!(f.status.as_str(), "accepted" | "rekey_pending"),
        _ => matches!(f.status.as_str(), "pending_in" | "pending_out"),
    };
    if live {
        let _ = db(|c| store::network_status(c, &f.id, status));
        k2_core::postal::gate::clear_code(&f.id);
        crate::permission::actions::postal::close_pair_cards_by_network(&h.workspace_id, &f.id, if status == "revoked" { "removed by the other side" } else { "the request ended" });
    }
    Ok(())
}

// ---------------------------------------------------------------- the person's answer

/// What [`confirm`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Signed and sent; waiting for the other side (or friends already).
    Accepted { friends: bool },
    /// The code didn't match: `mismatch` signed and sent; the pair failed.
    Mismatch,
}

/// A person typed the code shown on the other box for request `f`.
pub fn confirm(net: &Plane, f: &store::Friend, typed: &str, by: &str) -> Result<Outcome, CallError> {
    let pair_id = f.pair_id.clone().ok_or_else(|| CallError::NoConnect("this request has no pairing on the Postal network yet".into()))?;
    let h = db(|c| store::handle(c, &f.handle_id)).ok_or_else(|| CallError::NoConnect("no Postal address".into()))?;
    let label = k2_core::postal::parse_address(&h.address).map(|a| a.host_name()).unwrap_or_default();
    // Without the owner's token nothing can be confirmed: say so first,
    // and keep the handshake for when it is linked.
    if k2_core::postal::keys::decide_token(&label).map_err(CallError::NoConnect)?.is_none() {
        return Err(CallError::NoOwnerLink(label));
    }
    let Some((State::Handshake(hs), _)) = take(&pair_id) else {
        return Err(CallError::NoConnect("this pairing's code check isn't waiting any more (it expired, or this server restarted): pair again".into()));
    };
    let ident = identity_of(&h.address)?;
    let confirmed = hs.confirm(typed, &ident).map_err(|e| CallError::NoConnect(format!("pairing: {e}")))?;
    match confirmed {
        Confirmed::Accept { confirmation, awaiting } => {
            let req = plane::pair_confirm(&confirmation).map_err(CallError::Plane)?;
            let (s, b) = net.owner_call(&label, &req)?;
            match plane::parse::<PairItem>(s, &b) {
                Ok(_) => {}
                Err(e) if e.code() == Some(&plane::Code::AlreadyDecided) => {}
                Err(e) => return Err(CallError::Plane(e)),
            }
            db(|c| store::confirmed_waiting_peer(c, &f.id, by)).map_err(|e| CallError::NoConnect(e.hint()))?;
            k2_core::postal::gate::clear_code(&f.id);
            put(&pair_id, State::Awaiting(awaiting), &h.address);
            // The other side may have confirmed first.
            let item: Result<PairItem, _> = net.box_json(&plane::pair_get(&pair_id).map_err(CallError::Plane)?);
            if let Ok(item) = item {
                pin(&item, &h, db(|c| store::friend(c, &f.id)))?;
            }
            let friends = db(|c| store::friend(c, &f.id)).is_some_and(|f| f.status == "accepted");
            Ok(Outcome::Accepted { friends })
        }
        Confirmed::Mismatch { confirmation } => {
            let req = plane::pair_confirm(&confirmation).map_err(CallError::Plane)?;
            let _ = net.owner_call(&label, &req)?;
            let _ = db(|c| store::network_status(c, &f.id, "rejected"));
            k2_core::postal::gate::clear_code(&f.id);
            Ok(Outcome::Mismatch)
        }
    }
}

/// A person said no to a request whose handshake is waiting: sign
/// `reject` so the other side hears it. Without a handshake there is
/// nothing to sign; the plane lets the request expire.
pub fn reject(net: &Plane, f: &store::Friend) -> Result<(), CallError> {
    let Some(pair_id) = f.pair_id.clone() else { return Ok(()) };
    let Some((State::Handshake(hs), _)) = take(&pair_id) else { return Ok(()) };
    let h = db(|c| store::handle(c, &f.handle_id)).ok_or_else(|| CallError::NoConnect("no Postal address".into()))?;
    let label = k2_core::postal::parse_address(&h.address).map(|a| a.host_name()).unwrap_or_default();
    let ident = identity_of(&h.address)?;
    let c = hs.reject(&ident).map_err(|e| CallError::NoConnect(format!("pairing: {e}")))?;
    let req = plane::pair_confirm(&c).map_err(CallError::Plane)?;
    let (s, b) = net.owner_call(&label, &req)?;
    plane::parse::<serde_json::Value>(s, &b).map(|_| ()).map_err(CallError::Plane)
}

/// Removed or blocked: revoke an accepted pair on the plane (owner token).
pub fn revoke(net: &Plane, f: &store::Friend) -> Result<(), CallError> {
    let Some(pair_id) = f.pair_id.clone() else { return Ok(()) };
    let _ = take(&pair_id);
    let h = db(|c| store::handle(c, &f.handle_id)).ok_or_else(|| CallError::NoConnect("no Postal address".into()))?;
    let label = k2_core::postal::parse_address(&h.address).map(|a| a.host_name()).unwrap_or_default();
    let req = plane::pair_revoke(&pair_id).map_err(CallError::Plane)?;
    let (s, b) = net.owner_call(&label, &req)?;
    match plane::parse::<serde_json::Value>(s, &b) {
        Ok(_) => Ok(()),
        // Not accepted there (a request that never finished): nothing to revoke.
        Err(e) if e.code() == Some(&plane::Code::PairNotAccepted) => Ok(()),
        Err(e) => Err(CallError::Plane(e)),
    }
}

/// Which side this box is, for a pair it holds (tests, status).
pub fn side_of(pair_id: &str) -> Option<Side> {
    with_pairs(|m| match m.get(pair_id) {
        Some(Held { state: State::Handshake(h), .. }) => Some(h.side()),
        _ => None,
    })
}
