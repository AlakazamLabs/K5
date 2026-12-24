//! What an agent's command may reach: its own workspace, and nothing of one
//! it isn't connected to. Three workspaces with real sessions, asked at both
//! doors (the session's own socket, and TCP) as an agent and as a shell tab
//! of its workspace. A refused command leaves nothing behind: no file, no
//! row, nothing on a screen. What the agent may do works, and people
//! see and do everything.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use k2_core::session::SessionId;
use k2_core::terminal::{DaemonPtyConfig, DaemonPtySession, SandboxSpec};
use k2_daemon::session_origin::{self, SessionOrigin};
use k2_daemon::session_token::{self, HookPrincipal};
use k2_daemon::{cell_server, cell_uds, test_harness};
use serde_json::{json, Value};

use super::passport_routes_integration::http_body;

const OWNER: &str = "agent-scope-owner-token";

/// A workspace with its main session (`cat`: what is typed shows).
struct Ws {
    id: String,
    handle: String,
    path: PathBuf,
    /// Its main conversation.
    conv: String,
    screen: Arc<DaemonPtySession>,
}

/// A credential of a workspace and where it is asked.
struct Way {
    what: &'static str,
    passport: String,
    sock: Option<PathBuf>,
}

struct Fx {
    port: u16,
    own: Ws,
    other: Ws,
    peer: Ws,
    keys: Vec<(String, Arc<DaemonPtySession>)>,
    _d: test_harness::TestDaemon,
    _home: k2_core::test_env::TempHome,
}

impl Drop for Fx {
    fn drop(&mut self) {
        for (key, s) in &self.keys {
            k2_daemon::v2_session_map::unregister(key);
            s.kill();
        }
    }
}

fn session(cwd: &Path, key: &str, origin: SessionOrigin) -> Arc<DaemonPtySession> {
    let s = k2_core::test_env::spawn_plain_pty(DaemonPtyConfig {
        session_id: SessionId::new(),
        // Wide: a mark never breaks over two rows.
        cols: 240,
        cwd: Some(cwd.to_path_buf()),
        program: Some("cat".into()),
        sandbox: SandboxSpec::Passthrough,
        ..Default::default()
    })
    .expect("start a session");
    session_origin::record(s.session_id, origin);
    k2_daemon::v2_session_map::register(key.to_string(), s.clone());
    s
}

impl Fx {
    /// `own` is the caller's, `peer` is connected to it, `other` is not.
    async fn new() -> Fx {
        let home = k2_core::test_env::TempHome::short();
        k2_core::db::init_for_tests();
        let d = test_harness::start(OWNER).await;
        let mut keys = vec![];
        let mut ws = |name: &str| {
            let id = uuid::Uuid::new_v4().to_string();
            let handle = format!("{name}{}", &id[..6]);
            let path = home.path().join(&handle);
            std::fs::create_dir_all(&path).expect("workspace");
            let conv = uuid::Uuid::new_v4().to_string();
            {
                let db = k2_core::db::shared();
                let conn = db.lock();
                conn.execute(
                    "INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)",
                    rusqlite::params![id, handle, path.to_string_lossy()],
                )
                .expect("project");
                k2_core::db::schema::WorkspaceSession::upsert(&conn, &format!("ws-{conv}"), &id, None, Some(&conv), "claude", "system", "running").expect("pin");
            }
            let screen = session(&path, &id, SessionOrigin::Agent);
            keys.push((id.clone(), screen.clone()));
            Ws { id, handle, path, conv, screen }
        };
        let (own, other, peer) = (ws("own"), ws("other"), ws("peer"));
        let f = Fx { port: d.port, own, other, peer, keys, _d: d, _home: home };
        f.connect(&f.own.id, &f.peer.id);
        f
    }

    fn connect(&self, a: &str, b: &str) {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::db::schema::WorkspaceRelation::create(&conn, &uuid::Uuid::new_v4().to_string(), a, b, "collaborator").expect("connect");
    }

    /// The four ways a command of workspace `ws` comes in: its agent and a
    /// person's shell tab in it, each at its own socket and over TCP.
    fn ways(&mut self, ws: &str) -> Vec<Way> {
        let path = [&self.own, &self.other, &self.peer].into_iter().find(|w| w.id == ws).expect("workspace").path.clone();
        let mut out = vec![];
        for (sock_what, tcp_what, origin) in [
            ("agent, socket", "agent, TCP", SessionOrigin::Agent),
            ("shell tab, socket", "shell tab, TCP", SessionOrigin::PersonShellTab),
        ] {
            let key = format!("tab-as-{}", uuid::Uuid::new_v4());
            let s = session(&path, &key, origin);
            self.keys.push((key.clone(), s.clone()));
            let id = s.session_id;
            let principal = HookPrincipal { workspace_uuid: ws.to_string(), agent_address: ws.to_string() };
            let passport = session_token::mint_session_token(&id, &id.to_string(), principal, session_token::CredMode::ApiKey, session_token::Provider::Anthropic);
            let listener = cell_uds::bind_cell_socket(&id).expect("bind the session's socket");
            cell_server::serve_cell(id, listener, None);
            out.push(Way { what: sock_what, passport: passport.clone(), sock: Some(cell_uds::cell_socket_path(&id)) });
            out.push(Way { what: tcp_what, passport, sock: None });
        }
        out
    }

    fn ask(&self, w: &Way, method: &str, path: &str, body: &Value) -> (u16, Value) {
        let body = if body.is_null() { String::new() } else { body.to_string() };
        let (status, out) = match &w.sock {
            Some(sock) => on_socket(sock, method, path, &w.passport, &body),
            None => {
                let r = http_body(self.port, method, path, Some(&w.passport), &body);
                (r.status, r.raw)
            }
        };
        (status, serde_json::from_str(&out).unwrap_or_else(|e| panic!("{}: {method} {path}: {e}: {out}", w.what)))
    }

    /// As a person with `token`.
    fn person(&self, token: &str, method: &str, path: &str, body: &Value) -> (u16, Value) {
        self.ask(&Way { what: "a person", passport: token.to_string(), sock: None }, method, path, body)
    }
}

fn on_socket(sock: &Path, method: &str, path: &str, passport: &str, body: &str) -> (u16, String) {
    let mut s = std::os::unix::net::UnixStream::connect(sock).expect("connect the session's socket");
    s.set_read_timeout(Some(Duration::from_secs(30))).expect("timeout");
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {passport}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    s.write_all(req.as_bytes()).expect("write");
    let mut raw = String::new();
    s.read_to_string(&mut raw).expect("read");
    let status = raw.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or_else(|| panic!("{raw}"));
    (status, raw.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_default())
}

/// `mark` on the workspace's screen within five seconds.
fn shows(ws: &Ws, mark: &str) -> bool {
    let end = Instant::now() + Duration::from_secs(5);
    while !ws.screen.visible_text_rows().join("\n").contains(mark) {
        if Instant::now() > end {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    true
}

fn files(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else { return vec![] };
    let mut out: Vec<PathBuf> = entries.flatten().flat_map(|e| if e.path().is_dir() { files(&e.path()) } else { vec![e.path()] }).collect();
    out.sort();
    out
}

fn mark() -> String {
    format!("M{}", &uuid::Uuid::new_v4().simple().to_string()[..12])
}

// ── browser notes ───────────────────────────────────────────────────────

fn notes(workspace: &str, mark: &str) -> Value {
    json!({
        "workspace": workspace,
        "page": { "url": "http://localhost:5173/", "title": "Home" },
        "notes": [{ "comment": mark, "intent": "change", "payload": { "selector": "a.b", "tag": "a", "text": mark, "html": "<a>x</a>" } }],
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn browser_notes_write_nothing_in_a_workspace_the_agent_may_not_write_to() {
    let mut f = Fx::new().await;
    let ways = f.ways(&f.own.id.clone());
    for ws in [&f.other, &f.peer] {
        let before = files(&ws.path);
        for w in &ways {
            for name in [ws.handle.clone(), ws.id.clone(), ws.path.to_string_lossy().into_owned()] {
                let (status, out) = f.ask(w, "POST", "/cli/browser/notes", &notes(&name, &mark()));
                assert_eq!(status, 403, "{}: {name}: {out}", w.what);
                assert_eq!(files(&ws.path), before, "{}: {name}: no file", w.what);
            }
        }
        assert_eq!(k2_core::overlay::read_thread(&ws.conv, 0).expect("thread").len(), 0, "no post");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn browser_notes_to_the_own_workspace_and_from_a_person_are_written_and_posted() {
    let mut f = Fx::new().await;
    let ways = f.ways(&f.own.id.clone());
    let send = |ws: &Ws, what: &str, r: &dyn Fn(&Value) -> (u16, Value)| {
        let (m, before) = (mark(), files(&ws.path).len());
        let (status, out) = r(&notes(&ws.handle, &m));
        assert_eq!(status, 200, "{what}: {out}");
        let now = files(&ws.path);
        assert_eq!(now.len(), before + 1, "{what}: one details file: {now:?}");
        assert!(now.iter().any(|p| std::fs::read_to_string(p).is_ok_and(|t| t.contains(&m))), "{what}: with the notes");
        assert!(shows(ws, &m), "{what}: typed in its main session");
    };
    for w in &ways {
        send(&f.own, w.what, &|b| f.ask(w, "POST", "/cli/browser/notes", b));
    }
    send(&f.other, "the owner", &|b| f.person(OWNER, "POST", "/cli/browser/notes", b));
}
