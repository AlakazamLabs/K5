//! Real Postgres: the roles a workspace's agent made for its database, and
//! an App it joined to one, when the database is switched to an earlier
//! moment and back.

use super::*;
use crate::db_roles::steps::{self, Add, Ask, Join, Set};
use crate::db_roles::{as_recorded, list, record, StepError};
use k2_vault::SecretStore as _;

const JOBS: &str = "jobs";

/// What the vault keeps for `db run --role server`.
fn url(x: &Fx) -> String {
    url_of(x, "server")
}
fn url_of(x: &Fx, role: &str) -> String {
    let v = crate::host::ensure_standalone_test_vault();
    let at = k2_vault::Selector::user(k2_vault::Scope::workspace(&x.a.id), format!("{}_DATABASE_URL", role.to_uppercase()));
    let got = v.resolve(&at, k2_vault::Use::System, &k2_vault::Requester::System("db".into())).unwrap_or_else(|e| panic!("the URL: {}", e.hint));
    String::from_utf8_lossy(got.value.expose()).into_owned()
}

/// The copy is handed over as a real restore is: every login off. A role,
/// what it may do, who is in it and the App joined to it are there as they
/// were at that moment; a login is on again after `db role password`. A
/// role made since then isn't there, and the next step says so and what to
/// run. Back on the first copy everything is as it was left.
#[test]
#[ignore = "runs only with REALPG_RESTORE=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_an_agents_roles_go_with_a_switch_and_back() {
    let _g = crate::sql_server_test_lock();
    let x = fx();
    let mut f = Vec::new();
    x.create(JOBS);
    x.migrate(JOBS, "0001_init", "CREATE TABLE notes (id int); INSERT INTO notes VALUES (1);");
    {
        let h = k2_core::db::shared();
        let c = h.lock();
        c.execute("UPDATE projects SET db_agent_access = 'write' WHERE id = ?1", [&x.a.id]).unwrap();
        c.execute("DELETE FROM apps WHERE app_id = 'shop'", []).unwrap();
        c.execute("INSERT INTO apps (app_id, service_id, owner_workspace, state, created_by, created_at, updated_at) VALUES ('shop', 'svc-shop', ?1, 'running', 'x', 1, 1)", [&x.a.id]).unwrap();
    }
    let id = record::id_of(JOBS);
    let ask = || Ask { ops: x.rig, secrets: &x.secrets, project_id: &x.a.id, path: &x.a.path, db: Some(JOBS), test: false, dry_run: false };
    let step = |r: Result<Value, StepError>| r.unwrap_or_else(|e| panic!("{e:?}"));
    let add = |name: &str, login: bool| Add { name: name.into(), login, tables: crate::db_roles::rights::Want::of("", if login { "all" } else { "" }, "").unwrap(), ..Add::default() };
    let join = |member: &str, role: &str| Join { role: role.into(), member: member.into(), inherit: true, can_set: true };
    let (group, _) = connect_to(&x, JOBS, &x.a, "shop");
    k2_core::db::shared().lock().execute("UPDATE app_db_connections SET database_id = ?1 WHERE app_id = 'shop'", [&id]).unwrap();
    x.on(|| {
        step(steps::add(ask(), &add("server", true)));
        step(steps::add(ask(), &add("crew", false)));
        step(steps::join(ask(), &join("server", "crew")));
        step(steps::join(ask(), &join("app:shop", "crew")));
    });
    let real = |name: &str| record::role(&id, name).unwrap().unwrap_or_else(|| panic!("no record of {name}")).pg_role;
    let (server, crew) = (real("server"), real("crew"));
    let marked = |srv: &Server| srv.su("postgres", "SELECT rolname FROM pg_roles WHERE shobj_description(oid, 'pg_authid') LIKE 'k2:dbrole:%' ORDER BY 1;");
    let in_crew = |srv: &Server| srv.su("postgres", &format!("SELECT pg_get_userbyid(member) FROM pg_auth_members WHERE roleid = '{crew}'::regrole ORDER BY 1;"));
    let both = {
        let mut v = vec![server.clone(), group.clone()];
        v.sort();
        v
    };
    let reads = || {
        let u = url(&x);
        run(&format!("{}/psql", bin()), &["-X", "-q", "-tA", "-d", &u, "-c", "SELECT count(*) FROM notes;"], &[], None)
    };
    check("before: its login reads, and both are in the group", reads().as_deref() == Ok("1") && in_crew(x.rig.main) == both, (reads(), in_crew(x.rig.main)), &mut f);

    let stop_copy = copy_now(&x, true);
    // Since that moment: one more role.
    x.on(|| step(steps::add(ask(), &add("later", false))));
    let switch = |to: &str| x.on(|| crate::switch::switch(x.rig, &x.secrets, JOBS, to, true, "owner")).map_err(|e| format!("{e:?}"));

    let v = switch("stcopy");
    check("the switch answers ok", v.as_ref().is_ok_and(|v| v["ok"] == json!(true)), format!("{v:?}"), &mut f);
    check("and names the login to turn on", v.as_ref().is_ok_and(|v| v["roleLogins"] == json!(["server"])), format!("{v:?}"), &mut f);
    let copy = &x.rig.copy;
    check("there: the roles of that moment, with their marks", marked(copy) == [crew.clone(), server.clone()], marked(copy), &mut f);
    check("the login and the App are still in the group", in_crew(copy) == both, in_crew(copy), &mut f);
    let can = copy.su("postgres", &format!("SELECT rolcanlogin FROM pg_roles WHERE rolname = '{server}';"));
    check("the login is off", can == ["f"] && reads().is_err(), (&can, reads()), &mut f);
    let on = x.on(|| steps::new_password(ask(), "server"));
    check("a new password turns it on", on.is_ok() && reads().as_deref() == Ok("1") && url(&x).contains(&format!(":{}/", *COPY_PORT)), (&on, reads()), &mut f);
    let gone = x.on(|| steps::join(ask(), &join("server", "later")));
    check("a role made since isn't there, and it says what to run", gone.as_ref().is_err_and(|e| e.code == "role_missing" && e.hint.contains("db role drop later --yes")), &gone, &mut f);
    let again = x.on(|| steps::drop(ask(), "later", true, false).and_then(|_| steps::add(ask(), &add("later", false))));
    check("dropped and added again, it is", again.is_ok() && marked(copy).len() == 3, (&again, marked(copy)), &mut f);
    let dump = x.on(|| ops::dump_before_removal(x.rig, &x.secrets, &x.a.id, JOBS, &x.a.path, &|_| {}));
    check("the dump before a removal of people is made with the roles there", dump.is_ok(), dump.as_ref().map(|_| ()).map_err(|e| e.hint().to_string()), &mut f);

    let v = switch("stmain");
    check("the switch back answers ok", v.as_ref().is_ok_and(|v| v["ok"] == json!(true)), format!("{v:?}"), &mut f);
    check("back: the login and the App are in the group", in_crew(x.rig.main) == both, in_crew(x.rig.main), &mut f);
    let on = x.on(|| steps::new_password(ask(), "server"));
    check("and the login works after a new password", on.is_ok() && reads().as_deref() == Ok("1") && url(&x).contains(&format!(":{}/", *PORT)), (&on, reads()), &mut f);
    drop(stop_copy);
    done(x, vec![], f);
}

/// Nothing on the copy may do more than the record says, both ways: a role
/// dropped since is dropped there, a login turned off is off, one taken out
/// of a group is out, and connections are at most as many. One that can't be
/// dropped is shut, and both the answer and the check name it. A role
/// somebody made by hand under the same name stays as it is. Each login
/// works on the copy until the switch.
#[test]
#[ignore = "runs only with REALPG_RESTORE=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_a_copy_lets_no_role_do_more_than_the_record_says() {
    let _g = crate::sql_server_test_lock();
    let x = fx();
    let mut f = Vec::new();
    x.create(JOBS);
    x.migrate(JOBS, "0001_init", "CREATE TABLE notes (id int); INSERT INTO notes VALUES (1);");
    k2_core::db::shared().lock().execute("UPDATE projects SET db_agent_access = 'write' WHERE id = ?1", [&x.a.id]).unwrap();
    let ask = || Ask { ops: x.rig, secrets: &x.secrets, project_id: &x.a.id, path: &x.a.path, db: Some(JOBS), test: false, dry_run: false };
    let step = |r: Result<Value, StepError>| r.unwrap_or_else(|e| panic!("{e:?}"));
    let row = ops::target_row(&x.a.id, Some(JOBS)).unwrap();
    x.on(|| {
        for way in ["a", "b"] {
            for name in ["old", "quiet", "stuck", "hand", "less"] {
                step(steps::add(ask(), &Add { name: format!("{way}{name}"), login: true, tables: crate::db_roles::rights::Want::of("", "all", "").unwrap(), ..Add::default() }));
            }
            step(steps::add(ask(), &Add { name: format!("{way}side"), ..Add::default() }));
            step(steps::join(ask(), &Join { role: format!("{way}side"), member: format!("{way}quiet"), inherit: true, can_set: true }));
        }
        step(steps::add(ask(), &Add { name: "server".into(), login: true, connections: Some(9), ..Add::default() }));
        for way in ["a", "b"] {
            step(steps::join(ask(), &Join { role: format!("{way}side"), member: "server".into(), inherit: true, can_set: true }));
        }
    });
    // As they were: the address each has, on either server.
    let on = |u: &str, port: u16| {
        let (head, tail) = (&u[..u.rfind(':').unwrap()], &u[u.rfind('/').unwrap()..]);
        format!("{head}:{port}{tail}")
    };
    let urls: std::collections::BTreeMap<String, String> =
        ["aold", "aquiet", "astuck", "bold", "bquiet", "bstuck"].iter().map(|n| (n.to_string(), url_of(&x, n))).collect();
    let gets_in = |name: &str, port: u16| run(&format!("{}/psql", bin()), &["-X", "-q", "-w", "-tA", "-d", &on(&urls[name], port), "-c", "SELECT count(*) FROM notes;"], &[], None).as_deref() == Ok("1");

    // In one of Postgres's own roles there, and taken out of it since.
    x.rig.main.su("postgres", "GRANT pg_monitor TO jobs__server;");
    let stop_copy = copy_now(&x, false);
    x.on(|| step(steps::leave(ask(), "server", "pg_monitor")));
    // The copy is open all along; the roles are changed where the database
    // is, and on the other server two are changed by hand.
    let change = |way: &str, port: u16, here: &Server, there: &Server| {
        for name in ["old", "quiet", "stuck"] {
            assert!(gets_in(&format!("{way}{name}"), port), "{way}{name} gets in on {port} to begin with");
        }
        x.on(|| {
            step(steps::drop(ask(), &format!("{way}old"), true, false));
            step(steps::set(ask(), &Set { name: format!("{way}quiet"), login: Some(false), ..Set::default() }));
            step(steps::drop(ask(), &format!("{way}stuck"), true, false));
            // In one of Postgres's own roles, out of it, and then dropped.
            here.su("postgres", &format!("GRANT pg_monitor TO jobs__{way}hand;"));
            step(steps::leave(ask(), &format!("{way}hand"), "pg_monitor"));
            step(steps::drop(ask(), &format!("{way}hand"), true, false));
            step(steps::leave(ask(), "server", &format!("{way}side")));
            // Rights taken away, and rights taken away and given back.
            let rights = |name: &str, write: &str, none: &str| step(steps::set(ask(), &Set { name: name.into(), tables: crate::db_roles::rights::Want::of("", write, none).unwrap(), ..Set::default() }));
            rights(&format!("{way}less"), "", "notes");
            rights("server", "", "notes");
            rights("server", "notes", "");
        });
        let open = there.su("postgres", &format!("SELECT datallowconn FROM pg_database WHERE datname = '{JOBS}';")) == ["t"];
        there.su("postgres", &format!("ALTER DATABASE {JOBS} ALLOW_CONNECTIONS true;"));
        there.su(JOBS, &format!(
            "CREATE TABLE public.{way}kept (id int); ALTER TABLE public.{way}kept OWNER TO jobs__{way}stuck;\n\
             DROP OWNED BY jobs__{way}hand; DROP ROLE jobs__{way}hand; CREATE ROLE jobs__{way}hand LOGIN PASSWORD 'by-hand'; GRANT pg_monitor TO jobs__{way}hand;"
        ));
        there.su("postgres", &format!("ALTER DATABASE {JOBS} ALLOW_CONNECTIONS {open};"));
    };
    let attr = |srv: &Server, name: &str| srv.su("postgres", &format!("SELECT rolcanlogin || ' ' || (rolpassword IS NOT NULL) || ' ' || (SELECT count(*) FROM pg_auth_members m WHERE a.oid IN (m.roleid, m.member)) FROM pg_authid a WHERE rolname = 'jobs__{name}';"));
    let inside = |srv: &Server, member: &str, role: &str| srv.su("postgres", &format!("SELECT pg_has_role('jobs__{member}', 'jobs__{role}', 'MEMBER');")) == ["t"];
    let as_recorded_there = |way: &str, port: u16, there: &Server, v: &Result<Value, String>, f: &mut Vec<String>| {
        let said = v.as_ref().map(|v| v["rolesAsRecorded"].to_string()).unwrap_or_default();
        check(&format!("{way}: the switch answers ok"), v.as_ref().is_ok_and(|v| v["ok"] == json!(true)), format!("{v:?}"), f);
        check(&format!("{way}: a dropped role is dropped"), attr(there, &format!("{way}old")).is_empty() && !gets_in(&format!("{way}old"), port) && said.contains(&format!("{way}old was dropped")), (attr(there, &format!("{way}old")), &said), f);
        check(&format!("{way}: a login that was turned off is off"), attr(there, &format!("{way}quiet")) == ["false false 1"] && !gets_in(&format!("{way}quiet"), port) && said.contains(&format!("{way}quiet's login was turned off")), (attr(there, &format!("{way}quiet")), &said), f);
        check(&format!("{way}: one that can't be dropped is shut, and it is said"), attr(there, &format!("{way}stuck")) == ["false false 0"] && !gets_in(&format!("{way}stuck"), port) && said.contains(&format!("DROP ROLE \\\"jobs__{way}stuck\\\";")), (attr(there, &format!("{way}stuck")), &said), f);
        check(&format!("{way}: a role by hand of that name stays, and stays in what it is in"), attr(there, &format!("{way}hand")) == ["true true 1"] && !said.contains(&format!("{way}hand")), (attr(there, &format!("{way}hand")), &said), f);
        check(&format!("{way}: a membership taken away is"), !inside(there, "server", &format!("{way}side")) && inside(there, &format!("{way}quiet"), &format!("{way}side")) && said.contains("server was taken out of"), &said, f);
        check(&format!("{way}: rights taken away since are said, with what takes them away here"), said.contains(&format!("db role set {way}less --no-access notes")) && !said.contains("db role set server"), &said, f);
        let found = x.on(|| list::list(ask(), true)).map(|v| v["findings"].to_string());
        check(&format!("{way}: the check names it"), found.as_ref().is_ok_and(|t| t.matches("dropped_but_there").count() == 1 && t.contains(&format!("{way}stuck"))), &found, f);
        // Once more, as after a step that was cut off: nothing else to do.
        let again = as_recorded::no_more_than_recorded(x.rig, &cluster::for_db(JOBS).unwrap(), &row, None);
        check(&format!("{way}: a second time only says what stays"), again.as_ref().is_ok_and(|l| l.len() == 1 && l[0].contains("REASSIGN OWNED BY")), &again, f);
    };
    let switch = |to: &str| x.on(|| crate::switch::switch(x.rig, &x.secrets, JOBS, to, true, "owner")).map_err(|e| format!("{e:?}"));

    change("a", *PORT, x.rig.main, &x.rig.copy);
    x.on(|| step(steps::set(ask(), &Set { name: "server".into(), connections: Some(3), ..Set::default() })));
    check("on the copy they get in until then", ["aold", "aquiet", "astuck"].iter().all(|n| gets_in(n, *COPY_PORT)), "", &mut f);
    let v = switch("stcopy");
    as_recorded_there("a", *COPY_PORT, &x.rig.copy, &v, &mut f);
    let limit = x.rig.copy.su("postgres", "SELECT rolconnlimit FROM pg_roles WHERE rolname = 'jobs__server';");
    let monitors = x.rig.copy.su("postgres", "SELECT pg_has_role('jobs__server', 'pg_monitor', 'MEMBER');");
    check("and it is out of Postgres's own role there too", monitors == ["f"], &monitors, &mut f);
    check("and no more connections than recorded", limit == ["3"], &limit, &mut f);

    // And back, for what changed on the copy. Its own leftover goes first,
    // with the commands the answer gave.
    x.rig.copy.su(JOBS, "REASSIGN OWNED BY jobs__astuck TO jobs_migrator; DROP OWNED BY jobs__astuck; DROP ROLE jobs__astuck;");
    change("b", *COPY_PORT, &x.rig.copy, x.rig.main);
    let live = x.rig.main.su("postgres", "SELECT count(*) FROM pg_authid WHERE rolname IN ('jobs__bold', 'jobs__bquiet', 'jobs__bstuck') AND rolcanlogin AND rolpassword IS NOT NULL;");
    check("on the first server they are logins with their passwords until then", live == ["3"], &live, &mut f);
    let v = switch("stmain");
    as_recorded_there("b", *PORT, x.rig.main, &v, &mut f);
    drop(stop_copy);
    done(x, vec![], f);
}
