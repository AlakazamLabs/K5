//! Real Postgres: the list of K2's own roles says the same in Rust and in
//! SQL, and a database's bind role is bound again only while it is a plain
//! one, judged and granted in one statement.
//!
//! `#[ignore]`: REALPG_OWNROLES=1 and a Postgres server's binaries
//! (`REALPG_BIN`), as an ordinary user, on 16 and on 17. It makes its own
//! throwaway server under `/tmp` on the job's port for it (5487 alone).

use super::own_roles::tests::{names, records};
use super::own_roles::K2Roles;
use super::*;
use crate::secrets::MemSecretStore;
use crate::test_pg::{check, Server};

/// Its own server's port, in the compute job's own range.
static PORT: k2_core::test_env::JobPort = k2_core::test_env::JobPort::new(5487);

fn held(srv: &Server, login: &str) -> Vec<String> {
    srv.su("postgres", &format!("SELECT g.rolname FROM pg_auth_members m JOIN pg_roles g ON g.oid = m.roleid JOIN pg_roles l ON l.oid = m.member WHERE l.rolname = '{login}' ORDER BY 1;"))
}

#[test]
#[ignore = "runs only with REALPG_OWNROLES=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_one_list_and_a_bind_role_judged_as_it_is_granted() {
    assert_eq!(std::env::var("REALPG_OWNROLES").as_deref(), Ok("1"), "REALPG_OWNROLES=1 marks the throwaway job");
    let (srv, _stop) = Server::start(*PORT, "own");
    let major = srv.major();
    if let Ok(want) = std::env::var("REALPG_MAJOR") {
        assert_eq!(want, major.to_string(), "the server the job asked for");
    }
    eprintln!("server: Postgres {major}");
    let _home = k2_core::test_env::TempHome::new();
    let _g = crate::sql_server_test_lock();
    let mut f: Vec<String> = Vec::new();
    {
        let _db = records();
        let k2 = K2Roles::load().expect("the records");
        for (name, made, _) in names() {
            let said = srv.su("postgres", &format!("SELECT {} FROM (SELECT {}::name AS n) x;", crate::ops::settle::k2_role_sql("x.n").expect("the one answer"), pg_quote_literal(&name)));
            check(&format!("{name}: SQL and Rust agree"), said == [if made { "t" } else { "f" }] && k2.holds(&name) == made, &said, &mut f);
        }
    }

    let _db = k2_core::db::scoped_for_test();
    let _ = crate::host::ensure_standalone_test_vault();
    {
        let h = k2_core::db::shared();
        let conn = h.lock();
        conn.execute("DELETE FROM sql_server", []).unwrap();
        conn.execute("INSERT INTO sql_server (id, status, installed_major, listen, updated_at) VALUES (1, 'running', ?1, 'localhost', 1)", [major as i64]).unwrap();
        conn.execute("INSERT INTO projects (id, name, path) VALUES ('0d2f7f0e-0000-4000-8000-00000000000b', 'own', '/tmp/own')", []).unwrap();
    }
    let on = |run: &dyn Fn() -> Result<serde_json::Value, OpsError>| crate::routes::with_test_ops(srv, run);
    let pid = "0d2f7f0e-0000-4000-8000-00000000000b";
    let secrets = MemSecretStore::default();
    let db = on(&|| create_database(srv, &secrets, pid, 1, None, None)).expect("create")["name"].as_str().expect("name").to_string();
    let agent = agent_login_for(&active_row_by_name(&db).expect("its record"));
    let bind = |role: &str| on(&|| bind_role(srv, Some(&db), None, role));
    let recorded = || active_row_by_name(&db).expect("its record").bind_role;
    let record = |role: &str| {
        k2_core::db::shared().lock().execute("UPDATE sql_databases SET bind_role = ?1 WHERE name = ?2", [role, &db]).expect("an earlier record");
    };

    // A new name is made and granted; one that exists, or is kept, is not.
    let r = bind("desk_rw");
    check("a new role is bound", r.is_ok() && held(srv, &agent) == ["desk_rw"] && recorded().as_deref() == Some("desk_rw"), (&r, held(srv, &agent)), &mut f);
    srv.su("postgres", "CREATE ROLE there; CREATE ROLE support_agent; CREATE ROLE anon;");
    for (role, code) in [("there", "bind_role_taken"), ("later_agent", "usage"), ("anon", "usage"), ("pg_read_all_data", "usage")] {
        let r = bind(role);
        let gone = srv.su("postgres", "SELECT count(*) FROM pg_roles WHERE rolname = 'later_agent';");
        check(&format!("{role}: {code}, nothing changed"), r.as_ref().is_err_and(|e| e.code() == code) && held(srv, &agent) == ["desk_rw"] && gone == ["0"], (&r, held(srv, &agent)), &mut f);
    }

    // An owner's role that only looks like one of ours, bound earlier.
    srv.su("postgres", &format!("GRANT support_agent TO \"{agent}\";"));
    record("support_agent");
    let r = bind("support_agent");
    check("bound again: support_agent", r.is_ok() && held(srv, &agent).contains(&"support_agent".to_string()), (&r, held(srv, &agent)), &mut f);

    // The role is being changed while it is bound again: the bind waits, and
    // judges what it has become.
    for (change, what) in [("ALTER ROLE support_agent CREATEROLE", "CREATEROLE"), ("GRANT pg_monitor TO support_agent", "pg_monitor")] {
        srv.su("postgres", &format!("REVOKE support_agent FROM \"{agent}\";"));
        let sql = format!("BEGIN; {change}; SELECT pg_sleep(3), 'changing'; COMMIT;");
        let changing = std::thread::spawn(move || srv.su("postgres", &sql));
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while srv.su("postgres", "SELECT count(*) FROM pg_stat_activity WHERE query LIKE '%changing%' AND wait_event = 'PgSleep';") != ["1"] {
            assert!(std::time::Instant::now() < until, "the change is under way");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let r = bind("support_agent");
        changing.join().expect("the change");
        check(
            &format!("{change}: refused, not granted, still on record"),
            r.as_ref().is_err_and(|e| e.code() == "bind_role_power" && e.hint().contains(what)) && !held(srv, &agent).contains(&"support_agent".to_string()) && recorded().as_deref() == Some("support_agent"),
            (&r, held(srv, &agent)),
            &mut f,
        );
        srv.su("postgres", "ALTER ROLE support_agent NOCREATEROLE; REVOKE pg_monitor FROM support_agent;");
    }

    // A role that is, or is a member of, one of K5's (an inspect role by its
    // mark), the Supabase layer's or the server's: never bound.
    srv.su("postgres", &format!(
        "CREATE ROLE service_role NOLOGIN; CREATE ROLE k2_x NOLOGIN; CREATE ROLE peek NOLOGIN; COMMENT ON ROLE peek IS 'k2:platform:inspect:{db}';\n\
         CREATE ROLE via_layer NOLOGIN; GRANT service_role TO via_layer; CREATE ROLE via_peek NOLOGIN; GRANT peek TO via_peek;\n\
         CREATE ROLE via_server NOLOGIN; GRANT k2_x TO via_server;"
    ));
    for (role, what) in [("via_layer", "Supabase layer"), ("via_peek", "made"), ("via_server", "server")] {
        record(role);
        let r = bind(role);
        check(
            &format!("{role}: refused for what it reaches ({what})"),
            r.as_ref().is_err_and(|e| e.code() == "bind_role_power" && e.hint().contains(what)) && !held(srv, &agent).contains(&role.to_string()),
            (&r, held(srv, &agent)),
            &mut f,
        );
    }
    record("desk_rw");

    // A grant's role: fine when it is recorded for this database's own
    // workspace and held directly; another workspace's is listed.
    let (other, third) = ("0d2f7f0e-0000-4000-8000-00000000000c", "0d2f7f0e-0000-4000-8000-00000000000d");
    {
        let h = k2_core::db::shared();
        let conn = h.lock();
        for id in [other, third] {
            conn.execute("INSERT INTO projects (id, name, path) VALUES (?1, ?1, '/tmp/' || ?1)", [id]).unwrap();
        }
    }
    let shared = on(&|| create_database(srv, &secrets, other, 1, None, None)).expect("create")["name"].as_str().expect("name").to_string();
    let shared_id = active_row_by_name(&shared).expect("its record").id;
    {
        let h = k2_core::db::shared();
        let conn = h.lock();
        for to in [pid, third] {
            conn.execute("INSERT INTO sql_grants (database_id, project_id, level, created_at, updated_at) VALUES (?1, ?2, 'read', 1, 1)", [&shared_id, to]).unwrap();
        }
    }
    let (mine, theirs) = (groups::group_role(&shared, pid), groups::group_role(&shared, third));
    srv.su("postgres", &format!("CREATE ROLE \"{mine}\" NOLOGIN; CREATE ROLE \"{theirs}\" NOLOGIN; GRANT \"{mine}\", \"{theirs}\" TO \"{agent}\";"));
    let (listed, unread) = crate::routes::with_test_ops(srv, || bind_role_check::held_by_databases(srv));
    let roles: Vec<&str> = listed.iter().filter(|h| h["database"] == db.as_str()).filter_map(|h| h["role"].as_str()).collect();
    check("the doctor lists another workspace's grant, not its own", roles == [theirs.as_str()] && unread.is_empty(), (&listed, &unread), &mut f);
    assert!(f.is_empty(), "{} check(s) failed:\n{}", f.len(), f.join("\n"));
}
