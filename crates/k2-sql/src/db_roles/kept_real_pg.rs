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
use crate::test_pg::check;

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
