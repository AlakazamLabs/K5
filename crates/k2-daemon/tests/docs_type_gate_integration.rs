//! A file type that is off (Settings → Multiplayer) is a gate, headless: the
//! real dispatcher (`test_harness`), the real docs runtime (temp `~/.k2`), an
//! agent's passport over loopback, the owner's token, a real Live socket.
//!
//!   1. What a tab sent right before the switch is in the file when the
//!      socket closes (4010, `core_off`, the type); every edit is either
//!      acknowledged and in the file, or neither.
//!   2. An open under way while the type is switched off leaves no session.
//!   3. A link to a file of that type is refused as the file is.
//!   4. Renamed to a type that is off: from the file list it is written out,
//!      moved and closed; `doc mv` is refused and nothing moves.
//!   5. A deck and a drawing whose type is off: a person still gets the
//!      preview, from the file, with no session, nobody present, no write and
//!      no version; an agent is refused, whatever it says it is.
//!   6. The page: how many files of a type are open, before the question;
//!      the answer's report; a file that couldn't be written is named, with
//!      why, on every later read of the page (`lastChange`), until it is
//!      written after its type is on again. Nothing of it is lost.
//!
//! ISOLATION: one test (the docs runtime is process-wide), temp HOME.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::atomic::Ordering;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use k2_core::db::schema::WorkspaceSession;
use k2_core::session::SessionId;
use k2_daemon::session_token::{CredMode, HookPrincipal, Provider};
use k2_daemon::test_harness;
use rusqlite::params;
use serde_json::{json, Value as J};
use tokio_tungstenite::tungstenite::Message;

const OWNER: &str = "owner-token-docs-type-gate";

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

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn live(port: u16, doc: &str) -> (Ws, J) {
    let url = format!("ws://127.0.0.1:{port}/cli/docs/live?token={}&doc={}&root=source", enc(OWNER), enc(doc));
    let (mut ws, _) = tokio_tungstenite::connect_async(&url).await.expect("the socket opens");
    loop {
        match ws.next().await.expect("a frame").expect("a frame") {
            Message::Text(t) => return (ws, serde_json::from_str(&t).expect("JSON")),
            _ => continue,
        }
    }
}

/// Every text frame until the socket closes, and its close code.
async fn to_the_end(ws: &mut Ws) -> (Vec<J>, Option<u16>) {
    let mut out = Vec::new();
    let read = async {
        while let Some(Ok(m)) = ws.next().await {
            match m {
                Message::Text(t) => out.push(serde_json::from_str::<J>(&t).expect("JSON")),
                Message::Close(c) => return c.map(|c| u16::from(c.code)),
                _ => {}
            }
        }
        None
    };
    let code = tokio::time::timeout(Duration::from_secs(20), read).await.expect("the socket ends");
    (out, code)
}

fn off(port: u16, types: J) -> J {
    ok_call(port, "POST", "/cli/settings/update", OWNER, "", Some(json!({ "multiplayerTypesOff": types })))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn a_type_that_is_off_is_closed_to_everyone_and_loses_nothing() {
    let tmp = std::env::temp_dir().join(format!("k2-docs-gate-{}-{}", std::process::id(), uuid::Uuid::new_v4()));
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
    let all = json!({ "markdown": true, "text": true, "any-file": true, "slides": true, "cad": true });
    ok_call(port, "POST", "/cli/settings/update", OWNER, "", Some(json!({ "multiplayerCores": all })));

    let (id, dir) = seed(&tmp, "acme", &[]);
    let agent = passport(&id, "acme");
    let abs = |rel: &str| dir.join(rel).to_string_lossy().into_owned();
    let disk = |rel: &str| std::fs::read_to_string(dir.join(rel)).expect("file");
    let live_now = |rel: &str| ok_call(port, "GET", "/cli/docs/cores", OWNER, &format!("&path={}", enc(&abs(rel))), None)["file"]["live"].clone();
    let refused = |v: &(u16, J), what: &str| assert_eq!((v.0, v.1["error"]["code"].as_str(), v.1["error"]["exit"].as_u64()), (403, Some("type_off"), Some(3)), "{what}: {}", v.1);

    // ── 1. Typed right before the switch ──
    std::fs::write(dir.join("rows.csv"), "a,b\n").expect("rows");
    let (mut ws, welcome) = live(port, &abs("rows.csv")).await;
    let base = welcome["version"].as_u64().unwrap_or_else(|| panic!("welcome: {welcome}"));
    let edit = |op: u64| Message::Text(json!({"type":"edit","op":op,"root":"source","base":base,"hunks":[{"start":4,"end":4,"insert":format!("row{op},x\n")}]}).to_string());
    // More than the socket has applied when the switch comes.
    const BEFORE: u64 = 40;
    k2_docs::docs::cores::test_helpers::FRAME_PAUSE_MS.store(8, Ordering::SeqCst);
    for op in 1..=BEFORE {
        ws.send(edit(op)).await.expect("typed");
    }
    // …the switch on another connection, and a hand that goes on typing.
    let switch = tokio::task::spawn_blocking(move || off(port, json!({ "text": ["tables"] })));
    let mut last = BEFORE;
    while !switch.is_finished() && last < 400 {
        last += 1;
        if ws.send(edit(last)).await.is_err() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    switch.await.expect("switched off");
    let (frames, code) = to_the_end(&mut ws).await;
    let closed = frames.iter().find(|f| f["type"] == "closed").unwrap_or_else(|| panic!("a closed frame: {frames:?}"));
    assert_eq!((&closed["code"], &closed["core"], &closed["fileType"], &closed["written"], &closed["retry"]), (&json!("core_off"), &json!("text"), &json!("tables"), &json!(true), &json!(false)), "{closed}");
    assert!(closed["message"].as_str().is_some_and(|m| m.contains("Tables")), "{closed}");
    assert_eq!(code, Some(4010));
    k2_docs::docs::cores::test_helpers::FRAME_PAUSE_MS.store(0, Ordering::SeqCst);
    let file = disk("rows.csv");
    let taken = |op: u64| frames.iter().any(|f| f["type"] == "ack" && f["op"] == op);
    // (A person's edits are held to a rate: one over it is refused by name.)
    let told = |op: u64| frames.iter().any(|f| f["type"] == "refused" && f["op"] == op && f["error"]["id"] == "MPC-E901");
    for op in 1..=BEFORE {
        assert!(taken(op) || told(op), "edit {op} was sent before the switch and is neither in the file nor refused: {:?}", frames.last());
    }
    assert!(taken(1));
    for op in 1..=last {
        assert_eq!(file.contains(&format!("row{op},x\n")), taken(op), "edit {op}: in the file exactly when it was acknowledged");
    }
    assert!(live_now("rows.csv").is_null());

    // ── 2. An open under way during the switch ──
    std::fs::write(dir.join("race.csv"), "a,b\n").expect("race");
    off(port, json!({ "text": [] }));
    k2_docs::docs::cores::test_helpers::OPENING_PAUSE_MS.store(1_000, Ordering::SeqCst);
    let opening = {
        let agent = agent.clone();
        tokio::task::spawn_blocking(move || call(port, "POST", "/cli/docs/open", &agent, "", Some(json!({ "path": "race.csv" }))))
    };
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!opening.is_finished(), "the case needs an open between its gate and the load");
    tokio::task::spawn_blocking(move || off(port, json!({ "text": ["tables"] }))).await.expect("off");
    let _ = opening.await.expect("the open answers");
    k2_docs::docs::cores::test_helpers::OPENING_PAUSE_MS.store(0, Ordering::SeqCst);
    assert!(live_now("race.csv").is_null(), "no session is left behind the switch: {}", live_now("race.csv"));
    refused(&call(port, "GET", "/cli/docs/read", &agent, "&path=race.csv", None), "after it");

    // A tab between its join and its first word: it is told as every other,
    // that the file is written and which type it was.
    off(port, json!({ "text": [] }));
    std::fs::write(dir.join("late.csv"), "a,b\n").expect("late");
    k2_docs::docs::cores::test_helpers::LISTING_PAUSE_MS.store(800, Ordering::SeqCst);
    let late = tokio::spawn({
        let doc = abs("late.csv");
        async move { live(port, &doc).await }
    });
    let mut joined = J::Null;
    for _ in 0..60 {
        joined = live_now("late.csv");
        if !joined.is_null() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(!joined.is_null(), "the case needs a tab that has joined");
    tokio::task::spawn_blocking(move || off(port, json!({ "text": ["tables"] }))).await.expect("off");
    assert!(!late.is_finished(), "and isn't listed yet when the switch goes through");
    let (mut ws, first) = late.await.expect("the socket");
    k2_docs::docs::cores::test_helpers::LISTING_PAUSE_MS.store(0, Ordering::SeqCst);
    assert_eq!(first["type"], "welcome", "{first}");
    let t = std::time::Instant::now();
    let (frames, code) = to_the_end(&mut ws).await;
    let closed = frames.iter().find(|f| f["type"] == "closed").unwrap_or_else(|| panic!("a closed frame: {frames:?}"));
    assert_eq!((&closed["fileType"], &closed["written"], code), (&json!("tables"), &json!(true), Some(4010)), "{closed}");
    assert!(t.elapsed() < Duration::from_millis(1_500), "at once, not after a wait: {:?}", t.elapsed());

    // ── 3. By another name ──
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("race.csv", dir.join("innocent.txt")).expect("link");
        refused(&call(port, "GET", "/cli/docs/read", &agent, "&path=innocent.txt", None), "a link");
        assert!(live_now("race.csv").is_null());
    }

    // ── 4. Renamed to a type that is off ──
    std::fs::write(dir.join("notes.txt"), "one\n").expect("notes");
    ok_call(port, "POST", "/cli/docs/open", &agent, "", Some(json!({ "path": "notes.txt" })));
    refused(&call(port, "POST", "/cli/docs/mv", &agent, "", Some(json!({ "path": "notes.txt", "to": "notes.csv" }))), "doc mv");
    assert!(dir.join("notes.txt").exists() && !dir.join("notes.csv").exists(), "nothing moved");
    ok_call(port, "POST", "/cli/docs/edit", &agent, "", Some(json!({ "path": "notes.txt", "edits": [{ "after": 1, "text": "the agent's line" }] })));
    ok_call(port, "POST", "/cli/fs/rename", OWNER, "", Some(json!({ "old_path": abs("notes.txt"), "new_name": "notes.csv" })));
    assert_eq!(disk("notes.csv"), "one\nthe agent's line\n");
    assert!(live_now("notes.csv").is_null(), "{}", live_now("notes.csv"));
    refused(&call(port, "GET", "/cli/docs/read", &agent, "&path=notes.csv", None), "under its new name");

    // To a core that is off, with no type off at all.
    ok_call(port, "POST", "/cli/settings/update", OWNER, "", Some(json!({ "multiplayerCores": { "any-file": false }, "multiplayerTypesOff": { "text": [] } })));
    std::fs::write(dir.join("part.dxf"), k2_mpc_dxf::testgen::draw_sampler(k2_mpc_dxf::testgen::Ver::R2018).build().bytes).expect("part");
    ok_call(port, "POST", "/cli/docs/open", &agent, "", Some(json!({ "path": "part.dxf" })));
    let (st, v) = call(port, "POST", "/cli/docs/mv", &agent, "", Some(json!({ "path": "part.dxf", "to": "part.png" })));
    assert_eq!((st, v["error"]["code"].as_str(), v["error"]["core"].as_str()), (403, Some("core_off"), Some("any-file")), "{v}");
    assert!(dir.join("part.dxf").exists());
    ok_call(port, "POST", "/cli/fs/rename", OWNER, "", Some(json!({ "old_path": abs("part.dxf"), "new_name": "part.png" })));
    assert!(live_now("part.png").is_null(), "closed under its new name: {}", live_now("part.png"));
    ok_call(port, "POST", "/cli/settings/update", OWNER, "", Some(json!({ "multiplayerCores": { "any-file": true } })));

    // ── 5. Previews ──
    let deck = k2_mpc_pptx::testgen::deck(&k2_mpc_pptx::testgen::DeckSpec::new(vec![k2_mpc_pptx::testgen::Slide::titled(256, "Quarterly review", "")]));
    std::fs::write(dir.join("talk.pptx"), &deck).expect("deck");
    let dxf = k2_mpc_dxf::testgen::draw_sampler(k2_mpc_dxf::testgen::Ver::R2018).build().bytes;
    std::fs::write(dir.join("plan.dxf"), &dxf).expect("drawing");
    let versions = |rel: &str| ok_call(port, "GET", "/cli/docs/status", OWNER, &format!("&path={}", enc(&abs(rel))), None)["version"].clone();
    let before = (versions("talk.pptx"), versions("plan.dxf"));
    off(port, json!({ "slides": ["pptx"], "cad": ["dxf"] }));
    let stamp = |rel: &str| std::fs::metadata(dir.join(rel)).expect("meta").modified().expect("time");
    let stamps = (stamp("talk.pptx"), stamp("plan.dxf"));
    for (route, rel, more) in [("/cli/docs/preview", "talk.pptx", ""), ("/cli/docs/cad/draw", "plan.dxf", "&what=header"), ("/cli/docs/cad/draw", "plan.dxf", "&what=page&space=model")] {
        let q = format!("&path={}{more}", enc(&abs(rel)));
        let seen = ok_call(port, "GET", route, OWNER, &q, None);
        match rel {
            "talk.pptx" => assert_eq!(seen["containers"][0]["title"], "Quarterly review", "{seen}"),
            _ if more.ends_with("header") => assert_eq!(
                (&seen["writer"], &seen["read_only_reason"]),
                (&json!(false), &json!("Multiplayer is off for .dxf drawings on this server.")),
                "no edits here, and why: {seen}"
            ),
            _ => {}
        }
        assert!(live_now(rel).is_null(), "{route}: no session, nobody there");
        for also in ["", "&onBehalfOf=owner", "&via=tab", "&person=owner"] {
            refused(&call(port, "GET", route, &agent, &format!("{q}{also}"), None), &format!("an agent, {route}{also}"));
        }
    }
    // The same reason before anything is drawn, and none for a deck.
    let told = |rel: &str| ok_call(port, "GET", "/cli/docs/cores", OWNER, &format!("&path={}", enc(&abs(rel))), None)["file"]["read_only_reason"].clone();
    assert_eq!((told("plan.dxf"), told("talk.pptx")), (json!("Multiplayer is off for .dxf drawings on this server."), J::Null));
    // Every other call is refused for the person as well.
    for (route, rel) in [("/cli/docs/status", "talk.pptx"), ("/cli/docs/versions", "plan.dxf"), ("/cli/docs/cad/read", "plan.dxf")] {
        refused(&call(port, "GET", route, OWNER, &format!("&path={}", enc(&abs(rel))), None), route);
    }
    assert_eq!((stamp("talk.pptx"), stamp("plan.dxf")), stamps, "nothing was written");
    assert_eq!((std::fs::read(dir.join("talk.pptx")).expect("deck"), std::fs::read(dir.join("plan.dxf")).expect("dxf")), (deck.clone(), dxf));
    // Saved the ordinary way meanwhile: the preview is of the file as it is
    // now, and the save is nobody's to hold back.
    let titled = |t: &str| k2_mpc_pptx::testgen::deck(&k2_mpc_pptx::testgen::DeckSpec::new(vec![k2_mpc_pptx::testgen::Slide::titled(256, t, "")]));
    let q = format!("&path={}", enc(&abs("talk.pptx")));
    for title in ["Revised by hand", "And once more"] {
        std::fs::write(dir.join("talk.pptx"), titled(title)).expect("a presentation app saves");
        let seen = ok_call(port, "GET", "/cli/docs/preview", OWNER, &q, None);
        assert_eq!(seen["containers"][0]["title"], title, "{seen}");
        assert_eq!(std::fs::read(dir.join("talk.pptx")).expect("deck"), titled(title), "and nothing is put back over it");
        assert!(live_now("talk.pptx").is_null());
    }
    std::fs::write(dir.join("talk.pptx"), &deck).expect("as it was");
    off(port, json!({ "slides": [], "cad": [] }));
    assert_eq!((versions("talk.pptx"), versions("plan.dxf")), before, "and no version was made");

    // ── 6. The page ──
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let lock = |mode: u32| std::fs::set_permissions(dir.join("shut"), std::fs::Permissions::from_mode(mode)).expect("mode");
        off(port, json!({ "text": [] }));
        std::fs::create_dir_all(dir.join("shut")).expect("shut");
        for f in ["shut/kept.csv", "fine.csv", "code.rs"] {
            std::fs::write(dir.join(f), "a,b\n").expect("file");
            ok_call(port, "POST", "/cli/docs/open", &agent, "", Some(json!({ "path": f })));
        }
        let row = |token: &str, id: &str| {
            let page = ok_call(port, "GET", "/cli/docs/cores", token, "", None);
            let text = page["cores"].as_array().expect("cores").iter().find(|c| c["id"] == "text").expect("text").clone();
            text["types"].as_array().expect("types").iter().find(|t| t["id"] == id).expect("type").clone()
        };
        let open = row(OWNER, "tables")["open"].clone();
        assert_eq!((&open["files"], &open["paths"]), (&json!(2), &json!(["fine.csv", "shut/kept.csv"])), "{open}");
        assert_eq!(row(OWNER, "code")["open"]["files"], 1);
        // A folder nothing can be written in, and a line typed after that.
        lock(0o555);
        for f in ["shut/kept.csv", "fine.csv"] {
            ok_call(port, "POST", "/cli/docs/edit", &agent, "", Some(json!({ "path": f, "edits": [{ "after": 1, "text": "kept,line" }] })));
        }
        let v = off(port, json!({ "text": ["tables"] }));
        let r = &v["multiplayerTypesReport"];
        assert_eq!((&r["changed"], &r["closed"]), (&json!([{"core": "text", "type": "tables", "on": false}]), &json!(2)), "{r}");
        assert_eq!((r["failed"].as_array().map(Vec::len), &r["failed"][0]["path"]), (Some(1), &json!("shut/kept.csv")), "{r}");
        assert!(r["failed"][0]["error"].as_str().is_some_and(|e| !e.is_empty()), "and why: {r}");
        assert_eq!(disk("fine.csv"), "a,b\nkept,line\n");
        assert_eq!(disk("shut/kept.csv"), "a,b\n");
        // Named on every later read, to another Admin too; not to an agent
        // of another workspace.
        k2_core::connect_users::add_user("ada", "password1").expect("ada");
        k2_core::connect_users::set_role("ada", k2_core::connect_users::Role::Admin).expect("admin");
        let ada = k2_core::connect_users::create_session("ada");
        let (other, _) = seed(&tmp, "bench", &[]);
        for (token, sees) in [(OWNER, 1), (ada.as_str(), 1), (passport(&other, "bench").as_str(), 0)] {
            let l = row(token, "tables")["lastChange"].clone();
            assert_eq!((&l["on"], &l["closed"], l["failed"].as_array().map(Vec::len)), (&json!(false), &json!(2), Some(sees)), "{l}");
        }
        // Edited the ordinary way meanwhile, in the same file.
        lock(0o755);
        std::fs::write(dir.join("shut/kept.csv"), "a,b\nby hand,2\n").expect("a plain save");
        // On again: still named until it is written.
        off(port, json!({ "text": [] }));
        assert_eq!(row(OWNER, "tables")["lastChange"]["failed"][0]["path"], "shut/kept.csv");
        ok_call(port, "POST", "/cli/docs/open", &agent, "", Some(json!({ "path": "shut/kept.csv" })));
        let mut l = J::Null;
        for _ in 0..60 {
            l = row(OWNER, "tables")["lastChange"].clone();
            if l["failed"] == json!([]) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!((&l["on"], &l["failed"]), (&json!(true), &json!([])), "{l}");
        let both = disk("shut/kept.csv");
        assert!(both.contains("by hand,2\n"), "the kept text never goes over the newer save: {both:?}");
        assert!(both.contains("kept,line\n"), "and isn't lost: {both:?}");
    }
}
