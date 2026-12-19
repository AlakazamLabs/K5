//! What is left behind, on a real Postgres: steps that were cut off, roles,
//! Apps and databases that share a name, a server that doesn't answer.
//!
//! `#[ignore]`: run like [`super::real_pg`], by
//! `bash scripts/test/db-role-drills.sh aftermath` (Postgres 16 and 17).

use super::real_pg::{add, code, join, login, ok, rig, set, Flaky, Rig, DIED_BEFORE, FINE};
use super::record;
use super::rights::Want;
use super::steps::{self, Add, Ask, Set};
use super::settle;
use crate::ops;
use crate::secrets::SecretStore;
use crate::test_pg::check;
use k2_vault::{Actor, Scope, SecretStatus, SecretStore as _, Selector};
use serde_json::Value;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

fn want(read: &str, write: &str, none: &str) -> Want {
    Want::of(read, write, none).unwrap()
}

/// The last step of a role in the history.
fn last(r: &Rig, role: &str) -> Value {
    record::history(&r.db_id("jobs"), 500).unwrap().into_iter().find(|s| s["role"] == role).unwrap_or_default()
}

/// Does something when a login's verifier is put away: after the look at the
/// vault, before its new value.
struct AtVerifier<'a> {
    inner: &'a dyn SecretStore,
    then: &'a (dyn Fn() + Send + Sync),
    done: AtomicBool,
}

impl SecretStore for AtVerifier<'_> {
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

/// Later tables of the owner role are given only while that role is the
/// recorded one.
#[test]
#[ignore = "runs only with REALPG_DBROLES=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_the_owner_role_behind_later_tables_is_checked_too() {
    let r = rig(5511, "ra1");
    let srv = r.srv;
    let mut fails = Vec::new();
    let f = &mut fails;
    ok(steps::add(r.jobs(), &Add { owner: true, exact_name: Some("app_own".into()), ..add("owner") }));
    ok(steps::add(r.jobs(), &login("reader")));
    srv.su("jobs", "DROP OWNED BY app_own; DROP ROLE app_own; CREATE ROLE app_own NOLOGIN; COMMENT ON ROLE app_own IS 'k2:dbrole:another';");
    let x = steps::set(r.jobs(), &Set { tables: want("all", "", ""), ..set("reader") });
    check("set: refused, and the role is named", code(&x) == "not_the_same" && x.as_ref().unwrap_err().hint.contains("app_own"), &x, f);
    let x = steps::add(r.jobs(), &Add { tables: want("", "all", ""), ..login("writer") });
    check("add: the same", code(&x) == "not_the_same", &x, f);
    let acl = srv.su("jobs", "SELECT count(*) FROM pg_default_acl WHERE defaclrole = 'app_own'::regrole;");
    check("the other role's later tables are as they were", acl == ["0"], &acl, f);
    assert!(fails.is_empty(), "{} check(s) failed:\n{}", fails.len(), fails.join("\n"));
}

/// An uninstalled App's rights go, whoever installs an App of that name
/// afterwards and with whatever rights.
#[test]
#[ignore = "runs only with REALPG_DBROLES=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_an_app_of_the_same_name_keeps_only_its_own_rights() {
    let r = rig(5512, "ra2");
    let srv = r.srv;
    let mut fails = Vec::new();
    let f = &mut fails;
    let (group, old_login) = r.connect_app(&r.a, "shop", "jobs", 1);
    let held = std::thread::scope(|s| {
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let (go, wait) = std::sync::mpsc::channel::<()>();
        s.spawn(move || {
            let _b = crate::switch::DbBusy::take("jobs").expect("the lock");
            tx.send(()).unwrap();
            let _ = wait.recv();
        });
        rx.recv().unwrap();
        k2_core::db::shared().lock().execute_batch("DELETE FROM app_db_connections; DELETE FROM apps;").unwrap();
        let later = ops::revoke_app_roles_for_good(srv, "shop", None, "jobs", &group, std::slice::from_ref(&old_login), "jobs_agent");
        go.send(()).unwrap();
        later
    });
    check("the old App's access waits for its turn", matches!(held, Ok(false)), &held, f);
    // Another workspace, which may only read the database, installs its own.
    ops::grant_access(srv, &r.secrets, None, "jobs", &r.b.id, "read", false, &[]).unwrap_or_else(|e| panic!("share: {e:?}"));
    let (same, new_login) = r.connect_app(&r.b, "shop", "jobs", 2);
    let from = ops::app_db_target(&r.b.id, "jobs").unwrap().inherit_from;
    check("it has the same group", same == group && from != "jobs_agent", &from, f);
    let _ = settle::left_over(srv, &r.secrets);
    let of = |role: &str| srv.su("postgres", &format!("SELECT pg_has_role('{group}', '{role}', 'MEMBER');"));
    check("the old App's rights are gone from it", of("jobs_agent") == ["f"], of("jobs_agent"), f);
    check("its own are there", of(&from) == ["t"], of(&from), f);
    let works = srv.login(&new_login, "app-pass-0001", "jobs", "SELECT 1;");
    check("and it still logs in", works.is_ok(), &works, f);
    assert!(fails.is_empty(), "{} check(s) failed:\n{}", fails.len(), fails.join("\n"));
}

/// A step that was cut off and names a table that is gone since is closed,
/// with the table's name, and the role goes on.
#[test]
#[ignore = "runs only with REALPG_DBROLES=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_a_table_that_is_gone_doesn_t_keep_a_step_open() {
    let r = rig(5513, "ra3");
    let srv = r.srv;
    let mut fails = Vec::new();
    let f = &mut fails;
    ok(steps::add(r.jobs(), &login("loader")));
    let flaky = Flaky { srv, mode: AtomicU32::new(FINE) };
    for (n, gone) in ["DROP TABLE public.gone;", "DROP TABLE public.gone; CREATE TABLE public.gone (id int);"].iter().enumerate() {
        srv.su("jobs", "DROP TABLE IF EXISTS public.gone; CREATE TABLE public.gone (id int); ALTER TABLE public.gone OWNER TO jobs_migrator;");
        flaky.mode.store(DIED_BEFORE, Ordering::SeqCst);
        steps::set(r.ask(&flaky, &r.a, "jobs"), &Set { tables: want("gone", "", ""), ..set("loader") }).expect_err("cut off");
        flaky.mode.store(FINE, Ordering::SeqCst);
        srv.su("jobs", gone);
        let next = steps::set(r.jobs(), &Set { connections: Some(3 + n as u32), ..set("loader") });
        check(&format!("{n}: the next step goes through"), next.is_ok(), &next, f);
        let h = record::history(&r.db_id("jobs"), 500).unwrap();
        let cut = h.iter().find(|s| s["detail"]["tables"]["read"] == serde_json::json!(["gone"])).cloned().unwrap_or_default();
        check(&format!("{n}: the step that was cut off is failed, and says which table"), cut["outcome"] == "failed" && cut["changes"].to_string().contains("gone"), &cut, f);
    }
    check("the role can be used and dropped", steps::connection(r.jobs(), "loader").is_ok() && steps::drop(r.jobs(), "loader", true, false).is_ok(), "", f);
    assert!(fails.is_empty(), "{} check(s) failed:\n{}", fails.len(), fails.join("\n"));
}

/// A new password that was never made is never called done, and the old one
/// isn't set again.
#[test]
#[ignore = "runs only with REALPG_DBROLES=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_a_rotation_cut_off_before_its_password_is_failed() {
    let r = rig(5514, "ra4");
    let srv = r.srv;
    let mut fails = Vec::new();
    let f = &mut fails;
    ok(steps::add(r.jobs(), &login("loader")));
    let old = r.pw("loader");
    let verifier = || srv.su("postgres", "SELECT md5(rolpassword) FROM pg_authid WHERE rolname = 'jobs__loader';");
    // The daemon dies between writing the step down and making the password.
    let stop = || panic!("the daemon died here");
    let dies = AtVerifier { inner: &r.secrets, then: &stop, done: AtomicBool::new(false) };
    let died = std::thread::scope(|s| s.spawn(|| steps::new_password(Ask { secrets: &dies, ..r.jobs() }, "loader")).join().is_err());
    check("it was cut off", died && record::open_steps().unwrap().len() == 1, "", f);
    let before = verifier();
    let lines = settle::at_start(srv, &r.secrets);
    let h = last(&r, "loader");
    check("the step is failed, not done", h["operation"] == "role.password" && h["outcome"] == "failed", (&h, &lines), f);
    check("the old password isn't set again", verifier() == before && r.pw("loader") == old, "", f);
    check("the history says to run it once more", h["changes"].to_string().contains("role password loader"), &h["changes"], f);
    // The same, and the next step of the database tells.
    let dies = AtVerifier { inner: &r.secrets, then: &stop, done: AtomicBool::new(false) };
    let _ = std::thread::scope(|s| s.spawn(|| steps::new_password(Ask { secrets: &dies, ..r.jobs() }, "loader")).join());
    let v = ok(steps::add(r.jobs(), &add("marker")));
    check("the next answer says so too", v["lines"].to_string().contains("role password loader"), &v["lines"], f);
    let v = ok(steps::new_password(r.jobs(), "loader"));
    check("run once more, it is new and works", r.pw("loader") != old && r.as_login("loader", "jobs", "SELECT 1;").is_ok(), &v, f);
    // Cut off after the vault had it, the new one counts on both sides.
    let had = r.pw("loader");
    let flaky = Flaky { srv, mode: AtomicU32::new(DIED_BEFORE) };
    steps::new_password(r.ask(&flaky, &r.a, "jobs"), "loader").expect_err("cut off");
    let _ = settle::at_start(srv, &r.secrets);
    check("one the vault had already is set, and done", r.pw("loader") != had && r.as_login("loader", "jobs", "SELECT 1;").is_ok() && last(&r, "loader")["outcome"] == "done", last(&r, "loader"), f);
    assert!(fails.is_empty(), "{} check(s) failed:\n{}", fails.len(), fails.join("\n"));
}

/// Two live databases of one name, on clusters of their own: each is known
/// by its id.
#[test]
#[ignore = "runs only with REALPG_DBROLES=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_databases_of_one_name_are_told_apart() {
    let r = rig(5515, "ra5");
    let srv = r.srv;
    let mut fails = Vec::new();
    let f = &mut fails;
    let ours = r.db_id("jobs");
    ok(steps::add(r.jobs(), &Add { bypass_rls: true, ..login("loader") }));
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
    let ask = || Ask { db: Some(&ours), ..r.jobs() };
    let x = steps::set(ask(), &Set { connections: Some(4), ..set("loader") });
    check("a step works on its own database's cluster", x.is_ok(), &x, f);
    check("its login counts for it, not for the other", super::recorded_logins(&ours).unwrap() == ["loader"] && super::recorded_logins(&twin).unwrap().is_empty(), super::recorded_logins(&ours), f);
    check("so does what keeps it on its major", super::move_stoppers(&ours).unwrap() == ["loader"] && super::move_stoppers(&twin).unwrap().is_empty(), super::move_stoppers(&ours), f);
    let c = steps::connection(ask(), "loader");
    // The other one's cluster has port 1.
    check("its address is its own cluster's, not the other one's", c.as_ref().is_ok_and(|c| c["port"] != 1 && c["dsn"].as_str().is_some_and(|d| !d.contains(":1/"))), &c, f);
    let lines = ops::seal_existing_databases(srv);
    check("the setup at a start reaches ours", lines.iter().any(|l| l == "jobs: sealed"), &lines, f);
    let roles = record::platform(&twin).unwrap();
    check("and writes nothing of ours down for the other", roles.is_empty(), &roles, f);
    assert!(fails.is_empty(), "{} check(s) failed:\n{}", fails.len(), fails.join("\n"));
}

/// The setup at a start never waits for a database that doesn't answer.
#[test]
#[ignore = "runs only with REALPG_DBROLES=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_the_setup_at_a_start_waits_for_nobody() {
    let r = rig(5516, "ra6");
    let srv = r.srv;
    let mut fails = Vec::new();
    let f = &mut fails;
    // Someone holds what the setup has to change, for half a minute.
    let holder = std::thread::spawn(move || {
        srv.script("postgres", "jobs", "BEGIN; ALTER FUNCTION k2.skin_uid() COST 50; SELECT pg_sleep(35); ROLLBACK;")
    });
    let until = Instant::now() + Duration::from_secs(10);
    while srv.su("postgres", "SELECT count(*) FROM pg_stat_activity WHERE query LIKE '%pg_sleep(35)%' AND state = 'active' AND pid <> pg_backend_pid();") == ["0"] && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
    }
    let t0 = Instant::now();
    let lines = ops::seal_existing_databases(srv);
    let took = t0.elapsed();
    check("it goes on after a few seconds", took < Duration::from_secs(20), took, f);
    check("it says that one is done later, and does the others", lines.iter().any(|l| l.starts_with("jobs: not sealed")) && lines.iter().any(|l| l == "crm: sealed"), &lines, f);
    check("the database is free meanwhile", crate::switch::DbBusy::take("jobs").is_ok(), "", f);
    let _ = holder.join();
    assert!(fails.is_empty(), "{} check(s) failed:\n{}", fails.len(), fails.join("\n"));
}

/// Smaller edges: a person's vault entry, a role that only has the name, a
/// group somebody made more of, rights by schema, a bind through a group.
#[test]
#[ignore = "runs only with REALPG_DBROLES=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_what_others_made_stays_theirs() {
    let r = rig(5517, "ra7");
    let srv = r.srv;
    let mut fails = Vec::new();
    let f = &mut fails;

    // A person makes an entry of the name in the moment before K2 does.
    let v = crate::host::ensure_standalone_test_vault();
    let at = Selector::user(Scope::workspace(&r.a.id), "LOADER_DATABASE_URL");
    let mine = || {
        let mut put = k2_vault::PutRequest::new(k2_vault::Namespace::User, Scope::workspace(&r.a.id), "LOADER_DATABASE_URL", k2_vault::Kind::Dsn);
        put.origin = "person".into();
        v.put(put, k2_vault::SecretBytes::from_slice(b"postgres://me:mine@10.0.0.9:5432/mine"), &Actor::Owner).unwrap_or_else(|e| panic!("put: {}", e.hint));
    };
    let between = AtVerifier { inner: &r.secrets, then: &mine, done: AtomicBool::new(false) };
    let x = steps::add(Ask { secrets: &between, ..r.jobs() }, &login("loader"));
    let now = v.resolve(&at, k2_vault::Use::System, &k2_vault::Requester::System("db".into())).map(|x| String::from_utf8_lossy(x.value.expose()).into_owned()).unwrap_or_default();
    check("the person's value stays, and is on", now == "postgres://me:mine@10.0.0.9:5432/mine" && v.meta(&at, &Actor::Owner).is_ok_and(|m| m.status == SecretStatus::Active), x.is_ok(), f);
    check("the step didn't happen", x.is_err() && record::role(&r.db_id("jobs"), "loader").unwrap().is_none(), &x, f);

    // A role that has only the name of a recorded one doesn't stop others.
    ok(steps::add(r.jobs(), &Add { exact_name: Some("app_stale".into()), ..add("stale") }));
    srv.su("jobs", "DROP OWNED BY app_stale; DROP ROLE app_stale; CREATE ROLE app_stale NOLOGIN BYPASSRLS; GRANT CONNECT ON DATABASE crm TO app_stale;");
    for n in ["one", "two"] {
        ok(steps::add(r.jobs(), &add(n)));
    }
    let x = steps::join(r.jobs(), &join("one", "two"));
    check("a step about other roles goes through", x.is_ok(), &x, f);

    // A group somebody gave an attribute that reaches past the database.
    ok(steps::add(r.jobs(), &add("crew")));
    srv.su("postgres", "ALTER ROLE jobs__crew CREATEROLE;");
    let x = steps::join(r.jobs(), &join("one", "crew"));
    check("such a group takes nobody in", code(&x) == "role_reaches_out", &x, f);
    srv.su("postgres", "ALTER ROLE jobs__crew NOCREATEROLE;");

    // Rights on later tables in one schema, given by hand, are no more than
    // what is asked for now.
    ok(steps::add(r.jobs(), &login("rep")));
    srv.su(
        "jobs",
        "SET ROLE jobs_migrator; CREATE SCHEMA app; ALTER DEFAULT PRIVILEGES IN SCHEMA app GRANT INSERT, UPDATE ON TABLES TO jobs__rep; CREATE TABLE public.kept (id int); CREATE TABLE public.given (id int); \
         GRANT SELECT ON public.given TO jobs__rep WITH GRANT OPTION;",
    );
    ok(steps::set(r.jobs(), &Set { tables: want("all", "", ""), ..set("rep") }));
    srv.su("jobs", "SET ROLE jobs_migrator; CREATE TABLE app.later (id int);");
    let may = srv.su("jobs", "SELECT has_table_privilege('jobs__rep', 'app.later', 'SELECT'), has_table_privilege('jobs__rep', 'app.later', 'INSERT'), has_table_privilege('jobs__rep', 'public.given', 'SELECT WITH GRANT OPTION');");
    check("reading all means reading, also later and by schema", may == ["t|f|f"], &may, f);

    // A bind, through a group.
    srv.su("postgres", "CREATE ROLE inner_bypass NOLOGIN BYPASSRLS; CREATE ROLE outer_plain NOLOGIN; GRANT inner_bypass TO outer_plain; GRANT jobs__two TO outer_plain WITH ADMIN TRUE;");
    let x = ops::bind_role(srv, Some("crm"), Some(&r.b.id), "outer_plain");
    let m = srv.su("postgres", "SELECT count(*) FROM pg_auth_members WHERE roleid = 'outer_plain'::regrole;");
    check("a role is judged by all it is in", x.is_err() && m == ["0"], &x, f);
    let x = ops::bind_role(srv, Some("crm"), Some(&r.b.id), "harmless");
    check("a new one is bound", x.is_ok(), &x, f);
    assert!(fails.is_empty(), "{} check(s) failed:\n{}", fails.len(), fails.join("\n"));
}
