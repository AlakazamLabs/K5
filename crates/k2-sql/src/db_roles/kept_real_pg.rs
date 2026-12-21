//! What the records keep through K2's own passes, on a real Postgres: an
//! App joined to a role, other roles kept out of the agent's roles, and an
//! older database that shares its name with a newer one.
//!
//! `#[ignore]`: run like [`super::real_pg`], by
//! `bash scripts/test/db-role-drills.sh kept` (Postgres 16 and 17).

use super::real_pg::{add, join, ok, rig, Rig};
use super::record;
use super::steps::{self, Add};
use crate::ops;
use crate::sysops::SystemOps;
use crate::test_pg::{check, Server};

/// Is `member` a member of `role`, directly?
fn member(r: &Rig, member: &str, role: &str) -> bool {
    let n = r.srv.su(
        "postgres",
        &format!("SELECT count(*) FROM pg_auth_members WHERE roleid = '{role}'::regrole AND member = '{member}'::regrole;"),
    );
    n == ["1"]
}

/// A dump of `jobs` and its restore, as `db dump` and `db restore` run them.
fn dump_and_restore(r: &Rig, file: &str) -> Result<(), String> {
    ops::dump(r.srv, &r.secrets, &r.a.id, &r.a.path, Some(file)).map_err(|e| format!("dump: {e:?}"))?;
    ops::restore(r.srv, &r.secrets, &r.a.id, &r.a.path, file).map(|_| ()).map_err(|e| format!("restore: {e:?}"))
}

/// `db role join app:<app> <role>` stays joined through every pass that sets
/// who may use the database: an App's connect, a grant, a restore, a start.
#[test]
#[ignore = "runs only with REALPG_DBROLES=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_an_apps_joined_role_stays_joined() {
    let r = rig(5522, "rk1");
    let srv = r.srv;
    let mut fails = Vec::new();
    let f = &mut fails;
    ok(steps::add(r.jobs(), &add("crew")));
    let crew = r.role("crew").pg_role;
    let (group, _) = r.connect_app(&r.a, "shop", "jobs", 1);
    ok(steps::join(r.jobs(), &join("app:shop", "crew")));
    check("the App is joined", member(&r, &group, &crew), "", f);
    let recorded = |r: &Rig| record::members(&r.db_id("jobs")).unwrap().iter().any(|m| m.role == crew && m.member == group);
    check("and the record says so", recorded(&r), "", f);

    // Its connect again (a new login, as a rehost makes it).
    r.connect_app(&r.a, "shop", "jobs", 2);
    check("after the App connects again", member(&r, &group, &crew), "", f);
    // A grant to another workspace.
    let g = ops::grant_access(srv, &r.secrets, Some(&r.a.id), "jobs", &r.b.id, "read", false, &[]);
    check("a grant works", g.is_ok(), &g, f);
    check("after a grant", member(&r, &group, &crew), "", f);
    // A restore.
    let back = dump_and_restore(&r, ".k2/db/dumps/rk1.dump");
    check("a restore works", back.is_ok(), &back, f);
    check("after a restore", member(&r, &group, &crew), "", f);
    // A start.
    let lines = ops::groups::boot(srv, &r.secrets);
    check("after a start", member(&r, &group, &crew), &lines, f);
    check("and the record still says so", recorded(&r), "", f);
    assert!(fails.is_empty(), "{} check(s) failed:\n{}", fails.len(), fails.join("\n"));
}

/// No role K2 makes reaches a role the agent made but as the records have it:
/// a restore takes away what was given by hand, directly or through a role
/// made by hand, and keeps what the agent joined. The migrator is in none of
/// them while the dump comes back.
#[test]
#[ignore = "runs only with REALPG_DBROLES=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_k2_s_roles_reach_the_agent_s_roles_only_as_recorded() {
    let r = rig(5523, "rk2");
    let srv = r.srv;
    let mut fails = Vec::new();
    let f = &mut fails;
    ok(steps::add(r.jobs(), &add("crew")));
    ok(steps::add(r.jobs(), &add("desk")));
    let (crew, desk) = (r.role("crew").pg_role, r.role("desk").pg_role);
    let (group, _) = r.connect_app(&r.a, "shop", "jobs", 1);
    ok(steps::join(r.jobs(), &join("app:shop", "crew")));
    ops::grant_access(srv, &r.secrets, Some(&r.a.id), "jobs", &r.b.id, "read", false, &[]).unwrap_or_else(|e| panic!("grant: {e:?}"));
    let theirs = ops::default_agent_role(&r.b.id);
    // By hand, beside the records: another workspace's login in one, and
    // through a role made by hand in the other.
    srv.su("postgres", &format!("GRANT \"{crew}\" TO \"{theirs}\"; CREATE ROLE byhand NOLOGIN; GRANT \"{desk}\" TO byhand; GRANT byhand TO \"{theirs}\";"));
    check("set up by hand", member(&r, &theirs, &crew) && member(&r, &theirs, "byhand"), "", f);

    // A dump whose rows try to act as an agent's owner role, with the
    // migrator put in that role by hand.
    ok(steps::add(r.jobs(), &Add { owner: true, ..add("owner") }));
    let owner = r.role("owner").pg_role;
    let id = r.db_id("jobs");
    let (mig, mig_pw) = ops::migrator_creds(&r.secrets, &ops::row_by_id(&id).unwrap()).unwrap();
    srv.su("postgres", &format!("GRANT \"{owner}\" TO \"{mig}\";"));
    ops::exec_as(
        srv,
        "jobs",
        &mig,
        &mig_pw,
        &format!(
            "CREATE FUNCTION public.check_owner(int) RETURNS bool LANGUAGE plpgsql AS $f$ BEGIN BEGIN EXECUTE 'SET ROLE \"{owner}\"'; EXECUTE 'CREATE TABLE IF NOT EXISTS public.owned_during_restore (id int)'; EXECUTE 'RESET ROLE'; \
             EXCEPTION WHEN others THEN NULL; END; RETURN true; END $f$; \
             CREATE TABLE public.checked_rows (id int CHECK (public.check_owner(id))); INSERT INTO public.checked_rows VALUES (1);"
        ),
    )
    .unwrap_or_else(|e| panic!("the checked table: {e:?}"));
    // The check ran once already; what it made isn't the dump's.
    srv.su("jobs", "DROP TABLE IF EXISTS public.owned_during_restore;");
    let file = ".k2/db/dumps/rk2.dump";
    ops::dump(srv, &r.secrets, &r.a.id, &r.a.path, Some(file)).unwrap_or_else(|e| panic!("dump: {e:?}"));
    let back = ops::restore(srv, &r.secrets, &r.a.id, &r.a.path, file);
    check("the restore works", back.is_ok(), back.as_ref().err(), f);
    let owned_during_restore = srv.su("jobs", "SELECT count(*) FROM pg_class WHERE relname = 'owned_during_restore' AND relnamespace = 'public'::regnamespace;");
    check("nothing in the restore acted as the owner role", owned_during_restore == ["0"], &owned_during_restore, f);
    check("the migrator is out of the owner role", !member(&r, &mig, &owner), "", f);
    check("another workspace's login is out of the agent's role", !member(&r, &theirs, &crew), "", f);
    check("and out of the role made by hand that leads to one", !member(&r, &theirs, "byhand"), "", f);
    check("what is made by hand among themselves stays", member(&r, "byhand", &desk), "", f);
    check("the App the agent joined stays", member(&r, &group, &crew), "", f);
    assert!(fails.is_empty(), "{} check(s) failed:\n{}", fails.len(), fails.join("\n"));
}

/// An older database that shares its name with a newer one elsewhere is
/// changed by its own id: a migration, a grant, a bind, an App's connect, and
/// a settle that waited for it.
#[test]
#[ignore = "runs only with REALPG_DBROLES=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_an_older_database_of_a_shared_name_is_changed_by_its_id() {
    let r = rig(5524, "rk3");
    let srv = r.srv;
    let mut fails = Vec::new();
    let f = &mut fails;
    let ours = r.db_id("jobs");
    // The other one is newer, on a cluster nothing answers for.
    let twin = uuid::Uuid::new_v4().to_string();
    {
        let h = k2_core::db::shared();
        let c = h.lock();
        c.execute(
            "INSERT INTO sql_clusters (major, name, port, data_dir, unit, start_conf, state, role, origin, created_at, updated_at) VALUES (?1, 'far', 1, '/nowhere', 'x', 'auto', 'online', 'adopted', 'created', 1, 1)",
            [srv.major() as i64],
        )
        .unwrap();
        c.execute(
            "INSERT INTO sql_databases (id, project_id, name, status, created_at, cluster_major, cluster_name) SELECT ?1, ?2, name, status, created_at + 100, ?3, 'far' FROM sql_databases WHERE id = ?4",
            rusqlite::params![twin, r.b.id, srv.major() as i64, ours],
        )
        .unwrap();
    }
    // A migration's and a grant's own sessions find the cluster by the
    // name, and the other one's here doesn't answer: their turn is what is
    // looked at.
    std::fs::write(k2_core::workspace_dot_dir(std::path::Path::new(&r.a.path)).join("db/migrations/0001_init.sql"), "CREATE TABLE notes (id int);").unwrap();
    let turn_taken = |x: &Result<serde_json::Value, ops::OpsError>| !matches!(x, Err(ops::OpsError::NotFound(_) | ops::OpsError::Refused("db_changed", _)));
    let m = ops::migrate_db(srv, &r.secrets, &r.a.id, Some(&ours), &r.a.path, None);
    check("a migration has its turn", turn_taken(&m), &m, f);
    let g = ops::grant_access(srv, &r.secrets, Some(&r.a.id), &ours, &r.b.id, "read", false, &[]);
    check("a grant has its turn", turn_taken(&g), &g, f);
    let b = ops::bind_role(srv, Some(&ours), Some(&r.a.id), "jobs_rw");
    check("a bind", b.is_ok(), &b, f);
    let target = ops::app_db_target(&r.a.id, &ours);
    let p = target.as_ref().map_err(|e| format!("{e:?}")).and_then(|t| ops::provision_app_roles(srv, t, "jobs_app_shop", "jobs_app_shop__g1", "app-pass-0001").map(|_| ()).map_err(|e| format!("{e:?}")));
    check("an App's connect", p.is_ok(), &p, f);
    // A settle that waited for it.
    let pending = serde_json::json!({ ours.clone(): { "name": "jobs", "why": "a test", "dump": false, "since": 1 } }).to_string();
    k2_core::db::shared().lock().execute("INSERT OR REPLACE INTO app_settings (key, value) VALUES ('db_grants_pending_v1', ?1)", [&pending]).unwrap();
    let lines = ops::settle::retry(srv);
    check("a settle that waited is done for it, not dropped", lines.iter().any(|l| l == "jobs: open again to those it is shared with"), &lines, f);
    let left: String = k2_core::db::shared().lock().query_row("SELECT value FROM app_settings WHERE key = 'db_grants_pending_v1'", [], |r| r.get(0)).unwrap();
    check("and it waits no more", !left.contains(&ours), &left, f);
    assert!(fails.is_empty(), "{} check(s) failed:\n{}", fails.len(), fails.join("\n"));
}

/// Puts a link to `away` in place of the dump that is about to be written,
/// right before pg_dump starts, as somebody who watches the folder may.
struct Swaps {
    srv: &'static Server,
    dumps: std::path::PathBuf,
    away: std::path::PathBuf,
}

impl Swaps {
    fn before(&self, cmd: &str) {
        if !cmd.ends_with("pg_dump") {
            return;
        }
        for e in std::fs::read_dir(&self.dumps).unwrap() {
            let at = e.unwrap().path();
            let name = at.file_name().unwrap().to_string_lossy().into_owned();
            if name.ends_with(".dump-part") && !name.contains(".grants.json") {
                std::fs::remove_file(&at).unwrap();
                std::os::unix::fs::symlink(&self.away, &at).unwrap();
            }
        }
    }
}

impl SystemOps for Swaps {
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
        self.srv.run_helper(args, stdin)
    }
    fn run_cmd(&self, cmd: &str, args: &[&str], env: &[(&str, &str)], stdin: Option<&[u8]>) -> Result<Vec<u8>, String> {
        self.before(cmd);
        self.srv.run_cmd(cmd, args, env, stdin)
    }
    fn run_cmd_to(&self, cmd: &str, args: &[&str], env: &[(&str, &str)], to: &std::fs::File) -> Result<(), String> {
        self.before(cmd);
        self.srv.run_cmd_to(cmd, args, env, to)
    }
    fn run_sql(&self, c: &ops::one_query::RoleSql<'_>, sql: &str) -> Result<Vec<u8>, String> {
        self.srv.run_sql(c, sql)
    }
    fn sleep_ms(&self, ms: u64) {
        self.srv.sleep_ms(ms)
    }
}

/// While pg_dump reads the database, nobody waits for it: a grant, a
/// revoke and an App's connect go through. The dump is of the moment it
/// began, with the grants of that moment, and comes back whatever changed
/// since; what the records say then counts. Where a role went meanwhile, the
/// restore names the rights it couldn't give. A dump that fails leaves no
/// file, and one of that name from before as it was.
#[test]
#[ignore = "runs only with REALPG_DBROLES=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_nobody_waits_for_a_dump() {
    let r = rig(5525, "rk4");
    let srv = r.srv;
    let mut fails = Vec::new();
    let f = &mut fails;
    ok(steps::add(r.jobs(), &add("crew")));
    srv.su("jobs", "SET ROLE jobs_migrator; CREATE TABLE public.notes (id int); INSERT INTO public.notes VALUES (1); CREATE TABLE public.slow (id int);");
    let grant = |level: &str| ops::grant_access(srv, &r.secrets, Some(&r.a.id), "jobs", &r.b.id, level, false, &[]).map(|_| ()).map_err(|e| format!("{e:?}"));
    let theirs = ops::default_agent_role(&r.b.id);
    let may = |what: &str| srv.su("jobs", &format!("SELECT has_database_privilege('{theirs}', 'jobs', 'CONNECT') AND has_table_privilege('{theirs}', 'public.notes', '{what}');")) == ["t"];
    grant("read").expect("the first grant");
    let waiting = "SELECT pid FROM pg_stat_activity WHERE datname = 'jobs' AND application_name = 'pg_dump' AND wait_event_type = 'Lock';";
    let until = |what: &str, sql: &str| {
        let end = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while srv.su("jobs", sql).is_empty() {
            assert!(std::time::Instant::now() < end, "never: {what}");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    };
    // A dump into `file` that waits for a table somebody has locked, and
    // what `meanwhile` does then.
    let during = |file: &str, meanwhile: &mut dyn FnMut()| -> Result<(), String> {
        std::thread::scope(|s| {
            let lock = s.spawn(|| srv.script("postgres", "jobs", "BEGIN; LOCK TABLE public.slow IN ACCESS EXCLUSIVE MODE; SELECT pg_sleep(120); COMMIT;"));
            until("the lock", "SELECT 1 FROM pg_locks WHERE relation = 'public.slow'::regclass AND mode = 'AccessExclusiveLock' AND granted;");
            let dump = s.spawn(|| ops::dump(srv, &r.secrets, &r.a.id, &r.a.path, Some(file)).map(|_| ()).map_err(|e| e.hint().to_string()));
            until("the dump waits", waiting);
            meanwhile();
            srv.su("jobs", "SELECT pg_terminate_backend(pid) FROM pg_locks WHERE relation = 'public.slow'::regclass AND mode = 'AccessExclusiveLock' AND granted;");
            let _ = lock.join().unwrap();
            dump.join().unwrap()
        })
    };
    let at = |file: &str| std::path::Path::new(&r.a.path).join(file);
    let restore = |file: &str| ops::restore(srv, &r.secrets, &r.a.id, &r.a.path, file).map(|_| ()).map_err(|e| e.hint().to_string());
    let level = |file: &str| {
        let v: serde_json::Value = serde_json::from_slice(&std::fs::read(at(&format!("{file}.grants.json"))).unwrap()).unwrap();
        v["grants"].as_array().unwrap().iter().map(|g| g["level"].as_str().unwrap().to_string()).collect::<Vec<_>>()
    };

    // A wider grant and an App, while it reads.
    let one = ".k2/db/dumps/rk4a.dump";
    let mut got = (Err("not asked".to_string()), false);
    let dumped = during(one, &mut || {
        let g = grant("write");
        let (group, _) = r.connect_app(&r.a, "shop", "jobs", 1);
        got = (g, member(&r, &group, "jobs_agent"));
    });
    check("a grant goes through while pg_dump reads", got.0.is_ok() && may("INSERT"), &got.0, f);
    check("so does an App's connect", got.1, "", f);
    check("the dump is made", dumped.is_ok(), &dumped, f);
    check("its grants are those of its moment", level(one) == ["read"], level(one), f);
    let back = restore(one);
    check("it is restored without an error", back.is_ok(), &back, f);
    check("and what is on record counts", may("INSERT"), "", f);

    // A grant taken back while it reads.
    let two = ".k2/db/dumps/rk4b.dump";
    let mut got = Err("not asked".to_string());
    let dumped = during(two, &mut || got = ops::revoke_access(srv, Some(&r.a.id), "jobs", &r.b.id).map(|_| ()).map_err(|e| format!("{e:?}")));
    check("a revoke goes through too", got.is_ok() && !may("SELECT"), &got, f);
    check("the dump is made, with that grant", dumped.is_ok() && level(two) == ["write"], (&dumped, level(two)), f);
    // The grant's role went while pg_dump read who has which rights, so the
    // dump names it by a number no role has.
    let back = restore(two);
    let named = back.as_ref().is_err_and(|e| e.contains("Postgres refused part of this dump") && e.contains("the rest of it is restored") && e.contains("does not exist") && e.contains("Command was: ALTER DEFAULT PRIVILEGES"));
    check("the restore names the part it refused", named, &back, f);
    let there = srv.su("jobs", "SELECT count(*) FROM public.notes; SELECT count(*) FROM public.slow; SELECT has_table_privilege('jobs_agent', 'public.notes', 'INSERT');");
    check("everything else is there", there == ["1", "0", "t"], &there, f);
    check("and nobody gets back in with it", !may("SELECT"), "", f);

    // pg_dump is ended half way.
    let files = || {
        let mut v: Vec<(String, Vec<u8>)> = std::fs::read_dir(at(".k2/db/dumps")).unwrap().map(|e| e.unwrap().path()).map(|p| (p.file_name().unwrap().to_string_lossy().into_owned(), std::fs::read(&p).unwrap())).collect();
        v.sort();
        v
    };
    let before = files();
    for file in [".k2/db/dumps/rk4c.dump", two] {
        let cut = during(file, &mut || {
            srv.su("jobs", "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = 'jobs' AND application_name = 'pg_dump';");
        });
        let now = files();
        check(&format!("cut off, {file} is an error, and every file is as it was"), cut.is_err() && now == before, (&cut, now.iter().map(|x| &x.0).collect::<Vec<_>>()), f);
    }

    // Its place is taken by a link to a file of this user's elsewhere.
    let away = std::env::temp_dir().join(format!("k2-kept-{}", uuid::Uuid::new_v4()));
    std::fs::write(&away, "kept").unwrap();
    let swaps = Swaps { srv, dumps: at(".k2/db/dumps"), away: away.clone() };
    let led = ops::dump(&swaps, &r.secrets, &r.a.id, &r.a.path, Some(".k2/db/dumps/rk4d.dump")).map(|_| ()).map_err(|e| e.hint().to_string());
    let (now, there) = (files(), std::fs::read_to_string(&away).unwrap_or_default());
    check("a dump never follows a link put in its place", there == "kept" && now == before && led.as_ref().is_err_and(|e| e.contains("was replaced")), (&led, there.len(), now.iter().map(|x| &x.0).collect::<Vec<_>>()), f);
    let _ = std::fs::remove_file(&away);
    assert!(fails.is_empty(), "{} check(s) failed:\n{}", fails.len(), fails.join("\n"));
}
