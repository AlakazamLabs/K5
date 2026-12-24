//! A signal sent with a passport goes to the sender's own main session and
//! nowhere else: real sessions, real passports, both ways in. A refused
//! signal leaves nothing behind, on no screen, in no queue, in no inbox.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use k2_core::terminal::{DaemonPtyConfig, DaemonPtySession, SandboxSpec};
use serde_json::{json, Value};

use super::*;
use crate::session_origin::SessionOrigin;
use crate::session_token::{self, CredMode, Provider};

const OWN: &str = "7a1c0000-0000-4000-8000-000000000001";
const ELSE: &str = "7a1c0000-0000-4000-8000-000000000002";
const OWN_TAB: &str = "tab-st-own";
const ELSE_TAB: &str = "tab-st-else";
const PUBLISH: &str = "/cli/awareness/publish";

/// Registering a session starts watchers on the daemon's runtime.
static RUNTIME: std::sync::LazyLock<tokio::runtime::Runtime> =
    std::sync::LazyLock::new(|| tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("runtime"));

struct Fx {
    sessions: Vec<(String, Arc<DaemonPtySession>)>,
    /// (what, principal, session id, passport)
    senders: Vec<(&'static str, HookPrincipal, String, String)>,
    dir: PathBuf,
    _queue: k2_core::test_env::EnvVar,
    /// The stand-in AI program's folder is first on the server's path: a
    /// Member may type only into the program found there by its name.
    _path: k2_core::test_env::EnvVar,
    _runtime: tokio::runtime::EnterGuard<'static>,
    _db: k2_core::db::TestDbGuard,
    _home: k2_core::test_env::TempHome,
}

impl Drop for Fx {
    fn drop(&mut self) {
        for (key, s) in &self.sessions {
            crate::v2_session_map::unregister(key);
            s.kill();
        }
        k2_core::awareness::egress::clear_providers_for_tests();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Fx {
    /// Two workspaces, each with a main session (what is typed shows: `cat`,
    /// and for ELSE a stand-in AI program that is one) and a person's shell
    /// tab (`sh`: what is typed runs).
    fn new() -> Fx {
        let home = k2_core::test_env::TempHome::new();
        let db = k2_core::db::scoped_for_test();
        let dir = k2_core::test_env::unique_temp_path("signal-target");
        std::fs::create_dir_all(dir.join("queue")).expect("dir");
        let queue = k2_core::test_env::EnvVar::set(k2_core::env_names::PENDING_LIVE_ROOT[0], dir.join("queue"));
        for (id, handle) in [(OWN, "st-own"), (ELSE, "st-else")] {
            let path = dir.join(handle);
            std::fs::create_dir_all(&path).expect("workspace");
            let h = k2_core::db::shared();
            let conn = h.lock();
            conn.execute(
                "INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)",
                rusqlite::params![id, handle, path.to_string_lossy()],
            )
            .expect("project");
        }
        crate::providers::register_all();
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).expect("bin");
        let ai = bin.join("opencode");
        k2_core::test_env::write_executable(&ai, "#!/bin/sh\nexec cat\n");
        let path = k2_core::test_env::EnvVar::set("PATH", k2_core::test_env::path_list_prepend(&bin, std::env::var_os("PATH").unwrap_or_default()));
        let mut f = Fx { sessions: vec![], senders: vec![], dir, _queue: queue, _path: path, _runtime: RUNTIME.enter(), _db: db, _home: home };
        f.start(OWN, "cat", SessionOrigin::Agent);
        f.start(ELSE, &ai.to_string_lossy(), SessionOrigin::Agent);
        f.start(OWN_TAB, "sh", SessionOrigin::PersonShellTab);
        f.start(ELSE_TAB, "sh", SessionOrigin::PersonShellTab);
        f.sender("the agent", OWN, false);
        f.sender("a shell tab", OWN_TAB, false);
        f.start("st-side", "cat", SessionOrigin::Agent);
        f.sender("a fenced sidecar", "st-side", true);
        f
    }

    fn start(&mut self, key: &str, program: &str, origin: SessionOrigin) {
        // The temp-HOME belt refuses any program outside the system bin dirs;
        // the stand-in is the test's own.
        let allow = k2_core::test_env::EnvVar::set(k2_core::terminal::agent_spawn_guard::ALLOW_REAL_ENV, "1");
        let s = k2_core::test_env::spawn_plain_pty(DaemonPtyConfig {
            session_id: SessionId::new(),
            cwd: Some(self.dir.clone()),
            program: Some(program.into()),
            sandbox: SandboxSpec::Passthrough,
            ..Default::default()
        })
        .expect("start a session");
        drop(allow);
        crate::session_origin::record(s.session_id, origin);
        crate::v2_session_map::register(key.to_string(), s.clone());
        self.sessions.push((key.to_string(), s));
    }

    fn session(&self, key: &str) -> &DaemonPtySession {
        &self.sessions.iter().find(|(k, _)| k == key).unwrap_or_else(|| panic!("no session {key}")).1
    }

    /// The passport of session `key`, of workspace OWN, read back as the
    /// server reads it.
    fn sender(&mut self, what: &'static str, key: &str, fenced: bool) {
        let id = self.session(key).session_id;
        let principal = HookPrincipal { workspace_uuid: OWN.into(), agent_address: key.into() };
        let passport = session_token::mint_session_token(&id, &id.to_string(), principal, CredMode::ApiKey, Provider::Anthropic);
        if fenced {
            crate::session_fence::record(id, true);
            assert!(session_token::bind_agent_cgroup(&id, OWN, true, true), "bound to its agent");
        }
        let v = session_token::validate_hook(&passport).expect("a live passport");
        self.senders.push((what, v.principal.clone(), v.session_id.to_string(), passport));
    }

    fn screen(&self, key: &str) -> String {
        self.session(key).visible_text_rows().join("\n")
    }

    /// `mark` on the screen of `key` within three seconds.
    fn shows(&self, key: &str, mark: &str) -> bool {
        within(|| self.screen(key).contains(mark))
    }

    /// Every place outside the sender's own main session `mark` is found in:
    /// screens, the queue, the inbox.
    fn found(&self, mark: &str) -> Vec<String> {
        let mut out: Vec<String> = [ELSE, OWN_TAB, ELSE_TAB, "st-side"].iter().filter(|k| self.screen(k).contains(mark)).map(|k| format!("screen {k}")).collect();
        for root in [self.dir.join("queue"), k2_core::awareness::ingress::inbox_root()] {
            out.extend(files(&root).into_iter().filter(|p| std::fs::read_to_string(p).is_ok_and(|t| t.contains(mark))).map(|p| format!("file {}", p.display())));
        }
        out
    }
}

fn within(f: impl Fn() -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs(3);
    loop {
        if f() {
            return true;
        }
        if Instant::now() > end {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn files(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else { return vec![] };
    entries.flatten().flat_map(|e| if e.path().is_dir() { files(&e.path()) } else { vec![e.path()] }).collect()
}

fn agent(workspace: &str, name: &str) -> Value {
    json!({ "scope": "agent", "workspace": workspace, "name": name })
}

/// As `k2 signal` writes it.
fn signal(to: &Value, delivery: &str, text: &str) -> Value {
    json!({
        "id": uuid::Uuid::new_v4().to_string(),
        "from": agent(ELSE, "somebody else"),
        "to": to,
        "kind": { "kind": "msg", "data": { "text": text } },
        // Past the sender's message budget, which isn't what is tested.
        "priority": "urgent",
        "delivery": delivery,
        "at": chrono::Utc::now().to_rfc3339(),
    })
}

fn on_socket(sender: &(&'static str, HookPrincipal, String, String), body: &Value) -> (String, Value) {
    let (status, out) = crate::cell_server::cell_verb_for_test("POST", PUBLISH, body.to_string().as_bytes(), &sender.1, &sender.2);
    (status, serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}")))
}

/// Every target that isn't the sender's own main session.
fn others(f: &Fx) -> Vec<(&'static str, Value)> {
    let else_path = f.dir.join("st-else").to_string_lossy().into_owned();
    let else_session = f.session(ELSE).session_id.to_string();
    vec![
        ("another workspace, by id", agent(ELSE, "st-else")),
        ("another workspace, by handle", agent("st-else", "x")),
        ("another workspace, by folder", agent(&else_path, "x")),
        ("another workspace, offline", agent("ws-st-offline", "x")),
        ("the own workspace's shell tab", agent(OWN_TAB, "x")),
        ("another workspace's shell tab", agent(ELSE_TAB, "x")),
        ("a session id", agent(&else_session, "x")),
        ("a name alone: another workspace", agent("", ELSE)),
        ("a name alone: a tab", agent("", OWN_TAB)),
        ("own workspace, the name of another", agent(OWN, "st-else")),
        ("own workspace, the name of a tab", agent(OWN, ELSE_TAB)),
        ("own workspace, a path as a name", agent(OWN, &else_path)),
        ("another workspace as a whole", json!({ "scope": "workspace", "workspace": ELSE })),
        ("everybody", json!({ "scope": "broadcast" })),
    ]
}

#[test]
fn a_signal_for_anything_but_the_own_main_session_is_refused_and_leaves_nothing() {
    let f = Fx::new();
    let mut marks = vec![];
    for sender in &f.senders {
        for (what, to) in others(&f) {
            for delivery in ["live", "inbox"] {
                let mark = format!("M{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
                let (status, out) = on_socket(sender, &signal(&to, delivery, &mark));
                assert_eq!((status.as_str(), out["error"]["code"].as_str()), ("403 Forbidden", Some("own_workspace_only")), "{}: {what}, {delivery}: {out}", sender.0);
                marks.push((format!("{}: {what}, {delivery}", sender.0), mark));
            }
        }
    }
    // Typing takes a moment: one good signal after them, then look.
    let last = "MLAST";
    let (status, out) = on_socket(&f.senders[0], &signal(&agent(OWN, "x"), "live", last));
    assert_eq!((status.as_str(), &out["injected_to_pty"]), ("200 OK", &json!(true)), "{out}");
    assert!(f.shows(OWN, last), "{}", f.screen(OWN));
    for (what, mark) in &marks {
        assert_eq!(f.found(mark), Vec::<String>::new(), "{what}");
        assert!(!f.screen(OWN).contains(mark), "{what}: not sent to the own session instead");
    }
}

#[test]
fn a_signal_to_the_own_workspace_is_typed_in_its_main_session() {
    let f = Fx::new();
    let own_path = f.dir.join("st-own").to_string_lossy().into_owned();
    for sender in &f.senders {
        for (i, to) in [agent(OWN, "x"), agent(OWN, "st-own"), agent("st-own", "x"), agent(&own_path, "x")].iter().enumerate() {
            let mark = format!("OK{i}{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
            let (status, out) = on_socket(sender, &signal(to, "live", &mark));
            assert_eq!((status.as_str(), &out["injected_to_pty"]), ("200 OK", &json!(true)), "{}: {to}: {out}", sender.0);
            assert!(f.shows(OWN, &mark), "{}: {to}: {}", sender.0, f.screen(OWN));
            assert_eq!(f.found(&mark), Vec::<String>::new(), "{}: {to}", sender.0);
            // Whoever the request says sent it.
            assert!(f.screen(OWN).contains(&format!("[st-own] {mark}")), "{}", f.screen(OWN));
        }
    }
}

#[test]
fn the_socket_takes_a_signal_only_as_a_post() {
    let f = Fx::new();
    let (_, principal, sid, _) = &f.senders[0];
    let body = signal(&agent(OWN, "x"), "live", "BYGET").to_string();
    let (status, out) = crate::cell_server::cell_verb_for_test("GET", PUBLISH, body.as_bytes(), principal, sid);
    assert_eq!(status, "405 Method Not Allowed", "{out}");
}

#[test]
fn a_notice_for_later_is_filed_under_the_own_agent_whatever_name_it_gives() {
    let f = Fx::new();
    let (status, out) = on_socket(&f.senders[0], &signal(&agent(OWN, "nobody-has-this-name"), "inbox", "LATER"));
    assert_eq!(status, "200 OK", "{out}");
    let filed = PathBuf::from(out["inbox_path"].as_str().unwrap_or_else(|| panic!("{out}")));
    assert_eq!(filed.parent().and_then(|p| p.file_name()).and_then(|n| n.to_str()), Some("st-own"), "{}", filed.display());
    assert!(!f.screen(OWN).contains("LATER"), "a notice isn't typed");
}

static WOKEN: Mutex<Vec<AgentSignal>> = Mutex::new(Vec::new());

/// Stands in for the start of an agent, which a test never does.
struct Recorder;
impl k2_core::awareness::egress::WakeProvider for Recorder {
    fn wake(&self, _agent: &str, signal: &AgentSignal) -> std::io::Result<()> {
        WOKEN.lock().unwrap().push(signal.clone());
        Ok(())
    }
}

#[test]
fn with_its_main_session_closed_a_signal_wakes_the_own_agent_and_no_other() {
    let mut f = Fx::new();
    k2_core::awareness::set_wake_provider(Box::new(Recorder));
    for key in [OWN, ELSE] {
        let i = f.sessions.iter().position(|(k, _)| k == key).expect("session");
        let (key, s) = f.sessions.remove(i);
        crate::v2_session_map::unregister(&key);
        s.kill();
    }
    WOKEN.lock().unwrap().clear();
    let sidecar = &f.senders[2];
    for to in [agent(ELSE, "st-else"), agent("", ELSE), agent(OWN_TAB, "x")] {
        assert_eq!(on_socket(sidecar, &signal(&to, "live", "NOWAKE")).0, "403 Forbidden", "{to}");
    }
    assert!(WOKEN.lock().unwrap().is_empty(), "nobody is woken");
    let (status, out) = on_socket(sidecar, &signal(&agent(OWN, "x"), "live", "WAKE"));
    assert_eq!((status.as_str(), &out["woke_offline_target"]), ("200 OK", &json!(true)), "{out}");
    let woken = WOKEN.lock().unwrap();
    let own = AgentAddress::Agent { workspace: WorkspaceId(OWN.into()), name: "st-own".into() };
    assert_eq!(woken.iter().map(|s| (s.to.clone(), s.from.clone())).collect::<Vec<_>>(), vec![(own.clone(), own)]);
}

fn http(port: u16, token: &str, body: &Value) -> (u16, String) {
    use std::io::{Read, Write};
    let body = body.to_string();
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).expect("connect");
    s.set_read_timeout(Some(Duration::from_secs(20))).expect("timeout");
    // In the query, as the commands send it, and as a bearer.
    let req = format!(
        "POST {PUBLISH}?token={token} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    s.write_all(req.as_bytes()).expect("write");
    let mut raw = String::new();
    s.read_to_string(&mut raw).expect("read");
    let status = raw.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or_else(|| panic!("{raw}"));
    (status, raw.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_default())
}

/// Over the network a passport reaches no session either. The owner and a
/// login can signal any workspace's agent (logins have no list of
/// workspaces); a Member's signal is typed only where an AI program runs, in
/// no other program and in no shell tab.
#[test]
fn over_the_network_a_passport_is_refused_and_people_can_signal() {
    let f = Fx::new();
    let handle = f._db.handle();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .on_thread_start(move || k2_core::db::set_thread_scoped_handle_for_test(handle.clone()))
        .build()
        .expect("runtime");
    let d = rt.block_on(crate::test_harness::start("owner-token-signal-target"));
    {
        use k2_core::connect_users::{self as cu, Role};
        cu::add_user("st-member", "a-long-password-1").expect("add");
        cu::set_role("st-member", Role::Member).expect("role");
        let member = cu::create_session("st-member");
        for sender in &f.senders {
            for (what, to) in others(&f).into_iter().chain([("its own", agent(OWN, "x"))]) {
                let (status, out) = http(d.port, &sender.3, &signal(&to, "live", "NETPASS"));
                assert_eq!(status, 403, "{}: {what}: {out}", sender.0);
            }
        }
        assert_eq!(f.found("NETPASS"), Vec::<String>::new());
        assert!(!f.screen(OWN).contains("NETPASS"));

        let send = |to: &str, token: &str| {
            let mark = format!("BY{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
            let (status, out) = http(d.port, token, &signal(&agent(to, "x"), "live", &mark));
            assert_eq!(status, 200, "to {to}: {out}");
            mark
        };
        for (who, token) in [("the owner", d.owner_token.as_str()), ("a Member", member.as_str())] {
            let mark = send(ELSE, token);
            assert!(f.shows(ELSE, &mark), "{who}: {}", f.screen(ELSE));
        }
        // OWN's main session runs no AI program. The owner's signal after the
        // Member's shows that the Member's had its time.
        let (by_member, by_owner) = (send(OWN, &member), send(OWN, &d.owner_token));
        assert!(f.shows(OWN, &by_owner), "the owner: {}", f.screen(OWN));
        assert!(!f.screen(OWN).contains(&by_member), "a Member, no AI program: {}", f.screen(OWN));
        let (status, out) = http(d.port, &member, &signal(&agent(ELSE_TAB, "x"), "live", "MEMBERTAB"));
        assert_eq!(status, 200, "{out}");
        assert!(!f.shows(ELSE_TAB, "MEMBERTAB"), "{}", f.screen(ELSE_TAB));
    }
}
