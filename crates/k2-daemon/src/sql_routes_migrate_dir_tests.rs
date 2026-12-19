//! `POST /cli/db/migrate {dir}` and `/v1/w/<ws>/db/migrate {dir}`: whose
//! folder may be where. An agent, a login below Admin and an API key: in the
//! workspace, as plain folders and files, never through a link, every file
//! read before anything runs. The owner, an Owner or Admin login: anywhere.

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

    for who in [As::Agent, As::Member, As::ApiKey] {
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
        let (status, v) = r.migrate(As::Agent, None);
        assert_eq!(status, "400 Bad Request", "the default through a link: {v}");
        assert!(!v.to_string().contains(&*r.away.to_string_lossy()), "no path on this computer in the answer: {v}");
    }
    let _ = std::fs::remove_dir_all(r.ws.parent().unwrap());
}
