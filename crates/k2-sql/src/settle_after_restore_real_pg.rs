//! Real Postgres: who may do what after a restore, beside
//! `restore_settle_real_pg.rs`'s drills (the same rig and records).

use super::*;

/// PUBLIC has `what` on `obj` (`kind`: relation, namespace, proc, …).
fn public_has(srv: &Server, sql_acl: &str) -> bool {
    !srv.su(DB, &format!("SELECT 1 FROM ({sql_acl}) x(acl), aclexplode(x.acl) a WHERE a.grantee = 0;")).is_empty()
}

/// A session (as postgres, so a restore leaves it open) holding a
/// temporary table, sequence and view of `login`'s.
fn temp_session(srv: &Server, login: &str) -> std::process::Child {
    let child = std::process::Command::new(format!("{}/psql", bin()))
        .args(["-X", "-q", "-h", &srv.sock(), "-p", &PORT.to_string(), "-U", "postgres", "-d", DB, "-v", "ON_ERROR_STOP=1", "-c"])
        .arg(format!("SET ROLE \"{login}\""))
        .args(["-c", "CREATE TEMP TABLE k2tt (id int)", "-c", "CREATE TEMP SEQUENCE k2ts", "-c", "CREATE TEMP VIEW k2tv AS SELECT 1 AS x", "-c", "RESET ROLE", "-c", "SELECT pg_sleep(90)"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("psql");
    for _ in 0..50 {
        if temps_of(srv).len() == 3 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    child
}

/// The session's temporary objects, with their owners.
fn temps_of(srv: &Server) -> Vec<String> {
    srv.su(DB, "SELECT c.relname::text || ' ' || pg_get_userbyid(c.relowner) FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE c.relname IN ('k2tt', 'k2ts', 'k2tv') AND n.nspname LIKE 'pg\\_temp%' ORDER BY c.relname COLLATE \"C\";")
}
fn temps_want(login: &str) -> Vec<String> {
    ["k2ts", "k2tt", "k2tv"].iter().map(|t| format!("{t} {login}")).collect()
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

/// What a workspace's login made is the migrator's after a restore, also
/// when that login owns a database too (then it is done object by object):
/// each partition, a table's own sequences, an operator class and family.
#[test]
#[ignore = "runs only with REALPG_RESTORE=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_what_a_login_with_a_database_made_is_the_migrators() {
    let _g = crate::sql_server_test_lock();
    let x = fx();
    let srv = x.rig.main;
    let mut f = Vec::new();
    let mig = format!("{DB}_migrator");
    x.migrate(DB, "0001_init", SCHEMA);
    let maker = ws("maker");
    x.grant(DB, &maker, "write", false, &[]).expect("grant");
    x.dump("own.dump");
    let l = role(&maker);
    srv.su("postgres", &format!("CREATE DATABASE k2drill_other OWNER \"{l}\";"));
    srv.su(
        DB,
        &format!(
            "CREATE TABLE public.pt (id int) PARTITION BY RANGE (id);\n\
             CREATE TABLE public.pt1 PARTITION OF public.pt FOR VALUES FROM (0) TO (10);\n\
             CREATE TABLE public.ts (id serial, g int GENERATED ALWAYS AS IDENTITY);\n\
             CREATE OPERATOR FAMILY public.k2fam USING btree;\n\
             CREATE OPERATOR CLASS public.k2ops FOR TYPE int4 USING btree AS OPERATOR 1 <, OPERATOR 2 <=, OPERATOR 3 =, OPERATOR 4 >=, OPERATOR 5 >, FUNCTION 1 btint4cmp(int4, int4);\n\
             ALTER TABLE public.pt OWNER TO \"{l}\"; ALTER TABLE public.pt1 OWNER TO \"{l}\"; ALTER TABLE public.ts OWNER TO \"{l}\";\n\
             ALTER OPERATOR FAMILY public.k2fam USING btree OWNER TO \"{l}\";\n\
             ALTER OPERATOR CLASS public.k2ops USING btree OWNER TO \"{l}\"; ALTER OPERATOR FAMILY public.k2ops USING btree OWNER TO \"{l}\";"
        ),
    );
    // A session that stays across the restore holds a temporary table,
    // sequence and view of the login's: they go with that session, never to
    // the migrator, and nothing changes them.
    let mut session = temp_session(srv, &l);
    check("the session's temporary objects are there", temps_of(srv).len() == 3, temps_of(srv), &mut f);
    let r = x.restore("own.dump");
    let left = temps_of(srv);
    let _ = session.kill();
    let _ = session.wait();
    check("the restore answers ok", r.is_ok(), say(&r), &mut f);
    check("the session's temporary objects are its login's still", left == temps_want(&l), &left, &mut f);
    let mut owners = srv.su(
        DB,
        "SELECT x FROM (\n\
           SELECT c.relname::text || ' ' || pg_get_userbyid(c.relowner) AS x FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = 'public' AND c.relname IN ('pt', 'pt1', 'ts', 'ts_id_seq', 'ts_g_seq')\n\
           UNION ALL SELECT 'class ' || opcname || ' ' || pg_get_userbyid(opcowner) FROM pg_opclass WHERE opcname = 'k2ops'\n\
           UNION ALL SELECT 'family ' || opfname || ' ' || pg_get_userbyid(opfowner) FROM pg_opfamily WHERE opfname IN ('k2fam', 'k2ops')) y ORDER BY 1;",
    );
    owners.sort();
    let want: Vec<String> = ["class k2ops", "family k2fam", "family k2ops", "pt", "pt1", "ts", "ts_g_seq", "ts_id_seq"].iter().map(|o| format!("{o} {mig}")).collect();
    check("each is the migrator's", owners == want, &owners, &mut f);
    srv.su("postgres", "DROP DATABASE k2drill_other;");
    done(x, vec![&maker], f);
}

/// While a restore runs, what it runs as the migrator can't let anyone in:
/// the database is the superuser's meanwhile. A session that came in anyway
/// ends before the door opens. After it the database and `public` are as
/// they were.
#[test]
#[ignore = "runs only with REALPG_RESTORE=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_what_a_restore_runs_lets_nobody_in() {
    let _g = crate::sql_server_test_lock();
    let x = fx();
    let srv = x.rig.main;
    let mut f = Vec::new();
    let mig = format!("{DB}_migrator");
    x.migrate(DB, "0001_init", SCHEMA);
    let reader = ws("reader");
    x.grant(DB, &reader, "read", false, &[]).expect("grant");
    x.dump("in.dump");
    let (r, pw) = (role(&reader), x.pw(&reader));
    type Seen = Vec<(String, Result<Vec<String>, String>)>;
    let seen: Arc<Mutex<Seen>> = Arc::default();
    let open: Arc<Mutex<Option<std::process::Child>>> = Arc::default();
    let (s, o, m, r2, pw2) = (seen.clone(), open.clone(), mig.clone(), r.clone(), pw.clone());
    *x.rig.hook.lock().unwrap() = Some(Arc::new(move |at| {
        if at == "restoring" {
            // What a function of the dump's could run as the migrator.
            let tried = srv.script(&m, DB, &format!("GRANT CONNECT ON DATABASE \"{DB}\" TO PUBLIC;"));
            let public = srv.su("postgres", &format!("SELECT count(*) FROM pg_database d, aclexplode(d.datacl) a WHERE d.datname = '{DB}' AND a.grantee = 0 AND a.privilege_type = 'CONNECT';"));
            s.lock().unwrap().push(("the migrator opens the door".into(), tried.map(|_| public)));
            s.lock().unwrap().push(("another workspace's login comes in".into(), login(*PORT, &r2, &pw2, DB, "SELECT 1;").map(|o| vec![o])));
        }
        if at == "restored" {
            // However it came in: a session open when the records are set.
            srv.su("postgres", &format!("GRANT CONNECT ON DATABASE \"{DB}\" TO PUBLIC;"));
            let child = std::process::Command::new(format!("{}/psql", bin()))
                .args(["-X", "-h", "127.0.0.1", "-p", &PORT.to_string(), "-U", &r2, "-d", DB, "-c", "SELECT pg_sleep(90);"])
                .env("PGPASSWORD", &pw2)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .expect("psql");
            *o.lock().unwrap() = Some(child);
            let inside = format!("SELECT count(*) FROM pg_stat_activity WHERE usename = '{r2}' AND datname = '{DB}';");
            for _ in 0..50 {
                if srv.su("postgres", &inside) == ["1"] {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            s.lock().unwrap().push(("a session is in before the records are set".into(), Ok(srv.su("postgres", &inside))));
        }
    }));
    let done_r = x.restore("in.dump");
    *x.rig.hook.lock().unwrap() = None;
    let got = seen.lock().unwrap().clone();
    check("the restore answers ok", done_r.is_ok(), say(&done_r), &mut f);
    let said = |what: &str| got.iter().find(|(w, _)| w == what).map(|(_, r)| r.clone());
    check(
        "the migrator can't open the door meanwhile",
        said("the migrator opens the door").is_some_and(|r| match r {
            Err(e) => e.contains("permission denied"),
            Ok(v) => v == ["0"],
        }),
        &got,
        &mut f,
    );
    check("nobody else comes in meanwhile", said("another workspace's login comes in").is_some_and(|r| r.is_err_and(|e| e.contains("permission denied for database"))), &got, &mut f);
    check("the session was in", said("a session is in before the records are set").is_some_and(|r| r == Ok(vec!["1".to_string()])), &got, &mut f);
    let left = srv.su("postgres", &format!("SELECT count(*) FROM pg_stat_activity WHERE usename = '{r}' AND datname = '{DB}';"));
    check("it ended before the door opened", left == ["0"], &left, &mut f);
    if let Some(mut c) = open.lock().unwrap().take() {
        let _ = c.kill();
        let _ = c.wait();
    }
    let owner = srv.su("postgres", &format!("SELECT pg_get_userbyid(datdba) FROM pg_database WHERE datname = '{DB}';"));
    check("the database is the migrator's again", owner == [mig.clone()], &owner, &mut f);
    let public = srv.su(DB, "SELECT nspowner::regrole::text FROM pg_namespace WHERE nspname = 'public';");
    check("public is the database owner's again", public == ["pg_database_owner"], &public, &mut f);
    let back = login(*PORT, &r, &pw, DB, "SELECT count(*) FROM public.people;");
    check("the workspace comes in as the records say", back.as_deref() == Ok("1"), &back, &mut f);
    let as_mig = srv.script(&mig, DB, "CREATE TABLE public.after (id int); DROP TABLE public.after;");
    check("the migrator makes tables in public again", as_mig.is_ok(), &as_mig, &mut f);
    done(x, vec![&reader], f);
}

/// A login that owns only a session's temporary objects here, and a
/// database elsewhere (so it is done object by object): a restore and a
/// revoke of its grant both go through, and the objects stay the session's.
#[test]
#[ignore = "runs only with REALPG_RESTORE=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_a_login_with_only_temporary_objects_comes_through() {
    let _g = crate::sql_server_test_lock();
    let x = fx();
    let srv = x.rig.main;
    let mut f = Vec::new();
    x.migrate(DB, "0001_init", SCHEMA);
    let temp = ws("temp");
    x.grant(DB, &temp, "write", false, &[]).expect("grant");
    x.dump("temp.dump");
    let l = role(&temp);
    srv.su("postgres", &format!("CREATE DATABASE k2drill_temp OWNER \"{l}\";"));
    let mut session = temp_session(srv, &l);
    check("the session's temporary objects are there", temps_of(srv) == temps_want(&l), temps_of(srv), &mut f);
    let r = x.restore("temp.dump");
    check("a restore answers ok", r.is_ok(), say(&r), &mut f);
    check("the temporary objects are the session's login's still", temps_of(srv) == temps_want(&l), temps_of(srv), &mut f);
    let v = x.on(|| ops::revoke_access(x.rig, Some(&x.a.id), DB, &temp.id));
    check("a revoke of its grant answers ok", v.is_ok(), v.as_ref().map_err(|e| e.hint().to_string()), &mut f);
    check("and leaves them alone", temps_of(srv) == temps_want(&l), temps_of(srv), &mut f);
    let _ = session.kill();
    let _ = session.wait();
    srv.su("postgres", "DROP DATABASE k2drill_temp;");
    done(x, vec![&temp], f);
}

/// The Supabase layer turned off (its record goes, its login is switched
/// off) and a restore meanwhile: the layer's roles aren't the database's
/// own then, so K2's open definers close to them. Turned on again, the
/// layer is all there: its roles run `auth.uid()` and K2's claims, its App
/// users read what they read, and its login signs in.
#[test]
#[ignore = "runs only with REALPG_RESTORE=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_the_layer_off_then_on_again_after_a_restore() {
    let _g = crate::sql_server_test_lock();
    let x = fx();
    let srv = x.rig.main;
    let mut f = Vec::new();
    x.migrate(DB, "0001_init", SCHEMA);
    let door = k2_root_proto::k2_auth::authenticator_role(DB).expect("a name for the layer's login");
    let on = || {
        srv.su("postgres", &k2_root_proto::k2_auth::authenticator_sql(DB, &door, "pw", 5).expect("door sql"));
        srv.su(DB, &k2_root_proto::k2_auth::auth_schema_sql(DB, &door).expect("auth sql"));
        layer_on_record(DB);
    };
    srv.su("postgres", &crate::import_supabase::standin::roles_sql());
    on();
    x.migrate(DB, "0002_notes", "CREATE TABLE notes (id int); INSERT INTO notes VALUES (1); GRANT SELECT ON notes TO authenticated;");
    let runs = |r: &str, sig: &str| srv.su(DB, &format!("SELECT has_function_privilege('{r}', '{sig}', 'EXECUTE');")) == ["t"];
    let reads = || srv.script("postgres", DB, "SET ROLE authenticated; SELECT count(*) FROM notes;");
    let layer_works = |when: &str, f: &mut Vec<String>| {
        check(&format!("{when}: anon runs auth.uid()"), runs("anon", "auth.uid()"), "", f);
        check(&format!("{when}: the layer's roles run the claims functions"), ["anon", "authenticated", "service_role"].iter().all(|r| runs(r, "k2.set_claims(text)") && runs(r, "k2.claims()")), "", f);
        check(&format!("{when}: authenticated reads notes"), reads().as_deref() == Ok(&["1".to_string()][..]), reads(), f);
        let signs = login(*PORT, &door, "pw", DB, "SELECT 1;");
        check(&format!("{when}: the layer's login signs in"), signs.as_deref() == Ok("1"), &signs, f);
    };
    layer_works("on", &mut f);
    x.dump("layer.dump");
    // Off, as `k5 app compat off` does: the record goes, the login is off.
    k2_core::db::shared().lock().execute("DELETE FROM app_compat", []).expect("app_compat");
    srv.su("postgres", &k2_root_proto::k2_auth::authenticator_off_sql(&door).expect("off sql"));
    let r = x.restore("layer.dump");
    check("off: a restore answers ok", r.is_ok(), say(&r), &mut f);
    check("off: authenticated still reads notes", reads().as_deref() == Ok(&["1".to_string()][..]), reads(), &mut f);
    on();
    layer_works("on again", &mut f);
    k2_core::db::shared().lock().execute("DELETE FROM app_compat", []).expect("app_compat");
    done(x, vec![], f);
}
