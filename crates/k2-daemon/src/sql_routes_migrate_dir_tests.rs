//! `POST /cli/db/migrate {dir}` and `/v1/w/<ws>/db/migrate {dir}`: whose
//! folder may be where. An agent, a login below Admin and an API key: in the
//! workspace, as plain folders and files, never through a link, every file
//! read before anything runs. An agent whose workspace isn't held to its
//! folder: also a folder elsewhere, by its path or through a link, and a file
//! that is a link, but nothing closed to everybody. The owner, an Owner or
//! Admin login: anywhere.

use super::*;
use crate::routes::http::V1Principal;
use crate::session_token::HookPrincipal;
use crate::sql::{ops, secrets::FileSecretStore, sysops::FakeSystemOps};

#[derive(Clone, Copy, Debug)]
enum As {
    Agent,
    Member,
    OwnerOrAdmin,
    ApiKey,
    V1Owner,
}

struct Rig {
    ws: std::path::PathBuf,
    away: std::path::PathBuf,
    pid: String,
    handle: String,
    ops: &'static FakeSystemOps,
}

impl Rig {
    fn mode(&self, m: &str) {
        k2_core::db::shared().lock().execute("UPDATE projects SET isolation_mode = ?1 WHERE id = ?2", rusqlite::params![m, self.pid]).unwrap();
    }

    /// All the SQL that was sent.
    fn sent(&self) -> String {
        self.ops.pg.lock().expect("pg").psql_sql.join("\n")
    }

    fn migrate(&self, who: As, dir: Option<&str>) -> (String, serde_json::Value) {
        let path = self.ws.to_string_lossy().into_owned();
        let mut body = serde_json::json!({ "project": path });
        if let Some(d) = dir {
            body["dir"] = serde_json::json!(d);
        }
        let body = body.to_string();
        let r = routes::with_fake_ops(self.ops, || match who {
            As::Agent => {
                let agent = HookPrincipal { workspace_uuid: self.pid.clone(), agent_address: "agent".into() };
                dispatch_post_as("/cli/db/migrate", body.as_bytes(), Some(agent), false)
            }
            As::Member => dispatch_post_as("/cli/db/migrate", body.as_bytes(), None, false),
            As::OwnerOrAdmin => dispatch_post_as("/cli/db/migrate", body.as_bytes(), None, true),
            As::ApiKey => crate::v1_db::handle_v1_db_migrate(&api_key(), &self.handle, body.as_bytes()),
            As::V1Owner => crate::v1_db::handle_v1_db_migrate(&V1Principal::Owner, &self.handle, body.as_bytes()),
        });
        let v = serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("JSON ({e}): {}", r.body));
        (r.status.to_string(), v)
    }
}

fn api_key() -> V1Principal {
    V1Principal::Api(k2_core::api_keys::ApiPrincipal {
        id: "k-migrate-dir".into(),
        anthropic_key: None,
        provider: None,
        base_url: None,
        scope: "owner".into(),
        allowed_workspaces: Some("*".into()),
        capabilities: k2_core::api_keys::ApiCapabilities { host_sessions: false, canonical_message: false, sandboxes: false, db: true, hire: false },
    })
}

fn rig() -> Rig {
    let base = dunce::canonicalize(std::env::temp_dir()).unwrap().join(format!("k2-migdir-{}", uuid::Uuid::new_v4()));
    let (ws, away) = (base.join("ws"), base.join("away"));
    for d in [ws.join(".k2/db/migrations"), ws.join("sql"), ws.join("mixed"), ws.join("partial"), ws.join("dangling"), ws.join("pipe"), away.clone()] {
        std::fs::create_dir_all(d).unwrap();
    }
    for f in [ws.join(".k2/db/migrations/0001_own.sql"), ws.join("sql/0002_more.sql"), away.join("0003_away.sql"), ws.join("partial/0005_first.sql")] {
        let table = f.file_stem().unwrap().to_string_lossy().into_owned();
        std::fs::write(f, format!("CREATE TABLE t{table} (id int);\n")).unwrap();
    }
    std::fs::write(away.join("note.txt"), "x").unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&away, ws.join("linked")).unwrap();
        std::os::unix::fs::symlink(ws.join("sql"), ws.join("linked-in")).unwrap();
        std::os::unix::fs::symlink(away.join("0003_away.sql"), ws.join("mixed/0004_linked.sql")).unwrap();
        // A file in the workspace, then one through a link: nothing runs.
        std::os::unix::fs::symlink(away.join("0003_away.sql"), ws.join("partial/0006_linked.sql")).unwrap();
        // Links to what isn't there: the same answer as to what is.
        std::os::unix::fs::symlink(away.join("no-such.sql"), ws.join("dangling/0007_gone.sql")).unwrap();
        std::os::unix::fs::symlink(away.join("no-such"), ws.join("gone")).unwrap();
        // A pipe: refused at once, never waited on.
        let fifo = std::ffi::CString::new(ws.join("pipe/0008_pipe.sql").to_string_lossy().into_owned()).unwrap();
        // SAFETY: a valid path for a new pipe.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0, "a pipe");
    }
    let pid = uuid::Uuid::new_v4().to_string();
    let h = k2_core::db::shared();
    let conn = h.lock();
    conn.execute("INSERT INTO projects (id, name, path) VALUES (?1, 'migdir', ?2)", rusqlite::params![pid, ws.to_string_lossy()]).unwrap();
    k2_core::workspace::handle::backfill_project_handle(&conn, &pid).expect("handle");
    let handle = k2_core::workspace::handle::project_handle_for_path(&conn, &ws.to_string_lossy()).expect("handle");
    for t in ["sql_grants", "sql_databases", "sql_clusters", "sql_server"] {
        conn.execute(&format!("DELETE FROM {t}"), []).unwrap();
    }
    conn.execute("INSERT INTO sql_server (id, status, installed_major, listen, updated_at) VALUES (1, 'running', 16, 'localhost', 1)", []).unwrap();
    drop(conn);
    let ops: &'static FakeSystemOps = Box::leak(Box::new(FakeSystemOps::baked()));
    ops::create_database(ops, &FileSecretStore::default(), &pid, 1, None, None).expect("create");
    Rig { ws, away, pid, handle, ops }
}

#[test]
fn a_migrations_folder_is_in_the_workspace_unless_the_owner_names_another() {
    let _home = crate::test_support::TempHome::new();
    let _g = crate::sql::sql_server_test_lock();
    k2_core::db::init_for_tests();
    let r = rig();
    let away = r.away.to_string_lossy().into_owned();
    let inside = r.ws.join("sql").to_string_lossy().into_owned();
    let missing_away = r.away.join("no-such").to_string_lossy().into_owned();
    let sent = || r.ops.pg.lock().expect("pg").psql_sql.join("\n");

    // An agent behind its folder fence; the others with none.
    for who in [As::Agent, As::Member, As::ApiKey] {
        r.mode(if matches!(who, As::Agent) { "fence" } else { "off" });
        let mut named = vec![away.as_str(), "../away", missing_away.as_str(), "../no-such", "/", ".."];
        if cfg!(unix) {
            named.extend(["linked", "linked/../../away", "mixed", "linked-in", "partial", "dangling", "gone", "pipe"]);
        }
        for dir in named {
            let (status, v) = r.migrate(who, Some(dir));
            assert_eq!(status, "400 Bad Request", "{who:?} {dir}: {v}");
            assert_eq!(v["error"]["code"], "usage", "{who:?} {dir}: {v}");
            assert!(v["error"]["hint"].as_str().unwrap_or("").contains("inside the workspace"), "{who:?} {dir}: {v}");
            assert!(!sent().contains("t0003_away"), "{who:?} {dir}: nothing from there ran");
            assert!(!sent().contains("t0005_first"), "{who:?} {dir}: nothing ran before the refusal");
        }
        // In the workspace: by name, by full path, and the default. Not
        // there: said as such.
        for dir in [Some("sql"), Some(inside.as_str()), Some("sql/../sql"), None] {
            let (status, v) = r.migrate(who, dir);
            assert_eq!((status.as_str(), &v["ok"]), ("200 OK", &serde_json::json!(true)), "{who:?} {dir:?}: {v}");
        }
        let (status, v) = r.migrate(who, Some("no-such"));
        assert_eq!((status.as_str(), &v["error"]["code"]), ("404 Not Found", &serde_json::json!("not_found")), "{who:?}: {v}");
    }
    for who in [As::OwnerOrAdmin, As::V1Owner] {
        let (status, v) = r.migrate(who, Some(&away));
        assert_eq!(status, "200 OK", "{who:?}: {v}");
    }
    assert!(sent().contains("t0003_away"), "the owner's folder ran");
    // The default folder through a link out of the workspace: refused too.
    #[cfg(unix)]
    {
        let default = r.ws.join(".k2/db/migrations");
        std::fs::remove_dir_all(&default).unwrap();
        std::os::unix::fs::symlink(&r.away, &default).unwrap();
        r.mode("fence");
        let (status, v) = r.migrate(As::Agent, None);
        assert_eq!(status, "400 Bad Request", "the default through a link: {v}");
        assert!(!v.to_string().contains(&*r.away.to_string_lossy()), "no path on this computer in the answer: {v}");
    }
    let _ = std::fs::remove_dir_all(r.ws.parent().unwrap());
}

/// The whole `.k2` on another disk, or another folder on the way: an agent's
/// run works where its workspace isn't held to its folder. Behind the fence,
/// and for an API key or a login below Admin, it doesn't.
#[cfg(unix)]
#[test]
fn an_agents_folder_kept_elsewhere_runs_where_the_workspace_isnt_held() {
    use std::os::unix::fs::symlink;
    let _home = crate::test_support::TempHome::new();
    let _g = crate::sql::sql_server_test_lock();
    k2_core::db::init_for_tests();
    let r = rig();
    std::fs::rename(r.ws.join(".k2"), r.away.join("dot")).unwrap();
    symlink(r.away.join("dot"), r.ws.join(".k2")).unwrap();

    r.mode("fence");
    let (status, v) = r.migrate(As::Agent, None);
    assert_eq!((status.as_str(), &v["error"]["code"]), ("400 Bad Request", &serde_json::json!("usage")), "behind the fence: {v}");
    r.mode("off");
    for who in [As::Member, As::ApiKey] {
        let (status, v) = r.migrate(who, None);
        assert_eq!(status, "400 Bad Request", "{who:?}: {v}");
    }
    assert!(!r.sent().contains("t0001_own"), "nothing ran");
    let (status, v) = r.migrate(As::Agent, None);
    assert_eq!((status.as_str(), &v["applied"]), ("200 OK", &serde_json::json!(["0001_own"])), "{v}");
    let (status, v) = r.migrate(As::Agent, Some("linked-in"));
    assert_eq!((status.as_str(), &v["applied"]), ("200 OK", &serde_json::json!(["0002_more"])), "a link inside: {v}");
    let _ = std::fs::remove_dir_all(r.ws.parent().unwrap());
}

/// An agent's run where its workspace isn't held to its folder: a folder
/// elsewhere by its path or through a link, and files that are links.
#[cfg(unix)]
#[test]
fn an_agent_that_isnt_held_runs_migrations_from_elsewhere() {
    let _home = crate::test_support::TempHome::new();
    let _g = crate::sql::sql_server_test_lock();
    k2_core::db::init_for_tests();
    let r = rig();
    let away = r.away.to_string_lossy().into_owned();
    let shared = other(&r, "shared", "off").join("sql").to_string_lossy().into_owned();
    // The folder, its files, and what is new in it (a migration runs once).
    let runs = [
        (away.as_str(), 1, vec!["0003_away"]),
        ("../away", 1, vec![]),
        ("sql/../../away", 1, vec![]),
        ("linked", 1, vec![]),
        ("mixed", 1, vec!["0004_linked"]),
        ("partial", 2, vec!["0005_first", "0006_linked"]),
        (shared.as_str(), 1, vec!["0021_theirs"]),
    ];
    for (dir, files, new) in &runs {
        let (status, v) = r.migrate(As::Agent, Some(dir));
        assert_eq!((status.as_str(), &v["discovered"], &v["applied"]), ("200 OK", &serde_json::json!(files), &serde_json::json!(new)), "{dir}: {v}");
    }
    assert!(r.sent().contains("t0003_away") && r.sent().contains("t0021_theirs"), "it ran");
    for dir in ["../no-such", "no-such"] {
        let (status, v) = r.migrate(As::Agent, Some(dir));
        assert_eq!((status.as_str(), &v["error"]["code"]), ("404 Not Found", &serde_json::json!("not_found")), "{dir}: {v}");
    }
    // Held, by its fence or since a sandboxed session: none of them.
    r.mode("fence");
    runs.iter().for_each(|(dir, ..)| refused(&r, dir));
    r.mode("off");
    k2_core::workspace::own_file::note_sandboxed(&r.ws).expect("noted");
    runs.iter().for_each(|(dir, ..)| refused(&r, dir));
    let _ = std::fs::remove_dir_all(r.ws.parent().unwrap());
}

/// What is closed to every agent stays closed to one that isn't held, as the
/// folder and as a file that is a link; and a file that can't be used stops
/// the run before the one ahead of it is applied.
#[cfg(unix)]
#[test]
fn an_agent_that_isnt_held_gets_nothing_that_is_closed_and_nothing_half_applied() {
    use std::os::unix::fs::symlink;
    let home = crate::test_support::TempHome::new();
    let _g = crate::sql::sql_server_test_lock();
    k2_core::db::init_for_tests();
    let r = rig();
    let walled = other(&r, "walled", "fence").join("sql");
    let theirs = other(&r, "beside", "off").join(".k2/db/migrations");
    let (own, keys) = (k2_core::paths::k2_home().join("db/migrations"), home.path().join(".ssh"));
    for d in [&own, &keys] {
        std::fs::create_dir_all(d).unwrap();
        std::fs::write(d.join("0021_theirs.sql"), "CREATE TABLE t0021_theirs (id int);\n").unwrap();
    }
    for (i, closed) in [own, keys, walled, theirs].into_iter().enumerate() {
        symlink(&closed, r.ws.join(format!("closed-{i}"))).unwrap();
        half(&r, &format!("half-{i}"), |at| symlink(closed.join("0021_theirs.sql"), at).unwrap());
        for dir in [closed.to_string_lossy().into_owned(), format!("closed-{i}"), format!("half-{i}")] {
            refused(&r, &dir);
        }
    }
    half(&r, "half-twice", |at| std::fs::hard_link(r.away.join("0003_away.sql"), at).unwrap());
    half(&r, "half-gone", |at| symlink(r.away.join("no-such.sql"), at).unwrap());
    half(&r, "half-folder", |at| symlink(&r.away, at).unwrap());
    half(&r, "half-big", |at| std::fs::write(at, " ".repeat(4 * 1024 * 1024 + 1)).unwrap());
    for dir in ["half-twice", "half-gone", "half-folder", "half-big", "dangling", "pipe", "gone", "/"] {
        refused(&r, dir);
    }
    assert!(!r.sent().contains("t0010_first") && !r.sent().contains("t0021_theirs"), "nothing ran");
    let _ = std::fs::remove_dir_all(r.ws.parent().unwrap());
}

/// Another workspace beside the rig's, with a migration in `sql` and one in
/// its own folder.
#[cfg(unix)]
fn other(r: &Rig, name: &str, mode: &str) -> std::path::PathBuf {
    let ws = r.ws.parent().unwrap().join(name);
    for d in ["sql", ".k2/db/migrations"] {
        std::fs::create_dir_all(ws.join(d)).unwrap();
        std::fs::write(ws.join(d).join("0021_theirs.sql"), "CREATE TABLE t0021_theirs (id int);\n").unwrap();
    }
    let id = uuid::Uuid::new_v4().to_string();
    k2_core::db::shared()
        .lock()
        .execute("INSERT INTO projects (id, name, path, isolation_mode) VALUES (?1, ?2, ?3, ?4)", rusqlite::params![id, name, ws.to_string_lossy(), mode])
        .unwrap();
    ws
}

/// A folder `name` in the workspace with a plain migration, and after it the
/// one `second` puts there.
#[cfg(unix)]
fn half(r: &Rig, name: &str, second: impl FnOnce(&std::path::Path)) {
    let dir = r.ws.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("0010_first.sql"), "CREATE TABLE t0010_first (id int);\n").unwrap();
    second(&dir.join("0011_second.sql"));
}

/// The agent's run of `dir` is refused, and no path on this computer that it
/// didn't name is said.
#[cfg(unix)]
fn refused(r: &Rig, dir: &str) {
    let (status, v) = r.migrate(As::Agent, Some(dir));
    assert_eq!((status.as_str(), &v["error"]["code"]), ("400 Bad Request", &serde_json::json!("usage")), "{dir}: {v}");
    let base = r.ws.parent().unwrap().to_string_lossy().into_owned();
    assert!(dir.starts_with('/') || !v.to_string().contains(&base), "{dir}: {v}");
}
