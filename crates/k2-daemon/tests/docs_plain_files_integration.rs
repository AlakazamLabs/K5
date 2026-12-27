//! People's plain file calls beside live documents, headless: the real
//! dispatcher (`test_harness`), the real docs runtime (temp `~/.k2`), an
//! agent's passport and the owner's token.
//!
//!   1. A save without `expect` (an older app) while the agent's change isn't
//!      in the file yet: both changes are there afterwards.
//!   2. The same with `expect`: 409 `file_changed` with the agent's change in
//!      it, and nothing is lost.
//!   3. The live document has a plain save the moment the save is answered.
//!   4. A whole-file document somebody else holds: save, rename, move and
//!      delete (its folder's too) are 409 `leased`, naming the holder, and
//!      change nothing. The holder's own call goes through, and everyone's
//!      once it is let go.
//!   5. The refusal names a file and its holder only to somebody who may
//!      reach that file; a Member login or an App's guest learns of any other
//!      only that one in the folder is in use, and a save to a folder says
//!      nothing of what is in it.
//!
//! ISOLATION: one test (the docs runtime is process-wide), temp HOME.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use k2_core::db::schema::WorkspaceSession;
use k2_core::session::SessionId;
use k2_daemon::fs_routes::content_sha256;
use k2_daemon::session_token::{CredMode, HookPrincipal, Provider};
use k2_daemon::test_harness;
use rusqlite::params;
use serde_json::{json, Value as J};

const OWNER: &str = "owner-token-docs-plain";

fn http(port: u16, method: &str, path: &str, body: Option<&str>) -> (u16, String) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    s.set_read_timeout(Some(Duration::from_secs(60))).expect("timeout");
    let b = body.unwrap_or("");
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}",
        b.len()
    );
    s.write_all(req.as_bytes()).expect("write");
    let mut raw = Vec::new();
    match s.read_to_end(&mut raw) {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => {}
        Err(e) => panic!("read: {e:?}"),
    }
    let text = String::from_utf8_lossy(&raw).into_owned();
    let status = text
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(|| panic!("no status: {text:?}"));
    let body = text.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_else(|| panic!("no body: {text:?}"));
    (status, body)
}

fn enc(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// A call with `token` and an extra query (already encoded, may be empty).
fn call(port: u16, method: &str, route: &str, token: &str, q: &str, body: Option<J>) -> (u16, J) {
    let b = body.map(|b| b.to_string());
    let (st, text) = http(port, method, &format!("{route}?token={}{q}", enc(token)), b.as_deref());
    let v = serde_json::from_str(&text).unwrap_or_else(|e| panic!("{method} {route}: not JSON ({e}): {text}"));
    (st, v)
}

fn ok_call(port: u16, method: &str, route: &str, token: &str, q: &str, body: Option<J>) -> J {
    let (st, v) = call(port, method, route, token, q, body);
    assert_eq!(st, 200, "{method} {route}{q}: {v}");
    v
}

fn seed(home: &std::path::Path, handle: &str, files: &[&str]) -> (String, std::path::PathBuf) {
    let dir = home.join(handle);
    std::fs::create_dir_all(dir.join(".k2")).expect("ws");
    for f in files {
        std::fs::write(dir.join(f), format!("# {f}\n\none\n")).expect("file");
    }
    let dir = dunce::canonicalize(&dir).expect("canonical ws");
    let id = uuid::Uuid::new_v4().to_string();
    let conv = uuid::Uuid::new_v4().to_string();
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute("INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)", params![id, handle, dir.to_string_lossy()])
        .expect("seed project");
    conn.execute("INSERT INTO workspaces (id, project_id, name) VALUES (?1, ?1, 'main')", params![id]).expect("seed workspace row");
    WorkspaceSession::upsert(&conn, &format!("ws-{conv}"), &id, None, Some(&conv), "claude", "system", "running").expect("pin");
    k2_core::workspace::resume_chat::note_unstarted_pin(&id, &conv);
    (id, dir)
}

fn passport(ws_id: &str, handle: &str) -> String {
    k2_daemon::session_token::mint_session_token(
        &SessionId::new(),
        &format!("pane-{handle}"),
        HookPrincipal { workspace_uuid: ws_id.to_string(), agent_address: handle.to_string() },
        CredMode::ApiKey,
        Provider::Anthropic,
    )
    .as_str()
    .to_string()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn plain_saves_beside_a_live_document_lose_nothing() {
    let tmp = std::env::temp_dir().join(format!("k2-docs-plain-{}-{}", std::process::id(), uuid::Uuid::new_v4()));
    std::fs::create_dir_all(tmp.join(".k2")).expect("home");
    let tmp = dunce::canonicalize(&tmp).expect("canonical home");
    std::env::set_var("HOME", &tmp);
    for (k, _) in std::env::vars() {
        if k.starts_with("K2_") || k.starts_with("K2SO_") {
            std::env::remove_var(k);
        }
    }
    let daemon = test_harness::start(OWNER).await;
    let port = daemon.port;
    tokio::task::spawn_blocking(k2_daemon::docs::start).await.expect("docs start");
    assert!(k2_daemon::docs::live_ready(), "the docs runtime is up: {}", k2_daemon::docs::pool_json());
    ok_call(port, "POST", "/cli/settings/update", OWNER, "", Some(json!({ "multiplayerCores": { "markdown": true, "any-file": true } })));

    let (a_id, dir) = seed(&tmp, "acme", &["old.md", "new.md", "now.md", "form.md"]);
    let agent = passport(&a_id, "acme");
    let abs = |rel: &str| dir.join(rel).to_string_lossy().into_owned();
    let disk = |rel: &str| std::fs::read_to_string(dir.join(rel)).expect("file");
    let save = |rel: &str, content: &str, expect: Option<&str>| {
        let mut b = json!({ "path": abs(rel), "content": content });
        if let Some(e) = expect {
            b["expect"] = json!(e);
        }
        call(port, "POST", "/cli/fs/write-file", OWNER, "", Some(b))
    };
    // The agent's line, in the document and not in the file yet.
    let agent_types = |rel: &str| {
        let was = disk(rel);
        ok_call(port, "POST", "/cli/docs/open", &agent, "", Some(json!({ "path": rel })));
        ok_call(port, "POST", "/cli/docs/edit", &agent, "", Some(json!({ "path": rel, "edits": [{ "after": 1, "text": "the agent's line" }] })));
        assert_eq!(disk(rel), was, "{rel}: the case needs a change that isn't in the file yet");
        was
    };
    let settled = |rel: &str| {
        ok_call(port, "POST", "/cli/docs/flush", &agent, "", Some(json!({ "path": rel })));
        disk(rel)
    };

    // ── 1. An older app ──
    let was = agent_types("old.md");
    let (st, v) = save("old.md", &was.replace("one\n", "one, by hand\n"), None);
    assert_eq!(st, 200, "{v}");
    let now = settled("old.md");
    assert!(now.contains("one, by hand\n"), "the person's change: {now:?}");
    assert!(now.contains("the agent's line\n"), "the agent's change: {now:?}");

    // ── 2. An app that says what it read ──
    let was = agent_types("new.md");
    let (st, v) = save("new.md", &was.replace("one\n", "one, by hand\n"), Some(&content_sha256(was.as_bytes())));
    assert_eq!((st, v["code"].as_str()), (409, Some("file_changed")), "{v}");
    let current = v["current"]["content"].as_str().expect("the text to merge with");
    assert!(current.contains("the agent's line\n"), "{v}");
    assert_eq!(disk("new.md"), current, "nothing of the refused save");
    let (st, v) = save("new.md", &current.replace("one\n", "one, by hand\n"), v["current"]["sha256"].as_str());
    assert_eq!(st, 200, "{v}");
    let now = settled("new.md");
    assert!(now.contains("one, by hand\n") && now.contains("the agent's line\n"), "{now:?}");

    // ── 3. At once ──
    ok_call(port, "POST", "/cli/docs/open", &agent, "", Some(json!({ "path": "now.md" })));
    for i in 0..5 {
        let line = format!("save number {i}");
        assert_eq!(save("now.md", &format!("# now.md\n\n{line}\n"), None).0, 200);
        let seen = ok_call(port, "GET", "/cli/docs/read", &agent, "&path=now.md", None);
        assert!(seen.to_string().contains(&line), "{line}: {seen}");
    }
    let left: Vec<String> = std::fs::read_dir(&dir).expect("list").map(|e| e.expect("entry").file_name().to_string_lossy().into_owned()).filter(|n| n.ends_with(".tmp")).collect();
    assert!(left.is_empty(), "{left:?}");

    // ── 4. Held ──
    std::fs::create_dir_all(dir.join("pics")).expect("pics");
    std::fs::create_dir_all(dir.join("away")).expect("away");
    let photo = b"\x89PNG\r\n\x1a\nnot really".to_vec();
    std::fs::write(dir.join("pics/photo.png"), &photo).expect("photo");
    let lease = |token: &str, action: &str| {
        ok_call(port, "POST", "/cli/docs/lease", token, &format!("&workspace={}", enc(&a_id)), Some(json!({ "path": "pics/photo.png", "action": action })))
    };
    ok_call(port, "POST", "/cli/docs/open", &agent, "", Some(json!({ "path": "pics/photo.png" })));
    lease(&agent, "acquire");
    let calls = [
        ("/cli/fs/write-file", json!({ "path": abs("pics/photo.png"), "content": "mine" })),
        ("/cli/fs/rename", json!({ "old_path": abs("pics/photo.png"), "new_name": "other.png" })),
        ("/cli/fs/rename", json!({ "old_path": abs("pics"), "new_name": "images" })),
        ("/cli/fs/move", json!({ "sources": [abs("old.md"), abs("pics/photo.png")], "destination": abs("away") })),
        ("/cli/fs/delete", json!({ "paths": [abs("pics/photo.png")], "permanent": true })),
        ("/cli/fs/delete", json!({ "paths": [abs("pics")], "permanent": true })),
    ];
    for (route, body) in &calls {
        let (st, v) = call(port, "POST", route, OWNER, "", Some(body.clone()));
        assert_eq!((st, v["code"].as_str(), v["holder"]["name"].as_str()), (409, Some("leased"), Some("acme")), "{route} {body}: {v}");
        assert!(v["error"].as_str().is_some_and(|e| e.contains("acme") && e.contains("photo.png")), "{v}");
        assert_eq!(std::fs::read(dir.join("pics/photo.png")).expect("photo"), photo, "{route}: as it was");
        assert!(dir.join("old.md").exists(), "{route}: nothing else of the call was done either");
    }
    // A request the route itself refuses is refused by it, held or not.
    let (st, v) = call(port, "POST", "/cli/fs/write-file", OWNER, "", Some(json!({ "path": abs("pics/photo.png") })));
    assert_eq!(st, 400, "no content: {v}");
    let was = agent_types("form.md");
    assert_eq!(save("form.md", "x", Some("ABC")).0, 400);
    assert_eq!(disk("form.md"), was, "a malformed expect writes nothing out either");

    // ── 5. What is said, and to whom ──
    // The agent also holds a file in the workspace's own K2 folder, which a
    // Member login may not reach, and one an App's guests don't see.
    let hold = |rel: &str| {
        std::fs::create_dir_all(dir.join(rel).parent().expect("folder")).expect("folder");
        std::fs::write(dir.join(rel), &photo).expect("file");
        ok_call(port, "POST", "/cli/docs/open", &agent, "", Some(json!({ "path": rel })));
        ok_call(port, "POST", "/cli/docs/lease", &agent, "", Some(json!({ "path": rel, "action": "acquire" })));
    };
    hold(".k2/notes/plans.png");
    hold("shared/hidden.png");
    hold("shared/seen.png");
    let says_nothing = |v: &J, what: &str| {
        let t = v.to_string();
        assert!(!t.contains("plans") && !t.contains("hidden") && !t.contains("acme") && v["holder"].is_null(), "{what}: {t}");
    };
    k2_core::connect_users::add_user("mo", "password1").expect("mo");
    k2_core::connect_users::set_role("mo", k2_core::connect_users::Role::Member).expect("member");
    let mo = k2_core::connect_users::create_session("mo");
    // A save names one file: a folder is no file, whatever is held in it.
    for (who, token) in [("a Member", mo.as_str()), ("the owner", OWNER)] {
        let (st, v) = call(port, "POST", "/cli/fs/write-file", token, "", Some(json!({ "path": abs(""), "content": "x" })));
        assert_eq!(st, 400, "{who}: {v}");
        says_nothing(&v, who);
    }
    // A folder with only a file they may not reach held in it.
    let notes = json!({ "paths": [abs(".k2")], "permanent": true });
    let (st, v) = call(port, "POST", "/cli/fs/delete", OWNER, "", Some(notes));
    assert_eq!((st, v["holder"]["name"].as_str()), (409, Some("acme")), "the owner is told: {v}");
    let (st, v) = call(port, "POST", "/cli/fs/delete", &mo, "", Some(json!({ "paths": [abs("pics")], "permanent": true })));
    assert_eq!((st, v["holder"]["name"].as_str()), (409, Some("acme")), "a Member, about a file they may reach: {v}");
    for f in ["pics/photo.png", "shared/hidden.png", "shared/seen.png"] {
        ok_call(port, "POST", "/cli/docs/lease", &agent, "", Some(json!({ "path": f, "action": "release" })));
    }
    let (st, v) = call(port, "POST", "/cli/fs/delete", &mo, "", Some(json!({ "paths": [abs("")], "permanent": true })));
    assert_eq!((st, v["code"].as_str()), (409, Some("leased")), "{v}");
    assert!(v["error"].as_str().is_some_and(|e| e.starts_with("A file in this folder is in use")), "{v}");
    says_nothing(&v, "a Member, about a file they may not reach");
    assert!(dir.join("pics/photo.png").exists() && dir.join(".k2/notes/plans.png").exists());
    for f in ["pics/photo.png", "shared/hidden.png", "shared/seen.png"] {
        ok_call(port, "POST", "/cli/docs/lease", &agent, "", Some(json!({ "path": f, "action": "acquire" })));
    }
    // An App's guest: write in `shared`, one file of it hidden.
    ok_call(port, "POST", "/cli/skin/roles", OWNER, "", Some(json!({ "name": "desk" })));
    ok_call(port, "POST", "/cli/skin/roles/room", OWNER, "", Some(json!({ "name": "desk", "handle": "acme", "caps": ["thread:read", "files:read", "files:write"] })));
    ok_call(port, "POST", "/cli/skin/roles/paths", OWNER, "", Some(json!({ "name": "desk", "handle": "acme", "write": ["shared", "away"], "hide": ["hidden.png"] })));
    ok_call(port, "POST", "/cli/skin/users", OWNER, "", Some(json!({ "username": "gia" })));
    test_harness::guest_with_own_password("gia", "s3cret-horse-staple");
    ok_call(port, "POST", "/cli/skin/roles/assign", OWNER, "", Some(json!({ "username": "gia", "role": "desk" })));
    let (st, text) = http(port, "POST", "/cli/skin/login", Some(&json!({ "username": "gia", "password": "s3cret-horse-staple" }).to_string()));
    assert_eq!(st, 200, "{text}");
    let gia = serde_json::from_str::<J>(&text).expect("json")["token"].as_str().expect("token").to_string();
    let guest = |route: &str, body: J| {
        let mut b = body;
        b["workspace"] = json!("acme");
        call(port, "POST", route, &gia, "", Some(b))
    };
    let (st, v) = guest("/cli/fs/write-file", json!({ "path": "shared/seen.png", "content": "x" }));
    assert_eq!((st, v["code"].as_str()), (409, Some("leased")), "{v}");
    says_nothing(&v, "a guest, about the file they named");
    let (st, v) = guest("/cli/fs/write-file", json!({ "path": "shared", "content": "x" }));
    assert_ne!(st, 409, "a folder is no file: {v}");
    says_nothing(&v, "a guest's save to a folder");
    for (route, body) in [
        ("/cli/fs/rename", json!({ "path": "shared", "new_name": "other" })),
        ("/cli/fs/move", json!({ "sources": ["shared"], "destination": "away" })),
    ] {
        let (st, v) = guest(route, body);
        assert_ne!(st, 200, "{route}: {v}");
        says_nothing(&v, route);
        assert!(!v.to_string().contains("seen.png"), "{route}: {v}");
    }
    assert!(dir.join("shared/seen.png").exists());

    // An upload never lands on a file that is there.
    let up = ok_call(port, "POST", "/cli/fs/upload-binary", OWNER, "", Some(json!({ "dir": abs("pics"), "filename": "photo.png", "base64": "bWluZQ==" })));
    assert!(up["path"].as_str().is_some_and(|p| p.ends_with("photo (1).png")), "{up}");
    assert_eq!(std::fs::read(dir.join("pics/photo.png")).expect("photo"), photo);
    // Other files go on as ever; so does the person who holds it themselves.
    ok_call(port, "POST", "/cli/fs/rename", OWNER, "", Some(json!({ "old_path": abs("pics/photo (1).png"), "new_name": "free.png" })));
    lease(&agent, "release");
    lease(OWNER, "acquire");
    ok_call(port, "POST", "/cli/fs/write-file", OWNER, "", Some(calls[0].1.clone()));
    assert_eq!(disk("pics/photo.png"), "mine");
    lease(OWNER, "release");
    ok_call(port, "POST", "/cli/fs/move", OWNER, "", Some(calls[3].1.clone()));
    assert_eq!(disk("away/photo.png"), "mine");
}
