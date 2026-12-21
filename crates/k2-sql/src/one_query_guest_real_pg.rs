//! Real Postgres: a guest's statements answer the same through K2's own
//! connection as through psql (the argument list the doors build, run
//! both ways): rows, command tags, errors and the session's settings, but
//! for `client_connection_check_interval`; then what changed on purpose: a
//! row value is never read as the error, statements over psql's 128 KB
//! work, an answer over 16 MiB isn't sent, and the 10 s hold from before
//! the statement is prepared.
//!
//! `#[ignore]`: runs only with REALPG_GUESTRUN=1 and Postgres binaries
//! (`REALPG_BIN`, 16 and 17), on a Linux compute node.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::ops::{guest_psql_args, run_guest_psql, GuestConn, OpsError};
use crate::query::{classify_guest_sql, definer_wrap, guest_exec_sql, map_guest_engine, quote_guest_param};
use crate::secrets::FileSecretStore;
use crate::sysops::SystemOps;
use crate::test_pg::{check, Server};

static PORT: k2_core::test_env::JobPort = k2_core::test_env::JobPort::new(5490);

/// The same list through psql.
fn by_psql(srv: &Server, g: &GuestConn, args: &[String]) -> Result<String, OpsError> {
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let env = [("PGPASSWORD", g.mig_pw.as_str()), ("PGOPTIONS", k2_root_proto::pg_major::STANDARD_STRINGS), ("PGCLIENTENCODING", "UTF8")];
    let out = srv.run_cmd("psql", &refs, &env, None).map_err(|raw| map_guest_engine(raw, &g.internal))?;
    Ok(String::from_utf8_lossy(&out).into_owned())
}

/// What `/cli/db/query` runs for `sql`.
fn query_args(g: &GuestConn, sql: &str, params: &[Value]) -> Vec<String> {
    let stmt = classify_guest_sql(sql).unwrap_or_else(|e| panic!("{sql}: {e:?}"));
    let quoted: Vec<String> = params.iter().map(|p| quote_guest_param(p).expect("a parameter")).collect();
    let exec = guest_exec_sql(&stmt);
    let mut args = guest_psql_args(g, true);
    definer_wrap(&mut args, &exec, &exec, stmt.tag, &g.login, &quoted);
    args
}

/// What the rows doors run for `raw` (one column, as text).
fn dump_args(g: &GuestConn, raw: &str) -> Vec<String> {
    let mut args = guest_psql_args(g, true);
    definer_wrap(&mut args, raw, &format!("WITH k2s(k2r) AS ({raw}) SELECT k2r::text FROM k2s"), "", &g.login, &[]);
    args
}

const SCHEMA: &str = "CREATE TABLE kinds (id int PRIMARY KEY, name text NOT NULL, n int CONSTRAINT n_small CHECK (n < 10), at timestamptz, doc jsonb);
CREATE TABLE parts (id int PRIMARY KEY, kind int CONSTRAINT parts_kind REFERENCES kinds (id));
CREATE TABLE closed (id int);
CREATE TABLE tags (name text CONSTRAINT tags_name_key UNIQUE);
CREATE FUNCTION say(what text) RETURNS int LANGUAGE plpgsql AS $$ BEGIN
  CASE what
    WHEN 'code' THEN RAISE EXCEPTION 'not today' USING ERRCODE = 'P0042', DETAIL = 'a detail', HINT = 'a hint';
    WHEN 'lines' THEN RAISE EXCEPTION E'first line\\nsecond line';
    WHEN 'names' THEN RAISE EXCEPTION 'named' USING ERRCODE = '23514', TABLE = 'kinds', COLUMN = 'n', CONSTRAINT = 'n_small', DETAIL = E'x\\nTABLE NAME:  other';
    WHEN 'exit' THEN RAISE EXCEPTION 'boom: exit now';
    WHEN 'notice' THEN RAISE NOTICE 'only a word';
    WHEN 'both' THEN RAISE NOTICE 'ERROR:  99999: not the error'; RAISE EXCEPTION 'the error';
  END CASE;
  RETURN 1; END $$;
CREATE FUNCTION refuse(what text, word bool) RETURNS int LANGUAGE plpgsql AS $$ BEGIN
  IF word THEN RAISE NOTICE 'ERROR:  99999: a word before it'; END IF; RAISE EXCEPTION '%', what; END $$;
CREATE FUNCTION deaf() RETURNS int LANGUAGE plpgsql SECURITY DEFINER AS $$ BEGIN
  LOOP BEGIN PERFORM pg_sleep(600); EXCEPTION WHEN query_canceled THEN NULL; END; END LOOP; END $$;";
const ROWS: &str = "TRUNCATE kinds, parts;
INSERT INTO kinds VALUES (1, 'one', 1, '2024-02-29 12:00+00', '{\"b\": 1, \"a\": [null, \"\"]}'), (2, E'it''s \"two\"\\n\\tand \\\\ more', NULL, NULL, NULL), (3, '', 3, 'infinity', '[]');
INSERT INTO parts VALUES (1, 1);";

#[test]
#[ignore = "runs only with REALPG_GUESTRUN=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_a_guest_s_statements_answer_as_through_psql() {
    assert_eq!(std::env::var("REALPG_GUESTRUN").as_deref(), Ok("1"), "REALPG_GUESTRUN=1 marks the throwaway job");
    let (srv, _stop) = Server::start(*PORT, "gst");
    let major = srv.major();
    let _home = k2_core::test_env::TempHome::new();
    let _g = crate::sql_server_test_lock();
    k2_core::db::init_for_tests();
    let _ = crate::host::ensure_standalone_test_vault();
    let ws = format!("ws-gst-{}", &uuid::Uuid::new_v4().to_string()[..8]);
    {
        let h = k2_core::db::shared();
        let conn = h.lock();
        for t in ["sql_grants", "sql_server", "sql_clusters", "sql_databases"] {
            conn.execute(&format!("DELETE FROM {t}"), []).unwrap();
        }
        conn.execute("INSERT INTO sql_server (id, status, installed_major, listen, updated_at) VALUES (1, 'running', ?1, 'localhost', 1)", [major as i64]).unwrap();
        conn.execute("INSERT INTO projects (id, name, path, handle) VALUES (?1, ?1, ?2, ?1)", rusqlite::params![ws, std::env::temp_dir().to_string_lossy()]).unwrap();
    }
    let secrets = FileSecretStore::default();
    let db = crate::ops::create_database(srv, &secrets, &ws, 1, None, None).expect("create db")["name"].as_str().expect("name").to_string();
    let row = crate::ops::target_row(&ws, Some(&db)).expect("row");
    let (mig_user, mig_pw) = crate::ops::migrator_creds(&secrets, &row).expect("migrator");
    let login = format!("{db}_agent");
    srv.script(&mig_user, &db, SCHEMA).expect("the schema");
    srv.script(&mig_user, &db, &format!("GRANT ALL ON kinds, parts, tags TO \"{login}\"; GRANT EXECUTE ON ALL FUNCTIONS IN SCHEMA public TO \"{login}\"; REVOKE ALL ON closed FROM \"{login}\";")).expect("grants");
    let g = GuestConn {
        db: db.clone(),
        cluster: crate::cluster::Cluster::layout(major, *PORT, "created"),
        mig_user: mig_user.clone(),
        mig_pw,
        internal: vec![db.clone(), mig_user.clone(), login.clone()],
        login,
        actor: crate::actor::GuestActor {
            principal: "00000000-0000-4000-8000-000000000001".into(),
            kind: crate::actor::ACTOR_KIND_GUEST,
            actor: "guest:1".into(),
            pass: "p1".into(),
            workspace: None,
            on_behalf_of: None,
        },
        claims: None,
    };
    eprintln!("server {major}, db {db}");
    let mut fails = Vec::new();
    let mut same = |what: &str, args: &[String]| -> String {
        srv.script(&mig_user, &db, ROWS).expect("the rows");
        let old = format!("{:?}", by_psql(srv, &g, args));
        let left = srv.su(&db, "SELECT k::text FROM kinds k ORDER BY id;");
        srv.script(&mig_user, &db, ROWS).expect("the rows");
        let new = format!("{:?}", run_guest_psql(srv, &g, args));
        let now = srv.su(&db, "SELECT k::text FROM kinds k ORDER BY id;");
        check(&format!("the same: {what}"), old == new && left == now, format!("\n  psql {old:.600}\n  new  {new:.600}"), &mut fails);
        new
    };

    // ── values, byte for byte ──
    for raw in [
        "SELECT NULL::text",
        "SELECT NULL::text FROM generate_series(1, 3)",
        "SELECT ''::text",
        "SELECT 1 WHERE false",
        "SELECT generate_series(1, 3)",
        r#"SELECT 'it''s "quoted" \ back'"#,
        r"SELECT E'two\nlines\n'",
        r"SELECT E'\n'",
        r"SELECT E'tab\there\r\nand\x0bmore\x01'",
        "SELECT '  spaces  '",
        "SELECT 'ünï 🙂 漢字'",
        "SELECT v FROM (VALUES (1.10::numeric), ('NaN'), (-0.0), (123456789012345678901234567890.123)) t(v)",
        "SELECT v FROM (VALUES (0.1::float8), ('NaN'), ('-Infinity'), (1e300), (1.0)) t(v)",
        "SELECT 0.1::float4",
        "SELECT 9223372036854775807",
        "SELECT true",
        "SELECT v FROM (VALUES ('2024-02-29 23:59:59.123456+05:30'::timestamptz), ('infinity'), ('0044-03-15 00:00 BC')) t(v)",
        "SELECT '2024-02-29'::date",
        "SELECT interval '1 mon -2 days 03:04:05.678'",
        r"SELECT '\xdeadbeef00'::bytea",
        r#"SELECT '{"b": 1,"a":[null,"", "\u00fc\n"]}'::json"#,
        r#"SELECT '{"b": 1,"a":[null,"", "\u00fc\n"]}'::jsonb"#,
        r#"SELECT ARRAY['a,b', NULL, '"q"', '']"#,
        "SELECT int4range(1, 5)",
        "SELECT ROW(1, NULL, 'x y')",
        "SELECT repeat('x', 300000)",
        "SELECT k FROM kinds k ORDER BY id",
    ] {
        same(raw, &dump_args(&g, raw));
    }

    // ── the session as the statement sees it ──
    let settings = same("every setting of the session", &dump_args(&g, "SELECT name || '=' || coalesce(setting, 'NULL') || ' ' || source FROM pg_catalog.pg_settings WHERE name <> 'client_connection_check_interval' ORDER BY name"));
    assert!(settings.contains("statement_timeout=10000 session") && settings.contains("application_name=psql"), "the list of settings: {settings:.400}");
    for raw in [
        "SELECT current_user::text || ' ' || session_user::text || ' ' || current_setting('role')",
        "SELECT current_setting('search_path') || ' ' || current_database()",
        "SELECT count(*) FROM pg_catalog.pg_prepared_statements",
        "SELECT id FROM pg_temp.k2_principal_lock",
    ] {
        same(raw, &dump_args(&g, raw));
    }

    // ── the query door: rows, tags, parameters, refusals ──
    let none: &[Value] = &[];
    let all = [json!(1), json!("it's \"x\"\n\\"), json!(null)];
    for (sql, params) in [
        ("SELECT * FROM kinds ORDER BY id", none),
        ("SELECT * FROM kinds WHERE id = 99", none),
        ("SELECT $1::int AS a, $2::text AS b, $3::text AS c", &all[..]),
        ("SELECT $1::jsonb AS j", &[json!(r#"{"k": [1, "two", null]}"#)][..]),
        ("SELECT i FROM generate_series(1, 5000) i", none),
        ("SELECT i FROM generate_series(1, 5001) i", none),
        ("INSERT INTO kinds VALUES (4, 'four', 4)", none),
        ("INSERT INTO kinds VALUES (5, $1, NULL)", &[json!("five\n")][..]),
        ("UPDATE kinds SET n = 2", none),
        ("DELETE FROM kinds WHERE id = 99", none),
        ("UPDATE kinds SET n = n + 1 WHERE n IS NOT NULL RETURNING id, n", none),
        ("WITH u AS (UPDATE kinds SET n = 5 WHERE id = 1 RETURNING id) SELECT id FROM u", none),
        // Refusals.
        ("SELECT * FROM nothing_here", none),
        ("SELECT nope FROM kinds", none),
        ("SELECT name FROM kinds GROUP BY id, n HAVING nope > 1", none),
        ("SELECT * FROM closed", none),
        ("SELECT 1 / (id - id) AS x FROM kinds", none),
        ("SELECT 'x'::int AS x", none),
        ("SELECT $1::int AS x", none),
        ("SELECT $1::int AS x", &[json!("abc")][..]),
        ("INSERT INTO kinds VALUES (1, 'again', 1)", none),
        ("INSERT INTO kinds VALUES (6, NULL, 1)", none),
        ("INSERT INTO kinds VALUES (6, 'six', 60)", none),
        ("INSERT INTO parts VALUES (9, 99)", none),
        ("DELETE FROM kinds WHERE id = 1", none),
        ("SELECT say('code') AS x", none),
        ("SELECT say('lines') AS x", none),
        ("SELECT say('names') AS x", none),
        ("SELECT say('exit') AS x", none),
        ("SELECT say('notice') AS x", none),
        ("SELECT say('no such case') AS x", none),
        // 10 s, twice.
        ("SELECT pg_sleep(30)::text AS x", none),
    ] {
        same(&format!("{sql} {params:?}"), &query_args(&g, sql, params));
    }
    // A statement psql itself would refuse.
    let mut args = guest_psql_args(&g, true);
    args.extend(["-c".into(), "SELECT 1; SELECT 2, NULL, 'x'; SELECT 3 WHERE false; SELECT E'a\\tb'".into(), "-c".into(), "SELECT 4".into()]);
    same("several statements in one, then another", &args);
    args.extend(["-c".into(), "SELECT 5; SELECT 1 / 0; SELECT 6".into(), "-c".into(), "CREATE TEMP TABLE after_it (x int)".into()]);
    same("an error ends it there", &args);

    // ── its own error, whatever the App says before it ──
    let r = run_guest_psql(srv, &g, &query_args(&g, "SELECT say('both') AS x", none));
    check("a notice isn't the error", format!("{r:?}").contains("the error") && !format!("{r:?}").contains("99999"), format!("new {r:?}, psql {:?}", by_psql(srv, &g, &query_args(&g, "SELECT say('both') AS x", none))), &mut fails);

    // What a guest may read of it is what it was: a table and a path in the
    // App's own words, nothing of the setup.
    for (what, shown) in [
        ("no file /srv/app/data/kinds.csv for table \"kinds\"".to_string(), true),
        (format!("no file /var/lib/postgresql/{major}/main/x in {db}"), false),
        (format!("no file /srv/app/x for \"{mig_user}\""), false),
        ("no file /srv/app/x for k2_principal_lock".to_string(), false),
    ] {
        let args = |word: bool| query_args(&g, "SELECT refuse($1, $2::bool) AS x", &[json!(what), json!(word)]);
        let old = format!("{:?}", by_psql(srv, &g, &args(false)));
        let new = [false, true].map(|word| format!("{:?}", run_guest_psql(srv, &g, &args(word))));
        let generic = old.contains(crate::query::GUEST_GENERIC_ERROR) && !old.contains("no file");
        check(&format!("what a guest reads of {what:?}"), new.iter().all(|n| *n == old) && generic != shown, (&old, &new), &mut fails);
    }
    let r = run_guest_psql(srv, &g, &dump_args(&g, "SELECT current_setting('client_connection_check_interval')"));
    check("the server looks after the client here too", r.as_deref().is_ok_and(|r| r == "5s\n"), format!("{r:?}"), &mut fails);

    // ── what changed on purpose: each checked on its own ──
    let open_now = || srv.su("postgres", &format!("SELECT count(*) FROM pg_stat_activity WHERE usename = '{mig_user}';")).join(",");
    // A row value that looks like the end of a failed run is never the error.
    let value = "x: exit Some(1): ERROR:  P0001: a row value";
    srv.script(&mig_user, &db, &format!("TRUNCATE tags; INSERT INTO tags VALUES ('{value}');")).expect("the row");
    let r = run_guest_psql(srv, &g, &query_args(&g, "INSERT INTO tags VALUES ($1)", &[json!(value)]));
    let hint = r.as_ref().err().map(|e| e.hint().to_string()).unwrap_or_default();
    check("a unique violation is its own message, never the row's", hint == "duplicate key value violates unique constraint \"tags_name_key\"", format!("{r:?}"), &mut fails);
    // A statement longer than psql could take as an argument.
    let long = format!("SELECT 1 AS x /* {} */", "y".repeat(600_000));
    let old = by_psql(srv, &g, &query_args(&g, &long, none));
    let new = run_guest_psql(srv, &g, &query_args(&g, &long, none));
    check("600 KB of SQL: psql couldn't, now it works", old.is_err() && new.as_deref().is_ok_and(|t| t.trim() == r#"{"x":1}"#), format!("{:.200} | {new:.200?}", format!("{old:?}")), &mut fails);
    // An answer up to 16 MiB is sent; a longer one is not, and leaves nothing.
    let big = |rows: u32| run_guest_psql(srv, &g, &query_args(&g, &format!("SELECT repeat('x', 1000000) AS x FROM generate_series(1, {rows})"), none));
    let r = big(15);
    check("15 MB is answered", r.as_ref().is_ok_and(|t| t.lines().count() == 15), r.as_ref().map(|t| t.len()), &mut fails);
    let r = big(20);
    let said = r.as_ref().err().map(|e| (e.code().to_string(), e.hint().to_string()));
    check("20 MB is not, and says why", said.as_ref().is_some_and(|(code, hint)| code == "row_cap" && hint.contains("over 16 MiB")) && open_now() == "0", (&said, open_now()), &mut fails);
    let one = |bytes: usize| run_guest_psql(srv, &g, &query_args(&g, &format!("SELECT repeat('x', {bytes}) AS x"), none));
    let most = crate::ops::one_query::GUEST_ANSWER_MOST;
    // The answer is `{"x":"…"}` and its line end.
    let around = one(1).expect("a short one").len() - 1;
    let r = one(most - around);
    check("one row up to 16 MiB is answered", r.as_ref().is_ok_and(|t| t.len() == most), r.as_ref().map(|t| t.len()), &mut fails);
    for bytes in [most - around + 1, most + (64 << 10), 2 * most] {
        let again = one(bytes).err().map(|e| (e.code().to_string(), e.hint().to_string()));
        check("a longer one is refused in the same words", said.is_some() && again == said && open_now() == "0", (bytes, &again, open_now()), &mut fails);
    }
    srv.script(&mig_user, &db, ROWS).expect("the rows");
    let r = run_guest_psql(srv, &g, &query_args(&g, "WITH u AS (UPDATE kinds SET name = 'cut' WHERE id = 1 RETURNING id) SELECT repeat('x', 9000000) AS x FROM u, generate_series(1, 3) g", none));
    let name = srv.su(&db, "SELECT name FROM kinds WHERE id = 1;");
    check("a write whose answer is too long: said so, nothing left open", r.as_ref().is_err_and(|e| e.code() == "row_cap") && open_now() == "0", (format!("{r:.200?}"), open_now()), &mut fails);
    eprintln!("TIMES a write whose answer was cut: the row reads {name:?}");
    // The 10 s hold while the statement is prepared behind someone's lock.
    std::thread::scope(|sc| {
        sc.spawn(|| srv.script(&mig_user, &db, "BEGIN; LOCK TABLE kinds IN ACCESS EXCLUSIVE MODE; SELECT pg_sleep(25); COMMIT;"));
        let t = Instant::now();
        while srv.su(&db, "SELECT count(*) FROM pg_locks l JOIN pg_class c ON c.oid = l.relation WHERE c.relname = 'kinds' AND l.mode = 'AccessExclusiveLock' AND l.granted;") != ["1"] && t.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(50));
        }
        let t = Instant::now();
        let r = run_guest_psql(srv, &g, &query_args(&g, "SELECT name FROM kinds", none));
        let took = t.elapsed();
        check("preparing behind a lock stops at 10 s", r.as_ref().is_err_and(|e| e.code() == "statement_timeout") && took < Duration::from_secs(15), (format!("{r:?}"), took), &mut fails);
    });

    // ── a statement that goes on after its limit ──
    let open = || srv.su("postgres", &format!("SELECT count(*) FROM pg_stat_activity WHERE usename = '{mig_user}';")).join(",");
    check("no connection is left so far", open() == "0", open(), &mut fails);
    let t = Instant::now();
    let r = run_guest_psql(srv, &g, &query_args(&g, "SELECT deaf() AS x", none));
    let took = t.elapsed();
    let (text, left) = (format!("{r:?}"), open());
    check("it ends at the outer limit and leaves no connection", r.is_err() && took > Duration::from_secs(15) && took < Duration::from_secs(35) && left == "0", (&text, took, &left), &mut fails);
    check("and tells the guest nothing of the setup", !text.contains(&db) && !text.contains("psql"), &text, &mut fails);
    assert!(fails.is_empty(), "{} check(s) failed:\n{}", fails.len(), fails.join("\n"));
}
