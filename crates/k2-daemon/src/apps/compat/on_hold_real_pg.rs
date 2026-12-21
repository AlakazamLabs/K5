//! `app compat on` against a real Postgres: from its first change to the
//! database until the App's record is kept, no other change gets the
//! database.
//! `#[ignore]`: runs only with REALPG_COMPAT=1 and Postgres binaries
//! (`REALPG_BIN`), on Linux.
//!
//! Run: `REALPG_COMPAT=1 cargo test -p k2-daemon --lib on_hold_real_pg -- --ignored --nocapture --test-threads=1`

use std::collections::HashMap;
use std::sync::{mpsc, Mutex};
use std::time::Duration;

use k2_core::deploy::store;
use serde_json::json;

use crate::caller_who::Who;
use crate::sql::secrets::FileSecretStore;
use crate::sql::sysops::SystemOps;
use crate::test_pg::Server;

static PORT: k2_core::test_env::JobPort = k2_core::test_env::JobPort::new(5466);
const APP: &str = "crm";

/// The server, except that once the claims key is written (the last step of
/// turning the layer on) it says so and waits until the other side has the
/// server's records.
struct Pause {
    srv: &'static Server,
    reached: Mutex<Option<mpsc::Sender<()>>>,
    go: Mutex<Option<mpsc::Receiver<()>>>,
}

impl Pause {
    fn after(&self, sql: &str) {
        if !sql.contains("INSERT INTO k2.claims_key") {
            return;
        }
        let Some(reached) = self.reached.lock().unwrap().take() else { return };
        reached.send(()).expect("the other side waits");
        let go = self.go.lock().unwrap().take().expect("once");
        go.recv_timeout(Duration::from_secs(60)).expect("the other side has the records");
    }
}

impl SystemOps for Pause {
    fn write_file(&self, path: &str, contents: &[u8], mode: u32) -> Result<(), String> {
        self.srv.write_file(path, contents, mode)
    }
    fn read_file(&self, path: &str) -> Result<Vec<u8>, String> {
        self.srv.read_file(path)
    }
    fn create_dir_all(&self, path: &str) -> Result<(), String> {
        self.srv.create_dir_all(path)
    }
    fn remove_path(&self, path: &str) -> Result<(), String> {
        self.srv.remove_path(path)
    }
    fn path_exists(&self, path: &str) -> bool {
        self.srv.path_exists(path)
    }
    fn systemctl(&self, args: &[&str]) -> Result<String, String> {
        self.srv.systemctl(args)
    }
    fn systemctl_query(&self, args: &[&str]) -> String {
        self.srv.systemctl_query(args)
    }
    fn run_helper(&self, args: &[&str], stdin: Option<&[u8]>) -> Result<String, String> {
        let r = self.srv.run_helper(args, stdin);
        self.after(&String::from_utf8_lossy(stdin.unwrap_or_default()));
        r
    }
    fn run_cmd(&self, cmd: &str, args: &[&str], env: &[(&str, &str)], stdin: Option<&[u8]>) -> Result<Vec<u8>, String> {
        let r = self.srv.run_cmd(cmd, args, env, stdin);
        self.after(&format!("{} {}", args.join(" "), String::from_utf8_lossy(stdin.unwrap_or_default())));
        r
    }
    fn run_sql(&self, c: &crate::sql::ops::one_query::RoleSql<'_>, sql: &str) -> Result<Vec<u8>, String> {
        let r = self.srv.run_sql(c, sql);
        self.after(sql);
        r
    }
    fn sleep_ms(&self, ms: u64) {
        self.srv.sleep_ms(ms)
    }
}

#[test]
#[ignore = "runs only with REALPG_COMPAT=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_compat_on_holds_the_database_until_its_record() {
    assert_eq!(std::env::var("REALPG_COMPAT").as_deref(), Ok("1"), "REALPG_COMPAT=1 marks the throwaway job");
    let (srv, _stop) = Server::start(*PORT, "rph");
    let major = srv.major();
    let _home = crate::test_support::TempHome::new();
    let _g = crate::sql::sql_server_test_lock();
    k2_core::db::init_for_tests();
    crate::vault::ensure_test_vault();

    let ws = format!("ws-rph-{}", &uuid::Uuid::new_v4().to_string()[..8]);
    let dir = std::env::temp_dir().join(format!("k2-rph-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(k2_core::workspace_dot_dir(&dir).join("db/migrations")).unwrap();
    let path = dir.to_string_lossy().into_owned();
    {
        let h = k2_core::db::shared();
        let conn = h.lock();
        for t in ["sql_grants", "sql_server", "sql_clusters", "sql_databases", "app_compat", "app_identity_issuers"] {
            conn.execute(&format!("DELETE FROM {t}"), []).unwrap();
        }
        conn.execute("INSERT INTO sql_server (id, status, installed_major, listen, updated_at) VALUES (1, 'running', ?1, 'localhost', 1)", [major as i64]).unwrap();
        conn.execute("INSERT INTO projects (id, name, path, handle) VALUES (?1, ?1, ?2, ?1)", rusqlite::params![ws, path]).unwrap();
        let svc = k2_core::published_services::insert(
            &conn,
            &ws,
            APP,
            k2_core::published_services::CMD_APP_SENTINEL,
            "/tmp/k2-rph-app",
            0,
            k2_core::published_services::EXPOSE_LOCAL,
            k2_core::published_services::DESIRED_STOPPED,
            k2_core::published_services::KIND_CMD,
            "",
        )
        .unwrap();
        store::insert_app(
            &conn,
            &store::NewApp { app_id: APP, service_id: &svc.id, seed_id: None, owner_workspace: &ws, isolation: "container", memory_limit_bytes: None, front_port: 0, created_by: "owner" },
        )
        .unwrap();
    }
    let secrets = FileSecretStore::default();
    let created = crate::sql::ops::create_database(srv, &secrets, &ws, 1, None, None).expect("create db");
    let db = created["name"].as_str().expect("name").to_string();

    let (reached, is_reached) = mpsc::channel();
    let (go, gone) = mpsc::channel();
    let ops: &'static Pause = Box::leak(Box::new(Pause { srv, reached: Mutex::new(Some(reached)), go: Mutex::new(Some(gone)) }));
    // The other side: once the last step is in Postgres it holds the
    // server's records, so the App's record can't be kept yet, and asks for
    // the database as a drop would.
    let records = k2_core::db::shared();
    let name = db.clone();
    let other = std::thread::spawn(move || {
        is_reached.recv_timeout(Duration::from_secs(120)).expect("the layer's last step ran");
        let conn = records.lock();
        go.send(()).expect("the turn-on waits");
        let got = crate::sql::switch::hold_database(&name).map(|_| ()).map_err(|e| e.code());
        drop(conn);
        got
    });
    let on = crate::sql::routes::with_test_ops(ops, || {
        super::routes::handle(super::routes::ON, &Who::Owner, json!({ "app": APP, "db": db }).to_string().as_bytes(), &HashMap::new())
    })
    .map_err(|r| format!("{} {}: {}", r.status, r.code, r.hint));
    let got = other.join().expect("the other side");
    assert!(on.as_ref().is_ok_and(|v| v["ok"] == true), "compat on: {on:?}");
    assert_eq!(got, Err("not_ready"), "another change got {db} after the layer was on and before the App's record was kept");
    assert!(super::door_config::load(APP).expect("read").is_some(), "the App's record");
}
