//! Real Postgres: what K2's identity helpers (`k2.skin_uid()`,
//! `k2.actor_info()` and friends, `k2.internal_table_ok()`, `k2.claims()`)
//! answer and what they cost. Policies call them, often once per row.
//!
//! `#[ignore]`: the tests run only where REALPG_HELPERS=1 is set, with a
//! Postgres server's binaries (`REALPG_BIN`), as an ordinary user, on a
//! Linux compute node (never a Mac). `scripts/test/db-helper-drills.sh`
//! runs them on Postgres 16 and 17. Each makes its own throwaway server.
//!
//! - [`real_pg_helpers_answer_as_before`]: 0.47.6's text (`helpers_0476.sql`,
//!   installed beside this build's under other names) and this build's,
//!   asked side by side in the same session, over a matrix of rights on
//!   `k2.set_principal`, logins and session states. Every answer and every
//!   error is the same, called directly and through row security. Broken
//!   variants of the new text are asked too: the matrix must catch each.
//! - [`real_pg_helpers_stay_cheap`]: a query over 6000 rows whose policy
//!   calls a helper once per row, against the same query with a trivial
//!   STABLE plpgsql function in its place, on the same server in the same
//!   run. A ratio of CPU times, not milliseconds: nodes differ and are busy.
//! - [`policy_fixes`]: every statement the policy warning prints is run, and
//!   shows and takes the same rows as the policy it replaces.
//! - [`real_pg_the_seal_is_altered_once`]: a database sealed by an older
//!   version gets the policy that calls the guard once per statement.

use std::path::Path;

use super::*;
use crate::test_pg::{bin, check, run, Server};

#[path = "real_pg_policy_fixes.rs"]
mod policy_fixes;

const OLDER: &str = include_str!("helpers_0476.sql");
const A: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const B: &str = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
const C: &str = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";
/// The helpers compared, as they're named in `k2`.
const COMPARED: [&str; 6] = ["skin_uid", "actor_info", "actor_kind", "actor", "internal_table_ok", "claims"];

struct Rig {
    srv: &'static Server,
    _stop: crate::test_pg::Stop,
    _home: k2_core::test_env::TempHome,
    _dir: tempdir::Dir,
    secrets: crate::secrets::FileSecretStore,
    pid: String,
    path: String,
    db: String,
    agent: String,
    migrator: String,
    /// The compat doors' login (`k2.claims()` reads the claims setting only there).
    door: String,
}

/// A folder of the test's own, removed at the end.
mod tempdir {
    pub struct Dir(pub std::path::PathBuf);
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

/// A server, and a database K2's own create, migrate and compat turn-on made.
fn rig(port: u16, tag: &str) -> Rig {
    assert_eq!(std::env::var("REALPG_HELPERS").as_deref(), Ok("1"), "REALPG_HELPERS=1 marks the throwaway job");
    let (srv, stop) = Server::start(port, tag);
    eprintln!("server: {}", run(&format!("{}/postgres", bin()), &["--version"], &[], None).expect("postgres --version"));
    let home = k2_core::test_env::TempHome::new();
    k2_core::db::init_for_tests();
    seed_running_sidecar();
    let dir = std::env::temp_dir().join(format!("k2-{tag}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(dir.join(".k2/db/migrations")).unwrap();
    std::fs::write(dir.join(".k2/db/migrations/0001_one.sql"), "CREATE TABLE one (id int PRIMARY KEY);\n").unwrap();
    let path = dir.to_string_lossy().into_owned();
    let pid = insert_project_handle("real-pg-helpers", &path, &format!("{tag}{}", &uuid::Uuid::new_v4().to_string()[..8]));
    let secrets = crate::secrets::FileSecretStore::default();
    let created = ops::create_database(srv, &secrets, &pid, 1, None, None).expect("create db");
    let db = created["name"].as_str().expect("db name").to_string();
    ops::migrate(srv, &secrets, &pid, &path, None).expect("migrate");
    let on = crate::compat_ops::turn_on(srv, &secrets, &crate::db_roles::record::id_of(&db), &db, None, &[]).expect("compat on");
    Rig {
        srv,
        _stop: stop,
        _home: home,
        _dir: tempdir::Dir(dir),
        secrets,
        pid,
        path,
        agent: format!("{db}_agent"),
        migrator: format!("{db}_migrator"),
        door: on.authenticator,
        db,
    }
}

/// `sql` in one session as `role`, going on after an error: the rows only.
fn session(srv: &Server, role: &str, db: &str, sql: &str) -> Vec<String> {
    let p = srv.port.to_string();
    let args = ["-X", "-q", "-tA", "-h", &srv.sock(), "-p", &p, "-U", role, "-d", db, "-v", "ON_ERROR_STOP=0"];
    let out = run(&format!("{}/psql", bin()), &args, &[], Some(sql.as_bytes())).unwrap_or_else(|e| panic!("psql as {role}: {e}\n{sql}"));
    out.lines().map(str::to_string).collect()
}

/// One helper's `CREATE … GRANT` text out of 0.47.6's, renamed `k2.was_*`
/// (with every call it makes to another helper), so it sits beside ours.
fn older_beside(door: &str) -> String {
    let mut out = String::new();
    for f in COMPARED {
        let head = format!("CREATE OR REPLACE FUNCTION k2.{f}(");
        let at = OLDER.find(&head).unwrap_or_else(|| panic!("{f} in helpers_0476.sql"));
        let end = OLDER[at + 1..].find("CREATE OR REPLACE FUNCTION").map_or(OLDER.len(), |i| at + 1 + i);
        out.push_str(&OLDER[at..end]);
    }
    // set_principal / clear_principal follow skin_uid in the file; they are
    // not copied (their text starts with its own CREATE).
    for f in COMPARED {
        out = out.replace(&format!("k2.{f}("), &format!("k2.was_{f}("));
    }
    out.replace("'AUTHN'", &format!("'{door}'"))
}

/// The new `k2.skin_uid()` with one thing broken, as `k2.bad<n>_skin_uid()`.
fn broken() -> Vec<(&'static str, String)> {
    let new = k2_root_proto::k2_db::function_sql("skin_uid()").expect("skin_uid");
    let public = "IF NOT pg_catalog.has_function_privilege('public', fn, 'EXECUTE')\n     AND NOT pg_catalog.has_function_privilege(session_user, fn, 'EXECUTE WITH GRANT OPTION') THEN";
    let owner = "AND pg_catalog.pg_get_userbyid(c.relowner) = current_user";
    let cases: [(&'static str, &str, &str); 6] = [
        ("any right counts (PUBLIC's and the owner's too)", public, "IF true THEN"),
        ("PUBLIC's right counts", public, "IF NOT pg_catalog.has_function_privilege(session_user, fn, 'EXECUTE WITH GRANT OPTION') THEN"),
        ("the owner's right counts", public, "IF NOT pg_catalog.has_function_privilege('public', fn, 'EXECUTE') THEN"),
        ("a lock anyone made counts", owner, ""),
        ("the locks are not looked for", "IF pg_catalog.pg_my_temp_schema() <> 0 THEN", "IF false THEN"),
        ("the definer's right is read, not the session's", "has_function_privilege(session_user, fn, 'EXECUTE')", "has_function_privilege(current_user, fn, 'EXECUTE')"),
    ];
    cases
        .iter()
        .enumerate()
        .map(|(i, (what, from, to))| {
            assert!(new.contains(from), "{what}: {from} is in the text: {new}");
            (*what, new.replace(from, to).replace("k2.skin_uid(", &format!("k2.bad{i}_skin_uid(")))
        })
        .collect()
}

/// The rights on `k2.set_principal(uuid)` a database can have, K2's own
/// first. Each starts from K2's own.
fn acl_states(r: &Rig) -> Vec<(&'static str, String)> {
    let (agent, mig) = (&r.agent, &r.migrator);
    let f = "FUNCTION k2.set_principal(uuid)";
    vec![
        ("as K2 sets it", String::new()),
        ("PUBLIC too", format!("GRANT EXECUTE ON {f} TO PUBLIC;")),
        ("PUBLIC only", format!("GRANT EXECUTE ON {f} TO PUBLIC; REVOKE EXECUTE ON {f} FROM \"{agent}\";")),
        ("no one but the owner", format!("REVOKE EXECUTE ON {f} FROM \"{agent}\";")),
        ("not even the owner", format!("REVOKE EXECUTE ON {f} FROM \"{agent}\"; REVOKE EXECUTE ON {f} FROM postgres;")),
        ("owned by the migrator", format!("ALTER {f} OWNER TO \"{mig}\";")),
        ("owned by the migrator, PUBLIC too", format!("ALTER {f} OWNER TO \"{mig}\"; GRANT EXECUTE ON {f} TO PUBLIC;")),
        ("owned by the server login", format!("ALTER {f} OWNER TO \"{agent}\";")),
        ("with grant option", format!("GRANT EXECUTE ON {f} TO \"{agent}\" WITH GRANT OPTION;")),
        ("to a group and one login", format!("REVOKE EXECUTE ON {f} FROM \"{agent}\"; GRANT EXECUTE ON {f} TO p_group; GRANT EXECUTE ON {f} TO p_direct;")),
        (
            "Postgres's default (no ACL)",
            "DROP FUNCTION k2.set_principal(uuid); CREATE FUNCTION k2.set_principal(p uuid) RETURNS void LANGUAGE sql \
             AS $f$ SELECT set_config('k2.skin_principal', p::text, true) $f$;"
                .to_string(),
        ),
        ("the function is missing", format!("DROP {f};")),
    ]
}

fn acl_reset(r: &Rig) -> String {
    format!(
        "DROP FUNCTION IF EXISTS k2.set_principal(uuid);\n{}{}\n",
        k2_root_proto::k2_db::function_sql("set_principal(uuid)").expect("set_principal"),
        k2_root_proto::k2_db::server_role_grant_sql(&r.agent, &[])
    )
}

/// What a session did before it asks: `(name, SQL)`. A login that may not
/// do a step (SET ROLE, say) gets the error and goes on without it, so a
/// lock "K2 made" is the caller's own table where it can't be the migrator.
fn session_states(r: &Rig) -> Vec<(String, String)> {
    let (agent, mig) = (&r.agent, &r.migrator);
    let set = |v: &str| format!("SELECT set_config('k2.skin_principal', '{v}', false);\n");
    let actor = |p: &str| {
        format!(
            "CREATE TEMP TABLE pg_temp.k2_actor_lock (kind text NOT NULL, actor text NOT NULL, principal uuid NOT NULL, pass text, workspace text, on_behalf_of text) ON COMMIT PRESERVE ROWS;\n\
             INSERT INTO pg_temp.k2_actor_lock VALUES ('guest', 'guest:{p}', '{p}', 'p1', NULL, NULL);\n"
        )
    };
    let principal = |p: &str| {
        format!(
            "CREATE TEMP TABLE pg_temp.k2_principal_lock (id uuid) ON COMMIT PRESERVE ROWS;\n\
             INSERT INTO pg_temp.k2_principal_lock VALUES ({p});\n"
        )
    };
    let claims = format!(
        "CREATE TEMP TABLE pg_temp.k2_claims_lock (claims jsonb NOT NULL) ON COMMIT PRESERVE ROWS;\n\
         INSERT INTO pg_temp.k2_claims_lock VALUES ('{{\"sub\":\"{B}\",\"role\":\"authenticated\"}}');\n"
    );
    let readable = format!("GRANT SELECT ON ALL TABLES IN SCHEMA pg_temp TO \"{mig}\";\n");
    let as_mig = |sql: &str| format!("SET ROLE \"{mig}\";\n{sql}RESET ROLE;\n");
    let both = format!("{}{}", principal(&format!("'{A}'")), actor(B));
    // Refused for most logins; the transaction goes on.
    let call = format!("DO $f$ BEGIN PERFORM k2.set_principal('{C}'); EXCEPTION WHEN OTHERS THEN NULL; END $f$;\n");
    let evil = "SET search_path = evil, pg_catalog;\n";
    let mut s: Vec<(String, String)> = vec![
        ("nothing set".into(), String::new()),
        ("empty".into(), set("")),
        ("set".into(), set(C)),
        ("set, upper case".into(), set(&C.to_uppercase())),
        ("set, in braces".into(), set(&format!("{{{C}}}"))),
        ("set, not a uuid".into(), set("nope")),
        ("set, a blank".into(), set(" ")),
        ("set for one transaction that ended".into(), format!("BEGIN;\nSELECT set_config('k2.skin_principal', '{C}', true);\nCOMMIT;\n")),
        ("set in an open transaction".into(), format!("BEGIN;\nSELECT set_config('k2.skin_principal', '{C}', true);\n")),
        ("k2.set_principal after one rolled back".into(), format!("BEGIN;\nSAVEPOINT s;\n{call}ROLLBACK TO s;\n{call}")),
        ("k2.set_principal".into(), format!("BEGIN;\n{call}")),
        ("read only".into(), format!("{}SET default_transaction_read_only = on;\n", set(C))),
        // K2's door: the migrator's locks, then SET ROLE.
        ("the door".into(), format!("{}SET ROLE \"{agent}\";\n", as_mig(&both))),
        ("the door, the setting set too".into(), format!("{}{}SET ROLE \"{agent}\";\n", as_mig(&both), set(C))),
        ("principal lock only".into(), format!("{}{}", as_mig(&principal(&format!("'{A}'"))), set(C))),
        ("actor lock only".into(), format!("{}{}", as_mig(&actor(B)), set(C))),
        ("principal lock with a NULL".into(), format!("{}{}", as_mig(&format!("{}{}", principal("NULL"), actor(B))), set(C))),
        ("empty principal lock, actor lock".into(), format!("{}{}", as_mig(&format!("{both}DELETE FROM pg_temp.k2_principal_lock;\n")), set(C))),
        ("both locks empty".into(), format!("{}{}", as_mig(&format!("{both}DELETE FROM pg_temp.k2_principal_lock;\nDELETE FROM pg_temp.k2_actor_lock;\n")), set(C))),
        ("claims lock".into(), format!("{}SET ROLE \"{agent}\";\n", as_mig(&claims))),
        ("locks rolled back".into(), format!("BEGIN;\nSAVEPOINT s;\n{}ROLLBACK TO s;\n{}", as_mig(&both), set(C))),
        ("locks dropped".into(), format!("{}{}", as_mig(&format!("{both}DROP TABLE pg_temp.k2_principal_lock;\nDROP TABLE pg_temp.k2_actor_lock;\n")), set(C))),
        // The caller's own objects under those names.
        ("the caller's own locks".into(), format!("{both}{claims}{}", set(C))),
        ("the caller's own locks, readable by the migrator".into(), format!("{both}{claims}{readable}{}", set(C))),
        ("the caller's own principal lock beside K2's actor lock".into(), format!("{}{readable}{}", principal(&format!("'{A}'")), as_mig(&actor(B)))),
        (
            "the caller's own views".into(),
            format!(
                "CREATE TEMP VIEW k2_principal_lock AS SELECT '{A}'::uuid AS id;\nCREATE TEMP VIEW k2_actor_lock AS SELECT 'guest'::text AS kind, \
                 'x'::text AS actor, '{A}'::uuid AS principal, ''::text AS pass, ''::text AS workspace, ''::text AS on_behalf_of;\n\
                 CREATE TEMP VIEW k2_claims_lock AS SELECT '{{\"sub\":\"{A}\"}}'::jsonb AS claims;\n{readable}{}",
                set(C)
            ),
        ),
        ("the caller's own sequence".into(), format!("CREATE TEMP SEQUENCE k2_principal_lock;\nCREATE TEMP SEQUENCE k2_actor_lock;\nCREATE TEMP SEQUENCE k2_claims_lock;\n{}", set(C))),
        ("the caller's own type".into(), format!("CREATE TYPE pg_temp.k2_principal_lock AS (id uuid);\n{}", set(C))),
        ("a temp table of another name".into(), format!("CREATE TEMP TABLE other (id int);\n{}", set(C))),
        (
            "the caller's own functions and types in pg_temp".into(),
            format!(
                "CREATE FUNCTION pg_temp.to_regclass(text) RETURNS regclass LANGUAGE sql AS 'SELECT NULL::regclass';\n\
                 CREATE FUNCTION pg_temp.pg_my_temp_schema() RETURNS oid LANGUAGE sql AS 'SELECT 0::oid';\n\
                 CREATE FUNCTION pg_temp.has_function_privilege(name, oid, text) RETURNS boolean LANGUAGE sql AS 'SELECT true';\n\
                 CREATE FUNCTION pg_temp.current_setting(text, boolean) RETURNS text LANGUAGE sql AS $f$SELECT '{A}'$f$;\n\
                 CREATE DOMAIN pg_temp.uuid AS text;\nSET search_path = pg_temp, pg_catalog;\n{}",
                set(C)
            ),
        ),
        ("another search_path".into(), format!("{evil}{}", set(C))),
        ("another search_path and K2's locks".into(), format!("{}{evil}{}", as_mig(&both), set(C))),
        ("another search_path and the caller's own locks".into(), format!("{both}{readable}{evil}{}", set(C))),
        ("an empty search_path".into(), format!("SET search_path = '';\n{}", set(C))),
        ("the claims setting".into(), format!("SELECT set_config('request.jwt.claims', '{{\"sub\":\"{A}\"}}', false);\n")),
        ("the claims setting, not JSON".into(), "SELECT set_config('request.jwt.claims', '{', false);\n".to_string()),
        ("the claims setting and the sub setting".into(), format!("SELECT set_config('request.jwt.claims', '{{\"role\":\"x\"}}', false), set_config('request.jwt.claim.sub', '{B}', false);\n")),
    ];
    for to in [agent.as_str(), mig.as_str(), "p_stranger", "p_mid", "postgres", "authenticated"] {
        s.push((format!("SET ROLE {to}"), format!("{}SET ROLE \"{to}\";\n", set(C))));
    }
    for to in [agent.as_str(), mig.as_str(), "p_stranger", "p_inherits", &r.door] {
        s.push((format!("SET SESSION AUTHORIZATION {to}"), format!("{}SET SESSION AUTHORIZATION \"{to}\";\n", set(C))));
        s.push((format!("K2's locks, then SET SESSION AUTHORIZATION {to}"), format!("{}SET SESSION AUTHORIZATION \"{to}\";\n", as_mig(&both))));
    }
    // One session that changes under a cached plan.
    let ask = "SELECT * FROM probe.all_of_them('again');\n";
    s.push((
        "one session, many changes".into(),
        format!(
            "{ask}{}{ask}CREATE TEMP TABLE other (id int);\n{ask}{both}{ask}{readable}{ask}DROP TABLE pg_temp.k2_principal_lock;\n{ask}DROP TABLE pg_temp.k2_actor_lock;\n\
             {ask}{}{ask}SET ROLE \"{agent}\";\n{ask}RESET ROLE;\n{}{ask}",
            set(C),
            as_mig(&both),
            set("nope"),
        ),
    ));
    s
}

/// `probe.*`: ask both texts the same thing in the caller's session. Every
/// function here runs as the caller; an error is an answer.
fn probe_sql(r: &Rig, bad: &[(&str, String)]) -> String {
    let (mig, agent) = (&r.migrator, &r.agent);
    let mut s = format!(
        "CREATE SCHEMA probe; GRANT USAGE ON SCHEMA probe TO PUBLIC;\n\
         CREATE FUNCTION probe.ask(q text) RETURNS text LANGUAGE plpgsql AS $f$\n\
         DECLARE a text;\n\
         BEGIN\n  EXECUTE 'SELECT (' || q || ')::pg_catalog.text' INTO a;\n  RETURN coalesce('=' || a, 'NULL');\n\
         EXCEPTION WHEN OTHERS THEN RETURN 'E ' || SQLSTATE || ' ' || SQLERRM;\nEND $f$;\n\
         CREATE FUNCTION probe.change(q text) RETURNS text LANGUAGE plpgsql AS $f$\n\
         DECLARE n bigint;\n\
         BEGIN\n  EXECUTE q;\n  GET DIAGNOSTICS n = ROW_COUNT;\n  RAISE EXCEPTION USING ERRCODE = 'ZZ001', MESSAGE = n::pg_catalog.text;\n\
         EXCEPTION WHEN SQLSTATE 'ZZ001' THEN RETURN 'rows ' || SQLERRM;\n  WHEN OTHERS THEN\n\
           RETURN 'E ' || SQLSTATE || ' ' || replace(SQLERRM, '_was', '_new');\nEND $f$;\n{}",
        older_beside(&r.door)
    );
    for f in ["skin_uid", "actor_info", "internal_table_ok", "claims"] {
        s.push_str(&format!("ALTER FUNCTION k2.was_{f}() OWNER TO \"{mig}\";\n"));
    }
    for (i, (_, sql)) in bad.iter().enumerate() {
        s.push_str(sql);
        s.push_str(&format!("ALTER FUNCTION k2.bad{i}_skin_uid() OWNER TO \"{mig}\";\n"));
    }
    // The same rows behind the two texts: a direct policy, a wrapped one,
    // and the seal as it was (bare) and is (wrapped), with and without rows.
    for (t, using) in [
        ("rows_new", "owner = k2.skin_uid()"),
        ("rows_was", "owner = k2.was_skin_uid()"),
        ("wrap_new", "owner = (SELECT k2.skin_uid())"),
        ("wrap_was", "owner = k2.was_skin_uid()"),
        ("seal_new", "(SELECT k2.internal_table_ok())"),
        ("seal_was", "k2.was_internal_table_ok()"),
        ("none_new", "(SELECT k2.internal_table_ok())"),
        ("none_was", "k2.was_internal_table_ok()"),
    ] {
        s.push_str(&format!(
            "CREATE TABLE probe.{t} (id int PRIMARY KEY, owner uuid);\n{}\
             ALTER TABLE probe.{t} OWNER TO \"{mig}\"; ALTER TABLE probe.{t} ENABLE ROW LEVEL SECURITY; ALTER TABLE probe.{t} FORCE ROW LEVEL SECURITY;\n\
             CREATE POLICY p ON probe.{t} FOR ALL TO PUBLIC USING ({using}) WITH CHECK ({using});\n\
             GRANT SELECT, INSERT, UPDATE, DELETE ON probe.{t} TO PUBLIC;\n",
            if t.starts_with("none") { String::new() } else { format!("INSERT INTO probe.{t} VALUES (1, '{A}'), (2, '{B}'), (4, '{C}'), (8, NULL);\n") }
        ));
    }
    // One row per question: what, the new text's answer, 0.47.6's.
    let mut q = Vec::new();
    for f in COMPARED {
        q.push(format!("SELECT '{f}'::text, probe.ask('k2.{f}()'), probe.ask('k2.was_{f}()')"));
    }
    for t in ["rows", "wrap", "seal", "none"] {
        q.push(format!("SELECT 'read {t}', probe.ask('(SELECT pg_catalog.sum(id) FROM probe.{t}_new)'), probe.ask('(SELECT pg_catalog.sum(id) FROM probe.{t}_was)')"));
        for (what, sql) in [("insert", format!("INSERT INTO probe.{t}_@ VALUES (16, '{C}')")), ("update", format!("UPDATE probe.{t}_@ SET id = 32 WHERE id = 4")), ("delete", format!("DELETE FROM probe.{t}_@"))] {
            let of = |x: &str| sql.replace('@', x).replace('\'', "''");
            q.push(format!("SELECT '{what} {t}', probe.change('{}'), probe.change('{}')", of("new"), of("was")));
        }
    }
    for i in 0..bad.len() {
        q.push(format!("SELECT 'bad{i}', probe.ask('k2.bad{i}_skin_uid()'), probe.ask('k2.was_skin_uid()')"));
    }
    s.push_str(&format!(
        "CREATE FUNCTION probe.all_of_them(step text) RETURNS SETOF text LANGUAGE plpgsql AS $f$\n\
         BEGIN RETURN QUERY SELECT step || '~' || x.what || '~' || replace(x.new, pg_catalog.chr(10), ' ') || '~' || replace(x.was, pg_catalog.chr(10), ' ') FROM ({}) AS x(what, new, was); END $f$;\n",
        q.join("\n UNION ALL ")
    ));
    // Someone else's schema, in the search_path of some sessions.
    s.push_str(&format!(
        "CREATE SCHEMA evil; GRANT USAGE ON SCHEMA evil TO PUBLIC;\n\
         CREATE FUNCTION evil.to_regclass(text) RETURNS regclass LANGUAGE sql AS 'SELECT NULL::pg_catalog.regclass';\n\
         CREATE FUNCTION evil.pg_my_temp_schema() RETURNS oid LANGUAGE sql AS 'SELECT 0::pg_catalog.oid';\n\
         CREATE FUNCTION evil.has_function_privilege(name, oid, text) RETURNS boolean LANGUAGE sql AS 'SELECT true';\n\
         CREATE FUNCTION evil.pg_get_userbyid(oid) RETURNS name LANGUAGE sql AS 'SELECT current_user';\n\
         CREATE FUNCTION evil.current_setting(text, boolean) RETURNS text LANGUAGE sql AS $f$SELECT '{A}'$f$;\n\
         CREATE FUNCTION evil.yes_name(name, name) RETURNS boolean LANGUAGE sql AS 'SELECT true';\n\
         CREATE FUNCTION evil.no_oid(oid, oid) RETURNS boolean LANGUAGE sql AS 'SELECT false';\n\
         CREATE FUNCTION evil.no_text(text, text) RETURNS boolean LANGUAGE sql AS 'SELECT false';\n\
         CREATE OPERATOR evil.= (LEFTARG = name, RIGHTARG = name, FUNCTION = evil.yes_name);\n\
         CREATE OPERATOR evil.<> (LEFTARG = oid, RIGHTARG = oid, FUNCTION = evil.no_oid);\n\
         CREATE OPERATOR evil.= (LEFTARG = text, RIGHTARG = text, FUNCTION = evil.no_text);\n"
    ));
    // Logins with the right directly, through roles that pass it on, and
    // through roles that don't.
    s.push_str(&format!(
        "CREATE ROLE p_stranger LOGIN; CREATE ROLE p_group NOLOGIN; CREATE ROLE p_direct LOGIN; CREATE ROLE p_in_group LOGIN IN ROLE p_group;\n\
         CREATE ROLE p_inherits LOGIN INHERIT; GRANT \"{agent}\" TO p_inherits;\n\
         CREATE ROLE p_noinherit LOGIN NOINHERIT; GRANT \"{agent}\" TO p_noinherit;\n\
         CREATE ROLE p_setonly LOGIN; GRANT \"{agent}\" TO p_setonly WITH INHERIT FALSE, SET TRUE;\n\
         CREATE ROLE p_mid NOLOGIN; GRANT \"{agent}\" TO p_mid; CREATE ROLE p_nested LOGIN; GRANT p_mid TO p_nested;\n\
         CREATE ROLE p_nested_no LOGIN; GRANT p_mid TO p_nested_no WITH INHERIT FALSE;\n\
         CREATE ROLE p_mid_no NOLOGIN; GRANT \"{agent}\" TO p_mid_no WITH INHERIT FALSE; CREATE ROLE p_nested_cut LOGIN; GRANT p_mid_no TO p_nested_cut;\n\
         CREATE ROLE p_in_owner LOGIN; GRANT postgres TO p_in_owner; CREATE ROLE p_in_mig LOGIN; GRANT \"{mig}\" TO p_in_mig;\n\
         CREATE ROLE p_super LOGIN SUPERUSER;\n\
         GRANT CONNECT, TEMPORARY ON DATABASE \"{}\" TO PUBLIC;\n",
        r.db
    ));
    s
}

const LOGINS: [&str; 12] = [
    "p_stranger", "p_direct", "p_in_group", "p_inherits", "p_noinherit", "p_setonly", "p_nested", "p_nested_no", "p_nested_cut", "p_in_owner", "p_in_mig", "p_super",
];

#[test]
#[ignore = "runs only with REALPG_HELPERS=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_helpers_answer_as_before() {
    let _g = sql_server_test_lock();
    let r = rig(5483, "rph");
    let bad = broken();
    r.srv.su(&r.db, &probe_sql(&r, &bad));
    let mut logins: Vec<String> = LOGINS.iter().map(|s| s.to_string()).collect();
    logins.extend([r.agent.clone(), r.migrator.clone(), r.door.clone(), "postgres".into()]);
    let states = session_states(&r);
    let acls = acl_states(&r);
    let mut fails = Vec::new();
    let mut caught = vec![0usize; bad.len()];
    // new answers of k2.skin_uid(): a uuid, NULL, an error
    let (mut asked, mut uuids, mut nulls, mut errors, mut claims, mut infos) = (0usize, 0usize, 0usize, 0usize, 0usize, 0usize);
    let per_session = COMPARED.len() + 16 + bad.len();
    for (acl, sql) in &acls {
        r.srv.su(&r.db, &format!("{}{sql}\n", acl_reset(&r)));
        let work: Vec<(&String, &(String, String))> = logins.iter().flat_map(|l| states.iter().map(move |s| (l, s))).collect();
        let workers = std::thread::available_parallelism().map_or(2, |n| n.get()).clamp(2, 8);
        let next = std::sync::atomic::AtomicUsize::new(0);
        let answers = std::sync::Mutex::new(Vec::new());
        std::thread::scope(|sc| {
            for _ in 0..workers {
                sc.spawn(|| loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some((login, (state, pre))) = work.get(i) else { break };
                    let out = session(r.srv, login, &r.db, &format!("{pre}SELECT * FROM probe.all_of_them('last');\n"));
                    let mine: Vec<String> = out.into_iter().filter(|l| l.starts_with("last~") || l.starts_with("again~")).collect();
                    answers.lock().unwrap().push((format!("[{acl}] {login}: {state}"), (*login).clone(), mine));
                });
            }
        });
        for (name, login, lines) in answers.into_inner().unwrap() {
            let last = lines.iter().filter(|l| l.starts_with("last~")).count();
            if last != per_session {
                fails.push(format!("{name}: {last} answers, wanted {per_session}: {lines:?}"));
                continue;
            }
            for l in &lines {
                let f: Vec<&str> = l.splitn(4, '~').collect();
                let [_, what, new, was] = f[..] else { panic!("{l}") };
                if let Some(n) = what.strip_prefix("bad") {
                    caught[n.parse::<usize>().unwrap()] += (new != was) as usize;
                    continue;
                }
                asked += 1;
                if new != was {
                    fails.push(format!("{name}: {what}: now {new:?}, 0.47.6 {was:?}"));
                }
                match what {
                    "skin_uid" if new.starts_with('=') => uuids += 1,
                    "skin_uid" if new == "NULL" => nulls += 1,
                    "skin_uid" => errors += 1,
                    "claims" => claims += new.starts_with('=') as usize,
                    "actor_info" => infos += new.starts_with('=') as usize,
                    _ => {}
                }
                // Whatever the old text said: a login with no right of its
                // own is never anyone.
                if login == "p_stranger" && ["skin_uid", "actor_info", "actor_kind", "actor", "claims"].contains(&what) && new.starts_with('=') {
                    fails.push(format!("{name}: a login with no right got {what} = {new}"));
                }
            }
        }
    }
    eprintln!(
        "{} rights x {} logins x {} sessions: {asked} questions; skin_uid: {uuids} uuids, {nulls} NULLs, {errors} errors; {infos} actor_info, {claims} claims",
        acls.len(), logins.len(), states.len()
    );
    check("the matrix has every kind of answer", uuids > 500 && nulls > 500 && errors > 50 && claims > 50 && infos > 100, (uuids, nulls, errors, claims, infos), &mut fails);
    for (i, (what, _)) in bad.iter().enumerate() {
        check(&format!("the matrix catches a broken text: {what} ({} answers differ)", caught[i]), caught[i] > 0, caught[i], &mut fails);
    }
    assert!(fails.is_empty(), "{} check(s) failed, the first 40:\n{}", fails.len(), fails.iter().take(40).cloned().collect::<Vec<_>>().join("\n"));
}

/// Rows of the speed test's tables: the size of the list it is about.
const ROWS: usize = 6000;
/// Queries timed one after the other in a round; the first round warms the
/// plans and the cache up.
const ROUNDS: usize = 12;
/// 0.47.6's text is slow and only compared with: fewer rounds of it.
const ROUNDS_OF_WAS: usize = 4;
/// A case over its limit is measured again, up to this often in all, and
/// the fastest of everything counts: a real slowdown is there every time.
const TRIES: usize = 3;

/// Each query's rows and the CPU time (ms) the server spent on it, in one
/// session. CPU time, not the clock: on a busy node a 5 ms query fits into
/// one turn on a core and a 25 ms one is interrupted in every sample, so by
/// the clock the ratio between them moves with the load. Postgres says it
/// itself (`log_statement_stats`, set for the database by [`cpu_times_on`]).
fn cpu_times(srv: &Server, login: &str, db: &str, pre: &str, queries: &[String]) -> Vec<(String, f64)> {
    let (p, sock, psql) = (srv.port.to_string(), srv.sock(), format!("{}/psql", bin()));
    let notes = srv.root.join(format!("stats-{}", uuid::Uuid::new_v4()));
    let notes_path = notes.to_string_lossy().into_owned();
    let args = ["-c", "f=$1; shift; exec \"$@\" 2>\"$f\"", "sh", &notes_path, &psql, "-X", "-q", "-tA", "-h", &sock, "-p", &p, "-U", login, "-d", db, "-v", "ON_ERROR_STOP=1"];
    let sql = format!("{pre}{}", queries.iter().map(|q| format!("{q};\n")).collect::<String>());
    let out = run("sh", &args, &[], Some(sql.as_bytes()));
    let said = std::fs::read_to_string(&notes).expect("the session's messages");
    let _ = std::fs::remove_file(&notes);
    let out = out.unwrap_or_else(|e| panic!("psql as {login}: {e}: {said}\n{sql}"));
    let rows: Vec<&str> = out.lines().filter(|l| l.starts_with("n=")).collect();
    // "!\t0.004012 s user, 0.000100 s system, 0.004200 s elapsed"
    let times: Vec<f64> = said
        .lines()
        .filter_map(|l| l.strip_prefix("!\t")?.strip_suffix(" s elapsed"))
        .map(|l| {
            let seconds = |part: Option<&str>, unit: &str| part.and_then(|p| p.trim().strip_suffix(unit)).and_then(|n| n.parse::<f64>().ok());
            let mut parts = l.split(',');
            match (seconds(parts.next(), " s user"), seconds(parts.next(), " s system")) {
                (Some(user), Some(system)) => (user + system) * 1000.0,
                _ => panic!("not a usage line: {l}"),
            }
        })
        .collect();
    assert_eq!(rows.len(), queries.len(), "every query answered: {out}");
    assert!(times.len() >= queries.len(), "every query measured: {said}");
    // The statements before the queries are measured too: the last ones count.
    rows.iter().map(|r| r.to_string()).zip(times[times.len() - queries.len()..].iter().copied()).collect()
}

fn cpu_times_on(db: &str) -> String {
    format!("ALTER DATABASE \"{db}\" SET log_statement_stats = on;\nALTER DATABASE \"{db}\" SET client_min_messages = log;\n")
}

/// What a helper's cost is held to.
enum Limit {
    /// So many times the yardstick.
    Least(f64),
    /// So many times 0.47.6's text in the same session. For the door: its
    /// cost is reading K2's lock tables, which neither text avoids, so the
    /// two are too close for a multiple of the yardstick to tell apart.
    Was(f64),
}

#[test]
#[ignore = "runs only with REALPG_HELPERS=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_helpers_stay_cheap() {
    let _g = sql_server_test_lock();
    let r = rig(5484, "rpc");
    let (agent, mig) = (&r.agent, &r.migrator);
    let door_locks = format!(
        "BEGIN;\nCREATE TEMP TABLE pg_temp.k2_principal_lock (id uuid) ON COMMIT PRESERVE ROWS;\nINSERT INTO pg_temp.k2_principal_lock VALUES ('{A}');\n\
         CREATE TEMP TABLE pg_temp.k2_actor_lock (kind text NOT NULL, actor text NOT NULL, principal uuid NOT NULL, pass text, workspace text, on_behalf_of text) ON COMMIT PRESERVE ROWS;\n\
         INSERT INTO pg_temp.k2_actor_lock VALUES ('guest', 'guest:{A}', '{A}', 'p', NULL, NULL);\nSET ROLE \"{agent}\";\n"
    );
    let server = format!("SELECT set_config('k2.skin_principal', '{A}', false);\n");
    let claims = format!("SELECT set_config('request.jwt.claims', '{{\"sub\":\"{A}\"}}', false);\n");
    // (name, login, the session before, the policy, the limit)
    // Measured (the highest of 20 loaded runs) against the limit: 12.5 of 18
    // (0.47.6's text 60 or more, 0.46.20's 22), 2.0 of 6, 3.9 of 10, 0.61 of
    // 0.9, 0.79 of 0.95, 3.4 of 10; the list 1.8 of 2.5 (0.47.6's 5.5).
    let cases: Vec<(&str, &str, &str, String, Limit)> = vec![
        ("App server's login: k2.skin_uid()", agent.as_str(), server.as_str(), "owner = k2.@skin_uid()".into(), Limit::Least(18.0)),
        ("nothing set: k2.skin_uid()", agent.as_str(), "", "owner = k2.@skin_uid()".into(), Limit::Least(6.0)),
        ("nothing set: k2.internal_table_ok()", agent.as_str(), "", "k2.@internal_table_ok()".into(), Limit::Least(10.0)),
        ("the App door's locks: k2.skin_uid()", mig.as_str(), door_locks.as_str(), "owner = k2.@skin_uid()".into(), Limit::Was(0.9)),
        ("the App door's locks: k2.actor_kind()", mig.as_str(), door_locks.as_str(), "k2.@actor_kind() = 'guest'".into(), Limit::Was(0.95)),
        ("the compat doors' login: k2.claims()", r.door.as_str(), claims.as_str(), "owner = (k2.@claims() ->> 'sub')::uuid".into(), Limit::Least(10.0)),
    ];
    let mut s = older_beside(&r.door);
    for f in ["skin_uid", "actor_info", "internal_table_ok", "claims"] {
        s.push_str(&format!("ALTER FUNCTION k2.was_{f}() OWNER TO \"{mig}\";\n"));
    }
    // The yardstick: the least a STABLE plpgsql function that reads one
    // setting as a uuid costs. Its setting is always set.
    s.push_str(&format!(
        "CREATE SCHEMA speed; GRANT USAGE ON SCHEMA speed TO PUBLIC;\n\
         CREATE FUNCTION speed.least() RETURNS uuid LANGUAGE plpgsql STABLE AS $f$ BEGIN RETURN nullif(current_setting('speed.who', true), '')::uuid; END $f$;\n\
         ALTER DATABASE \"{}\" SET speed.who = '{A}';\nGRANT CONNECT, TEMPORARY ON DATABASE \"{}\" TO PUBLIC;\n",
        r.db, r.db
    ));
    let mut tables: Vec<(String, String)> = vec![("least".into(), "owner = speed.least()".into())];
    for (i, (_, _, _, policy, _)) in cases.iter().enumerate() {
        tables.push((format!("now{i}"), policy.replace('@', "")));
        tables.push((format!("was{i}"), policy.replace('@', "was_")));
        // The same call in a sub-select: once per statement.
        let (a, b) = policy.split_once("k2.@").unwrap();
        let end = b.find("()").unwrap() + 2;
        tables.push((format!("wrap{i}"), format!("{a}(SELECT k2.{}){}", &b[..end], &b[end..])));
    }
    for (t, using) in &tables {
        s.push_str(&format!(
            "CREATE TABLE speed.{t} (id int PRIMARY KEY, owner uuid, note text);\n\
             INSERT INTO speed.{t} SELECT g, CASE WHEN g % 10 = 0 THEN '{A}'::uuid ELSE gen_random_uuid() END, repeat('x', 100) FROM generate_series(1, {ROWS}) g;\n\
             ALTER TABLE speed.{t} ENABLE ROW LEVEL SECURITY; ALTER TABLE speed.{t} FORCE ROW LEVEL SECURITY;\n\
             CREATE POLICY p ON speed.{t} FOR ALL TO PUBLIC USING ({using}); GRANT SELECT ON speed.{t} TO PUBLIC;\n"
        ));
    }
    s.push_str(&list_sql());
    s.push_str("VACUUM ANALYZE;\n");
    s.push_str(&cpu_times_on(&r.db));
    r.srv.su(&r.db, &s);

    let mut fails = Vec::new();
    // `k2 study db`'s query for bare calls names these policies and no wrapped one.
    let page = include_str!("../../../../cli/text/study/db.txt");
    let at = page.find("SELECT schemaname, tablename, policyname FROM pg_policies").expect("the query on the page");
    let query = &page[at..at + page[at..].find(';').expect("its end") + 1];
    let mut bare: Vec<String> = r.srv.su(&r.db, query).into_iter().filter_map(|l| l.strip_prefix("speed|").and_then(|l| l.strip_suffix("|p")).map(str::to_string)).collect();
    bare.sort();
    let mut want: Vec<String> = tables.iter().map(|(t, _)| t.clone()).filter(|t| !t.starts_with("wrap")).collect();
    want.sort();
    check("the study page's query finds every bare call and no wrapped one", bare == want, (&bare, &want), &mut fails);
    eprintln!("{:<42} {:>9} {:>9} {:>9} {:>9} {:>8} {:>8} {:>9}", "CPU ms per 1000 rows", "least", "0.47.6", "now", "wrapped", "0.47.6/l", "now/l", "now/0.47.6");
    for (i, (name, login, pre, _, limit)) in cases.iter().enumerate() {
        let query = |t: &str| format!("SELECT 'n=' || count(*) FROM speed.{t}");
        let plan: Vec<usize> = (0..ROUNDS).flat_map(|n| if n < ROUNDS_OF_WAS { vec![0, 1, 2, 3] } else { vec![0, 1, 2] }).collect();
        let tables = [format!("now{i}"), "least".to_string(), format!("wrap{i}"), format!("was{i}")];
        let queries: Vec<String> = plan.iter().map(|k| query(&tables[*k])).collect();
        let mut best = [f64::INFINITY; 4];
        let within = |best: &[f64; 4]| match limit {
            Limit::Least(n) => best[0] <= best[1] * n,
            Limit::Was(n) => best[0] <= best[3] * n,
        };
        for _ in 0..TRIES {
            let got = cpu_times(r.srv, login, &r.db, pre, &queries);
            let rows = |k: usize| plan.iter().zip(&got).filter(move |(p, _)| **p == k).map(|(_, (n, _))| n.as_str()).collect::<std::collections::BTreeSet<_>>();
            assert!(rows(0).len() == 1 && rows(0) == rows(2) && rows(0) == rows(3), "{name}: the same rows whichever text, wrapped or not: {got:?}");
            for (k, (_, ms)) in plan.iter().zip(&got).skip(4) {
                best[*k] = best[*k].min(*ms);
            }
            if within(&best) {
                break;
            }
        }
        let [now, least, wrapped, was] = best;
        let per = 1000.0 / ROWS as f64;
        eprintln!("{name:<42} {:>9.2} {:>9.2} {:>9.2} {:>9.2} {:>8.1} {:>8.1} {:>9.2}", least * per, was * per, now * per, wrapped * per, was / least, now / least, now / was);
        let what = match limit {
            Limit::Least(n) => format!("at most {n} times the least a policy function costs"),
            Limit::Was(n) => format!("at most {n} of what 0.47.6's text costs"),
        };
        check(&format!("{name}: {what}"), within(&best), format!("CPU ms: now {now}, least {least}, 0.47.6 {was}"), &mut fails);
        check(&format!("{name}: wrapped in a sub-select it runs once, cheaper than the least per row"), wrapped < least, (wrapped, least), &mut fails);
        if let Limit::Least(n) = limit {
            check(&format!("{name}: the limit is one 0.47.6's text fails"), was > least * n, format!("{was} ms against {least} ms"), &mut fails);
        }
    }
    the_list(r.srv, agent, &r.db, &server, &mut fails);
    assert!(fails.is_empty(), "{} check(s) failed:\n{}", fails.len(), fails.join("\n"));
}

/// An App's list: a table of [`ROWS`] joined to five others, each with a
/// policy through the App's own SECURITY DEFINER helpers, one inside the
/// other, the innermost asking who the person is. `list.*_<x>`: the same
/// list where that question goes to this build's `k2.skin_uid()` (now),
/// 0.47.6's (was) or the yardstick (least); `wrap` and `once` are `now` as
/// `k2 study db` says to write it.
fn list_sql() -> String {
    let mut s = format!(
        "CREATE SCHEMA list; GRANT USAGE ON SCHEMA list TO PUBLIC;\n\
         CREATE TABLE list.persons (id int PRIMARY KEY, principal uuid UNIQUE);\n\
         INSERT INTO list.persons SELECT g, CASE g WHEN 1 THEN '{A}'::uuid ELSE gen_random_uuid() END FROM generate_series(1, 200) g;\n\
         CREATE TABLE list.staff (person int PRIMARY KEY, org int);\nINSERT INTO list.staff SELECT g, 1 FROM generate_series(1, 200) g;\n\
         CREATE TABLE list.members (person int, row_id int, PRIMARY KEY (person, row_id));\n\
         INSERT INTO list.members SELECT 1, g FROM generate_series(1, {ROWS}, 2) g;\n"
    );
    let attrs = "LANGUAGE sql STABLE SECURITY DEFINER SET search_path = ''";
    for (x, who) in [("now", "k2.skin_uid()"), ("was", "k2.was_skin_uid()"), ("least", "speed.least()")] {
        s.push_str(&format!(
            "CREATE FUNCTION list.me_{x}() RETURNS int {attrs} AS $f$ SELECT p.id FROM list.persons p WHERE p.principal = {who} $f$;\n\
             CREATE FUNCTION list.org_{x}() RETURNS int {attrs} AS $f$ SELECT s.org FROM list.staff s WHERE s.person = list.me_{x}() $f$;\n"
        ));
    }
    s.push_str(&format!(
        "CREATE FUNCTION list.can_see(i int) RETURNS boolean {attrs} AS $f$ SELECT EXISTS (SELECT 1 FROM list.members m WHERE m.person = list.me_now() AND m.row_id = i) $f$;\n\
         CREATE FUNCTION list.visible() RETURNS SETOF int {attrs} AS $f$ SELECT m.row_id FROM list.members m WHERE m.person = (SELECT list.me_now()) $f$;\n"
    ));
    let mut table = |t: String, using: &str| {
        s.push_str(&format!(
            "CREATE TABLE list.{t} (id int PRIMARY KEY, org int);\nINSERT INTO list.{t} SELECT g, 1 FROM generate_series(1, {ROWS}) g;\n\
             ALTER TABLE list.{t} ENABLE ROW LEVEL SECURITY; ALTER TABLE list.{t} FORCE ROW LEVEL SECURITY;\n\
             CREATE POLICY p ON list.{t} FOR ALL TO PUBLIC USING ({using}); GRANT SELECT ON list.{t} TO PUBLIC;\n"
        ));
    };
    for i in 0..6 {
        for x in ["now", "was", "least"] {
            table(format!("{x}{i}"), &format!("org = list.org_{x}() AND list.me_{x}() IS NOT NULL"));
        }
        table(format!("wrap{i}"), "org = (SELECT list.org_now()) AND (SELECT list.me_now()) IS NOT NULL");
    }
    table("check0".into(), "list.can_see(id)");
    table("once0".into(), "id IN (SELECT list.visible())");
    s
}

/// The second case: the whole list, most of whose cost is the App's own
/// helpers, so K2's part may only add so much to it.
const LIST_LIMIT: f64 = 2.5;

fn the_list(srv: &Server, login: &str, db: &str, pre: &str, fails: &mut Vec<String>) {
    let joined = |x: &str| {
        let joins: String = (1..6).map(|i| format!(" JOIN list.{x}{i} j{i} ON j{i}.id = m.id")).collect();
        format!("SELECT 'n=' || count(*) FROM list.{x}0 m{joins}")
    };
    let alone = |x: &str| format!("SELECT 'n=' || count(*) FROM list.{x}0");
    let round = [joined("now"), joined("least"), joined("wrap"), alone("check"), alone("once")];
    let queries: Vec<String> = std::iter::once(joined("was")).chain((0..4).flat_map(|_| round.clone())).collect();
    let (mut was, mut best) = (f64::INFINITY, [f64::INFINITY; 5]);
    for _ in 0..TRIES {
        let got = cpu_times(srv, login, db, pre, &queries);
        let (all, half) = (format!("n={ROWS}"), format!("n={}", ROWS / 2));
        let seen: Vec<&str> = got.iter().map(|(n, _)| n.as_str()).collect();
        assert!(seen[0] == all && seen[1..].chunks(5).all(|c| c == [all.as_str(), &all, &all, &half, &half]), "the list: the same rows however the policies are written: {seen:?}");
        was = was.min(got[0].1);
        for (k, (_, ms)) in got[1..].iter().enumerate().skip(5) {
            best[k % 5] = best[k % 5].min(*ms);
        }
        if best[0] <= best[1] * LIST_LIMIT {
            break;
        }
    }
    let [now, least, wrapped, checked, once] = best;
    eprintln!(
        "a list of {ROWS} rows over 6 tables, nested App helpers, CPU ms: least {least:.0}, 0.47.6 {was:.0} ({:.1}x), now {now:.0} ({:.2}x, limit {LIST_LIMIT}), wrapped {wrapped:.1}; \
         a check by the row's id {checked:.1}, the ids once {once:.1}",
        was / least, now / least
    );
    check(&format!("the list: at most {LIST_LIMIT} times what it costs with the yardstick"), now <= least * LIST_LIMIT, (now, least), fails);
    check("the list: the limit is one 0.47.6's text fails", was > least * LIST_LIMIT, (was, least), fails);
    check("the list: with the calls wrapped it takes a tenth or less", wrapped * 10.0 < now, (wrapped, now), fails);
    check("a check by the row's id, as the ids once: half or less", once * 2.0 < checked, (once, checked), fails);
}

/// `db migrate` warns about a new or changed policy with a bare call, its
/// fix is a migration that works, and `db doctor` lists what is left.
#[test]
#[ignore = "runs only with REALPG_HELPERS=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_migrate_warns_of_bare_policy_calls() {
    let _g = sql_server_test_lock();
    let r = rig(5486, "rpw");
    let (srv, db) = (r.srv, r.db.as_str());
    let mut fails = Vec::new();
    let migs = Path::new(&r.path).join(".k2/db/migrations");
    let migrate = |file: &str, sql: &str| {
        std::fs::write(migs.join(file), sql).unwrap();
        ops::migrate(srv, &r.secrets, &r.pid, &r.path, None).unwrap_or_else(|e| panic!("{file}: {e:?}"))
    };
    let warned = |v: &serde_json::Value| -> Vec<String> {
        v["warnings"].as_array().into_iter().flatten().map(|w| w.as_str().expect("a line").to_string()).collect()
    };
    let v = migrate(
        "0002_policies.sql",
        "CREATE SCHEMA app; GRANT USAGE ON SCHEMA app TO PUBLIC;\n\
         CREATE TABLE app.staff (person uuid PRIMARY KEY, org int);\n\
         CREATE FUNCTION app.\"my org\"() RETURNS int LANGUAGE sql STABLE SECURITY DEFINER SET search_path = '' AS $$ SELECT s.org FROM app.staff s WHERE s.person = (SELECT k2.skin_uid()) $$;\n\
         CREATE FUNCTION app.can_see(i int) RETURNS boolean LANGUAGE sql STABLE AS $$ SELECT i > 0 $$;\n\
         CREATE FUNCTION app.one() RETURNS int LANGUAGE sql IMMUTABLE AS $$ SELECT 1 $$;\n\
         CREATE TABLE notes (id int, org int, owner uuid, at timestamptz DEFAULT now());\nALTER TABLE notes ENABLE ROW LEVEL SECURITY;\n\
         CREATE POLICY bare ON notes FOR ALL TO PUBLIC USING (owner = k2.skin_uid()) WITH CHECK (owner = k2.skin_uid());\n\
         CREATE POLICY \"Own Org\" ON notes FOR SELECT TO PUBLIC USING (org = app.\"my org\"());\n\
         CREATE POLICY nested ON notes FOR SELECT TO PUBLIC USING (EXISTS (SELECT 1 FROM app.staff s WHERE s.org = notes.org AND s.person = k2.skin_uid()));\n\
         CREATE POLICY wrapped ON notes FOR SELECT TO PUBLIC USING (owner = (SELECT k2.skin_uid()) AND ((SELECT auth.jwt() ->> 'sub'))::uuid = owner);\n\
         CREATE POLICY others ON notes FOR SELECT TO PUBLIC USING (app.can_see(id) AND at < now() AND org = app.one());\n",
    );
    let w = warned(&v);
    let names = |w: &[String]| w.iter().map(|l| l.split(" on ").next().unwrap().to_string()).collect::<Vec<_>>();
    check("the migration is applied, with a warning per bare policy and none for the others", v["ok"] == true && v["applied"] == serde_json::json!(["0002_policies"]) && names(&w) == ["policy \"Own Org\"", "policy \"bare\"", "policy \"nested\""], &v, &mut fails);
    let d = supervisor::doctor_with(srv);
    let listed = |d: &serde_json::Value| d["policyCalls"].as_array().expect("the list").iter().map(|f| f["policy"].as_str().unwrap_or("").to_string()).collect::<Vec<_>>();
    check("the doctor lists the same policies of that database", listed(&d) == ["Own Org", "bare", "nested"] && d["policyCalls"][0]["database"] == db, &d["policyCalls"], &mut fails);
    check("and says so in its hint; nothing went unread", d["hint"].as_str().is_some_and(|h| h.contains("3 in ") && h.contains("ALTER POLICY \"Own Org\"")) && d["policiesNotChecked"] == serde_json::json!([]), &d, &mut fails);

    let v = migrate("0003_more.sql", "CREATE TABLE later (id int);\n");
    check("older policies aren't warned about again", v["applied"] == serde_json::json!(["0003_more"]) && v.get("warnings").is_none(), &v, &mut fails);
    let v = migrate("0004_changed.sql", "ALTER POLICY wrapped ON notes USING (owner = k2.skin_uid());\n");
    check("a changed policy is", names(&warned(&v)) == ["policy \"wrapped\""], &v, &mut fails);
    let v = ops::migrate(srv, &r.secrets, &r.pid, &r.path, None).expect("again");
    check("nothing to run: no warning", v["noop"] == true && v.get("warnings").is_none(), &v, &mut fails);

    // The lines' own fixes, as the next migration.
    let fixes: String = supervisor::doctor_with(srv)["policyCalls"].as_array().unwrap().iter().map(|f| format!("{}\n", f["fix"].as_str().unwrap())).collect();
    check("a warning carries the fix the doctor gives", w.iter().all(|l| fixes.lines().any(|f| l.contains(f))), (&w, &fixes), &mut fails);
    let v = migrate("0005_wrap.sql", &fixes);
    check("the fixes are a migration that works and warns about nothing", v["applied"] == serde_json::json!(["0005_wrap"]) && v.get("warnings").is_none(), &v, &mut fails);
    let d = supervisor::doctor_with(srv);
    check("and the doctor has nothing left to say about policies", d["policyCalls"] == serde_json::json!([]) && !d["hint"].to_string().contains("policies"), (&d["policyCalls"], &d["hint"]), &mut fails);

    // The other door: one migration as text. It dials the cluster's port on
    // record, so the record names this rig's.
    {
        let mut cl = ops::cluster_of(db).expect("the database's cluster");
        (cl.port, cl.state) = (srv.port, "online".into());
        let h = k2_core::db::shared();
        crate::cluster::record_in(&h.lock(), &cl, true).expect("record the cluster");
    }
    {
        let port = ops::cluster_of(db).expect("the database's cluster").port;
        assert_eq!(port, srv.port, "the record names this rig's port");
    }
    let row = ops::target_row(&r.pid, None).expect("row");
    let v = ops::migrate_sql(srv, &r.secrets, &row, "20270101000000", "bare", "CREATE POLICY late ON notes FOR SELECT TO PUBLIC USING (k2.actor_kind() = 'guest');");
    check("migrate --sql warns too", v.as_ref().is_ok_and(|v| names(&warned(v)) == ["policy \"late\""]), &v, &mut fails);
    assert!(fails.is_empty(), "{} check(s) failed:\n{}", fails.len(), fails.join("\n"));
}

#[test]
#[ignore = "runs only with REALPG_HELPERS=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_the_seal_is_altered_once() {
    let _g = sql_server_test_lock();
    let r = rig(5485, "rps");
    let (srv, db) = (r.srv, r.db.as_str());
    let mut fails = Vec::new();
    let policy = || {
        srv.su(
            db,
            "SELECT polrelid::regclass::text || ' ' || polname || ' ' || polcmd::text || ' ' || polpermissive::text || ' ' || polroles::text || ' ' || \
               pg_get_expr(polqual, polrelid) || ' ' || pg_get_expr(polwithcheck, polrelid) FROM pg_policy \
             WHERE polrelid = ANY (ARRAY['public._k2_store', 'public._k2_migrations']::regclass[]) ORDER BY 1;",
        )
    };
    let versions = || srv.su(db, "SELECT xmin::text || ' ' || polname FROM pg_policy ORDER BY oid;");
    let wrapped = |t: &str| format!("{t} k2_internal_no_guest * true {{0}} ( SELECT k2.internal_table_ok() AS internal_table_ok) ( SELECT k2.internal_table_ok() AS internal_table_ok)");
    let want = vec![wrapped("_k2_migrations"), wrapped("_k2_store")];
    check("a new database is sealed with the guard in a sub-select", policy() == want, policy(), &mut fails);

    // As an older version left it: the guard bare, 0.47.6's claims reader.
    let bare = "ALTER POLICY k2_internal_no_guest ON public._k2_store USING (k2.internal_table_ok()) WITH CHECK (k2.internal_table_ok());\n\
                ALTER POLICY k2_internal_no_guest ON public._k2_migrations USING (k2.internal_table_ok()) WITH CHECK (k2.internal_table_ok());\n";
    let at = OLDER.find("CREATE OR REPLACE FUNCTION k2.claims()").expect("claims");
    let older_claims = OLDER[at..].replace("'AUTHN'", &format!("'{}'", r.door));
    let claims_fn = || srv.su(db, "SELECT md5(prosrc) || ' ' || pg_get_userbyid(proowner) || ' ' || coalesce(proacl::text, '-') || ' ' || prosecdef FROM pg_proc WHERE oid = 'k2.claims()'::regprocedure;");
    let claims_new = claims_fn();
    srv.su(db, &format!("{bare}{older_claims}"));
    check("setup: the older policy and claims reader are in place", policy() != want && claims_fn() != claims_new, (policy(), claims_fn()), &mut fails);

    let lines = ops::seal_existing_databases(srv);
    check("the boot pass: one line", lines == vec![format!("{db}: sealed")], &lines, &mut fails);
    check("the boot pass alters both policies (same name, command, roles)", policy() == want, policy(), &mut fails);
    check("the boot pass puts this build's k2.claims() in, owner and grants kept", claims_fn() == claims_new, (claims_fn(), &claims_new), &mut fails);
    let one = versions();
    let claims_row = || srv.su(db, "SELECT xmin::text FROM pg_proc WHERE oid = 'k2.claims()'::regprocedure;");
    let claims_one = claims_row();
    ops::seal_existing_databases(srv);
    check("the boot pass again writes no policy row", versions() == one, (versions(), &one), &mut fails);
    check("the boot pass again leaves k2.claims() as it is", claims_row() == claims_one, claims_row(), &mut fails);

    // Migrate does the same.
    srv.su(db, bare);
    ops::migrate(srv, &r.secrets, &r.pid, &r.path, None).expect("migrate");
    check("migrate alters an older policy too", policy() == want, policy(), &mut fails);

    // A busy table: the boot pass doesn't hang or fail, the older policy
    // still refuses a guest, and the next pass alters it.
    srv.su(db, bare);
    let hold = std::thread::spawn({
        let db = db.to_string();
        move || srv.su(&db, "BEGIN;\nSELECT count(*) FROM public._k2_store;\nSELECT pg_sleep(8);\nCOMMIT;")
    });
    let mut held = false;
    for _ in 0..50 {
        let n = srv.su(db, "SELECT count(*) FROM pg_locks WHERE relation = 'public._k2_store'::regclass AND pid <> pg_backend_pid();");
        if n != vec!["0".to_string()] {
            held = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    check("setup: another session holds the table", held, held, &mut fails);
    let t = std::time::Instant::now();
    let lines = ops::seal_existing_databases(srv);
    let took = t.elapsed().as_secs_f64();
    check("a busy table: the boot pass still answers sealed, in seconds", lines == vec![format!("{db}: sealed")] && took < 7.0, (&lines, took), &mut fails);
    check("a busy table: its policy stays, the other one is altered", policy().iter().zip(&want).map(|(a, b)| a == b).collect::<Vec<_>>() == vec![true, false], policy(), &mut fails);
    hold.join().expect("the holder");
    let refused = |what: &str, fails: &mut Vec<String>| {
        for t in ["_k2_store", "_k2_migrations"] {
            let sql = format!(
                "CREATE TEMP TABLE pg_temp.k2_principal_lock (id uuid);\nINSERT INTO pg_temp.k2_principal_lock VALUES ('{A}');\nSET ROLE \"{}\";\nSELECT count(*) FROM public.{t};\n",
                r.agent
            );
            let out = srv.script(&r.migrator, db, &sql);
            let ok = out.as_ref().err().is_some_and(|e| e.contains("permission denied for an internal table"));
            check(&format!("{what}: a guest is refused {t}"), ok, &out, fails);
        }
    };
    // A row in each, so the guard has something to refuse.
    srv.su(db, "INSERT INTO public._k2_store (collection, id, doc) VALUES ('a', 'b', '{}');");
    refused("the older policy on one table", &mut fails);
    ops::seal_existing_databases(srv);
    check("the next boot pass alters it", policy() == want, policy(), &mut fails);
    refused("the altered policies", &mut fails);
    let out = srv.script(&r.agent, db, "SELECT count(*) FROM public._k2_migrations;");
    check("the database's own login still reads them", out.as_ref().is_ok_and(|o| o == &vec!["1".to_string()]), &out, &mut fails);
    assert!(fails.is_empty(), "{} check(s) failed:\n{}", fails.len(), fails.join("\n"));
}
