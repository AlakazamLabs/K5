//! A peer saved by its bare label, whose server has a name in the other
//! box zone alone. This server is a temp HOME; every `https://<name>` of the
//! box zones is a stub on this computer ([`wired`]), never a real server.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use k2_core::federation::ingress::{self, NonceCache};

use super::*;
use crate::test_support::with_temp_home;

static HOSTS: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

/// Where a test's dial to `base` goes: the stub mapped for it, a closed
/// port for any other name in the box zones, else `base`.
pub(super) fn wired(base: &str) -> String {
    let map = HOSTS.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(to) = map.as_ref().and_then(|m| m.get(base)) {
        return to.clone();
    }
    if base.starts_with("https://") && k2_core::hosts::box_zone_suffix_of(base).is_some() {
        return "http://127.0.0.1:9".into();
    }
    base.to_string()
}

/// The stubs of one test, let go when it ends.
struct Net;
impl Net {
    fn new() -> Self {
        *HOSTS.lock().unwrap_or_else(|p| p.into_inner()) = Some(HashMap::new());
        Net
    }
    fn map(&self, host: &str, to: String) {
        HOSTS.lock().unwrap().as_mut().unwrap().insert(format!("https://{host}"), to);
    }
}
impl Drop for Net {
    fn drop(&mut self) {
        *HOSTS.lock().unwrap_or_else(|p| p.into_inner()) = None;
    }
}

fn new_key() -> Arc<rcgen::KeyPair> {
    Arc::new(rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap())
}

/// A host the relay has no such name for: it answers the TLS hello with a
/// fatal `access_denied` alert. Returns its URL and its connection count.
fn refusing_tls() -> (String, Arc<AtomicUsize>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("https://127.0.0.1:{}", l.local_addr().unwrap().port());
    let hits = Arc::new(AtomicUsize::new(0));
    let h = hits.clone();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { continue };
            h.fetch_add(1, Ordering::SeqCst);
            let mut hello = [0u8; 4096];
            let _ = s.read(&mut hello);
            let _ = s.write_all(&[0x15, 0x03, 0x03, 0x00, 0x02, 0x02, 0x31]);
        }
    });
    (url, hits)
}

#[derive(Default)]
struct Hits {
    roster: AtomicUsize,
    inbound: AtomicUsize,
    recipient: AtomicUsize,
}

/// A paired server on 0.46.1 or later: it answers the roster, takes messages
/// and answers a vault-recipient request, which it checks as that server's
/// own ingress does, with a statement signed by `signer`. `pinned` is the
/// fingerprint it says it is.
fn server(signer: Arc<rcgen::KeyPair>, pinned: &str, roster_status: &'static str) -> (String, Arc<Hits>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
    let hits = Arc::new(Hits::default());
    let (h, me) = (hits.clone(), pinned.to_string());
    let mut us = FederationPeer::pin("us", "us", federation::identity::load_or_create().unwrap().public_key_pem()).unwrap();
    us.trust = PeerTrust::Trusted;
    us.capabilities.insert("inbound".into());
    let our_fp = us.fingerprint.clone();
    let mut store = PeerStore::default();
    store.upsert(us);
    std::thread::spawn(move || {
        let nonces = NonceCache::new();
        for s in l.incoming() {
            let Ok(mut s) = s else { continue };
            let (line, body) = read_request(&mut s);
            let (status, out) = if line.starts_with("GET /cli/federation/roster") {
                h.roster.fetch_add(1, Ordering::SeqCst);
                (roster_status, r#"{"agents":[{"workspace_id":"ws-a","workspace_name":"alice","agent":"alice","address":"ws-a::alice","aliases":[]}]}"#.to_string())
            } else if line.starts_with("POST /cli/federation/inbound") {
                h.inbound.fetch_add(1, Ordering::SeqCst);
                ("200 OK", r#"{"delivered":true,"mode":"live"}"#.to_string())
            } else if line.starts_with("POST /cli/federation/vault-recipient") {
                h.recipient.fetch_add(1, Ordering::SeqCst);
                match ingress::ingest(&body, &store, &nonces, &me, ingress::DEFAULT_SKEW_SECS) {
                    Ok(_) => {
                        let st = vr::Statement {
                            v: vr::VERSION,
                            fingerprint: federation::peers::fingerprint_of_spki_pem(&signer.public_key_pem()).unwrap(),
                            to_fingerprint: our_fp.clone(),
                            vault_id: "vault-newbox".into(),
                            recipient: "age1example".into(),
                            features: vec![k2_vault::handoff::FEATURE.into()],
                            issued_at: chrono::Utc::now().to_rfc3339(),
                        };
                        ("200 OK", serde_json::to_string(&vr::sign(&st, &signer).unwrap()).unwrap())
                    }
                    Err(e) => ("403 Forbidden", format!("{e:?}")),
                }
            } else {
                ("404 Not Found", "{}".to_string())
            };
            let _ = write!(s, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}", out.len());
        }
    });
    (url, hits)
}

fn read_request(s: &mut std::net::TcpStream) -> (String, Vec<u8>) {
    let (mut acc, mut buf) = (Vec::new(), [0u8; 8192]);
    loop {
        if let Some(p) = acc.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&acc[..p]).to_string();
            let len = head
                .lines()
                .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap()))
                .unwrap_or(0);
            if acc.len() >= p + 4 + len {
                return (head.lines().next().unwrap_or("").to_string(), acc[p + 4..].to_vec());
            }
        }
        match s.read(&mut buf) {
            Ok(0) | Err(_) => return (String::new(), Vec::new()),
            Ok(n) => acc.extend_from_slice(&buf[..n]),
        }
    }
}

/// Pin `key` Trusted, saved as `sub`.
fn pin(key: &rcgen::KeyPair, label: &str, sub: &str) -> String {
    PeerStore::transact(|store| {
        let mut p = FederationPeer::pin(label, sub, key.public_key_pem())?;
        p.trust = PeerTrust::Trusted;
        Ok::<_, String>((store.upsert(p), true))
    })
    .unwrap()
    .unwrap()
}

fn saved(fp: &str) -> String {
    PeerStore::load().unwrap().get(fp).unwrap().subdomain.clone()
}

/// The zone this server reads a label in, and the brand's other one (none in
/// a brand with one zone).
fn zones() -> (String, Option<String>) {
    let now = dial::peer_label_zone();
    let other = k2_core::hosts::BOX_NAME_ZONES.iter().find(|z| **z != now).map(|z| z.to_string());
    (now, other)
}

/// Run `f` on a server whose names are in k2.dev, then on one in k5.dev (a
/// brand that isn't ours, and brand k2, read labels in one zone whatever
/// the list says).
fn on_each_own_zone(f: impl Fn()) {
    let _clock = k2_core::test_env::EnvVar::set(k2_core::hosts::NOW_ENV, (k2_core::hosts::K2_DEV_TRUST_ENDS_UNIX - 1).to_string());
    let _no_override = k2_core::test_env::EnvVar::remove("K2_FEDERATION_INBOUND_BASE");
    let _air = k2_core::test_env::EnvVar::remove("K2_AIRGAP");
    k2_core::db::init_for_tests();
    if !k2_core::brand::IS_OURS {
        return f();
    }
    for own in ["k2.dev", "k5.dev"] {
        let _names = dial::hold_list_for_test(own, &["k2.dev", "k5.dev"]);
        if k2_core::brand::BRAND_ID == "k5" {
            assert_eq!(dial::peer_label_zone(), own, "the zone this pass is for");
        }
        f();
    }
}

/// The existing pairing: `newbox` alone is saved, its server has a name in
/// the other zone only and is not updated. The first call finds it, by its
/// key, and saves the host; the next one goes straight there; the peers
/// list and the saved connections show it.
#[test]
fn brand_rule_a_peer_saved_by_label_is_found_in_the_other_zone_by_its_key() {
    with_temp_home(|| {
        on_each_own_zone(|| {
            let net = Net::new();
            let (now, other) = zones();
            let key = new_key();
            let fp = pin(&key, "newbox", "newbox");
            let (dead, dead_hits) = refusing_tls();
            net.map(&format!("newbox.{now}"), dead);
            let (url, hits) = server(key, &fp, "200 OK");
            let Some(other) = other else {
                // One zone: nothing else is ever tried.
                let r = crate::federation_routes::handle_peer_roster(&fp);
                assert_eq!(r.status, "502 Bad Gateway", "{}", r.body);
                assert_eq!(saved(&fp), "newbox");
                return;
            };
            let host = format!("newbox.{other}");
            net.map(&host, url);
            let row = uuid::Uuid::new_v4().to_string();
            {
                let db = k2_core::db::shared();
                let c = db.lock();
                c.execute("INSERT OR IGNORE INTO projects (id, name, path) VALUES ('p-zone', 'demo', '/tmp/p-zone')", []).unwrap();
                c.execute(
                    "INSERT INTO workspace_remote_connections (id, source_project_id, remote_addr, host, agent, peer_fingerprint) VALUES (?1, 'p-zone', ?2, ?3, 'alice', ?4)",
                    rusqlite::params![row, format!("alice::newbox.{now}"), format!("newbox.{now}"), fp],
                )
                .unwrap();
            }

            let r = crate::federation_routes::handle_peer_roster(&fp);
            assert_eq!(r.status, "200 OK", "{}", r.body);
            assert_eq!(saved(&fp), host);
            assert_eq!((hits.recipient.load(Ordering::SeqCst), hits.roster.load(Ordering::SeqCst)), (1, 1));

            let before = dead_hits.load(Ordering::SeqCst);
            assert!(before >= 2, "the first host was looked at again before the other zone: {before}");
            assert_eq!(crate::federation_routes::handle_peer_roster(&fp).status, "200 OK");
            assert_eq!(dead_hits.load(Ordering::SeqCst), before, "later calls go to the saved host");
            assert_eq!(hits.recipient.load(Ordering::SeqCst), 1);

            let peers: serde_json::Value = serde_json::from_str(&crate::federation_routes::handle_peers().body).unwrap();
            let p = peers["peers"].as_array().unwrap().iter().find(|p| p["fingerprint"] == fp.as_str()).unwrap();
            assert_eq!(p["host"], host.as_str());
            let db = k2_core::db::shared();
            let got: String = db.lock().query_row("SELECT host FROM workspace_remote_connections WHERE id = ?1", [&row], |r| r.get(0)).unwrap();
            assert_eq!(got, host);
            // The next pass saves the same address for its own server.
            db.lock().execute("DELETE FROM workspace_remote_connections WHERE id = ?1", [&row]).unwrap();
            let kept = PeerStore::load().unwrap().get(&fp).unwrap().clone();
            assert_eq!((kept.trust, kept.base_url.as_str()), (PeerTrust::Trusted, ""));
            PeerStore::transact(|s| Ok::<_, String>((s.remove(&fp), true))).unwrap().unwrap();
        });
    });
}

/// Another server answers under the label in the other zone: refused, and
/// nothing is saved or sent there.
#[test]
fn another_key_in_the_other_zone_is_refused_and_nothing_is_saved() {
    with_temp_home(|| {
        on_each_own_zone(|| {
            let Some(other) = zones().1 else { return };
            let net = Net::new();
            let fp = pin(&new_key(), "newbox", "newbox");
            let before = PeerStore::load().unwrap().get(&fp).unwrap().clone();
            let (url, hits) = server(new_key(), &fp, "200 OK");
            net.map(&format!("newbox.{other}"), url);
            let r = crate::federation_routes::handle_peer_roster(&fp);
            assert_eq!(r.status, "502 Bad Gateway", "{}", r.body);
            assert_eq!(PeerStore::load().unwrap().get(&fp).unwrap(), &before);
            assert_eq!(hits.recipient.load(Ordering::SeqCst), 1, "asked once for its key");
            assert_eq!(hits.roster.load(Ordering::SeqCst) + hits.inbound.load(Ordering::SeqCst), 0);
            PeerStore::transact(|s| Ok::<_, String>((s.remove(&fp), true))).unwrap().unwrap();
        });
    });
}

/// Nothing is tried in the other zone when the first host answers (a
/// refusal too), when two paired servers share the label, or when the label
/// is this server's own.
#[test]
fn an_answer_an_ambiguous_label_and_our_own_label_try_nothing() {
    with_temp_home(|| {
        on_each_own_zone(|| {
            let (now, Some(other)) = zones() else { return };
            let key = new_key();
            let fp = pin(&key, "newbox", "newbox");
            let (there, hits) = server(key.clone(), &fp, "200 OK");
            let tried = || hits.recipient.load(Ordering::SeqCst) + hits.roster.load(Ordering::SeqCst);
            {
                let net = Net::new();
                net.map(&format!("newbox.{other}"), there.clone());
                let (refuses, _) = server(key.clone(), &fp, "403 Forbidden");
                net.map(&format!("newbox.{now}"), refuses);
                assert_eq!(crate::federation_routes::handle_peer_roster(&fp).status, "502 Bad Gateway");
                assert_eq!((tried(), saved(&fp).as_str()), (0, "newbox"), "an authentication failure");
            }
            let net = Net::new();
            net.map(&format!("newbox.{other}"), there);
            let twin = pin(&new_key(), "twin", &format!("newbox.{other}"));
            assert_eq!(crate::federation_routes::handle_peer_roster(&fp).status, "502 Bad Gateway");
            assert_eq!((tried(), saved(&fp).as_str()), (0, "newbox"), "two servers under one label");
            PeerStore::transact(|s| Ok::<_, String>((s.remove(&twin), true))).unwrap().unwrap();

            let own = |name: &str| {
                k2_core::tunnel::config::save(&k2_core::tunnel::config::TunnelConfig { subdomain: name.into(), ..Default::default() }).unwrap()
            };
            own("newbox");
            assert_eq!(crate::federation_routes::handle_peer_roster(&fp).status, "502 Bad Gateway");
            assert_eq!((tried(), saved(&fp).as_str()), (0, "newbox"), "this server's own label");
            own("bob");

            // The control: the same setup without them is found.
            assert_eq!(crate::federation_routes::handle_peer_roster(&fp).status, "200 OK");
            assert_eq!(saved(&fp), format!("newbox.{other}"));
            PeerStore::transact(|s| Ok::<_, String>((s.remove(&fp), true))).unwrap().unwrap();
        });
    });
}

/// Each way this server dials a peer finds it: a message, the queue and the
/// connections picker.
#[test]
fn a_message_the_queue_and_the_picker_find_it_too() {
    with_temp_home(|| {
        // The picker asks on other threads.
        let _all_threads = dial::share_k2_dev_names_for_test();
        on_each_own_zone(|| {
            let (now, Some(other)) = zones() else { return };
            let host = format!("newbox.{other}");
            let key = new_key();
            let us = federation::identity::load_or_create().unwrap();
            let msg = || {
                use k2_core::awareness::{AgentAddress, AgentSignal, SignalKind, WorkspaceId};
                let at = |n: &str| AgentAddress::Agent { workspace: WorkspaceId("ws-a".into()), name: n.into() };
                federation::seal(&AgentSignal::new(at("bob"), at("alice"), SignalKind::Msg { text: "hi".into() }), &us, "newbox", 8).unwrap()
            };
            let run = |what: &str, call: &dyn Fn(&str, &Hits)| {
                let net = Net::new();
                let fp = pin(&key, "newbox", "newbox");
                let (url, hits) = server(key.clone(), &fp, "200 OK");
                net.map(&host, url);
                call(&fp, &hits);
                assert_eq!(saved(&fp), host, "{what}");
                PeerStore::transact(|s| Ok::<_, String>((s.remove(&fp), true))).unwrap().unwrap();
            };
            run("a message", &|fp, hits| {
                let sent = crate::federation_routes::post_with_retries(
                    &format!("https://newbox.{now}"),
                    &msg(),
                    &us,
                    fp,
                    Instant::now() + Duration::from_secs(20),
                );
                assert!(sent.is_ok(), "{sent:?}");
                assert_eq!(hits.inbound.load(Ordering::SeqCst), 1, "delivered once");
            });
            run("the queue", &|fp, hits| {
                use crate::federation_drain::{drain_peer, DrainOutcome};
                k2_core::federation::outbox::enqueue(fp, &msg()).unwrap();
                assert_eq!(drain_peer(fp), DrainOutcome::Drained { delivered: 1, dead_lettered: 0 });
                assert_eq!(hits.inbound.load(Ordering::SeqCst), 1);
            });
            // The picker's threads read the shared list (k2.dev), not this
            // thread's.
            if now == "k2.dev" {
                run("the picker", &|fp, _| {
                    let v = crate::federation_rosters::peer_rosters_body(Some(fp), Duration::from_secs(15)).expect("body");
                    let s = &v["servers"][0];
                    assert_eq!((s["status"].as_str(), s["host"].as_str()), (Some("ok"), Some(host.as_str())), "{v}");
                });
            }
        });
    });
}

/// A peer another call moved meanwhile is dialed there only where a dial is
/// allowed: not under air-gap, not in k2.dev once its trust has ended.
#[test]
fn a_peer_moved_meanwhile_is_used_only_where_it_may_be_dialed() {
    with_temp_home(|| {
        k2_core::db::init_for_tests();
        if !k2_core::brand::IS_OURS {
            return;
        }
        let ends = k2_core::hosts::K2_DEV_TRUST_ENDS_UNIX;
        let clock = |t: i64| k2_core::test_env::EnvVar::set(k2_core::hosts::NOW_ENV, t.to_string());
        let _no_override = k2_core::test_env::EnvVar::remove("K2_FEDERATION_INBOUND_BASE");
        let _online = k2_core::test_env::EnvVar::set(k2_core::airgap::ENV_VAR, "0");
        let _before = clock(ends - 1);
        let fp = pin(&new_key(), "newbox", "newbox.k2.dev");
        let look = || find(&fp, "https://newbox.k5.dev", Duration::from_secs(5)).map(|p| p.subdomain);
        assert_eq!(look().as_deref(), Some("newbox.k2.dev"), "moved meanwhile");
        {
            let _after = clock(ends);
            assert_eq!(look(), None, "k2.dev's trust has ended");
        }
        let _air = k2_core::test_env::EnvVar::set(k2_core::airgap::ENV_VAR, "1");
        assert_eq!(look(), None, "air-gap");
    });
}

/// Calls at the same time share one look, and a look that found nothing is
/// not repeated until its time is over or the peer store changes. The first
/// host is still dialed by every call.
#[test]
fn one_look_at_a_time_and_nothing_found_is_remembered_until_the_store_changes() {
    with_temp_home(|| {
        let _all_threads = dial::share_k2_dev_names_for_test();
        on_each_own_zone(|| {
            let (now, Some(other)) = zones() else { return };
            let failed = format!("https://newbox.{now}");
            let ask = |fp: &str| find(fp, &failed, Duration::from_secs(8)).map(|p| p.subdomain);
            {
                // Another server's key there: nothing is found.
                let net = Net::new();
                let fp = pin(&new_key(), "newbox", "newbox");
                let (url, hits) = server(new_key(), &fp, "200 OK");
                net.map(&format!("newbox.{other}"), url);
                let asked = || hits.recipient.load(Ordering::SeqCst);
                assert_eq!((ask(&fp), ask(&fp), asked()), (None, None, 1), "remembered");
                // The first host is back: the call reaches it at once.
                let (first, first_hits) = server(new_key(), &fp, "200 OK");
                net.map(&format!("newbox.{now}"), first);
                assert_eq!(crate::federation_routes::handle_peer_roster(&fp).status, "200 OK");
                assert_eq!((first_hits.roster.load(Ordering::SeqCst), asked()), (1, 1));
                net.map(&format!("newbox.{now}"), "http://127.0.0.1:9".into());
                // Any change of the store ends the memory.
                let another = pin(&new_key(), "carol", "carol");
                assert_eq!((ask(&fp), asked()), (None, 2), "asked again");
                PeerStore::transact(|s| Ok::<_, String>((s.remove(&fp) && s.remove(&another), true))).unwrap().unwrap();
            }
            // Its threads read the shared list (k2.dev), not this thread's.
            if now != "k2.dev" {
                return;
            }
            let net = Net::new();
            let key = new_key();
            let fp = pin(&key, "newbox", "newbox");
            let (url, hits) = server(key, &fp, "200 OK");
            net.map(&format!("newbox.{other}"), url);
            let gate = std::sync::Barrier::new(6);
            let found: Vec<_> = std::thread::scope(|s| {
                let calls: Vec<_> = (0..6).map(|_| s.spawn(|| { gate.wait(); find(&fp, &failed, Duration::from_secs(8)).map(|p| p.subdomain) })).collect();
                calls.into_iter().map(|c| c.join().unwrap()).collect()
            });
            assert_eq!(found, vec![Some(format!("newbox.{other}")); 6], "every call gets the result");
            assert_eq!(hits.recipient.load(Ordering::SeqCst), 1, "one look");
            PeerStore::transact(|s| Ok::<_, String>((s.remove(&fp), true))).unwrap().unwrap();
        });
    });
}

/// A pairing gives the full name, and a label an older app sends never
/// replaces the full name the other server gave.
#[test]
fn brand_rule_a_pairing_gives_and_keeps_the_full_name() {
    use crate::federation_routes::{handle_pair_v2_init, handle_pair_v2_reveal};
    use k2_core::federation::pairing_v2;
    with_temp_home(|| {
        on_each_own_zone(|| {
            let _own = dial::read_own_config_for_test();
            k2_core::tunnel::config::save(&k2_core::tunnel::config::TunnelConfig {
                subdomain: "alice".into(),
                token: "test-token".into(),
                ..Default::default()
            })
            .unwrap();
            let (now, other) = zones();
            let theirs = other.unwrap_or_else(|| now.clone());
            for body in ["{}", r#"{"subdomain":"alice"}"#] {
                let r = handle_pair_v2_init(body.as_bytes());
                assert_eq!(r.status, "200 OK", "{}", r.body);
                let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
                assert_eq!(v["offer"]["subdomain"], format!("alice.{now}").as_str(), "{body}");
            }
            let r = handle_pair_v2_init(b"{}");
            let offer: pairing_v2::Offer =
                serde_json::from_value(serde_json::from_str::<serde_json::Value>(&r.body).unwrap()["offer"].clone()).unwrap();
            let key = new_key();
            let answer = pairing_v2::respond(
                &mut PeerStore::default(),
                &offer,
                &key.public_key_pem(),
                "newbox",
                &format!("newbox.{theirs}"),
                "",
                chrono::Utc::now(),
            )
            .unwrap();
            let fp = answer.fingerprint.clone();
            let r = handle_pair_v2_reveal(serde_json::json!({ "answer": answer, "peer_subdomain": "newbox" }).to_string().as_bytes());
            assert_eq!(r.status, "200 OK", "{}", r.body);
            let row = PeerStore::load().unwrap().get(&fp).unwrap().clone();
            assert_eq!(federation::resolve_peer_base_url(&row.subdomain, &row.base_url), format!("https://newbox.{theirs}"));
        });
    });
}
