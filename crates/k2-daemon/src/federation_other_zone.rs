//! A paired server saved by its bare label alone, found in the brand's other
//! box zone.
//!
//! A pairing used to keep only the label of a server's name (`newbox` for
//! `newbox.k5.dev`), and this server dials a label under the zone its own
//! names are in (`dial::peer_label_zone`). A server that has a name in the
//! other zone alone is then never reached. When the host a label means
//! can't be reached (DNS, connect or TLS, checked again here), the same
//! label is tried once in the other zone ([`dial::other_zone_host`] says
//! when that is allowed). The host is used, and saved in full, only after a
//! fresh statement for this server came back from it, signed with the key
//! pinned at pairing: the vault-recipient statement
//! (`k2_core::federation::vault_recipient`), which every server since 0.46.1
//! answers, so the other server needs no update.
//!
//! What this relies on: the statement says who signed it, for whom and when,
//! not which host it was asked at. A host that isn't the peer's could pass
//! the request on to the peer and its answer back. So the signature shows
//! that the paired server is alive and answers behind that name, not that
//! the name is its own. That part rests on the control plane: a label is
//! one server's in both of the brand's box zones, and a label given up in
//! one is not given to anyone else in the other. Without that rule this
//! look must not be used.
//!
//! An answer of any kind from the first host (a refusal included) ends it:
//! nothing is tried. No key, trust or capability is ever changed. One look
//! runs at a time for a peer, others wait for its result, and a look that
//! found nothing isn't repeated for [`REMEMBER`].

use std::collections::HashMap;
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use k2_core::federation::{self, dial, label_zone, vault_recipient as vr, FederationPeer, PeerStore, PeerTrust};
use k2_core::log_debug;

use crate::session_events::{emit, SessionEvent};

/// The most one look may take, and the least it starts with.
const MAX_LOOK: Duration = Duration::from_secs(10);
const MIN_LOOK: Duration = Duration::from_millis(300);
/// The largest statement read from a host that hasn't proved its key yet.
const MAX_STATEMENT_BYTES: u64 = 64 * 1024;

/// How long a look that found nothing stands, while the peer store is as it
/// was. The first host is still dialed by every call meanwhile.
const REMEMBER: Duration = Duration::from_secs(60);

/// (fingerprint, the base that failed, the host looked at).
type Key = (String, String, String);

enum Look {
    Running,
    /// Until when, and the store's generation then.
    Nothing(Instant, u64),
}

static LOOKS: Mutex<Option<HashMap<Key, Look>>> = Mutex::new(None);
static LOOK_ENDED: Condvar = Condvar::new();

enum Turn {
    /// This call looks; the others wait until the guard drops.
    Mine(Looking),
    /// Another call's look just ended.
    Joined,
    /// A look found nothing a moment ago, or one is still running at the
    /// deadline.
    No,
}

/// The one running look for its key.
struct Looking {
    key: Key,
    /// Remember that nothing was found (else the key is free again).
    nothing: bool,
}

impl Drop for Looking {
    fn drop(&mut self) {
        let mut looks = LOOKS.lock().unwrap_or_else(|p| p.into_inner());
        let map = looks.get_or_insert_with(HashMap::new);
        map.remove(&self.key);
        if self.nothing {
            let now = Instant::now();
            map.retain(|_, l| !matches!(l, Look::Nothing(until, _) if *until <= now));
            map.insert(self.key.clone(), Look::Nothing(now + REMEMBER, federation::peers::generation()));
        }
        LOOK_ENDED.notify_all();
    }
}

fn turn(key: Key, deadline: Instant) -> Turn {
    let mut looks = LOOKS.lock().unwrap_or_else(|p| p.into_inner());
    let mut waited = false;
    loop {
        match looks.get_or_insert_with(HashMap::new).get(&key) {
            Some(Look::Nothing(until, store)) if Instant::now() < *until && *store == federation::peers::generation() => return Turn::No,
            Some(Look::Running) => {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return Turn::No;
                }
                waited = true;
                looks = LOOK_ENDED.wait_timeout(looks, left).unwrap_or_else(|p| p.into_inner()).0;
            }
            _ if waited => return Turn::Joined,
            _ => {
                looks.get_or_insert_with(HashMap::new).insert(key.clone(), Look::Running);
                return Turn::Mine(Looking { key, nothing: false });
            }
        }
    }
}

/// How long a look may take before `deadline`: two thirds of what is left
/// (the caller still has to ask the host found), at most [`MAX_LOOK`].
pub(crate) fn budget(deadline: Instant) -> Duration {
    (deadline.saturating_duration_since(Instant::now()) * 2 / 3).min(MAX_LOOK)
}

/// The peer `fp` at the address to use now that nothing answered at
/// `failed_base`: its row once the other zone's host proved the pinned key
/// (then saved), or the row another call saved meanwhile. `None` when
/// nothing was found; nothing is changed then. Blocking.
pub(crate) fn find(fp: &str, failed_base: &str, budget: Duration) -> Option<FederationPeer> {
    let deadline = Instant::now() + budget;
    let store = PeerStore::load().ok()?;
    let peer = store.get(fp).filter(|p| p.trust == PeerTrust::Trusted)?.clone();
    if let Some(moved) = moved_meanwhile(&peer, failed_base) {
        return Some(moved);
    }
    // Only the host the label means (never a test's or an owner's override).
    if federation::resolve_peer_base_url(&peer.subdomain, &peer.base_url) != failed_base {
        return None;
    }
    // This server's own name can't be read: no label can be told from it.
    let own_name = k2_core::tunnel::config::load_without_token().ok()?.subdomain;
    let host = dial::other_zone_host(&peer, store.list(), &own_name)?;
    let base = format!("https://{host}");
    federation::assert_may_dial(&base).ok()?;
    if budget < MIN_LOOK {
        return None;
    }
    let mut look = match turn((fp.to_string(), failed_base.to_string(), host.clone()), deadline) {
        Turn::Mine(l) => l,
        Turn::Joined => return moved_meanwhile(PeerStore::load().ok()?.get(fp)?, failed_base),
        Turn::No => return None,
    };
    // A look that ended between this call's read and its turn.
    if let Some(moved) = PeerStore::load().ok()?.get(fp).and_then(|r| moved_meanwhile(r, failed_base)) {
        return Some(moved);
    }
    if !unreachable(failed_base, budget / 2) {
        return None;
    }
    if let Err((why, timed_out)) = prove(&peer, &base, deadline.saturating_duration_since(Instant::now())) {
        log_debug!("[federation/zone] {failed_base} can't be reached; {host} didn't answer as the same server: {why}");
        // A look cut short by its caller's own time says nothing.
        look.nothing = !timed_out || budget >= MAX_LOOK / 2;
        return None;
    }
    let saved = PeerStore::transact(|store| {
        let wrote = label_zone::remember_host(store, &peer, &host, &own_name);
        Ok::<_, String>(((wrote, store.get(fp).cloned()), wrote))
    });
    match saved {
        Ok(Ok((true, row))) => {
            tell(&peer, &host);
            row
        }
        Ok(Ok((false, row))) => row.and_then(|r| moved_meanwhile(&r, failed_base)),
        Ok(Err(e)) | Err(e) => {
            log_debug!("[federation/zone] {host} is {fp}, but it can't be saved: {e}");
            None
        }
    }
}

/// `row` when it is Trusted and already saved at a full name of the label
/// `failed_base` was built from, and that name may be dialed (never under
/// air-gap, never in k2.dev once its trust has ended).
fn moved_meanwhile(row: &FederationPeer, failed_base: &str) -> Option<FederationPeer> {
    let failed = federation::host_port(failed_base);
    let next = federation::resolve_peer_base_url(&row.subdomain, "");
    if k2_core::airgap::enabled() || federation::assert_may_dial(&next).is_err() {
        return None;
    }
    if k2_core::hosts::names_k2_dev(&next) && !k2_core::hosts::k2_dev_trusted_now() {
        return None;
    }
    (row.trust == PeerTrust::Trusted
        && row.base_url.trim().is_empty()
        && k2_core::hosts::box_zone_suffix_of(&row.subdomain).is_some()
        && k2_core::hosts::box_zone_suffix_of(&failed).is_some()
        && k2_core::hosts::same_box_label(&row.subdomain, &failed)
        && next != failed_base)
        .then(|| row.clone())
}

/// The saved connections, the log, the audit and the clients learn the host.
fn tell(peer: &FederationPeer, host: &str) {
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        if let Err(e) = label_zone::repoint_remote_connections(&conn, &peer.fingerprint, &peer.subdomain, host) {
            log_debug!("[federation/zone] saved connections to {host}: {e}");
        }
    }
    log_debug!("[federation/zone] peer {} is saved as {host} (it was {}); the pinned key was proven there", peer.fingerprint, peer.subdomain);
    k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(
        "federation-address",
        &peer.label,
        format!("ok:{}->{host}", peer.subdomain),
        "federation",
        "-",
        "api",
    ));
    let _ = emit(SessionEvent::FederationPeersChanged {
        fingerprint: peer.fingerprint.clone(),
        reason: "address_changed".to_string(),
    });
}

fn client(url: &str, cap: Duration) -> Result<reqwest::blocking::Client, String> {
    let mut builder = reqwest::blocking::Client::builder()
        // Never follow a redirect: a host must not steer us to another one.
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(cap)
        // Past the connect cap, so a connect that hangs is told from an
        // answer that is slow.
        .timeout(cap + Duration::from_millis(500));
    if k2_core::proxy_rule::direct(url) {
        builder = builder.no_proxy();
    }
    builder.build().map_err(|e| format!("build http client: {e}"))
}

/// Whether no connection to `base` can be made at all (DNS, connect, TLS).
fn unreachable(base: &str, cap: Duration) -> bool {
    let url = format!("{}/boot-status", wire(base));
    match client(&url, cap) {
        Ok(c) => matches!(c.get(&url).send(), Err(e) if e.is_connect()),
        Err(_) => false,
    }
}

/// A fresh statement for this server, signed with the key pinned for `peer`,
/// comes back from `base` (what that does and doesn't show: the module doc).
/// `Err`: why not, and whether the time ran out.
fn prove(peer: &FederationPeer, base: &str, cap: Duration) -> Result<(), (String, bool)> {
    if cap < MIN_LOOK {
        return Err(("no time left".into(), true));
    }
    let started = Instant::now();
    ask(peer, base, cap).map_err(|why| (why, started.elapsed() >= cap))
}

fn ask(peer: &FederationPeer, base: &str, cap: Duration) -> Result<(), String> {
    use std::io::Read;
    let me = federation::local_fingerprint()?;
    let body = crate::federation_vault::recipient_request(peer, &me).map_err(|e| e.to_string())?;
    let url = format!("{}/cli/federation/vault-recipient", wire(base));
    let resp = client(&url, cap)?
        .post(&url)
        .header("Content-Type", "application/json")
        .body(body)
        .send()
        .map_err(|e| crate::federation_routes::error_chain(&e))?;
    let status = resp.status().as_u16();
    if status != 200 {
        return Err(format!("HTTP {status}"));
    }
    let mut buf = Vec::new();
    resp.take(MAX_STATEMENT_BYTES).read_to_end(&mut buf).map_err(|e| format!("read the statement: {e}"))?;
    let signed: vr::SignedStatement = serde_json::from_slice(&buf).map_err(|_| "no signed statement".to_string())?;
    vr::verify(&signed, &peer.public_key_pem, &peer.fingerprint, &me, k2_vault::handoff::FEATURE, chrono::Utc::now())
        .map_err(|e| e.to_string())
}

/// The base URL a dial to `base` really goes to: `base`, except in tests,
/// where a server's `https://<name>` is a stub on this computer.
#[cfg(not(test))]
pub(crate) fn wire(base: &str) -> String {
    base.to_string()
}

#[cfg(test)]
pub(crate) fn wire(base: &str) -> String {
    tests::wired(base)
}

#[cfg(test)]
#[path = "federation_other_zone_tests.rs"]
mod tests;
