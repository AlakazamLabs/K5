//! A database whose agent made roles moves from Postgres 16 to 17 and back:
//! the move engine with the daemon's own [`K2Env`], over two real servers.
//! Only the box is a stand-in (starting a cluster, the dump's place); the
//! restore follows the root helper's rules (`pg_major.rs`): K2's own
//! functions canned, everything else as the database's owner, stopping at
//! the first error.
//!
//! `#[ignore]`: it runs only where REALPG_ROLEMOVE=1 is set, with both
//! majors' binaries (`REALPG_BIN16`, `REALPG_BIN17`):
//! `bash scripts/test/db-restore-drills.sh rolemove`.

use std::path::PathBuf;
use std::time::Duration;

use serde_json::{json, Value};

use super::k2::K2Env;
use super::*;
use crate::sql::cluster::{self, Cluster};
use crate::sql::sysops::{RealSystemOps, SystemOps};
use k2_root_proto::k2_db;
use k2_root_proto::pg_major::{authid_select_sql, AuthRow, ClusterRow};
use k2_sql::db_roles::steps::{self, Add, Ask, Set};
use k2_vault::{Scope, SecretStore as _, Selector};

const P16: u16 = 5443;
const P17: u16 = 5444;

fn bin(m: Major, tool: &str) -> String {
    let dir = std::env::var(format!("REALPG_BIN{m}")).unwrap_or_else(|_| format!("/usr/lib/postgresql/{m}/bin"));
    format!("{dir}/{tool}")
}

fn run(prog: &str, args: &[&str], env: &[(&str, &str)], stdin: Option<&[u8]>) -> Result<String, String> {
    let mut e: Vec<(&str, &str)> = vec![("PSQLRC", "/dev/null"), ("LC_ALL", "C")];
    e.extend_from_slice(env);
    RealSystemOps.run_cmd(prog, args, &e, stdin).map(|o| String::from_utf8_lossy(&o).trim().to_string())
}

/// The two servers: the box as the daemon and the move see it.
struct Two {
    root: PathBuf,
}

impl Two {
    fn path(&self, n: &str) -> String {
        self.root.join(n).to_string_lossy().into_owned()
    }
    fn port(m: Major) -> u16 {
        if m == 16 { P16 } else { P17 }
    }
    fn up(&self, m: Major) -> bool {
        self.root.join(format!("{m}/postmaster.pid")).exists()
    }
    fn start(&self, m: Major) {
        let data = self.path(&m.to_string());
        run(&bin(m, "initdb"), &["-D", &data, "-U", "postgres", "--auth-local=trust", "--auth-host=scram-sha-256", "-E", "UTF8"], &[], None).expect("initdb");
        let opts = format!("-p {} -k {} -c listen_addresses=127.0.0.1 -c password_encryption=scram-sha-256", Self::port(m), self.path("sock"));
        run(&bin(m, "pg_ctl"), &["-D", &data, "-o", &opts, "-l", &format!("{data}.log"), "-w", "start"], &[], None).unwrap_or_else(|e| panic!("start {m}: {e}"));
    }
    fn su(&self, m: Major, db: &str, sql: &str) -> Result<String, String> {
        let (p, sock) = (Self::port(m).to_string(), self.path("sock"));
        run(&bin(m, "psql"), &["-X", "-q", "-tA", "-h", &sock, "-p", &p, "-U", "postgres", "-d", db, "-v", "ON_ERROR_STOP=1"], &[], Some(sql.as_bytes()))
    }
}

struct Stop(&'static Two);
impl Drop for Stop {
    fn drop(&mut self) {
        for m in [16, 17] {
            let _ = run(&bin(m, "pg_ctl"), &["-D", &self.0.path(&m.to_string()), "-m", "immediate", "-w", "stop"], &[], None);
        }
        let _ = std::fs::remove_dir_all(&self.0.root);
    }
}

impl SystemOps for Two {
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
    /// The root helper's `psql [--cluster M] -d <db> …`.
    fn run_helper(&self, args: &[&str], stdin: Option<&[u8]>) -> Result<String, String> {
        if args.first().copied() != Some("psql") {
            return Err(format!("helper {} is not part of the test", args.join(" ")));
        }
        let (mut m, mut rest, mut it) = (16, Vec::new(), args[1..].iter());
        while let Some(a) = it.next() {
            if *a == "--cluster" {
                m = it.next().and_then(|t| t.split('-').next()).and_then(|t| t.parse().ok()).ok_or("--cluster without a major")?;
            } else {
                rest.push(*a);
            }
        }
        let (p, sock) = (Self::port(m).to_string(), self.path("sock"));
        let mut full: Vec<&str> = vec!["-X", "-h", &sock, "-p", &p, "-U", "postgres"];
        full.extend(rest);
        run(&bin(m, "psql"), &full, &[], stdin)
    }
    fn run_cmd(&self, cmd: &str, args: &[&str], env: &[(&str, &str)], stdin: Option<&[u8]>) -> Result<Vec<u8>, String> {
        let tool = std::path::Path::new(cmd).file_name().and_then(|n| n.to_str()).unwrap_or(cmd);
        let mut env: Vec<(&str, &str)> = env.to_vec();
        env.push(("PSQLRC", "/dev/null"));
        RealSystemOps.run_cmd(&bin(17, tool), args, &env, stdin)
    }
    fn sleep_ms(&self, ms: u64) {
        std::thread::sleep(Duration::from_millis(ms));
    }
}

impl ClusterOps for Two {
    fn clusters(&self) -> Result<Vec<ClusterRow>, String> {
        // As the helper reports K2's own clusters; the files are under the
        // test's folder, which nothing in a move reads from this row.
        let row = |m: Major| ClusterRow { major: m, name: "main".into(), port: Self::port(m), status: "online".into(), owner: "postgres".into(), data_dir: format!("/var/lib/postgresql/{m}/main") };
        Ok([16, 17].into_iter().filter(|m| self.up(*m)).map(row).collect())
    }
    fn installed(&self) -> Result<Vec<Major>, String> {
        Ok(vec![16, 17])
    }
    fn band_listening(&self) -> Result<Vec<u16>, String> {
        Ok((5432..=5449).filter(|p| *p != P17).collect())
    }
    fn add_major(&self, _m: Major) -> Result<(), String> {
        Ok(())
    }
    fn ensure_cluster(&self, m: Major, port: u16) -> Result<(), String> {
        assert_eq!(port, Self::port(m), "the port the move chose");
        if !self.up(m) {
            self.start(m);
        }
        Ok(())
    }
    fn sql(&self, m: Major, db: &str, sql: &str) -> Result<String, String> {
        self.su(m, db, sql)
    }
    fn copy_roles(&self, from: Major, to: Major, roles: &[String], dry_run: bool) -> Result<Value, String> {
        let read = |m| -> Result<Vec<AuthRow>, String> { serde_json::from_str(&self.su(m, "postgres", &authid_select_sql(roles))?).map_err(|e| e.to_string()) };
        let (have, there) = (read(from)?, read(to)?);
        let (mut created, mut same, mut mismatch, mut sql) = (Vec::new(), Vec::new(), Vec::new(), String::new());
        for r in &have {
            match there.iter().find(|t| t.rolname == r.rolname) {
                Some(t) if t.same_as(r) => same.push(r.rolname.clone()),
                // As the helper: listed by a dry run, refused by a real one.
                Some(_) if dry_run => mismatch.push(r.rolname.clone()),
                Some(_) => return Err(format!("verifier_mismatch: {}", r.rolname)),
                None => {
                    sql.push_str(&r.create_sql().ok_or_else(|| format!("refused: {}", r.rolname))?);
                    created.push(r.rolname.clone());
                }
            }
        }
        if dry_run {
            return Ok(json!({"wouldCreate": created, "same": same, "missing": [], "refused": [], "mismatch": mismatch}));
        }
        self.su(to, "postgres", &sql)?;
        Ok(json!({"created": created, "same": same}))
    }
    fn allow_conn(&self, m: Major, db: &str, mode: ConnMode) -> Result<(), String> {
        let end = format!("SELECT count(pg_terminate_backend(pid)) FROM pg_stat_activity WHERE datname = '{db}' AND pid <> pg_backend_pid();");
        let sql = match mode {
            ConnMode::On => format!("ALTER DATABASE \"{db}\" ALLOW_CONNECTIONS true; ALTER DATABASE \"{db}\" CONNECTION LIMIT -1;"),
            ConnMode::Off => format!("ALTER DATABASE \"{db}\" ALLOW_CONNECTIONS false; {end}"),
            _ => format!("ALTER DATABASE \"{db}\" CONNECTION LIMIT 0; {end}"),
        };
        self.su(m, "postgres", &sql).map(|_| ())
    }
    fn dump(&self, from: Major, to: Major, db: &str, tag: &str) -> Result<u64, String> {
        let (p, sock, f) = (Self::port(from).to_string(), self.path("sock"), self.path(tag));
        run(&bin(to, "pg_dump"), &["-Fc", "-h", &sock, "-p", &p, "-U", "postgres", "-d", db, "-f", &f], &[], None)?;
        std::fs::metadata(&f).map(|m| m.len()).map_err(|e| e.to_string())
    }
    fn restore(&self, to: Major, db: &str, tag: &str, role: &str, password: &str) -> Result<(), String> {
        let (p, f, tool) = (Self::port(to).to_string(), self.path(tag), bin(to, "pg_restore"));
        let toc = run(&tool, &["-l", &f], &[], None)?;
        let (mut schema, mut functions, mut own) = (false, Vec::new(), String::new());
        for l in toc.lines().filter(|l| !l.trim_start().starts_with(';') && !l.trim().is_empty()) {
            match k2_db::is_k2_entry(l, role).as_deref() {
                Some("schema") => schema = true,
                Some(w) if !w.contains(' ') => functions.push(w.to_string()),
                Some(_) => {}
                None if k2_db::is_runner_acl(l) => {}
                None => own.push_str(&format!("{l}\n")),
            }
        }
        let list = self.path("own.list");
        std::fs::write(&list, own).map_err(|e| e.to_string())?;
        self.su(to, db, &k2_db::install_sql(schema, &functions, role).ok_or("install")?)?;
        let part = |section: &str, with_list: bool| {
            let section = format!("--section={section}");
            let mut a: Vec<&str> = vec![&section, "--exit-on-error"];
            if with_list {
                a.extend(["-L", &list]);
            }
            a.extend(["-h", "127.0.0.1", "-p", &p, "-U", role, "-d", db, &f]);
            run(&tool, &a, &[("PGPASSWORD", password)], None).map(|_| ())
        };
        part("pre-data", true)?;
        part("data", false)?;
        part("post-data", false)?;
        self.su(to, db, &k2_db::revoke_string_runners_sql()).map(|_| ())
    }
    fn drop_db(&self, m: Major, db: &str) -> Result<bool, String> {
        self.su(m, "postgres", &format!("DROP DATABASE IF EXISTS \"{db}\";")).map(|_| true)
    }
    fn remove_dump(&self, _db: &str, tag: &str) -> Result<(), String> {
        let _ = std::fs::remove_file(self.path(tag));
        Ok(())
    }
    fn free_bytes(&self) -> Result<u64, String> {
        Ok(1 << 40)
    }
    fn extension_available(&self, _m: Major, _ext: &str) -> Option<bool> {
        Some(true)
    }
    fn login(&self, _m: Major, port: u16, db: &str, role: &str, password: &str) -> Result<(), String> {
        tcp(port, db, role, password, "SELECT 1;").map(|_| ())
    }
}

fn tcp(port: u16, db: &str, role: &str, password: &str, sql: &str) -> Result<String, String> {
    run(
        &bin(17, "psql"),
        &["-X", "-q", "-tA", "-h", "127.0.0.1", "-p", &port.to_string(), "-U", role, "-d", db, "-v", "ON_ERROR_STOP=1", "-c", sql],
        &[("PGPASSWORD", password), ("PGCONNECT_TIMEOUT", "5")],
        None,
    )
}

/// SQL as the login whose URL it is.
fn with_url(url: &str, sql: &str) -> Result<String, String> {
    let rest = url.split_once("://").ok_or("no URL")?.1;
    let (login, place) = rest.split_once('@').ok_or("no login")?;
    let (role, pw) = login.split_once(':').ok_or("no password")?;
    let (addr, db) = place.split_once('/').ok_or("no database")?;
    let port = addr.rsplit(':').next().and_then(|p| p.parse().ok()).ok_or("no port")?;
    tcp(port, db, role, pw, sql)
}

#[test]
#[ignore = "runs only with REALPG_ROLEMOVE=1 and both majors' Postgres binaries (a Linux compute job)"]
fn real_pg_a_database_with_roles_moves_there_and_back() {
    assert_eq!(std::env::var("REALPG_ROLEMOVE").as_deref(), Ok("1"), "REALPG_ROLEMOVE=1 marks the throwaway job");
    let root = PathBuf::from(format!("/tmp/k2rm-{}", &uuid::Uuid::new_v4().to_string()[..8]));
    std::fs::create_dir_all(root.join("sock")).unwrap();
    let two: &'static Two = Box::leak(Box::new(Two { root }));
    let _stop = Stop(two);
    two.start(16);
    let _home = crate::test_support::TempHome::new();
    let _g = crate::sql::sql_server_test_lock();
    let _db = k2_core::db::scoped_for_test();
    crate::vault::ensure_test_vault();
    let ws = uuid::Uuid::new_v4().to_string();
    let dir = std::env::temp_dir().join(format!("k2-rolemove-{}", &ws[..8]));
    std::fs::create_dir_all(k2_core::workspace_dot_dir(&dir).join("db/migrations")).unwrap();
    let path = dir.to_string_lossy().into_owned();
    {
        let h = k2_core::db::shared();
        let c = h.lock();
        c.execute("INSERT INTO projects (id, name, path, handle, db_agent_access) VALUES (?1, 'mover', ?2, 'mover', 'write')", rusqlite::params![ws, path]).unwrap();
        c.execute("INSERT INTO sql_server (id, status, installed_major, listen, updated_at) VALUES (1, 'running', 16, 'localhost', 1)", []).unwrap();
        cluster::record_in(&c, &Cluster::layout(16, P16, "created"), true).unwrap();
    }
    let secrets = crate::sql::secrets::FileSecretStore::default();
    // An Owner runs the steps, as from a terminal.
    crate::caller_workspace::with_request_person(true, || crate::sql::routes::with_test_ops(two, || {
        crate::sql::ops::create_database(two, &secrets, &ws, 5, None, Some("jobs")).unwrap_or_else(|e| panic!("create: {e:?}"));
        let ask = || Ask { ops: two, secrets: &secrets, project_id: &ws, path: &path, db: Some("jobs"), test: false, dry_run: false };
        let step = |r: Result<Value, k2_sql::db_roles::StepError>| r.unwrap_or_else(|e| panic!("{e:?}"));
        two.su(16, "jobs", "SET ROLE jobs_migrator; CREATE TABLE public.notes (id int PRIMARY KEY, body text); INSERT INTO public.notes VALUES (1, 'one'), (2, 'two');").unwrap();
        step(steps::add(ask(), &Add { name: "server".into(), login: true, tables: k2_sql::db_roles::rights::Want::of("", "all", "").unwrap(), ..Add::default() }));
        step(steps::set(ask(), &Set { name: "server".into(), set_principal: Some(true), ..Set::default() }));
        step(steps::add(ask(), &Add { name: "marker".into(), ..Add::default() }));
        step(steps::join(ask(), &steps::Join { role: "marker".into(), member: "server".into(), inherit: true, can_set: true }));
        // An App of the workspace's, joined to the group (it isn't running).
        let target = crate::sql::ops::app_db_target(&ws, "jobs").unwrap_or_else(|e| panic!("target: {e:?}"));
        crate::sql::ops::provision_app_roles(two, &target, "jobs_app_shop", "jobs_app_shop__g1", "app-pass-0001").unwrap_or_else(|e| panic!("provision: {e:?}"));
        {
            let h = k2_core::db::shared();
            let c = h.lock();
            c.execute("INSERT INTO apps (app_id, service_id, owner_workspace, state, created_by, created_at, updated_at) VALUES ('shop', 'svc-shop', ?1, 'stopped', 'x', 1, 1)", [&ws]).unwrap();
            c.execute(
                "INSERT INTO app_db_connections (app_id, as_name, database_id, database_name, database_project, group_role, login_role, generation, inherit_from, created_by, created_at) \
                 VALUES ('shop', 'DATABASE_URL', ?1, 'jobs', ?2, 'jobs_app_shop', 'jobs_app_shop__g1', 1, ?3, 'x', 1)",
                rusqlite::params![target.id, target.project_id, target.inherit_from],
            )
            .unwrap();
        }
        step(steps::join(ask(), &steps::Join { role: "marker".into(), member: "app:shop".into(), inherit: true, can_set: true }));
        // Logins that are changed on the newer version below.
        for name in ["old", "quiet", "stuck", "hand"] {
            step(steps::add(ask(), &Add { name: name.into(), login: true, tables: k2_sql::db_roles::rights::Want::of("", "all", "").unwrap(), ..Add::default() }));
        }
        // The group is in Postgres, and K5's record of it says "making": a
        // daemon stopped before it wrote that the step ended.
        k2_core::db::shared().lock().execute("UPDATE db_roles SET state = 'making' WHERE name = 'marker'", []).unwrap();
        // The login that reads everything, as it is between two runs.
        two.su(
            16,
            "jobs",
            "CREATE ROLE jobs__inspect NOLOGIN; COMMENT ON ROLE jobs__inspect IS 'k2:platform:inspect:jobs'; GRANT USAGE ON SCHEMA public, k2 TO jobs__inspect; \
             GRANT SELECT ON public.notes TO jobs__inspect; GRANT EXECUTE ON FUNCTION k2.platform_roles() TO jobs__inspect;",
        )
        .unwrap();
        let url_of = |role: &str| {
            let v = crate::vault::get().expect("vault");
            v.resolve(&Selector::user(Scope::workspace(&ws), format!("{}_DATABASE_URL", role.to_uppercase())), k2_vault::Use::System, &k2_vault::Requester::System("db".into()))
                .map(|r| String::from_utf8_lossy(r.value.expose()).into_owned())
                .unwrap_or_else(|e| panic!("the URL: {}", e.hint))
        };
        let url = || url_of("server");
        let person = "00000000-0000-4000-8000-000000000001";
        // Its rows, what it may say, who it is: all of it through its URL.
        let all_there = |m: Major, port: u16, when: &str| {
            let u = url();
            assert!(u.contains(&format!(":{port}/")), "{when}: its address is on {port}");
            assert_eq!(with_url(&u, "SELECT count(*) FROM public.notes;").as_deref(), Ok("2"), "{when}: its rows");
            let says = with_url(&u, &format!("BEGIN; SELECT count(k2.set_principal('{person}')); SELECT coalesce(k2.skin_uid()::text, 'none'); COMMIT;"));
            assert!(says.as_deref().is_ok_and(|s| s.ends_with(person)), "{when}: it says who it acts for: {says:?}");
            let marks = two.su(m, "postgres", "SELECT count(*) FROM pg_roles WHERE shobj_description(oid, 'pg_authid') LIKE 'k2:dbrole:%' AND rolname IN ('jobs__server', 'jobs__marker');").unwrap();
            assert_eq!(marks, "2", "{when}: both roles carry their marks");
            let member = two.su(m, "jobs", "SELECT pg_has_role('jobs__server', 'jobs__marker', 'MEMBER');").unwrap();
            assert_eq!(member, "t", "{when}: the login is still in the group");
            let app = two.su(m, "jobs", "SELECT count(*) FROM pg_auth_members WHERE roleid = 'jobs__marker'::regrole AND member = 'jobs_app_shop'::regrole;").unwrap();
            assert_eq!(app, "1", "{when}: the App is still joined to the group");
            let as_group = with_url(&u, "BEGIN; SET ROLE jobs__marker; SELECT current_user; ROLLBACK;");
            assert!(as_group.as_deref().is_ok_and(|s| s.contains("jobs__marker")), "{when}: it acts as the group: {as_group:?}");
            let readers = two.su(m, "jobs", "SELECT string_agg(a.grantee::regrole::text, ',' ORDER BY 1) FROM pg_proc p, aclexplode(p.proacl) a WHERE p.oid = 'k2.platform_roles()'::regprocedure AND a.grantee <> p.proowner;").unwrap();
            assert!(readers.contains("jobs__inspect") && readers.contains("jobs_agent"), "{when}: who may ask for the platform's roles: {readers}");
            step(steps::set(ask(), &Set { name: "server".into(), connections: Some(if m == 16 { 4 } else { 5 }), ..Set::default() }));
        };
        all_there(16, P16, "before");
        // Its login makes nothing of its own, so nothing stops the move.
        let made = with_url(&url(), "CREATE TABLE public.mine (id int);");
        assert!(made.as_ref().is_err_and(|e| e.contains("permission denied")), "the login can't make a table: {made:?}");

        let env = K2Env { actor: "test".into() };
        let opts = MoveOpts { to: Some(17), actor: "test".into(), now: true, allow_adopted: false, helper_ok: true };
        // As the route runs it: the worker has the database for the whole of it.
        // And who may use it waits to be set, as after a restore that couldn't.
        let pending = || -> String {
            k2_core::db::shared().lock().query_row("SELECT coalesce((SELECT value FROM app_settings WHERE key = 'db_grants_pending_v1'), '')", [], |r| r.get(0)).unwrap()
        };
        let id = k2_sql::db_roles::record::database_of(&ws, "jobs").unwrap().expect("its id");
        let waits = json!({ id.as_str(): { "name": "jobs", "why": "a test", "dump": false, "since": 1 } }).to_string();
        k2_core::db::shared().lock().execute("INSERT OR REPLACE INTO app_settings (key, value) VALUES ('db_grants_pending_v1', ?1)", [&waits]).unwrap();
        let work = worker::begin("jobs").expect("the worker");
        let p = run_move(two, &env, "jobs", &opts).expect("the move ran");
        drop(work);
        assert!(!pending().contains(&id), "what waited is set on the new version: {}, {:?}", pending(), p.warnings);
        assert_eq!(p.state, MoveState::Succeeded, "{:?} {:?} {:?}", p.last_error, p.diff, p.warnings);
        assert!(p.repointed.iter().any(|x| x.contains("SERVER_DATABASE_URL")), "its address is part of the move: {:?}", p.repointed);
        assert!(!p.warnings.iter().any(|w| w.contains("setup")), "{:?}", p.warnings);
        all_there(17, P17, "after the move");
        // A new password on the new version, before the way back.
        step(steps::new_password(ask(), "server"));
        all_there(17, P17, "with a new password");
        eprintln!("PASS there");

        // On the newer version one is dropped, one can't log in any more, one
        // that owns a table on the older copy is dropped, and so is one whose
        // name somebody has there by hand. Their passwords of before are the
        // older copy's.
        let before: Vec<String> = ["old", "quiet", "stuck"].iter().map(|r| url_of(r).replace(&format!(":{P17}/"), &format!(":{P16}/"))).collect();
        assert!(before.iter().all(|u| u.contains(&format!(":{P16}/"))), "addresses on the older version");
        for name in ["old", "stuck", "hand"] {
            step(steps::drop(ask(), name, true, false));
        }
        step(steps::set(ask(), &Set { name: "quiet".into(), login: Some(false), ..Set::default() }));
        let open = |on: bool| two.su(16, "postgres", &format!("ALTER DATABASE jobs ALLOW_CONNECTIONS {on};")).unwrap();
        open(true);
        two.su(16, "jobs", "CREATE TABLE public.kept (id int); ALTER TABLE public.kept OWNER TO jobs__stuck; DROP OWNED BY jobs__hand; DROP ROLE jobs__hand; CREATE ROLE jobs__hand LOGIN PASSWORD 'by-hand';").unwrap();
        open(false);
        let logins = "SELECT string_agg(rolname || '=' || rolcanlogin || '/' || (rolpassword IS NOT NULL), ' ' ORDER BY rolname) FROM pg_authid WHERE rolname IN ('jobs__old', 'jobs__quiet', 'jobs__stuck', 'jobs__hand');";
        assert_eq!(two.su(16, "postgres", logins).unwrap(), "jobs__hand=true/true jobs__old=true/true jobs__quiet=true/true jobs__stuck=true/true", "live on the older copy until the way back");

        // As the route runs it: the worker has the database for the whole of it.
        let work = worker::begin("jobs").expect("the worker");
        let back = rollback(two, &env, "jobs", &RollbackOpts { actor: "test".into(), yes: true, now: true, owner: true }).expect("the rollback ran");
        drop(work);
        assert_eq!(back.state, MoveState::Succeeded, "{:?} {:?}", back.last_error, back.warnings);
        assert!(back.repointed.iter().any(|x| x.contains("SERVER_DATABASE_URL")), "{:?}", back.repointed);
        all_there(16, P16, "after the rollback");
        assert_eq!(two.su(16, "postgres", logins).unwrap(), "jobs__hand=true/true jobs__quiet=false/false jobs__stuck=false/false", "none may more than the record says; the one by hand is as it was");
        for u in &before {
            assert!(with_url(u, "SELECT 1;").is_err(), "a login that was dropped or turned off gets in again");
        }
        for said in ["old was dropped, so it is dropped", "quiet's login was turned off", "stuck was dropped, but its role jobs__stuck is still"] {
            assert!(back.warnings.iter().any(|w| w.contains(said)), "the answer says {said:?}: {:?}", back.warnings);
        }
        // What the answer says to run is enough to be rid of it.
        two.su(16, "jobs", "REASSIGN OWNED BY jobs__stuck TO jobs_migrator; DROP OWNED BY jobs__stuck; DROP ROLE jobs__stuck;").unwrap();
        eprintln!("PASS and back");

        // What the way back left on the new version doesn't stop the next
        // move: the owner deletes the old copy, its roles stay there.
        forget_old(two, &env, "jobs", &ForgetOpts { actor: "test".into(), owner: true, force_now: true }).expect("the old copy deleted");
        // The two logins of the database have the same password on both, and
        // the way back set it again on the old version.
        let stored = |m: Major, role: &str| two.su(m, "postgres", &format!("SELECT rolpassword FROM pg_authid WHERE rolname = '{role}';")).unwrap();
        let its = ["jobs_agent", "jobs_migrator"];
        assert!(its.iter().all(|r| stored(16, r) != stored(17, r)), "stored in another way on each");
        // One somebody gave another password on the new version stops it, and
        // keeps that password.
        let was = stored(17, "jobs_agent");
        two.su(17, "postgres", "ALTER ROLE jobs_agent PASSWORD 'by-hand';").unwrap();
        let by_hand = stored(17, "jobs_agent");
        let refused = run_move(two, &env, "jobs", &opts).expect("the move that is refused ran");
        let why = refused.last_error.clone().unwrap_or_default();
        assert_eq!(refused.state, MoveState::Aborted, "{why}");
        assert!(why.contains("jobs_agent: in target with another password") && !why.contains("jobs_migrator"), "only that one: {why}");
        assert_eq!(stored(17, "jobs_agent"), by_hand, "left as it is");
        two.su(17, "postgres", &format!("ALTER ROLE jobs_agent PASSWORD '{was}';")).unwrap();
        all_there(16, P16, "after the refused move");
        let again = run_move(two, &env, "jobs", &opts).expect("the second move ran");
        assert_eq!(again.state, MoveState::Succeeded, "{:?} {:?} {:?}", again.last_error, again.diff, again.warnings);
        assert!(its.iter().all(|r| stored(16, r) == stored(17, r)), "the same on both now");
        all_there(17, P17, "moved again");
        eprintln!("PASS there again");
    }));
}
