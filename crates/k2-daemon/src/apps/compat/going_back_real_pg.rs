//! Real Postgres 16 and 17: a database goes back to the copy an upgrade
//! left (`db upgrade --rollback`), with an App of a workspace it is shared
//! with and people who are being removed from it. The machine, the daemon's
//! side of it and K2's SQL run unchanged; the root helper's part and the
//! upgrade's copy are played here with Postgres's own tools (the upgrade's
//! own steps have their drill in k2-sql).
//!
//! `#[ignore]`: REALPG_COMPAT=1, `REALPG_BIN16` and `REALPG_BIN17`.

use std::path::Path;

use k2_root_proto::pg_major::ClusterRow;

use super::removal_dump::{dumps, in_use};
use super::removal_marks::off_the_app;
use super::removal_race::{until, with_programs};
use super::*;
use crate::apps::compat::removal;
use crate::sql::pgmove::k2::K2Env;
use crate::sql::pgmove::{recover, rollback, ClusterOps, ConnMode, Major, MoveEnv, MoveProgress, MoveState, MovedInfo, RollbackOpts, SourceState, Step, ROLLBACK_WINDOW_SECS};
use crate::sql::sysops::SystemOps;
use crate::sql::{cluster, ops};
use crate::test_pg::{bin, run};

static OLD_PORT: k2_core::test_env::JobPort = k2_core::test_env::JobPort::new(5488);
static NEW_PORT: k2_core::test_env::JobPort = k2_core::test_env::JobPort::new(5489);

/// The two clusters, as the root helper and the daemon's own programs see
/// them.
struct Both {
    old: &'static Server,
    new: &'static Server,
}

impl Both {
    fn on(&self, m: Major) -> &'static Server {
        if m == 17 { self.new } else { self.old }
    }
    fn of_port(&self, port: &str) -> &'static Server {
        if port == self.new.port.to_string() { self.new } else { self.old }
    }
}

impl SystemOps for Both {
    fn write_file(&self, path: &str, contents: &[u8], mode: u32) -> Result<(), String> {
        self.old.write_file(path, contents, mode)
    }
    fn read_file(&self, path: &str) -> Result<Vec<u8>, String> {
        self.old.read_file(path)
    }
    fn create_dir_all(&self, path: &str) -> Result<(), String> {
        self.old.create_dir_all(path)
    }
    fn remove_path(&self, path: &str) -> Result<(), String> {
        self.old.remove_path(path)
    }
    fn path_exists(&self, path: &str) -> bool {
        self.old.path_exists(path)
    }
    fn systemctl(&self, args: &[&str]) -> Result<String, String> {
        self.old.systemctl(args)
    }
    fn systemctl_query(&self, args: &[&str]) -> String {
        self.old.systemctl_query(args)
    }
    fn run_helper(&self, args: &[&str], stdin: Option<&[u8]>) -> Result<String, String> {
        let new = args.windows(2).any(|w| w[0] == "--cluster" && w[1].starts_with("17"));
        self.on(if new { 17 } else { 16 }).run_helper(args, stdin)
    }
    fn run_cmd(&self, cmd: &str, args: &[&str], env: &[(&str, &str)], stdin: Option<&[u8]>) -> Result<Vec<u8>, String> {
        let port = args.windows(2).find(|w| w[0] == "-p").map_or("", |w| w[1]);
        self.of_port(port).run_cmd(cmd, args, env, stdin)
    }
    fn run_sql(&self, c: &ops::one_query::RoleSql<'_>, sql: &str) -> Result<Vec<u8>, String> {
        self.of_port(&c.port.to_string()).run_sql(c, sql)
    }
    fn sleep_ms(&self, ms: u64) {
        self.old.sleep_ms(ms)
    }
}

/// What going back asks of the clusters.
impl ClusterOps for Both {
    fn clusters(&self) -> Result<Vec<ClusterRow>, String> {
        let row = |major: u32, port: u16| ClusterRow { major, name: "main".into(), port, status: "online".into(), owner: "postgres".into(), data_dir: format!("/var/lib/postgresql/{major}/main") };
        Ok(vec![row(16, self.old.port), row(17, self.new.port)])
    }
    fn installed(&self) -> Result<Vec<Major>, String> {
        Ok(vec![16, 17])
    }
    fn band_listening(&self) -> Result<Vec<u16>, String> {
        Ok(vec![])
    }
    fn add_major(&self, _m: Major) -> Result<(), String> {
        Ok(())
    }
    fn ensure_cluster(&self, _m: Major, _port: u16) -> Result<(), String> {
        Ok(())
    }
    fn sql(&self, m: Major, db: &str, sql: &str) -> Result<String, String> {
        self.on(m).script("postgres", db, sql).map(|l| l.join("\n"))
    }
    fn allow_conn(&self, m: Major, db: &str, mode: ConnMode) -> Result<(), String> {
        let end = format!("SELECT count(pg_terminate_backend(pid)) FROM pg_stat_activity WHERE datname = '{db}' AND pid <> pg_backend_pid();");
        let sql = match mode {
            ConnMode::On => format!("ALTER DATABASE \"{db}\" ALLOW_CONNECTIONS true; ALTER DATABASE \"{db}\" CONNECTION LIMIT -1;"),
            ConnMode::Off => format!("ALTER DATABASE \"{db}\" ALLOW_CONNECTIONS false; {end}"),
            _ => format!("ALTER DATABASE \"{db}\" CONNECTION LIMIT 0; {end}"),
        };
        self.on(m).script("postgres", "postgres", &sql).map(|_| ())
    }
    fn copy_roles(&self, _from: Major, _to: Major, _roles: &[String], _dry_run: bool) -> Result<J, String> {
        Err("going back copies no role".into())
    }
    fn dump(&self, _from: Major, _to: Major, _db: &str, _tag: &str) -> Result<u64, String> {
        Err("going back makes no dump".into())
    }
    fn restore(&self, _to: Major, _db: &str, _tag: &str, _role: &str, _password: &str) -> Result<(), String> {
        Err("going back restores nothing".into())
    }
    fn drop_db(&self, _m: Major, _db: &str) -> Result<bool, String> {
        Err("going back drops nothing".into())
    }
    fn remove_dump(&self, _db: &str, _tag: &str) -> Result<(), String> {
        Ok(())
    }
    fn free_bytes(&self) -> Result<u64, String> {
        Ok(1 << 40)
    }
    fn extension_available(&self, _m: Major, _ext: &str) -> Option<bool> {
        Some(true)
    }
    fn login(&self, _m: Major, _port: u16, _db: &str, _role: &str, _password: &str) -> Result<(), String> {
        Ok(())
    }
}

/// `db` as an upgrade leaves it: every role and the whole database on 17,
/// the record there, the copy on 16 kept and closed.
fn upgrade(both: &Both, env: &K2Env, db: &str) {
    let (old, new) = (both.old, both.new);
    let roles = old.su(
        "postgres",
        "SELECT format('CREATE ROLE %I %s %s %s %s;', rolname, CASE WHEN rolcanlogin THEN 'LOGIN' ELSE 'NOLOGIN' END, CASE WHEN rolinherit THEN 'INHERIT' ELSE 'NOINHERIT' END, \
           CASE WHEN rolbypassrls THEN 'BYPASSRLS' ELSE 'NOBYPASSRLS' END, CASE WHEN rolpassword IS NULL THEN '' ELSE format('PASSWORD %L', rolpassword) END) \
           FROM pg_authid WHERE rolname NOT LIKE 'pg\\_%' AND rolname <> 'postgres' ORDER BY 1;",
    );
    let members = old.su(
        "postgres",
        "SELECT format('GRANT %I TO %I WITH INHERIT %s, SET %s, ADMIN %s;', pg_get_userbyid(roleid), pg_get_userbyid(member), inherit_option::text, set_option::text, admin_option::text) \
           FROM pg_auth_members WHERE pg_get_userbyid(roleid) NOT LIKE 'pg\\_%' ORDER BY 1;",
    );
    new.su("postgres", &format!("{}\n{}", roles.join("\n"), members.join("\n")));
    let file = new.root.join("up.dump").to_string_lossy().into_owned();
    let tool = |t: &str, s: &Server, args: &[&str]| {
        let (sock, p) = (s.sock(), s.port.to_string());
        let args = [&["-h", &sock, "-p", &p, "-U", "postgres"], args].concat();
        run(&format!("{}/{t}", bin()), &args, &[], None).unwrap_or_else(|e| panic!("{t}: {e}"))
    };
    tool("pg_dump", old, &["-Fc", "--create", "-f", &file, "-d", db]);
    tool("pg_restore", new, &["--exit-on-error", "--create", "-d", "postgres", &file]);
    both.allow_conn(16, db, ConnMode::Off).expect("the old copy closes");
    let now = env.now();
    env.set_major(db, 17).expect("the record");
    env.set_moved(db, Some(&MovedInfo { from: 16, at: now, until: now + ROLLBACK_WINDOW_SECS, tag: "20261220T101500Z".into(), source_state: SourceState::Kept })).expect("the move's record");
}

/// The workspace `a`'s database is shared with, and its App there, with
/// the rights where a server that hasn't moved them has them: on the
/// workspace's login. The App's login.
fn shared_app(a: &App, home: &Path) -> String {
    let b = uuid::Uuid::new_v4().to_string();
    let path = home.join("shared-with");
    std::fs::create_dir_all(&path).unwrap();
    k2_core::db::shared().lock().execute("INSERT INTO projects (id, name, path, handle) VALUES (?1, 'gbk-b', ?2, 'gbk-b')", [&b, &path.to_string_lossy().into_owned()]).unwrap();
    let on = |f: &dyn Fn() -> Result<(), String>| crate::sql::routes::with_test_ops(a.srv, f).expect("sharing");
    on(&|| ops::grant_access(a.srv, &FileSecretStore::default(), Some(&a.ws), &a.db, &b, "write", false, &[]).map(|_| ()).map_err(|e| e.hint().to_string()));
    let target = ops::app_db_target(&b, &a.db).map_err(|e| e.hint().to_string()).expect("the target");
    let (group, login) = ("gbk_app_b".to_string(), "gbk_app_b__g1".to_string());
    on(&|| crate::sql::routes::provision_app_roles(&target, &group, &login, "app-pass").map_err(|e| e.hint().to_string()));
    let (own, ws_login) = (target.inherit_from.clone(), ops::default_agent_role(&b));
    let rights = a.srv.su(&a.db, &format!(
        "SELECT DISTINCT a.privilege_type || CASE c.relkind WHEN 'S' THEN ' ON SEQUENCE ' ELSE ' ON TABLE ' END || c.oid::regclass FROM pg_class c, aclexplode(c.relacl) a WHERE pg_get_userbyid(a.grantee) = '{own}';"
    ));
    let mut sql: String = rights.iter().map(|r| format!("GRANT {r} TO \"{ws_login}\"; REVOKE {r} FROM \"{own}\";\n")).collect();
    sql.push_str(&format!("GRANT \"{ws_login}\" TO \"{0}_migrator\", \"{group}\"; REVOKE \"{own}\" FROM \"{group}\", \"{ws_login}\", \"{0}_migrator\";", a.db));
    a.srv.su(&a.db, &sql);
    let h = k2_core::db::shared();
    let c = h.lock();
    c.execute("DELETE FROM app_settings WHERE key = 'db_grants_moved_v1'", []).unwrap();
    c.execute(
        "INSERT INTO app_db_connections (app_id, database_name, database_project, group_role, login_role, inherit_from, created_by, created_at) VALUES ('gbk-b-app', ?1, ?2, ?3, ?4, ?5, 'owner', 1)",
        [&a.db, &a.ws, &group, &login, &ws_login],
    )
    .unwrap();
    login
}

#[test]
#[ignore = "runs only with REALPG_COMPAT=1 and Postgres 16 and 17 binaries (a Linux compute job)"]
fn real_pg_going_back_after_an_upgrade() {
    assert_eq!(std::env::var("REALPG_COMPAT").as_deref(), Ok("1"), "REALPG_COMPAT=1 marks the throwaway job");
    let bins = |m: u32| std::env::var(format!("REALPG_BIN{m}")).unwrap_or_else(|_| format!("/usr/lib/postgresql/{m}/bin"));
    let _old_bin = k2_core::test_env::EnvVar::set("REALPG_BIN", bins(16));
    let (old, _stop_old) = Server::start(*OLD_PORT, "gbo");
    let home = crate::test_support::TempHome::new();
    let _g = crate::sql::sql_server_test_lock();
    k2_core::db::init_for_tests();
    crate::vault::ensure_test_vault();
    let mut fails = Vec::new();
    let a = in_use(old, home.path(), "gbk-a");
    a.mig("CREATE TABLE public.shared_notes (id serial PRIMARY KEY, v text);");
    let app = shared_app(&a, home.path());
    dumps(&a, home.path());

    let _new_bin = k2_core::test_env::EnvVar::set("REALPG_BIN", bins(17));
    let (new, _stop_new) = Server::start(*NEW_PORT, "gbn");
    let both: &'static Both = Box::leak(Box::new(Both { old, new }));
    {
        let h = k2_core::db::shared();
        let c = h.lock();
        for (m, port) in [(16, *OLD_PORT), (17, *NEW_PORT)] {
            let mut cl = cluster::Cluster::layout(m, port, "created");
            cl.state = "online".into();
            cluster::record_in(&c, &cl, true).unwrap();
        }
    }
    let env = K2Env { actor: "owner".into() };
    env.set_major(&a.db, 16).expect("the record");
    upgrade(both, &env, &a.db);
    // The same App, on the copy it is on now.
    let on17 = App { srv: new, id: a.id, ws: a.ws.clone(), svc: a.svc.clone(), db: a.db.clone() };

    let start = || crate::sql::routes::with_test_ops(both, || ops::groups::boot(both, &FileSecretStore::default()));
    let uses = |s: &Server| {
        let p = s.port.to_string();
        run(&format!("{}/psql", bin()), &["-X", "-q", "-w", "-h", "127.0.0.1", "-p", &p, "-U", &app, "-d", &a.db, "-v", "ON_ERROR_STOP=1", "-tA"], &[("PGPASSWORD", "app-pass")], Some(b"INSERT INTO shared_notes (v) VALUES ('x'); SELECT count(*) > 0 FROM shared_notes;"))
    };
    let go_back = || -> Result<MoveProgress, String> {
        crate::sql::routes::with_test_ops(both, || rollback(both, &env, &a.db, &RollbackOpts { actor: "owner".into(), yes: true, now: true, owner: true }))
    };
    let major = || env.record(&a.db).map(|r| r.major);
    let marks = || skin::compat::removals(std::slice::from_ref(&a.svc)).unwrap().len();
    let call = |path: &str, mut body: J| {
        body["app"] = json!(a.id);
        let q = HashMap::from([("app".to_string(), a.id.to_string())]);
        crate::sql::routes::with_test_ops(both, || super::super::routes::handle(path, &Who::Owner, body.to_string().as_bytes(), &q)).map_err(|r| format!("{} {}: {}", r.status, r.code, r.hint))
    };

    let said = start();
    let recorded: String = k2_core::db::shared().lock().query_row("SELECT value FROM app_settings WHERE key = 'db_grants_moved_v1'", [], |r| r.get(0)).unwrap_or_default();
    check("on 17 a start moves the grant, and records it", !recorded.is_empty() && uses(new).as_deref() == Ok("t"), (&recorded, uses(new), &said), &mut fails);

    // ── a removal between its dump and its delete ──
    // Rows only the old copy has: not in a dump of the new one.
    on17.mig(&format!("DELETE FROM public.memberships WHERE user_id = '{STRANGER}';"));
    let (reading, go) = (home.path().join("reading"), home.path().join("go"));
    let wait = format!(
        "case \" $* \" in *' /dev/null '*) touch {}; for i in $(seq 600); do [ -e {} ] && break; sleep 0.1; done;; esac\nexec \"$REAL/pg_restore\" \"$@\"",
        reading.display(),
        go.display()
    );
    let (back, removed) = with_programs(home.path(), &[("pg_restore", wait)], || {
        std::thread::scope(|s| {
            let removing = s.spawn(|| call(SYNC_USERS, json!({ "removeUnknown": "1" })));
            until("the dump is read back", || reading.exists() || removing.is_finished());
            let back = go_back();
            std::fs::write(&go, "").unwrap();
            (back, removing.join().unwrap())
        })
    });
    let why = back.as_ref().err().cloned().unwrap_or_default();
    check("between its dump and its delete: not back, and it says to try again", why.starts_with("removal_running:") && why.contains("try again"), back.as_ref().map(|p| (p.state, p.last_error.clone())), &mut fails);
    check("still on 17, and the removal goes on there", major() == Ok(17) && removed.as_ref().is_ok_and(|v| v["users"]["deleted"] == 1) && !on17.has(STRANGER), (major(), &removed), &mut fails);
    check("nothing is held after it", removal::held(&a.db).is_none() && k2_sql::switch::hold_database(&a.db).is_ok(), "", &mut fails);
    // The old copy, closed, as the superuser sees it once it is open.
    let kept = |s: &'static Server| s.su(&a.db, &format!("SELECT count(*) FROM public.memberships WHERE user_id = '{STRANGER}';"));

    // ── who may use the old copy can't be set there ──
    let bob = PEOPLE[1];
    off_the_app(&a, bob);
    check("a removal waits", marks() == 1, marks(), &mut fails);
    let own = ops::app_db_target(&k2_core::db::shared().lock().query_row("SELECT project_id FROM sql_grants LIMIT 1", [], |r| r.get::<_, String>(0)).unwrap(), &a.db).map(|t| t.inherit_from).unwrap_or_default();
    old.su("postgres", &format!("DO $$ BEGIN IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = '{own}') THEN CREATE ROLE \"{own}\"; END IF; END $$; ALTER ROLE \"{own}\" LOGIN;"));
    let p = go_back();
    check("it can't be set there: not back, and it says why", p.as_ref().is_ok_and(|p| p.state == MoveState::Aborted && p.last_error.as_deref().is_some_and(|e| e.contains("who may use it on 16"))), p.as_ref().map(|p| (p.state, p.last_error.clone())), &mut fails);
    check("17 is open and the App works there", major() == Ok(17) && uses(new).as_deref() == Ok("t"), (major(), uses(new)), &mut fails);
    check("the old copy is closed, and the removal still waits", old.su("postgres", &format!("SELECT datallowconn FROM pg_database WHERE datname = '{}';", a.db)) == ["f"] && marks() == 1, marks(), &mut fails);
    old.su("postgres", &format!("ALTER ROLE \"{own}\" NOLOGIN;"));

    // ── the server is killed on the way back, before the record moves ──
    let mut half = p.expect("the way back above, with its row");
    (half.state, half.step, half.quiesced, half.finished_at, half.last_error) = (MoveState::Copying, Step::Quiesce, true, None, None);
    env.progress(&half).expect("its row");
    both.allow_conn(17, &a.db, ConnMode::Quiesce).expect("17 is quiet");
    let set = crate::sql::routes::with_test_ops(both, || env.settle_on(16, &a.db));
    check("it came as far as who may use the old copy, and nobody is on 17", set.is_ok() && uses(new).is_err(), (&set, uses(new)), &mut fails);
    let p = crate::sql::routes::with_test_ops(both, || recover(both, &env, half));
    check("the next start ends it: not back, 17 is open and the App works there", p.state == MoveState::Aborted && major() == Ok(17) && uses(new).as_deref() == Ok("t"), (p.state, p.last_error.clone(), major(), uses(new)), &mut fails);
    check("the old copy is closed, and the removal still waits", old.su("postgres", &format!("SELECT datallowconn FROM pg_database WHERE datname = '{}';", a.db)) == ["f"] && marks() == 1, marks(), &mut fails);

    // ── back, after one that failed and one that was cut off ──
    let p = go_back();
    check("back on 16", p.as_ref().is_ok_and(|p| p.state == MoveState::Succeeded) && major() == Ok(16), p.as_ref().map(|p| (p.state, p.last_error.clone(), p.warnings.clone())), &mut fails);
    check("the App of the workspace it is shared with reads and writes at once", uses(old).as_deref() == Ok("t"), uses(old), &mut fails);
    check("no removal from before waits", marks() == 0, marks(), &mut fails);
    for _ in 0..2 {
        crate::sql::routes::with_test_ops(both, || users_sync::sync_database(&a.db)).expect("a sync");
    }
    check("who was to be removed is back with the old copy, and stays", a.has(bob), a.rows(), &mut fails);
    check("nobody was deleted from the old copy: the stranger's rows are there", a.has(STRANGER) && kept(old) == ["2"], kept(old), &mut fails);
    let said = start();
    check("after the server's next start the App still works", uses(old).as_deref() == Ok("t"), (uses(old), &said), &mut fails);
    let opts = format!("-p {} -k {} -c listen_addresses=127.0.0.1 -c password_encryption=scram-sha-256", old.port, old.sock());
    run(&format!("{}/pg_ctl", bins(16)), &["-D", &old.data(), "-o", &opts, "-l", &format!("{}.log", old.data()), "-m", "fast", "-w", "restart"], &[], None).expect("Postgres again");
    check("and after Postgres's", uses(old).as_deref() == Ok("t"), uses(old), &mut fails);
    assert!(fails.is_empty(), "{} check(s) failed:\n{}", fails.len(), fails.join("\n"));
}

/// Who may use the older copy is what the records say now, not what it was
/// when the database left it: a workspace revoked since stays out, one it
/// was shared with since gets in, a password changed since is the one that
/// works, and the next change leaves the others their rights.
#[test]
#[ignore = "runs only with REALPG_COMPAT=1 and Postgres 16 and 17 binaries (a Linux compute job)"]
fn real_pg_the_older_copy_follows_what_changed_since() {
    assert_eq!(std::env::var("REALPG_COMPAT").as_deref(), Ok("1"), "REALPG_COMPAT=1 marks the throwaway job");
    let bins = |m: u32| std::env::var(format!("REALPG_BIN{m}")).unwrap_or_else(|_| format!("/usr/lib/postgresql/{m}/bin"));
    let _old_bin = k2_core::test_env::EnvVar::set("REALPG_BIN", bins(16));
    let (old, _stop_old) = Server::start(*OLD_PORT, "gco");
    let home = crate::test_support::TempHome::new();
    let _g = crate::sql::sql_server_test_lock();
    k2_core::db::init_for_tests();
    crate::vault::ensure_test_vault();
    k2_core::db::shared().lock().execute_batch("DELETE FROM app_db_connections; DELETE FROM projects WHERE handle LIKE 'gbk-%';").unwrap();
    let mut fails = Vec::new();
    let a = in_use(old, home.path(), "gbk-c");
    let online = |m: u32, port: u16| {
        let mut cl = cluster::Cluster::layout(m, port, "created");
        cl.state = "online".into();
        cluster::record_in(&k2_core::db::shared().lock(), &cl, true).unwrap();
    };
    online(16, *OLD_PORT);
    let env = K2Env { actor: "owner".into() };
    env.set_major(&a.db, 16).expect("the record");
    a.mig("CREATE TABLE public.shared_notes (id serial PRIMARY KEY, v text);");
    let app = shared_app(&a, home.path());

    let workspace = |name: &str| {
        let (id, path) = (uuid::Uuid::new_v4().to_string(), home.path().join(name));
        std::fs::create_dir_all(&path).unwrap();
        k2_core::db::shared().lock().execute("INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)", [&id, name, &path.to_string_lossy()]).unwrap();
        id
    };
    let share = |ops: &'static dyn SystemOps, w: &str| {
        crate::sql::routes::with_test_ops(ops, || ops::grant_access(ops, &FileSecretStore::default(), Some(&a.ws), &a.db, w, "read", false, &[]).map(|_| ()).map_err(|e| e.hint().to_string())).expect("sharing")
    };
    // A workspace's own address of the database, where it is on record now.
    let address = |ops: &'static dyn SystemOps, w: &str| -> String {
        let v = crate::sql::routes::with_test_ops(ops, || ops::dsn_for_project_opts(ops, &FileSecretStore::default(), w, 1, false, false).map_err(|e| e.hint().to_string())).expect("its address");
        v["dsn"].as_str().expect("a dsn").to_string()
    };
    let reads = |dsn: &str| run(&format!("{}/psql", bin()), &["-X", "-q", "-w", "-d", dsn, "-v", "ON_ERROR_STOP=1", "-tA"], &[], Some(b"SELECT count(*) >= 0 FROM public.shared_notes;"));
    let yes = |r: &Result<String, String>| r.as_deref() == Ok("t");

    let gone = workspace("gbk-gone");
    share(old, &gone);
    let gone_at = address(old, &gone);
    check("before the upgrade the workspace reads", yes(&reads(&gone_at)), reads(&gone_at), &mut fails);

    let _new_bin = k2_core::test_env::EnvVar::set("REALPG_BIN", bins(17));
    let (new, _stop_new) = Server::start(*NEW_PORT, "gcn");
    let both: &'static Both = Box::leak(Box::new(Both { old, new }));
    online(17, *NEW_PORT);
    upgrade(both, &env, &a.db);
    crate::sql::routes::with_test_ops(both, || ops::groups::boot(both, &FileSecretStore::default()));

    // ── what changes on 17 ──
    crate::sql::routes::with_test_ops(both, || ops::revoke_access(both, Some(&a.ws), &a.db, &gone).map_err(|e| e.hint().to_string())).expect("the revoke");
    let since = workspace("gbk-since");
    share(both, &since);
    check("on 17: shared since, it reads", yes(&reads(&address(both, &since))), reads(&address(both, &since)), &mut fails);
    let id = ops::move_roles(&a.db).map_err(|e| e.hint().to_string()).expect("its record").0;
    let changed = crate::sql::routes::with_test_ops(both, || ops::rotate_database_for_handover(both, &id));
    check("the database's own logins have new passwords", changed.is_ok(), changed.as_ref().map(|c| &c.0), &mut fails);

    let p = crate::sql::routes::with_test_ops(both, || rollback(both, &env, &a.db, &RollbackOpts { actor: "owner".into(), yes: true, now: true, owner: true }));
    check("back on 16", p.as_ref().is_ok_and(|p| p.state == MoveState::Succeeded), p.as_ref().map(|p| (p.state, p.last_error.clone())), &mut fails);
    let r = reads(&gone_at);
    check("1: the workspace revoked since the upgrade doesn't get in", r.as_ref().is_err_and(|e| e.contains("permission denied") || e.contains("not permitted")), &r, &mut fails);
    let r = reads(&address(both, &since));
    check("2: the one it was shared with since the upgrade reads", yes(&r), &r, &mut fails);
    let own = crate::sql::routes::with_test_ops(both, || ops::move_logins(&a.db)).map_err(|e| e.hint().to_string()).expect("the logins");
    for (role, pw) in &own {
        let p = old.port.to_string();
        let r = run(&format!("{}/psql", bin()), &["-X", "-q", "-w", "-h", "127.0.0.1", "-p", &p, "-U", role, "-d", &a.db, "-tA"], &[("PGPASSWORD", pw)], Some(b"SELECT 't';"));
        check(&format!("3: the password changed since the upgrade works for {}", role.trim_start_matches(a.db.as_str())), yes(&r), &r, &mut fails);
    }
    let writes = || {
        let p = old.port.to_string();
        run(&format!("{}/psql", bin()), &["-X", "-q", "-w", "-h", "127.0.0.1", "-p", &p, "-U", &app, "-d", &a.db, "-v", "ON_ERROR_STOP=1", "-tA"], &[("PGPASSWORD", "app-pass")], Some(b"INSERT INTO shared_notes (v) VALUES ('x'); SELECT count(*) > 0 FROM shared_notes;"))
    };
    check("the App reads and writes", yes(&writes()), writes(), &mut fails);
    share(both, &workspace("gbk-next"));
    check("4: and still does after the database is shared once more", yes(&writes()), writes(), &mut fails);
    assert!(fails.is_empty(), "{} check(s) failed:\n{}", fails.len(), fails.join("\n"));
}
