//! The privilege sync, `db grant` and `db revoke` on a database where a role
//! that isn't the migrator owns some tables (a role made to own a model's
//! tables, beside K2's own), on a real Postgres.
//!
//! Run: `bash scripts/test/db-restore-drills.sh owner` (Postgres 16 and 17).
//! Every check prints PASS/FAIL; the test fails if any did.

use crate::ops;
use crate::test_pg::{check, Server};

static PORT: k2_core::test_env::JobPort = k2_core::test_env::JobPort::new(5481);

/// Everything `role` holds by name in the database, `who gave it` at the
/// end, one line each.
fn rights(srv: &Server, db: &str, role: &str) -> Vec<String> {
    srv.su(
        db,
        &format!(
            "SELECT n.nspname || '.' || c.relname || ' ' || string_agg(a.privilege_type, ',' ORDER BY a.privilege_type) || ' by ' || pg_get_userbyid(a.grantor)::text \
               FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace, aclexplode(c.relacl) a \
               WHERE pg_get_userbyid(a.grantee) = '{role}' GROUP BY n.nspname, c.relname, a.grantor \
             UNION ALL SELECT 'schema ' || n.nspname || ' ' || string_agg(a.privilege_type, ',' ORDER BY a.privilege_type) \
               FROM pg_namespace n, aclexplode(n.nspacl) a WHERE pg_get_userbyid(a.grantee) = '{role}' GROUP BY n.nspname \
             UNION ALL SELECT 'new ' || d.defaclobjtype::text || ' of ' || pg_get_userbyid(d.defaclrole) || ' in ' || coalesce(n.nspname, 'any') \
               FROM pg_default_acl d LEFT JOIN pg_namespace n ON n.oid = d.defaclnamespace, aclexplode(d.defaclacl) a \
               WHERE pg_get_userbyid(a.grantee) = '{role}' GROUP BY d.defaclobjtype, d.defaclrole, n.nspname ORDER BY 1;"
        ),
    )
}

#[test]
#[ignore = "runs only with REALPG_OWNER=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_tables_of_another_role_are_passed_over() {
    assert_eq!(std::env::var("REALPG_OWNER").as_deref(), Ok("1"), "REALPG_OWNER=1 marks the throwaway job");
    let (srv, _stop) = Server::start(*PORT, "own");
    let _home = k2_core::test_env::TempHome::new();
    let _g = crate::sql_server_test_lock();
    k2_core::db::init_for_tests();
    let _ = crate::host::ensure_standalone_test_vault();
    {
        let h = k2_core::db::shared();
        let conn = h.lock();
        for t in ["sql_grant_relations", "sql_grants", "sql_server", "sql_clusters", "sql_databases"] {
            conn.execute(&format!("DELETE FROM {t}"), []).unwrap();
        }
        conn.execute(
            "INSERT INTO sql_server (id, status, installed_major, listen, updated_at) VALUES (1, 'running', ?1, 'localhost', 1)",
            [srv.major() as i64],
        )
        .unwrap();
    }
    let secrets = crate::secrets::MemSecretStore::default();
    let mut f = Vec::new();
    let mk = |tag: &str| {
        let dir = std::env::temp_dir().join(format!("k2-own-{tag}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(k2_core::workspace_dot_dir(&dir).join("db/migrations")).unwrap();
        let path = dir.to_string_lossy().into_owned();
        let id = uuid::Uuid::new_v4().to_string();
        k2_core::db::shared()
            .lock()
            .execute(
                "INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?4)",
                [&id, &format!("own-{tag}"), &path, &format!("own{tag}{}", &id[..6])],
            )
            .unwrap();
        (id, path)
    };
    let ((a, path), (b, path_b)) = (mk("a"), mk("b"));
    let on = |run: &dyn Fn() -> Result<serde_json::Value, ops::OpsError>| {
        crate::routes::with_test_ops(srv, run).map_err(|e| e.hint().to_string())
    };
    let migrate = |file: &str, sql: &str| {
        std::fs::write(format!("{path}/.k2/db/migrations/{file}.sql"), sql).unwrap();
        on(&|| ops::migrate(srv, &secrets, &a, &path, None))
    };
    let made = on(&|| ops::create_database(srv, &secrets, &a, 1, None, None)).expect("create");
    let db = made["name"].as_str().unwrap().to_string();
    let (agent, mig, role_b) = (format!("{db}_agent"), format!("{db}_migrator"), ops::default_agent_role(&b));
    // The grant's own role holds its rights; the login uses them.
    let held_b = ops::groups::group_role(&db, &b);
    let grant = |level: &str, rels: &[&str]| {
        let rels: Vec<String> = rels.iter().map(|r| r.to_string()).collect();
        on(&|| ops::grant_access(srv, &secrets, None, &db, &b, level, false, &rels))
    };

    migrate("0001_init", "CREATE TABLE plain (id serial PRIMARY KEY);").expect("migrate");
    let before = rights(srv, &db, &agent);

    // A role of the model's own, with a schema and a table in `public`; and
    // a table of the superuser's, as an extension makes one.
    srv.su(
        &db,
        &format!(
            "CREATE ROLE shop_owner NOLOGIN;\n\
             GRANT CREATE ON DATABASE \"{db}\" TO shop_owner;\nGRANT USAGE, CREATE ON SCHEMA public TO shop_owner;\n\
             SET ROLE shop_owner;\n\
             CREATE SCHEMA shop;\n\
             CREATE TABLE shop.orders (id serial PRIMARY KEY, note text);\n\
             CREATE TABLE shop.costs (id int);\n\
             CREATE TABLE public.ledger (id int);\n\
             CREATE VIEW shop.open_orders AS SELECT id FROM shop.orders;\n\
             CREATE TABLE public._k2_custom (id int); GRANT SELECT ON public._k2_custom TO PUBLIC;\n\
             RESET ROLE;\n\
             CREATE TABLE public.of_postgres (id int);\n\
             CREATE TABLE public.for_all (id int); GRANT SELECT ON public.for_all TO PUBLIC;\n"
        ),
    );

    let r = migrate("0002_more", "CREATE TABLE more (id int);\nCREATE SCHEMA app;\nCREATE TABLE app.tags (id int);");
    check("migrate passes beside another role's table in public", r.is_ok(), &r, &mut f);
    let of_agent = rights(srv, &db, &agent);
    check(
        "the database's login has the migrator's tables, old and new",
        ["public.plain ", "public.plain_id_seq ", "public.more ", "app.tags "].iter().all(|t| of_agent.iter().any(|l| l.starts_with(t)))
            && before.iter().all(|l| of_agent.contains(l)),
        &of_agent,
        &mut f,
    );
    check(
        "and nothing on another role's",
        !of_agent.iter().any(|l| l.contains("shop") || l.contains("ledger") || l.contains("of_postgres") || l.contains("custom")),
        &of_agent,
        &mut f,
    );

    // What a model gives on its own tables stays as it gave it.
    srv.su(&db, &format!("SET ROLE shop_owner; GRANT USAGE ON SCHEMA shop TO \"{agent}\"; GRANT SELECT (id) ON shop.orders TO \"{agent}\"; GRANT INSERT ON public.ledger TO \"{agent}\";"));
    let pinned = rights(srv, &db, &agent);
    let r = migrate("0003_again", "SELECT 1;");
    check("a second run passes", r.is_ok(), &r, &mut f);
    check("a model's own grants stay as they are", rights(srv, &db, &agent) == pinned, rights(srv, &db, &agent), &mut f);

    // The whole database: what the migrator owns, and the answer says what
    // it doesn't reach.
    let r = grant("read", &[]);
    check("a grant of the whole database passes", r.is_ok(), &r, &mut f);
    let of_b = rights(srv, &db, &held_b);
    check("it gives the migrator's tables", of_b.iter().any(|l| l == &format!("public.plain SELECT by {mig}")) && of_b.iter().any(|l| l.starts_with("app.tags SELECT")), &of_b, &mut f);
    check("not another role's", !of_b.iter().any(|l| l.contains("shop") || l.contains("ledger") || l.contains("of_postgres")), &of_b, &mut f);
    let said = r.as_ref().map(|v| (v["notReached"].clone(), v["note"].as_str().unwrap_or("").to_string())).unwrap_or_default();
    check("the answer names the schemas it doesn't reach", said.0 == serde_json::json!(["public", "shop"]) && said.1.contains("as that role"), &said, &mut f);

    // By name: the migrator's tables. Another role's is refused, and says
    // whose it is; nothing is ever "ok" without effect.
    let was = of_b.clone();
    for (rel, says) in [
        ("shop.orders", "shop.orders belongs to the role shop_owner"),
        ("public.ledger", "public.ledger belongs to the role shop_owner"),
        ("public.of_postgres", "belongs to the role postgres"),
        ("public.for_all", "belongs to the role postgres"),
        ("shop.orders_id_seq", "isn't a table"),
        ("shop.nothing", "has no table shop.nothing"),
    ] {
        let r = grant("write", &["public.plain", rel]);
        check(&format!("{rel} is refused"), r.as_ref().is_err_and(|e| e.contains(says)), &r, &mut f);
        check(&format!("{rel}: what it had stays"), rights(srv, &db, &held_b) == was, rights(srv, &db, &held_b), &mut f);
    }
    let r = grant("write", &["public.plain"]);
    let of_b = rights(srv, &db, &held_b);
    check(
        "a table of the migrator's, with its sequence, and no more",
        r.is_ok()
            && of_b.contains(&format!("public.plain DELETE,INSERT,SELECT,UPDATE by {mig}"))
            && of_b.contains(&format!("public.plain_id_seq SELECT,UPDATE,USAGE by {mig}"))
            && !of_b.iter().any(|l| l.contains("more") || l.contains("tags") || l.contains("new ")),
        (&r, &of_b),
        &mut f,
    );
    // It changes hands later: migrations go on, and what it had stays.
    srv.su(&db, "ALTER TABLE public.plain OWNER TO shop_owner;");
    let r = migrate("0004_still", "CREATE TABLE later (id int);");
    check("a named table that went to another role stops no migration", r.is_ok(), &r, &mut f);
    srv.su(&db, &format!("ALTER TABLE public.plain OWNER TO \"{mig}\";"));

    // A right it passed on: who has it, and a line that takes it back.
    srv.su(&db, &format!("CREATE ROLE helper; SET ROLE \"{mig}\"; GRANT SELECT ON public.plain TO \"{role_b}\" WITH GRANT OPTION; SET ROLE \"{role_b}\"; GRANT SELECT ON public.plain TO helper;"));
    let line = format!("REVOKE ALL ON TABLE public.plain FROM \"{role_b}\" CASCADE;");
    for (what, r) in [("revoke", on(&|| ops::revoke_access(srv, None, &db, &b))), ("a narrower grant", grant("read", &["public.more"]))] {
        check(&format!("{what}: a right passed on is said, with the line"), r.as_ref().is_err_and(|e| e.contains("helper has one on public.plain") && e.contains(&format!("As the role {mig}")) && e.contains(&line)), &r, &mut f);
    }
    let r = migrate("0004_still", "CREATE TABLE later (id int);");
    check("a migrate with no new file says it too", r.as_ref().is_err_and(|e| e.contains(&line)), &r, &mut f);
    let r = migrate("0005_back", &line);
    let r2 = grant("read", &["public.more"]);
    check("the line works in a migration, and then the grant does", r.is_ok() && r2.is_ok() && rights(srv, &db, "helper").is_empty(), (&r, &r2), &mut f);

    // A revoke Postgres refuses says so, and the grant stays on record.
    let granted = |w: &str| k2_core::db::shared().lock().query_row("SELECT count(*) FROM sql_grants WHERE project_id = ?1", [w], |r| r.get::<_, i64>(0)).unwrap();
    srv.su(&db, "CREATE FUNCTION public.no() RETURNS event_trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'not now'; END $$; CREATE EVENT TRIGGER no ON ddl_command_start WHEN TAG IN ('REVOKE') EXECUTE FUNCTION public.no();");
    let r = on(&|| ops::revoke_access(srv, None, &db, &b));
    check("a revoke that failed says so and keeps the record", r.as_ref().is_err_and(|e| e.contains("not now")) && granted(&b) == 1, (&r, granted(&b)), &mut f);
    srv.su(&db, "DROP EVENT TRIGGER no; DROP FUNCTION public.no();");
    let r = on(&|| ops::revoke_access(srv, None, &db, &b));
    check("then it works, and the record goes with the rights", r.is_ok() && granted(&b) == 0, (&r, granted(&b)), &mut f);
    let left = [rights(srv, &db, &held_b), rights(srv, &db, &role_b)].concat();
    check("nothing is left of it", left.is_empty(), &left, &mut f);
    check("the database's own login keeps what it had", pinned.iter().all(|l| rights(srv, &db, &agent).contains(l)), rights(srv, &db, &agent), &mut f);

    // The database went to another workspace with its App (the handover's
    // own statement): its login is still named after the first one.
    k2_core::db::shared().lock().execute("UPDATE sql_databases SET project_id = ?1 WHERE name = ?2", [&b, &db]).unwrap();
    let live = || (rights(srv, &db, &agent), srv.su("postgres", &format!("SELECT has_database_privilege('{agent}', '{db}', 'CONNECT'), pg_has_role('{mig}', '{agent}', 'MEMBER');")));
    let was = live();
    let code = |r: Result<serde_json::Value, ops::OpsError>| r.err().map(|e| e.code().to_string()).unwrap_or_default();
    let revoked = code(crate::routes::with_test_ops(srv, || ops::revoke_access(srv, None, &db, &a)));
    let given = code(crate::routes::with_test_ops(srv, || ops::grant_access(srv, &secrets, None, &db, &a, "read", false, &[])));
    check("the login a handed-over App lives on can't be revoked nor granted", (revoked.as_str(), given.as_str()) == ("own_login", "own_login"), (&revoked, &given), &mut f);
    check("and keeps everything", live() == was, live(), &mut f);

    // A database, or its migrator, dropped by hand: the record can go.
    for (gone, sql) in [
        ("migrator", "REASSIGN OWNED BY \"{m}\" TO postgres; DROP OWNED BY \"{m}\"; ALTER DATABASE \"{d}\" OWNER TO postgres; DROP ROLE \"{m}\";"),
        ("database", "DROP DATABASE \"{d}\";"),
    ] {
        let (c, path_c) = mk(gone);
        let d = on(&|| ops::create_database(srv, &secrets, &c, 1, None, None)).expect("create")["name"].as_str().unwrap().to_string();
        on(&|| ops::grant_access(srv, &secrets, None, &d, &b, "read", false, &[])).expect("grant");
        srv.su(if gone == "database" { "postgres" } else { &d }, &sql.replace("{d}", &d).replace("{m}", &format!("{d}_migrator")));
        let r = on(&|| ops::revoke_access(srv, None, &d, &b));
        check(&format!("with its {gone} gone, the record can go"), r.is_ok() && granted(&b) == 0, (&r, granted(&b)), &mut f);
        std::fs::remove_dir_all(path_c).unwrap();
    }

    for p in [path, path_b] {
        std::fs::remove_dir_all(p).unwrap();
    }
    assert!(f.is_empty(), "{} check(s) failed:\n{}", f.len(), f.join("\n"));
}
