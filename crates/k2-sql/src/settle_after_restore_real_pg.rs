//! Real Postgres: who may do what after a restore, beside
//! `restore_settle_real_pg.rs`'s drills (the same rig and records).

use super::*;

/// PUBLIC has `what` on `obj` (`kind`: relation, namespace, proc, …).
fn public_has(srv: &Server, sql_acl: &str) -> bool {
    !srv.su(DB, &format!("SELECT 1 FROM ({sql_acl}) x(acl), aclexplode(x.acl) a WHERE a.grantee = 0;")).is_empty()
}

/// The Supabase layer's roles are the database's own only where the
/// server's records say the layer is on: never by a schema comment, which
/// the migrator or a dump writes. PUBLIC keeps nothing on K2's relations
/// and only USAGE on K2's schemas, and the SECURITY DEFINER functions K2
/// leaves open are known by their whole signature.
#[test]
#[ignore = "runs only with REALPG_RESTORE=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_the_supabase_layer_is_known_by_the_records() {
    let _g = crate::sql_server_test_lock();
    let x = fx();
    let srv = x.rig.main;
    let mut f = Vec::new();
    let mig = format!("{DB}_migrator");
    srv.su("postgres", "CREATE ROLE anon NOLOGIN; CREATE ROLE authenticated NOLOGIN; CREATE ROLE service_role NOLOGIN BYPASSRLS; CREATE ROLE k2drill_nobody NOLOGIN;");
    x.migrate(DB, "0001_init", SCHEMA);
    // What the migrator may write (or a dump brings): the layer's mark, a
    // table in `auth` and one in `k2` for everyone, CREATE in `k2`, an
    // overload of one of K2's open definers, and a definer of its own.
    let wrote = srv.script(
        &mig,
        DB,
        &format!(
            "CREATE SCHEMA auth; COMMENT ON SCHEMA auth IS '{}';\n\
             CREATE TABLE auth.extra (s text); INSERT INTO auth.extra VALUES ('a'); GRANT SELECT ON auth.extra TO PUBLIC;\n\
             CREATE TABLE k2.extra (s text); INSERT INTO k2.extra VALUES ('k'); GRANT SELECT ON k2.extra TO PUBLIC;\n\
             GRANT CREATE ON SCHEMA k2 TO PUBLIC;\n\
             CREATE FUNCTION k2.skin_uid(n int) RETURNS int LANGUAGE sql SECURITY DEFINER AS 'SELECT n';\n\
             CREATE FUNCTION app.counts() RETURNS bigint LANGUAGE sql SECURITY DEFINER AS 'SELECT count(*) FROM public.salaries';\n",
            k2_root_proto::k2_auth::AUTH_SCHEMA_MARK_K2
        ),
    );
    check("the migrator writes it all", wrote.is_ok(), &wrote, &mut f);
    x.dump("layer.dump");
    let r = x.restore("layer.dump");
    check("without the layer on record: the restore answers ok", r.is_ok(), say(&r), &mut f);
    let runs = |r: &str, sig: &str| srv.su(DB, &format!("SELECT has_function_privilege('{r}', '{sig}', 'EXECUTE');")) == ["t"];
    check(
        "the layer's roles aren't given the closed definer: a comment doesn't make them the database's",
        ["anon", "authenticated", "service_role"].iter().all(|r| !runs(r, "app.counts()")),
        ["anon", "authenticated", "service_role"].map(|r| runs(r, "app.counts()")),
        &mut f,
    );
    check("PUBLIC has nothing on auth.extra", !public_has(srv, "SELECT relacl FROM pg_class WHERE oid = 'auth.extra'::regclass"), "", &mut f);
    check("PUBLIC has nothing on k2.extra", !public_has(srv, "SELECT relacl FROM pg_class WHERE oid = 'k2.extra'::regclass"), "", &mut f);
    let k2_schema = |p: &str| srv.su(DB, &format!("SELECT has_schema_privilege('k2drill_nobody', 'k2', '{p}');")) == ["t"];
    check("PUBLIC may not CREATE in k2", !k2_schema("CREATE"), "", &mut f);
    check("PUBLIC keeps USAGE on k2", k2_schema("USAGE"), "", &mut f);
    check("nobody runs the overload k2.skin_uid(integer)", !runs("k2drill_nobody", "k2.skin_uid(integer)") && !runs("anon", "k2.skin_uid(integer)"), "", &mut f);
    check("the server's own open definers stay PUBLIC's", runs("k2drill_nobody", "k2.skin_uid()") && runs("k2drill_nobody", "k2.actor_info()"), "", &mut f);
    let closed = r.as_ref().map(|v| v["functionsClosed"].to_string()).unwrap_or_default();
    check("the answer names the App's definer and none in k2", closed.contains("app.counts()") && !closed.contains("k2."), &closed, &mut f);

    // On record, as `k2 app compat on` keeps it: the layer's roles are the
    // database's own, and K2's relations still aren't PUBLIC's.
    layer_on_record(DB);
    let r = x.restore("layer.dump");
    check("with the layer on record: the restore answers ok", r.is_ok(), say(&r), &mut f);
    check(
        "the layer's roles may run the closed definer, by name",
        ["anon", "authenticated", "service_role"].iter().all(|r| runs(r, "app.counts()")),
        ["anon", "authenticated", "service_role"].map(|r| runs(r, "app.counts()")),
        &mut f,
    );
    check("PUBLIC still has nothing on auth.extra", !public_has(srv, "SELECT relacl FROM pg_class WHERE oid = 'auth.extra'::regclass"), "", &mut f);
    check("nobody runs the overload, also with the layer on", !runs("k2drill_nobody", "k2.skin_uid(integer)") && !runs("anon", "k2.skin_uid(integer)"), "", &mut f);
    k2_core::db::shared().lock().execute("DELETE FROM app_compat", []).expect("app_compat");
    srv.su("postgres", "DROP ROLE k2drill_nobody;");
    done(x, vec![], f);
}

/// A foreign-data wrapper and a foreign server PUBLIC may use go with the
/// rest of PUBLIC's rights after a restore, and no default right for PUBLIC
/// or a role that went is left.
#[test]
#[ignore = "runs only with REALPG_RESTORE=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_foreign_servers_and_default_rights_close_to_public() {
    let _g = crate::sql_server_test_lock();
    let x = fx();
    let srv = x.rig.main;
    let mut f = Vec::new();
    let mig = format!("{DB}_migrator");
    x.migrate(DB, "0001_init", SCHEMA);
    let reader = ws("reader");
    x.grant(DB, &reader, "read", false, &[]).expect("grant");
    x.dump("fdw.dump");
    srv.su(
        DB,
        &format!(
            "CREATE FOREIGN DATA WRAPPER k2drill_fdw; CREATE SERVER k2drill_srv FOREIGN DATA WRAPPER k2drill_fdw;\n\
             GRANT USAGE ON FOREIGN DATA WRAPPER k2drill_fdw TO PUBLIC; GRANT USAGE ON FOREIGN SERVER k2drill_srv TO PUBLIC;\n\
             ALTER DEFAULT PRIVILEGES FOR ROLE \"{mig}\" GRANT SELECT ON TABLES TO PUBLIC;\n\
             ALTER DEFAULT PRIVILEGES FOR ROLE \"{mig}\" IN SCHEMA app GRANT SELECT ON TABLES TO \"{}\";",
            role(&reader)
        ),
    );
    let r = x.restore("fdw.dump");
    check("the restore answers ok", r.is_ok(), say(&r), &mut f);
    check("PUBLIC may not use the wrapper", !public_has(srv, "SELECT fdwacl FROM pg_foreign_data_wrapper WHERE fdwname = 'k2drill_fdw'"), "", &mut f);
    check("PUBLIC may not use the server", !public_has(srv, "SELECT srvacl FROM pg_foreign_server WHERE srvname = 'k2drill_srv'"), "", &mut f);
    let defaults = srv.su(DB, &format!("SELECT d.defaclobjtype::text || ' ' || CASE WHEN a.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(a.grantee)::text END FROM pg_default_acl d, aclexplode(d.defaclacl) a WHERE a.grantee = 0 OR pg_get_userbyid(a.grantee) = '{}' ORDER BY 1;", role(&reader)));
    check("no default right for PUBLIC or the workspace's login is left", defaults.is_empty(), &defaults, &mut f);
    srv.su(DB, "DROP SERVER k2drill_srv; DROP FOREIGN DATA WRAPPER k2drill_fdw;");
    done(x, vec![&reader], f);
}
