//! Real Postgres: `k2 db restore` brings back a dump `k2 db dump` made
//! (the round trip), as the database's migrator, with no error, every row
//! and every privilege as they were, and K2's hardening still in place.
//!
//! Every K2 dump names objects only a superuser may change: K2 takes
//! EXECUTE on the built-ins that run SQL given as text from PUBLIC
//! (`one_query::STRING_RUNNERS`), and most `k2.*` helpers are postgres's.
//! `pg_dump` writes both down, and the restore's login can do neither.
//!
//! `#[ignore]`: it runs only where REALPG_RESTORE=1 is set, with a Postgres
//! server's binaries (`REALPG_BIN`, with `pg_dump`, `pg_restore` and the
//! contrib extensions; on 16 also `REALPG_BIN17`, for a box with both
//! majors), as an ordinary user on a Linux compute node. The server is the
//! test's own, under `/tmp`.
//!
//! Run: `bash scripts/test/db-restore-drills.sh` (Postgres 16 and 17).
//! Every check prints PASS/FAIL; the test fails if any did.

use crate::ops::{self, one_query::STRING_RUNNERS};
use crate::sysops::{RealSystemOps, SystemOps};
use crate::test_pg::{check, Server};

static PORT: k2_core::test_env::JobPort = k2_core::test_env::JobPort::new(5478);

const FIXTURE: &str = "CREATE EXTENSION IF NOT EXISTS pgcrypto;\n\
    CREATE EXTENSION IF NOT EXISTS \"uuid-ossp\";\n\
    CREATE EXTENSION IF NOT EXISTS tablefunc;\n\
    CREATE SCHEMA app;\n\
    CREATE TYPE app.mood AS ENUM ('good', 'bad');\n\
    CREATE TABLE people (id int GENERATED ALWAYS AS IDENTITY PRIMARY KEY, name text NOT NULL, mood app.mood);\n\
    CREATE TABLE notes (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), person int REFERENCES people (id), owner uuid NOT NULL, body text, kind text DEFAULT k2.actor_kind());\n\
    CREATE INDEX notes_body ON notes (body);\n\
    ALTER TABLE notes ENABLE ROW LEVEL SECURITY;\n\
    CREATE POLICY notes_own ON notes FOR ALL TO PUBLIC USING (owner = k2.skin_uid()) WITH CHECK (owner = k2.skin_uid());\n\
    CREATE TABLE app.tags (tag text PRIMARY KEY, n bigserial);\n\
    CREATE VIEW app.v AS SELECT name FROM public.people;\n\
    CREATE FUNCTION app.hidden() RETURNS int LANGUAGE sql AS $$ SELECT 7 $$;\n\
    REVOKE ALL ON FUNCTION app.hidden() FROM PUBLIC;\n\
    INSERT INTO people (name, mood) SELECT 'p' || g, 'good' FROM generate_series(1, 20) g;\n\
    INSERT INTO notes (person, owner, body) SELECT g, '00000000-0000-4000-8000-000000000001', 'n' || g FROM generate_series(1, 20) g;\n\
    INSERT INTO app.tags (tag) SELECT 't' || g FROM generate_series(1, 5) g;\n";

/// An ACL as sorted `grantee:privilege[*]`, the default written out.
fn acl(list: &str, kind: &str, owner: &str) -> String {
    format!(
        "array_to_string(ARRAY(SELECT (CASE WHEN a.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(a.grantee) END) || ':' || a.privilege_type || \
         (CASE WHEN a.is_grantable THEN '*' ELSE '' END) FROM aclexplode(coalesce({list}, acldefault('{kind}', {owner}))) a ORDER BY 1), ',')"
    )
}

/// Every function in `pg_catalog` and `k2` with its owner and who may run
/// it, the database's own name taken out: the same in every K2 database.
fn builtin_and_k2_functions(srv: &Server, db: &str) -> Vec<String> {
    srv.su(
        db,
        &format!(
            "SELECT replace(n.nspname || '.' || p.oid::regprocedure::text || ' owner=' || pg_get_userbyid(p.proowner) || ' ' || {}, '{db}_', 'DB_') \
             FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace WHERE n.nspname IN ('pg_catalog', 'k2') ORDER BY 1;",
            acl("p.proacl", "f", "p.proowner")
        ),
    )
}

/// The whole database: functions, schemas, relations, policies, default
/// privileges, extensions and the rows, one line each.
fn snapshot(srv: &Server, db: &str) -> Vec<String> {
    let user = "n.nspname <> 'information_schema' AND n.nspname NOT LIKE 'pg\\_%'";
    let mut out = builtin_and_k2_functions(srv, db);
    let mut q = |sql: String| out.extend(srv.su(db, &sql));
    q(format!(
        "SELECT 'function ' || n.nspname || '.' || p.oid::regprocedure::text || ' owner=' || pg_get_userbyid(p.proowner) || ' ' || {} \
         FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace WHERE {user} AND n.nspname <> 'k2' ORDER BY 1;",
        acl("p.proacl", "f", "p.proowner")
    ));
    q(format!("SELECT 'schema ' || n.nspname || ' owner=' || pg_get_userbyid(n.nspowner) || ' ' || {} FROM pg_namespace n WHERE {user} ORDER BY 1;", acl("n.nspacl", "n", "n.nspowner")));
    q(format!(
        "SELECT 'relation ' || n.nspname || '.' || c.relname || ' ' || c.relkind::text || ' owner=' || pg_get_userbyid(c.relowner) || ' rls=' || c.relrowsecurity || ' ' || {} \
         FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE {user} AND c.relkind IN ('r', 'v', 'S', 'i') ORDER BY 1;",
        acl("c.relacl", "r", "c.relowner")
    ));
    q("SELECT 'policy ' || schemaname || '.' || tablename || ' ' || policyname || ' ' || coalesce(qual, '') || ' ' || coalesce(with_check, '') FROM pg_policies ORDER BY 1;".into());
    q(format!(
        "SELECT 'default ' || pg_get_userbyid(d.defaclrole) || ' ' || coalesce(n.nspname, '-') || ' ' || d.defaclobjtype::text || ' ' || {} \
         FROM pg_default_acl d LEFT JOIN pg_namespace n ON n.oid = d.defaclnamespace ORDER BY 1;",
        acl("d.defaclacl", "r", "d.defaclrole")
    ));
    q("SELECT 'extension ' || extname || ' owner=' || pg_get_userbyid(extowner) FROM pg_extension ORDER BY 1;".into());
    for t in [
        "public.people",
        "public.notes",
        "app.tags",
        "public._k2_store",
        "public._k2_migrations",
    ] {
        q(format!("SELECT 'rows {t} ' || count(*) || ' ' || coalesce(md5(string_agg(x::text, '|' ORDER BY x::text)), '') FROM {t} x;"));
    }
    out
}

/// What changed, `-` before and `+` after.
fn changes(a: &[String], b: &[String]) -> Vec<String> {
    let mut d: Vec<String> = a
        .iter()
        .filter(|x| !b.contains(x))
        .map(|x| format!("- {x}"))
        .collect();
    d.extend(
        b.iter()
            .filter(|x| !a.contains(x))
            .map(|x| format!("+ {x}")),
    );
    d
}

/// The server with both majors' `pg_restore` installed, as on a box that
/// has had Postgres 17 added.
struct TwoMajors(&'static Server, String);

impl SystemOps for TwoMajors {
    fn write_file(&self, path: &str, contents: &[u8], mode: u32) -> Result<(), String> {
        self.0.write_file(path, contents, mode)
    }
    fn read_file(&self, path: &str) -> Result<Vec<u8>, String> {
        self.0.read_file(path)
    }
    fn create_dir_all(&self, path: &str) -> Result<(), String> {
        self.0.create_dir_all(path)
    }
    fn remove_path(&self, path: &str) -> Result<(), String> {
        self.0.remove_path(path)
    }
    fn path_exists(&self, path: &str) -> bool {
        [
            "/usr/lib/postgresql/16/bin/pg_restore",
            "/usr/lib/postgresql/17/bin/pg_restore",
        ]
        .contains(&path)
            || self.0.path_exists(path)
    }
    fn systemctl(&self, args: &[&str]) -> Result<String, String> {
        self.0.systemctl(args)
    }
    fn systemctl_query(&self, args: &[&str]) -> String {
        self.0.systemctl_query(args)
    }
    fn run_helper(&self, args: &[&str], stdin: Option<&[u8]>) -> Result<String, String> {
        self.0.run_helper(args, stdin)
    }
    fn run_cmd(
        &self,
        cmd: &str,
        args: &[&str],
        env: &[(&str, &str)],
        stdin: Option<&[u8]>,
    ) -> Result<Vec<u8>, String> {
        if cmd != "/usr/lib/postgresql/17/bin/pg_restore" {
            return self.0.run_cmd(cmd, args, env, stdin);
        }
        let port = self.0.port.to_string();
        let mut args = args.to_vec();
        if let Some(i) = args.iter().position(|a| *a == "-p") {
            args[i + 1] = &port;
        }
        RealSystemOps.run_cmd(&format!("{}/pg_restore", self.1), &args, env, stdin)
    }
    fn run_sql(&self, c: &ops::one_query::RoleSql<'_>, sql: &str) -> Result<Vec<u8>, String> {
        self.0.run_sql(c, sql)
    }
    fn sleep_ms(&self, ms: u64) {
        self.0.sleep_ms(ms)
    }
}

#[test]
#[ignore = "runs only with REALPG_RESTORE=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_restore_round_trip() {
    assert_eq!(
        std::env::var("REALPG_RESTORE").as_deref(),
        Ok("1"),
        "REALPG_RESTORE=1 marks the throwaway job"
    );
    let (srv, _stop) = Server::start(*PORT, "rst");
    let major = srv.major();
    let _home = k2_core::test_env::TempHome::new();
    let _g = crate::sql_server_test_lock();
    k2_core::db::init_for_tests();
    let _ = crate::host::ensure_standalone_test_vault();
    {
        let h = k2_core::db::shared();
        let conn = h.lock();
        for t in ["sql_grants", "sql_server", "sql_clusters", "sql_databases", "app_compat"] {
            conn.execute(&format!("DELETE FROM {t}"), []).unwrap();
        }
        conn.execute(
            "INSERT INTO sql_server (id, status, installed_major, listen, updated_at) VALUES (1, 'running', ?1, 'localhost', 1)",
            [major as i64],
        )
        .unwrap();
    }
    let secrets = crate::secrets::MemSecretStore::default();
    let mut f = Vec::new();

    let mk = |tag: &str| {
        let dir = std::env::temp_dir().join(format!("k2-rst-{tag}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(k2_core::workspace_dot_dir(&dir).join("db/migrations")).unwrap();
        let path = dir.to_string_lossy().into_owned();
        let id = uuid::Uuid::new_v4().to_string();
        k2_core::db::shared()
            .lock()
            .execute(
                "INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?4)",
                [
                    &id,
                    &format!("rst-{tag}"),
                    &path,
                    &format!("rst{tag}{}", &id[..6]),
                ],
            )
            .unwrap();
        (id, path)
    };
    let ((a, path), (b, path_b), (c, path_c)) = (mk("a"), mk("b"), mk("c"));
    type Res = Result<serde_json::Value, ops::OpsError>;
    let on = |o: &'static dyn SystemOps, run: &dyn Fn() -> Res| {
        crate::routes::with_test_ops(o, run).map_err(|e| e.hint().to_string())
    };
    let dump = |name: &str| {
        on(srv, &|| {
            ops::dump(
                srv,
                &secrets,
                &a,
                &path,
                Some(&format!(".k2/db/dumps/{name}")),
            )
            .map(|v| v.0)
        })
        .expect("dump")
    };
    let restore_on = |o: &'static dyn SystemOps, name: &str| {
        on(o, &|| {
            ops::restore(o, &secrets, &a, &path, &format!(".k2/db/dumps/{name}"))
        })
    };
    let restore = |name: &str| restore_on(srv, name);

    // The workspace's database as K2 makes it, a migration, a grantee, a
    // stored document; and an untouched one to compare with.
    let made = on(srv, &|| {
        ops::create_database(srv, &secrets, &a, 1, None, None)
    })
    .expect("create");
    let db = made["name"].as_str().unwrap().to_string();
    std::fs::write(format!("{path}/.k2/db/migrations/0001_init.sql"), FIXTURE).unwrap();
    on(srv, &|| ops::migrate(srv, &secrets, &a, &path, None)).expect("migrate");
    on(srv, &|| {
        ops::grant_access(srv, &secrets, None, &db, &b, "read", false, &[])
    })
    .expect("grant");
    on(srv, &|| {
        ops::store_put(
            srv,
            &secrets,
            &a,
            "cards",
            "1",
            &serde_json::json!({"n": 1}),
        )
    })
    .expect("store");
    let fresh = on(srv, &|| {
        ops::create_database(srv, &secrets, &c, 1, None, None)
    })
    .expect("create")["name"]
        .as_str()
        .unwrap()
        .to_string();
    let damage =
        "DELETE FROM notes WHERE body > 'n2'; UPDATE people SET name = 'x'; DROP TABLE app.tags;";
    // Who may run the built-ins (and tablefunc's) that run text as SQL,
    // among the logins a person or an agent holds.
    let names = STRING_RUNNERS
        .iter()
        .map(|n| format!("'{n}'"))
        .collect::<Vec<_>>()
        .join(", ");
    let which = format!(
        "(p.proname IN ({names}) OR p.proname LIKE 'crosstab%' OR p.proname = 'connectby')"
    );
    let login_b = ops::default_agent_role(&b);
    let may_run = || {
        srv.su(
            &db,
            &format!(
                "SELECT r.rolname || ' ' || p.oid::regprocedure::text FROM pg_proc p, pg_roles r WHERE {which} \
                 AND r.rolname IN ('{db}_agent', '{db}_migrator', '{login_b}') AND has_function_privilege(r.oid, p.oid, 'EXECUTE') ORDER BY 1;"
            ),
        )
    };
    let before = snapshot(srv, &db);
    check(
        "before: no login may run the built-ins that run text as SQL",
        may_run().is_empty(),
        may_run(),
        &mut f,
    );
    // Back as it was: the answer, every row and privilege, the hardening.
    let back = |what: &str, r: Result<serde_json::Value, String>, f: &mut Vec<String>| {
        check(
            &format!("{what}: the restore answers ok"),
            r.as_ref().is_ok_and(|v| v["ok"] == true),
            &r,
            f,
        );
        let d = changes(&before, &snapshot(srv, &db));
        check(
            &format!("{what}: every row, owner, grant and policy is as it was"),
            d.is_empty(),
            d.join("\n"),
            f,
        );
        check(
            &format!("{what}: no login may run the built-ins that run text as SQL"),
            may_run().is_empty(),
            may_run(),
            f,
        );
        let d = changes(
            &builtin_and_k2_functions(srv, &fresh),
            &builtin_and_k2_functions(srv, &db),
        );
        check(
            &format!(
                "{what}: the built-ins and the k2.* helpers are a new database's, owner and grants"
            ),
            d.is_empty(),
            d.join("\n"),
            f,
        );
    };

    // 1. In place, over damage.
    dump("a.dump");
    srv.su(&db, damage);
    back("in place", restore("a.dump"), &mut f);

    // 2. Into a new database: the old one dropped. The file gives nobody
    // access, so it is shared again, as the answer says.
    on(srv, &|| ops::drop_database(srv, &a)).expect("drop");
    let r = restore("a.dump");
    let new = ops::target_row(&a, None).expect("a new one").name;
    check("after a drop: into a new database under a new name", r.is_ok() && new == format!("{db}_2"), (&new, &r), &mut f);
    let there = srv.su(&new, "SELECT count(*) FROM notes JOIN people ON people.id = person;");
    check("after a drop: with its rows", there == ["20"], &there, &mut f);
    let old: Vec<String> = snapshot(srv, &new).into_iter().filter(|l| [format!("{db}_agent"), format!("{db}_migrator")].iter().any(|r| l.contains(r))).collect();
    check("after a drop: nothing in it is the old one's", old.is_empty(), &old, &mut f);
    // Made again under its first name, to compare the two.
    on(srv, &|| ops::drop_database(srv, &a)).expect("drop");
    crate::test_pg::forget_dropped_names();
    let r = restore("a.dump");
    on(srv, &|| ops::grant_access(srv, &secrets, None, &db, &b, "read", false, &[])).expect("shared again");
    back("after a drop", r, &mut f);

    // 3. A dump from before the hardening doesn't take it off.
    let each = |verb: &str, to: &str| {
        format!("DO $x$ DECLARE f regprocedure; BEGIN FOR f IN SELECT p.oid::regprocedure FROM pg_proc p WHERE {which} LOOP EXECUTE format('{verb}', f); END LOOP; END $x$;").replace("{to}", to)
    };
    srv.su(&db, &each("GRANT EXECUTE ON FUNCTION %s TO PUBLIC", ""));
    dump("old.dump");
    ops::ensure_k2_helpers_db(srv, &db).expect("setup");
    srv.su(&db, damage);
    back(
        "a dump from before the hardening",
        restore("old.dump"),
        &mut f,
    );

    // 4. Nor does a dump that grants them, or K2's principal lane, to logins.
    let to = format!("\"{db}_agent\", \"{login_b}\"");
    srv.su(&db, &each("GRANT EXECUTE ON FUNCTION %s TO {to}", &to));
    srv.su(&db, &format!("GRANT EXECUTE ON FUNCTION k2.set_principal(uuid), k2.clear_principal() TO \"{login_b}\", PUBLIC;"));
    dump("granted.dump");
    srv.su(&db, &each("REVOKE EXECUTE ON FUNCTION %s FROM {to}", &to));
    ops::ensure_k2_helpers_db(srv, &db).expect("setup");
    back(
        "a dump that grants them to logins",
        restore("granted.dump"),
        &mut f,
    );

    // 5. What a restore before this fix left (K2's helpers the migrator's)
    // is put right by the setup the daemon runs at start.
    srv.su(&db, &format!("ALTER FUNCTION k2.actor() OWNER TO \"{db}_migrator\"; ALTER FUNCTION k2.set_principal(uuid) OWNER TO \"{db}_migrator\";"));
    ops::ensure_k2_helpers_db(srv, &db).expect("setup");
    let d = changes(&before, &snapshot(srv, &db));
    check(
        "the setup gives the k2.* helpers back to postgres",
        d.is_empty(),
        d.join("\n"),
        &mut f,
    );

    // 6. A box with both majors' clients, and a 16 server: 16's dump, and
    // one 17's pg_dump wrote (which 16's pg_restore can't read).
    let row = ops::target_row(&a, Some(&db)).unwrap();
    let (mig, pw) = ops::migrator_creds(&secrets, &row).unwrap();
    if major == 16 {
        let newer = std::env::var("REALPG_BIN17").expect("REALPG_BIN17: Postgres 17's binaries");
        let two: &'static TwoMajors = Box::leak(Box::new(TwoMajors(srv, newer.clone())));
        srv.su(&db, damage);
        back(
            "16 and 17 installed, 16's dump",
            restore_on(two, "a.dump"),
            &mut f,
        );
        let (p, file) = (
            srv.port.to_string(),
            format!("{path}/.k2/db/dumps/b17.dump"),
        );
        RealSystemOps
            .run_cmd(
                &format!("{newer}/pg_dump"),
                &[
                    "-Fc",
                    "-h",
                    "127.0.0.1",
                    "-p",
                    &p,
                    "-U",
                    &mig,
                    "-d",
                    &db,
                    "-f",
                    &file,
                ],
                &[("PGPASSWORD", &pw)],
                None,
            )
            .expect("17's pg_dump");
        std::fs::copy(
            format!("{path}/.k2/db/dumps/a.dump.grants.json"),
            format!("{file}.grants.json"),
        )
        .unwrap();
        srv.su(&db, damage);
        back(
            "16 and 17 installed, 17's dump",
            restore_on(two, "b17.dump"),
            &mut f,
        );
    }

    // 7. The Supabase-compatible layer, as `k2 app compat on` sets it up.
    let door = format!("{db}_authenticator");
    srv.su("postgres", &crate::import_supabase::standin::roles_sql());
    srv.su(
        "postgres",
        &k2_root_proto::k2_auth::authenticator_sql(&db, &door, "pw", 5).unwrap(),
    );
    srv.su(
        &db,
        &k2_root_proto::k2_auth::auth_schema_sql(&db, &door).unwrap(),
    );
    // On record, as `k2 app compat on` keeps it.
    k2_core::db::shared()
        .lock()
        .execute(
            "INSERT INTO app_compat (app_id, database_id, database_name, authenticator_role, authenticator_secret_ref, claims_key_ref, created_by, created_at, updated_at) \
             VALUES ('drill', ?1, ?2, ?3, 'ref', 'ref', 'drill', 1, 1)",
            [&row.id, &db, &door],
        )
        .expect("app_compat");
    srv.su(&db, "INSERT INTO auth.users (id, email) VALUES ('00000000-0000-4000-8000-000000000001', 'a@example.com');");
    srv.script(
        &mig,
        &db,
        "CREATE TABLE prof (id uuid PRIMARY KEY REFERENCES auth.users (id), n text); INSERT INTO prof VALUES ('00000000-0000-4000-8000-000000000001', 'x'); \
         ALTER TABLE prof ENABLE ROW LEVEL SECURITY; CREATE POLICY own ON prof FOR ALL TO authenticated USING (id = auth.uid());",
    )
    .expect("an App table");
    ops::privilege_sync_for_row(srv, &secrets, &row).expect("sync");
    ops::ensure_k2_helpers_db(srv, &db).expect("setup");
    let compat = snapshot(srv, &db);
    let users = "SELECT (SELECT string_agg(email, ',') FROM auth.users) || ' ' || (SELECT string_agg(n, ',') FROM prof);";
    dump("compat.dump");
    srv.su(&db, "DELETE FROM prof; DELETE FROM auth.users;");
    srv.su(&db, damage);
    let r = restore("compat.dump");
    check(
        "Supabase-compatible layer on: the restore answers ok",
        r.is_ok(),
        &r,
        &mut f,
    );
    let d = changes(&compat, &snapshot(srv, &db));
    check(
        "Supabase-compatible layer on: everything is as it was",
        d.is_empty(),
        d.join("\n"),
        &mut f,
    );
    check(
        "its users and the App's rows are back",
        srv.su(&db, users) == vec!["a@example.com x"],
        srv.su(&db, users),
        &mut f,
    );

    // 8. What the migrator really can't restore is still an error, named,
    // with the rest back and K2's setup run: an extension an admin added.
    srv.su(&db, "CREATE EXTENSION dblink;");
    ops::ensure_k2_helpers_db(srv, &db).expect("setup");
    let admin = snapshot(srv, &db);
    dump("admin.dump");
    srv.su(&db, damage);
    let r = restore("admin.dump");
    check(
        "an admin's extension: an error that names it and says the rest is restored",
        r.as_ref().is_err_and(|e| {
            e.contains("must be owner of extension dblink")
                && e.contains("the rest of it is restored")
        }),
        &r,
        &mut f,
    );
    let d = changes(&admin, &snapshot(srv, &db));
    check(
        "an admin's extension: every row and grant is back all the same",
        d.is_empty(),
        d.join("\n"),
        &mut f,
    );

    // 9. What the server refuses over transaction_timeout (16 doesn't know
    // it) is never taken for the statement a newer pg_restore sends: here a
    // materialized view that reads it comes back empty. The dump is this
    // server's, with one setting's name written over by one as long.
    if major == 16 {
        srv.su(&db, "DROP EXTENSION dblink;");
        srv.script(&mig, &db, "CREATE MATERIALIZED VIEW app.limits AS SELECT current_setting('from_collapse_limit') AS v;").expect("a view");
        dump("newer.dump");
        let file = format!("{path}/.k2/db/dumps/newer.dump");
        let mut bytes = std::fs::read(&file).unwrap();
        let (was, now) = (b"'from_collapse_limit'", b"'transaction_timeout'");
        let at: Vec<usize> = (0..bytes.len() - was.len())
            .filter(|i| bytes[*i..].starts_with(was))
            .collect();
        // pg_dump writes its list of contents again at the end of a file it
        // is given open, as of `pg_dump -Fc > file`: every copy is changed.
        assert!(!at.is_empty(), "the setting's name is in the dump");
        for i in at {
            bytes[i..i + now.len()].copy_from_slice(now);
        }
        std::fs::write(&file, bytes).unwrap();
        let r = restore("newer.dump");
        let filled = srv.su(
            &db,
            "SELECT relispopulated FROM pg_class WHERE oid = 'app.limits'::regclass;",
        );
        check(
            "a view 16 can't fill came back empty",
            filled == vec!["f"],
            &filled,
            &mut f,
        );
        check(
            "and the restore says so",
            r.as_ref()
                .is_err_and(|e| e.contains("REFRESH MATERIALIZED VIEW app.limits")),
            &r,
            &mut f,
        );
        srv.su(
            &db,
            "DROP MATERIALIZED VIEW app.limits; CREATE EXTENSION dblink;",
        );
    }

    // 10. Postgres refuses part of the dump, and the setup after it fails
    // too: the error says both, and each part of the setup still ran.
    srv.su(&db, "DROP FUNCTION k2.actor(); CREATE FUNCTION k2.actor() RETURNS int LANGUAGE sql AS 'SELECT 1'; DROP TABLE public._k2_migrations;");
    let r = restore("admin.dump");
    check(
        "a refused part and a failed setup: the error names the first",
        r.as_ref()
            .is_err_and(|e| e.contains("must be owner of extension dblink")),
        &r,
        &mut f,
    );
    check(
        "a refused part and a failed setup: the error names the second",
        r.as_ref()
            .is_err_and(|e| e.contains("cannot change return type of existing function")),
        &r,
        &mut f,
    );
    let wide = srv.su(
        &db,
        &format!("SELECT has_table_privilege('{db}_agent', 'public._k2_migrations', 'INSERT');"),
    );
    check(
        "a refused part and a failed setup: the grants are still set",
        wide == vec!["f"],
        &wide,
        &mut f,
    );
    srv.su(&db, "DROP FUNCTION k2.actor();");
    ops::ensure_k2_helpers_db(srv, &db).expect("setup");

    // 11. A point-in-time restore's drill counts rows.
    let here = crate::cluster::Cluster::layout(srv.major(), srv.port, "created");
    let counts = crate::pitr::table_counts(srv, &here, &db).expect("the drill's row counts");
    check(
        "the restore drill's row count still runs on a hardened database",
        counts.contains(&("public.people".to_string(), 20)),
        &counts,
        &mut f,
    );

    for p in [path, path_b, path_c] {
        let _ = std::fs::remove_dir_all(p);
    }
    assert!(
        f.is_empty(),
        "{} check(s) failed:\n{}",
        f.len(),
        f.join("\n")
    );
}
