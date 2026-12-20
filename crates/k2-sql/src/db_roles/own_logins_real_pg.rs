//! The logins made beside an agent's own (a database's two, a workspace it
//! is shared with, an App's) on a server that writes every statement down:
//! their passwords never reach it, and nothing it keeps holds a password or
//! a verifier. And the names of new databases, which a role's name is built
//! from.
//!
//! `#[ignore]`: it runs only where REALPG_DBROLES=1 is set, with a Postgres
//! server's binaries (`REALPG_BIN`), on a Linux compute node.
//!
//! Run: `bash scripts/test/db-role-drills.sh own` (Postgres 16 and 17).

use super::pg_rules_real_pg::LOG_EVERYTHING;
use crate::ops::{self, AppDbTarget};
use crate::secrets::FileSecretStore;
use crate::test_pg::{check, Server};

static PORT: k2_core::test_env::JobPort = k2_core::test_env::JobPort::new(5489);

fn workspace(name: &str) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    let path = std::env::temp_dir().join(format!("k2-own-{id}")).to_string_lossy().into_owned();
    k2_core::db::shared()
        .lock()
        .execute("INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?4)", rusqlite::params![id, name, path, format!("{name}-{}", &id[..8])])
        .unwrap();
    id
}

#[test]
#[ignore = "runs only with REALPG_DBROLES=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_no_login_of_ours_is_written_down() {
    assert_eq!(std::env::var("REALPG_DBROLES").as_deref(), Ok("1"), "REALPG_DBROLES=1 marks the throwaway job");
    let (srv, _stop) = Server::start_with(*PORT, "rdo", LOG_EVERYTHING);
    eprintln!("Postgres {}", srv.major());
    let _home = k2_core::test_env::TempHome::new();
    let _g = crate::sql_server_test_lock();
    k2_core::db::init_for_tests();
    let _ = crate::host::ensure_standalone_test_vault();
    let mut fails = Vec::new();
    let f = &mut fails;
    {
        let h = k2_core::db::shared();
        let c = h.lock();
        for t in ["sql_grants", "sql_server", "sql_clusters", "sql_databases"] {
            c.execute(&format!("DELETE FROM {t}"), []).unwrap();
        }
        c.execute("INSERT INTO sql_server (id, status, installed_major, listen, updated_at) VALUES (1, 'running', ?1, 'localhost', 1)", [srv.major() as i64]).unwrap();
    }
    srv.su("postgres", "CREATE EXTENSION pg_stat_statements;");
    let secrets = FileSecretStore::default();
    let (a, b) = (workspace("alpha"), workspace("beta"));
    ops::create_database(srv, &secrets, &a, 9, None, Some("jobs")).expect("a database");
    ops::grant_access(srv, &secrets, None, "jobs", &b, "read", false, &[]).unwrap_or_else(|e| panic!("shared: {e:?}"));
    let target = ops::app_db_target(&a, "jobs").expect("the database");
    let app = "app-password-marker-1";
    ops::provision_app_roles(srv, &target, "jobs_app_shop", "jobs_app_shop__g1", app).unwrap_or_else(|e| panic!("an App's login: {e:?}"));
    let who = srv.login("jobs_app_shop__g1", app, "jobs", "SELECT session_user;");
    check("the App's login works with its password", who.as_deref() == Ok(&["jobs_app_shop__g1".to_string()]), &who, f);
    let broken = AppDbTarget { inherit_from: "no_such_role".into(), ..target };
    let e = ops::provision_app_roles(srv, &broken, "jobs_app_shop", "jobs_app_shop__g1", app).map(|_| ());
    check("a step Postgres refuses says so without the password", e.as_ref().is_err_and(|e| !e.hint().contains(app)), &e, f);
    let rotated = ops::rotate_db_role_passwords(srv);
    check("a rotation", rotated.iter().filter(|l| l.ends_with(": rotated")).count() == 2, &rotated, f);

    let row = ops::target_row(&a, Some("jobs")).expect("row");
    let (user, pw) = ops::migrator_creds(&secrets, &row).expect("the migrator's password");
    check("the migrator logs in with the rotated one", srv.login(&user, &pw, "jobs", "SELECT 1;").is_ok(), "", f);
    let quiet = "SET log_statement = 'none'; SET log_min_duration_statement = -1; SET log_min_duration_sample = -1; SET log_transaction_sample_rate = 0; SET debug_print_parse = off; SET pg_stat_statements.track = 'none'; SELECT query FROM pg_stat_statements;";
    for (place, text) in [("the server's log", srv.log()), ("pg_stat_statements", srv.script("postgres", "postgres", quiet).expect("statements").join("\n"))] {
        check(&format!("{place} holds no password"), !text.contains(app) && !text.contains(&pw), text.len(), f);
        check(&format!("{place} holds no verifier"), !text.contains("SCRAM-SHA-256$"), text.len(), f);
    }

    // A role is called `<database>__<name>`: a new database with `__` in its
    // name, or `_` at its end, could make two roles meet in one name.
    for bad in ["a__b", "a_", "a--b"] {
        let e = ops::create_database(srv, &secrets, &a, 9, None, Some(bad)).map(|_| ());
        check(&format!("a new database can't be called {bad}"), e.as_ref().is_err_and(|e| e.code() == "usage"), &e, f);
    }
    // Two keys that differ only in their marks still get names of their own.
    let names: Vec<String> = ["x-y", "x--y", "x-"]
        .iter()
        .map(|id| ops::create_database(srv, &secrets, &a, 9, Some(id), None).map(|v| v["name"].as_str().unwrap_or_default().to_string()).unwrap_or_else(|e| panic!("{id}: {e:?}")))
        .collect();
    check("names made from a key hold neither", names.iter().all(|n| !n.contains("__") && !n.ends_with('_')), &names, f);
    check("and are three", names.iter().collect::<std::collections::BTreeSet<_>>().len() == 3, &names, f);

    assert!(fails.is_empty(), "{} failed:\n{}", fails.len(), fails.join("\n"));
}
