use super::*;

/// 0.46.4 drill: `k2 db drop` takes the database's own two roles with
/// it (never a bind role or a grantee); one still holding something stays.
#[test]
fn a_dropped_databases_own_roles_go_too() {
    let shared = drop_database_roles_sql("ws_jobs", &["ws_jobs__ws_0123456789".to_string()]);
    assert!(shared.contains("DROP ROLE IF EXISTS \"ws_jobs__ws_0123456789\";"), "its grants' roles too: {shared}");
    let sql = drop_database_roles_sql("ws_jobs", &[]);
    assert_eq!(sql.matches("DROP ROLE IF EXISTS").count(), 2, "{sql}");
    assert!(sql.contains("DROP ROLE IF EXISTS \"ws_jobs_migrator\";") && sql.contains("DROP ROLE IF EXISTS \"ws_jobs_agent\";"), "{sql}");
    assert_eq!(sql.matches("EXCEPTION WHEN dependent_objects_still_exist").count(), 2);
    assert!(!sql.contains("_bind"), "{sql}");
    refuse_dangerous_role_sql(&sql).unwrap();
}

#[test]
fn seal_sql_puts_row_security_on_both_k2_tables_for_guest_principals() {
    let sql = seal_k2_internal_tables_sql("ws_abc");
    for t in seal::K2_INTERNAL_TABLES {
        assert!(sql.contains(&format!("'{t}'")), "{t}: {sql}");
    }
    assert!(sql.contains("ENABLE ROW LEVEL SECURITY"), "{sql}");
    assert!(!sql.contains("FORCE ROW LEVEL SECURITY"), "owner (migrator) keeps access: {sql}");
    assert!(sql.contains("CREATE POLICY k2_internal_no_guest"), "{sql}");
    assert!(sql.contains("FOR ALL TO PUBLIC"), "{sql}");
    assert!(
        sql.contains("FOR ALL TO PUBLIC USING ((SELECT k2.internal_table_ok())) WITH CHECK ((SELECT k2.internal_table_ok()))"),
        "once per statement, not per row: {sql}"
    );
    // An older policy is altered, never under a long lock wait.
    let wait = sql.find("set_config('lock_timeout', '500ms', true)").expect("a short lock wait");
    let read = sql.find("COALESCE(pg_get_expr(p.polqual, p.polrelid), '') NOT LIKE").expect("reads the policy as SQL");
    assert!(wait < read && read < sql.find("ALTER POLICY k2_internal_no_guest").expect("alter"), "{sql}");
    assert!(sql.contains("IF k2.skin_uid() IS NOT NULL THEN"), "{sql}");
    assert!(sql.contains("ERRCODE = 'insufficient_privilege'"), "{sql}");
    assert!(sql.contains("OWNER TO \"ws_abc_migrator\""), "{sql}");
    assert!(sql.contains("IS NULL THEN\nCONTINUE"), "missing tables are skipped: {sql}");
    assert!(!sql.to_ascii_uppercase().contains("CREATE ROLE"), "{sql}");
    // The only REVOKE is EXECUTE on the string-running built-ins, from PUBLIC.
    let rest = sql.replace(&one_query::revoke_string_runners_sql(), "");
    assert!(sql.contains(&one_query::revoke_string_runners_sql()), "{sql}");
    assert!(!rest.to_ascii_uppercase().contains("REVOKE"), "agent keeps its grants: {sql}");
}

#[test]
fn exec_as_role_with_set_role_sends_the_statement_as_c_not_stdin() {
    let (args, stdin) = role_psql_args("5433", "db", "u", Some("SET ROLE \"r\""), "SELECT 1");
    assert!(args.join(" ").starts_with("-h 127.0.0.1 -p 5433 -U u -d db "), "the resolver's port: {args:?}");
    assert!(stdin.is_none(), "psql never reads stdin once -c is set");
    let joined = args.join(" ");
    let role = joined.find("-c SET ROLE").expect("set role");
    let stmt = joined.find("-c SELECT 1").expect("statement as -c");
    assert!(role < stmt, "{joined}");
    assert!(args.contains(&"-q"), "{joined}");
    let (args, stdin) = role_psql_args("5432", "db", "u", None, "SELECT 1");
    assert_eq!(stdin, Some("SELECT 1".as_bytes()));
    assert!(!args.contains(&"-c"), "{args:?}");
}

#[test]
fn create_role_sql_has_no_superuser_createdb_bypassrls() {
    let sql = create_role_sql("ws_abc_agent", "secret");
    let up = sql.to_ascii_uppercase();
    assert!(up.contains("NOSUPERUSER"));
    assert!(up.contains("NOCREATEDB"));
    assert!(up.contains("NOBYPASSRLS"));
    assert!(!up.contains("FORCE ROW LEVEL"));
    assert!(!up.split_whitespace().any(|w| w == "SUPERUSER"));
}

#[test]
fn ensure_role_sql_is_idempotent_duplicate_object() {
    let sql = ensure_role_sql("ws_abc_agent", "secret");
    let up = sql.to_ascii_uppercase();
    assert!(up.contains("EXCEPTION WHEN DUPLICATE_OBJECT"));
    assert!(up.contains("NOSUPERUSER"));
    assert!(!up.split_whitespace().any(|w| w == "SUPERUSER"));
    // Semicolon must precede EXCEPTION (PL/pgSQL), not be stripped.
    let before_ex = up.split("EXCEPTION").next().unwrap();
    assert!(
        before_ex.trim_end().ends_with(';'),
        "CREATE ROLE inside DO must end with ; before EXCEPTION, got {sql}"
    );
    let alter = alter_role_password_sql("ws_abc_agent", "secret");
    let aup = alter.to_ascii_uppercase();
    assert!(aup.contains("ALTER ROLE"));
    assert!(aup.contains("NOSUPERUSER"));
}

#[test]
fn pg_ident_sanitizes_uuid() {
    let id = pg_ident_for_project("01234567-89ab-cdef-0123-456789abcdef");
    assert!(id.starts_with("ws_"));
    assert!(!id.contains('-'));
}

#[test]
fn versioned_sql_filename_requires_four_digits_and_underscore() {
    assert!(is_versioned_sql_filename("0001_init.sql"));
    assert!(is_versioned_sql_filename("0099_add_users.sql"));
    assert!(!is_versioned_sql_filename("init.sql"));
    assert!(!is_versioned_sql_filename("1_init.sql"));
    assert!(!is_versioned_sql_filename("0001.sql"));
    assert!(!is_versioned_sql_filename("0001_init.sql.bak"));
}

#[test]
fn split_psql_fields_accepts_pipe_and_tab() {
    assert_eq!(
        split_psql_fields("0001_dogfood|deadbeef"),
        vec!["0001_dogfood", "deadbeef"]
    );
    assert_eq!(
        split_psql_fields("0001_dogfood\tdeadbeef"),
        vec!["0001_dogfood", "deadbeef"]
    );
    assert_eq!(
        split_psql_fields("0001_init|abc|2026-01-01 00:00:00+00"),
        vec!["0001_init", "abc", "2026-01-01 00:00:00+00"]
    );
    assert_eq!(
        split_psql_fields("0001_init\tabc\t2026-01-01 00:00:00+00"),
        vec!["0001_init", "abc", "2026-01-01 00:00:00+00"]
    );
}

#[test]
fn dump_table_ident_rejects_catalog_and_k2_prefix() {
    assert_eq!(validate_dump_table("Example").expect("ok"), "example");
    assert_eq!(validate_dump_table("notes_1").expect("ok"), "notes_1");
    for bad in [
        "",
        "1bad",
        "has-dash",
        "has space",
        "has.dot",
        "_k2_store",
        "_K2_store",
        "pg_class",
        "PG_roles",
        "information_schema",
        "INFORMATION_SCHEMA",
    ] {
        let err = validate_dump_table(bad).expect_err(bad);
        let hint = err.hint();
        if bad.is_empty() {
            assert_eq!(hint, "missing table", "{bad}");
        } else {
            assert_eq!(hint, "invalid table name", "{bad} → {hint}");
        }
    }
}

#[test]
fn dump_json_to_sql_typed_binds() {
    assert_eq!(json_to_sql(&serde_json::Value::Null), "NULL");
    assert_eq!(json_to_sql(&serde_json::json!(true)), "TRUE");
    assert_eq!(json_to_sql(&serde_json::json!(false)), "FALSE");
    assert_eq!(json_to_sql(&serde_json::json!(3)), "3");
    assert_eq!(json_to_sql(&serde_json::json!(1.5)), "1.5");
    assert_eq!(json_to_sql(&serde_json::json!("o'reilly")), "'o''reilly'");
    let obj = json_to_sql(&serde_json::json!({"a": 1}));
    assert!(obj.ends_with("::jsonb"), "{obj}");
    assert!(obj.starts_with("'"), "{obj}");
    let arr = json_to_sql(&serde_json::json!([1, 2]));
    assert!(arr.ends_with("::jsonb"), "{arr}");
}

#[test]
fn strip_sql_comments_removes_line_and_block() {
    let s = strip_sql_comments(
        "-- FORCE ROW LEVEL SECURITY\nCREATE TABLE t (id int);\n/* CREATE ROLE app_x */\n",
    );
    let up = s.to_ascii_uppercase();
    assert!(!up.contains("FORCE ROW LEVEL"), "{s}");
    assert!(!up.contains("CREATE ROLE"), "{s}");
    assert!(up.contains("CREATE TABLE T"), "{s}");
}

#[test]
fn refuse_user_migration_sql_comments_only_ok_executable_usage() {
    refuse_user_migration_sql(
        "-- ALTER TABLE t FORCE ROW LEVEL SECURITY;\nCREATE TABLE t (id int);\n",
    )
    .expect("comments-only FORCE");
    refuse_user_migration_sql("/* CREATE ROLE app_x */\nCREATE TABLE t (id int);\n")
        .expect("comment CREATE ROLE");
    let err = refuse_user_migration_sql("ALTER TABLE t FORCE ROW LEVEL SECURITY;\n")
        .expect_err("executable FORCE");
    assert_eq!(err.code(), "usage", "{}", err.hint());
    let err = refuse_user_migration_sql("CREATE ROLE app_x;\n").expect_err("CREATE ROLE");
    assert_eq!(err.code(), "usage", "{}", err.hint());
    assert!(err.hint().contains("cluster-wide"), "{}", err.hint());
    let err = refuse_user_migration_sql("CREATE USER app_x;\n").expect_err("CREATE USER");
    assert_eq!(err.code(), "usage", "{}", err.hint());
    let err = refuse_user_migration_sql("$tag$ CREATE ROLE inside $tag$;\n")
        .expect_err("dollar-quote leftover is fail-closed");
    assert_eq!(err.code(), "usage", "{}", err.hint());
}

#[test]
fn helpers_include_the_actor_helpers_and_owner_sql_covers_both_definers() {
    let sql = ensure_k2_helpers_sql();
    let schema = sql.find("CREATE SCHEMA IF NOT EXISTS k2").expect("schema");
    let actor = sql.find("FUNCTION k2.actor_info()").expect("actor helper");
    assert!(schema < actor, "schema first: {sql}");
    assert_eq!(
        sql.matches("SECURITY DEFINER").count(),
        2,
        "only skin_uid and actor_info are definers: {sql}"
    );
    let owner = k2_helper_owner_sql("ws_abc");
    assert_eq!(
        owner,
        format!(
            "ALTER FUNCTION k2.skin_uid() OWNER TO \"ws_abc_migrator\";\n\
             ALTER FUNCTION k2.actor_info() OWNER TO \"ws_abc_migrator\";\n\
             ALTER FUNCTION k2.principal_hygiene() OWNER TO CURRENT_USER;\n\
             ALTER FUNCTION k2.actor_kind() OWNER TO CURRENT_USER;\n\
             ALTER FUNCTION k2.actor() OWNER TO CURRENT_USER;\n{}",
            k2_root_proto::k2_db::server_role_grant_sql("ws_abc_agent")
        )
    );
    // Only the database's own server login (when it exists): never the
    // migrator or PUBLIC, and any other grantee loses EXECUTE.
    assert!(!owner.contains("TO PUBLIC"), "{owner}");
    assert!(!owner.contains("ws_abc_migrator'"), "{owner}");
    assert!(owner.contains("WHERE rolname = 'ws_abc_agent') THEN"), "{owner}");
    assert!(owner.contains(k2_root_proto::k2_db::SERVER_LOGIN_MISSING), "{owner}");
}

#[test]
fn guest_lock_sql_locks_principal_then_actor_and_grants_only_the_principal_read() {
    let actor = GuestActor::session("1b4e28ba-2fa1-11d2-883f-0016d3cca427", "pass-1");
    let sql = guest_lock_sql(&actor, "app_reader");
    let p = sql.find("INSERT INTO pg_temp.k2_principal_lock").expect("principal");
    let a = sql.find("INSERT INTO pg_temp.k2_actor_lock").expect("actor");
    assert!(p < a, "{sql}");
    assert_eq!(sql.matches("GRANT").count(), 1, "{sql}");
    assert!(sql.contains("GRANT SELECT ON TABLE pg_temp.k2_principal_lock TO \"app_reader\""), "{sql}");
}

#[test]
fn guest_conn_refuses_a_reserved_or_mismatched_actor() {
    let ops = super::super::sysops::FakeSystemOps::baked();
    let secrets = super::super::secrets::MemSecretStore::default();
    let uid = "1b4e28ba-2fa1-11d2-883f-0016d3cca427";
    let mut forged = GuestActor::session(uid, "p");
    forged.actor = "guest:00000000-0000-0000-0000-000000000000".into();
    let err = guest_conn(&ops, &secrets, "no-project", &forged).err().expect("mismatch");
    assert_eq!(err.hint(), "internal: unsupported actor");
    let mut agent = GuestActor::session(uid, "p");
    agent.kind = super::super::actor::ACTOR_KIND_AGENT;
    agent.actor = format!("agent:{uid}");
    let err = guest_conn(&ops, &secrets, "no-project", &agent)
        .err()
        .expect("agent kind with no marked workspace");
    assert_eq!(err.hint(), "internal: unsupported actor");
    let mut delegated = GuestActor::marked_agent(
        uid,
        "p",
        "6f9619ff-8b86-4011-b42d-00c04fc964ff",
        Some("sales"),
    );
    delegated.on_behalf_of = Some(format!("guest:{uid}"));
    let err = guest_conn(&ops, &secrets, "no-project", &delegated)
        .err()
        .expect("S43 delegated shape is not built");
    assert_eq!(err.hint(), "internal: unsupported actor");
}

#[test]
fn ensure_k2_helpers_sql_is_set_local_uuid_no_create_role() {
    let sql = ensure_k2_helpers_sql();
    let up = sql.to_ascii_uppercase();
    assert!(!up.contains("CREATE ROLE"), "{sql}");
    assert!(!up.contains("FORCE ROW LEVEL"), "{sql}");
    assert!(sql.contains("k2.set_principal"), "{sql}");
    assert!(sql.contains("k2.clear_principal"), "{sql}");
    assert!(sql.contains("k2.principal_hygiene"), "{sql}");
    assert!(sql.contains("k2.skin_uid"), "{sql}");
    assert!(sql.contains("set_config('k2.skin_principal'"), "{sql}");
    assert!(
        sql.contains("set_config('k2.skin_principal', COALESCE(p::text, ''), true)"),
        "set_principal must be SET LOCAL: {sql}"
    );
    assert!(sql.contains("p uuid"), "{sql}");
    assert!(sql.contains("GRANT USAGE ON SCHEMA k2 TO PUBLIC"), "{sql}");
    assert!(
        !sql.contains("GRANT EXECUTE ON FUNCTION k2.set_principal(uuid) TO PUBLIC"),
        "set_principal is the server login's only: {sql}"
    );
    assert!(
        sql.contains("REVOKE EXECUTE ON FUNCTION k2.set_principal(uuid) FROM PUBLIC;"),
        "{sql}"
    );
    assert!(
        sql.contains("REVOKE EXECUTE ON FUNCTION k2.clear_principal() FROM PUBLIC;"),
        "{sql}"
    );
    assert!(sql.contains("SECURITY DEFINER"), "{sql}");
    assert!(sql.contains("pg_temp.k2_principal_lock"), "{sql}");
    assert!(!sql.contains("EXCEPTION\n"), "no exception block in a helper policies call per row: {sql}");
    assert!(
        sql.contains("SET search_path = pg_catalog, pg_temp"),
        "{sql}"
    );
    // The lock counts only when the definer (the migrator) owns it.
    let skin = &sql[sql.find("FUNCTION k2.skin_uid()").expect("skin_uid")..sql.find("FUNCTION k2.set_principal").expect("set_principal")];
    assert!(
        skin.contains("pg_catalog.pg_get_userbyid(c.relowner) = current_user"),
        "skin_uid must check the lock's owner: {skin}"
    );
    assert!(skin.contains("c.relpersistence = 't'"), "{skin}");
    assert!(!sql.contains("k2.lock_principal"), "{sql}");
    assert!(
        skin.contains("setting := nullif(current_setting('k2.skin_principal', true), '');"),
        "{skin}"
    );
    // The setting counts only for a login that holds the server grant.
    let gate = skin.find("IF NOT pg_catalog.has_function_privilege(session_user, fn, 'EXECUTE') THEN\n    RETURN NULL;").expect("server gate");
    let honoured = skin.find("RETURN setting::uuid;").expect("setting honoured");
    assert!(gate < honoured, "{skin}");
    let acl = skin.find("pg_catalog.pg_has_role(session_user, a.grantee, 'USAGE')").expect("the ACL check");
    assert!(acl < skin.rfind("RETURN setting::uuid;").unwrap(), "{skin}");
    assert!(skin.contains("a.grantee <> 0"), "{skin}");
    assert_eq!(skin.matches("RETURN setting").count(), 2, "{skin}");
}

#[test]
fn privilege_sync_sql_walks_schemas_write_and_read() {
    let sql = privilege_sync_sql(
        "ws_docs",
        &[
            SyncGrant {
                role: "ws_sales_agent".into(),
                login: String::new(),
                level: "write".into(),
                relations: vec![],
            },
            SyncGrant {
                role: "ws_read_agent".into(),
                login: String::new(),
                level: "read".into(),
                relations: vec![],
            },
        ],
    );
    let up = sql.to_ascii_uppercase();
    assert!(up.contains("PG_NAMESPACE"), "{sql}");
    assert!(up.contains("PG_CATALOG"), "{sql}");
    assert!(up.contains("INFORMATION_SCHEMA"), "{sql}");
    assert!(up.contains("PG_TOAST"), "{sql}");
    assert!(up.contains("PG_TEMP"), "{sql}");
    assert!(up.contains("GRANT USAGE ON SCHEMA"), "{sql}");
    assert!(
        up.contains("GRANT SELECT, INSERT, UPDATE, DELETE ON TABLE %S TO"),
        "{sql}"
    );
    assert!(
        up.contains("GRANT USAGE, SELECT, UPDATE ON SEQUENCE %S TO"),
        "{sql}"
    );
    assert!(up.contains("ALTER DEFAULT PRIVILEGES FOR ROLE"), "{sql}");
    assert!(up.contains("GRANT SELECT ON TABLE %S TO"), "{sql}");
    assert!(up.contains("GRANT SELECT ON SEQUENCE %S TO"), "{sql}");
    assert!(!up.contains("GRANT CREATE ON SCHEMA"), "{sql}");
    assert!(!up.contains("WS_*_AGENT"), "{sql}");
    for stmt in up.split(';') {
        let grant_on_sequences = stmt.contains("GRANT") && stmt.contains("ON SEQUENCE %S TO");
        assert!(
            !grant_on_sequences || (!stmt.contains("INSERT") && !stmt.contains("DELETE")),
            "sequence GRANT must not include INSERT/DELETE: {stmt}"
        );
    }
    assert!(sql.contains("ws_docs_agent"), "{sql}");
    assert!(sql.contains("ws_sales_agent"), "{sql}");
    assert!(sql.contains("ws_read_agent"), "{sql}");
}

/// The privilege sync leaves our `auth` schema alone under either mark:
/// the first one this release still writes, and the neutral one a later
/// release writes, once every daemon reads both marks. Missing one would
/// grant the agent `auth.users`.
#[test]
fn privilege_sync_skips_the_auth_schema_under_either_mark() {
    let sql = privilege_sync_sql("ws_docs", &[]);
    let skip = format!(
        "AND NOT (n.nspname = 'auth' AND obj_description(n.oid, 'pg_namespace') IN {})",
        k2_root_proto::k2_auth::auth_schema_marks_sql()
    );
    assert_eq!(sql.matches(&skip).count(), 1, "{sql}");
    for mark in [
        "'k2 compat: auth schema (prd-app-supabase-compat-v1)'",
        "'app compat: auth schema (prd-app-supabase-compat-v1)'",
    ] {
        assert_eq!(sql.matches(mark).count(), 1, "{mark}: {sql}");
    }
}

#[test]
fn relation_names_fold_public_and_reject_reserved() {
    let ok = normalize_relations(&[
        "Notes".into(),
        "public.Notes".into(),
        "App.Tasks".into(),
    ])
    .expect("fold");
    assert_eq!(
        ok,
        vec![
            ("public".into(), "notes".into()),
            ("app".into(), "tasks".into()),
        ]
    );
    for bad in [
        "pg_stat",
        "information_schema.t",
        "_k2_migrations",
        "9no",
        "a.b.c",
        "",
        "public.",
    ] {
        assert!(
            normalize_relations(&[bad.into()]).is_err(),
            "{bad} must be rejected before SQL"
        );
    }
}

#[test]
fn privilege_sync_sql_listed_is_select_not_all_tables() {
    let sql = privilege_sync_sql(
        "ws_docs",
        &[SyncGrant {
            role: "ws_patty_agent".into(),
            login: String::new(),
            level: "read".into(),
            relations: vec![
                ("public".into(), "notes".into()),
                ("app".into(), "tasks".into()),
            ],
        }],
    );
    assert!(sql.contains("GRANT SELECT ON TABLE"), "{sql}");
    assert!(sql.contains("'notes'"), "{sql}");
    assert!(sql.contains("'tasks'"), "{sql}");
    assert!(sql.contains("REVOKE ALL ON TABLE %s FROM"), "{sql}");
    assert!(sql.contains("REVOKE ALL ON SEQUENCES"), "{sql}");
    for stmt in sql.split(';') {
        if stmt.contains("'ws_patty_agent'") && stmt.to_ascii_uppercase().contains("GRANT") {
            assert!(
                !stmt.to_ascii_uppercase().contains("ON TABLE %S TO"),
                "listed grantee must not receive ALL TABLES: {stmt}"
            );
        }
    }
    assert!(
        sql.contains("ws_docs_agent")
            && sql.contains("GRANT SELECT, INSERT, UPDATE, DELETE ON TABLE %s TO"),
        "owner agent stays broad: {sql}"
    );
    let write = privilege_sync_sql(
        "ws_docs",
        &[SyncGrant {
            role: "ws_patty_agent".into(),
            login: String::new(),
            level: "write".into(),
            relations: vec![("public".into(), "invoices".into())],
        }],
    );
    assert!(
        write.contains("GRANT SELECT, INSERT, UPDATE, DELETE ON TABLE"),
        "{write}"
    );
    assert!(write.contains("deptype IN ('a', 'i')"), "{write}");
    assert!(
        write.contains("GRANT USAGE, SELECT, UPDATE ON SEQUENCE"),
        "{write}"
    );
    for stmt in write.split(';') {
        let up = stmt.to_ascii_uppercase();
        if stmt.contains("'ws_patty_agent'")
            && up.contains("GRANT")
            && up.contains("ON SEQUENCE %S TO")
        {
            panic!("write list must not grant every sequence: {stmt}");
        }
    }
}

#[test]
fn refuse_user_migration_does_not_scan_ensure_role_sql() {
    let role = ensure_role_sql("ws_docs_agent", "secret");
    assert!(role.to_ascii_uppercase().contains("CREATE ROLE"), "{role}");
    refuse_user_migration_sql("-- platform CREATE ROLE lives elsewhere\nSELECT 1;\n")
        .expect("comment mentioning CREATE ROLE applies");
}

/// A secret goes with a workspace's own login.
#[test]
fn a_secret_goes_with_a_workspaces_own_login() {
    use crate::{secrets::MemSecretStore, sysops::FakeSystemOps};
    k2_core::db::init_for_tests();
    let id = uuid::Uuid::new_v4().to_string();
    k2_core::db::shared()
        .lock()
        .execute("INSERT INTO projects (id, name, path) VALUES (?1, ?1, ?2)", rusqlite::params![id, format!("/tmp/k2-mint-{id}")])
        .unwrap();
    let (ops, secrets, cl) = (FakeSystemOps::baked(), MemSecretStore::default(), Cluster::legacy_primary(16));
    let own = default_agent_role(&id);
    let stranger = default_agent_role(&uuid::Uuid::new_v4().to_string());
    let migrator = format!("{}_migrator", pg_ident_for_project(&id));
    for role in ["postgres", "service_role", "shop_migrator", "shop_agent", "shop_authenticator", "ws_shop_agent", &stranger, &migrator] {
        for create in [true, false] {
            let e = ws_login::mint(&ops, &secrets, role, create, &cl).map(|_| ()).expect_err(role);
            assert_eq!(e.code(), "usage", "{role}: {}", e.hint());
        }
    }
    assert!(ops.pg.lock().unwrap().helper_sql.is_empty(), "nothing ran");
    ws_login::mint(&ops, &secrets, &own, true, &cl).map(|_| ()).expect("its own login");
    assert!(ops.pg.lock().unwrap().helper_sql.iter().any(|s| s.contains(&own)));
}

/// A new database's name and roles are its own.
#[test]
fn a_new_database_takes_no_name_in_use() {
    // Other tests clear the databases' records while they hold this.
    let _g = crate::sql_server_test_lock();
    k2_core::db::init_for_tests();
    let (own, other) = (uuid::Uuid::new_v4().to_string(), uuid::Uuid::new_v4().to_string());
    let name = format!("shop_{}", &own[..8]);
    {
        let h = k2_core::db::shared();
        let conn = h.lock();
        for id in [&own, &other] {
            conn.execute("INSERT INTO projects (id, name, path) VALUES (?1, ?1, ?2)", rusqlite::params![id, format!("/tmp/k2-names-{id}")]).unwrap();
        }
        conn.execute(
            "INSERT INTO sql_databases (id, project_id, name, status, created_at) VALUES (?1, ?2, ?3, 'active', 1)",
            rusqlite::params![uuid::Uuid::new_v4().to_string(), other, name],
        )
        .unwrap();
    }
    for taken in [name.as_str(), &pg_ident_for_project(&other)] {
        assert_eq!(refuse_names_in_use(&own, taken).expect_err(taken).code(), "usage");
    }
    refuse_names_in_use(&own, &pg_ident_for_project(&own)).expect("its own first database");
    refuse_names_in_use(&own, &format!("{name}_2")).expect("a free name");
    let h = k2_core::db::shared();
    h.lock().execute("UPDATE sql_databases SET status = 'dropped' WHERE name = ?1", [&name]).unwrap();
    refuse_names_in_use(&own, &name).expect("free again after a drop");
}

/// Without a name, a verb that changes or copies a database is for one the
/// workspace owns.
#[test]
fn without_a_name_only_the_workspaces_own_database_counts() {
    use crate::{secrets::MemSecretStore, sysops::FakeSystemOps};
    let _g = crate::sql_server_test_lock();
    k2_core::db::init_for_tests();
    let dir = std::env::temp_dir().join(format!("k2-own-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(dir.join(".k2/db/dumps")).unwrap();
    let path = dir.to_string_lossy().into_owned();
    let (owner, guest) = (uuid::Uuid::new_v4().to_string(), uuid::Uuid::new_v4().to_string());
    {
        let h = k2_core::db::shared();
        let conn = h.lock();
        for t in ["sql_grants", "sql_server", "sql_clusters", "sql_databases"] {
            conn.execute(&format!("DELETE FROM {t}"), []).unwrap();
        }
        conn.execute("INSERT INTO sql_server (id, status, installed_major, listen, updated_at) VALUES (1, 'running', 16, 'localhost', 1)", []).unwrap();
        for (id, at) in [(&owner, format!("{path}-o")), (&guest, path.clone())] {
            conn.execute("INSERT INTO projects (id, name, path) VALUES (?1, ?1, ?2)", rusqlite::params![id, at]).unwrap();
        }
    }
    let (ops, secrets) = (FakeSystemOps::baked(), MemSecretStore::default());
    let shared = create_database(&ops, &secrets, &owner, 5, None, None).unwrap()["name"].as_str().unwrap().to_string();
    grant_access(&ops, &secrets, None, &shared, &guest, "write", true, &[]).unwrap();
    assert_eq!(active_row(&guest).unwrap().name, shared, "reading it without a name stays");

    let none = [
        migrate_db(&ops, &secrets, &guest, None, &path, None).err(),
        dump_db(&ops, &secrets, &guest, None, &path, None).err(),
        drop_database_db(&ops, &guest, None).err(),
        database_status(&ops, &secrets, &guest).err(),
    ];
    for e in none {
        let e = e.expect("no database of its own");
        assert_eq!(e.code(), "not_found", "{}", e.hint());
        assert!(e.hint().contains("no database of its own"), "{}", e.hint());
    }
    assert_eq!(target_row(&owner, None).unwrap().name, shared, "it is still there");

    std::fs::write(dir.join(".k2/db/dumps/x.dump"), b"").unwrap();
    std::fs::write(dir.join(".k2/db/dumps/x.dump.grants.json"), br#"{"grants":[]}"#).unwrap();
    restore_db(&ops, &secrets, &guest, None, &path, ".k2/db/dumps/x.dump").unwrap_or_else(|e| panic!("{}", e.hint()));
    let own = target_row(&guest, None).expect("a new one of its own");
    assert_eq!((own.project_id.as_str(), own.name != shared), (guest.as_str(), true));
    assert_eq!(target_row(&owner, None).unwrap().name, shared);
    let _ = std::fs::remove_dir_all(dir);
}

/// A dump's grants file is read only from inside the workspace, only when
/// it is a file, and no further than a grants file can be.
#[cfg(unix)]
#[test]
fn a_grants_file_is_read_only_from_inside_the_workspace() {
    use crate::sysops::FakeSystemOps;
    let top = std::env::temp_dir().join(format!("k2-side-{}", uuid::Uuid::new_v4()));
    let ws = top.join("ws");
    std::fs::create_dir_all(ws.join(".k2/db/dumps")).unwrap();
    let ws = dunce::canonicalize(&ws).unwrap();
    let path = ws.to_string_lossy().into_owned();
    let ops = FakeSystemOps::default();
    let at = |name: &str| ws.join(format!(".k2/db/dumps/{name}"));
    let load = |name: &str| load_grants_sidecar(&ops, &path, &format!(".k2/db/dumps/{name}"), &at(name));
    let good = br#"{"databaseId":"","databaseName":"","grants":[]}"#;

    // Outside the workspace, through a link beside the dump.
    std::fs::write(top.join("elsewhere.json"), good).unwrap();
    std::fs::write(at("out.dump"), b"").unwrap();
    std::os::unix::fs::symlink(top.join("elsewhere.json"), at("out.dump.grants.json")).unwrap();
    let e = load("out.dump").expect_err("a grants file outside the workspace is refused");
    assert_eq!(e.code(), "usage", "{}", e.hint());

    // A pipe: refused at once, never waited on.
    std::fs::write(at("pipe.dump"), b"").unwrap();
    let fifo = std::ffi::CString::new(at("pipe.dump.grants.json").to_string_lossy().into_owned()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0, "mkfifo");
    let (tx, rx) = std::sync::mpsc::channel();
    let (p2, f2) = (path.clone(), at("pipe.dump"));
    std::thread::spawn(move || {
        let ops = FakeSystemOps::default();
        let _ = tx.send(load_grants_sidecar(&ops, &p2, ".k2/db/dumps/pipe.dump", &f2).map(|s| s.is_some()).map_err(|e| e.code().to_string()));
    });
    let got = rx.recv_timeout(std::time::Duration::from_secs(10)).expect("a pipe as the grants file is answered within 10 s");
    assert_eq!(got, Err("usage".to_string()), "a pipe isn't a grants file");

    // Too large: refused, and read no further than one byte past the limit.
    std::fs::write(at("big.dump"), b"").unwrap();
    std::fs::write(at("big.dump.grants.json"), vec![b' '; super::restore_grants::MAX_FILE + 10]).unwrap();
    assert_eq!(load("big.dump").expect_err("too large").code(), "usage");
    assert_eq!(read_at_most(&at("big.dump.grants.json"), 7).unwrap().len(), 7, "the read stops at its limit");

    // Inside, a file: read; none at all: none.
    std::fs::write(at("ok.dump"), b"").unwrap();
    std::fs::write(at("ok.dump.grants.json"), good).unwrap();
    assert!(load("ok.dump").unwrap_or_else(|e| panic!("{}", e.hint())).is_some());
    std::fs::write(at("none.dump"), b"").unwrap();
    assert!(load("none.dump").unwrap_or_else(|e| panic!("{}", e.hint())).is_none());
    let _ = std::fs::remove_dir_all(top);
}

/// The server's own sessions in a database have the server's limits,
/// whatever the database's owner set there.
#[test]
fn the_pins_limits_are_the_servers_own() {
    for (guc, value) in crate::sysops::GUC_PINNED.iter().filter(|(g, _)| g.ends_with("_timeout")) {
        assert!(PIN_SEARCH_PATH.contains(&format!("SET {guc} = '{value}';")), "{guc}");
        assert!(k2_root_proto::pg_major::SAFE_PGOPTIONS.contains(&format!(" -c {guc}={value}")), "{guc}");
    }
    assert!(PIN_SEARCH_PATH.contains("SET default_transaction_read_only = off;") && PIN_SEARCH_PATH.contains("SET lock_timeout = 0;"));
}

/// From Postgres 17 on the whole transaction has the server's limit too, in
/// the daemon's pin and in the helper's options; 16 never gets the name.
#[test]
fn from_17_on_the_whole_transaction_has_the_servers_limit() {
    let sql = b"SELECT 1;\n";
    let on16 = String::from_utf8(super::pin_for(16, sql)).unwrap();
    let on17 = String::from_utf8(super::pin_for(17, sql)).unwrap();
    assert_eq!(on16, format!("{PIN_SEARCH_PATH}SELECT 1;\n"));
    assert_eq!(on17, format!("{PIN_SEARCH_PATH}SET transaction_timeout = '60s';\nSELECT 1;\n"));
    assert_eq!(k2_root_proto::pg_major::safe_pgoptions(16), k2_root_proto::pg_major::SAFE_PGOPTIONS);
    assert_eq!(k2_root_proto::pg_major::safe_pgoptions(17), format!("{} -c transaction_timeout=60s", k2_root_proto::pg_major::SAFE_PGOPTIONS));
    assert!(!k2_root_proto::pg_major::SAFE_PGOPTIONS.contains("transaction_timeout"));
}

/// A grant kept in the file beside the records as moved, but taken back and
/// made again since (another time on record), isn't taken for a moved one:
/// its App stays on the login and the records don't name it.
#[test]
fn a_kept_move_of_a_grant_made_again_since_is_not_recorded() {
    let _g = crate::sql_server_test_lock();
    k2_core::db::init_for_tests();
    let (db_id, owner, ws) = (uuid::Uuid::new_v4().to_string(), uuid::Uuid::new_v4().to_string(), uuid::Uuid::new_v4().to_string());
    let name = format!("kept_{}", &db_id[..8]);
    let row = DbRow {
        id: db_id.clone(),
        name: name.clone(),
        project_id: owner.clone(),
        agent_secret_ref: None,
        migrator_secret_ref: None,
        status: "active".into(),
        bind_role: None,
    };
    let file = k2_core::paths::k2_home().join("db").join(format!("grants-moved-{db_id}.json"));
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let inherit = || -> String {
        k2_core::db::shared().lock().query_row("SELECT inherit_from FROM app_db_connections WHERE database_name = ?1", [&name], |r| r.get(0)).unwrap()
    };
    let recorded = || moved::of(&k2_core::db::shared().lock(), &db_id).unwrap();
    {
        let h = k2_core::db::shared();
        let conn = h.lock();
        conn.execute(
            "INSERT INTO sql_grants (database_id, project_id, level, can_manage, created_at, updated_at) VALUES (?1, ?2, 'read', 0, 200, 200)",
            rusqlite::params![db_id, ws],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO app_db_connections (app_id, database_name, database_project, group_role, login_role, inherit_from, created_by, created_at) VALUES (?4, ?1, ?2, 'g', 'l', ?3, 'owner', 1)",
            rusqlite::params![name, owner, default_agent_role(&ws), format!("app-{}", &db_id[..8])],
        )
        .unwrap();
    }
    // Kept with the time of a grant since taken back: not moved.
    std::fs::write(&file, format!("{{\"{ws}\": 100}}")).unwrap();
    moved::record(&row, &[]).expect("record");
    assert_eq!(inherit(), default_agent_role(&ws), "the App stays on the login");
    assert!(!recorded().contains(&ws), "the records don't name it as moved");
    assert!(!file.exists(), "the file is read and goes");
    // Kept with the time on record: moved.
    std::fs::write(&file, format!("{{\"{ws}\": 200}}")).unwrap();
    moved::record(&row, &[]).expect("record");
    assert_eq!(inherit(), groups::group_role(&name, &ws), "the App is on the grant's role");
    assert!(recorded().contains(&ws), "the records name it as moved");
    let h = k2_core::db::shared();
    let conn = h.lock();
    conn.execute("DELETE FROM app_db_connections WHERE database_name = ?1", [&name]).unwrap();
    conn.execute("DELETE FROM sql_grants WHERE database_id = ?1", [&db_id]).unwrap();
}

/// The dump made before a removal of people says who has a grant, and on
/// which tables only, like one asked for.
#[test]
fn the_dump_before_a_removal_names_a_grants_tables() {
    let _g = crate::sql_server_test_lock();
    k2_core::db::init_for_tests();
    let (id, other) = (uuid::Uuid::new_v4().to_string(), uuid::Uuid::new_v4().to_string());
    let dir = std::env::temp_dir().join(format!("k2-sql-dump-tables-{id}"));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.to_string_lossy().into_owned();
    let (ops, secrets) = (crate::sysops::FakeSystemOps::baked(), crate::secrets::MemSecretStore::default());
    {
        let h = k2_core::db::shared();
        let conn = h.lock();
        conn.execute("DELETE FROM sql_server", []).unwrap();
        conn.execute("INSERT INTO sql_server (id, status, installed_major, listen, updated_at) VALUES (1, 'running', 16, 'localhost', 1)", []).unwrap();
        for (p, at) in [(&id, path.as_str()), (&other, "/tmp/k2-sql-dump-tables-other")] {
            conn.execute("INSERT INTO projects (id, name, path) VALUES (?1, ?1, ?2)", rusqlite::params![p, at]).unwrap();
        }
    }
    create_database(&ops, &secrets, &id, 1, None, None).expect("create");
    let row = active_row(&id).expect("its record");
    {
        let h = k2_core::db::shared();
        let conn = h.lock();
        conn.execute("INSERT INTO sql_grants (database_id, project_id, level, can_manage, created_at, updated_at) VALUES (?1, ?2, 'read', 0, 1, 1)", [&row.id, &other]).unwrap();
        conn.execute("INSERT INTO sql_grant_relations (database_id, project_id, schema_name, relation_name, position) VALUES (?1, ?2, 'public', 'invoices', 0)", [&row.id, &other]).unwrap();
    }
    for whose in [DumpFor::Asked, DumpFor::Safety] {
        let made = dump_file(&ops, &secrets, &id, Some(&row.name), &path, None, whose).expect("dump");
        let body = std::fs::read_to_string(dir.join(made["grantsPath"].as_str().unwrap())).expect("its grants");
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["grants"][0]["projectId"], other.as_str(), "{whose:?}: {v}");
        assert_eq!(v["grants"][0]["relations"], serde_json::json!(["public.invoices"]), "{whose:?}: {v}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
