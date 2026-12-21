//! What is recorded, and above all what is not: content never reaches a
//! row, a read or a failed request writes none, and a database that can't
//! be written keeps the rows for the next try.

use super::*;
use serde_json::json;

fn names(path: &str, body: &str) -> Names {
    let mut n = Names::default();
    n.add_body(path, body.as_bytes());
    n
}

fn target(path: &str, body: Value) -> String {
    names(path, &body.to_string()).target()
}

#[test]
fn only_changes_are_recorded() {
    for (method, path, want) in [
        ("POST", "/cli/workspace/set", true),
        ("post", "/cli/done", true),
        ("POST", "/cli/some/route/added/later", true),
        ("GET", "/cli/workspace/set", false),
        ("POST", "/cli/db/query", false),
        ("POST", "/cli/agent-activity", false),
        ("POST", "/hook/complete", false),
        ("POST", "/v1/sandbox", false),
    ] {
        assert_eq!(records(method, path), want, "{method} {path}");
    }
}

/// The list is searched as a sorted one, and every route on it exists.
#[test]
fn the_list_of_reads_is_sorted_and_real() {
    let src = include_str!("agent_activity.rs");
    let list = src.split_once("const READS: &[&str] = &[").expect("the list").1.split_once("];").expect("its end").0;
    let reads: Vec<&str> = list.lines().filter_map(|l| l.trim().strip_prefix('"')?.strip_suffix("\",")).collect();
    assert!(reads.len() > 50, "{}", reads.len());
    let mut sorted = reads.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(reads, sorted);
    let policy: String = std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/src/routes/policy"))
        .expect("policy tables")
        .map(|f| std::fs::read_to_string(f.expect("entry").path()).expect("a policy table"))
        .collect();
    for r in reads {
        assert!(reads_path(r), "{r} is not found by the search");
        assert!(policy.contains(&format!("\"/cli/{r}\"")), "/cli/{r} is no route any more");
    }
}

fn reads_path(p: &str) -> bool {
    reads(&format!("/cli/{p}"))
}

#[test]
fn an_answer_says_whether_anything_changed() {
    for body in ["", "done", "[]", "{}", r#"{"ok":true}"#, r#"{"success":true,"event":"task.done"}"#, r#"{"error":null}"#] {
        assert_eq!(outcome("200 OK", body), Some(String::new()), "{body}");
    }
    for (status, body) in [
        ("403 Forbidden", "{}"),
        ("500 Internal Server Error", r#"{"ok":true}"#),
        ("304 Not Modified", ""),
        ("200 OK", r#"{"ok":false}"#),
        ("200 OK", r#"{"success":false}"#),
        ("200 OK", r#"{"error":"no"}"#),
        ("200 OK", r#"{"ok":true,"changed":false}"#),
        ("200 OK", r#"{"ok":true,"held":true}"#),
        ("202 Accepted", r#"{"status":"held","error":{"code":"held"}}"#),
        ("200 OK", r#"{"ok":true,"dryRun":true}"#),
    ] {
        assert_eq!(outcome(status, body), None, "{status} {body}");
    }
    for (body, id) in [
        (r#"{"ok":true,"deliveryId":"m_1","id":"x"}"#, "m_1"),
        (r#"{"job":{"id":"j1","state":"queued"}}"#, "j1"),
        (r#"{"ok":true,"job":"nightly","run":"r1"}"#, "r1"),
        (r#"{"ok":true,"id":"two words"}"#, ""),
    ] {
        assert_eq!(outcome("200 OK", body), Some(id.to_string()), "{body}");
    }
}

#[test]
fn a_verb_is_the_route_in_words() {
    assert_eq!(verb("/cli/workspace/set", ""), "workspace set");
    assert_eq!(verb("/cli/workspace/msg", ""), "msg");
    assert_eq!(verb("/cli/connections", "add"), "connections add");
    assert_eq!(verb("/cli/heartbeat/remove", "remove"), "heartbeat remove");
    assert_eq!(verb("/cli/connections", "my secret words"), "connections", "an action is one plain word");
}

#[test]
fn a_target_is_a_name() {
    assert_eq!(target("/cli/workspace/msg", json!({"target": "ops", "text": "hello"})), "ops");
    assert_eq!(target("/cli/fs/rename", json!({"path": "/srv/a b/c.md", "id": 7})), "/srv/a b/c.md");
    assert_eq!(target("/cli/mail/send", json!({"to": ["a@x.y", "b@x.y"], "subject": "S"})), "a@x.y +1");
    assert_eq!(target("/cli/workspace/set", json!({"project": "/srv/ws", "fields": {"default_model": "m", "api_policy": "p"}})), "api_policy, default_model");
    assert_eq!(target("/cli/settings/update", json!({"terminal": {"ptyd": "on"}})), "terminal");
    let form = names("/cli/workspace/msg", "target=ops%2Frev&text=hello+there");
    assert_eq!(form.target(), "ops/rev");
    let long = format!("/srv/{}/end.md", "d".repeat(300));
    let t = target("/cli/fs/rename", json!({ "path": long }));
    assert_eq!(t.chars().count(), MAX_NAME);
    assert!(t.starts_with('…') && t.ends_with("/end.md"), "{t}");
}

/// A query is on the list when it saved something, and never what it said.
#[tokio::test(flavor = "multi_thread")]
async fn a_query_is_a_change_only_once_it_saved_something() {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("listen");
    let _client = tokio::net::TcpStream::connect(l.local_addr().expect("addr")).await.expect("connect");
    let (stream, _) = l.accept().await.expect("accept");
    let path = k2_sql::db_query::ROUTE;
    assert!(records("POST", path) && verb(path, "") == "db query");
    for saved in [false, true] {
        let kept = scope(async {
            let names = names(path, r#"{"db":"jobs","sql":"UPDATE t SET a = 'MARKER-9f1c'","params":["MARKER-9f1c"],"write":true}"#);
            CURRENT.with(|c| *c.borrow_mut() = Some(Noted { path: path.to_string(), who: acting(RIGHTS_OWN, "ada"), names }));
            crate::sql::query_door::run(&stream, move || {
                if saved {
                    k2_sql::db_query::client::note_saved();
                }
            })
            .await
            .expect("ran");
            CURRENT.with(|c| c.borrow_mut().take()).map(|n| n.names.settled(path))
        })
        .await;
        assert_eq!(kept.is_some(), saved);
        if let Some(n) = kept {
            assert_eq!(n.target(), "jobs");
            assert!(!format!("{n:?}").contains("MARKER"), "{n:?}");
        }
    }
}

/// One whose COMMIT got no answer may have saved its change: it is on the
/// list, said so. Whoever left: a saved change is never missing from it.
#[tokio::test(flavor = "multi_thread")]
async fn a_query_that_saved_or_may_have_is_listed_whoever_left() {
    let path = k2_sql::db_query::ROUTE;
    for (gone, maybe, session) in [(false, true, "s-maybe"), (true, true, "s-maybe-gone"), (true, false, "s-saved-gone")] {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("listen");
        let client = tokio::net::TcpStream::connect(l.local_addr().expect("addr")).await.expect("connect");
        let (stream, _) = l.accept().await.expect("accept");
        let _client = (!gone).then_some(client);
        scope(async {
            let names = names(path, r#"{"db":"jobs","sql":"UPDATE t SET a = 'MARKER-9f1c'","write":true}"#);
            CURRENT.with(|c| *c.borrow_mut() = Some(Noted { path: path.to_string(), who: Acting { session_id: session.into(), ..acting(RIGHTS_OWN, "ada") }, names }));
            crate::sql::query_door::run(&stream, move || {
                if maybe {
                    k2_sql::db_query::client::note_maybe_saved();
                } else {
                    k2_sql::db_query::client::note_saved();
                }
            })
            .await
            .expect("ran");
            if maybe {
                assert!(CURRENT.with(|c| c.borrow().is_none()), "its row is made at the door, whatever the answer says");
            } else {
                answered("200 OK", r#"{"ok":true}"#);
            }
        })
        .await;
        let rows: Vec<Row> = WAITING.lock().unwrap_or_else(|p| p.into_inner()).iter().filter(|w| w.who.session_id == session).filter_map(built).collect();
        let what = if maybe { "db query (may be saved or not)".to_string() } else { "db query".to_string() };
        assert_eq!(rows.iter().map(|r| (r.what.clone(), r.target.clone())).collect::<Vec<_>>(), [(what, "jobs".to_string())], "{session}");
        assert!(!format!("{rows:?}").contains("MARKER"), "{rows:?}");
    }
}

/// The rule of this record: names, never content. One marker in every key a
/// request may put content under, as a form, as JSON and nested.
#[test]
fn no_content_is_ever_kept() {
    const MARK: &str = "MARKER-9f1c";
    let content = [
        "text", "message", "body", "content", "value", "values", "secret", "password", "pass", "token", "key", "code", "title", "subject",
        "summary", "why", "note", "notes", "description", "reason", "label", "url", "link", "prompt", "command", "argv", "env", "data", "html",
        "sql", "query", "params", "blocked", "instructions", "options", "answer", "reply", "comment", "status", "paths", "persona",
    ];
    for key in content {
        for path in ["/cli/workspace/msg", "/cli/vault/set", "/cli/fs/write", "/cli/settings/update", "/cli/workspace/set"] {
            let bodies = [
                json!({ key: MARK }).to_string(),
                json!({ key: { "name": MARK, key: MARK } }).to_string(),
                json!({ "fields": { key: MARK }, "name": "ok" }).to_string(),
                format!("{key}={MARK}&name=ok"),
            ];
            for body in bodies {
                let n = names(path, &body);
                assert!(!format!("{n:?}").contains(MARK), "{path} {body}: {n:?}");
            }
        }
        assert!(!NAME_KEYS.contains(&key), "{key} can hold content");
    }
    // Words sent under a name that takes one word.
    let n = names("/cli/workspace/msg", &json!({"target": "please read this MARKER-9f1c now", "id": "line\nMARKER-9f1c"}).to_string());
    assert_eq!(n.target(), "");
}

fn acting(rights: &'static str, agent: &str) -> Acting {
    Acting { workspace_id: "ws-unit".into(), session_id: "s-unit".into(), agent: agent.into(), rights, proof: PROOF_PASSPORT }
}

/// The rows `f` leaves waiting (other tests of this process may add theirs).
fn rows_of(session: &str, f: impl FnOnce()) -> Vec<Row> {
    f();
    let g = WAITING.lock().unwrap_or_else(|p| p.into_inner());
    g.iter().filter(|w| w.who.session_id == session).filter_map(built).collect()
}

#[test]
fn done_for_another_agent_names_both() {
    let who = |s: &str| Acting { session_id: s.into(), ..acting(RIGHTS_OWNER, "sales") };
    let n = |agent: &str| names("/cli/done", &json!({ "agent": agent }).to_string());
    let r = rows_of("s-for", || finish("/cli/done", who("s-for"), n("ops"), "200 OK", r#"{"success":true}"#));
    assert_eq!((r[0].what.as_str(), r[0].target.as_str(), r[0].acted_for.as_str(), r[0].rights.as_str()), ("done", "", "ops", "owner"), "the agent it acts for is not its target too");
    let r = rows_of("s-own", || finish("/cli/done", who("s-own"), n("sales"), "200 OK", "{}"));
    assert_eq!((r[0].target.as_str(), r[0].acted_for.as_str()), ("", ""));
    let r = rows_of("s-no", || finish("/cli/done", who("s-no"), n("ops"), "403 Forbidden", "{}"));
    assert_eq!(r, []);
}

/// The vault's own record has the agent; only where it says `owner` is a
/// row written here.
#[test]
fn a_vault_use_is_left_to_the_vault_s_record() {
    let p = HashMap::new();
    assert!(cell_names("POST", "/cli/vault/set", &p, b"{}").is_none());
    assert!(cell_names("POST", "/cli/workspace/set", &p, b"{}").is_some());
    assert!(cell_names("GET", "/cli/workspace/set", &p, b"{}").is_none());
}

/// What a request pays, by hand: `cargo test -p k2-daemon --release --lib
/// agent_activity::tests::measure -- --ignored --nocapture`.
#[tokio::test]
#[ignore = "a measurement, run by hand"]
async fn measure_what_a_request_pays() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let sid = k2_core::session::SessionId::new();
    let passport = crate::session_token::mint_session_token(
        &sid,
        &sid.to_string(),
        crate::session_token::HookPrincipal { workspace_uuid: "ws-m".into(), agent_address: "sales".into() },
        crate::session_token::CredMode::ApiKey,
        crate::session_token::Provider::Anthropic,
    );
    let owner = "o".repeat(43);
    let head = format!("POST /cli/workspace/msg HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {passport}\r\nContent-Length: 400\r\n\r\n");
    let small = json!({"target": "ops", "text": "x".repeat(400), "wake": true}).to_string();
    let big = json!({"path": "/srv/ws/a.md", "content": "line of text\n".repeat(80_000)}).to_string();
    let answer = json!({"ok": true, "deliveryId": "m_0123456789abcdef", "state": "typed_in", "hint": "h".repeat(200)}).to_string();
    scope(async {
        for (what, method, query, body) in [
            ("a read (GET)", "GET", format!("token={passport}"), ""),
            ("the owner's own change, no header", "POST", format!("token={owner}"), small.as_str()),
            ("an agent's change, 0.5 KB", "POST", format!("token={passport}"), small.as_str()),
            ("an agent's change, 1 MB body", "POST", format!("token={passport}"), big.as_str()),
        ] {
            let n = if body.len() > 100_000 { 200 } else { 5_000 };
            let t = std::time::Instant::now();
            for _ in 0..n {
                reset();
                note_tcp(method, "/cli/workspace/msg", &query, &head, &owner, true);
                note_body(body.as_bytes());
                answered("200 OK", &answer);
            }
            let each = t.elapsed() / n;
            let waiting = std::mem::take(&mut *WAITING.lock().expect("rows"));
            println!("MEASURE {what}: {each:?} a request, {} rows", waiting.len());
            assert_eq!(waiting.len(), if what.starts_with("an agent") { n as usize } else { 0 });
        }
    })
    .await;
}

/// A switch's value is kept as on or off, and only for one switch; no other
/// value is ever copied.
#[test]
fn a_switch_keeps_on_or_off_and_nothing_else() {
    let set = "/cli/workspace/set";
    let v = |body: Value| names(set, &body.to_string()).switch_value();
    assert_eq!(v(json!({"project": "p", "fields": {"agent_enabled": false}})), "false");
    assert_eq!(v(json!({"project": "p", "fields": {"pinned": 1}})), "true");
    assert_eq!(v(json!({"project": "p", "fields": {"heartbeat_enabled": "0"}})), "false");
    assert_eq!(v(json!({"project": "p", "fields": {"default_model": "true"}})), "", "not a switch");
    assert_eq!(v(json!({"project": "p", "fields": {"agent_enabled": false, "pinned": true}})), "", "one switch only");
    assert_eq!(v(json!({"project": "p", "fields": {"agent_enabled": "maybe"}})), "");
    assert_eq!(names("/cli/settings/update", &json!({"phonePushEnabled": true}).to_string()).switch_value(), "true");
    let secret = names("/cli/settings/update", &json!({"apiKeyEnabled": "sk-SECRET-77", "x": {"k": "sk-SECRET-77"}}).to_string());
    assert_eq!(secret.switch_value(), "");
    assert!(!format!("{secret:?}").contains("SECRET"), "no value is kept: {secret:?}");
    let mut form = Names::default();
    form.add_params(set, [("field".to_string(), "agent_enabled".to_string()), ("value".to_string(), "0".to_string())].iter().map(|(k, v)| (k, v)));
    assert_eq!(form.switch_value(), "false", "field and value in a query");
    let r = rows_of("s-switch", || finish(set, Acting { session_id: "s-switch".into(), ..acting(RIGHTS_OWN, "sales") }, names(set, &json!({"project": "p", "fields": {"agent_enabled": false}}).to_string()), "200 OK", "{}"));
    assert_eq!((r[0].target.as_str(), r[0].value.as_str()), ("agent_enabled", "false"));
}

/// A name never keeps a credential: a URL's or a DSN's login and query are
/// cut off, and a name shaped like a token is left out, in every field.
#[test]
fn a_name_never_holds_a_credential() {
    let t = |key: &str, v: &str| {
        let mut m = serde_json::Map::new();
        m.insert(key.to_string(), Value::String(v.to_string()));
        target("/cli/publish/subdomain/claim", Value::Object(m))
    };
    assert_eq!(t("target", "https://ada:pw-77@h.example/p/q?token=abc&x=1#frag"), "https://h.example/p/q");
    assert_eq!(t("db", "postgres://admin:hunter2@db.internal:5432/app?sslmode=require"), "postgres://db.internal:5432/app");
    assert_eq!(t("host", "admin:hunter2@db.internal"), "db.internal");
    assert_eq!(t("file", "report.pdf?X-Amz-Signature=abc123"), "report.pdf");
    assert_eq!(t("to", "alice@example.com"), "alice@example.com", "an email address stays");
    for token in ["ghp_0123456789abcdefghijklmnopqrstuvwxyzAB", "sk-ant-api03-abcdefghijklmnop0123456789", "k2skn_0123456789abcdefghijklmnopqrstuvwxyzABCDEFG", "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.c2lnbmF0dXJlLXRleHQ"] {
        assert_eq!(t("id", token), "", "{token}");
    }
    // The agent it acts for and the ref an answer names go through the same.
    let who = Acting { session_id: "s-cred".into(), ..acting(RIGHTS_OWNER, "sales") };
    let n = names("/cli/done", &json!({ "agent": "https://u:p@ops.example/x?k=v" }).to_string());
    let r = rows_of("s-cred", || finish("/cli/done", who, n, "200 OK", r#"{"ok":true,"id":"https://u:p@h.example/r?token=t"}"#));
    assert_eq!((r[0].acted_for.as_str(), r[0].reference.as_str()), ("https://ops.example/x", "https://h.example/r"));
}

/// Every route that sets settings or configuration keeps the keys only.
#[test]
fn a_configuration_route_keeps_keys_only() {
    for path in ["/cli/app/config", "/cli/mail/config/set", "/cli/compliance/settings", "/cli/app/resources/settings", "/cli/compute/share/settings/set"] {
        let got = target(path, json!({"app": "shop", "DATABASE_URL": "postgres://u:hunter2@h/db", "path": "/srv/secret-value"}));
        assert_eq!(got, "DATABASE_URL, path", "{path}");
    }
}

/// A body is kept for the writer and read there; a long one is not read, and
/// a long value is skipped without a copy.
#[test]
fn a_body_is_read_by_the_writer_and_only_a_short_one() {
    let path = "/cli/workspace/msg";
    let mut n = Names::default();
    n.hold_body(path, json!({"target": "ops"}).to_string().as_bytes());
    assert_eq!(n.target(), "", "nothing read on the request");
    assert_eq!(n.settled(path).target(), "ops", "the writer reads it");
    let mut big = Names::default();
    big.hold_body(path, json!({"target": "ops", "text": "x".repeat(MAX_BODY)}).to_string().as_bytes());
    assert_eq!((big.pending.is_none(), big.settled(path).target()), (true, String::new()), "over the cap: not kept, not read");
    assert_eq!(names(path, &json!({"target": "y".repeat(MAX_SCALAR + 1)}).to_string()).target(), "");
    assert_eq!(names(path, &json!({"to": ["ops", {"deep": "x".repeat(10_000)}, "qa"]}).to_string()).target(), "ops +2");
}

/// A prune never runs while the server starts, then once an hour; a write
/// that keeps failing is tried less often.
#[test]
fn a_prune_waits_after_a_start_and_a_failing_write_backs_off() {
    let m = |n: u64| Duration::from_secs(60 * n);
    assert!(!prune_due(Duration::ZERO, None), "not at a start");
    assert!(!prune_due(m(9), None));
    assert!(prune_due(m(10), None));
    assert!(!prune_due(m(30), Some(m(20))));
    assert!(prune_due(m(90), Some(m(60))));
    assert_eq!((flush_wait(1), flush_wait(3), flush_wait(30)), (Duration::from_secs(2), Duration::from_secs(8), FLUSH_BACKOFF_MAX));
}

/// Every URL in a name loses its login, a password with `/` in it too; every
/// query and fragment goes, with no scheme too.
#[test]
fn every_url_in_a_name_loses_its_secrets() {
    for (s, want) in [
        ("cb?token=SECRET-1&next=https://x.example", "cb"),
        ("https://proxy.example/fetch/https://u:SECRET-2@inner.example/p", "https://proxy.example/fetch/https://inner.example/p"),
        ("https://user:p/w-SECRET-3@host.example/db", "https://host.example/db"),
        ("file.txt#SECRET-4", "file.txt"),
        ("file.txt?SECRET-5", "file.txt"),
        ("a https://u:SECRET-6@h1.example b https://v:SECRET-7@h2.example/x", "a https://h1.example b https://h2.example/x"),
    ] {
        assert_eq!(without_secrets(s), want, "{s}");
    }
}

/// A value the vault knows is found before a name is cut to its length.
#[test]
fn a_long_secret_is_found_before_it_is_cut() {
    use k2_vault::{Actor, Kind, Namespace, PutRequest, Scope, SecretBytes, SecretStore};
    // In the vault, as every test of the process has it.
    let secret = format!("vaultvalue{}", "Z".repeat(130));
    let name = format!("LONG_{}", uuid::Uuid::new_v4().simple().to_string()[..10].to_ascii_uppercase());
    crate::vault::ensure_test_vault()
        .put(PutRequest::new(Namespace::User, Scope::server(), &name, Kind::ApiKey), SecretBytes::from_slice(secret.as_bytes()), &Actor::Owner)
        .expect("put");
    let who = Acting { session_id: "s-long".into(), ..acting(RIGHTS_OWN, "sales") };
    let n = names("/cli/x/make", &json!({"name": "ok"}).to_string());
    let r = rows_of("s-long", || finish("/cli/x/make", who, n, "200 OK", &json!({"ok": true, "id": secret}).to_string()));
    assert_eq!(r[0].reference, "", "{:?}", r[0]);
    assert!(!kept(&format!("https://h.example/{}?k={secret}", "p".repeat(130))).contains("ZZZ"));
}

/// No control character, terminal escape or invisible format character in a
/// name.
#[test]
fn a_name_is_plain_text() {
    let t = |v: &str| target("/cli/x/make", json!({ "name": v }));
    assert_eq!(t("\u{1b}[31mred\u{1b}[0m team"), "red team");
    assert_eq!(t("\u{1b}]0;title\u{7}name"), "name");
    assert_eq!(t("a\u{202e}b\u{2066}c\u{200b}d"), "abcd");
    assert_eq!(t("x\u{7}y\u{0}z\u{7f}"), "xyz");
    assert_eq!(kept("sid\u{1b}[2Kecar"), "sidecar", "a session's name the same");
}

/// When too much waits, a request's body and answer are not read at all, on
/// the request or later; a database that is down never holds them.
#[test]
fn too_much_waiting_drops_the_body_and_a_failed_write_lets_go() {
    let base = PENDING.load(Ordering::Relaxed);
    PENDING.store(MAX_PENDING, Ordering::Relaxed);
    let mut n = Names::default();
    n.hold_body("/cli/workspace/msg", json!({"target": "ops"}).to_string().as_bytes());
    assert_eq!((n.pending.is_none(), n.settled("/cli/workspace/msg").target()), (true, String::new()), "not kept, not read");
    let who = Acting { session_id: "s-full".into(), ..acting(RIGHTS_OWN, "sales") };
    finish("/cli/workspace/msg", who, n, "200 OK", r#"{"ok":true,"deliveryId":"m_1"}"#);
    {
        let g = WAITING.lock().unwrap_or_else(|p| p.into_inner());
        let w = g.iter().find(|w| w.who.session_id == "s-full").expect("waiting");
        assert_eq!(w.answer, Answer::Read(Some(String::new())), "the answer isn't read either");
    }
    PENDING.store(base, Ordering::Relaxed);
    let mut n = Names::default();
    n.hold_body("/cli/workspace/msg", json!({"target": "ops"}).to_string().as_bytes());
    let held = PENDING.load(Ordering::Relaxed);
    let w = Waiting { key: String::new(), path: "/cli/workspace/msg".into(), who: acting(RIGHTS_OWN, "sales"), names: n, answer: Answer::Kept(Held::keep(br#"{"ok":true,"deliveryId":"m_2"}"#).expect("room")), at: 1, said: "" };
    let before = built(&w).expect("a row");
    let w = w.settled();
    assert_eq!(PENDING.load(Ordering::Relaxed), held - "{\"target\":\"ops\"}".len(), "nothing kept after settling");
    assert_eq!(built(&w).expect("a row"), before, "the same row");
}
