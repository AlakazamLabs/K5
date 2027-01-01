//! `/cli/look-back*` through the real dispatcher: each login gets its own,
//! nobody gets another's, and whoever is no person is refused before anything
//! is read.

use std::io::{Read, Write};
use std::time::Duration;

use k2_core::connect_users::{self, Role};
use k2_core::overlay::{store::doc_meta_test, OverlayDoc, PostAuthor};
use k2_daemon::test_harness;
use rusqlite::params;
use serde_json::{json, Value as J};

use crate::homes_sync_integration::{app_pass, futures_block, http, ok, passport, seed_workspace, with_temp_home, OWNER_TOKEN};

const YEAR: &str = "year=2026&tz=America/Los_Angeles";
/// Days inside that year, whenever this runs: the logins are made, and later they write.
const MADE: &str = "2026-10-01T00:00:00Z";
const WROTE: i64 = 1_795_176_000; // 2026-11-20T12:00:00Z

fn person(name: &str, role: Role) -> String {
    connect_users::add_user(name, "password123").expect("add");
    connect_users::set_role(name, role).expect("role");
    let path = connect_users::store_path();
    let mut all: J = serde_json::from_slice(&std::fs::read(&path).expect("logins")).expect("json");
    let mine = all["users"].as_array_mut().expect("users").iter_mut().find(|u| u["username"] == name).expect("the login");
    mine["created_at"] = json!(MADE);
    std::fs::write(&path, all.to_string()).expect("logins");
    connect_users::create_session(name)
}

fn wrote(who: &str, conv: &str, first: i64, n: i64) {
    let docs: Vec<OverlayDoc> = (0..n)
        .map(|_| {
            let mut d = OverlayDoc::text(uuid::Uuid::new_v4().to_string(), who.into(), "x".into(), "private words".into(), "compose");
            d.author = Some(PostAuthor::user(who));
            d.created_at = WROTE;
            d
        })
        .collect();
    doc_meta_test::write_lines(conv, first, &docs, true).expect("lines");
}

/// The head of an answer, lower case.
fn head(port: u16, path: &str) -> String {
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).expect("connect");
    s.set_read_timeout(Some(Duration::from_secs(20))).expect("timeout");
    write!(s, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n").expect("write");
    let mut raw = String::new();
    s.read_to_string(&mut raw).expect("read");
    raw.split("\r\n\r\n").next().expect("a head").to_ascii_lowercase()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_look_back_is_the_askers_own_and_nobody_elses() {
    with_temp_home(|home| {
        k2_core::db::init_for_tests();
        let d = futures_block(test_harness::start(OWNER_TOKEN));
        let port = d.port;
        let ws = seed_workspace(home, "lbroom");
        let conv = format!("lb-{ws}");
        k2_core::db::shared()
            .lock()
            .execute("INSERT INTO overlay_conversations (conversation_id, project_id, kind) VALUES (?1, ?2, 'thread')", params![conv, ws])
            .expect("conversation");
        let (ada, bo, vc) = (person("lbada", Role::Owner), person("lbbo", Role::Member), person("lbvc", Role::VoiceChat));
        wrote("lbbo", &conv, 1, 7);
        wrote("lbada", &conv, 8, 5);

        // A count somebody had a moment ago: the server says when to ask again.
        let get = |token: &str, more: &str| loop {
            let r = http(port, "GET", &format!("/cli/look-back?token={token}&{YEAR}{more}"), None);
            if r.status != 503 {
                return r;
            }
            let wait = r.json()["error"]["retryAfter"].as_u64().expect("when to ask again");
            assert!((1..=10).contains(&wait), "{}", r.body);
            std::thread::sleep(Duration::from_secs(wait));
        };
        let choice = |token: &str| ok(port, "GET", &format!("/cli/look-back/choice?token={token}&year=2026"), None)["choice"].clone();

        // Each their own; the Owner no more than that, whoever they name.
        for (token, n) in [(&ada, 5), (&bo, 7)] {
            for more in ["", "&login=lbbo", "&username=lbbo", "&user=lbada", "&person=lbbo"] {
                let r = get(token, more);
                assert_eq!(r.status, 200, "{}", r.body);
                assert_eq!(r.json()["scenes"]["you"]["messages"], n, "{more}: {}", r.body);
                for secret in ["lbada", "lbbo", "private words", "/ws/"] {
                    assert!(!r.body.contains(secret), "{secret} in {}", r.body);
                }
            }
        }
        // The numbers go over every agent here because every one of these logins
        // sees them all. When that differs by login, the count has to as well.
        let seen = |token: &str| {
            let v = ok(port, "GET", &format!("/cli/projects/list?token={token}"), None);
            let mut ids: Vec<String> = v.as_array().expect("list").iter().map(|p| p["id"].as_str().expect("id").to_string()).collect();
            ids.sort();
            ids
        };
        assert!(seen(&ada).contains(&ws));
        assert_eq!(seen(&bo), seen(&ada));

        // Usage is an Admin's to see, so its scenes are too.
        for scene in ["night", "together", "talk"] {
            assert_eq!(get(&bo, "").json()["scenes"][scene]["state"], "withheld", "{scene}");
        }
        assert_eq!(get(&ada, "").json()["scenes"]["night"]["state"], "none");
        // The owner token names no person here.
        assert_eq!(get(OWNER_TOKEN, "").json()["who"], "not_linked");
        assert_eq!(ok(port, "GET", &format!("/cli/look-back/choice?token={OWNER_TOKEN}&year=2026"), None)["who"], "not_linked");

        // The choice: one per person, and it survives being read by another.
        let set = |token: &str, body: &str| http(port, "POST", &format!("/cli/look-back/choice?token={token}"), Some(body));
        assert_eq!((choice(&ada), choice(&bo)), (J::Null, J::Null));
        assert_eq!(set(&ada, r#"{"year":2026,"choice":"declined"}"#).json()["choice"], "declined");
        assert_eq!((choice(&ada), choice(&bo)), (json!("declined"), J::Null));
        assert_eq!(set(&bo, r#"{"year":2026,"choice":"seen","login":"lbada"}"#).json()["choice"], "seen");
        assert_eq!((choice(&ada), choice(&bo)), (json!("declined"), json!("seen")));

        for (body, code) in [(r#"{"year":2026,"choice":"maybe"}"#, "bad_choice"), (r#"{"year":2025,"choice":"seen"}"#, "bad_year"), ("no", "bad_year")] {
            let r = set(&ada, body);
            assert_eq!((r.status, r.code().as_str()), (400, code), "{body}");
        }
        assert_eq!(set(&ada, &format!(r#"{{"year":2026,"choice":"seen","x":"{}"}}"#, "x".repeat(2000))).status, 413);
        assert_eq!(choice(&ada), json!("declined"), "a refused body changes nothing");
        assert_eq!(http(port, "POST", &format!("/cli/look-back?token={ada}&{YEAR}"), Some("{}")).status, 405);
        for (query, code) in [("year=2026", "bad_tz"), ("year=2026&tz=Mars", "bad_tz"), ("year=1999&tz=UTC", "bad_year"), ("tz=UTC", "bad_year")] {
            let r = http(port, "GET", &format!("/cli/look-back?token={ada}&{query}"), None);
            assert_eq!((r.status, r.code().as_str()), (400, code), "{query}");
        }

        // Kept by nobody on the way.
        for path in [format!("/cli/look-back?token={ada}&{YEAR}"), format!("/cli/look-back/choice?token={ada}&year=2026")] {
            let head = head(port, &path);
            assert!(head.contains("\r\ncache-control: no-store"), "{path}: {head}");
        }

        // Many at once: whoever isn't counted for is told so, nobody hangs, and
        // the other login's answer is still there afterwards.
        let zones = ["UTC", "Asia/Tokyo", "Europe/Berlin", "Asia/Kathmandu", "Pacific/Auckland", "America/Lima"];
        let statuses: Vec<u16> = std::thread::scope(|s| {
            let asks: Vec<_> = zones
                .iter()
                .map(|tz| format!("/cli/look-back?token={bo}&year=2026&tz={tz}"))
                .map(|path| s.spawn(move || http(port, "GET", &path, None).status))
                .collect();
            asks.into_iter().map(|a| a.join().expect("asked")).collect()
        });
        assert!(statuses.iter().all(|s| matches!(s, 200 | 503)) && statuses.contains(&503), "{statuses:?}");
        assert_eq!(get(&ada, "").status, 200);

        // Nobody who is no person, and no Voice & Chat only login.
        let agent = passport(&ws);
        let pass = app_pass(port, "lbguest", "lbroom");
        let long = format!(r#"{{"year":2026,"choice":"seen","x":"{}"}}"#, "x".repeat(2000));
        for (who, token) in [
            ("voice", vc.as_str()),
            ("agent", agent.as_str()),
            ("app pass", pass.as_str()),
            ("api key", "k2sk_notarealkey"),
            ("junk", "nope"),
            ("none", ""),
        ] {
            for r in [
                get(token, ""),
                http(port, "GET", &format!("/cli/look-back/choice?token={token}&year=2026"), None),
                set(token, r#"{"year":2026,"choice":"seen"}"#),
                set(token, &long),
            ] {
                assert_eq!(r.status, 403, "{who}: {}", r.body);
                assert!(!r.body.contains("scenes") && !r.body.contains("\"choice\""), "{who}: {}", r.body);
            }
        }
    });
}
