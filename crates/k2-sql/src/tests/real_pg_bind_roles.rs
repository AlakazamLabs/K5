//! Real Postgres: which roles granted to a database's login `db doctor`
//! lists, because they reach past that database.
//!
//! `#[ignore]`: it runs only where REALPG_BINDROLE=1 is set, with a Postgres
//! server's binaries (`REALPG_BIN`: `initdb`, `pg_ctl`, `postgres`, `psql`;
//! default `/usr/lib/postgresql/17/bin`; scripts/test/supa-compat-drills.sh
//! unpacks PGDG's packages when a node has none), as an ordinary user. Run
//! it on 16 and on 17: their `pg_*` roles differ.
//!
//! It makes its own throwaway server under `/tmp` on port 5473 (K2's band,
//! never the box's own). K2's own create, bind, store and doctor paths run
//! unchanged; only `SystemOps` points at the throwaway server.
//!
//! Run: `REALPG_BINDROLE=1 cargo test -p k2-sql --lib real_pg_bind_roles -- --ignored --nocapture --test-threads=1`
//! with every K2_* variable cleared. Every check prints PASS/FAIL; the test
//! fails if any did.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::*;
use crate::sysops::{RealSystemOps, SystemOps};

static PORT: k2_core::test_env::JobPort = k2_core::test_env::JobPort::new(5473);

fn bin() -> String {
    std::env::var("REALPG_BIN").unwrap_or_else(|_| "/usr/lib/postgresql/17/bin".into())
}

fn run(prog: &str, args: &[&str], env: &[(&str, &str)], stdin: Option<&[u8]>) -> Result<String, String> {
    let mut e: Vec<(&str, &str)> = vec![("PSQLRC", "/dev/null"), ("LC_ALL", "C")];
    e.extend_from_slice(env);
    let out = RealSystemOps.run_cmd(prog, args, &e, stdin)?;
    Ok(String::from_utf8_lossy(&out).trim().to_string())
}

struct Server {
    root: PathBuf,
}

impl Server {
    fn sock(&self) -> String {
        self.root.join("sock").to_string_lossy().into_owned()
    }
    fn data(&self) -> String {
        self.root.join("data").to_string_lossy().into_owned()
    }
    /// A script as `role` over the socket (trust): one session, the rows
    /// of every statement, one per line.
    fn script(&self, role: &str, db: &str, sql: &str) -> Result<Vec<String>, String> {
        let p = PORT.to_string();
        let out = run(
            &format!("{}/psql", bin()),
            &["-X", "-q", "-tA", "-h", &self.sock(), "-p", &p, "-U", role, "-d", db, "-v", "ON_ERROR_STOP=1"],
            &[],
            Some(sql.as_bytes()),
        )?;
        Ok(out.lines().map(str::to_string).collect())
    }
    fn su(&self, db: &str, sql: &str) -> Vec<String> {
        self.script("postgres", db, sql).unwrap_or_else(|e| panic!("superuser SQL failed: {e}\n{sql}"))
    }
}

struct Stop(&'static Server);

impl Drop for Stop {
    fn drop(&mut self) {
        let _ = run(&format!("{}/pg_ctl", bin()), &["-D", &self.0.data(), "-m", "immediate", "-w", "stop"], &[], None);
        let _ = std::fs::remove_dir_all(&self.0.root);
    }
}

impl SystemOps for Server {
    fn write_file(&self, path: &str, contents: &[u8], mode: u32) -> Result<(), String> {
        RealSystemOps.write_file(path, contents, mode)
    }
    fn read_file(&self, path: &str) -> Result<Vec<u8>, String> {
        RealSystemOps.read_file(path)
    }
    fn create_dir_all(&self, path: &str) -> Result<(), String> {
        RealSystemOps.create_dir_all(path)
    }
    fn remove_path(&self, path: &str) -> Result<(), String> {
        RealSystemOps.remove_path(path)
    }
    fn path_exists(&self, path: &str) -> bool {
        RealSystemOps.path_exists(path)
    }
    fn systemctl(&self, args: &[&str]) -> Result<String, String> {
        Err(format!("systemctl {} is not part of the test", args.join(" ")))
    }
    fn systemctl_query(&self, _args: &[&str]) -> String {
        "active".into()
    }
    /// The root helper's `psql [--cluster M] -d <db> …`: superuser, SQL on
    /// stdin, over the throwaway server's socket.
    fn run_helper(&self, args: &[&str], stdin: Option<&[u8]>) -> Result<String, String> {
        if args.first().copied() != Some("psql") {
            return Err(format!("helper {} is not part of the test", args.join(" ")));
        }
        let mut rest: Vec<&str> = Vec::new();
        let mut it = args[1..].iter();
        while let Some(a) = it.next() {
            if *a == "--cluster" {
                it.next();
                continue;
            }
            rest.push(a);
        }
        let p = PORT.to_string();
        let sock = self.sock();
        let mut full: Vec<&str> = vec!["-X", "-h", &sock, "-p", &p, "-U", "postgres"];
        full.extend(rest);
        run(&format!("{}/psql", bin()), &full, &[], stdin)
    }
    /// The daemon's own psql runs: this server's binaries and port.
    fn run_cmd(&self, cmd: &str, args: &[&str], env: &[(&str, &str)], stdin: Option<&[u8]>) -> Result<Vec<u8>, String> {
        let tool = Path::new(cmd).file_name().and_then(|n| n.to_str()).unwrap_or(cmd);
        let mut env: Vec<(&str, &str)> = env.to_vec();
        env.push(("PSQLRC", "/dev/null"));
        let p = PORT.to_string();
        let mut mapped: Vec<&str> = args.to_vec();
        for i in 1..mapped.len() {
            if mapped[i - 1] == "-p" {
                mapped[i] = &p;
            }
        }
        RealSystemOps.run_cmd(&format!("{}/{tool}", bin()), &mapped, &env, stdin)
    }
    /// The role runs at this rig's port (the records name another).
    fn run_sql(&self, c: &crate::ops::one_query::RoleSql<'_>, sql: &str) -> Result<Vec<u8>, String> {
        let here = crate::ops::one_query::RoleSql { port: *PORT, ..*c };
        crate::ops::one_query::run(&here, sql)
    }
    fn sleep_ms(&self, ms: u64) {
        std::thread::sleep(Duration::from_millis(ms));
    }
}

fn check(name: &str, ok: bool, detail: impl std::fmt::Debug, fails: &mut Vec<String>) {
    if ok {
        eprintln!("PASS {name}");
    } else {
        eprintln!("FAIL {name}: {detail:?}");
        fails.push(format!("{name}: {detail:?}"));
    }
}

/// The roles granted to `login` itself.
fn granted_to(srv: &Server, login: &str) -> Vec<String> {
    srv.su(
        "postgres",
        &format!(
            "SELECT g.rolname FROM pg_auth_members m JOIN pg_roles g ON g.oid = m.roleid \
             JOIN pg_roles l ON l.oid = m.member WHERE l.rolname = '{login}' ORDER BY 1;"
        ),
    )
}

fn recorded(db: &str) -> Option<String> {
    k2_core::db::shared()
        .lock()
        .query_row("SELECT bind_role FROM sql_databases WHERE name = ?1", [db], |r| r.get(0))
        .expect("the database's record")
}

/// A throwaway server with K2's own databases on it, and an owner's roles.
struct Rig {
    srv: &'static Server,
    pid: String,
    db: String,
    other_db: String,
    secrets: crate::secrets::FileSecretStore,
    dirs: Vec<PathBuf>,
    _stop: Stop,
    _home: k2_core::test_env::TempHome,
    _g: k2_core::test_env::SerialGuard,
}

/// The owner-made roles that reach past a database, themselves or through
/// another role. `o_plain`, `o_group`, `o_in_group` and `O_Mixed` don't.
const REACHES_PAST: [&str; 13] = [
    "o_super", "o_createrole", "o_repl", "o_bypass", "o_in_super", "o_in_createrole", "o_in_repl", "o_in_bypass",
    "o_reads", "o_far", "o_noinherit", "o_admin", "o_other_login",
];

fn rig() -> Rig {
    assert_eq!(std::env::var("REALPG_BINDROLE").as_deref(), Ok("1"), "REALPG_BINDROLE=1 marks the throwaway job");
    assert!(Path::new(&format!("{}/initdb", bin())).exists(), "{}/initdb: install Postgres (REALPG_BIN)", bin());
    let version = run(&format!("{}/postgres", bin()), &["--version"], &[], None).expect("postgres --version");
    eprintln!("server: {version}");
    if let Ok(major) = std::env::var("REALPG_MAJOR") {
        assert!(version.contains(&format!(" {major}.")), "REALPG_MAJOR={major} but the server is {version}");
    }
    let root = PathBuf::from(format!("/tmp/k2rbr-{}", &uuid::Uuid::new_v4().to_string()[..8]));
    std::fs::create_dir_all(root.join("sock")).unwrap();
    let srv: &'static Server = Box::leak(Box::new(Server { root }));
    let _stop = Stop(srv);
    run(&format!("{}/initdb", bin()), &["-D", &srv.data(), "-U", "postgres", "--auth-local=trust", "--auth-host=scram-sha-256", "-E", "UTF8"], &[], None)
        .expect("initdb");
    let opts = format!("-p {PORT} -k {} -c listen_addresses=127.0.0.1 -c password_encryption=scram-sha-256", srv.sock());
    run(&format!("{}/pg_ctl", bin()), &["-D", &srv.data(), "-o", &opts, "-l", &format!("{}.log", srv.data()), "-w", "start"], &[], None).expect("pg_ctl start");

    let _home = k2_core::test_env::TempHome::new();
    let _g = sql_server_test_lock();
    k2_core::db::init_for_tests();
    seed_running_sidecar();
    let secrets = crate::secrets::FileSecretStore::default();
    let mut dirs = Vec::new();
    let mut database = |name: &str| {
        let dir = std::env::temp_dir().join(format!("k2-rbr-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let pid = insert_project(name, &dir.to_string_lossy());
        let made = ops::create_database(srv, &secrets, &pid, 1, None, None).expect("create db");
        dirs.push(dir);
        (pid, made["name"].as_str().expect("db name").to_string())
    };
    let (pid, db) = database("bind-roles");
    let (_, other_db) = database("bind-roles-other");
    srv.su(
        "postgres",
        &format!(
            "CREATE ROLE o_plain; CREATE ROLE o_group; CREATE ROLE o_in_group; GRANT o_group TO o_in_group;\n\
             CREATE ROLE \"O_Mixed\";\n\
             CREATE ROLE o_super SUPERUSER; CREATE ROLE o_createrole CREATEROLE;\n\
             CREATE ROLE o_repl REPLICATION; CREATE ROLE o_bypass BYPASSRLS;\n\
             CREATE ROLE o_in_super; GRANT o_super TO o_in_super;\n\
             CREATE ROLE o_in_createrole; GRANT o_createrole TO o_in_createrole;\n\
             CREATE ROLE o_in_repl; GRANT o_repl TO o_in_repl;\n\
             CREATE ROLE o_in_bypass; GRANT o_bypass TO o_in_bypass;\n\
             CREATE ROLE o_reads; GRANT pg_read_all_data TO o_reads;\n\
             CREATE ROLE o_mid; GRANT pg_monitor TO o_mid; CREATE ROLE o_far; GRANT o_mid TO o_far;\n\
             CREATE ROLE o_noinherit; GRANT pg_signal_backend TO o_noinherit WITH INHERIT FALSE;\n\
             CREATE ROLE o_admin; GRANT pg_monitor TO o_admin WITH ADMIN TRUE, INHERIT FALSE, SET FALSE;\n\
             CREATE ROLE o_other_login; GRANT \"{other_db}_agent\" TO o_other_login;"
        ),
    );
    Rig { srv, pid, db, other_db, secrets, dirs, _stop, _home, _g }
}

fn done(dirs: &[PathBuf], fails: &[String]) {
    for dir in dirs {
        let _ = std::fs::remove_dir_all(dir);
    }
    assert!(fails.is_empty(), "{} check(s) failed:\n{}", fails.len(), fails.join("\n"));
}

#[test]
#[ignore = "needs REALPG_BINDROLE=1 and a Postgres server's binaries (REALPG_BIN); makes its own throwaway server"]
fn real_pg_the_doctor_lists_logins_that_reach_past_their_database() {
    let r = rig();
    let (srv, pid, db) = (r.srv, r.pid.as_str(), r.db.as_str());
    let agent = format!("{db}_agent");
    let mut fails = Vec::new();
    let held = |v: &serde_json::Value| -> Vec<(String, String)> {
        let mut l: Vec<(String, String)> = v["heldBindRoles"]
            .as_array()
            .unwrap_or_else(|| panic!("the doctor lists held roles: {v}"))
            .iter()
            .map(|h| (h["database"].as_str().unwrap_or("").to_string(), h["role"].as_str().unwrap_or("").to_string()))
            .collect();
        l.sort();
        l
    };

    // Plain roles, bound and granted, are nothing to list.
    ops::bind_role(srv, Some(db), Some(pid), "o_made_by_bind").expect("bind a new role");
    srv.su("postgres", &format!("GRANT o_plain, o_in_group, \"O_Mixed\" TO \"{agent}\";"));
    let v = supervisor::doctor_with(srv);
    check("plain roles aren't listed", held(&v).is_empty(), &v["heldBindRoles"], &mut fails);

    // One with rights in two databases is, with both names.
    for name in [db, r.other_db.as_str()] {
        srv.su(name, "GRANT USAGE ON SCHEMA public TO o_plain;");
    }
    let v = supervisor::doctor_with(srv);
    let both = &v["heldBindRoles"][0]["databases"];
    check("a role with rights in two databases is listed with both", held(&v) == [(db.to_string(), "o_plain".to_string())] && both.as_array().is_some_and(|b| b.len() == 2), &v["heldBindRoles"], &mut fails);
    for name in [db, r.other_db.as_str()] {
        srv.su(name, "REVOKE USAGE ON SCHEMA public FROM o_plain;");
    }

    // Every role that reaches past the database is, whatever way it does.
    // (pg_database_owner can't be granted to anyone.)
    let mut past: Vec<String> = srv.su(
        "postgres",
        "SELECT rolname FROM pg_roles WHERE left(rolname, 3) = 'pg_' AND rolname <> 'pg_database_owner' ORDER BY 1;",
    );
    check("the server's own pg_* roles are there", past.len() >= 12, &past, &mut fails);
    past.extend(REACHES_PAST.map(String::from));
    past.extend([format!("{}_agent", r.other_db), format!("{}_migrator", r.other_db)]);
    for role in &past {
        srv.su("postgres", &format!("GRANT \"{role}\" TO \"{agent}\";"));
    }
    srv.su("postgres", &format!("GRANT o_super TO \"{}_agent\";", r.other_db));
    let before = (granted_to(srv, &agent), recorded(db));
    let v = supervisor::doctor_with(srv);
    let mut expected: Vec<(String, String)> = past.iter().map(|role| (db.to_string(), role.clone())).collect();
    expected.push((r.other_db.clone(), "o_super".to_string()));
    expected.sort();
    check("each one is listed once, on its own database", held(&v) == expected, &v["heldBindRoles"], &mut fails);
    check("every cluster was read", v["bindRolesNotChecked"] == serde_json::json!([]), &v["bindRolesNotChecked"], &mut fails);
    let far = v["heldBindRoles"].as_array().and_then(|l| l.iter().find(|h| h["role"] == "o_far")).cloned().unwrap_or_default();
    check(
        "a role two steps away is named",
        far["problem"].as_str().is_some_and(|p| p.contains("role o_far is a member of pg_monitor")),
        &far,
        &mut fails,
    );
    let after = (granted_to(srv, &agent), recorded(db));
    check("nothing was changed", before == after, (&before, &after), &mut fails);
    let store = ops::store_put(srv, &r.secrets, pid, "items", "one", &serde_json::json!({"v": 1}));
    check("the database still works", store.is_ok(), &store, &mut fails);

    // The way out the hint names.
    let b = ops::bind_role(srv, Some(db), Some(pid), &agent);
    check("the database's own login can be bound", b.is_ok(), &b, &mut fails);
    for role in granted_to(srv, &agent) {
        srv.su("postgres", &format!("REVOKE \"{role}\" FROM \"{agent}\";"));
    }
    srv.su("postgres", &format!("REVOKE o_super FROM \"{}_agent\";", r.other_db));
    let v = supervisor::doctor_with(srv);
    check("then nothing is listed", held(&v).is_empty(), &v["heldBindRoles"], &mut fails);
    done(&r.dirs, &fails);
}
