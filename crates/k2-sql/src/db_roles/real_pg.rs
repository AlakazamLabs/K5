//! The roles of a database end to end, on a real Postgres: two workspaces
//! with a database each on one cluster, K2's own create, migrate, restore,
//! App-role and boot paths, and every role step through the code an agent's
//! call reaches.
//!
//! `#[ignore]`: these run only where REALPG_DBROLES=1 is set, with a Postgres
//! server's binaries (`REALPG_BIN`), on a Linux compute node. The server is
//! the test's own and is set to log everything.
//!
//! Run: `bash scripts/test/db-role-drills.sh roles` (Postgres 16 and 17).

use super::pg_rules_real_pg::LOG_EVERYTHING;
use super::record::{self, Role};
use super::rights::Want;
use super::steps::{self, Add, Ask, Join, Set};
use super::{list, password, settle, sql, StepError};
use crate::host::{with_test_principal, HookPrincipal};
use crate::ops::{self, OpsError};
use crate::secrets::FileSecretStore;
use crate::sysops::SystemOps;
use crate::test_pg::{check, Server, Stop};
use k2_vault::{Actor, Consumer, Delivery, GrantRequest, Scope, SecretStatus, SecretStore as _, Selector};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU32, Ordering};

pub(super) struct Ws {
    pub(super) id: String,
    pub(super) path: String,
}

pub(super) struct Rig {
    pub(super) srv: &'static Server,
    _stop: Stop,
    pub(super) secrets: FileSecretStore,
    pub(super) a: Ws,
    pub(super) b: Ws,
    _home: k2_core::test_env::TempHome,
    _g: k2_core::test_env::SerialGuard,
}

pub(super) fn workspace(name: &str) -> Ws {
    let id = uuid::Uuid::new_v4().to_string();
    let dir = std::env::temp_dir().join(format!("k2-dbroles-{name}-{}", &id[..8]));
    std::fs::create_dir_all(k2_core::workspace_dot_dir(&dir).join("db/migrations")).unwrap();
    let path = dir.to_string_lossy().into_owned();
    k2_core::db::shared()
        .lock()
        .execute("INSERT INTO projects (id, name, path, handle, db_agent_access) VALUES (?1, ?2, ?3, ?4, 'write')", rusqlite::params![id, name, path, format!("{name}-{}", &id[..8])])
        .unwrap();
    Ws { id, path }
}

pub(super) fn rig(port: u16, tag: &str) -> Rig {
    assert_eq!(std::env::var("REALPG_DBROLES").as_deref(), Ok("1"), "REALPG_DBROLES=1 marks the throwaway job");
    // In the compute job's own range of ports, when it has one.
    let port = k2_core::test_env::job_port(port);
    let (srv, stop) = Server::start_with(port, tag, LOG_EVERYTHING);
    eprintln!("Postgres {}", srv.major());
    let home = k2_core::test_env::TempHome::new();
    let g = crate::sql_server_test_lock();
    k2_core::db::init_for_tests();
    let _ = crate::host::ensure_standalone_test_vault();
    {
        let h = k2_core::db::shared();
        let c = h.lock();
        for t in [
            "sql_grants", "sql_server", "sql_clusters", "sql_databases", "db_roles", "db_role_members", "db_app_timeouts", "db_platform_roles", "db_admin_steps",
            "app_db_connections", "app_compat", "apps", "jobs",
        ] {
            c.execute(&format!("DELETE FROM {t}"), []).unwrap();
        }
        c.execute("INSERT INTO sql_server (id, status, installed_major, listen, updated_at) VALUES (1, 'running', ?1, 'localhost', 1)", [srv.major() as i64]).unwrap();
    }
    srv.su("postgres", "CREATE EXTENSION pg_stat_statements;");
    let r = Rig { srv, _stop: stop, secrets: FileSecretStore::default(), a: workspace("alpha"), b: workspace("beta"), _home: home, _g: g };
    for (ws, db) in [(&r.a, "jobs"), (&r.b, "crm")] {
        ops::create_database(srv, &r.secrets, &ws.id, 5, None, Some(db)).unwrap_or_else(|e| panic!("create {db}: {e:?}"));
    }
    r
}

impl Rig {
    pub(super) fn ask<'a>(&'a self, ops: &'a dyn SystemOps, ws: &'a Ws, db: &'a str) -> Ask<'a> {
        Ask { ops, secrets: &self.secrets, project_id: &ws.id, path: &ws.path, db: Some(db), test: false, dry_run: false }
    }
    pub(super) fn jobs(&self) -> Ask<'_> {
        self.ask(self.srv, &self.a, "jobs")
    }
    fn crm(&self) -> Ask<'_> {
        self.ask(self.srv, &self.b, "crm")
    }
    pub(super) fn role(&self, name: &str) -> Role {
        record::role(&self.db_id("jobs"), name).unwrap().unwrap_or_else(|| panic!("no record of {name}"))
    }
    pub(super) fn db_id(&self, db: &str) -> String {
        k2_core::db::shared().lock().query_row("SELECT id FROM sql_databases WHERE name = ?1 AND status <> 'dropped'", [db], |r| r.get(0)).unwrap()
    }
    /// The password of `jobs`' role as `db run --role` would read it.
    pub(super) fn pw(&self, name: &str) -> String {
        password::current(&self.a.id, &self.role(name)).unwrap_or_else(|e| panic!("{name}: {e:?}"))
    }
    /// SQL as a login of `jobs`, over TCP with its password from the vault.
    pub(super) fn as_login(&self, name: &str, db: &str, sql: &str) -> Result<Vec<String>, String> {
        self.srv.login(&self.role(name).pg_role, &self.pw(name), db, sql)
    }
    pub(super) fn vault_status(&self, ws: &Ws, entry: &str) -> Option<SecretStatus> {
        crate::host::ensure_standalone_test_vault().meta(&Selector::user(Scope::workspace(&ws.id), entry), &Actor::Owner).ok().map(|m| m.status)
    }
    /// An App of `ws` connected to `db` as the daemon does it: its roles,
    /// then its row, then the list of K2's own roles.
    pub(super) fn connect_app(&self, ws: &Ws, app: &str, db: &str, generation: u32) -> (String, String) {
        let group = format!("{db}_app_{}", app.replace('-', "_"));
        let login = format!("{group}__g{generation}");
        let target = ops::app_db_target(&ws.id, db).unwrap_or_else(|e| panic!("target {db}: {e:?}"));
        ops::provision_app_roles(self.srv, &target, &group, &login, "app-pass-0001").unwrap_or_else(|e| panic!("provision {app}: {e:?}"));
        {
            let h = k2_core::db::shared();
            let c = h.lock();
            c.execute(
                "INSERT INTO apps (app_id, service_id, owner_workspace, state, created_by, created_at, updated_at) VALUES (?1, ?2, ?3, 'running', 'x', 1, 1) ON CONFLICT DO NOTHING",
                rusqlite::params![app, format!("svc-{app}"), ws.id],
            )
            .unwrap();
            c.execute(
                "INSERT INTO app_db_connections (app_id, as_name, database_id, database_name, database_project, group_role, login_role, generation, inherit_from, created_by, created_at) \
                 VALUES (?1, 'DATABASE_URL', ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'x', 1) \
                 ON CONFLICT (app_id, as_name, env) DO UPDATE SET login_role = excluded.login_role, generation = excluded.generation",
                rusqlite::params![app, target.id, db, target.project_id, group, login, generation as i64, target.inherit_from],
            )
            .unwrap();
        }
        super::platform::refresh_id(self.srv, &record::id_of(db));
        (group, login)
    }
}

pub(super) fn code(r: &Result<Value, StepError>) -> String {
    r.as_ref().err().map(|e| e.code.to_string()).unwrap_or_else(|| "ok".into())
}

pub(super) fn add(name: &str) -> Add {
    Add { name: name.into(), ..Add::default() }
}

pub(super) fn login(name: &str) -> Add {
    Add { login: true, ..add(name) }
}

pub(super) fn set(name: &str) -> Set {
    Set { name: name.into(), ..Set::default() }
}

/// `role join <member> <group>`.
pub(super) fn join(member: &str, group: &str) -> Join {
    Join { role: group.into(), member: member.into(), inherit: true, can_set: true }
}

pub(super) fn ok(r: Result<Value, StepError>) -> Value {
    r.unwrap_or_else(|e| panic!("{e:?}"))
}

/// Each row of what a step may do and what it refuses, beside another
/// workspace's database on the same cluster.
#[test]
#[ignore = "runs only with REALPG_DBROLES=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_each_role_step_and_each_refusal() {
    let r = rig(5485, "rd1");
    let srv = r.srv;
    let mut fails = Vec::new();
    let f = &mut fails;
    let attrs = |role: &str| srv.su("postgres", &format!("SELECT rolcanlogin, rolbypassrls, rolinherit, rolsuper, rolcreaterole, rolcreatedb, rolreplication, rolconnlimit FROM pg_roles WHERE rolname = '{role}';"));
    srv.su("jobs", "CREATE SCHEMA app AUTHORIZATION jobs_migrator; GRANT USAGE ON SCHEMA app TO PUBLIC; CREATE TABLE app.orders (id int, who text); \
        INSERT INTO app.orders VALUES (1, 'a'), (2, 'b'); ALTER TABLE app.orders OWNER TO jobs_migrator; ALTER TABLE app.orders ENABLE ROW LEVEL SECURITY; ALTER TABLE app.orders FORCE ROW LEVEL SECURITY;");

    // A plain role.
    let v = ok(steps::add(r.jobs(), &add("marker")));
    check("a plain role can't log in and may nothing", attrs("jobs__marker") == ["f|f|t|f|f|f|f|-1"], attrs("jobs__marker"), f);
    let lines = v["lines"].to_string();
    check("the answer says the real name, and how to choose one", v["realName"] == "jobs__marker" && lines.contains("In SQL its name is jobs__marker"), &v, f);
    check("the answer shows the change", v["changes"].to_string().contains("+ role jobs__marker: can't log in"), &v, f);
    check("the same name again is refused", code(&steps::add(r.jobs(), &add("marker"))) == "role_exists", "", f);

    // A login.
    let v = ok(steps::add(r.jobs(), &login("loader")));
    let pw = r.pw("loader");
    check("a login has its limit and nothing else", attrs("jobs__loader") == ["t|f|t|f|f|f|f|10"], attrs("jobs__loader"), f);
    check("no answer holds the password", !v.to_string().contains(&pw) && !v.to_string().contains("SCRAM"), &v, f);
    check("its URL is in the vault under its name", v["vault"] == "LOADER_DATABASE_URL" && r.vault_status(&r.a, "LOADER_DATABASE_URL") == Some(SecretStatus::Active), &v, f);
    let meta = crate::host::ensure_standalone_test_vault().meta(&Selector::user(Scope::workspace(&r.a.id), "LOADER_DATABASE_URL"), &Actor::Owner).unwrap();
    check("no session gets the URL by itself", meta.default_delivery == Delivery::None && meta.delivery_ceiling == Delivery::Env, &meta, f);
    let who = r.as_login("loader", "jobs", "SELECT session_user;");
    check("it logs in", who.as_deref() == Ok(&["jobs__loader".to_string()]), &who, f);
    let out = r.as_login("loader", "crm", "SELECT 1;");
    check("it can't enter the other workspace's database", out.as_ref().is_err_and(|e| e.contains("permission denied for database")), &out, f);
    let conn = ok(steps::connection(r.jobs(), "loader"));
    check("db run gets a connection that works", conn["password"] == pw.as_str() && conn["user"] == "jobs__loader", "", f);
    check("a role that can't log in has none", code(&steps::connection(r.jobs(), "marker")) == "no_login", "", f);
    check("connections above the limit are refused", code(&steps::add(r.jobs(), &Add { connections: Some(21), ..login("many") })) == "usage", "", f);

    // The vault name.
    let v_ = crate::host::ensure_standalone_test_vault();
    let mut put = k2_vault::PutRequest::new(k2_vault::Namespace::User, Scope::workspace(&r.a.id), "MINE", k2_vault::Kind::Dsn);
    put.origin = "person".into();
    v_.put(put, k2_vault::SecretBytes::from_slice(b"x"), &Actor::Owner).unwrap();
    let taken = steps::add(r.jobs(), &Add { vault: Some("MINE".into()), ..login("other") });
    check("a vault entry of someone else's is never overwritten", code(&taken) == "vault_name_taken" && record::role(&r.db_id("jobs"), "other").unwrap().is_none(), code(&taken), f);

    // Skipping row security.
    ok(steps::add(r.jobs(), &Add { bypass_rls: true, ..login("bulk") }));
    srv.su("jobs", "GRANT SELECT, INSERT ON app.orders TO jobs__bulk, jobs__loader;");
    let (bulk, loader) = (r.as_login("bulk", "jobs", "SELECT count(*) FROM app.orders;"), r.as_login("loader", "jobs", "SELECT count(*) FROM app.orders;"));
    check("bypass sees every row under FORCE, a plain login none", bulk.as_deref() == Ok(&["2".to_string()]) && loader.as_deref() == Ok(&["0".to_string()]), (&bulk, &loader), f);

    // Exact names.
    ok(steps::add(r.jobs(), &Add { exact_name: Some("app_loader".into()), ..login("exact") }));
    srv.su("jobs", "CREATE FUNCTION app.actor() RETURNS text LANGUAGE sql AS $$ SELECT CASE session_user WHEN 'app_loader' THEN 'loader' ELSE 'other' END $$;");
    let a = r.as_login("exact", "jobs", "SELECT app.actor();");
    check("a model that compares session_user with an exact name works", a.as_deref() == Ok(&["loader".to_string()]), &a, f);
    ops::create_database(srv, &r.secrets, &r.a.id, 5, None, Some("jobs-dev")).expect("jobs_dev");
    let dev = Ask { db: Some("jobs_dev"), ..r.jobs() };
    let mine = steps::add(dev, &Add { exact_name: Some("app_loader".into()), ..add("exact") });
    check("taken by one of your own: named", code(&mine) == "name_in_use_by_you" && mine.as_ref().unwrap_err().hint.contains("your database jobs."), &mine, f);
    let theirs = steps::add(r.crm(), &Add { exact_name: Some("app_loader".into()), ..add("exact") });
    check("taken by another workspace: not named", code(&theirs) == "name_not_free" && !theirs.as_ref().unwrap_err().hint.contains("jobs"), &theirs, f);
    srv.su("postgres", "CREATE ROLE byhand; CREATE ROLE jobs__byhand;");
    let hand = steps::add(r.jobs(), &Add { exact_name: Some("byhand".into()), ..add("h1") });
    check("taken by a role made by hand", code(&hand) == "name_not_free" && record::role(&r.db_id("jobs"), "h1").unwrap().is_none(), &hand, f);
    let hand = steps::add(r.jobs(), &login("byhand"));
    check("a role by hand under the name a step would give is never taken over", code(&hand) == "role_exists" && attrs("jobs__byhand") == ["f|f|t|f|f|f|f|-1"], (&hand, attrs("jobs__byhand")), f);
    check("the login that wasn't made leaves no live vault entry", r.vault_status(&r.a, "BYHAND_DATABASE_URL") != Some(SecretStatus::Active), "", f);
    let race: Vec<Result<Value, StepError>> = std::thread::scope(|s| {
        let t: Vec<_> = [r.jobs(), r.crm()]
            .into_iter()
            .map(|ask| {
                let a = Add { exact_name: Some("racer".into()), ..add("racer") };
                s.spawn(move || {
                    let _ = &ask;
                    steps::add(ask, &a)
                })
            })
            .collect();
        t.into_iter().map(|t| t.join().expect("thread")).collect()
    });
    let codes: Vec<String> = race.iter().map(code).collect();
    check("two ask for one name at once: one gets it", codes.iter().filter(|c| *c == "ok").count() == 1 && codes.iter().any(|c| c == "name_not_free"), &codes, f);
    ok(steps::add(r.jobs(), &Add { exact_name: Some("app_bypassrls".into()), ..add("odd") }));

    // The owner role.
    ok(steps::add(r.jobs(), &Add { owner: true, ..add("owner") }));
    let made = srv.script("postgres", "jobs", "SET ROLE jobs__owner; CREATE TABLE public.own_t (i int); CREATE SCHEMA own_s; CREATE TABLE own_s.t (i int); SELECT count(*) FROM k2.platform_roles();");
    check("the owner role makes tables in public and schemas of its own", made.is_ok(), &made, f);
    check("one owner role per database", code(&steps::add(r.jobs(), &Add { owner: true, ..add("second") })) == "owner_exists", "", f);
    check("the owner role never logs in", code(&steps::add(r.jobs(), &Add { owner: true, ..login("second") })) == "owner_no_login", "", f);
    check("nor later", code(&steps::set(r.jobs(), &Set { login: Some(true), ..set("owner") })) == "owner_no_login", "", f);

    // An owner role that skips row security reaches nothing next door.
    ok(steps::add(r.crm(), &Add { owner: true, bypass_rls: true, ..add("owner") }));
    srv.su("crm", "SET ROLE crm__owner; CREATE SCHEMA m; CREATE TABLE m.people (n text); INSERT INTO m.people VALUES ('x'); ALTER TABLE m.people ENABLE ROW LEVEL SECURITY; ALTER TABLE m.people FORCE ROW LEVEL SECURITY; \
        CREATE FUNCTION m.n() RETURNS bigint LANGUAGE sql SECURITY DEFINER AS $$ SELECT count(*) FROM m.people $$; GRANT USAGE ON SCHEMA m TO PUBLIC;");
    let n = srv.script("crm_agent", "crm", "SELECT m.n();");
    check("its definer functions read past FORCE in their own database", n.as_deref() == Ok(&["1".to_string()]), &n, f);
    let reach = srv.su("postgres", "SELECT count(*) FROM pg_database d WHERE d.datname IN ('jobs', 'jobs_dev') AND has_database_privilege('crm__owner', d.oid, 'CONNECT');");
    check("it may enter no other database", reach == ["0"], &reach, f);

    // Memberships.
    ok(steps::join(r.jobs(), &join("loader", "marker")));
    let m = |role: &str, member: &str| srv.su("postgres", &format!("SELECT admin_option, inherit_option, set_option FROM pg_auth_members WHERE roleid = '{role}'::regrole AND member = '{member}'::regrole;"));
    check("a grant is INHERIT TRUE, SET TRUE, ADMIN FALSE", m("jobs__marker", "jobs__loader") == ["f|t|t"], m("jobs__marker", "jobs__loader"), f);
    ok(steps::join(r.jobs(), &Join { inherit: false, ..join("loader", "marker") }));
    check("the options can be changed", m("jobs__marker", "jobs__loader") == ["f|f|t"], "", f);
    ok(steps::join(r.jobs(), &join("agent", "marker")));
    check("the agent's login can be a member", m("jobs__marker", "jobs_agent") == ["f|t|t"], "", f);
    ok(steps::add(r.jobs(), &add("inner")));
    ok(steps::join(r.jobs(), &join("marker", "inner")));
    check("a circle is refused", code(&steps::join(r.jobs(), &join("inner", "marker"))) == "role_circle", "", f);
    ok(steps::join(r.jobs(), &join("bulk", "marker")));
    for (role, member, want) in [
        ("owner", "loader", "owner_alone"),
        ("marker", "owner", "owner_alone"),
        ("bulk", "marker", "bypass_alone"),
        ("bulk", "agent", "bypass_alone"),
        ("loader", "bulk", "bypass_alone"),
        ("agent", "loader", "never_available"),
        ("pg_monitor", "loader", "never_available"),
        ("app:shop", "loader", "never_available"),
        ("marker", "app:shop", "app_not_connected"),
        ("marker", "nobody", "role_not_found"),
        ("marker", "marker", "usage"),
    ] {
        let x = steps::join(r.jobs(), &join(member, role));
        check(&format!("{member} into {role}: {want}"), code(&x) == want, &x, f);
    }
    check("bypass on a role with members is refused", code(&steps::set(r.jobs(), &Set { bypass_rls: Some(true), ..set("marker") })) == "bypass_alone", "", f);

    // A way to another database opened for a third role: bulk is in marker.
    ok(steps::add(r.jobs(), &add("wide")));
    srv.su("postgres", "GRANT CONNECT ON DATABASE crm TO jobs__wide;");
    let x = steps::join(r.jobs(), &join("marker", "wide"));
    check("joining two roles is refused when a third, that skips row security, could then leave", code(&x) == "cluster_open" && x.as_ref().unwrap_err().hint.contains("bulk skips"), &x, f);
    check("and the grant is taken back", m("jobs__wide", "jobs__marker").is_empty() && !record::members(&r.db_id("jobs")).unwrap().iter().any(|m| m.role == "jobs__wide"), "", f);
    srv.su("postgres", "REVOKE CONNECT ON DATABASE crm FROM jobs__wide; GRANT CONNECT ON DATABASE crm TO jobs__marker;");
    let l = ok(list::list(r.jobs(), true));
    check("list --check finds a way opened later", l["findings"].to_string().contains("cluster_open") && l["findings"].to_string().contains("bulk"), &l["findings"], f);
    let d = list::doctor(srv, &r.secrets);
    check("so does doctor", d.iter().any(|x| x["code"] == "cluster_open" && x["role"] == "jobs__bulk"), &d, f);
    srv.su("postgres", "REVOKE CONNECT ON DATABASE crm FROM jobs__marker;");
    check("template1 is closed on a new cluster", !d.iter().any(|x| x["code"] == "template_open"), &d, f);
    srv.su("template1", "GRANT CREATE ON SCHEMA public TO PUBLIC;");
    let d = list::doctor(srv, &r.secrets);
    check("doctor sees that everyone may make things in template1", d.iter().any(|x| x["code"] == "template_open"), &d, f);
    srv.su("template1", "REVOKE CREATE ON SCHEMA public FROM PUBLIC;");
    srv.su("postgres", "CREATE DATABASE opened;");
    let x = steps::add(r.jobs(), &Add { bypass_rls: true, ..login("late") });
    check("beside a database open to everyone, no bypass", code(&x) == "cluster_open", &x, f);
    check("and nothing of the role is left", attrs("jobs__late").is_empty() && record::role(&r.db_id("jobs"), "late").unwrap().is_none() && r.vault_status(&r.a, "LATE_DATABASE_URL") != Some(SecretStatus::Active), "", f);
    srv.su("postgres", "DROP DATABASE opened;");

    // Time limits.
    let t = |w: &str, v: Option<&str>| vec![(w.to_string(), v.map(str::to_string))];
    ok(steps::set(r.jobs(), &Set { timeouts: t("statement", Some("7s")), ..set("loader") }));
    let here = r.as_login("loader", "jobs", "SHOW statement_timeout;");
    check("a limit counts at login", here.as_deref() == Ok(&["7s".to_string()]), &here, f);
    let stored = srv.su("postgres", "SELECT d.datname FROM pg_db_role_setting s LEFT JOIN pg_database d ON d.oid = s.setdatabase WHERE s.setrole = 'jobs__loader'::regrole;");
    check("only in this database", stored == ["jobs"], &stored, f);
    check("the same again does nothing", ok(steps::set(r.jobs(), &Set { timeouts: t("statement", Some("7s")), ..set("loader") }))["noop"] == true, "", f);
    let tr = steps::set(r.jobs(), &Set { timeouts: t("transaction", Some("1min")), ..set("loader") });
    check("a limit for a transaction from 17 on", if srv.major() >= 17 { tr.is_ok() } else { code(&tr) == "usage" }, &tr, f);
    ok(steps::set(r.jobs(), &Set { timeouts: t("statement", None), ..set("loader") }));
    check("off takes it away", r.as_login("loader", "jobs", "SHOW statement_timeout;").as_deref() == Ok(&["0".to_string()]), "", f);

    // A table of the owner role's in public stops K2's own grants on
    // migrate until the privilege sync walks table by table.
    srv.su("jobs", "DROP TABLE public.own_t;");

    // set_principal.
    let person = "00000000-0000-4000-8000-000000000001";
    let says = format!("BEGIN; SELECT count(k2.set_principal('{person}')); SELECT coalesce(k2.skin_uid()::text, 'none'); COMMIT;");
    check("a new login may not say who it acts for", r.as_login("loader", "jobs", &says).is_err(), "", f);
    ok(steps::set(r.jobs(), &Set { set_principal: Some(true), ..set("loader") }));
    let holds = |r: &Rig| r.as_login("loader", "jobs", &says).is_ok_and(|l| l.last().is_some_and(|x| x == person));
    check("with it, it may, and skin_uid believes it", holds(&r), "", f);
    let _ = ops::seal_existing_databases(srv);
    check("still after a restart", holds(&r), "", f);
    std::fs::write(k2_core::workspace_dot_dir(std::path::Path::new(&r.a.path)).join("db/migrations/0001_init.sql"), "CREATE TABLE notes (id int);").unwrap();
    ops::migrate_db(srv, &r.secrets, &r.a.id, Some("jobs"), &r.a.path, None).unwrap_or_else(|e| panic!("migrate: {e:?}"));
    check("and after a migrate", holds(&r), "", f);
    let faked = r.as_login("bulk", "jobs", &format!("SET k2.skin_principal = '{person}'; SELECT coalesce(k2.skin_uid()::text, 'none');"));
    check("skin_uid believes no other new login", faked.as_deref() == Ok(&["none".to_string()]), &faked, f);
    ok(steps::set(r.jobs(), &Set { set_principal: Some(false), ..set("loader") }));
    check("off takes it away", !holds(&r), "", f);

    // Letting a role log in later, and stopping it.
    let x = steps::set(r.jobs(), &Set { login: Some(true), connections: Some(3), ..set("inner") });
    check("not while one that skips row security is in it", code(&x) == "bypass_alone" && x.as_ref().unwrap_err().hint.contains("role leave bulk"), &x, f);
    ok(steps::leave(r.jobs(), "bulk", "marker"));
    ok(steps::set(r.jobs(), &Set { login: Some(true), connections: Some(3), ..set("inner") }));
    check("a role can be let in later", attrs("jobs__inner") == ["t|f|t|f|f|f|f|3"] && r.as_login("inner", "jobs", "SELECT 1;").is_ok(), attrs("jobs__inner"), f);
    let open = std::thread::spawn({
        let (role, pw) = ("jobs__inner", r.pw("inner"));
        move || srv.login(role, &pw, "jobs", "SELECT pg_sleep(60);")
    });
    std::thread::sleep(std::time::Duration::from_millis(700));
    let old = r.pw("inner");
    ok(steps::set(r.jobs(), &Set { login: Some(false), ..set("inner") }));
    check("its open sessions end", open.join().expect("thread").is_err(), "", f);
    check("it can't come back in, and its entry is off", srv.login("jobs__inner", &old, "jobs", "SELECT 1;").is_err() && r.vault_status(&r.a, "INNER_DATABASE_URL") == Some(SecretStatus::Disabled), "", f);
    ok(steps::set(r.jobs(), &Set { login: Some(true), ..set("inner") }));
    check("let in again: the same entry, a new password", r.pw("inner") != old && r.as_login("inner", "jobs", "SELECT 1;").is_ok(), "", f);

    // A new password.
    let (group, _) = r.connect_app(&r.a, "shop", "jobs", 1);
    {
        let h = k2_core::db::shared();
        h.lock().execute("INSERT INTO jobs (id, workspace_id, name, schedule, argv_json, created_by, created_at, updated_at, anchor_at) VALUES ('j1', ?1, 'nightly import', 'x', '[]', 'x', 'x', 'x', 'x')", [&r.a.id]).unwrap();
    }
    for consumer in [Consumer::published_service("svc-shop"), Consumer::job(&r.a.id, "j1"), Consumer::workspace(&r.b.id)] {
        let g = GrantRequest {
            selector: Selector::user(Scope::workspace(&r.a.id), "BULK_DATABASE_URL"),
            consumer,
            delivery: Delivery::Env,
            env_name: Some("X_URL".into()),
            file_name: None,
            hosts_narrowed: None,
            expires_at: None,
            version: None,
        };
        v_.grant(g, &Actor::Owner).expect("grant");
    }
    let old = r.pw("bulk");
    let v = ok(steps::new_password(r.jobs(), "bulk"));
    check("the old password is dead, the new one works", srv.login("jobs__bulk", &old, "jobs", "SELECT 1;").is_err() && r.as_login("bulk", "jobs", "SELECT 1;").is_ok(), "", f);
    check("bypass and inherit stay", attrs("jobs__bulk") == ["t|t|t|f|f|f|f|10"], attrs("jobs__bulk"), f);
    let h = v["holders"].to_string();
    check("it names the App, the job and the workspace that hold the old one", h.contains("shop") && h.contains("nightly import") && h.contains("beta"), &v, f);
    check("a role with no login has no password", code(&steps::new_password(r.jobs(), "marker")) == "no_login", "", f);

    // An App's login.
    ok(steps::set(r.jobs(), &Set { timeouts: t("idle-transaction", Some("9s")), ..set("app:shop") }));
    let limit = |login: &str| srv.login(login, "app-pass-0001", "jobs", "SHOW idle_in_transaction_session_timeout;").unwrap_or_default();
    check("a limit on an App's login", limit("jobs_app_shop__g1") == ["9s"], limit("jobs_app_shop__g1"), f);
    r.connect_app(&r.a, "shop", "jobs", 2);
    check("is there again when the App gets a new login", limit("jobs_app_shop__g2") == ["9s"], limit("jobs_app_shop__g2"), f);
    check("nothing else of an App's login can be set", code(&steps::set(r.jobs(), &Set { bypass_rls: Some(true), ..set("app:shop") })) == "usage", "", f);
    ok(steps::join(r.jobs(), &join("app:shop", "marker")));
    check("a role goes to the App's group", m("jobs__marker", &group) == ["f|t|t"], "", f);
    r.connect_app(&r.b, "theirs", "crm", 1);
    check("another workspace's App isn't yours", code(&steps::join(r.jobs(), &join("app:theirs", "marker"))) == "app_not_connected", "", f);
    srv.su("postgres", "CREATE ROLE mgr; GRANT pg_monitor TO mgr WITH ADMIN TRUE; GRANT pg_monitor TO jobs_app_shop__g2 GRANTED BY mgr;");
    let v = ok(steps::leave(r.jobs(), "app:shop", "pg_monitor"));
    check("one of Postgres's own roles is taken from it, whoever gave it", srv.su("postgres", "SELECT pg_has_role('jobs_app_shop__g2', 'pg_monitor', 'MEMBER');") == ["f"], &v, f);
    ok(steps::leave(r.jobs(), "app:shop", "marker"));
    check("and one of yours", m("jobs__marker", &group).is_empty(), "", f);

    // Dropping.
    srv.su("jobs", "CREATE TABLE app.staging (i int); ALTER TABLE app.staging OWNER TO jobs__loader; CREATE POLICY loader_all ON app.orders TO jobs__loader USING (true); CREATE POLICY two ON app.orders TO jobs__loader, jobs__marker USING (true);");
    let x = steps::drop(r.jobs(), "loader", true, false);
    check("a role that owns something stays, and says what", code(&x) == "role_owns_things" && x.as_ref().unwrap_err().hint.contains("app.staging"), &x, f);
    srv.su("jobs", "DROP TABLE app.staging;");
    let x = steps::drop(r.jobs(), "loader", true, false);
    check("a policy that names only it stops the drop", code(&x) == "role_in_policy" && x.as_ref().unwrap_err().hint.contains("loader_all"), &x, f);
    check("without --yes nothing goes", code(&steps::drop(r.jobs(), "loader", false, true)) == "usage", "", f);
    let dry = ok(steps::drop(Ask { dry_run: true, ..r.jobs() }, "loader", false, false));
    check("a dry run shows the policy going", dry["changes"].to_string().contains("loader_all") && !attrs("jobs__loader").is_empty(), &dry, f);
    ok(steps::drop(r.jobs(), "loader", true, true));
    let pol = srv.su("jobs", "SELECT polname FROM pg_policy WHERE polrelid = 'app.orders'::regclass;");
    check("dropped: the role, its policy, its vault entry; a policy with another role stays", attrs("jobs__loader").is_empty() && pol == ["two"] && r.vault_status(&r.a, "LOADER_DATABASE_URL") == Some(SecretStatus::Disabled), &pol, f);
    ok(steps::add(r.jobs(), &login("loader")));
    check("the name can be used again, with the same entry", r.as_login("loader", "jobs", "SELECT 1;").is_ok(), "", f);

    // A dry run.
    let before = srv.su("postgres", "SELECT count(*) FROM pg_roles;");
    let v = ok(steps::add(Ask { dry_run: true, ..r.jobs() }, &login("maybe")));
    let after = srv.su("postgres", "SELECT count(*) FROM pg_roles;");
    check("a dry run shows the change and makes none", v["dryRun"] == true && v["changes"].to_string().contains("jobs__maybe") && before == after && record::role(&r.db_id("jobs"), "maybe").unwrap().is_none() && r.vault_status(&r.a, "MAYBE_DATABASE_URL").is_none(), &v, f);

    // The record.
    let h = record::history(&r.db_id("jobs"), 500).unwrap();
    let first = h.iter().find(|s| s["operation"] == "role.add" && s["role"] == "marker" && s["outcome"] == "done").expect("marker's step");
    check("each step is there with before, after and what changed", first["before"] != first["after"] && first["before"].as_str().is_some_and(|x| x.len() == 32) && first["changeCount"] == 1 && first["actor"] == "person", first, f);
    check("refusals too, and none is left open", h.iter().any(|s| s["outcome"] == "refused") && h.iter().any(|s| s["sqlstate"] == "42710") && record::open_steps().unwrap().is_empty(), record::open_steps(), f);
    let audit = std::fs::read_to_string(k2_core::auth_audit::path()).unwrap_or_default();
    check("the Access Audit has a line", audit.contains("\"db-step\"") && audit.contains("role.add"), audit.len(), f);

    // What can't go along yet.
    let h = ops::rotate_database_for_handover(srv, &r.db_id("jobs"));
    check("a database with logins of its agent's doesn't change hands", h.as_ref().is_err_and(|e| e.contains("loader") && e.contains("jobs")), &h, f);
    let stay = super::move_stoppers(&record::id_of("jobs")).unwrap();
    check("an owner role and a bypass keep it on its major", stay == ["bulk", "owner"] || stay == ["owner", "bulk"], &stay, f);

    // Who may.
    let call = |who: Option<&Ws>, body: Value| {
        let p = who.map(|w| HookPrincipal { workspace_uuid: w.id.clone(), agent_address: "agent".into() });
        let resp = with_test_principal(p, || crate::routes::with_test_ops(srv, || super::routes::handle_role(body.to_string().as_bytes())));
        (resp.status.to_string(), serde_json::from_str::<Value>(&resp.body).unwrap_or_default())
    };
    let (s, v) = call(Some(&r.a), json!({ "project": r.a.id, "db": "jobs", "op": "add", "name": "viaroute" }));
    check("an agent with its switch on needs nobody", s.starts_with("200") && v["ok"] == true, &v, f);
    let (_, v) = call(Some(&r.b), json!({ "project": r.b.id, "db": "jobs", "op": "add", "name": "x" }));
    check("another workspace's database is not its", v["error"]["code"] == "not_your_database" && v["error"]["exit"] == 3, &v, f);
    let (_, v) = call(Some(&r.a), json!({ "project": r.a.id, "db": "jobs", "op": "add", "name": "x", "sql": "DROP TABLE y" }));
    check("there is no field for SQL", v["error"]["exit"] == 2, &v, f);
    k2_core::db::shared().lock().execute("UPDATE projects SET db_agent_access = 'off' WHERE id = ?1", [&r.a.id]).unwrap();
    let (s, v) = call(Some(&r.a), json!({ "project": r.a.id, "db": "jobs", "op": "add", "name": "x" }));
    check("with the switch off: no, and which switch and who", s.starts_with("403") && v["error"]["code"] == "db_switch_off" && v["error"]["hint"].as_str().is_some_and(|h| h.contains("Owner or Admin") && h.contains("Database")), &v, f);
    k2_core::db::shared().lock().execute("UPDATE projects SET db_agent_access = 'write' WHERE id = ?1", [&r.a.id]).unwrap();

    // Granted isn't owned.
    ops::grant_access(srv, &r.secrets, None, "jobs", &r.b.id, "write", true, &[]).unwrap_or_else(|e| panic!("share: {e:?}"));
    let (_, v) = call(Some(&r.b), json!({ "project": r.b.id, "db": "jobs", "op": "add", "name": "x" }));
    check("also not when it was shared with it", v["error"]["code"] == "not_your_database", &v, f);

    // New names.
    for bad in ["a__b", "a_", "a--b"] {
        let e = ops::create_database(srv, &r.secrets, &r.a.id, 9, None, Some(bad));
        check(&format!("a new database can't be called {bad}"), matches!(e, Err(OpsError::Usage(_))), &e, f);
    }

    // K2's own paths never take a name an agent's role has. (No step makes
    // such a name; an older record might hold one.)
    let held = |name: &str| {
        record::insert(&Role { id: uuid::Uuid::new_v4().to_string(), name: format!("held{}", name.len()), pg_role: name.into(), vault_name: None, verifier_ref: None, login: false, ..r.role("loader") }).unwrap();
    };
    held("zeta_migrator");
    let e = ops::create_database(srv, &r.secrets, &r.a.id, 9, None, Some("zeta"));
    check("a database whose own login an agent's role already is isn't made", e.as_ref().is_err_and(|e| e.code() == "name_not_free") && attrs("zeta_agent").is_empty(), &e, f);
    held("jobs_app_late__g1");
    let target = ops::app_db_target(&r.a.id, "jobs").unwrap();
    let e = ops::provision_app_roles(srv, &target, "jobs_app_late", "jobs_app_late__g1", "x");
    check("nor an App's login", e.as_ref().is_err_and(|e| e.code() == "name_not_free") && attrs("jobs_app_late").is_empty(), e.err(), f);

    // The database goes, and its roles with it.
    let left = || srv.su("postgres", "SELECT rolname FROM pg_roles WHERE rolname LIKE 'jobs\\_\\_%' OR rolname IN ('app_loader', 'app_bypassrls') ORDER BY 1;");
    check("its roles are there before", left().len() > 5, left(), f);
    let e = ops::drop_database_db(srv, &r.a.id, Some("jobs"));
    check("not while an App uses it", e.as_ref().is_err_and(|e| e.code() == "db_in_use") && left().len() > 5, &e, f);
    k2_core::db::shared().lock().execute("DELETE FROM app_db_connections WHERE app_id = 'shop'", []).unwrap();
    let v = ops::drop_database_db(srv, &r.a.id, Some("jobs")).unwrap_or_else(|e| panic!("drop: {e:?}"));
    check("db drop takes the agent's roles with it, not one made by hand", left() == ["jobs__byhand"] && r.vault_status(&r.a, "LOADER_DATABASE_URL") != Some(SecretStatus::Active), (&v, left()), f);

    assert!(fails.is_empty(), "{} failed:\n{}", fails.len(), fails.join("\n"));
}

/// A server whose answers can be lost, or that stops answering: the daemon
/// dying at each point of a step.
pub(super) struct Flaky {
    pub(super) srv: &'static Server,
    /// Steps (a `k2step` script) still to run before the trouble starts.
    pub(super) mode: AtomicU32,
}

pub(super) const FINE: u32 = 0;
/// The step runs, its answer is lost; what comes after is answered.
pub(super) const LOST: u32 = 1;
/// The step never reaches Postgres.
const NEVER: u32 = 2;
/// The step runs, its answer is lost, and nothing is answered from then on.
pub(super) const DIED_AFTER: u32 = 3;
/// Nothing reaches Postgres from the step on.
pub(super) const DIED_BEFORE: u32 = 4;
const DEAD: u32 = 5;

impl SystemOps for Flaky {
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
        let is_step = stdin.is_some_and(|s| String::from_utf8_lossy(s).contains("$k2step"));
        let mode = self.mode.load(Ordering::SeqCst);
        if mode == DEAD {
            return Err("the connection was lost".into());
        }
        if !is_step || mode == FINE {
            return self.srv.run_helper(args, stdin);
        }
        self.mode.store(if mode >= DIED_AFTER { DEAD } else { FINE }, Ordering::SeqCst);
        if mode == LOST || mode == DIED_AFTER {
            self.srv.run_helper(args, stdin).expect("the step itself");
        }
        Err("the connection was lost".into())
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

#[test]
#[ignore = "runs only with REALPG_DBROLES=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_a_step_k2_lost_sight_of_is_settled() {
    let r = rig(5486, "rd2");
    let mut fails = Vec::new();
    let f = &mut fails;
    let flaky = Flaky { srv: r.srv, mode: AtomicU32::new(FINE) };
    let ask = || r.ask(&flaky, &r.a, "jobs");
    let there = |role: &str| !r.srv.su("postgres", &format!("SELECT 1 FROM pg_roles WHERE rolname = '{role}';")).is_empty();
    let works = |name: &str| record::role(&r.db_id("jobs"), name).unwrap().is_some_and(|x| x.ready() && x.login) && r.as_login(name, "jobs", "SELECT 1;").is_ok();

    // Each kind of trouble, for a login that is made.
    for (n, (mode, at_once, made)) in [(LOST, true, true), (NEVER, true, false), (DIED_AFTER, false, true), (DIED_BEFORE, false, false)].into_iter().enumerate() {
        let name = format!("n{}", ["a", "b", "c", "d"][n]);
        flaky.mode.store(mode, Ordering::SeqCst);
        let e = steps::add(ask(), &login(&name)).expect_err("the answer was lost");
        flaky.mode.store(FINE, Ordering::SeqCst);
        let open = record::open_steps().unwrap().len();
        check(&format!("{name}: settled at once only when Postgres still answers"), (open == 0) == at_once, (open, &e), f);
        if !at_once {
            let lines = settle::at_start(r.srv, &r.secrets);
            check(&format!("{name}: the next start settles it"), record::open_steps().unwrap().is_empty() && lines.len() == 1, &lines, f);
        }
        let entry = format!("{}_DATABASE_URL", name.to_uppercase());
        if made {
            check(&format!("{name}: it was made, and its password works"), works(&name), &e, f);
        } else {
            check(&format!("{name}: it wasn't made, and nothing is left"), !there(&format!("jobs__{name}")) && record::role(&r.db_id("jobs"), &name).unwrap().is_none() && r.vault_status(&r.a, &entry) != Some(SecretStatus::Active), &e, f);
            ok(steps::add(ask(), &login(&name)));
            check(&format!("{name}: it can be made after that"), works(&name), "", f);
        }
        let h = record::history(&r.db_id("jobs"), 50).unwrap();
        check(&format!("{name}: the history says how it ended, and that it was found out later"), h.iter().any(|s| s["role"] == name.as_str() && s["settled"] == true && (s["outcome"] == "done") == made), "", f);
    }
    // A new password: whichever side got it, the vault and Postgres agree.
    for (mode, name) in [(LOST, "na"), (NEVER, "na"), (DIED_AFTER, "nc"), (DIED_BEFORE, "nc")] {
        flaky.mode.store(mode, Ordering::SeqCst);
        steps::new_password(ask(), name).expect_err("the answer was lost");
        flaky.mode.store(FINE, Ordering::SeqCst);
        let _ = settle::at_start(r.srv, &r.secrets);
        check(&format!("password, trouble {mode}: the vault's password works"), works(name), "", f);
    }
    // A change and a drop.
    for (mode, happened) in [(DIED_AFTER, true), (DIED_BEFORE, false)] {
        flaky.mode.store(mode, Ordering::SeqCst);
        steps::set(ask(), &Set { timeouts: vec![("lock".into(), Some(format!("{mode}s")))], ..set("na") }).expect_err("lost");
        flaky.mode.store(FINE, Ordering::SeqCst);
        let _ = settle::at_start(r.srv, &r.secrets);
        let has = r.role("na").timeouts.get("lock").cloned();
        check(&format!("set, trouble {mode}: the record is what Postgres has"), (has.as_deref() == Some(&format!("{mode}s"))) == happened, &has, f);
        let name = if happened { "nb" } else { "nd" };
        flaky.mode.store(mode, Ordering::SeqCst);
        steps::drop(ask(), name, true, false).expect_err("lost");
        flaky.mode.store(FINE, Ordering::SeqCst);
        let _ = settle::at_start(r.srv, &r.secrets);
        check(&format!("drop, trouble {mode}"), there(&format!("jobs__{name}")) != happened && record::role(&r.db_id("jobs"), name).unwrap().is_some() != happened, "", f);
    }
    // Rights on tables: what is there after the crash says it.
    r.srv.su("jobs", "CREATE TABLE public.ra (id int); CREATE TABLE public.rb (id int); ALTER TABLE ra OWNER TO jobs_migrator; ALTER TABLE rb OWNER TO jobs_migrator;");
    for (mode, table, happened) in [(DIED_AFTER, "ra", true), (DIED_BEFORE, "rb", false)] {
        flaky.mode.store(mode, Ordering::SeqCst);
        steps::set(ask(), &Set { tables: Want::of(table, "", "").unwrap(), ..set("na") }).expect_err("lost");
        flaky.mode.store(FINE, Ordering::SeqCst);
        let _ = settle::at_start(r.srv, &r.secrets);
        let last = &record::history(&r.db_id("jobs"), 1).unwrap()[0];
        let has = r.srv.su("jobs", &format!("SELECT has_table_privilege('jobs__na', '{table}', 'SELECT');")) == ["t"];
        check(&format!("rights, trouble {mode}: the history says what Postgres has"), has == happened && last["outcome"] == if happened { "done" } else { "failed" } && last["settled"] == true, last, f);
    }
    ok(steps::add(ask(), &add("m1")));
    flaky.mode.store(DIED_AFTER, Ordering::SeqCst);
    steps::join(ask(), &join("na", "m1")).expect_err("lost");
    flaky.mode.store(FINE, Ordering::SeqCst);
    let _ = settle::at_start(r.srv, &r.secrets);
    check("join: the membership is in the record", record::members(&r.db_id("jobs")).unwrap().iter().any(|m| m.role == "jobs__m1" && m.member_label == "na"), "", f);

    // No record, no step.
    k2_core::db::shared().lock().execute_batch("ALTER TABLE db_admin_steps RENAME TO db_admin_steps_away;").unwrap();
    let e = steps::add(r.jobs(), &add("unwritten"));
    k2_core::db::shared().lock().execute_batch("ALTER TABLE db_admin_steps_away RENAME TO db_admin_steps;").unwrap();
    check("a step that can't be written down doesn't run", code(&e) == "record_failed" && !there("jobs__unwritten"), &e, f);

    // A failed password change leaves the old one working.
    let old = r.pw("na");
    r.srv.su("postgres", "ALTER ROLE jobs__na RENAME TO jobs__gone;");
    let e = steps::new_password(r.jobs(), "na");
    r.srv.su("postgres", "ALTER ROLE jobs__gone RENAME TO jobs__na;");
    check("a role that is missing is said", code(&e) == "role_missing", &e, f);
    check("and its old password still works", r.pw("na") == old && works("na"), "", f);

    // After a restore to a moment every login is off: a new password lets
    // it in again, with its limit.
    r.srv.su("postgres", "ALTER ROLE jobs__na NOLOGIN;");
    let l = ok(list::list(r.jobs(), true));
    check("the list says which login is off and how to turn it on", l["findings"].to_string().contains("db role password na"), &l["findings"], f);
    ok(steps::new_password(r.jobs(), "na"));
    check("a new password turns it on again", works("na"), "", f);

    // The lock: one change at a time, and an App's goodbye waits for it.
    let (group, login_) = r.connect_app(&r.a, "shop", "jobs", 1);
    let held = std::thread::scope(|s| {
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let h = s.spawn(move || {
            let _b = crate::switch::DbBusy::take("jobs").expect("the lock");
            tx.send(()).unwrap();
            std::thread::sleep(std::time::Duration::from_secs(2));
        });
        rx.recv().unwrap();
        let busy = code(&steps::add(r.jobs(), &add("later")));
        let t0 = std::time::Instant::now();
        let gone = ops::revoke_app_roles(r.srv, None, "jobs", &group, std::slice::from_ref(&login_), true, false);
        h.join().unwrap();
        (busy, gone.is_ok(), t0.elapsed())
    });
    check("a second change is refused, taking an App's access away waits", held.0 == "db_busy" && held.1 && held.2 >= std::time::Duration::from_secs(1), &held, f);
    check("and the App's login is off", r.srv.su("postgres", &format!("SELECT rolcanlogin FROM pg_roles WHERE rolname = '{login_}';")) == ["f"], "", f);

    assert!(fails.is_empty(), "{} failed:\n{}", fails.len(), fails.join("\n"));
}

/// Where a password or a verifier could show up besides the vault and
/// Postgres's own role table.
fn traces(r: &Rig, passwords: &[String]) -> Vec<String> {
    let mut at = Vec::new();
    let mut look = |place: &str, text: &str| {
        if text.contains("SCRAM-SHA-256$") {
            at.push(format!("{place}: a verifier"));
        }
        if passwords.iter().any(|p| text.contains(p.as_str())) {
            at.push(format!("{place}: a password"));
        }
    };
    look("Postgres's log", &r.srv.log());
    let q = "SET log_statement = 'none'; SET log_min_duration_statement = -1; SET log_min_duration_sample = -1; SET log_transaction_sample_rate = 0; SET debug_print_parse = off; SET pg_stat_statements.track = 'none'; SELECT query FROM pg_stat_statements;";
    look("pg_stat_statements", &r.srv.script("postgres", "postgres", q).expect("pg_stat_statements").join("\n"));
    let h = k2_core::db::shared();
    let c = h.lock();
    for t in ["db_admin_steps", "db_roles", "db_role_members", "db_platform_roles"] {
        let mut st = c.prepare(&format!("SELECT * FROM {t}")).unwrap();
        let n = st.column_count();
        let rows: Vec<String> = st
            .query_map([], |row| Ok((0..n).map(|i| row.get::<_, rusqlite::types::Value>(i).map(|v| format!("{v:?}")).unwrap_or_default()).collect::<Vec<_>>().join(" ")))
            .unwrap()
            .flatten()
            .collect();
        look(&format!("the table {t}"), &rows.join("\n"));
    }
    look("the Access Audit", &std::fs::read_to_string(k2_core::auth_audit::path()).unwrap_or_default());
    at
}

/// Everything in K2 that gives a login a password, each once as it goes
/// right and once as Postgres refuses it. Returns every answer and error,
/// and the passwords used.
fn every_password_step(r: &Rig, n: u32) -> (String, Vec<String>) {
    let mut said = String::new();
    let mut pws = Vec::new();
    let mut tell = |x: String| said.push_str(&format!("{x}\n"));
    let name = format!("p{}", ["a", "b"][n as usize]);
    tell(format!("{:?}", steps::add(r.jobs(), &login(&name))));
    pws.push(r.pw(&name));
    tell(format!("{:?}", steps::new_password(r.jobs(), &name)));
    pws.push(r.pw(&name));
    tell(format!("{:?}", steps::set(r.jobs(), &Set { login: Some(false), ..set(&name) })));
    tell(format!("{:?}", steps::set(r.jobs(), &Set { login: Some(true), ..set(&name) })));
    pws.push(r.pw(&name));
    tell(format!("{:?}", list::list(r.jobs(), true)));
    tell(format!("{:?}", list::history(r.jobs())));
    // Refused by Postgres in the middle of the step.
    r.srv.su("postgres", &format!("CREATE ROLE jobs__{name}x;"));
    tell(format!("{:?}", steps::add(r.jobs(), &login(&format!("{name}x"))).expect_err("the name is taken")));
    r.srv.su("postgres", "CREATE DATABASE opened;");
    tell(format!("{:?}", steps::add(r.jobs(), &Add { bypass_rls: true, ..login(&format!("{name}y")) }).expect_err("cluster_open")));
    r.srv.su("postgres", "DROP DATABASE opened;");
    // K2's own logins: a database, a share, an App, a rotation.
    let db = format!("second{n}");
    tell(format!("{:?}", ops::create_database(r.srv, &r.secrets, &r.a.id, 9, None, Some(&db)).map(|_| "made")));
    tell(format!("{:?}", ops::grant_access(r.srv, &r.secrets, None, &db, &r.b.id, "read", false, &[])));
    let target = ops::app_db_target(&r.a.id, "jobs").unwrap();
    let app_pw = format!("app-pass-{n}-marker");
    tell(format!("{:?}", ops::provision_app_roles(r.srv, &target, "jobs_app_mark", "jobs_app_mark__g1", &app_pw).map(|_| "made")));
    let broken = ops::AppDbTarget { inherit_from: "no_such_role".into(), ..target };
    tell(format!("{:?}", ops::provision_app_roles(r.srv, &broken, "jobs_app_mark", "jobs_app_mark__g1", &app_pw).map(|_| "made").expect_err("no such role")));
    pws.push(app_pw);
    for line in ops::rotate_db_role_passwords(r.srv) {
        tell(line);
    }
    for d in ["jobs", db.as_str()] {
        let row = ops::target_row(&r.a.id, Some(d)).unwrap();
        pws.push(ops::migrator_creds(&r.secrets, &row).unwrap().1);
    }
    (said, pws)
}

/// The promise: no password or verifier anywhere but the vault and
/// Postgres's own table, on a server that writes everything down; and the
/// same steps without K2's protection do leave them.
#[test]
#[ignore = "runs only with REALPG_DBROLES=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_no_password_is_written_down() {
    let r = rig(5487, "rd3");
    let mut fails = Vec::new();
    let f = &mut fails;
    let (said, pws) = every_password_step(&r, 0);
    let seen = traces(&r, &pws);
    check("nothing is written down", seen.is_empty(), &seen, f);
    let leaked: Vec<&String> = pws.iter().filter(|p| said.contains(p.as_str())).collect();
    check("no answer and no error holds one", leaked.is_empty() && !said.contains("SCRAM-SHA-256$"), said.len(), f);
    check("the steps did run", said.matches("Ok(").count() >= 9, &said, f);
    sql::LOUD.with(|l| l.set(true));
    let (_, pws) = every_password_step(&r, 1);
    sql::LOUD.with(|l| l.set(false));
    let seen = traces(&r, &pws);
    check("without the protection the verifiers are in the log and in pg_stat_statements", seen.iter().any(|s| s.starts_with("Postgres's log")) && seen.iter().any(|s| s.starts_with("pg_stat_statements")), &seen, f);
    check("even then no password itself was sent", !seen.iter().any(|s| s.ends_with("a password")), &seen, f);
    assert!(fails.is_empty(), "{} failed:\n{}", fails.len(), fails.join("\n"));
}

/// `k2.platform_roles()`: each kind, who may call it, what can't get on it,
/// and a line in the history for each change.
#[test]
#[ignore = "runs only with REALPG_DBROLES=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_k2s_own_roles_are_listed() {
    let r = rig(5488, "rd4");
    let srv = r.srv;
    let mut fails = Vec::new();
    let f = &mut fails;
    let listed = |as_: &str, db: &str| srv.script(as_, db, "SELECT kind || ' ' || name || ' ' || database FROM k2.platform_roles();");
    check("a new database has two", listed("jobs_agent", "jobs").as_deref() == Ok(&["agent jobs_agent jobs".to_string(), "migration jobs_migrator jobs".to_string()]), listed("jobs_agent", "jobs"), f);
    let shape = srv.su("jobs", "SELECT pg_get_function_result('k2.platform_roles()'::regprocedure);");
    check("its columns don't change", shape == ["TABLE(name text, kind text, database text)"], &shape, f);
    let text = |db: &str| srv.su(db, "SELECT md5(prosrc) FROM pg_proc WHERE oid = 'k2.platform_roles()'::regprocedure;");
    check("its text is the same in every database", text("jobs") == text("crm"), "", f);

    ok(steps::add(r.jobs(), &Add { owner: true, ..add("owner") }));
    ok(steps::add(r.jobs(), &login("loader")));
    let refused = listed("jobs__loader", "jobs");
    check("a login of the agent's may not call it", refused.as_ref().is_err_and(|e| e.contains("permission denied for function platform_roles")), &refused, f);
    let as_owner = || srv.script("postgres", "jobs", "SET ROLE jobs__owner; SELECT count(*) FROM k2.platform_roles();");
    check("the owner role may", as_owner().as_deref() == Ok(&["2".to_string()]), as_owner(), f);
    let fake = srv.script("jobs__loader", "jobs", "COMMENT ON ROLE jobs__loader IS 'k2:platform:agent:jobs';");
    check("no role of an agent's can put itself on the list", fake.is_err() && listed("jobs_agent", "jobs").unwrap().len() == 2, &fake, f);

    // An App, another workspace, the Supabase layer, inspect.
    let (_, _) = r.connect_app(&r.a, "my-shop", "jobs", 1);
    ops::grant_access(srv, &r.secrets, None, "jobs", &r.b.id, "read", false, &[]).expect("share");
    srv.su("postgres", "CREATE ROLE jobs_authenticator LOGIN; CREATE ROLE jobs__inspect;");
    k2_core::db::shared()
        .lock()
        .execute(
            "INSERT INTO app_compat (app_id, database_id, database_name, authenticator_role, authenticator_secret_ref, claims_key_ref, created_by, created_at, updated_at) VALUES ('my-shop', ?1, 'jobs', 'jobs_authenticator', 'x', 'x', 'x', 1, 1)",
            [r.db_id("jobs")],
        )
        .unwrap();
    super::platform::refresh_id(srv, &record::id_of("jobs"));
    let theirs = ops::default_agent_role(&r.b.id);
    let want: Vec<String> = {
        let mut v = vec![
            "agent jobs_agent jobs".to_string(),
            "migration jobs_migrator jobs".into(),
            "app-group jobs_app_my_shop jobs".into(),
            "app-login jobs_app_my_shop__g1 jobs".into(),
            "supabase-login jobs_authenticator jobs".into(),
            "inspect jobs__inspect jobs".into(),
            format!("shared {theirs} jobs"),
        ];
        v.sort();
        v
    };
    let now = |r: &Rig| {
        let mut v = listed("jobs_agent", "jobs").unwrap_or_else(|e| panic!("{e}"));
        let _ = r;
        v.sort();
        v
    };
    check("each kind is listed", now(&r) == want, (now(&r), &want), f);
    let cli = ok(list::platform_roles(r.jobs()));
    check("role list --platform says the same", cli["platform"].as_array().map(Vec::len) == Some(want.len()), &cli, f);
    check("the neighbour's list doesn't change", listed("crm_agent", "crm").unwrap().len() == 2, "", f);

    // After a start, a migrate and a restore.
    let _ = ops::seal_existing_databases(srv);
    check("after a start", now(&r) == want && as_owner().is_ok(), "", f);
    std::fs::write(k2_core::workspace_dot_dir(std::path::Path::new(&r.a.path)).join("db/migrations/0001_init.sql"), "CREATE TABLE notes (id int); DROP FUNCTION k2.platform_roles();").unwrap();
    ops::migrate_db(srv, &r.secrets, &r.a.id, Some("jobs"), &r.a.path, None).unwrap_or_else(|e| panic!("migrate: {e:?}"));
    check("after a migrate, also one that drops it", now(&r) == want && as_owner().is_ok(), "", f);
    let (v, _) = ops::dump_db(srv, &r.secrets, &r.a.id, Some("jobs"), &r.a.path, Some("jobs.dump")).unwrap_or_else(|e| panic!("dump: {e:?}"));
    ops::restore_db(srv, &r.secrets, &r.a.id, Some("jobs"), &r.a.path, v["path"].as_str().unwrap()).unwrap_or_else(|e| panic!("restore: {e:?}"));
    check("after a restore", now(&r) == want && as_owner().is_ok(), "", f);

    // Changes are in the history.
    r.connect_app(&r.a, "my-shop", "jobs", 2);
    ops::revoke_access(srv, None, "jobs", &r.b.id).expect("unshare");
    let h = record::history(&r.db_id("jobs"), 500).unwrap();
    let line = |op: &str, role: &str| h.iter().filter(|s| s["operation"] == op && s["role"] == role).count();
    for (op, role) in [
        ("platform.added", "jobs_app_my_shop"),
        ("platform.added", "jobs_app_my_shop__g1"),
        ("platform.added", "jobs_authenticator"),
        ("platform.added", "jobs__inspect"),
        ("platform.added", theirs.as_str()),
        ("platform.added", "jobs_app_my_shop__g2"),
        ("platform.removed", "jobs_app_my_shop__g1"),
        ("platform.removed", theirs.as_str()),
    ] {
        check(&format!("the history has one line: {op} {role}"), line(op, role) == 1, line(op, role), f);
    }

    // The test database's long names.
    ops::create_test_database(srv, &r.secrets, &r.a.id, 9, None).unwrap_or_else(|e| panic!("test db: {e:?}"));
    let test = Ask { db: None, test: true, ..r.jobs() };
    let v = ok(steps::add(test, &add("a2345678901234567890")));
    let real = v["realName"].as_str().unwrap().to_string();
    check("a name too long is cut, and the role is there", real.len() <= 63 && real.contains("_r_") && !srv.su("postgres", &format!("SELECT 1 FROM pg_roles WHERE rolname = '{real}';")).is_empty(), &real, f);
    ops::drop_test_database(srv, &r.a.id).expect("drop the test database");
    check("dropping the test database takes its roles too", srv.su("postgres", &format!("SELECT 1 FROM pg_roles WHERE rolname = '{real}';")).is_empty(), "", f);

    assert!(fails.is_empty(), "{} failed:\n{}", fails.len(), fails.join("\n"));
}

/// Rights on tables, as `--read`, `--write` and `--no-access` give them:
/// what the login can then do, not only what the catalog says.
#[test]
#[ignore = "runs only with REALPG_DBROLES=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_rights_on_tables() {
    let r = rig(5489, "rd5");
    let srv = r.srv;
    let mut fails = Vec::new();
    let f = &mut fails;
    let want = |read: &str, write: &str, none: &str| Want::of(read, write, none).unwrap();
    let does = |who: &str, sql: &str| r.as_login(who, "jobs", sql).is_ok();
    let reads = |who: &str, t: &str| does(who, &format!("SELECT count(*) FROM {t};"));
    srv.su(
        "jobs",
        "SET ROLE jobs_migrator;\n\
         CREATE TABLE public.orders (id serial PRIMARY KEY, note text); CREATE TABLE public.invoices (id int);\n\
         CREATE TABLE public.guarded (id int); ALTER TABLE public.guarded ENABLE ROW LEVEL SECURITY; INSERT INTO public.guarded VALUES (1);\n\
         CREATE SCHEMA app; CREATE TABLE app.items (id int); CREATE VIEW app.recent AS SELECT id FROM public.orders;\n\
         CREATE TABLE app.invoices (id int);\n\
         RESET ROLE; CREATE TABLE public.of_postgres (id int);",
    );

    // The reporting tool: reads everything, now and later.
    let v = ok(steps::add(r.jobs(), &Add { tables: want("all", "", ""), ..login("reporting") }));
    let said = v["lines"].as_array().unwrap().iter().filter_map(Value::as_str).collect::<Vec<_>>().join("\n");
    check("it reads every table and view", ["orders", "invoices", "app.items", "app.recent", "app.invoices"].iter().all(|t| reads("reporting", t)), &v, f);
    check("and changes none", !does("reporting", "INSERT INTO orders (note) VALUES ('x');") && !does("reporting", "DELETE FROM app.items;"), "", f);
    check("not the platform's own tables, nor the superuser's", !reads("reporting", "_k2_migrations") && !reads("reporting", "of_postgres"), "", f);
    srv.su("jobs", "SET ROLE jobs_migrator; CREATE TABLE public.later (id int); CREATE SCHEMA newer; CREATE TABLE newer.t (id int);");
    check("also a table made later, and one in a new schema", reads("reporting", "later") && reads("reporting", "newer.t"), "", f);
    check("the answer has the SQL with the real name", said.contains("GRANT SELECT ON TABLE") && said.contains("TO \"jobs__reporting\";") && said.contains("The same SQL works in a migration."), &said, f);
    check("and says where a row rule gives it nothing", said.contains("give it nothing yet on: guarded."), &said, f);
    let rows = r.as_login("reporting", "jobs", "SELECT count(*) FROM guarded;");
    check("which is so", rows.as_deref() == Ok(&["0".to_string()]), &rows, f);
    let again = ok(steps::set(r.jobs(), &Set { tables: want("all", "", ""), ..set("reporting") }));
    check("the same again does nothing", again["noop"] == true, &again, f);

    // That SQL, as a migration has it: run by the migrator, for another role.
    ok(steps::add(r.jobs(), &login("byhand")));
    let bare = ok(steps::add(r.jobs(), &login("bare")));
    check("a login without rights is told how to get them", bare["lines"].to_string().contains("--read all"), &bare, f);
    let sql: String = v["sql"].as_array().unwrap().iter().filter_map(Value::as_str).map(|s| format!("{}\n", s.replace("jobs__reporting", "jobs__byhand"))).collect();
    let ran = srv.script("jobs_migrator", "jobs", &sql);
    check("the same SQL works as the migrator", ran.is_ok() && reads("byhand", "app.items"), &ran, f);
    srv.su("jobs", "SET ROLE jobs_migrator; CREATE TABLE app.later_still (id int);");
    check("for later tables too", reads("byhand", "app.later_still"), "", f);

    // Dropped and made again, a table that was kept out is a new table.
    ok(steps::set(r.jobs(), &Set { tables: want("", "", "app.invoices"), ..set("byhand") }));
    let out = !reads("byhand", "app.invoices");
    srv.su("jobs", "SET ROLE jobs_migrator; DROP TABLE app.invoices; CREATE TABLE app.invoices (id int);");
    check("kept out until it is made again, as the answer says", out && reads("byhand", "app.invoices"), "", f);

    // One taken out, one it may change.
    let v = ok(steps::set(r.jobs(), &Set { tables: want("", "orders", "invoices"), ..set("reporting") }));
    check("no access means none", !reads("reporting", "invoices") && reads("reporting", "app.invoices"), &v, f);
    check("write covers the sequence behind a serial column", does("reporting", "INSERT INTO orders (note) VALUES ('x');") && does("reporting", "DELETE FROM orders;"), &v, f);
    let l = ok(list::list(r.jobs(), false));
    let on = |l: &Value, n: &str| l["roles"].as_array().unwrap().iter().find(|x| x["name"] == n).map(|x| x["tables"].clone()).unwrap_or_default();
    check("the list counts them", on(&l, "reporting")["writes"] == 1 && on(&l, "reporting")["reads"].as_i64() == on(&l, "reporting")["of"].as_i64().map(|n| n - 1) && on(&l, "bare")["reads"] == 0, &l["roles"], f);
    check("and says it in a column", l["lines"].to_string().contains("TABLES") && l["lines"].to_string().contains("writes 1 table"), &l["lines"], f);
    ok(steps::set(r.jobs(), &Set { tables: want("orders", "", ""), ..set("reporting") }));
    check("read after write is read alone", reads("reporting", "orders") && !does("reporting", "INSERT INTO orders (note) VALUES ('x');"), "", f);

    // An owner role that comes later: its tables count in, old and new.
    let v = ok(steps::add(r.jobs(), &Add { owner: true, ..add("owner") }));
    check("the roles that may use every table are named", v["lines"].to_string().contains("reporting may use every table"), &v, f);
    srv.su("jobs", "SET ROLE jobs__owner; CREATE SCHEMA shop; CREATE TABLE shop.t (id int); CREATE TABLE shop.u (id int);");
    check("its new tables are in", reads("reporting", "shop.t"), "", f);
    let v = ok(steps::set(r.jobs(), &Set { tables: want("shop.t", "", ""), ..set("bare") }));
    check("one of its tables, and whose it is to give in SQL", reads("bare", "shop.t") && !reads("bare", "shop.u") && v["lines"].to_string().contains("Those of jobs__owner are that role's to give."), &v, f);
    ok(steps::set(r.jobs(), &Set { tables: want("all", "", ""), ..set("bare") }));
    srv.su("jobs", "SET ROLE jobs__owner; CREATE TABLE shop.v (id int); SET ROLE jobs_migrator; CREATE TABLE public.w (id int);");
    check("all of both", reads("bare", "shop.u") && reads("bare", "shop.v") && reads("bare", "w"), "", f);

    // Everything back; with names it means only these.
    ok(steps::set(r.jobs(), &Set { tables: want("app.items", "", "all"), ..set("bare") }));
    srv.su("jobs", "SET ROLE jobs_migrator; CREATE TABLE public.x (id int); CREATE TABLE app.x (id int); SET ROLE jobs__owner; CREATE TABLE shop.x (id int);");
    check("only the one that was named", reads("bare", "app.items") && ["orders", "x", "app.x", "shop.t", "shop.x"].iter().all(|t| !reads("bare", t)), "", f);
    ok(steps::set(r.jobs(), &Set { tables: want("", "", "all"), ..set("bare") }));
    let left = srv.su("jobs", "SELECT count(*) FROM pg_shdepend WHERE refobjid = 'jobs__bare'::regrole AND dbid = (SELECT oid FROM pg_database WHERE datname = 'jobs') AND deptype = 'a';");
    check("no right of its own is left in the database", left == ["0"], &left, f);

    // What is refused, and changes nothing.
    let was = srv.su("jobs", "SELECT relacl::text FROM pg_class WHERE relacl IS NOT NULL ORDER BY oid;");
    for (name, w, c) in [
        ("reporting", want("orders,nothing", "", ""), "table_not_found"),
        ("reporting", want("", "", "items"), "table_not_found"),
        ("reporting", want("of_postgres", "", ""), "table_not_yours"),
        ("reporting", want("_k2_migrations", "", ""), "table_not_found"),
        ("owner", want("shop.t", "", ""), "usage"),
        ("app:shop", want("all", "", ""), "usage"),
    ] {
        let x = steps::set(r.jobs(), &Set { tables: w, ..set(name) });
        check(&format!("{name}: {c}"), code(&x) == c, &x, f);
    }
    let dry = ok(steps::set(Ask { dry_run: true, ..r.jobs() }, &Set { tables: want("", "all", ""), ..set("bare") }));
    check("a dry run shows the SQL and the change, and makes none", dry["lines"].to_string().contains("GRANT SELECT, INSERT") && dry["changeCount"].as_i64() > Some(0), &dry["changeCount"], f);
    let is = srv.su("jobs", "SELECT relacl::text FROM pg_class WHERE relacl IS NOT NULL ORDER BY oid;");
    check("nothing changed", was == is, "", f);

    // As the help says: a login ends its own hanging sessions.
    let end = r.as_login("reporting", "jobs", "SELECT count(pg_terminate_backend(pid)) FROM pg_stat_activity WHERE usename = current_user AND pid <> pg_backend_pid();");
    check("a login may end its own other sessions", end.is_ok(), &end, f);

    assert!(fails.is_empty(), "{} check(s) failed:\n{}", fails.len(), fails.join("\n"));
}

/// A role's name is unique on one cluster only. A drop looks on every one,
/// so it may take only a role that carries its own record's mark; and a
/// move makes the roles anew, without marks, so they are set again.
#[test]
#[ignore = "runs only with REALPG_DBROLES=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_a_drop_takes_only_its_own_roles_and_a_move_marks_them_again() {
    let r = rig(5491, "rd7");
    let srv = r.srv;
    let mut fails = Vec::new();
    let f = &mut fails;
    let mark = |role: &str| srv.su("postgres", &format!("SELECT coalesce(shobj_description(oid, 'pg_authid'), 'none') FROM pg_roles WHERE rolname = '{role}';"));
    for n in ["mine", "theirs", "byhand"] {
        ok(steps::add(r.jobs(), &Add { exact_name: Some(format!("app_{n}")), ..add(n) }));
    }
    let own = mark("app_mine");
    // As after a move: the same roles, made anew without their marks.
    srv.su("postgres", "COMMENT ON ROLE app_mine IS NULL; COMMENT ON ROLE app_theirs IS 'k2:dbrole:another'; COMMENT ON ROLE app_byhand IS 'made by hand';");
    let cl = ops::cluster_of("jobs").unwrap();
    let there: Vec<String> = ["app_mine", "app_theirs", "app_byhand"].map(String::from).to_vec();
    let strangers = super::strangers(srv, &cl, &r.db_id("jobs"), &there).unwrap();
    check("roles there that aren't the database's are named before a move", strangers == ["app_byhand", "app_mine", "app_theirs"], &strangers, f);
    super::mark_moved(srv, &cl, &r.db_id("jobs"), &there).unwrap_or_else(|e| panic!("marks: {e:?}"));
    check("a moved role has its mark again", mark("app_mine") == own && own[0].starts_with("k2:dbrole:"), mark("app_mine"), f);
    check("a mark of someone else's is left", mark("app_theirs") == ["k2:dbrole:another"] && mark("app_byhand") == ["made by hand"], "", f);
    // These two stand for roles of the same name on another cluster, with
    // no rights yet, which nothing but the mark would protect.
    let v = ops::drop_database(srv, &r.a.id).unwrap_or_else(|e| panic!("drop: {e:?}"));
    check("the drop takes its own role", mark("app_mine").is_empty(), &v, f);
    check("never another database's of the same name", mark("app_theirs").len() == 1, &v, f);
    check("nor one made by hand", mark("app_byhand").len() == 1, &v, f);
    check("and says it kept none of its own", v["ownRolesKept"] == json!([]), &v, f);
    assert!(fails.is_empty(), "{} check(s) failed:\n{}", fails.len(), fails.join("\n"));
}
