//! The person floor for shells (0.46.20), end to end through the real
//! dispatcher (`test_harness`): an Admin opens a plain shell tab, and a
//! Member login tries every route group against it. One test per group;
//! `scripts/test/shell-tab-agent-level-bites.sh` removes each dispatcher
//! call in turn and expects its group to fail.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use futures_util::StreamExt;
use serde_json::{json, Value};

use crate::test_harness;

const OWNER: &str = "owner-token-shell-floor-e2e";

struct Resp {
    status: u16,
    body: String,
}

fn http(port: u16, method: &str, path_and_query: &str, body: Option<&str>) -> Resp {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect to test daemon");
    stream
        .set_read_timeout(Some(Duration::from_secs(30)))
        .expect("read timeout");
    let req = match body {
        Some(b) => format!(
            "{method} {path_and_query} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{b}",
            b.len()
        ),
        None => format!("{method} {path_and_query} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"),
    };
    stream.write_all(req.as_bytes()).expect("write request");
    let mut raw = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => raw.extend_from_slice(&chunk[..n]),
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                panic!(
                    "{method} {path_and_query}: no EOF within 30s; got {:?}",
                    String::from_utf8_lossy(&raw)
                )
            }
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::UnexpectedEof
                ) =>
            {
                break
            }
            Err(e) => panic!("read response: {e:?}"),
        }
    }
    let text = String::from_utf8_lossy(&raw).to_string();
    let status = text
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or_else(|| panic!("{method} {path_and_query}: no status line in {text:?}"));
    let body = text
        .split_once("\r\n\r\n")
        .map(|(_, b)| b.to_string())
        .unwrap_or_default();
    Resp { status, body }
}

fn enc(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// The Member floor's answer: 403 `shell_tab_needs_admin`.
fn refused(what: &str, r: &Resp) {
    assert_eq!(r.status, 403, "{what}: {}", r.body);
    assert!(
        r.body.contains("shell_tab_needs_admin"),
        "{what}: {}",
        r.body
    );
}

fn block<R>(f: impl FnOnce() -> R) -> R {
    tokio::task::block_in_place(f)
}

struct Fx {
    _home: k2_core::test_env::TempHome,
    d: test_harness::TestDaemon,
    admin: String,
    member: String,
    ws: String,
    /// The Admin's live plain shell tab: its v2 key and session id.
    key: String,
    sid: String,
    /// The workspace's project id, and the shell tab's pane group.
    pid: String,
    pg: String,
}

impl Fx {
    async fn start() -> Fx {
        let home = k2_core::test_env::TempHome::new();
        let _ = k2_core::db::init_for_tests();
        let d = test_harness::start(OWNER).await;
        let short = &uuid::Uuid::new_v4().simple().to_string()[..10];
        let (admin_name, member_name) = (format!("ada{short}"), format!("mo{short}"));
        let (admin, member) = block(|| {
            use k2_core::connect_users::{self as cu, Role};
            for (name, role) in [(&admin_name, Role::Admin), (&member_name, Role::Member)] {
                cu::add_user(name, "a-long-password-1").expect("add");
                cu::set_role(name, role).expect("role");
            }
            (
                cu::create_session(&admin_name),
                cu::create_session(&member_name),
            )
        });
        let ws = home.path().join(format!("ws-floor-{short}"));
        std::fs::create_dir_all(&ws).expect("workspace dir");
        let ws = dunce::canonicalize(&ws)
            .expect("canonical")
            .to_string_lossy()
            .into_owned();
        // A registered workspace: the companion list only shows sessions
        // whose folder is one.
        block(|| {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.execute(
                "INSERT INTO projects (id, name, path) VALUES (?1, ?2, ?3)",
                rusqlite::params![format!("p-floor-{short}"), format!("ws-floor-{short}"), ws],
            )
            .expect("register the workspace");
        });
        let key = format!("tab-floor{short}");
        let r = block(|| {
            http(
                d.port,
                "POST",
                &format!("/cli/sessions/v2/spawn?token={}", enc(&admin)),
                Some(&json!({ "agent_name": key, "cwd": ws }).to_string()),
            )
        });
        assert_eq!(r.status, 200, "the Admin's shell tab: {}", r.body);
        let v: Value = serde_json::from_str(&r.body).expect("json");
        let sid = v["sessionId"].as_str().expect("its session id").to_string();
        assert_eq!(
            crate::session_origin::of(&k2_core::session::SessionId::parse(&sid).expect("uuid")),
            Some(crate::session_origin::SessionOrigin::PersonShellTab),
            "a plain shell tab"
        );
        Fx {
            _home: home,
            d,
            admin,
            member,
            ws,
            pid: format!("p-floor-{short}"),
            pg: format!("floor{short}"),
            key,
            sid,
        }
    }

    fn get(&self, token: &str, route: &str, q: &[(&str, &str)]) -> Resp {
        let mut path = format!("{route}?token={}", enc(token));
        for (k, v) in q {
            path.push_str(&format!("&{k}={}", enc(v)));
        }
        block(|| http(self.d.port, "GET", &path, None))
    }

    fn post(&self, token: &str, route: &str, q: &[(&str, &str)], body: Option<Value>) -> Resp {
        let mut path = format!("{route}?token={}", enc(token));
        for (k, v) in q {
            path.push_str(&format!("&{k}={}", enc(v)));
        }
        let body = body.map(|b| b.to_string());
        block(|| http(self.d.port, "POST", &path, body.as_deref()))
    }

    /// A saved layout with one tab holding the Admin's shell tab's pane
    /// group (a `workspaces` row first: the layout names one). Its tab id.
    fn save_tab_layout(&self) -> String {
        let tab = format!("t-{}", self.pg);
        let layout = json!({ "tabs": [{ "id": tab, "title": "x", "paneGroups": self.shell_panes() }] });
        let wid = self.workspace_row();
        self.save_layout(&wid, &layout);
        tab
    }

    /// A tab's `paneGroups` holding the Admin's shell tab's pane group.
    fn shell_panes(&self) -> Value {
        let mut panes = serde_json::Map::new();
        panes.insert(self.pg.clone(), json!({}));
        Value::Object(panes)
    }

    /// The `workspaces` row a tab layout and a desktop name, with no tab
    /// layout saved yet. Its id.
    fn workspace_row(&self) -> String {
        let wid = format!("w-{}", self.pg);
        block(|| {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.execute(
                "INSERT INTO workspaces (id, project_id, name) VALUES (?1, ?2, 'floor')",
                rusqlite::params![wid, self.pid],
            )
            .expect("workspace row");
        });
        wid
    }

    /// Save workspace `wid`'s tab layout.
    fn save_layout(&self, wid: &str, layout: &Value) {
        let layout = layout.to_string();
        block(|| k2_core::db_ops::workspace_layout_save(&self.pid, wid, &layout).expect("layout"));
    }

    fn admin_tab_alive(&self) -> bool {
        crate::v2_session_map::lookup_by_agent_name(&self.key).is_some_and(|s| s.is_child_alive())
    }
}

impl Drop for Fx {
    fn drop(&mut self) {
        if let Some(s) = crate::v2_session_map::unregister(&self.key) {
            s.kill();
        }
    }
}

/// Group 1: starting a session. A Member can't replace the Admin's shell
/// tab through v2 spawn (it stays alive), create a terminal under its id,
/// or name a `terminal-…` key on terminal spawn.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_group_create_and_spawn() {
    let f = Fx::start().await;
    for command in ["claude", "python3"] {
        let r = f.post(
            &f.member,
            "/cli/sessions/v2/spawn",
            &[],
            Some(json!({ "agent_name": f.key, "cwd": f.ws, "command": command })),
        );
        refused(&format!("v2 spawn {command} under the Admin's key"), &r);
        assert!(
            f.admin_tab_alive(),
            "the Admin's tab still runs after {command}"
        );
    }
    let r = f.post(
        &f.member,
        "/cli/terminal/create",
        &[],
        Some(json!({ "id": f.sid, "cwd": f.ws, "command": "claude" })),
    );
    refused("create under the Admin's id", &r);
    let r = f.post(
        &f.member,
        "/cli/terminal/spawn",
        &[
            ("project", &f.ws),
            ("agent", "terminal-0123abcd"),
            ("command", "claude"),
        ],
        None,
    );
    refused("terminal spawn under a caller's terminal key", &r);
    assert!(f.admin_tab_alive());
    // attach_only answers with the live session only to someone who may
    // use it.
    let attach = json!({ "agent_name": f.key, "cwd": f.ws, "attach_only": true });
    let r = f.post(&f.member, "/cli/sessions/v2/spawn", &[], Some(attach.clone()));
    refused("v2 spawn attach_only under the Admin's key", &r);
    assert!(!r.body.contains(&f.sid), "no session id: {}", r.body);
    let r = f.post(&f.admin, "/cli/sessions/v2/spawn", &[], Some(attach));
    assert_eq!(r.status, 200, "the Admin attaches: {}", r.body);
    assert!(r.body.contains(&f.sid) && r.body.contains("attachOnly"), "{}", r.body);
}

/// Group 2: typing. terminal/write, send-message, the grid socket, and
/// workspace/msg naming the tab's session (a command line is refused, a
/// message isn't typed in; the GET form answers 405).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_group_write_send_grid() {
    let f = Fx::start().await;
    let mark = "K2MSGFLOORMARK";
    let text = format!("echo {mark}");
    refused(
        "workspace/msg with a command line",
        &f.post(&f.member, "/cli/workspace/msg", &[("workspace", &f.sid), ("text", &text), ("command", "echo x")], None),
    );
    let r = f.post(&f.member, "/cli/workspace/msg", &[("workspace", &f.sid), ("text", &text), ("wake", "false")], None);
    assert_eq!(r.status, 200, "workspace/msg: {}", r.body);
    let v: Value = serde_json::from_str(&r.body).expect("json");
    assert_eq!(
        (v["success"].as_bool(), v["reason"].as_str()),
        (Some(false), Some(crate::v2_spawn::SHELL_TAB_NEEDS_ADMIN)),
        "workspace/msg: {v}"
    );
    // The GET form is POST-only now (405 before any arm).
    let r = f.get(&f.member, "/cli/workspace/msg", &[("workspace", &f.sid), ("text", &text)]);
    assert_eq!(r.status, 405, "workspace/msg GET: {}", r.body);
    // awareness/publish keys a signal by a free string: the Admin's tab
    // key. The session writer refuses the Member's bytes; an Admin's go in.
    k2_core::awareness::set_inject_provider(Box::new(crate::providers::DaemonInjectProvider));
    let amark = "K2AWAREFLOORMARK";
    let signal = |text: &str| {
        use k2_core::awareness::{AgentAddress, AgentSignal, SignalKind, WorkspaceId};
        let s = AgentSignal::new(
            AgentAddress::Agent { workspace: WorkspaceId("floor-sender".into()), name: "x".into() },
            AgentAddress::Agent { workspace: WorkspaceId(f.key.clone()), name: "x".into() },
            SignalKind::Msg { text: text.into() },
        );
        serde_json::to_value(&s).expect("signal json")
    };
    let r = f.post(&f.member, "/cli/awareness/publish", &[], Some(signal(&format!("echo {amark}"))));
    assert_eq!(r.status, 200, "awareness/publish: {}", r.body);
    let v: Value = serde_json::from_str(&r.body).expect("json");
    assert_eq!(v["injected_to_pty"], json!(false), "the Member's signal: {v}");
    let r = f.post(&f.admin, "/cli/awareness/publish", &[], Some(signal("an Admin's note")));
    let v: Value = serde_json::from_str(&r.body).expect("json");
    assert_eq!(v["injected_to_pty"], json!(true), "the Admin's signal: {v}");
    tokio::time::sleep(Duration::from_millis(500)).await;
    let screen = crate::v2_session_map::lookup_by_agent_name(&f.key).expect("live").visible_text_rows().join("\n");
    assert!(!screen.contains(mark) && !screen.contains(amark), "nothing of the Member's reached the Admin's tab: {screen}");
    refused(
        "write",
        &f.post(
            &f.member,
            "/cli/terminal/write",
            &[("id", &f.sid), ("message", "echo hi")],
            None,
        ),
    );
    refused(
        "send-message",
        &f.post(
            &f.member,
            "/cli/terminal/send-message",
            &[],
            Some(json!({ "session_id": f.sid, "text": "hi" })),
        ),
    );
    refused(
        "grid",
        &f.get(&f.member, "/cli/sessions/grid", &[("session", &f.sid)]),
    );
}

/// The session writer's scope reaches inside the request's boxed future
/// (dispatcher: `write_floor::scope(Box::pin(handle_one_request(..)))`):
/// on a TCP request with no route gate in front of the write
/// (awareness/publish keys its signal by a free string, here the Admin's
/// shell tab), the writer still sees the acting login. The Member's bytes
/// are refused at the writer, the Admin's go in, and nothing of the
/// Member's reaches the tab.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_the_session_writer_sees_the_login_inside_the_boxed_request() {
    let f = Fx::start().await;
    k2_core::awareness::set_inject_provider(Box::new(crate::providers::DaemonInjectProvider));
    let mark = "K2BOXEDSCOPEMARK";
    let signal = |text: &str| {
        use k2_core::awareness::{AgentAddress, AgentSignal, SignalKind, WorkspaceId};
        let s = AgentSignal::new(
            AgentAddress::Agent { workspace: WorkspaceId("boxed-sender".into()), name: "x".into() },
            AgentAddress::Agent { workspace: WorkspaceId(f.key.clone()), name: "x".into() },
            SignalKind::Msg { text: text.into() },
        );
        serde_json::to_value(&s).expect("signal json")
    };
    let r = f.post(&f.member, "/cli/awareness/publish", &[], Some(signal(&format!("echo {mark}"))));
    assert_eq!(r.status, 200, "awareness/publish (Member): {}", r.body);
    let v: Value = serde_json::from_str(&r.body).expect("json");
    assert_eq!(v["injected_to_pty"], json!(false), "the writer saw the Member's login: {v}");
    let r = f.post(&f.admin, "/cli/awareness/publish", &[], Some(signal("an Admin's boxed-scope note")));
    assert_eq!(r.status, 200, "awareness/publish (Admin): {}", r.body);
    let v: Value = serde_json::from_str(&r.body).expect("json");
    assert_eq!(v["injected_to_pty"], json!(true), "an Admin's signal goes in: {v}");
    tokio::time::sleep(Duration::from_millis(500)).await;
    let screen = crate::v2_session_map::lookup_by_agent_name(&f.key).expect("live").visible_text_rows().join("\n");
    assert!(!screen.contains(mark), "nothing of the Member's reached the Admin's tab: {screen}");
}

/// Group 3: reading. terminal/read, the subscribe and bytes streams, and
/// the session events socket (the Admin sees a new shell tab, the Member
/// doesn't).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_group_read_subscribe_events() {
    let f = Fx::start().await;
    refused(
        "read",
        &f.get(&f.member, "/cli/terminal/read", &[("id", &f.sid)]),
    );
    refused(
        "subscribe",
        &f.get(&f.member, "/cli/sessions/subscribe", &[("session", &f.sid)]),
    );
    refused(
        "bytes",
        &f.get(&f.member, "/cli/sessions/bytes", &[("session", &f.sid)]),
    );

    let url = |tok: &str| {
        format!(
            "ws://127.0.0.1:{}/cli/sessions/events?token={}&path={}",
            f.d.port,
            enc(tok),
            enc(&f.ws)
        )
    };
    let (mut admin_ws, _) = tokio_tungstenite::connect_async(url(&f.admin))
        .await
        .expect("admin events");
    let (mut member_ws, _) = tokio_tungstenite::connect_async(url(&f.member))
        .await
        .expect("member events");
    // Both hellos first.
    for ws in [&mut admin_ws, &mut member_ws] {
        let first = tokio::time::timeout(Duration::from_secs(10), ws.next())
            .await
            .expect("hello in time")
            .expect("open")
            .expect("frame");
        assert!(
            first.to_text().expect("text").contains("hello"),
            "{first:?}"
        );
    }
    let second_key = format!("{}-2", f.key);
    let r = f.post(
        &f.admin,
        "/cli/sessions/v2/spawn",
        &[],
        Some(json!({ "agent_name": second_key, "cwd": f.ws })),
    );
    assert_eq!(r.status, 200, "{}", r.body);
    let second: Value = serde_json::from_str(&r.body).expect("json");
    let second_sid = second["sessionId"].as_str().expect("id").to_string();
    assert!(
        saw_added(&mut admin_ws, &second_sid, 15).await,
        "the Admin sees its new shell tab"
    );
    assert!(
        !saw_added(&mut member_ws, &second_sid, 3).await,
        "the Member never sees another person's shell tab"
    );
    if let Some(s) = crate::v2_session_map::unregister(&second_key) {
        s.kill();
    }
    // A title for the Admin's shell tab reaches the Admin's socket only.
    let tab = f.save_tab_layout();
    let r = f.post(&f.admin, "/cli/workspace/set-tab-title", &[], Some(json!({ "project": f.ws, "tabId": tab, "title": "vim secrets.env" })));
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(saw_frame(&mut admin_ws, "tab_title_changed", &tab, 15).await, "the Admin sees its tab's title");
    assert!(!saw_frame(&mut member_ws, "tab_title_changed", &tab, 3).await, "the Member never sees it");
}

/// Group 6: a published service's command line (`publish/run --cmd`)
/// runs as the server's user, so a Member's is refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_group_publish_cmd() {
    let f = Fx::start().await;
    let q = [("project", f.ws.as_str()), ("name", "floorsvc"), ("cmd", "true"), ("port", "45981")];
    refused("publish run with a command line", &f.post(&f.member, "/cli/publish/run", &q, None));
}

/// Group 7: the body routes (kill, resize, kill-foreground, scroll,
/// set-focus, lifecycle-write) on the Admin's tab, compose history (only
/// the Member's own lines) and tab titles (the Admin's shell tab's title
/// is left out, and the Member can't rename it).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_group_body_routes_history_titles() {
    let f = Fx::start().await;
    let body = json!({ "id": f.sid, "cols": 40, "rows": 10, "lines": 1, "focused": true, "data": "echo hi\n" });
    for route in [
        "/cli/terminal/kill",
        "/cli/terminal/resize",
        "/cli/terminal/kill-foreground",
        "/cli/terminal/scroll",
        "/cli/terminal/set-focus",
        "/cli/terminal/lifecycle-write",
    ] {
        refused(route, &f.post(&f.member, route, &[], Some(body.clone())));
        assert!(f.admin_tab_alive(), "{route}: the Admin's tab still runs");
    }

    let line = "the Admin's own line";
    block(|| k2_core::workspace_compose_history::record_compose_send(&f.pid, line, "someone-else").expect("record"));
    let q = [("workspace_path", f.ws.as_str())];
    let admin = f.get(&f.admin, "/cli/terminal/compose-history", &q);
    assert!(admin.body.contains(line), "the Admin's history: {}", admin.body);
    let member = f.get(&f.member, "/cli/terminal/compose-history", &q);
    assert_eq!(member.status, 200, "{}", member.body);
    assert!(!member.body.contains(line), "the Member's history: {}", member.body);

    let tab = f.save_tab_layout();
    let title = "ssh prod-db";
    let r = f.post(&f.admin, "/cli/workspace/set-tab-title", &[], Some(json!({ "project": f.ws, "tabId": tab, "title": title })));
    assert_eq!(r.status, 200, "the Admin names its tab: {}", r.body);
    let q = [("project", f.ws.as_str())];
    let admin = f.get(&f.admin, "/cli/workspace/tab-titles", &q);
    assert!(admin.body.contains(title), "the Admin's titles: {}", admin.body);
    let member = f.get(&f.member, "/cli/workspace/tab-titles", &q);
    assert_eq!(member.status, 200, "{}", member.body);
    assert!(!member.body.contains(title), "the Member's titles: {}", member.body);
    refused(
        "rename the Admin's tab",
        &f.post(&f.member, "/cli/workspace/set-tab-title", &[], Some(json!({ "project": f.ws, "tabId": tab, "title": "mine" }))),
    );
}

/// Group 8: a Thread post naming the Admin's shell tab's session. A shell
/// tab's session id isn't a Thread address (404 for anyone), so nothing is
/// queued for the lane and nothing reaches the tab.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_group_thread_lane() {
    let f = Fx::start().await;
    let screen = || crate::v2_session_map::lookup_by_agent_name(&f.key).expect("live").visible_text_rows().join("\n");
    let mark = "K2THREADFLOORMEMBER";
    let r = f.post(&f.member, "/cli/thread/post", &[("addr", &f.sid), ("text", &format!("echo {mark}"))], None);
    assert_eq!(r.status, 404, "the Member's post: {}", r.body);
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(!screen().contains(mark), "the Member's post reached the tab: {}", screen());
}

type EventsSocket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// Did `session_added` for `sid` arrive on `ws` within `secs`?
async fn saw_added(ws: &mut EventsSocket, sid: &str, secs: u64) -> bool {
    saw_frame(ws, "session_added", sid, secs).await
}

/// Did a `kind` frame naming `needle` arrive on `ws` within `secs`?
async fn saw_frame(ws: &mut EventsSocket, kind: &str, needle: &str, secs: u64) -> bool {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(secs);
    while let Ok(Some(Ok(msg))) = tokio::time::timeout_at(deadline, ws.next()).await {
        if msg.to_text().is_ok_and(|t| t.contains(kind) && t.contains(needle)) {
            return true;
        }
    }
    false
}

/// Group 4: disrupting. v2 close and refresh (with a decoy id), pin-size,
/// sessions/resize and sessions/label. The Admin's tab stays alive.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_group_close_refresh_pin_resize_label() {
    let f = Fx::start().await;
    let decoy = k2_core::session::SessionId::new().to_string();
    refused(
        "close",
        &f.post(
            &f.member,
            "/cli/sessions/v2/close",
            &[],
            Some(json!({ "id": decoy, "agent_name": f.key, "force": true })),
        ),
    );
    refused(
        "refresh",
        &f.post(
            &f.member,
            "/cli/sessions/v2/refresh",
            &[],
            Some(json!({ "agent_name": f.key })),
        ),
    );
    refused(
        "pin-size",
        &f.post(
            &f.member,
            "/cli/terminal/pin-size",
            &[],
            Some(json!({ "session": f.sid, "cols": 40, "rows": 10 })),
        ),
    );
    refused(
        "resize",
        &f.post(
            &f.member,
            "/cli/sessions/resize",
            &[("id", &f.sid), ("cols", "40"), ("rows", "10")],
            None,
        ),
    );
    refused(
        "label",
        &f.post(
            &f.member,
            "/cli/sessions/label",
            &[("id", &f.sid), ("label", "mine now")],
            None,
        ),
    );
    assert!(f.admin_tab_alive(), "the Admin's tab still runs");
}

/// Group 5: listings. The Member's lists leave the Admin's shell tab out;
/// the Admin's include it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_group_listings() {
    let f = Fx::start().await;
    for (route, q) in [
        (
            "/cli/sessions/list-for-workspace",
            vec![("path", f.ws.as_str())],
        ),
        ("/cli/agents/running", vec![]),
        ("/cli/companion/sessions", vec![]),
    ] {
        let admin = f.get(&f.admin, route, &q);
        assert_eq!(admin.status, 200, "{route}: {}", admin.body);
        assert!(
            admin.body.contains(&f.sid),
            "{route}: the Admin's list has its tab"
        );
        let member = f.get(&f.member, route, &q);
        assert_eq!(member.status, 200, "{route}: {}", member.body);
        assert!(
            !member.body.contains(&f.sid),
            "{route}: the Member's list leaves it out: {}",
            member.body
        );
    }
    let r = f.get(
        &f.member,
        "/cli/sessions/lookup-by-agent",
        &[("agent", &f.key)],
    );
    assert_eq!(r.status, 200, "{}", r.body);
    let v: Value = serde_json::from_str(&r.body).expect("json");
    assert_eq!(
        (v["sessionId"].clone(), v["sessionAlive"].clone()),
        (Value::Null, json!(false)),
        "{v}"
    );
}

/// The first `desktop_changed` frame on `ws` within `secs`, parsed.
async fn desktop_frame(ws: &mut EventsSocket, secs: u64) -> Option<Value> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(secs);
    while let Ok(Some(Ok(msg))) = tokio::time::timeout_at(deadline, ws.next()).await {
        if let Ok(v) = serde_json::from_str::<Value>(msg.to_text().unwrap_or("")) {
            if v["kind"] == "desktop_changed" {
                return Some(v);
            }
        }
    }
    None
}

/// The window ids in a desktop state.
fn window_ids(state: &Value) -> Vec<String> {
    state["windows"].as_object().map(|m| m.keys().cloned().collect()).unwrap_or_default()
}

/// Desktop mode's shared layout keeps the floor: a Member never sees the
/// Admin's shell tab's window (the `desktop_changed` frame, load, load-all
/// and its own op's answer) and can't arrange it (403, nothing written).
/// Drawer windows (`app:*`) always show. The Admin and the owner see and
/// move it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn guard_desktop_layout_leaves_anothers_shell_tab_out() {
    let f = Fx::start().await;
    let tab = f.save_tab_layout();
    let wid = format!("w-{}", f.pg);
    block(|| {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("UPDATE projects SET desktop_mode = 1 WHERE id = ?1", rusqlite::params![f.pid]).expect("Desktop mode on");
    });
    let url = |tok: &str| format!("ws://127.0.0.1:{}/cli/sessions/events?token={}&path={}", f.d.port, enc(tok), enc(&f.ws));
    let (mut admin_ws, _) = tokio_tungstenite::connect_async(url(&f.admin)).await.expect("admin events");
    let (mut member_ws, _) = tokio_tungstenite::connect_async(url(&f.member)).await.expect("member events");
    for ws in [&mut admin_ws, &mut member_ws] {
        let first = tokio::time::timeout(Duration::from_secs(10), ws.next()).await.expect("hello in time").expect("open").expect("frame");
        assert!(first.to_text().expect("text").contains("hello"), "{first:?}");
    }
    let op = |tok: &str, ops: Value| f.post(tok, "/cli/workspace-layouts/desktop/op", &[], Some(json!({ "projectId": f.pid, "workspaceId": wid, "ops": ops })));
    let r = op(&f.admin, json!([{ "op": "place", "id": tab, "r": [0.1, 0.1, 0.5, 0.5] }, { "op": "place", "id": "app:files", "r": [0.5, 0.5, 0.4, 0.4] }]));
    assert_eq!(r.status, 200, "the Admin places its tab: {}", r.body);

    let both = vec!["app:files".to_string(), tab.clone()];
    let admin = desktop_frame(&mut admin_ws, 15).await.expect("the Admin's desktop_changed");
    assert_eq!(window_ids(&admin["state"]), both, "the Admin's frame: {admin}");
    let member = desktop_frame(&mut member_ws, 15).await.expect("the Member's desktop_changed");
    assert_eq!(window_ids(&member["state"]), vec!["app:files".to_string()], "the Member's frame: {member}");

    let q = [("project_id", f.pid.as_str()), ("workspace_id", wid.as_str())];
    let load = |tok: &str| {
        let r = f.get(tok, "/cli/workspace-layouts/desktop/load", &q);
        assert_eq!(r.status, 200, "load: {}", r.body);
        serde_json::from_str::<Value>(&r.body).expect("json")
    };
    let load_all = |tok: &str| {
        let r = f.get(tok, "/cli/workspace-layouts/desktop/load-all", &[]);
        assert_eq!(r.status, 200, "load-all: {}", r.body);
        let v: Value = serde_json::from_str(&r.body).expect("json");
        v.as_array().expect("array").iter().find(|row| row["projectId"] == f.pid.as_str()).expect("this project's row").clone()
    };
    for tok in [f.admin.as_str(), OWNER] {
        assert_eq!(window_ids(&load(tok)["state"]), both, "load sees the tab");
        assert_eq!(window_ids(&load_all(tok)["state"]), both, "load-all sees the tab");
    }
    assert_eq!(window_ids(&load(&f.member)["state"]), vec!["app:files".to_string()], "the Member's load");
    assert_eq!(window_ids(&load_all(&f.member)["state"]), vec!["app:files".to_string()], "the Member's load-all");

    for ops in [
        json!([{ "op": "move", "id": tab, "r": [0, 0, 1, 1] }]),
        json!([{ "op": "min", "id": tab, "on": true }]),
        json!([{ "op": "forget", "id": tab }]),
        json!([{ "op": "pin", "on": true }, { "op": "slot", "id": tab, "slot": "l" }]),
    ] {
        let r = op(&f.member, ops.clone());
        assert_eq!(r.status, 403, "the Member's {ops}: {}", r.body);
    }
    assert_eq!(load(&f.admin)["revision"], 1, "the Member's refused ops wrote nothing");
    let r = op(&f.member, json!([{ "op": "min", "id": "app:files", "on": true }]));
    assert_eq!(r.status, 200, "the Member arranges a drawer window: {}", r.body);
    let v: Value = serde_json::from_str(&r.body).expect("json");
    assert_eq!(window_ids(&v["state"]), vec!["app:files".to_string()], "the Member's op answer: {v}");

    let r = op(&f.admin, json!([{ "op": "move", "id": tab, "r": [0.2, 0.2, 0.5, 0.5] }]));
    assert_eq!(r.status, 200, "the Admin moves it: {}", r.body);
    let r = op(OWNER, json!([{ "op": "slot", "id": tab, "slot": "l" }]));
    assert_eq!(r.status, 200, "the owner snaps it: {}", r.body);
    assert_eq!(load(&f.admin)["state"]["windows"][&tab]["slot"], "l");
}

/// A second login at `role`: its session token.
fn add_login(prefix: &str, role: k2_core::connect_users::Role) -> String {
    let name = format!("{prefix}{}", &uuid::Uuid::new_v4().simple().to_string()[..10]);
    block(|| {
        use k2_core::connect_users as cu;
        cu::add_user(&name, "a-long-password-1").expect("add");
        cu::set_role(&name, role).expect("role");
        cu::create_session(&name)
    })
}

/// The window ids in a desktop state, sorted.
fn ids(state: &Value) -> Vec<String> {
    let mut v = window_ids(state);
    v.sort();
    v
}

fn sorted(names: &[&str]) -> Vec<String> {
    let mut v: Vec<String> = names.iter().map(|s| s.to_string()).collect();
    v.sort();
    v
}

impl Fx {
    /// Desktop mode on for the workspace's project.
    fn desktop_on(&self) {
        block(|| {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.execute("UPDATE projects SET desktop_mode = 1 WHERE id = ?1", rusqlite::params![self.pid]).expect("Desktop mode on");
        });
    }

    /// `tok`'s `/cli/sessions/events` socket for the workspace, past its
    /// hello.
    async fn events(&self, tok: &str) -> EventsSocket {
        let url = format!("ws://127.0.0.1:{}/cli/sessions/events?token={}&path={}", self.d.port, enc(tok), enc(&self.ws));
        let (mut ws, _) = tokio_tungstenite::connect_async(url).await.expect("events socket");
        let first = tokio::time::timeout(Duration::from_secs(10), ws.next()).await.expect("hello in time").expect("open").expect("frame");
        assert!(first.to_text().expect("text").contains("hello"), "{first:?}");
        ws
    }

    fn desk_op(&self, tok: &str, wid: &str, ops: Value) -> Resp {
        self.post(tok, "/cli/workspace-layouts/desktop/op", &[], Some(json!({ "projectId": self.pid, "workspaceId": wid, "ops": ops })))
    }

    /// `tok`'s `desktop/load` state for workspace `wid`.
    fn desk_load(&self, tok: &str, wid: &str) -> Value {
        let r = self.get(tok, "/cli/workspace-layouts/desktop/load", &[("project_id", self.pid.as_str()), ("workspace_id", wid)]);
        assert_eq!(r.status, 200, "load: {}", r.body);
        serde_json::from_str::<Value>(&r.body).expect("json")["state"].clone()
    }

    /// `tok`'s `desktop/load-all` state for workspace `wid`.
    fn desk_load_all(&self, tok: &str, wid: &str) -> Value {
        let r = self.get(tok, "/cli/workspace-layouts/desktop/load-all", &[]);
        assert_eq!(r.status, 200, "load-all: {}", r.body);
        let v: Value = serde_json::from_str(&r.body).expect("json");
        v.as_array()
            .expect("array")
            .iter()
            .find(|row| row["projectId"] == self.pid.as_str() && row["workspaceId"] == wid)
            .expect("this workspace's row")["state"]
            .clone()
    }
}

/// The floor walks every column of the tab layout: another person's shell
/// tab held in a split column (`extraGroups`) is left out of a Member's
/// `desktop_changed`, load and load-all, and a Member's op naming it is
/// refused. A plain tab in column 0 and drawer windows show. The Admin and
/// the owner see it all.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn guard_desktop_layout_leaves_anothers_shell_tab_in_a_split_column_out() {
    let f = Fx::start().await;
    let wid = f.workspace_row();
    let (tab, plain) = (format!("t-{}", f.pg), format!("t-plain-{}", f.pg));
    f.save_layout(&wid, &json!({
        "version": 2,
        "tabs": [{ "id": plain, "title": "notes", "paneGroups": {} }],
        "extraGroups": [{ "tabs": [{ "id": tab, "title": "x", "paneGroups": f.shell_panes() }] }]
    }));
    f.desktop_on();
    let (mut admin_ws, mut member_ws) = (f.events(&f.admin).await, f.events(&f.member).await);
    let r = f.desk_op(&f.admin, &wid, json!([
        { "op": "place", "id": tab, "r": [0.1, 0.1, 0.5, 0.5] },
        { "op": "place", "id": plain, "r": [0.2, 0.2, 0.5, 0.5] },
        { "op": "place", "id": "app:files", "r": [0.5, 0.5, 0.4, 0.4] }
    ]));
    assert_eq!(r.status, 200, "the Admin places them: {}", r.body);

    let all = sorted(&["app:files", plain.as_str(), tab.as_str()]);
    let seen = sorted(&["app:files", plain.as_str()]);
    let admin = desktop_frame(&mut admin_ws, 15).await.expect("the Admin's desktop_changed");
    assert_eq!(ids(&admin["state"]), all, "the Admin's frame: {admin}");
    let member = desktop_frame(&mut member_ws, 15).await.expect("the Member's desktop_changed");
    assert_eq!(ids(&member["state"]), seen, "the Member's frame: {member}");
    for tok in [f.admin.as_str(), OWNER] {
        assert_eq!(ids(&f.desk_load(tok, &wid)), all, "load sees the split column's tab");
        assert_eq!(ids(&f.desk_load_all(tok, &wid)), all, "load-all sees the split column's tab");
    }
    assert_eq!(ids(&f.desk_load(&f.member, &wid)), seen, "the Member's load");
    assert_eq!(ids(&f.desk_load_all(&f.member, &wid)), seen, "the Member's load-all");

    for ops in [
        json!([{ "op": "move", "id": tab, "r": [0, 0, 1, 1] }]),
        json!([{ "op": "min", "id": tab, "on": true }]),
        json!([{ "op": "forget", "id": tab }]),
    ] {
        let r = f.desk_op(&f.member, &wid, ops.clone());
        assert_eq!(r.status, 403, "the Member's {ops}: {}", r.body);
    }
    let r = f.desk_op(&f.member, &wid, json!([{ "op": "min", "id": plain, "on": true }]));
    assert_eq!(r.status, 200, "the Member arranges the plain tab: {}", r.body);
    let v: Value = serde_json::from_str(&r.body).expect("json");
    assert_eq!(ids(&v["state"]), seen, "the Member's op answer: {v}");
    assert_eq!(ids(&f.desk_load(OWNER, &wid)), all, "the refused ops wrote nothing");
}

/// A new tab's `place` lands before its tab layout is saved. Until a saved
/// layout holds it, a window the Admin (or the owner) placed is left out
/// of a Member's `desktop_changed`, load and load-all (fail closed); the
/// Admin and the owner see it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn guard_desktop_hides_a_new_tab_from_members_until_its_layout_is_saved() {
    let f = Fx::start().await;
    let wid = f.workspace_row();
    f.desktop_on();
    let (mut admin_ws, mut member_ws) = (f.events(&f.admin).await, f.events(&f.member).await);
    let (fresh, owners) = (format!("t-new-{}", f.pg), format!("t-owner-{}", f.pg));
    let r = f.desk_op(&f.admin, &wid, json!([
        { "op": "place", "id": fresh, "r": [0.1, 0.1, 0.5, 0.5] },
        { "op": "place", "id": "app:files", "r": [0.5, 0.5, 0.4, 0.4] }
    ]));
    assert_eq!(r.status, 200, "the Admin places its new tab: {}", r.body);
    let admin = desktop_frame(&mut admin_ws, 15).await.expect("the Admin's desktop_changed");
    assert_eq!(ids(&admin["state"]), sorted(&["app:files", fresh.as_str()]), "the Admin's frame: {admin}");
    let member = desktop_frame(&mut member_ws, 15).await.expect("the Member's desktop_changed");
    assert_eq!(ids(&member["state"]), sorted(&["app:files"]), "the Member's frame: {member}");

    let r = f.desk_op(OWNER, &wid, json!([{ "op": "place", "id": owners, "r": [0.2, 0.2, 0.5, 0.5] }]));
    assert_eq!(r.status, 200, "the owner places its new tab: {}", r.body);
    let all = sorted(&["app:files", fresh.as_str(), owners.as_str()]);
    let admin = desktop_frame(&mut admin_ws, 15).await.expect("the Admin's second desktop_changed");
    assert_eq!(ids(&admin["state"]), all, "the Admin's second frame: {admin}");
    let member = desktop_frame(&mut member_ws, 15).await.expect("the Member's second desktop_changed");
    assert_eq!(ids(&member["state"]), sorted(&["app:files"]), "the Member's second frame: {member}");

    for tok in [f.admin.as_str(), OWNER] {
        assert_eq!(ids(&f.desk_load(tok, &wid)), all, "load");
        assert_eq!(ids(&f.desk_load_all(tok, &wid)), all, "load-all");
    }
    assert_eq!(ids(&f.desk_load(&f.member, &wid)), sorted(&["app:files"]), "the Member's load");
    assert_eq!(ids(&f.desk_load_all(&f.member, &wid)), sorted(&["app:files"]), "the Member's load-all");
}

/// A Member's own new window shows to it before its tab layout is saved
/// (its op answer, its load and its `desktop_changed`), and to no other
/// Member until the saved layout holds it; then the other Member sees it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn guard_desktop_shows_a_members_own_new_window_only_to_it_until_saved() {
    let f = Fx::start().await;
    let other = add_login("mt", k2_core::connect_users::Role::Member);
    let wid = f.workspace_row();
    f.desktop_on();
    let (mut mine_ws, mut other_ws) = (f.events(&f.member).await, f.events(&other).await);
    let fresh = format!("t-mine-{}", f.pg);
    let r = f.desk_op(&f.member, &wid, json!([{ "op": "place", "id": fresh, "r": [0.1, 0.1, 0.5, 0.5] }]));
    assert_eq!(r.status, 200, "the Member places its new tab: {}", r.body);
    let v: Value = serde_json::from_str(&r.body).expect("json");
    let just = sorted(&[fresh.as_str()]);
    assert_eq!(ids(&v["state"]), just, "its op answer: {v}");
    let mine = desktop_frame(&mut mine_ws, 15).await.expect("its desktop_changed");
    assert_eq!(ids(&mine["state"]), just, "its frame: {mine}");
    let theirs = desktop_frame(&mut other_ws, 15).await.expect("the other Member's desktop_changed");
    assert_eq!(ids(&theirs["state"]), Vec::<String>::new(), "the other Member's frame: {theirs}");
    assert_eq!(ids(&f.desk_load(&f.member, &wid)), just, "its load");
    assert_eq!(ids(&f.desk_load_all(&f.member, &wid)), just, "its load-all");
    assert_eq!(ids(&f.desk_load(&other, &wid)), Vec::<String>::new(), "the other Member's load");
    assert_eq!(ids(&f.desk_load_all(&other, &wid)), Vec::<String>::new(), "the other Member's load-all");

    f.save_layout(&wid, &json!({ "version": 2, "tabs": [{ "id": fresh, "title": "mine", "paneGroups": {} }] }));
    assert_eq!(ids(&f.desk_load(&other, &wid)), just, "saved: the other Member's load");
    assert_eq!(ids(&f.desk_load_all(&other, &wid)), just, "saved: the other Member's load-all");
    assert_eq!(ids(&f.desk_load(&f.member, &wid)), just, "saved: its load");
}

/// The screen of the live v2 session `key`.
fn screen(key: &str) -> String {
    crate::v2_session_map::lookup_by_agent_name(key).expect("live").visible_text_rows().join("\n")
}

/// Does `mark` show up on `key`'s screen within `secs`?
async fn shows(key: &str, mark: &str, secs: u64) -> bool {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(secs);
    while tokio::time::Instant::now() < deadline {
        if screen(key).contains(mark) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    false
}

/// Type `text` through an open grid socket, as the one who types there.
async fn type_on_grid(ws: &mut EventsSocket, text: &str) {
    use futures_util::SinkExt;
    for frame in [json!({ "action": "set_mode", "mode": "claimer" }), json!({ "action": "input", "text": text })] {
        ws.send(tokio_tungstenite::tungstenite::Message::Text(frame.to_string())).await.expect("send");
    }
}

impl Fx {
    fn grid_url(&self, tok: &str, sid: &str) -> String {
        format!("ws://127.0.0.1:{}/cli/sessions/grid?token={}&session={}", self.d.port, enc(tok), enc(sid))
    }

    /// The Admin login's name.
    fn admin_name(&self) -> String {
        block(|| k2_core::connect_users::validate_session(&self.admin)).expect("a live login")
    }

    /// The owner gives login `name` the role `role` (the real route).
    fn give_role(&self, name: &str, role: &str) {
        let r = self.post(OWNER, "/cli/users/set-role", &[], Some(json!({ "username": name, "role": role })));
        assert_eq!(r.status, 200, "{name} becomes {role}: {}", r.body);
    }
}

/// The role decides, not who opened it: an Admin opens a shell, becomes a
/// Member and signs in again. The shell keeps running, for the owner and
/// the Admins; the Member neither reads it nor types into it, by any door.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_a_shell_needs_an_admin_login_whoever_opened_it() {
    let f = Fx::start().await;
    let name = f.admin_name();
    // While an Admin: it types into its own shell.
    assert_eq!(f.post(&f.admin, "/cli/terminal/write", &[("id", &f.sid), ("message", "echo K2ROLE''FIRST")], None).status, 200);
    assert!(shows(&f.key, "K2ROLEFIRST", 15).await, "the Admin's own line: {}", screen(&f.key));

    // A grid socket open at the moment of the change.
    let (mut held, _) = tokio_tungstenite::connect_async(f.grid_url(&f.admin, &f.sid)).await.expect("the Admin's grid");
    type_on_grid(&mut held, "echo K2ROLE''HELD\r").await;
    assert!(shows(&f.key, "K2ROLEHELD", 15).await, "the Admin types there: {}", screen(&f.key));

    f.give_role(&name, "member");
    type_on_grid(&mut held, "echo K2ROLE''LATE\r").await;
    assert_ne!(f.get(&f.admin, "/cli/terminal/read", &[("id", &f.sid)]).status, 200, "the old sign-in has ended");
    let again = block(|| k2_core::connect_users::create_session(&name));
    assert!(f.admin_tab_alive(), "the shell keeps running");

    // Every door is asked before the first answer is judged, so a red run
    // names all that are open.
    let mut open: Vec<String> = Vec::new();
    let mut judge = |what: &str, r: Resp| {
        if r.status != 403 || !r.body.contains("shell_tab_needs_admin") {
            open.push(format!("{what}: {} {}", r.status, r.body.chars().take(160).collect::<String>()));
        }
    };
    let id = [("id", f.sid.as_str())];
    let session = [("session", f.sid.as_str())];
    for route in ["/cli/terminal/read", "/cli/terminal/classify", "/cli/terminal/get-grid", "/cli/terminal/foreground-cmd"] {
        judge(route, f.get(&again, route, &id));
    }
    judge("write", f.post(&again, "/cli/terminal/write", &[("id", &f.sid), ("message", "echo K2ROLE''WRITE")], None));
    judge("send-message", f.post(&again, "/cli/terminal/send-message", &[], Some(json!({ "session_id": f.sid, "text": "echo K2ROLE''SEND" }))));
    let raw = json!({ "id": f.sid, "data": "echo K2ROLE''RAW\r", "cols": 90, "rows": 20, "lines": 1, "focused": true });
    for route in ["/cli/terminal/lifecycle-write", "/cli/terminal/resize", "/cli/terminal/scroll", "/cli/terminal/set-focus", "/cli/terminal/kill-foreground"] {
        judge(route, f.post(&again, route, &[], Some(raw.clone())));
    }
    judge("pin-size", f.post(&again, "/cli/terminal/pin-size", &[], Some(json!({ "session": f.sid, "cols": 40, "rows": 10 }))));
    judge("label", f.post(&again, "/cli/sessions/label", &[("id", &f.sid), ("label", "mine")], None));
    let key = json!({ "agent_name": f.key, "cwd": f.ws });
    judge("attach", f.post(&again, "/cli/sessions/v2/spawn", &[], Some(json!({ "agent_name": f.key, "cwd": f.ws, "attach_only": true }))));
    judge("open again", f.post(&again, "/cli/sessions/v2/spawn", &[], Some(key.clone())));
    for route in ["/cli/sessions/list-for-workspace", "/cli/agents/running", "/cli/companion/sessions"] {
        let r = f.get(&again, route, &[("path", &f.ws)]);
        assert_eq!(r.status, 200, "{route}: {}", r.body);
        if r.body.contains(&f.sid) {
            judge(route, r);
        }
    }
    // The three streams: a plain request answers the refusal before any
    // upgrade; the grid is opened as a client opens it, and typed into.
    for route in ["/cli/sessions/subscribe", "/cli/sessions/bytes"] {
        judge(route, f.get(&again, route, &session));
    }
    if let Ok((mut ws, _)) = tokio_tungstenite::connect_async(f.grid_url(&again, &f.sid)).await {
        judge("grid", Resp { status: 101, body: "opened".into() });
        type_on_grid(&mut ws, "echo K2ROLE''GRID\r").await;
    }
    tokio::time::sleep(Duration::from_secs(2)).await;
    let seen = screen(&f.key);
    for mark in ["K2ROLEWRITE", "K2ROLESEND", "K2ROLERAW", "K2ROLEGRID", "K2ROLELATE"] {
        if seen.contains(mark) {
            judge(mark, Resp { status: 200, body: "ran in the shell".into() });
        }
    }
    // Closing comes last: an accepted close ends the shell.
    judge("refresh", f.post(&again, "/cli/sessions/v2/refresh", &[], Some(key)));
    judge("close", f.post(&again, "/cli/sessions/v2/close", &[], Some(json!({ "agent_name": f.key, "force": true }))));
    assert!(open.is_empty(), "a Member's login used the shell:\n{}\nscreen:\n{seen}", open.join("\n"));

    // The owner reads it, and so does the same login as an Admin again.
    assert!(f.admin_tab_alive(), "the shell still runs");
    assert_eq!(f.get(OWNER, "/cli/terminal/read", &id).status, 200, "the owner reads it");
    f.give_role(&name, "admin");
    let back = block(|| k2_core::connect_users::create_session(&name));
    let r = f.get(&back, "/cli/terminal/read", &id);
    assert!(r.status == 200 && r.body.contains("K2ROLEFIRST"), "an Admin again: {} {}", r.status, r.body);
}

/// A login's own agent sessions stay its own when it is no longer an Admin:
/// here a custom model an Admin saved, which another Member doesn't get.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_a_logins_own_custom_model_stays_usable_below_admin() {
    let f = Fx::start().await;
    let name = f.admin_name();
    let preset = uuid::Uuid::new_v4().to_string();
    block(|| k2_core::db_ops::presets_create_full(Some(&preset), "Echo", "cat", None, None, None, None)).expect("preset");
    let key = format!("{}-own", f.key);
    let r = f.post(&f.admin, "/cli/sessions/v2/spawn", &[], Some(json!({ "agent_name": key, "cwd": f.ws, "command": "cat", "preset_id": preset })));
    assert_eq!(r.status, 200, "{}", r.body);
    let v: Value = serde_json::from_str(&r.body).expect("json");
    let sid = v["sessionId"].as_str().expect("id").to_string();
    f.give_role(&name, "member");
    let again = block(|| k2_core::connect_users::create_session(&name));
    let q = [("id", sid.as_str())];
    let read = f.get(&again, "/cli/terminal/read", &q);
    let write = f.post(&again, "/cli/terminal/write", &[("id", &sid), ("message", "K2OWNMODEL")], None);
    let came = shows(&key, "K2OWNMODEL", 15).await;
    let other = f.get(&f.member, "/cli/terminal/read", &q);
    if let Some(s) = crate::v2_session_map::unregister(&key) {
        s.kill();
    }
    assert_eq!((read.status, write.status, came), (200, 200, true), "its own: {} {}", read.body, write.body);
    refused("another Member", &other);
}

/// A login below Admin types into its own agent session by the workspace's
/// name too (`k5 terminal write <workspace>`); by a name whose session isn't
/// its own, or with nobody there, it is refused and nothing goes in. Bite:
/// drop `pin_named_terminal`, or let it through without the gate.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_a_login_below_admin_types_by_name_into_its_own_session_only() {
    let f = Fx::start().await;
    let by_name = |token: &str, text: &str| f.post(token, "/cli/terminal/write", &[("workspace", &f.ws), ("message", text)], None);
    refused("nobody there", &by_name(&f.member, "K2NOBODY"));
    let name = f.admin_name();
    let preset = uuid::Uuid::new_v4().to_string();
    block(|| k2_core::db_ops::presets_create_full(Some(&preset), "Echo", "cat", None, None, None, None)).expect("preset");
    // The workspace's main session, opened by this login.
    let r = f.post(&f.admin, "/cli/sessions/v2/spawn", &[], Some(json!({ "agent_name": f.pid, "cwd": f.ws, "command": "cat", "preset_id": preset })));
    assert_eq!(r.status, 200, "{}", r.body);
    f.give_role(&name, "member");
    let again = block(|| k2_core::connect_users::create_session(&name));
    let other = by_name(&f.member, "K2OTHERS");
    let own = by_name(&again, "K2BYNAME");
    let came = shows(&f.pid, "K2BYNAME", 15).await;
    let seen = screen(&f.pid);
    if let Some(s) = crate::v2_session_map::unregister(&f.pid) {
        s.kill();
    }
    refused("another Member", &other);
    assert_eq!((own.status, came), (200, true), "its own: {}", own.body);
    assert!(!seen.contains("K2OTHERS") && !seen.contains("K2NOBODY"), "{seen}");
}

/// The other two doors that open a session keep the same answer: a shell an
/// Admin opened there needs an Admin login too.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_a_shell_from_the_terminal_doors_needs_an_admin_login() {
    let f = Fx::start().await;
    // `terminal/create` sends its events here, as a server's start sets up.
    crate::terminal_event_sink::register(tokio::sync::broadcast::channel::<crate::events::WireEvent>(64).0);
    let name = f.admin_name();
    let created = k2_core::session::SessionId::new().to_string();
    let r = f.post(&f.admin, "/cli/terminal/create", &[], Some(json!({ "id": created, "cwd": f.ws, "command": "sh" })));
    assert_eq!(r.status, 200, "create: {}", r.body);
    let r = f.post(&f.admin, "/cli/terminal/spawn", &[("project", &f.ws), ("agent", "helper"), ("command", "sh")], None);
    assert_eq!(r.status, 200, "terminal spawn: {}", r.body);
    let v: Value = serde_json::from_str(&r.body).expect("json");
    let spawned = v["terminalId"].as_str().expect("terminalId").to_string();
    f.give_role(&name, "member");
    let again = block(|| k2_core::connect_users::create_session(&name));
    let asked: Vec<(&str, Resp)> = [("create", &created), ("spawn", &spawned)]
        .map(|(door, id)| (door, f.get(&again, "/cli/terminal/exists", &[("id", id)])))
        .into();
    let still = [&created, &spawned].map(|id| block(|| crate::session_origin::id_is_live(id)));
    for id in [&created, &spawned] {
        f.post(OWNER, "/cli/terminal/kill", &[], Some(json!({ "id": id })));
        let sid = k2_core::session::SessionId::parse(id).expect("uuid");
        if let Some(s) = crate::v2_session_map::lookup_by_session_id(&sid) {
            s.kill();
        }
    }
    for (door, r) in &asked {
        refused(door, r);
    }
    assert_eq!(still, [true, true], "both shells kept running");
}
