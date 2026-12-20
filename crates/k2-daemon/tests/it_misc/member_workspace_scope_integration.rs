//! 0.47.7: a Member login changes only its own workspaces, through the REAL
//! dispatcher (`k2_daemon::test_harness::start`).
//!
//! Own: the hire record names the login as the hirer, or an agent of its
//! own. For every POST under `/cli/projects/` and `/cli/workspaces/` that
//! changes one workspace:
//! - a Member naming another login's (or the owner's) workspace gets the
//!   answer for a workspace that doesn't exist, and nothing changes;
//! - a Member naming its own is served;
//! - an Admin login and the owner token are served on any workspace.
//!
//! Each test collects every route that answers wrongly before it fails, so
//! a failing run names them all.
//!
//! ISOLATION: the login store, the database and `$HOME` are process-wide:
//! every test holds the serial lock in a fresh temp `$HOME`.

use std::io::{Read, Write};
use std::net::TcpStream as StdTcpStream;
use std::path::{Path, PathBuf};
use std::sync::Mutex as StdMutex;
use std::time::Duration;

use k2_core::connect_users::{self, Role};
use k2_daemon::test_harness;
use serde_json::{json, Value};

static TEST_LOCK: StdMutex<()> = StdMutex::new(());

fn lock() -> k2_core::test_env::SerialGuard {
    k2_core::test_env::serial(&TEST_LOCK)
}

const OWNER_TOKEN: &str = "owner-token-member-workspace-scope";
const PW: &str = "password123";

struct Resp {
    status: u16,
    body: String,
}

impl Resp {
    fn code(&self) -> String {
        serde_json::from_str::<Value>(&self.body).ok().and_then(|v| v["code"].as_str().map(str::to_string)).unwrap_or_default()
    }
}

fn post(port: u16, path: &str, token: &str, body: &Value) -> Resp {
    let body = body.to_string();
    let req = format!(
        "POST {path}?token={token} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let mut stream = StdTcpStream::connect(("127.0.0.1", port)).expect("connect to test daemon");
    stream.set_read_timeout(Some(Duration::from_secs(30))).expect("set read timeout");
    stream.write_all(req.as_bytes()).expect("write request");
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).expect("read the answer");
    let text = String::from_utf8_lossy(&buf).to_string();
    let status = text
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or_else(|| panic!("no status line: {text:?}"));
    let body = text.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_else(|| panic!("no body: {text:?}"));
    Resp { status, body }
}

fn add_login(name: &str, role: Role) -> String {
    connect_users::add_user(name, PW).expect("add_user");
    if role != Role::Member {
        connect_users::set_role(name, role).expect("set_role");
    }
    connect_users::create_session(name)
}

/// The workspaces: `ada` (a Member) hired `ada-own`, whose agent hired
/// `ada-helper`; `ben` (a Member) hired `ben-ws`; the owner hired
/// `owner-ws`; `loose` has no hire record. Each has a folder, one worktree
/// row (`<id>-w1`), a pin and a fresh interaction.
const IDS: &[(&str, Option<&str>)] = &[
    ("ada-own", Some("user:ada")),
    ("ada-helper", Some("agent:ada-own")),
    ("ben-ws", Some("user:ben")),
    ("owner-ws", Some("owner-token")),
    ("loose", None),
];

/// Workspaces `ada` may not change.
const OTHERS: &[&str] = &["ben-ws", "owner-ws", "loose"];

fn folder(home: &Path, id: &str) -> PathBuf {
    home.join("ws").join(id)
}

fn seed(home: &Path) {
    k2_core::db::init_for_tests();
    let db = k2_core::db::shared();
    let conn = db.lock();
    for (i, (id, hirer)) in IDS.iter().enumerate() {
        let dir = folder(home, id);
        std::fs::create_dir_all(&dir).expect("workspace folder");
        k2_core::db::schema::Project::create(&conn, id, id, &dir.to_string_lossy(), "#3366ff", i as i64, 0, None, None)
            .expect("seed project");
        k2_core::db::schema::Workspace::create(&conn, &format!("{id}-w1"), id, None, "branch", Some("main"), "main", 1, None)
            .expect("seed worktree row");
        conn.execute("UPDATE projects SET manually_active = 1, last_interaction_at = unixepoch() WHERE id = ?1", [id])
            .expect("pin");
        if let Some(h) = hirer {
            let inst = format!("inst-{id}");
            conn.execute(
                "INSERT INTO agent_instances (id, request_hash, actor, status) VALUES (?1, 'h', ?2, 'active')",
                rusqlite::params![inst, h],
            )
            .expect("hire record");
            conn.execute(
                "INSERT INTO agent_instance_members (instance_id, workspace_id, role, handle, path) VALUES (?1, ?2, 'agent', ?2, ?3)",
                rusqlite::params![inst, id, dir.to_string_lossy()],
            )
            .expect("hire member");
        }
    }
}

/// What a refused request must leave as it was.
fn row(id: &str) -> Value {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let p = conn
        .query_row(
            "SELECT name, manually_active, tab_order, last_interaction_at IS NULL, COALESCE(icon_url, ''), worktree_mode FROM projects WHERE id = ?1",
            [id],
            |r| {
                Ok(json!([
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, bool>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, i64>(5)?
                ]))
            },
        )
        .expect("project row");
    let w = conn
        .query_row("SELECT nav_visible FROM workspaces WHERE id = ?1", [format!("{id}-w1")], |r| r.get::<_, i64>(0))
        .ok();
    json!({ "project": p, "worktree": w })
}

/// The id routes and a body naming workspace `id`.
fn id_routes(id: &str) -> Vec<(&'static str, Value)> {
    vec![
        ("/cli/projects/dismiss", json!({ "projectId": id })),
        ("/cli/projects/pin", json!({ "projectId": id, "pinned": false })),
        ("/cli/projects/update", json!({ "id": id, "name": format!("{id} renamed") })),
        ("/cli/projects/touch-interaction-clear", json!({ "id": id })),
        ("/cli/projects/enable-worktrees", json!({ "projectId": id })),
        ("/cli/projects/detect-icon", json!({ "projectId": id })),
        ("/cli/projects/set-icon", json!({ "projectId": id, "dataUrl": "data:image/png;base64,AAAA" })),
        ("/cli/projects/clear-icon", json!({ "projectId": id })),
        ("/cli/projects/reorder", json!({ "ids": [id] })),
        ("/cli/workspaces/set-nav-visible", json!({ "id": format!("{id}-w1"), "visible": false })),
        ("/cli/workspaces/delete", json!({ "id": format!("{id}-w1") })),
    ]
}

/// The folder routes and a body naming the folder of workspace `id`.
fn folder_routes(home: &Path, id: &str) -> Vec<(&'static str, Value)> {
    let path = folder(home, id).to_string_lossy().to_string();
    vec![
        ("/cli/projects/add-from-path", json!({ "path": path, "seedWiki": false, "seedAgentsMd": false })),
        ("/cli/projects/add-without-git", json!({ "path": path, "seedWiki": false, "seedAgentsMd": false })),
        ("/cli/projects/create", json!({ "name": "again", "path": path })),
        ("/cli/projects/init-git-and-open", json!({ "path": path, "seedWiki": false, "seedAgentsMd": false })),
    ]
}

/// Served: the route ran. `enable-worktrees` answers 400 for every caller
/// in this test's database (the owner token too), so for it "ran" means
/// it passed this gate.
fn served(path: &str, r: &Resp) -> bool {
    if path == "/cli/projects/enable-worktrees" {
        return r.status != 404 && r.code() != "workspace_not_found";
    }
    r.status == 200
}

fn finish(wrong: Vec<String>) {
    for w in &wrong {
        eprintln!("WRONG {w}");
    }
    assert!(wrong.is_empty(), "{} answers were wrong:\n{}", wrong.len(), wrong.join("\n"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_member_changes_only_its_own_workspaces_by_id() {
    let _g = lock();
    let home = k2_core::test_env::TempHome::new();
    seed(home.path());
    let d = test_harness::start(OWNER_TOKEN).await;
    let port = d.port;
    let ada = add_login("ada", Role::Member);
    let _ben = add_login("ben", Role::Member);
    let adm = add_login("adm", Role::Admin);
    tokio::task::spawn_blocking(move || {
        let mut wrong = Vec::new();
        // Refused: another login's, the owner's, one with no hire record,
        // and one that doesn't exist all answer the same.
        for id in OTHERS.iter().chain(["no-such-ws"].iter()) {
            for (path, body) in id_routes(id) {
                let before = (*id != "no-such-ws").then(|| row(id));
                let r = post(port, path, &ada, &body);
                if r.status != 404 || r.code() != "workspace_not_found" {
                    wrong.push(format!("{path} {id}: a Member got {} {}", r.status, r.body));
                }
                if let Some(b) = before {
                    if row(id) != b {
                        wrong.push(format!("{path} {id}: a refused request changed the workspace"));
                    }
                }
            }
        }
        // A list naming its own and another's is refused whole.
        let before = row("ada-own");
        let r = post(port, "/cli/projects/reorder", &ada, &json!({ "ids": ["ben-ws", "ada-own"] }));
        if r.status != 404 || row("ada-own") != before {
            wrong.push(format!("reorder own+other: {} {}", r.status, r.body));
        }
        // Served: its own, and its own agent's hire.
        for id in ["ada-own", "ada-helper"] {
            for (path, body) in id_routes(id) {
                let r = post(port, path, &ada, &body);
                if !served(path, &r) {
                    wrong.push(format!("{path} {id}: a Member on its own got {} {}", r.status, r.body));
                }
            }
        }
        // Admin and owner: any workspace, as before.
        for (who, tok, ids) in [("admin", adm.as_str(), ["ben-ws", "loose"]), ("owner", OWNER_TOKEN, ["owner-ws", "ada-own"])] {
            for id in ids {
                for (path, body) in id_routes(id) {
                    let r = post(port, path, tok, &body);
                    if !served(path, &r) {
                        wrong.push(format!("{path} {id}: the {who} got {} {}", r.status, r.body));
                    }
                }
            }
        }
        finish(wrong);
    })
    .await
    .expect("client thread");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_member_names_only_its_own_workspaces_folder() {
    let _g = lock();
    let home = k2_core::test_env::TempHome::new();
    seed(home.path());
    let root = home.path().to_path_buf();
    let d = test_harness::start(OWNER_TOKEN).await;
    let port = d.port;
    let ada = add_login("ada", Role::Member);
    let adm = add_login("adm", Role::Admin);
    tokio::task::spawn_blocking(move || {
        let mut wrong = Vec::new();
        // Another's registered folder answers as a folder no workspace has.
        let unregistered = root.join("ws").join("nobodys");
        std::fs::create_dir_all(&unregistered).expect("folder");
        for (path, body) in folder_routes(&root, "nobodys") {
            let r = post(port, path, &ada, &body);
            if r.status != 403 || r.code() != "fs_needs_admin" {
                wrong.push(format!("{path} unregistered: expected the files gate's refusal, got {} {}", r.status, r.body));
            }
        }
        for id in OTHERS {
            for (path, body) in folder_routes(&root, id) {
                let before = row(id);
                let r = post(port, path, &ada, &body);
                if r.status != 403 || r.code() != "fs_needs_admin" {
                    wrong.push(format!("{path} {id}: a Member got {} {}", r.status, r.body));
                }
                if folder(&root, id).join(".git").exists() {
                    wrong.push(format!("{path} {id}: a refused request made a repository"));
                }
                if row(id) != before {
                    wrong.push(format!("{path} {id}: a refused request changed the workspace"));
                }
            }
        }
        // Its own folder and an Admin's reach go on to the route (which
        // answers for a folder that is a workspace already).
        for (who, tok, id) in [("Member", ada.as_str(), "ada-own"), ("admin", adm.as_str(), "ben-ws"), ("owner", OWNER_TOKEN, "loose")] {
            for (path, body) in folder_routes(&root, id) {
                let r = post(port, path, tok, &body);
                if r.status == 403 || r.status == 404 {
                    wrong.push(format!("{path} {id}: the {who} got {} {}", r.status, r.body));
                }
            }
        }
        finish(wrong);
    })
    .await
    .expect("client thread");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_member_still_opens_every_agent() {
    let _g = lock();
    let home = k2_core::test_env::TempHome::new();
    seed(home.path());
    let d = test_harness::start(OWNER_TOKEN).await;
    let port = d.port;
    let ada = add_login("ada", Role::Member);
    tokio::task::spawn_blocking(move || {
        let mut wrong = Vec::new();
        for id in ["ben-ws", "owner-ws", "ada-own"] {
            for (path, body) in [
                ("/cli/projects/activate", json!({ "projectId": id })),
                ("/cli/projects/touch-interaction", json!({ "id": id })),
            ] {
                let r = post(port, path, &ada, &body);
                if r.status != 200 {
                    wrong.push(format!("{path} {id}: {} {}", r.status, r.body));
                }
            }
        }
        finish(wrong);
    })
    .await
    .expect("client thread");
}

fn get(port: u16, path_and_query: &str) -> Resp {
    let req = format!("GET {path_and_query} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
    let mut stream = StdTcpStream::connect(("127.0.0.1", port)).expect("connect to test daemon");
    stream.set_read_timeout(Some(Duration::from_secs(30))).expect("set read timeout");
    stream.write_all(req.as_bytes()).expect("write request");
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).expect("read the answer");
    let text = String::from_utf8_lossy(&buf).to_string();
    let status = text
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or_else(|| panic!("no status line: {text:?}"));
    let body = text.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_else(|| panic!("no body: {text:?}"));
    Resp { status, body }
}

fn project_count() -> i64 {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row("SELECT COUNT(*) FROM projects", [], |r| r.get(0)).expect("count projects")
}

fn icon_of(id: &str) -> Option<String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row("SELECT icon_url FROM projects WHERE id = ?1", [id], |r| r.get::<_, Option<String>>(0)).expect("icon row")
}

fn set_principal(id: &str, login_id: Option<&str>) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute("UPDATE projects SET principal_login = ?1 WHERE id = ?2", rusqlite::params![login_id, id]).expect("principal");
}

fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_./".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_member_names_a_folder_only_as_its_own_workspace_is_stored() {
    let _g = lock();
    let home = k2_core::test_env::TempHome::new();
    seed(home.path());
    let root = home.path().to_path_buf();
    let d = test_harness::start(OWNER_TOKEN).await;
    let port = d.port;
    let ada = add_login("ada", Role::Member);
    tokio::task::spawn_blocking(move || {
        let mut wrong = Vec::new();
        let own = folder(&root, "ada-own").to_string_lossy().to_string();
        let owners = folder(&root, "owner-ws").to_string_lossy().to_string();
        let spellings = [
            ("a list in a string", serde_json::to_string(&vec![owners.clone()]).expect("json")),
            ("its own with a slash", format!("{own}/")),
            ("its own with a dot", format!("{own}/.")),
            ("its own with spaces", format!(" {own} ")),
        ];
        for (what, path) in spellings {
            for route in ["/cli/projects/create", "/cli/projects/add-without-git", "/cli/projects/add-from-path", "/cli/projects/init-git-and-open"] {
                let before = project_count();
                let r = post(port, route, &ada, &json!({ "name": "again", "path": path, "seedWiki": false, "seedAgentsMd": false }));
                if r.status != 403 || r.code() != "fs_needs_admin" {
                    wrong.push(format!("{route} {what}: a Member got {} {}", r.status, r.body));
                }
                if project_count() != before {
                    wrong.push(format!("{route} {what}: a refused request added a workspace"));
                }
            }
        }
        finish(wrong);
    })
    .await
    .expect("client thread");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_member_keeps_a_found_icon_only_in_its_own_workspace() {
    let _g = lock();
    let home = k2_core::test_env::TempHome::new();
    seed(home.path());
    let root = home.path().to_path_buf();
    for id in ["ada-own", "ben-ws"] {
        std::fs::write(folder(&root, id).join("favicon.svg"), "<svg xmlns='http://www.w3.org/2000/svg'/>").expect("icon file");
    }
    let d = test_harness::start(OWNER_TOKEN).await;
    let port = d.port;
    let ada = add_login("ada", Role::Member);
    tokio::task::spawn_blocking(move || {
        let mut wrong = Vec::new();
        let at = |id: &str| enc(&folder(&root, id).to_string_lossy());
        let mut ask = |who: &str, tok: &str, path_of: &str, id: &str, kept: bool| {
            let r = get(port, &format!("/cli/projects/get-icon?token={tok}&path={}&project_id={id}", at(path_of)));
            if r.status != 200 {
                wrong.push(format!("get-icon {who} {path_of}->{id}: {} {}", r.status, r.body));
            }
            if icon_of(id).is_some() != kept {
                wrong.push(format!("get-icon {who} {path_of}->{id}: icon kept {}, want {kept}", icon_of(id).is_some()));
            }
        };
        // Its own folder's icon into another's workspace: never kept.
        ask("Member", &ada, "ada-own", "owner-ws", false);
        // Another's own folder into that workspace: not the Member's to keep.
        ask("Member", &ada, "ben-ws", "ben-ws", false);
        // A folder that isn't the workspace's: not kept, whoever asks.
        ask("owner", OWNER_TOKEN, "ada-own", "loose", false);
        // Its own: kept, as before; the owner keeps any workspace's own.
        ask("Member", &ada, "ada-own", "ada-own", true);
        ask("owner", OWNER_TOKEN, "ben-ws", "ben-ws", true);
        finish(wrong);
    })
    .await
    .expect("client thread");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_person_an_agent_acts_for_decides_whose_it_is() {
    let _g = lock();
    let home = k2_core::test_env::TempHome::new();
    seed(home.path());
    let d = test_harness::start(OWNER_TOKEN).await;
    let port = d.port;
    let ada = add_login("ada", Role::Member);
    let ben = add_login("ben", Role::Member);
    let ada_id = connect_users::user_uuid("ada").expect("store").expect("ada's id");
    let ben_id = connect_users::user_uuid("ben").expect("store").expect("ben's id");
    // Hired by ada, acting for ben: ben's. No hire record, acting for ada: ada's.
    set_principal("ada-own", Some(&ben_id));
    set_principal("loose", Some(&ada_id));
    // A name, not an id, is never a match.
    set_principal("owner-ws", Some("ada"));
    tokio::task::spawn_blocking(move || {
        let mut wrong = Vec::new();
        let mut expect = |who: &str, tok: &str, id: &str, want: u16| {
            let r = post(port, "/cli/projects/pin", tok, &json!({ "projectId": id, "pinned": true }));
            if r.status != want {
                wrong.push(format!("pin {who} {id}: got {} want {want} {}", r.status, r.body));
            }
        };
        expect("ada", &ada, "ada-own", 404);
        expect("ben", &ben, "ada-own", 200);
        expect("ada", &ada, "loose", 200);
        expect("ben", &ben, "loose", 404);
        expect("ada", &ada, "owner-ws", 404);
        // The login removed and made again is another person: a new id.
        connect_users::remove_user("ada").expect("remove");
        connect_users::add_user("ada", PW).expect("add again");
        let ada2 = connect_users::create_session("ada");
        expect("ada (new)", &ada2, "loose", 404);
        finish(wrong);
    })
    .await
    .expect("client thread");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_member_sets_only_its_own_workspaces_settings() {
    let _g = lock();
    let home = k2_core::test_env::TempHome::new();
    seed(home.path());
    let root = home.path().to_path_buf();
    let d = test_harness::start(OWNER_TOKEN).await;
    let port = d.port;
    let ada = add_login("ada", Role::Member);
    let adm = add_login("adm", Role::Admin);
    tokio::task::spawn_blocking(move || {
        let mut wrong = Vec::new();
        let set = |tok: &str, project: &str| post(port, "/cli/workspace/set", tok, &json!({ "project": project, "fields": { "agent_mode": "manager" } }));
        let mode = |id: &str| -> Option<String> {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.query_row("SELECT agent_mode FROM projects WHERE id = ?1", [id], |r| r.get::<_, Option<String>>(0)).expect("mode")
        };
        for id in OTHERS {
            let before = mode(id);
            let by_path = folder(&root, id).to_string_lossy().to_string();
            for project in [by_path.as_str(), id] {
                let r = set(&ada, project);
                if r.status != 404 {
                    wrong.push(format!("workspace/set {project}: a Member got {} {}", r.status, r.body));
                }
            }
            if mode(id) != before {
                wrong.push(format!("workspace/set {id}: a refused request changed it"));
            }
        }
        let r = set(&ada, "no-such-ws");
        if r.status != 404 {
            wrong.push(format!("workspace/set no-such-ws: {} {}", r.status, r.body));
        }
        for (who, tok, id) in [("Member", ada.as_str(), "ada-own"), ("admin", adm.as_str(), "ben-ws"), ("owner", OWNER_TOKEN, "owner-ws")] {
            let r = set(tok, &folder(&root, id).to_string_lossy());
            if r.status != 200 || mode(id).as_deref() != Some("manager") {
                wrong.push(format!("workspace/set {id}: the {who} got {} {} (mode {:?})", r.status, r.body, mode(id)));
            }
        }
        finish(wrong);
    })
    .await
    .expect("client thread");
}
