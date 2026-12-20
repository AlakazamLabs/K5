//! The Postgres rules the roles of a database are built on, each proved or
//! disproved on a real server before anything relies on it. Plain SQL, none
//! of K2's own code but the statements under test (`QUIET_SQL`, the SCRAM
//! verifier): if a later major changes one of these, this is what says so.
//!
//! `#[ignore]`: it runs only where REALPG_DBROLES=1 is set, with a Postgres
//! server's binaries (`REALPG_BIN`), on a Linux compute node.
//!
//! Run: `bash scripts/test/db-role-drills.sh rules` (Postgres 16 and 17).

use crate::test_pg::{check, Server};
use k2_root_proto::pg_dual::QUIET_SQL;

static PORT: k2_core::test_env::JobPort = k2_core::test_env::JobPort::new(5484);

/// What a server set to log everything runs with.
pub(crate) const LOG_EVERYTHING: &str = "-c shared_preload_libraries=pg_stat_statements -c pg_stat_statements.track=all \
    -c pg_stat_statements.track_utility=on -c log_statement=all -c log_min_duration_statement=0 -c log_min_error_statement=error \
    -c log_min_duration_sample=0 -c log_statement_sample_rate=1 -c log_transaction_sample_rate=1 -c log_duration=on -c debug_print_parse=on";

fn verifier(pw: &str) -> String {
    postgres_protocol::password::scram_sha_256(pw.as_bytes())
}

/// `needle` anywhere the server writes: its log, pg_stat_statements.
fn traces(srv: &Server, needle: &str) -> Vec<&'static str> {
    let mut at = Vec::new();
    if srv.log().contains(needle) {
        at.push("log");
    }
    let q = format!("SELECT count(*) FROM pg_stat_statements WHERE position('{needle}' in query) > 0;");
    if srv.script("postgres", "postgres", &format!("SET log_statement = 'none'; SET log_min_duration_statement = -1; SET log_min_duration_sample = -1; SET log_transaction_sample_rate = 0; SET debug_print_parse = off; SET pg_stat_statements.track = 'none'; {q}")).expect("pg_stat_statements") != ["0"] {
        at.push("pg_stat_statements");
    }
    at
}

#[test]
#[ignore = "runs only with REALPG_DBROLES=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_the_rules_database_roles_rest_on() {
    assert_eq!(std::env::var("REALPG_DBROLES").as_deref(), Ok("1"), "REALPG_DBROLES=1 marks the throwaway job");
    let (srv, _stop) = Server::start_with(*PORT, "rdr", LOG_EVERYTHING);
    let major = srv.major();
    eprintln!("Postgres {major}");
    let mut fails = Vec::new();
    let f = &mut fails;
    srv.su("postgres", "CREATE EXTENSION pg_stat_statements; CREATE ROLE own_a LOGIN; CREATE ROLE own_b LOGIN;");
    srv.su("postgres", "CREATE DATABASE da OWNER own_a;");
    srv.su("postgres", "CREATE DATABASE db OWNER own_b;");
    srv.su("postgres", "REVOKE CONNECT ON DATABASE da, db FROM PUBLIC;");

    // 1. SET ROLE through INHERIT FALSE, SET TRUE; no right without it.
    srv.su("da", "CREATE TABLE t (id int, who text); INSERT INTO t VALUES (1, 'x'), (2, 'y'); CREATE ROLE grp; CREATE ROLE mem LOGIN; \
        GRANT SELECT ON t TO grp; GRANT CONNECT ON DATABASE da TO mem; GRANT grp TO mem WITH ADMIN FALSE, INHERIT FALSE, SET TRUE;");
    let without = srv.script("mem", "da", "SELECT count(*) FROM t;");
    check("INHERIT FALSE gives no table right", without.as_ref().is_err_and(|e| e.contains("permission denied")), &without, f);
    let with = srv.script("mem", "da", "SET ROLE grp; SELECT count(*) FROM t;");
    check("SET TRUE lets SET ROLE in", with.as_deref() == Ok(&["2".to_string()]), &with, f);
    srv.su("da", "GRANT grp TO mem WITH ADMIN FALSE, INHERIT TRUE, SET FALSE;");
    let inh = srv.script("mem", "da", "SELECT count(*) FROM t;");
    check("granting again changes the options: INHERIT TRUE gives the right", inh.as_deref() == Ok(&["2".to_string()]), &inh, f);
    let noset = srv.script("mem", "da", "SET ROLE grp;");
    check("SET FALSE refuses SET ROLE", noset.as_ref().is_err_and(|e| e.contains("permission denied to set role")), &noset, f);

    // 2. BYPASSRLS isn't inherited; SET ROLE takes it on.
    srv.su("da", "CREATE TABLE sec (id int); INSERT INTO sec VALUES (1), (2), (3); ALTER TABLE sec ENABLE ROW LEVEL SECURITY; ALTER TABLE sec FORCE ROW LEVEL SECURITY; \
        CREATE ROLE byp NOLOGIN BYPASSRLS; GRANT SELECT ON sec TO byp; CREATE ROLE byp_mem LOGIN; GRANT CONNECT ON DATABASE da TO byp_mem; \
        GRANT byp TO byp_mem WITH INHERIT TRUE, SET TRUE;");
    let r = srv.script("byp_mem", "da", "SELECT count(*) FROM sec;");
    check("BYPASSRLS isn't inherited", r.as_deref() == Ok(&["0".to_string()]), &r, f);
    let r = srv.script("byp_mem", "da", "SET ROLE byp; SELECT count(*) FROM sec;");
    check("SET ROLE to a BYPASSRLS role skips the policies", r.as_deref() == Ok(&["3".to_string()]), &r, f);

    // 3. A SECURITY DEFINER function of a BYPASSRLS owner skips FORCE.
    srv.su("da", "CREATE ROLE tab_own BYPASSRLS; ALTER TABLE sec OWNER TO tab_own; CREATE FUNCTION n() RETURNS bigint LANGUAGE sql SECURITY DEFINER AS $$ SELECT count(*) FROM public.sec $$; \
        ALTER FUNCTION n() OWNER TO tab_own;");
    let r = srv.script("mem", "da", "SELECT n();");
    check("a SECURITY DEFINER function of a BYPASSRLS owner skips FORCE", r.as_deref() == Ok(&["3".to_string()]), &r, f);
    srv.su("da", "ALTER ROLE tab_own NOBYPASSRLS;");
    let r = srv.script("mem", "da", "SELECT n();");
    check("without BYPASSRLS the owner obeys FORCE", r.as_deref() == Ok(&["0".to_string()]), &r, f);

    // 4. Settings IN DATABASE: at login, there only, not after SET ROLE.
    srv.su("da", "CREATE ROLE timed LOGIN; GRANT CONNECT ON DATABASE da, db TO timed; GRANT timed TO mem WITH INHERIT FALSE, SET TRUE; \
        ALTER ROLE timed IN DATABASE da SET statement_timeout = '7s';");
    let r = srv.script("timed", "da", "SHOW statement_timeout;");
    check("a setting IN DATABASE counts at login", r.as_deref() == Ok(&["7s".to_string()]), &r, f);
    let r = srv.script("timed", "db", "SHOW statement_timeout;");
    check("another database doesn't see it", r.as_deref() == Ok(&["0".to_string()]), &r, f);
    let r = srv.script("mem", "da", "SET ROLE timed; SHOW statement_timeout;");
    check("SET ROLE doesn't bring it", r.as_deref() == Ok(&["0".to_string()]), &r, f);
    let r = srv.script("postgres", "da", "ALTER ROLE timed IN DATABASE da SET transaction_timeout = '9s';");
    check("transaction_timeout exists from 17", r.is_ok() == (major >= 17), &r, f);

    // 5. Passwords. Without the quiet block the server writes them; with it,
    // nothing, also when the statement fails.
    for (n, (what, sql)) in [
        ("create", "CREATE ROLE pw{N} LOGIN PASSWORD '{S}';"),
        ("create that fails", "CREATE ROLE pw0 LOGIN PASSWORD '{S}';"),
        ("password of no role", "ALTER ROLE nobody_here PASSWORD '{S}';"),
        ("a transaction that fails after it", "BEGIN; ALTER ROLE pw0 PASSWORD '{S}'; SELECT 1/0; COMMIT;"),
        ("a failure at COMMIT", "BEGIN; CREATE TEMP TABLE d (i int UNIQUE DEFERRABLE INITIALLY DEFERRED); INSERT INTO d VALUES (1), (1); ALTER ROLE pw0 PASSWORD '{S}'; COMMIT;"),
    ]
    .into_iter()
    .enumerate()
    {
        let fails_by_design = n > 0;
        for quiet in [false, true] {
            let marker = format!("marker{}{}pw", n, if quiet { "quiet" } else { "loud" });
            let secret = verifier(&marker);
            // The stored key part alone: what a partial echo would still hold.
            let tail = secret.rsplit('$').next().unwrap().to_string();
            let body = sql.replace("{N}", if quiet { "0q" } else { "0" }).replace("{S}", &secret);
            let r = srv.script("postgres", "postgres", &format!("{}{body}", if quiet { super::sql::QUIET_ALL_SQL } else { "" }));
            assert_eq!(r.is_err(), fails_by_design, "{what}: {r:?}");
            let seen = traces(srv, &tail);
            if quiet {
                check(&format!("{what}: quiet leaves no verifier"), seen.is_empty(), &seen, f);
            } else {
                eprintln!("NOTE {what}: without it the verifier is in {seen:?}");
                check(&format!("{what}: without it the log holds the verifier"), seen.contains(&"log"), &seen, f);
            }
        }
    }
    let seen = {
        let tail = verifier("onlyquietsql");
        let t = tail.rsplit('$').next().unwrap().to_string();
        srv.script("postgres", "postgres", &format!("{QUIET_SQL}BEGIN; ALTER ROLE pw0 PASSWORD '{tail}'; COMMIT;")).expect("alter");
        traces(srv, &t)
    };
    eprintln!("NOTE QUIET_SQL alone on a server set to log everything leaves the verifier in: {seen:?}");

    // 6. The verifier made here logs in; a password statement leaves the rest.
    srv.su("postgres", &format!("CREATE ROLE ld LOGIN BYPASSRLS NOINHERIT CONNECTION LIMIT 3; GRANT CONNECT ON DATABASE da TO ld; ALTER ROLE ld PASSWORD '{}';", verifier("pass-1")));
    let r = srv.login("ld", "pass-1", "da", "SELECT session_user;");
    check("the verifier logs in", r.as_deref() == Ok(&["ld".to_string()]), &r, f);
    let r = srv.login("ld", "wrong", "da", "SELECT 1;");
    check("a wrong password doesn't", r.is_err(), &r, f);
    let r = srv.su("postgres", "SELECT rolbypassrls, rolinherit, rolconnlimit, rolcanlogin FROM pg_roles WHERE rolname = 'ld';");
    check("a password statement changes nothing else", r == ["t|f|3|t"], &r, f);
    let r = srv.login("ld", "pass-1", "db", "SELECT 1;");
    check("a login without CONNECT can't enter", r.as_ref().is_err_and(|e| e.contains("permission denied for database")), &r, f);

    // 7. Reach: what a membership opens, seen inside the same transaction.
    srv.su("postgres", "CREATE ROLE bridge; GRANT CONNECT ON DATABASE db TO bridge; CREATE ROLE marker; GRANT marker TO ld WITH INHERIT TRUE, SET TRUE;");
    let r = srv.su("postgres", "BEGIN; SELECT has_database_privilege('ld', 'db', 'CONNECT'); GRANT bridge TO marker WITH INHERIT TRUE, SET TRUE; SELECT has_database_privilege('ld', 'db', 'CONNECT'); ROLLBACK; SELECT has_database_privilege('ld', 'db', 'CONNECT');");
    check("a grant is seen by the reach check in its own transaction, and gone with it", r == ["f", "t", "f"], &r, f);
    let guard = "DO $$ BEGIN IF has_database_privilege('ld', 'db', 'CONNECT') THEN RAISE EXCEPTION 'reaches'; END IF; END $$;";
    let r = srv.script("postgres", "postgres", &format!("BEGIN; GRANT bridge TO marker; {guard} COMMIT;"));
    let left = srv.su("postgres", "SELECT pg_has_role('marker', 'bridge', 'MEMBER');");
    check("a check that raises after the grant takes the grant back", r.is_err() && left == ["f"], (&r, &left), f);
    srv.su("postgres", "GRANT bridge TO marker WITH INHERIT FALSE, SET TRUE;");
    let priv_ = srv.su("postgres", "SELECT has_database_privilege('ld', 'db', 'CONNECT'), pg_has_role('ld', 'bridge', 'MEMBER'), pg_has_role('ld', 'bridge', 'USAGE');");
    let entered = srv.script("ld", "db", "SELECT 1;");
    let then = srv.script("ld", "da", "SET ROLE bridge; SELECT current_user;");
    check("CONNECT counts only through INHERIT; MEMBER sees the SET-only path too", priv_ == ["f|t|f"] && entered.is_err() && then.is_ok(), (&priv_, &entered, &then), f);
    srv.su("postgres", "REVOKE bridge FROM marker;");

    // 8. DROP OWNED: rights on shared objects go, and a policy naming only
    // that role goes with it; one naming two keeps the other.
    srv.su("da", "CREATE ROLE gone LOGIN; GRANT CONNECT ON DATABASE da TO gone; GRANT SELECT ON t TO gone; ALTER ROLE gone IN DATABASE da SET lock_timeout = '1s'; \
        CREATE POLICY only_gone ON t TO gone USING (true); CREATE POLICY shared ON t TO gone, grp USING (true);");
    let r = srv.script("postgres", "da", "DROP ROLE gone;");
    check("DROP ROLE is refused while rights and policies name it", r.as_ref().is_err_and(|e| e.contains("cannot be dropped")), &r, f);
    let r = srv.su("da", "BEGIN; DROP OWNED BY gone; SELECT polname, polroles::regrole[] FROM pg_policy WHERE polrelid = 't'::regclass ORDER BY 1; DROP ROLE gone; COMMIT; \
        SELECT count(*) FROM pg_db_role_setting s WHERE NOT EXISTS (SELECT 1 FROM pg_roles r WHERE r.oid = s.setrole) AND s.setrole <> 0; SELECT count(*) FROM pg_database, aclexplode(datacl) a WHERE datname = 'da' AND NOT EXISTS (SELECT 1 FROM pg_roles r WHERE r.oid = a.grantee) AND a.grantee <> 0;");
    check("DROP OWNED drops the one-role policy, keeps the other, clears CONNECT and settings", r == ["shared|{grp}", "0", "0"], &r, f);
    srv.su("da", "CREATE ROLE here; CREATE ROLE holder; GRANT SELECT ON t TO holder; GRANT CONNECT ON DATABASE db TO holder;");
    srv.su("db", "CREATE TABLE other (i int); GRANT SELECT ON other TO holder;");
    let r = srv.script("postgres", "da", "BEGIN; DROP OWNED BY holder; DROP ROLE holder; COMMIT;");
    check("a right in another database still blocks DROP ROLE", r.as_ref().is_err_and(|e| e.contains("cannot be dropped")), &r, f);

    // 9. Comments on roles: everyone reads them, only a manager writes them.
    srv.su("postgres", "COMMENT ON ROLE grp IS 'mark';");
    let r = srv.script("mem", "da", "SELECT shobj_description(oid, 'pg_authid') FROM pg_roles WHERE rolname = 'grp';");
    check("everyone reads a role's comment, from any database", r.as_deref() == Ok(&["mark".to_string()]), &r, f);
    let r = srv.script("mem", "da", "COMMENT ON ROLE mem IS 'mark';");
    check("a role can't comment on itself", r.is_err(), &r, f);
    let r = srv.script("own_a", "da", "COMMENT ON ROLE mem IS 'mark';");
    check("a database's owner can't either", r.is_err(), &r, f);

    // 10. Taking a membership away that someone else granted.
    srv.su("postgres", "CREATE ROLE mgr; GRANT pg_monitor TO mgr WITH ADMIN TRUE; GRANT pg_monitor TO mem GRANTED BY mgr;");
    let plain = srv.script("postgres", "postgres", "REVOKE pg_monitor FROM mem; SELECT pg_has_role('mem', 'pg_monitor', 'MEMBER');");
    check("a plain REVOKE leaves another grantor's membership", plain.as_deref() == Ok(&["t".to_string()]), &plain, f);
    let named = srv.script("postgres", "postgres", "REVOKE pg_monitor FROM mem GRANTED BY mgr; SELECT pg_has_role('mem', 'pg_monitor', 'MEMBER');");
    check("REVOKE … GRANTED BY takes it", named.as_deref() == Ok(&["f".to_string()]), &named, f);

    // 11. One name, two makers at once: one wins, the other is told.
    let outcomes: Vec<Result<Vec<String>, String>> = std::thread::scope(|s| {
        let h: Vec<_> = (0..2).map(|_| s.spawn(|| srv.script("postgres", "postgres", "BEGIN; CREATE ROLE raced; SELECT pg_sleep(1); COMMIT;"))).collect();
        h.into_iter().map(|t| t.join().expect("thread")).collect()
    });
    let lost: Vec<&String> = outcomes.iter().filter_map(|o| o.as_ref().err()).collect();
    check("of two makers of one name exactly one wins", lost.len() == 1 && (lost[0].contains("already exists") || lost[0].contains("duplicate key")), &outcomes, f);

    // 12. A role may give itself a password, never LOGIN or BYPASSRLS.
    srv.su("postgres", "CREATE ROLE selfy LOGIN; GRANT CONNECT ON DATABASE da TO selfy;");
    for (attr, ok) in [("PASSWORD 'x'", true), ("BYPASSRLS", false), ("CREATEROLE", false), ("CONNECTION LIMIT 50", false)] {
        let r = srv.script("selfy", "da", &format!("ALTER ROLE selfy {attr};"));
        check(&format!("a role setting its own {attr}: {}", if ok { "allowed" } else { "refused" }), r.is_ok() == ok, &r, f);
    }

    assert!(fails.is_empty(), "Postgres {major}: {} failed:\n{}", fails.len(), fails.join("\n"));
}
