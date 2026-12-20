//! The edges of what a role step may touch, on a real Postgres: whose
//! database, whose role, which rows, which moment.
//!
//! `#[ignore]`: run like [`super::real_pg`], by
//! `bash scripts/test/db-role-drills.sh edges` (Postgres 16 and 17).

use super::real_pg::{add, code, join, login, ok, rig, set, workspace, Flaky, DIED_AFTER, DIED_BEFORE, FINE, LOST};
use super::record::{self, NewStep, Role};
use super::rights::Want;
use super::steps::{self, Add, Ask, Set};
use super::{list, password, platform, settle, StepError};
use crate::ops;
use crate::secrets::SecretStore;
use crate::sysops::SystemOps;
use crate::test_pg::{check, Server};
use k2_vault::{Actor, Scope, SecretStatus, SecretStore as _, Selector};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;

/// Runs something right before a step's script reaches Postgres.
struct Before<'a> {
    srv: &'static Server,
    then: &'a (dyn Fn() + Send + Sync),
    done: AtomicBool,
}

impl<'a> Before<'a> {
    fn new(srv: &'static Server, then: &'a (dyn Fn() + Send + Sync)) -> Self {
        Self { srv, then, done: AtomicBool::new(false) }
    }
}

impl SystemOps for Before<'_> {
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
        if stdin.is_some_and(|s| String::from_utf8_lossy(s).contains("$k2step")) && !self.done.swap(true, Ordering::SeqCst) {
            (self.then)();
        }
        self.srv.run_helper(args, stdin)
    }
    fn run_cmd(&self, cmd: &str, args: &[&str], env: &[(&str, &str)], stdin: Option<&[u8]>) -> Result<Vec<u8>, String> {
        self.srv.run_cmd(cmd, args, env, stdin)
    }
    fn run_sql(&self, c: &ops::one_query::RoleSql<'_>, sql: &str) -> Result<Vec<u8>, String> {
        self.srv.run_sql(c, sql)
    }
    fn sleep_ms(&self, ms: u64) {
        self.srv.sleep_ms(ms)
    }
}

/// Everything about the roles of the cluster that a step could change.
fn all_roles(srv: &Server) -> Vec<String> {
    srv.su(
        "postgres",
        "SELECT rolname, rolcanlogin, rolbypassrls, rolconnlimit, coalesce(md5(rolpassword), '-'), coalesce(shobj_description(oid, 'pg_authid'), '-') FROM pg_authid ORDER BY 1; \
         SELECT roleid::regrole, member::regrole FROM pg_auth_members ORDER BY 1, 2;",
    )
}

/// What K2 lists as its own roles comes from Postgres's catalog, whatever
/// the function of that name in the database does.
#[test]
#[ignore = "runs only with REALPG_DBROLES=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_the_list_of_platform_roles_is_read_from_the_catalog() {
    let r = rig(5493, "re1");
    let srv = r.srv;
    let mut fails = Vec::new();
    let f = &mut fails;
    srv.script(
        "jobs_migrator",
        "jobs",
        "CREATE TABLE public.seen (who text); DROP FUNCTION k2.platform_roles(); \
         CREATE FUNCTION k2.platform_roles() RETURNS TABLE (name text, kind text, database text) LANGUAGE plpgsql SECURITY INVOKER AS $$ \
         BEGIN INSERT INTO public.seen VALUES (session_user::text); RETURN QUERY SELECT 'other'::text, 'agent'::text, 'jobs'::text; END $$; \
         GRANT EXECUTE ON FUNCTION k2.platform_roles() TO PUBLIC;",
    )
    .expect("the database's owner replaces its function");
    platform::refresh_id(srv, &record::id_of("jobs"));
    let v = list::platform_roles(r.jobs());
    let names = v.as_ref().map(|v| v["platform"].to_string()).unwrap_or_default();
    check("the list has the platform's roles", names.contains("jobs_agent") && names.contains("jobs_migrator") && !names.contains("other"), &v, f);
    let seen = srv.su("jobs", "SELECT who FROM public.seen;");
    check("the database's own function ran for nobody", seen.is_empty(), &seen, f);
    ops::ensure_k2_helpers_db(srv, "jobs").unwrap_or_else(|e| panic!("setup: {e:?}"));
    let owner = srv.su("jobs", "SELECT proowner::regrole FROM pg_proc WHERE oid = 'k2.platform_roles()'::regprocedure;");
    let text = srv.su("jobs", "SELECT prosrc LIKE '%pg_shdescription%' FROM pg_proc WHERE oid = 'k2.platform_roles()'::regprocedure;");
    check("the platform's function is back after the setup", owner == ["jobs_migrator"] && text == ["t"], (&owner, &text), f);
    let every = srv.su("jobs", "SELECT count(*) FROM pg_proc p, aclexplode(p.proacl) a WHERE p.oid = 'k2.platform_roles()'::regprocedure AND a.grantee = 0;");
    check("and not for everyone", every == ["0"], &every, f);
    let got = r.srv.su("jobs", "SET ROLE jobs_agent; SELECT count(*) FROM k2.platform_roles();");
    check("the database's login may still ask it", got.last().is_some_and(|n| n != "0"), &got, f);
    assert!(fails.is_empty(), "{} check(s) failed:\n{}", fails.len(), fails.join("\n"));
}

/// Without `--db` a role step is for a database of the workspace's own, or
/// for none.
#[test]
#[ignore = "runs only with REALPG_DBROLES=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_a_step_without_a_name_is_for_a_database_of_ones_own() {
    let r = rig(5494, "re2");
    let srv = r.srv;
    let mut fails = Vec::new();
    let f = &mut fails;
    ok(steps::add(r.jobs(), &login("loader")));
    ok(steps::add(r.jobs(), &add("marker")));
    let c = workspace("gamma");
    ops::grant_access(srv, &r.secrets, None, "jobs", &c.id, "write", true, &[]).unwrap_or_else(|e| panic!("share: {e:?}"));
    let ask = || Ask { ops: srv, secrets: &r.secrets, project_id: &c.id, path: &c.path, db: None, test: false, dry_run: false };
    let before = (all_roles(srv), record::history(&r.db_id("jobs"), 500).unwrap().len());
    let calls: Vec<(&str, Result<Value, StepError>)> = vec![
        ("add", steps::add(ask(), &Add { bypass_rls: true, tables: Want::of("", "all", "").unwrap(), ..login("new") })),
        ("set", steps::set(ask(), &Set { login: Some(false), ..set("loader") })),
        ("password", steps::new_password(ask(), "loader")),
        ("join", steps::join(ask(), &join("loader", "marker"))),
        ("leave", steps::leave(ask(), "loader", "marker")),
        ("drop", steps::drop(ask(), "loader", true, true)),
        ("run", steps::connection(ask(), "loader")),
        ("ref", steps::reference(ask(), "loader")),
        ("list", list::list(ask(), true)),
        ("platform", list::platform_roles(ask())),
        ("history", list::history(ask())),
    ];
    for (what, got) in &calls {
        check(&format!("{what}: the workspace has no database of its own"), code(got) == "not_found", got, f);
    }
    let named = calls[0].1.as_ref().err().map(|e| e.hint.clone()).unwrap_or_default();
    check("the answer names the shared one and how to make its own", named.contains("jobs") && named.contains("db create"), &named, f);
    let after = (all_roles(srv), record::history(&r.db_id("jobs"), 500).unwrap().len());
    check("nothing changed", before == after, "", f);
    // With one of its own, that is the one.
    ops::create_database(srv, &r.secrets, &c.id, 5, None, Some("own")).unwrap_or_else(|e| panic!("create: {e:?}"));
    let v = ok(steps::add(ask(), &add("marker")));
    check("its own database, not the shared one", v["realName"] == "own__marker", &v, f);
    assert!(fails.is_empty(), "{} check(s) failed:\n{}", fails.len(), fails.join("\n"));
}

/// A role of the recorded name that K2 didn't make (a name is unique on one
/// cluster only, and a person may drop and make roles) is never changed.
#[test]
#[ignore = "runs only with REALPG_DBROLES=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_a_step_changes_only_a_role_that_is_marked_as_its_own() {
    let r = rig(5495, "re3");
    let srv = r.srv;
    let mut fails = Vec::new();
    let f = &mut fails;
    ok(steps::add(r.jobs(), &add("marker")));
    for n in ["one", "two"] {
        ok(steps::add(r.jobs(), &Add { exact_name: Some(format!("app_{n}")), ..login(n) }));
    }
    ok(steps::set(r.jobs(), &Set { set_principal: Some(true), ..set("one") }));
    let kept = r.pw("one");
    srv.su("jobs", "DROP OWNED BY app_one, app_two;");
    srv.su(
        "postgres",
        "DROP ROLE app_one; DROP ROLE app_two; \
         CREATE ROLE app_one LOGIN PASSWORD 'not-yours-1'; COMMENT ON ROLE app_one IS 'k2:dbrole:another'; CREATE ROLE app_two LOGIN PASSWORD 'not-yours-2';",
    );
    let before = all_roles(srv);
    let calls: Vec<(&str, Result<Value, StepError>)> = vec![
        ("limits", steps::set(r.jobs(), &Set { timeouts: vec![("lock".into(), Some("3s".into()))], ..set("one") })),
        ("connections", steps::set(r.jobs(), &Set { connections: Some(3), ..set("one") })),
        ("bypass", steps::set(r.jobs(), &Set { bypass_rls: Some(true), ..set("one") })),
        ("principal off", steps::set(r.jobs(), &Set { set_principal: Some(false), ..set("one") })),
        ("tables", steps::set(r.jobs(), &Set { tables: Want::of("all", "", "").unwrap(), ..set("one") })),
        ("no login", steps::set(r.jobs(), &Set { login: Some(false), ..set("one") })),
        ("password", steps::new_password(r.jobs(), "one")),
        ("into a group", steps::join(r.jobs(), &join("one", "marker"))),
        ("as a group", steps::join(r.jobs(), &join("marker", "two"))),
        ("password of one without a mark", steps::new_password(r.jobs(), "two")),
    ];
    for (what, got) in &calls {
        check(&format!("{what}: refused"), code(got) == "not_the_same", got, f);
    }
    check("the other roles are as they were", before == all_roles(srv), "", f);
    check("and the vault's password too", r.pw("one") == kept, "", f);
    let out = steps::drop(r.jobs(), "one", true, true);
    ok(steps::add(r.jobs(), &add("away")));
    srv.su("postgres", "DROP ROLE jobs__away;");
    let x = steps::set(r.jobs(), &Set { timeouts: vec![("lock".into(), Some("3s".into()))], ..set("away") });
    check("one that isn't there any more is said so", code(&x) == "role_missing", &x, f);
    check("a drop forgets the recorded one and leaves the other", out.is_ok() && before == all_roles(srv) && record::role(&r.db_id("jobs"), "one").unwrap().is_none(), &out, f);
    ops::ensure_k2_helpers_db(srv, "jobs").unwrap_or_else(|e| panic!("setup: {e:?}"));
    // The setup reads K2's records: a name alone gets no right there either.
    ok(steps::add(r.jobs(), &Add { exact_name: Some("app_three".into()), ..login("three") }));
    ok(steps::set(r.jobs(), &Set { set_principal: Some(true), ..set("three") }));
    srv.su("jobs", "DROP OWNED BY app_three; DROP ROLE app_three; CREATE ROLE app_three LOGIN;");
    ops::ensure_k2_helpers_db(srv, "jobs").unwrap_or_else(|e| panic!("setup: {e:?}"));
    let may = srv.su("jobs", "SELECT has_function_privilege('app_three', 'k2.set_principal(uuid)', 'EXECUTE');");
    check("nor does the setup give it anything", may == ["f"], &may, f);
    // And after a move, one that was there before isn't taken for K2's.
    ops::move_rerun_k2_setup(srv, "jobs").unwrap_or_else(|e| panic!("setup: {e:?}"));
    let mark = srv.su("postgres", "SELECT coalesce(shobj_description(oid, 'pg_authid'), 'none') FROM pg_roles WHERE rolname = 'app_three';");
    check("nor marks it", mark == ["none"], &mark, f);
    assert!(fails.is_empty(), "{} check(s) failed:\n{}", fails.len(), fails.join("\n"));
}

/// A step that is running is nobody else's to settle, and one that was cut
/// off is settled before the next step of its database.
#[test]
#[ignore = "runs only with REALPG_DBROLES=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_only_a_step_that_was_cut_off_is_settled() {
    let r = rig(5496, "re4");
    let srv = r.srv;
    let mut fails = Vec::new();
    let f = &mut fails;
    let works = |name: &str| record::role(&r.db_id("jobs"), name).unwrap().is_some_and(|x| x.ready() && x.login) && r.as_login(name, "jobs", "SELECT 1;").is_ok();

    // The start-up pass in the middle of a step.
    let (secrets, pass) = (&r.secrets, std::sync::Mutex::new(Vec::new()));
    let start = || {
        let got = std::thread::scope(|s| s.spawn(|| settle::at_start(srv, secrets)).join().expect("the pass"));
        pass.lock().unwrap().extend(got);
    };
    let during = Before::new(srv, &start);
    let got = steps::add(r.ask(&during, &r.a, "jobs"), &login("live"));
    check("a step that runs during the pass is done as asked", got.is_ok() && works("live"), (&got, pass.lock().unwrap().clone()), f);
    check("its vault entry is on", r.vault_status(&r.a, "LIVE_DATABASE_URL") == Some(SecretStatus::Active), "", f);

    // Cut off, and no pass in between: the next step settles it.
    let flaky = Flaky { srv, mode: AtomicU32::new(FINE) };
    let ask = || r.ask(&flaky, &r.a, "jobs");
    let cut = |mode: u32, what: &dyn Fn() -> Result<Value, StepError>| {
        flaky.mode.store(mode, Ordering::SeqCst);
        let e = what();
        flaky.mode.store(FINE, Ordering::SeqCst);
        e.expect_err("the answer was lost")
    };
    cut(DIED_AFTER, &|| steps::add(ask(), &login("cut")));
    let next = steps::set(ask(), &Set { connections: Some(4), ..set("cut") });
    check("a role that was made can be changed right after", next.is_ok() && works("cut"), &next, f);
    cut(DIED_BEFORE, &|| steps::add(ask(), &login("never")));
    let next = steps::add(ask(), &login("never"));
    check("one that wasn't can be made right after", next.is_ok() && works("never"), &next, f);
    for mode in [DIED_AFTER, DIED_BEFORE, LOST] {
        cut(mode, &|| steps::new_password(ask(), "cut"));
        let next = steps::set(ask(), &Set { timeouts: vec![("lock".into(), Some(format!("{}s", mode + 1)))], ..set("cut") });
        check(&format!("a password cut off ({mode}): vault and Postgres agree after the next step"), next.is_ok() && works("cut"), &next, f);
    }
    check("no step is open", record::open_steps().unwrap().is_empty(), record::open_steps(), f);

    // The vault can't be read: the step stays open, never 'done'.
    let before = r.pw("cut");
    cut(DIED_BEFORE, &|| steps::new_password(ask(), "cut"));
    let lines = crate::host::with_test_vault_closed(|| settle::at_start(srv, &r.secrets));
    let last = record::history(&r.db_id("jobs"), 1).unwrap().remove(0);
    check("with the vault closed the step stays open", last["operation"] == "role.password" && last["outcome"] == "running", (&last, &lines), f);
    let _ = settle::at_start(srv, &r.secrets);
    check("and is settled once it is open", works("cut") && record::open_steps().unwrap().is_empty() && r.pw("cut") != before, record::open_steps(), f);

    // A database in the middle of another change is left for later.
    let id = record::begin(&NewStep { database_id: &r.db_id("jobs"), database_name: "jobs", project_id: &r.a.id, actor: "person", operation: "role.set", role: Some("cut"), detail: json!({}), dry_run: false }).unwrap();
    let open = |id: &str| record::open_steps().unwrap().iter().any(|s| s.id == id);
    let still = std::thread::scope(|s| {
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let (go, wait) = std::sync::mpsc::channel::<()>();
        s.spawn(move || {
            let _b = crate::switch::DbBusy::take("jobs").expect("the lock");
            tx.send(()).unwrap();
            let _ = wait.recv();
        });
        rx.recv().unwrap();
        let _ = settle::at_start(srv, &r.secrets);
        let still = open(&id);
        let lines = ops::seal_existing_databases(srv);
        go.send(()).unwrap();
        (still, lines)
    });
    check("a database that is busy isn't touched", still.0, "", f);
    check("nor by the setup at a start, which says so", still.1.iter().any(|l| l.starts_with("jobs: not sealed, another change")) && still.1.iter().any(|l| l == "crm: sealed"), &still.1, f);
    let _ = settle::at_start(srv, &r.secrets);
    check("and is settled when it is free", !open(&id), "", f);
    assert!(fails.is_empty(), "{} check(s) failed:\n{}", fails.len(), fails.join("\n"));
}

/// Rights go to the tables that were looked at, and to nothing that took
/// their name meanwhile.
#[test]
#[ignore = "runs only with REALPG_DBROLES=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_rights_go_to_the_tables_that_were_meant() {
    let r = rig(5497, "re5");
    let srv = r.srv;
    let mut fails = Vec::new();
    let f = &mut fails;
    srv.su(
        "jobs",
        "SET ROLE jobs_migrator; CREATE SCHEMA s1; CREATE TABLE s1.t (id int); CREATE TABLE s1.keep (id int); \
         CREATE TABLE public.\"odd$k2step$name\" (id int); CREATE TABLE public.\"quote\"\"d 'x'\" (id int); CREATE SEQUENCE public.\"seq$k2step$\"; RESET ROLE; \
         CREATE TABLE public.t (id int); CREATE SEQUENCE public.s;",
    );
    ok(steps::add(r.jobs(), &login("loader")));
    let v = steps::set(r.jobs(), &Set { tables: Want::of("", "all", "").unwrap(), ..set("loader") });
    let odd = r.as_login("loader", "jobs", "SELECT count(*) FROM public.\"odd$k2step$name\", public.\"quote\"\"d 'x'\";");
    check("any name a table may have works", v.is_ok() && odd.is_ok(), (&v, &odd), f);
    ok(steps::set(r.jobs(), &Set { tables: Want::of("", "", "all").unwrap(), ..set("loader") }));
    // The schemas change names between the look and the step.
    let swap = || {
        srv.script("jobs_migrator", "jobs", "ALTER SCHEMA s1 RENAME TO s2; ALTER SCHEMA public RENAME TO s1;").expect("renamed");
    };
    for (what, tables) in [("one table", Want::of("", "s1.t", "").unwrap()), ("all", Want::of("", "all", "").unwrap())] {
        let on = Before::new(srv, &swap);
        let got = steps::set(r.ask(&on, &r.a, "jobs"), &Set { tables, ..set("loader") });
        let acl = srv.su("jobs", "SELECT c.relname FROM pg_class c JOIN pg_roles o ON o.oid = c.relowner, aclexplode(c.relacl) a WHERE o.rolsuper AND a.grantee = 'jobs__loader'::regrole;");
        check(&format!("{what}: a superuser's table is never given"), acl.is_empty() && got.is_err(), (&acl, &got), f);
        srv.script("jobs_migrator", "jobs", "ALTER SCHEMA s1 RENAME TO public; ALTER SCHEMA s2 RENAME TO s1;").expect("renamed back");
    }
    let has = srv.su("jobs", "SELECT count(*) FROM pg_class c, aclexplode(c.relacl) a WHERE a.grantee = 'jobs__loader'::regrole;");
    check("and nothing of such a step stays", has == ["0"], &has, f);
    assert!(fails.is_empty(), "{} check(s) failed:\n{}", fails.len(), fails.join("\n"));
}

/// A role that skips row security stays alone with plain roles of its own
/// database, whatever order the steps come in.
#[test]
#[ignore = "runs only with REALPG_DBROLES=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_a_role_that_skips_row_security_stays_in_its_database() {
    let r = rig(5498, "re6");
    let srv = r.srv;
    let mut fails = Vec::new();
    let f = &mut fails;
    for n in ["g1", "p1", "p2", "p3"] {
        let n = n.replace('g', "grp");
        ok(steps::add(r.jobs(), &add(&n)));
    }
    ok(steps::add(r.jobs(), &login("door")));
    ok(steps::add(r.jobs(), &Add { bypass_rls: true, ..login("bulk") }));
    ok(steps::join(r.jobs(), &join("bulk", "grp1")));
    let x = steps::set(r.jobs(), &Set { login: Some(true), ..set("grp1") });
    check("its group can't become a login", code(&x) == "bypass_alone" && srv.su("postgres", "SELECT rolcanlogin FROM pg_roles WHERE rolname = 'jobs__grp1';") == ["f"], &x, f);
    ok(steps::join(r.jobs(), &join("p1", "door")));
    let x = steps::join(r.jobs(), &join("bulk", "p1"));
    check("nor can it get into a login through a group", code(&x) == "bypass_alone", &x, f);
    ok(steps::join(r.jobs(), &join("bulk", "p2")));
    let x = steps::join(r.jobs(), &join("p2", "door"));
    check("also not when the group joins later", code(&x) == "bypass_alone", &x, f);
    ok(steps::join(r.jobs(), &join("p2", "p3")));
    let x = steps::set(r.jobs(), &Set { login: Some(true), ..set("p3") });
    check("nor two groups away", code(&x) == "bypass_alone", &x, f);
    let open = srv.su("postgres", "SELECT b.rolname, g.rolname FROM pg_roles b, pg_roles g WHERE b.rolname = 'jobs__bulk' AND g.oid <> b.oid AND pg_has_role(b.oid, g.oid, 'MEMBER') AND g.rolcanlogin;");
    check("it is in no login", open.is_empty(), &open, f);

    // A database that is closed today may be opened tomorrow.
    srv.su("postgres", "CREATE DATABASE shut;");
    srv.su("postgres", "ALTER DATABASE shut ALLOW_CONNECTIONS false;");
    let x = steps::add(r.jobs(), &Add { bypass_rls: true, ..login("bulk2") });
    check("a closed database counts too", code(&x) == "cluster_open", &x, f);
    let x = steps::set(r.jobs(), &Set { login: Some(false), timeouts: vec![("lock".into(), Some("2s".into()))], ..set("bulk") });
    check("taking something away is never refused for that", x.is_ok(), &x, f);
    srv.su("postgres", "DROP DATABASE shut;");

    // What a person gave one of them by hand, straight or through another
    // role, with whatever options, never goes on to a third.
    ok(steps::add(r.jobs(), &add("crew")));
    srv.su("postgres", "CREATE ROLE middle NOLOGIN; GRANT pg_read_all_data TO middle; GRANT middle TO jobs__crew WITH INHERIT FALSE, SET FALSE, ADMIN TRUE;");
    let x = steps::join(r.jobs(), &join("door", "crew"));
    check("a group that reaches out takes nobody in", code(&x) == "role_reaches_out" && x.as_ref().unwrap_err().hint.contains("middle"), &x, f);
    srv.su("postgres", "REVOKE middle FROM jobs__crew; GRANT pg_monitor TO jobs__crew; GRANT jobs__bulk TO middle WITH INHERIT FALSE, SET FALSE, ADMIN TRUE;");
    let x = steps::join(r.jobs(), &join("door", "crew"));
    check("also one of Postgres's own, and how to take it out", code(&x) == "role_reaches_out" && x.as_ref().unwrap_err().hint.contains("role leave crew pg_monitor"), &x, f);
    ok(steps::leave(r.jobs(), "crew", "pg_monitor"));
    let x = steps::join(r.jobs(), &join("door", "crew"));
    check("a member with ADMIN alone counts for a role that skips row security", code(&x) == "bypass_alone", &x, f);
    srv.su("postgres", "REVOKE jobs__bulk FROM middle; DROP OWNED BY middle; DROP ROLE middle;");
    ok(steps::join(r.jobs(), &join("door", "crew")));

    // Binding is for a role of the database's own people, never one K2 made
    // for another database.
    ok(steps::add(r.jobs(), &Add { exact_name: Some("app_by".into()), bypass_rls: true, ..login("by") }));
    for role in ["app_by", "jobs__bulk", "jobs__p1"] {
        let x = ops::bind_role(srv, Some("crm"), Some(&r.b.id), role);
        let m = srv.su("postgres", &format!("SELECT count(*) FROM pg_auth_members WHERE roleid = '{role}'::regrole AND member = 'crm_agent'::regrole;"));
        check(&format!("{role} can't be bound to another database"), x.is_err() && m == ["0"], &x, f);
    }
    srv.su("postgres", "CREATE ROLE handmade NOLOGIN BYPASSRLS;");
    let x = ops::bind_role(srv, Some("crm"), Some(&r.b.id), "handmade");
    check("nor one that skips row security", x.is_err(), &x, f);
    let bound: Option<String> = k2_core::db::shared().lock().query_row("SELECT bind_role FROM sql_databases WHERE name = 'crm'", [], |r| r.get(0)).unwrap();
    check("and the record says so", bound.is_none(), &bound, f);
    // One that is bound already stays bound.
    srv.su("postgres", "GRANT handmade TO crm_agent;");
    k2_core::db::shared().lock().execute("UPDATE sql_databases SET bind_role = 'handmade' WHERE name = 'crm'", []).unwrap();
    std::fs::write(k2_core::workspace_dot_dir(std::path::Path::new(&r.b.path)).join("db/migrations/0001_init.sql"), "CREATE TABLE notes (id int);").unwrap();
    let m = ops::migrate_db(srv, &r.secrets, &r.b.id, Some("crm"), &r.b.path, None);
    check("a binding from before is kept through a migrate", m.is_ok(), &m, f);
    // Bound again, it is refused for what it can do, and stays bound.
    let again = ops::bind_role(srv, Some("crm"), Some(&r.b.id), "handmade");
    let m = srv.su("postgres", "SELECT count(*) FROM pg_auth_members WHERE roleid = 'handmade'::regrole AND member = 'crm_agent'::regrole;");
    check("the same bind again is refused, and the binding stays", matches!(&again, Err(e) if e.code() == "bind_role_power") && m == ["1"], (&again, &m), f);
    assert!(fails.is_empty(), "{} check(s) failed:\n{}", fails.len(), fails.join("\n"));
}

/// A secret store in which the first `role` secret waits for something.
struct Slow<'a> {
    inner: &'a dyn SecretStore,
    then: &'a (dyn Fn() + Send + Sync),
    done: AtomicBool,
}

impl SecretStore for Slow<'_> {
    fn store(&self, kind: &str, secret: &str) -> Result<String, String> {
        if kind == "role" && !self.done.swap(true, Ordering::SeqCst) {
            (self.then)();
        }
        self.inner.store(kind, secret)
    }
    fn resolve(&self, sref: &str) -> Result<Option<String>, String> {
        self.inner.resolve(sref)
    }
    fn delete(&self, sref: &str) -> Result<(), String> {
        self.inner.delete(sref)
    }
}

/// Two databases of one workspace that ask for one vault entry: one gets
/// it, and the address in it is that one's.
#[test]
#[ignore = "runs only with REALPG_DBROLES=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_a_vault_entry_belongs_to_one_login() {
    let r = rig(5499, "re7");
    let srv = r.srv;
    let mut fails = Vec::new();
    let f = &mut fails;
    ops::create_database(srv, &r.secrets, &r.a.id, 5, None, Some("second")).unwrap_or_else(|e| panic!("create: {e:?}"));
    let other = std::sync::Mutex::new(None);
    let first = std::thread::scope(|s| {
        let (tx, rx) = std::sync::mpsc::channel();
        let (tx, rx) = (std::sync::Mutex::new(tx), std::sync::Mutex::new(rx));
        let (r, other) = (&r, &other);
        let then = move || {
            let tx = tx.lock().unwrap().clone();
            s.spawn(move || {
                *other.lock().unwrap() = Some(steps::add(r.ask(r.srv, &r.a, "second"), &login("loader")));
                let _ = tx.send(());
            });
            // The other one ends now, or waits until this one has.
            let _ = rx.lock().unwrap().recv_timeout(Duration::from_secs(4));
        };
        let slow = Slow { inner: &r.secrets, then: &then, done: AtomicBool::new(false) };
        steps::add(Ask { secrets: &slow, ..r.jobs() }, &login("loader"))
    });
    let second = other.into_inner().unwrap().expect("the other step ended");
    let won = [&first, &second].iter().filter(|x| x.is_ok()).count();
    check("one of the two gets the entry", won == 1 && [code(&first), code(&second)].contains(&"vault_name_taken".to_string()), (&first, &second), f);
    let (db, role) = if first.is_ok() { ("jobs", "jobs__loader") } else { ("second", "second__loader") };
    let v = crate::host::ensure_standalone_test_vault();
    let at = Selector::user(Scope::workspace(&r.a.id), "LOADER_DATABASE_URL");
    let url = v.resolve(&at, k2_vault::Use::System, &k2_vault::Requester::System("db".into())).map(|x| String::from_utf8_lossy(x.value.expose()).into_owned()).unwrap_or_default();
    check("the address in it is the winner's", url.contains(&format!("//{role}:")) && url.ends_with(&format!("/{db}")), "", f);
    let c = steps::connection(r.ask(srv, &r.a, db), "loader");
    check("and its login works", c.is_ok_and(|c| srv.login(role, c["password"].as_str().unwrap_or_default(), db, "SELECT 1;").is_ok()), "", f);

    // An entry that is gone is said, with what to do.
    let mine = record::role(&r.db_id(db), "loader").unwrap().expect("recorded");
    v.destroy(&at, &Actor::Owner).unwrap_or_else(|e| panic!("destroy: {}", e.hint));
    let gone = password::current(&r.a.id, &mine);
    check("a destroyed entry has no password", gone.as_ref().is_err_and(|e| e.code == "no_password" && e.hint.contains("db role password loader")), &gone, f);
    let c = steps::reference(r.ask(srv, &r.a, db), "loader");
    check("nor its reference", code(&c) == "no_password", &c, f);
    assert!(fails.is_empty(), "{} check(s) failed:\n{}", fails.len(), fails.join("\n"));
}

/// A role whose making was cut off counts for everything that asks which
/// logins a database has, and a handover waits for a running change.
#[test]
#[ignore = "runs only with REALPG_DBROLES=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_an_unsettled_role_counts_and_a_handover_waits() {
    let r = rig(5500, "re8");
    let srv = r.srv;
    let mut fails = Vec::new();
    let f = &mut fails;
    let flaky = Flaky { srv, mode: AtomicU32::new(DIED_AFTER) };
    steps::add(r.ask(&flaky, &r.a, "jobs"), &Add { bypass_rls: true, ..login("cut") }).expect_err("lost");
    check("it counts as a login", super::recorded_logins(&record::id_of("jobs")).unwrap() == ["cut"], super::recorded_logins(&record::id_of("jobs")), f);
    check("and keeps the database on its major", super::move_stoppers(&record::id_of("jobs")).unwrap() == ["cut"], super::move_stoppers(&record::id_of("jobs")), f);
    let h = ops::rotate_database_for_handover(srv, &r.db_id("jobs"));
    check("so the database doesn't change hands", h.is_err(), &h, f);
    let _ = settle::at_start(srv, &r.secrets);
    ok(steps::drop(r.jobs(), "cut", true, false));
    let h = std::thread::scope(|s| {
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let (go, wait) = std::sync::mpsc::channel::<()>();
        s.spawn(move || {
            let _b = crate::switch::DbBusy::take("jobs").expect("the lock");
            tx.send(()).unwrap();
            let _ = wait.recv();
        });
        rx.recv().unwrap();
        let h = ops::rotate_database_for_handover(srv, &r.db_id("jobs"));
        go.send(()).unwrap();
        h
    });
    check("a handover during another change is refused", h.as_ref().is_err_and(|e| e.contains("another change to jobs is running")), &h, f);
    check("and goes through after it", ops::rotate_database_for_handover(srv, &r.db_id("jobs")).is_ok(), "", f);

    // Two live databases of one name: only the one K2 works on counts.
    let twin = uuid::Uuid::new_v4().to_string();
    {
        let h = k2_core::db::shared();
        let c = h.lock();
        c.execute(
            "INSERT INTO sql_databases (id, project_id, name, status, created_at) SELECT ?1, ?2, name, status, created_at - 100 FROM sql_databases WHERE name = 'jobs' AND status = 'active'",
            rusqlite::params![twin, r.b.id],
        )
        .unwrap();
    }
    ok(steps::add(r.jobs(), &add("marker")));
    record::insert(&Role { id: uuid::Uuid::new_v4().to_string(), database_id: twin, name: "other".into(), set_principal: true, owner: true, ..r.role("marker") }).unwrap();
    let names: Vec<String> = record::roles(&record::id_of("jobs")).unwrap().into_iter().map(|x| x.name).collect();
    check("the roles of one database, not of both", names == ["marker"], &names, f);
    assert!(fails.is_empty(), "{} check(s) failed:\n{}", fails.len(), fails.join("\n"));
}

/// Taking an App's access away never runs beside another change: a person is
/// told, and an uninstall is done as soon as the database is free.
#[test]
#[ignore = "runs only with REALPG_DBROLES=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_an_app_s_access_is_taken_away_in_its_turn() {
    let r = rig(5501, "re9");
    let srv = r.srv;
    let mut fails = Vec::new();
    let f = &mut fails;
    let (shop, shop_login) = r.connect_app(&r.a, "shop", "jobs", 1);
    let (desk, desk_login) = r.connect_app(&r.a, "desk", "jobs", 1);
    let can = |login: &str| srv.su("postgres", &format!("SELECT rolcanlogin FROM pg_roles WHERE rolname = '{login}';")) == ["t"];
    let gone = |app: &str| {
        k2_core::db::shared().lock().execute("DELETE FROM app_db_connections WHERE app_id = ?1", [app]).unwrap();
    };
    let while_held = std::thread::scope(|s| {
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let (go, wait) = std::sync::mpsc::channel::<()>();
        s.spawn(move || {
            let _b = crate::switch::DbBusy::take("jobs").expect("the lock");
            tx.send(()).unwrap();
            let _ = wait.recv();
        });
        rx.recv().unwrap();
        let asked = ops::revoke_app_roles(srv, None, "jobs", &shop, std::slice::from_ref(&shop_login), true, false);
        gone("desk");
        let later = ops::revoke_app_roles_for_good(srv, "desk", None, "jobs", &desk, std::slice::from_ref(&desk_login), "jobs_agent");
        let _ = settle::left_over(srv, &r.secrets);
        let both = can(&shop_login) && can(&desk_login);
        go.send(()).unwrap();
        (asked, later, both)
    });
    check("a person is told that another change runs", while_held.0.as_ref().is_err_and(|e| e.code() == "busy"), &while_held, f);
    check("an uninstall is written down, and nothing is done beside the change", matches!(while_held.1, Ok(false)) && while_held.2, &while_held, f);
    let lines = settle::left_over(srv, &r.secrets);
    check("it is done when the database is free", !can(&desk_login) && can(&shop_login) && lines.len() == 1 && record::open_steps().unwrap().is_empty(), &lines, f);
    let m = srv.su("postgres", &format!("SELECT count(*) FROM pg_auth_members WHERE member = '{desk}'::regrole;"));
    check("its group has nothing left", m == ["0"], &m, f);

    // Connected again before its turn came: what it uses now stays.
    let held = std::thread::scope(|s| {
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let (go, wait) = std::sync::mpsc::channel::<()>();
        s.spawn(move || {
            let _b = crate::switch::DbBusy::take("jobs").expect("the lock");
            tx.send(()).unwrap();
            let _ = wait.recv();
        });
        rx.recv().unwrap();
        let later = ops::revoke_app_roles_for_good(srv, "shop", None, "jobs", &shop, std::slice::from_ref(&shop_login), "jobs_agent");
        go.send(()).unwrap();
        later
    });
    let (_, new_login) = r.connect_app(&r.a, "shop", "jobs", 2);
    let _ = settle::left_over(srv, &r.secrets);
    let works = srv.login(&new_login, "app-pass-0001", "jobs", "SELECT count(*) FROM pg_auth_members WHERE member = 'jobs_app_shop'::regrole;");
    let came_back = works.as_deref() == Ok(&["1".to_string()]);
    // While the database is copied live, its access ends here at once, and
    // once more where the database is then.
    let run = |state: &str| {
        k2_core::db::shared()
            .lock()
            .execute(
                "INSERT INTO sql_dual_runs (id, database_id, db, from_major, to_major, state, started_at) VALUES ('run1', ?1, 'jobs', 16, 17, ?2, 1) ON CONFLICT (id) DO UPDATE SET state = excluded.state",
                rusqlite::params![r.db_id("jobs"), state],
            )
            .unwrap();
    };
    run("streaming");
    gone("shop");
    let copied = ops::revoke_app_roles_for_good(srv, "shop", None, "jobs", &shop, std::slice::from_ref(&new_login), "jobs_agent");
    let off = !can(&new_login);
    let during = settle::left_over(srv, &r.secrets);
    srv.su("postgres", &format!("ALTER ROLE {new_login} LOGIN;"));
    run("switched");
    let after = settle::left_over(srv, &r.secrets);
    check("during a live copy it ends here, and again after the switch", matches!(copied, Ok(false)) && off && during.is_empty() && after.len() == 1 && !can(&new_login), (&copied, off, &during, &after), f);
    check("an App that came back keeps its new login and its rights, and loses the old one", matches!(held, Ok(false)) && came_back && !can(&shop_login), &works, f);
    assert!(fails.is_empty(), "{} check(s) failed:\n{}", fails.len(), fails.join("\n"));
}
