//! Hidden tabs (0.47.7), headless: the docs agents hold in a workspace,
//! through the real dispatcher (`test_harness`) and the real docs runtime
//! (temp `~/.k2`), agents' passports over loopback TCP and the owner's
//! token.
//!
//! What it pins:
//!   1. `GET /cli/docs/held?workspace=<id>`: POST is 405. Agents only,
//!      held only: a person's held join and an agent's plain read (an idle
//!      join) are never listed. Each doc: `path`, `hasTab` (a tab for the
//!      file in ANY column of the saved layout, split columns included),
//!      each held agent's `id`, `name`, `workspaceName`, `sidecar`, `role`,
//!      `lastEditMs`, `openedAt`, `claims`, `editing`.
//!   2. `openedAt`: the first held join's time, also on `/cli/docs/who`;
//!      kept across the agent's edits and a second `doc open`; cleared when
//!      it leaves; a new one after it opens again.
//!   3. The privacy filter: an agent of another workspace, connected and
//!      shared ONE file, sees that doc and nothing of the others (no count,
//!      no name); an agent not connected is refused `not_connected`.
//!   4. `doc_presence_changed {projectId, workspace, revision}`: fires on a
//!      held join and leave, on viewing <-> editing (an edit; a minute
//!      without one, on the docs' clock), on a layout save that changes
//!      which held files have a tab; three joins inside the window are ONE
//!      event; no file name in it.
//!   5. `doc open --tab` (`"tab": true`): a tab for the file at the end of
//!      the first column of the saved layout, through the revision-checked
//!      write, with the usual `tab_order_changed`; no column's selected tab
//!      and no focused column changes; again (or a file already in another
//!      column): nothing, no event. An agent's `--tab` on another
//!      workspace's file is 403 `other_workspace` (exit 3) and changes
//!      nothing; `open-for` with `tab` is 400.
//!
//! The events are read from the bus as JSON (`kind`), so the file compiles
//! against a daemon without them and fails there at run time.
//!
//! ISOLATION: one test (the docs runtime and its clock are process-wide),
//! temp HOME.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

use k2_core::db::schema::{WorkspaceRelation, WorkspaceSession};
use k2_core::session::SessionId;
use k2_daemon::session_events::SessionEvent;
use k2_daemon::session_token::{CredMode, HookPrincipal, Provider};
use k2_daemon::test_harness;
use rusqlite::params;
use serde_json::{json, Value as J};
use tokio::sync::broadcast;

const OWNER: &str = "owner-token-docs-held";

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

fn code(v: &J) -> &str {
    v["error"]["code"].as_str().unwrap_or_else(|| panic!("no error code: {v}"))
}

fn held(port: u16, token: &str, ws: &str) -> J {
    ok_call(port, "GET", "/cli/docs/held", token, &format!("&workspace={}", enc(ws)), None)
}

/// The held list's paths.
fn paths(v: &J) -> Vec<String> {
    v["docs"].as_array().unwrap_or_else(|| panic!("docs: {v}")).iter().map(|d| d["path"].as_str().expect("path").to_string()).collect()
}

fn doc<'a>(v: &'a J, path: &str) -> &'a J {
    v["docs"].as_array().expect("docs").iter().find(|d| d["path"] == path).unwrap_or_else(|| panic!("{path} not listed: {v}"))
}

fn agent<'a>(d: &'a J, pid: &str) -> &'a J {
    d["agents"].as_array().expect("agents").iter().find(|a| a["id"] == pid).unwrap_or_else(|| panic!("{pid} not on {d}"))
}

/// Every event on the bus within `ms`, as wire JSON.
async fn events(rx: &mut broadcast::Receiver<SessionEvent>, ms: u64) -> Vec<J> {
    let mut out = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_millis(ms);
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        match tokio::time::timeout(left, rx.recv()).await {
            Err(_) => return out,
            Ok(Ok(ev)) => out.push(serde_json::to_value(&ev).expect("event JSON")),
            Ok(Err(broadcast::error::RecvError::Lagged(n))) => panic!("the test's receiver lagged by {n}"),
            Ok(Err(broadcast::error::RecvError::Closed)) => panic!("the session bus closed"),
        }
    }
}

fn of_kind<'a>(evs: &'a [J], kind: &str, project: &str) -> Vec<&'a J> {
    evs.iter()
        .filter(|e| e["kind"] == kind && (e["projectId"] == project || e["project"] == project))
        .collect()
}

/// Drain the bus, then the presence events of `project` within `ms`.
async fn presence(rx: &mut broadcast::Receiver<SessionEvent>, project: &str, ms: u64) -> Vec<J> {
    events(rx, ms).await.into_iter().filter(|e| e["kind"] == "doc_presence_changed" && e["projectId"] == project).collect()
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

fn file_tab(id: &str, file: &str) -> J {
    json!({
        "id": id, "title": id, "mosaicTree": format!("pg-{id}"),
        "paneGroups": { format!("pg-{id}"): { "id": format!("pg-{id}"), "items": [{ "id": format!("it-{id}"), "type": "file-viewer", "filePath": file }], "activeItemIndex": 0 } },
        "locked": false,
    })
}

fn layout_of(id: &str) -> (J, i64) {
    let (raw, rev) = k2_core::db_ops::workspace_layout_load_with_revision(id, id).expect("layout");
    (serde_json::from_str(&raw.expect("a layout row")).expect("layout JSON"), rev)
}

/// The file-viewer paths of one column's tabs.
fn column_files(col: &J) -> Vec<String> {
    col.as_array()
        .expect("a column")
        .iter()
        .flat_map(|t| t["paneGroups"].as_object().into_iter().flat_map(|m| m.values()))
        .flat_map(|pg| pg["items"].as_array().into_iter().flatten())
        .filter(|i| i["type"] == "file-viewer")
        .map(|i| i["filePath"].as_str().expect("filePath").to_string())
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn agents_hold_docs_out_of_sight_and_people_see_them_by_their_rights() {
    // Which brand this binary was built for (the job checks it).
    println!("built brand: {} / {}", k2_core::brand::CLI_NAME, k2_core::brand::PRODUCT_NAME);
    let tmp = std::env::temp_dir().join(format!("k2-docs-held-{}-{}", std::process::id(), uuid::Uuid::new_v4()));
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
    tokio::task::spawn_blocking(|| {
        let after: std::collections::BTreeMap<String, bool> = [("markdown".to_string(), true)].into_iter().collect();
        k2_daemon::docs::cores::sync_multiplayer_cores(&after, "owner-token")
    })
    .await
    .expect("flip");
    assert!(k2_daemon::docs::cores::is_on("markdown"));

    let (a_id, a_dir) = seed(&tmp, "acme", &["notes.md", "plan.md", "split.md", "idle.md", "mine.md"]);
    let (b_id, _b_dir) = seed(&tmp, "bench", &["b.md"]);
    let (c_id, _c_dir) = seed(&tmp, "cove", &[]);
    let agent_a = passport(&a_id, "acme");
    let agent_b = passport(&b_id, "bench");
    let agent_c = passport(&c_id, "cove");
    let pid_a = format!("agent:{a_id}");
    let pid_b = format!("agent:{b_id}");
    let abs = |rel: &str| a_dir.join(rel).to_string_lossy().into_owned();

    // The saved layout: two columns. Column 1 shows split.md; each column
    // has a selected tab and column 1 is focused (old layouts carry these;
    // nothing here may move them).
    let seeded = json!({
        "version": 2,
        "tabs": [{ "id": "t-term", "title": "Chat", "mosaicTree": "p0", "paneGroups": { "p0": { "id": "p0", "items": [{ "id": "i0", "type": "terminal", "paneGroupId": "p0" }], "activeItemIndex": 0 } } }],
        "activeTabId": "t-term",
        "extraGroups": [{ "tabs": [file_tab("t-split", &abs("split.md"))], "activeTabId": "t-split" }],
        "activeGroupIndex": 1,
        "splitCount": 2,
    });
    match k2_core::db_ops::workspace_layout_save_cas(&a_id, &a_id, &seeded.to_string(), Some(0)).expect("seed layout") {
        k2_core::db_ops::LayoutSaveOutcome::Saved(_) => {}
        other => panic!("the seed layout wasn't saved: {other:?}"),
    }

    let mut rx = k2_daemon::session_events::subscribe();

    // ── 1. GET only; nothing held yet ──
    let (st, v) = call(port, "POST", "/cli/docs/held", OWNER, &format!("&workspace={a_id}"), None);
    assert_eq!(st, 405, "POST on the held list: {v}");
    let empty = held(port, OWNER, &a_id);
    assert_eq!(paths(&empty), Vec::<String>::new(), "{empty}");
    let r0 = empty["revision"].as_u64().unwrap_or_else(|| panic!("a revision: {empty}"));

    // ── 2. Three held joins inside the window: one event ──
    let t0 = Instant::now();
    for f in ["notes.md", "plan.md", "split.md"] {
        ok_call(port, "POST", "/cli/docs/open", &agent_a, "", Some(json!({ "path": f })));
    }
    let joined_in = t0.elapsed();
    let evs = presence(&mut rx, &a_id, 2_500).await;
    if joined_in < Duration::from_millis(400) {
        assert_eq!(evs.len(), 1, "three joins within {joined_in:?}: one coalesced event: {evs:?}");
    } else {
        assert!(!evs.is_empty() && evs.len() < 3, "three joins over {joined_in:?}: coalesced below three: {evs:?}");
    }
    let ev = evs.last().expect("an event");
    let r1 = ev["revision"].as_u64().unwrap_or_else(|| panic!("revision: {ev}"));
    assert!(r1 > r0, "the revision went up: {r0} -> {r1}");
    assert_eq!(ev["workspace"].as_str(), Some(a_dir.to_string_lossy().as_ref()), "{ev}");
    let wire = ev.to_string();
    for f in ["notes.md", "plan.md", "split.md"] {
        assert!(!wire.contains(f), "no file name in the event: {wire}");
    }

    // A person's held join and an agent's plain read are never listed.
    ok_call(port, "POST", "/cli/docs/open", OWNER, &format!("&workspace={a_id}"), Some(json!({ "path": "mine.md" })));
    ok_call(port, "GET", "/cli/docs/read", &agent_a, "&path=idle.md", None);

    let list = held(port, OWNER, &a_id);
    assert_eq!(paths(&list), ["notes.md", "plan.md", "split.md"], "agents' held docs only, by path: {list}");
    assert_eq!(list["revision"].as_u64(), Some(r1), "{list}");
    for f in ["notes.md", "plan.md"] {
        assert_eq!(doc(&list, f)["hasTab"], false, "{f}: {list}");
    }
    assert_eq!(doc(&list, "split.md")["hasTab"], true, "a tab in the second column counts: {list}");
    let a_notes = agent(doc(&list, "notes.md"), &pid_a).clone();
    assert_eq!(a_notes["name"], "acme", "{a_notes}");
    assert_eq!(a_notes["workspaceName"], "acme", "{a_notes}");
    assert_eq!(a_notes["sidecar"], J::Null, "{a_notes}");
    assert_eq!(a_notes["role"], "viewer", "{a_notes}");
    assert_eq!(a_notes["lastEditMs"], J::Null, "{a_notes}");
    assert_eq!(a_notes["claims"], 0, "{a_notes}");
    assert_eq!(a_notes["editing"], false, "{a_notes}");
    let opened_at = a_notes["openedAt"].as_u64().unwrap_or_else(|| panic!("openedAt: {a_notes}"));

    // `/cli/docs/who`: the agent's openedAt; the owner's own (an idle join
    // by this very call) has none; a person's held join has one.
    let who = ok_call(port, "GET", "/cli/docs/who", OWNER, &format!("&workspace={a_id}&path=notes.md"), None);
    let roster = who["roster"].as_array().unwrap_or_else(|| panic!("roster: {who}"));
    let row = |pid: &str| roster.iter().find(|r| r["pid"] == pid).unwrap_or_else(|| panic!("{pid} on {who}")).clone();
    assert_eq!(row(&pid_a)["openedAt"].as_u64(), Some(opened_at), "{who}");
    assert_eq!(row("person:owner")["openedAt"], J::Null, "an idle join has no openedAt: {who}");
    let mine = ok_call(port, "GET", "/cli/docs/who", OWNER, &format!("&workspace={a_id}&path=mine.md"), None);
    let owner_row = mine["roster"].as_array().expect("roster").iter().find(|r| r["pid"] == "person:owner").expect("owner").clone();
    assert!(owner_row["openedAt"].as_u64().is_some(), "a person's held join has one: {mine}");

    // ── 3. The privacy filter ──
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        WorkspaceRelation::create(&conn, &uuid::Uuid::new_v4().to_string(), &a_id, &b_id, "collaborator").expect("connect");
    }
    let rt = k2_daemon::docs::runtime().expect("runtime");
    let store = rt.store().expect("store");
    k2_daemon::docs::shares::put(
        &store,
        &k2_daemon::docs::shares::Share {
            owner: a_id.clone(),
            sharee: b_id.clone(),
            path: "notes.md".into(),
            folder: false,
            write: false,
            history: false,
            comment: false,
            by: "person:owner".into(),
            at_ms: 1,
        },
    )
    .expect("share");
    drop(store);
    let seen_by_b = held(port, &agent_b, &a_id);
    assert_eq!(paths(&seen_by_b), ["notes.md"], "only the shared doc: {seen_by_b}");
    let b_text = seen_by_b.to_string();
    for f in ["plan.md", "split.md"] {
        assert!(!b_text.contains(f), "nothing of a doc B can't read: {b_text}");
    }
    let (st, v) = call(port, "GET", "/cli/docs/held", &agent_c, &format!("&workspace={a_id}"), None);
    assert_eq!((st, code(&v)), (403, "not_connected"), "{v}");
    // B joins the shared doc held: it is listed as B, with its workspace.
    ok_call(port, "POST", "/cli/docs/open", &agent_b, &format!("&workspace={a_id}"), Some(json!({ "path": "notes.md" })));
    let _ = presence(&mut rx, &a_id, 1_500).await;
    let list = held(port, OWNER, &a_id);
    assert_eq!(agent(doc(&list, "notes.md"), &pid_b)["workspaceName"], "bench", "{list}");

    // ── 4. Editing and viewing; openedAt kept across edits ──
    ok_call(port, "POST", "/cli/docs/edit", &agent_a, "", Some(json!({ "path": "notes.md", "edits": [{ "after": 1, "text": "agent line" }] })));
    let evs = presence(&mut rx, &a_id, 2_500).await;
    assert!(!evs.is_empty(), "viewing -> editing is an event");
    let list = held(port, OWNER, &a_id);
    let a_notes = agent(doc(&list, "notes.md"), &pid_a);
    assert_eq!(a_notes["editing"], true, "{list}");
    assert!(a_notes["lastEditMs"].as_u64().is_some(), "{list}");
    assert_eq!(a_notes["openedAt"].as_u64(), Some(opened_at), "an edit keeps openedAt: {list}");
    // A second `doc open` keeps it too.
    ok_call(port, "POST", "/cli/docs/open", &agent_a, "", Some(json!({ "path": "notes.md" })));
    assert_eq!(agent(doc(&held(port, OWNER, &a_id), "notes.md"), &pid_a)["openedAt"].as_u64(), Some(opened_at));
    // A minute later on the docs' clock, with no edit: viewing, an event.
    let _ = presence(&mut rx, &a_id, 800).await;
    k2_daemon::docs::host::move_clock_ahead_for_tests(61_000);
    let evs = presence(&mut rx, &a_id, 3_000).await;
    assert!(!evs.is_empty(), "editing -> viewing after a minute is an event");
    let list = held(port, OWNER, &a_id);
    assert_eq!(agent(doc(&list, "notes.md"), &pid_a)["editing"], false, "{list}");

    // ── 5. doc open --tab ──
    let (before, rev_before) = layout_of(&a_id);
    let shown = ok_call(port, "POST", "/cli/docs/open", &agent_a, "", Some(json!({ "path": "plan.md", "tab": true })));
    assert_eq!(shown["tab"]["added"], true, "{shown}");
    let evs = events(&mut rx, 2_500).await;
    let orders = of_kind(&evs, "tab_order_changed", &a_id);
    assert_eq!(orders.len(), 1, "the layout save's own event: {evs:?}");
    assert!(!of_kind(&evs, "doc_presence_changed", &a_id).is_empty(), "plan.md has a tab now: {evs:?}");
    let (after, rev_after) = layout_of(&a_id);
    assert!(rev_after > rev_before, "a new revision");
    assert_eq!(shown["tab"]["revision"].as_i64(), Some(rev_after), "{shown}");
    assert_eq!(orders[0]["revision"].as_i64(), Some(rev_after), "{orders:?}");
    assert_eq!(column_files(&after["tabs"]), vec![abs("plan.md")], "at the end of the first column: {after}");
    assert_eq!(after["tabs"][0], before["tabs"][0], "the first column's tabs before it are as they were");
    for k in ["activeTabId", "extraGroups", "activeGroupIndex", "splitCount"] {
        assert_eq!(after[k], before[k], "{k}: no selection or focus changes");
    }
    assert_eq!(doc(&held(port, OWNER, &a_id), "plan.md")["hasTab"], true);
    // Again, and a file in another column: nothing, no event.
    for f in ["plan.md", "split.md"] {
        let again = ok_call(port, "POST", "/cli/docs/open", &agent_a, "", Some(json!({ "path": f, "tab": true })));
        assert_eq!((again["tab"]["added"].as_bool(), again["tab"]["already"].as_bool()), (Some(false), Some(true)), "{f}: {again}");
    }
    let evs = events(&mut rx, 1_500).await;
    assert!(of_kind(&evs, "tab_order_changed", &a_id).is_empty(), "no layout write: {evs:?}");
    assert_eq!(layout_of(&a_id), (after.clone(), rev_after), "the layout is untouched");
    // Another workspace's file (B holds A's shared notes.md): refused, nothing changes.
    let (st, v) = call(port, "POST", "/cli/docs/open", &agent_b, &format!("&workspace={a_id}"), Some(json!({ "path": "notes.md", "tab": true })));
    assert_eq!(
        (st, v["error"]["code"].as_str(), v["error"]["exit"].as_u64()),
        (403, Some("other_workspace"), Some(3)),
        "another workspace's --tab: {v}"
    );
    // Said first, from the request alone: a missing file and one not
    // shared with B are the same refusal, never a 404 or a share card.
    for f in ["missing.md", "plan.md"] {
        let (st, v) = call(port, "POST", "/cli/docs/open", &agent_b, &format!("&workspace={a_id}"), Some(json!({ "path": f, "tab": true })));
        assert_eq!(
            (st, v["error"]["code"].as_str(), v["error"]["exit"].as_u64()),
            (403, Some("other_workspace"), Some(3)),
            "another workspace's {f} with --tab: {v}"
        );
    }
    assert_eq!(layout_of(&a_id), (after, rev_after), "a refused --tab writes nothing");
    let (st, v) = call(port, "POST", "/cli/docs/open-for", &agent_a, "", Some(json!({ "path": "plan.md", "for": "owner", "tab": true })));
    assert_eq!((st, code(&v)), (400, "bad_request"), "--tab with --for: {v}");

    // ── 6. Leaving clears openedAt; opening again starts a new one ──
    let _ = events(&mut rx, 600).await;
    ok_call(port, "POST", "/cli/docs/leave", &agent_a, "", Some(json!({ "path": "notes.md" })));
    let evs = presence(&mut rx, &a_id, 2_500).await;
    assert!(!evs.is_empty(), "a leave is an event");
    let list = held(port, OWNER, &a_id);
    let notes = doc(&list, "notes.md");
    assert!(notes["agents"].as_array().expect("agents").iter().all(|a| a["id"] != pid_a.as_str()), "A left: {list}");
    let who = ok_call(port, "GET", "/cli/docs/who", OWNER, &format!("&workspace={a_id}&path=notes.md"), None);
    assert!(who["roster"].as_array().expect("roster").iter().all(|r| r["pid"] != pid_a.as_str()), "{who}");
    std::thread::sleep(Duration::from_millis(5));
    ok_call(port, "POST", "/cli/docs/open", &agent_a, "", Some(json!({ "path": "notes.md" })));
    let again = agent(doc(&held(port, OWNER, &a_id), "notes.md"), &pid_a)["openedAt"].as_u64().expect("openedAt");
    assert!(again > opened_at, "a new hold, a new openedAt: {opened_at} -> {again}");

    // ── 7. A path's answer: who else is live in it, and its type's switch ──
    let file = |token: &str, path: &str| ok_call(port, "GET", "/cli/docs/cores", token, &format!("&path={}", enc(path)), None)["file"].clone();
    let plan = abs("plan.md");
    let was = file(OWNER, &plan);
    assert_eq!((&was["typeOff"], &was["opensMultiplayer"]), (&json!(false), &json!(true)), "{was}");
    assert_eq!(was["live"], json!({ "others": 1, "lease": null }), "the agent holds plan.md: {was}");
    assert_eq!(file(&agent_a, &plan)["live"], json!({ "others": 0, "lease": null }), "itself isn't another");
    for (token, path, why) in [
        (agent_c.as_str(), plan.as_str(), "an agent that may not read it"),
        (agent_b.as_str(), plan.as_str(), "a connected agent it isn't shared with"),
        (OWNER, "plan.md", "a bare name is no one file"),
        (OWNER, &abs("nothere.md"), "no such file"),
    ] {
        assert_eq!(file(token, path)["live"], J::Null, "{why}");
    }
    // Markdown is off from now on: the open docs are written out and closed,
    // and the agent is refused, on every door. (The core was turned on past
    // the settings file above; the write says it too, so it stays on.)
    ok_call(port, "POST", "/cli/docs/edit", &agent_a, "", Some(json!({ "path": "plan.md", "edits": [{ "after": 1, "text": "right before" }] })));
    ok_call(port, "POST", "/cli/settings/update", OWNER, "", Some(json!({ "multiplayerCores": { "markdown": true }, "multiplayerTypesOff": { "markdown": ["markdown"] } })));
    assert!(std::fs::read_to_string(&plan).expect("plan").contains("right before"), "written out");
    let now = file(OWNER, &plan);
    assert_eq!((&now["on"], &now["typeOff"], &now["opensMultiplayer"], &now["live"]), (&json!(true), &json!(true), &json!(false), &J::Null), "{now}");
    assert_eq!(paths(&held(port, OWNER, &a_id)), Vec::<String>::new());
    for (method, route, q, body) in [
        ("GET", "/cli/docs/read", "&path=plan.md", None),
        ("GET", "/cli/docs/log", "&path=plan.md", None),
        ("POST", "/cli/docs/open", "", Some(json!({ "path": "plan.md" }))),
        ("POST", "/cli/docs/open", "", Some(json!({ "path": "idle.md", "tab": true }))),
        ("POST", "/cli/docs/edit", "", Some(json!({ "path": "plan.md", "edits": [{ "after": 1, "text": "no" }] }))),
        ("POST", "/cli/docs/new", "", Some(json!({ "path": "made.md" }))),
        ("POST", "/cli/docs/open-for", "", Some(json!({ "path": "plan.md", "for": "owner" }))),
        ("POST", "/cli/docs/export", "", Some(json!({ "path": "plan.md", "target": "as-is" }))),
    ] {
        let (st, v) = call(port, method, route, &agent_a, q, body);
        assert_eq!((st, code(&v), v["error"]["exit"].as_u64()), (403, "type_off", Some(3)), "{route}: {v}");
        assert_eq!(v["error"]["hint"], "Multiplayer is off for Markdown on this server. Edit the file the ordinary way.", "{route}");
    }
    assert!(!a_dir.join("made.md").exists(), "nothing is made");
    let (st, v) = call(port, "GET", "/cli/docs/read", OWNER, &format!("&workspace={a_id}&path=plan.md"), None);
    assert_eq!((st, code(&v)), (403, "type_off"), "a person's command too: {v}");
    // The file stays everyone's, the ordinary way.
    std::fs::write(&plan, "# plan.md\n\nby hand\n").expect("by hand");
    ok_call(port, "POST", "/cli/fs/write-file", OWNER, "", Some(json!({ "path": plan, "content": "# plan.md\n\nby the app\n" })));
    // On again: the next opening is live, with the file as it is now.
    ok_call(port, "POST", "/cli/settings/update", OWNER, "", Some(json!({ "multiplayerTypesOff": { "markdown": [] } })));
    let read = ok_call(port, "GET", "/cli/docs/read", &agent_a, "&path=plan.md", None);
    assert!(read.to_string().contains("by the app"), "{read}");

    // A whole-file kind: who holds it, unless that is the one who asks.
    ok_call(port, "POST", "/cli/settings/update", OWNER, "", Some(json!({ "multiplayerCores": { "markdown": true, "any-file": true } })));
    std::fs::write(a_dir.join("photo.png"), b"\x89PNG\r\n\x1a\nnot really").expect("photo");
    ok_call(port, "POST", "/cli/docs/open", &agent_a, "", Some(json!({ "path": "photo.png" })));
    ok_call(port, "POST", "/cli/docs/lease", &agent_a, "", Some(json!({ "path": "photo.png", "action": "acquire" })));
    let photo = abs("photo.png");
    let held_by = file(OWNER, &photo)["live"].clone();
    assert_eq!((&held_by["others"], &held_by["lease"]["name"]), (&json!(1), &json!("acme")), "{held_by}");
    assert!(held_by["lease"]["expiresMs"].as_u64().is_some(), "{held_by}");
    assert_eq!(file(&agent_a, &photo)["live"], json!({ "others": 0, "lease": null }), "its own lease");
    // Any call joins for a while: that is the caller too, not somebody else.
    ok_call(port, "GET", "/cli/docs/status", OWNER, &format!("&workspace={a_id}&path=photo.png"), None);
    assert_eq!(file(OWNER, &photo)["live"]["others"], json!(1), "the agent; not the owner's own idle visit");
    assert_eq!(file(&agent_a, &photo)["live"]["others"], json!(1), "and the agent sees the owner's");
    // The same file by another road: a link to the workspace, a `..`.
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&a_dir, tmp.join("alias")).expect("link");
        let alias = tmp.join("alias/photo.png").to_string_lossy().into_owned();
        assert_eq!(file(OWNER, &alias)["live"]["others"], json!(1), "through a link");
    }
    let round = tmp.join("bench/../acme/photo.png").to_string_lossy().into_owned();
    assert_eq!(file(OWNER, &round)["live"]["others"], json!(1), "round a corner");
}
