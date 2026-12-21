//! `k2 db query` against a real Postgres (16 and 17): what it prints, what
//! it refuses, what it leaves behind.
//!
//! `#[ignore]`: runs only with REALPG_DBQUERY=1 and Postgres binaries
//! (`REALPG_BIN`), on a Linux compute node, never a Mac
//! (scripts/test/db-query-drills.sh).

use serde_json::{json, Value};

use std::time::{Duration, Instant};

use crate::db_query::client::{self, Client};
use crate::db_query::statements::{Kind, Stmt};
use crate::db_query::{handle, login, slots, Ask, Conn, Fail, Run, Step, MAX_BYTES, MAX_ROWS};
use crate::routes::with_test_ops;
use crate::secrets::FileSecretStore;
use crate::test_pg::{check, Server};

const PORT: u16 = 5496;

/// One statement straight into a run, past everything that reads the SQL
/// first: what the transaction itself holds.
fn unread(srv: &'static Server, ws: &str, sql: &[&str], write: bool) -> Result<(), (Fail, bool)> {
    let ask = Ask { project: ws.to_string(), write, file: true, ..Default::default() };
    let (path, project) = crate::identity::resolve_caller(ws).expect("the workspace");
    let at = with_test_ops(srv, || login(&ask, &path, &project)).unwrap_or_else(|r| panic!("a login: {}", r.body));
    let conn = Conn::open(&at.login, Duration::from_secs(20), Default::default()).expect("a connection");
    let mut run = Run { ask: &ask, conn, limit: Duration::from_secs(20), started: Instant::now(), has_rules: false, room: MAX_BYTES, db: at.login.db.clone(), wrote: false };
    run.begin().map_err(|f| (f, false))?;
    for q in sql {
        run.one(&Stmt { sql: q.to_string(), from: 0, at: 0, kind: Kind::Unread }).map_err(|f| (f, false))?;
    }
    run.finish().map_err(|(f, at)| (f, at == Step::Saving))
}

/// A change that ran, for a client that leaves right before it is saved.
/// `true`: the COMMIT had been sent.
fn saved_after_leaving(srv: &'static Server, ws: &str, sql: &str) -> Result<(), (Fail, bool)> {
    let ask = Ask { project: ws.to_string(), write: true, ..Default::default() };
    let (path, project) = crate::identity::resolve_caller(ws).expect("the workspace");
    let at = with_test_ops(srv, || login(&ask, &path, &project)).unwrap_or_else(|r| panic!("a login: {}", r.body));
    let gone = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let conn = Conn::open(&at.login, Duration::from_secs(20), gone.clone()).expect("a connection");
    let mut run = Run { ask: &ask, conn, limit: Duration::from_secs(20), started: Instant::now(), has_rules: false, room: MAX_BYTES, db: at.login.db.clone(), wrote: false };
    run.begin().expect("begin");
    run.one(&Stmt { sql: sql.to_string(), from: 0, at: 0, kind: Kind::Delete }).expect("it runs");
    gone.store(true, std::sync::atomic::Ordering::SeqCst);
    run.finish().map_err(|(f, at)| (f, at == Step::Saving))
}

struct Rig {
    srv: &'static Server,
    ws: String,
    fails: std::cell::RefCell<Vec<String>>,
}

/// One answer: `text` (stdout), `notes`, `exit`, and the error when refused.
struct Got {
    v: Value,
}

impl Got {
    fn text(&self) -> &str {
        self.v["text"].as_str().unwrap_or_else(|| panic!("not an answer: {}", self.v))
    }
    fn notes(&self) -> String {
        self.v["notes"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("\n")).unwrap_or_default()
    }
    /// The error as printed, its code and exit.
    fn error(&self) -> (String, String, i64) {
        let e = &self.v["error"];
        (e["text"].as_str().or(e["hint"].as_str()).unwrap_or_default().to_string(), e["code"].as_str().unwrap_or_default().to_string(), e["exit"].as_i64().unwrap_or(-1))
    }
    fn json(&self) -> Value {
        serde_json::from_str(self.text()).unwrap_or_else(|e| panic!("{e}: {}", self.text()))
    }
}

impl Rig {
    fn as_ws(&self, ws: &str, ask: Value) -> Got {
        Got { v: r_ask(self.srv, ws, ask) }
    }
    fn ask(&self, ask: Value) -> Got {
        self.as_ws(&self.ws, ask)
    }
    /// Sessions of a query still in the server, once they had 3 seconds to
    /// go.
    fn at_work(&self) -> String {
        let until = Instant::now() + Duration::from_secs(3);
        loop {
            let n = self.srv.su("postgres", "SELECT count(*) FROM pg_stat_activity WHERE application_name LIKE '% db query';")[0].clone();
            if n == "0" || Instant::now() > until {
                return n;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    /// `ask` on a thread of its own, for a client that leaves after `stay`.
    fn left(&self, ask: Value, stay: Duration) -> (Got, Duration) {
        let (who, srv, ws) = (Client::default(), self.srv, self.ws.as_str());
        std::thread::scope(|s| {
            let run = s.spawn(|| {
                let t = Instant::now();
                (Got { v: client::with(&who, || r_ask(srv, ws, ask)) }, t.elapsed())
            });
            std::thread::sleep(stay);
            who.leave();
            run.join().expect("the run")
        })
    }
    fn sql(&self, sql: &str) -> Got {
        self.ask(json!({ "sql": sql }))
    }
    fn check(&self, name: &str, ok: bool, detail: impl std::fmt::Debug) {
        check(name, ok, detail, &mut self.fails.borrow_mut());
    }
    /// It is refused: the code, the exit and words of the text.
    fn refused(&self, name: &str, ask: Value, code: &str, exit: i64, words: &[&str]) -> Got {
        let g = self.ask(ask);
        let e = g.error();
        self.check(name, e.1 == code && e.2 == exit && words.iter().all(|w| e.0.contains(w)), &g.v);
        g
    }
}

/// [`Rig::ask`] for another thread.
fn r_ask(srv: &'static Server, ws: &str, mut ask: Value) -> Value {
    ask["project"] = json!(ws);
    let r = with_test_ops(srv, || handle(ask.to_string().as_bytes()));
    serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("{e}: {}", r.body))
}

#[test]
#[ignore = "runs only with REALPG_DBQUERY=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_a_query_reads_changes_and_refuses() {
    assert_eq!(std::env::var("REALPG_DBQUERY").as_deref(), Ok("1"), "REALPG_DBQUERY=1 marks the throwaway job");
    // In the compute job's own range of ports, when it has one.
    let port = k2_core::test_env::job_port(PORT);
    let (srv, _stop) = Server::start(port, "dbq");
    let major = srv.major();
    // A node without LLVM fails a costly query's first run with JIT on.
    srv.su("postgres", "ALTER SYSTEM SET jit = off; SELECT pg_reload_conf();");
    let _home = k2_core::test_env::TempHome::new();
    let _g = crate::sql_server_test_lock();
    k2_core::db::init_for_tests();
    let _ = crate::host::ensure_standalone_test_vault();
    let tag = uuid::Uuid::new_v4().to_string()[..8].to_string();
    let (ws, other) = (format!("ws-dbq-{tag}"), format!("ws-dbq-{tag}-b"));
    // The COMMIT's drills: a workspace and a database of their own.
    let late = format!("ws-dbq-{tag}-c");
    {
        let h = k2_core::db::shared();
        let conn = h.lock();
        for t in ["sql_grants", "sql_server", "sql_clusters", "sql_databases"] {
            conn.execute(&format!("DELETE FROM {t}"), []).unwrap();
        }
        conn.execute("INSERT INTO sql_server (id, status, installed_major, listen, updated_at) VALUES (1, 'running', ?1, 'localhost', 1)", [major as i64]).unwrap();
        for w in [&ws, &other, &late] {
            let dir = std::env::temp_dir().join(format!("k2-{w}"));
            std::fs::create_dir_all(&dir).unwrap();
            conn.execute("INSERT INTO projects (id, name, path, handle) VALUES (?1, ?1, ?2, ?1)", rusqlite::params![w, dir.to_string_lossy()]).unwrap();
        }
    }
    let secrets = FileSecretStore::default();
    let made = crate::ops::create_database(srv, &secrets, &ws, 5, None, None).expect("create db");
    {
        // This major's main cluster on record at this server's port: a query
        // connects over TCP to the port on record for the database.
        let h = k2_core::db::shared();
        let conn = h.lock();
        let mut cl = crate::cluster::Cluster::layout(major, port, "created");
        cl.state = "online".into();
        crate::cluster::record_in(&conn, &cl, true).unwrap();
    }
    let db = made["name"].as_str().expect("name").to_string();
    let r = Rig { srv, ws: ws.clone(), fails: Default::default() };
    let (mig, agent) = (format!("{db}_migrator"), format!("{db}_agent"));
    // The App's tables, as `k2 db migrate` leaves them.
    srv.script(
        &mig,
        &db,
        "CREATE TABLE orders (id bigserial PRIMARY KEY, status text, total numeric(12,2), meta jsonb, tags text[], at timestamptz DEFAULT '2026-01-02 03:04:05+00');\n\
         INSERT INTO orders (status, total, meta, tags) SELECT 'open', n + 0.50, '{\"n\": 1}', ARRAY['a', 'b,c'] FROM generate_series(1, 500) n;\n\
         CREATE TABLE customers (id int PRIMARY KEY, email text); INSERT INTO customers VALUES (1, 'alice@example.com'), (2, 'bob@example.com'), (3, NULL);\n\
         ALTER TABLE customers ENABLE ROW LEVEL SECURITY; CREATE POLICY two ON customers USING (id <= 2);\n\
         CREATE TABLE closed (id int); INSERT INTO closed VALUES (1); ALTER TABLE closed ENABLE ROW LEVEL SECURITY;\n\
         CREATE VIEW all_customers AS SELECT * FROM customers;\n\
         CREATE VIEW my_customers WITH (security_invoker = true) AS SELECT * FROM customers;\n\
         CREATE TABLE secret (id int); REVOKE ALL ON secret FROM PUBLIC;\n\
         CREATE TABLE parent (id int PRIMARY KEY); CREATE TABLE child (id int REFERENCES parent (id) DEFERRABLE INITIALLY DEFERRED);\n\
         CREATE PROCEDURE saves() LANGUAGE plpgsql AS $$ BEGIN COMMIT; DELETE FROM orders; END $$;\n\
         CREATE FUNCTION seen() RETURNS bigint LANGUAGE sql AS 'SELECT count(*) FROM customers';\n\
         CREATE FUNCTION says(t text) RETURNS text LANGUAGE plpgsql AS $$ BEGIN RAISE NOTICE 'I say %', t; RETURN t; END $$;\n\
         CREATE FUNCTION plan_writes() RETURNS int LANGUAGE plpgsql AS $$ BEGIN UPDATE orders SET status = 'planned' WHERE id = 1; RETURN 1; END $$;\n\
         CREATE FUNCTION plan_folds(n int) RETURNS int LANGUAGE plpgsql IMMUTABLE AS $$ BEGIN RETURN plan_writes() + n; END $$;",
    )
    .expect("the App's tables");
    srv.su(&db, &format!("REVOKE ALL ON secret FROM \"{agent}\"; CREATE TABLE ours (id int); REVOKE ALL ON ours FROM PUBLIC;"));

    // ── reading ──
    let g = r.sql("SELECT id, status, total FROM orders ORDER BY id LIMIT 2");
    r.check("a table", g.text() == " id | status | total\n----+--------+-------\n  1 | open   |  1.50\n  2 | open   |  2.50\n(2 rows)\n" && g.notes().is_empty(), &g.v);
    let g = r.sql("SELECT current_user::text AS u, current_setting('transaction_read_only') AS ro, current_database()::text AS d");
    r.check("as the login db run gives, read only", g.text().contains(&format!("{agent} | on | {db}")), &g.v);
    let g = r.ask(json!({ "sql": "SELECT id, total, meta, tags, at, NULL AS none, true AS yes, id FROM orders ORDER BY id LIMIT 1", "format": "json" }));
    let v = g.json();
    r.check(
        "json: typed, in order, a repeated name numbered",
        v["rows"] == json!([{ "id": 1, "total": 1.5, "meta": { "n": 1 }, "tags": ["a", "b,c"], "at": v["rows"][0]["at"], "none": null, "yes": true, "id_2": 1 }])
            && v["columns"][1] == json!({ "name": "total", "type": "numeric(12,2)" })
            && v["columns"][3]["type"] == "text[]"
            && v["columns"].as_array().is_some_and(|c| c.len() == 8)
            && (v["rowCount"].as_i64(), v["more"].as_bool(), v["database"].as_str()) == (Some(1), Some(false), Some(db.as_str()))
            && g.text().contains("\"total\":1.50")
            && v["rows"][0]["at"].as_str().is_some_and(|t| t.starts_with("2026-01-02 ")),
        g.text(),
    );
    let g = r.sql("SELECT * FROM orders WHERE false");
    r.check("no rows is an answer", g.text().ends_with("(0 rows)\n") && g.v["exit"] == 0, &g.v);

    // ── values ──
    let nasty = "x'); DROP TABLE orders; --";
    let g = r.ask(json!({ "sql": "SELECT $1 AS a, $2::int + 1 AS b, $3::text IS NULL AS c, id FROM orders WHERE id = $4", "params": [nasty, "41", null, "7"], "format": "json" }));
    r.check("values are bound, never SQL", g.json()["rows"] == json!([{ "a": nasty, "b": 42, "c": true, "id": 7 }]), &g.v);
    let g = r.ask(json!({ "sql": "SELECT count(*) FROM orders WHERE id = ANY($1::int[]) AND status = $2", "params": ["{1,2,3}", "open"], "format": "json" }));
    r.check("a list as a value", g.json()["rows"][0]["count"] == 3, &g.v);
    r.refused("too few values", json!({ "sql": "SELECT $1::int, $2::int", "params": ["1"] }), "usage", 2, &["asks for 2 values ($1 to $2), and 1 value came"]);
    r.refused("the shell ate $1", json!({ "sql": "SELECT * FROM orders WHERE id = ", "params": ["1"] }), "sql_error", 1, &["no $1", "single quotes"]);
    r.refused("the shell ate $1, and the rest still reads", json!({ "sql": "SELECT 1", "params": ["1"] }), "usage", 2, &["has no $1", "single quotes"]);
    r.refused("a value of the wrong type", json!({ "sql": "SELECT * FROM orders WHERE id = $1", "params": ["abc"] }), "sql_error", 1, &["invalid input syntax for type bigint: \"abc\""]);

    // ── limits ──
    let g = r.sql("SELECT id FROM orders ORDER BY id");
    r.check("a cut table says how to get more", g.text().ends_with("(200 rows shown, there are more: --limit 1000)\n"), g.text().lines().last());
    let g = r.ask(json!({ "sql": "SELECT id FROM orders", "limit": 500, "format": "json" }));
    r.check("exactly the limit is not cut", (g.json()["rowCount"].as_i64(), g.json()["more"].as_bool()) == (Some(500), Some(false)), g.text().len());
    let g = r.ask(json!({ "sql": "SELECT id FROM orders", "format": "json" }));
    r.check("json: the default limit, and why it stopped", (g.json()["rowCount"].as_i64(), g.json()["more"].as_bool(), g.json()["moreReason"].as_str()) == (Some(200), Some(true), Some("limit")), g.text().len());
    let g = r.ask(json!({ "sql": "SELECT id FROM orders ORDER BY id", "format": "csv" }));
    r.check("csv prints every row", g.text().lines().count() == 501 && g.v["exit"] == 0 && g.notes().is_empty(), g.notes());
    let g = r.ask(json!({ "sql": "SELECT id FROM orders", "format": "csv", "limit": 10 }));
    r.check("csv with --limit", g.text().lines().count() == 11 && g.v["exit"] == 0 && g.notes().contains("there are more"), g.notes());
    let g = r.ask(json!({ "sql": "SELECT n FROM generate_series(1, 100001) n", "format": "csv" }));
    r.check("csv that can't be whole fails", g.text().lines().count() == MAX_ROWS + 1 && g.v["exit"] == 1 && g.notes().contains("NOT COMPLETE"), g.notes());
    let g = r.ask(json!({ "sql": "SELECT n, repeat('x', 1000000) AS big FROM generate_series(1, 1000) n", "format": "json", "limit": 1000 }));
    let v = g.json();
    r.check("an answer stops at its size", v["moreReason"] == "size" && v["rowCount"].as_i64().is_some_and(|n| (10..=16).contains(&n)), (&v["rowCount"], &v["moreReason"]));
    let g = r.ask(json!({ "sql": "SELECT n, repeat(chr(1), 1000000) AS big FROM generate_series(1, 1000) n", "format": "json", "limit": 1000 }));
    r.check("the size is of what is printed", g.json()["moreReason"] == "size" && g.text().len() <= MAX_BYTES + 1000, g.text().len());
    let g = r.sql("SELECT ARRAY['(1,2),(3,4)'::box, '(5,6),(7,8)'::box] AS b");
    let j = r.ask(json!({ "sql": "SELECT ARRAY['(1,2),(3,4)'::box, '(5,6),(7,8)'::box] AS b", "format": "json" }));
    r.check("a list with another mark between its values is its text", j.json()["rows"][0]["b"] == "{(3,4),(1,2);(7,8),(5,6)}", (&g.v, &j.v));
    let g = r.ask(json!({ "sql": "SELECT * FROM orders WHERE status = E'\\x1b[31mred'", "explain": true }));
    r.check("a plan can't steer a terminal", g.text().contains("red") && !g.text().contains('\u{1b}'), g.text());
    let g = r.ask(json!({ "sql": "SELECT n, repeat('x', 1000000) AS big FROM generate_series(1, 1000) n", "format": "csv" }));
    r.check("csv cut by size fails too", g.v["exit"] == 1 && g.notes().contains("16 MB"), g.notes());
    r.refused("one row past the size", json!({ "sql": "SELECT repeat('x', 17000000)" }), "too_big", 1, &["one row alone is over 16 MB", "Nothing was changed"]);
    let t = Instant::now();
    r.refused("a value far past it isn't read whole", json!({ "sql": "SELECT repeat('x', 900000000)" }), "too_big", 1, &["one row alone is over 16 MB"]);
    r.check("and the server is told to stop", t.elapsed().as_secs() < 15 && r.at_work() == "0", (t.elapsed(), r.at_work()));
    let big = "SELECT repeat('x', 1000000) AS big FROM generate_series(1, 12);";
    let g = r.ask(json!({ "sql": big.repeat(3), "file": true, "format": "json" }));
    let v = g.json();
    let kept: i64 = v["results"].as_array().map(|a| a.iter().filter_map(|x| x["rowCount"].as_i64()).sum()).unwrap_or(-1);
    r.check("the size is for a file's results together, and each cut one says so", kept <= 16 && v["results"][2]["more"] == true && v["results"][2]["moreReason"] == "size", kept);
    let g = r.sql("DO $$ BEGIN RAISE NOTICE '%', E'a\\x1b[31mred'; END $$");
    r.check("a notice can't steer a terminal", g.notes() == "NOTICE: a[31mred", g.notes());

    // ── time ──
    let t = Instant::now();
    r.refused("a slow statement is stopped", json!({ "sql": "SELECT pg_sleep(20)", "timeout": 1 }), "timeout", 1, &["stopped after 1 second", "Nothing was changed"]);
    r.check("and soon", t.elapsed().as_secs() < 5, t.elapsed());
    let left = srv.su(&db, "SELECT count(*) FROM pg_stat_activity WHERE query LIKE '%pg_sleep(20)%' AND state = 'active' AND pid <> pg_backend_pid();");
    r.check("nothing goes on running", left == ["0"], &left);
    r.refused("a file's time is for all of it", json!({ "sql": "SELECT pg_sleep(0.7); SELECT pg_sleep(0.7); SELECT pg_sleep(0.7)", "file": true, "timeout": 1 }), "timeout", 1, &["stopped after"]);

    // ── only reading ──
    let status = || srv.su(&db, "SELECT count(*) FILTER (WHERE status = 'open') || '/' || count(*) FROM orders;")[0].clone();
    for sql in [
        "UPDATE orders SET status = 'x'",
        "DELETE FROM orders",
        "INSERT INTO orders (status) VALUES ('x')",
        "WITH d AS (DELETE FROM orders RETURNING id) SELECT count(*) FROM d",
        "SELECT nextval('orders_id_seq')",
        "EXPLAIN ANALYZE DELETE FROM orders",
        "DO $$ BEGIN DELETE FROM orders; END $$",
    ] {
        let g = r.refused(sql, json!({ "sql": sql }), "needs_write", 2, &["this would change data", "add --write", "Nothing was changed."]);
        r.check("it doesn't look like PostgreSQL's refusal", !g.error().0.contains("read-only transaction"), g.error().0);
    }
    for sql in ["SET TRANSACTION READ WRITE; DELETE FROM orders", "SET transaction_read_only = off; DELETE FROM orders", "SET SESSION CHARACTERISTICS AS TRANSACTION READ WRITE; DELETE FROM orders"] {
        let g = r.ask(json!({ "sql": sql, "file": true }));
        r.check(&format!("{sql}: still only reads"), g.v["ok"] == false, &g.v);
    }
    r.check("nothing changed", status() == "500/500", status());
    let g = r.ask(json!({ "sql": "UPDATE orders SET status = 'x'", "explain": true }));
    r.check("a change's plan needs no --write, and nothing runs", g.text().contains("Update on") && status() == "500/500", &g.v);
    r.refused("--analyze of a change does", json!({ "sql": "UPDATE orders SET status = 'x'", "analyze": true }), "needs_write", 2, &["add --write"]);
    let g = r.ask(json!({ "sql": "SELECT count(*) FROM orders WHERE id < $1", "params": ["9"], "analyze": true }));
    r.check("--analyze runs it, with values", g.text().contains("actual time="), &g.v);
    let g = r.ask(json!({ "sql": "SELECT count(*) FROM orders", "explain": true, "format": "json" }));
    r.check("a plan in json", g.json()["plan"].as_str().is_some_and(|p| p.contains("Aggregate")) && g.json()["ran"] == false, &g.v);

    // ── the ways out of reading only ──
    let still = |what: &str| r.check(&format!("{what}: nothing changed"), status() == "500/500" && srv.su(&db, "SELECT count(*) FROM parent;") == ["0"], status());
    for (sql, word) in [
        ("COMMIT", "take COMMIT out"),
        ("END", "take END out"),
        ("ROLLBACK", "take ROLLBACK out"),
        ("SELECT 1; COMMIT; DELETE FROM orders", "take COMMIT out"),
        ("COMMIT AND CHAIN; DELETE FROM orders", "take COMMIT out"),
        ("ROLLBACK; BEGIN READ WRITE; DELETE FROM orders; COMMIT", "take ROLLBACK out"),
        ("START TRANSACTION READ WRITE", "take START out"),
        ("PREPARE TRANSACTION 'x'", "take PREPARE out"),
    ] {
        r.refused(sql, json!({ "sql": sql, "file": true }), "usage", -1, &[word]);
        r.refused(&format!("{sql}, with --write"), json!({ "sql": sql, "file": true, "write": true }), "usage", -1, &[word]);
    }
    r.refused("several statements in one string", json!({ "sql": "SELECT 1; DELETE FROM orders" }), "usage", -1, &["that is 2 statements"]);
    for sql in ["DO $$ BEGIN COMMIT; DELETE FROM orders; END $$", "DO $$ BEGIN ROLLBACK; DELETE FROM orders; END $$", "CALL saves()"] {
        let g = r.sql(sql);
        r.check(&format!("{sql}: no transaction of its own"), g.v["ok"] == false && g.error().0.contains("invalid transaction termination"), &g.v);
        still(sql);
    }
    for sql in [
        "SELECT set_config('transaction_read_only', 'off', false); DELETE FROM orders",
        "SELECT set_config('transaction_read_only', 'off', true); DELETE FROM orders",
        "SET LOCAL transaction_read_only = off; DELETE FROM orders",
        "SET default_transaction_read_only = off; DELETE FROM orders",
        "SAVEPOINT s; SET TRANSACTION READ WRITE; DELETE FROM orders",
        "SAVEPOINT s; ROLLBACK TO s; SET TRANSACTION READ WRITE; DELETE FROM orders",
        "SET SESSION AUTHORIZATION postgres; DELETE FROM orders",
        "SET SESSION AUTHORIZATION DEFAULT; DELETE FROM orders",
        "RESET ROLE; DELETE FROM orders",
        "RESET ALL; DELETE FROM orders",
        "DISCARD ALL; DELETE FROM orders",
        "DELETE FROM orders; SELECT 1 /* COMMIT */",
    ] {
        let g = r.ask(json!({ "sql": sql, "file": true }));
        r.check(&format!("{sql}: refused"), g.v["ok"] == false, &g.v);
        still(sql);
    }
    // Past the SQL's reader: Postgres holds the transaction by itself.
    let e = unread(srv, &ws, &["SELECT 1; DELETE FROM orders"], true);
    r.check("two statements are never one message", matches!(&e, Err((Fail::Pg(p), _)) if p.code == "42601"), &e);
    let e = unread(srv, &ws, &["SET TRANSACTION READ WRITE", "DELETE FROM orders"], false);
    r.check("the mode is settled before the SQL", matches!(&e, Err((Fail::Pg(p), _)) if p.code == "25001" || p.code == "25006"), &e);
    for sql in [["COMMIT", "DELETE FROM orders"], ["ROLLBACK", "DELETE FROM orders"]] {
        for write in [false, true] {
            let e = unread(srv, &ws, &sql, write);
            r.check(&format!("{sql:?}, write {write}: a transaction that ended stops the run"), matches!(&e, Err((Fail::Ended, _))), &e);
        }
    }
    still("past the reader");
    // A client that leaves once all of its SQL has run.
    let e = saved_after_leaving(srv, &ws, "DELETE FROM orders");
    r.check("nothing is sent to be saved for a client that left", matches!(&e, Err((Fail::Gone, false))), &e);
    still("a client that left before the COMMIT");

    // ── comments in comments ──
    let g = r.ask(json!({ "sql": "DELETE FROM orders;\n/* /* */ COMMIT AND CHAIN; -- */ SELECT 1 AS one", "file": true, "write": true, "dryRun": true, "format": "json" }));
    r.check("a COMMIT in a comment stays in it", g.v["ok"] == true && g.json()["results"][1]["rows"] == json!([{ "one": 1 }]), &g.v);
    still("a dry run with a COMMIT in a comment");
    let g = r.ask(json!({ "sql": "/* /* */ DELETE FROM orders; -- */ SELECT 1 AS one", "write": true, "format": "json" }));
    r.check("a DELETE in a comment stays in it", g.v["ok"] == true && g.json()["rows"] == json!([{ "one": 1 }]), &g.v);
    still("a change with a DELETE in a comment");
    let g = r.ask(json!({ "sql": "/* /* */ SELECT * FROM customers; -- */ SET application_name = 'x'", "format": "json" }));
    r.check("a SELECT in a comment reads nothing", g.v["ok"] == true && g.json()["command"] == "SET" && g.json()["rowCount"] == 0, &g.v);
    let g = r.ask(json!({ "sql": "/* a /* b */ c */ SELECT 1 AS one", "format": "json" }));
    r.check("a comment in a comment", g.v["ok"] == true && g.json()["rows"] == json!([{ "one": 1 }]), &g.v);
    let g = r.ask(json!({ "sql": "-- note\rSELECT count(*) FROM customers", "format": "json" }));
    r.check("a comment ends at a carriage return, and the rules are said", g.v["ok"] == true && g.json()["rowSecurity"] == json!(["customers"]), &g.v);
    // Should the reader and the server ever differ.
    for (sql, write) in [("COMMIT AND CHAIN", true), ("COMMIT AND CHAIN", false), ("ROLLBACK AND CHAIN", true)] {
        let e = unread(srv, &ws, &["DELETE FROM parent WHERE false", sql][usize::from(!write)..], write);
        r.check(&format!("{sql}, write {write}: a transaction that ended stops the run, also when a new one began"), matches!(&e, Err((Fail::Ended, _))), &e);
    }

    // ── the login ──
    for sql in [
        "SET SESSION AUTHORIZATION postgres".to_string(),
        format!("SET SESSION AUTHORIZATION \"{mig}\""),
        "SET ROLE postgres".to_string(),
        format!("SET ROLE \"{mig}\""),
    ] {
        let g = r.ask(json!({ "sql": sql, "write": true }));
        r.check(&format!("{sql}: denied"), g.error().0.contains("permission denied to set"), &g.v);
    }
    let g = r.ask(json!({ "sql": "RESET ROLE; RESET SESSION AUTHORIZATION; SELECT current_user::text AS c, session_user::text AS s", "file": true, "format": "json" }));
    r.check("a reset leads back to the same login", g.json()["results"][2]["rows"] == json!([{ "c": agent, "s": agent }]), &g.v);
    let said = with_test_ops(srv, || crate::ops::dsn_for_db(srv, &secrets, &ws, 5, &db)).expect("dsn")["dsn"].as_str().unwrap_or_default().to_string();
    r.check("it is the login db run gives", said.contains(&format!("//{agent}:")), "another login");

    // ── a client that goes away ──
    let (g, took) = r.left(json!({ "sql": "SELECT pg_sleep(30)", "timeout": 60 }), Duration::from_millis(700));
    r.check("a client that leaves stops its statement", g.error().1 == "client_gone" && took < Duration::from_secs(5), (&g.v, took));
    r.check("and nothing goes on in the server", r.at_work() == "0", r.at_work());
    let (g, _) = r.left(json!({ "sql": "DELETE FROM orders; SELECT pg_sleep(30)", "file": true, "write": true, "timeout": 60 }), Duration::from_millis(700));
    r.check("a change it left is not saved", g.error().1 == "client_gone", &g.v);
    still("a client that left");
    let who = Client::default();
    who.leave();
    let g = client::with(&who, || r.ask(json!({ "sql": "DELETE FROM orders", "write": true })));
    r.check("one that left before the end saves nothing", g.error().1 == "client_gone" && !who.saved(), &g.v);
    still("one that left before the end");
    let who = Client::default();
    let g = client::with(&who, || r.ask(json!({ "sql": "UPDATE orders SET status = 'open' WHERE id = 1", "write": true, "dryRun": true })));
    r.check("a dry run is no change", g.v["ok"] == true && !who.saved(), &g.v);
    let g = client::with(&who, || r.ask(json!({ "sql": "DELETE FROM orders", "write": true, "explain": true })));
    r.check("a plan is no change", g.v["ok"] == true && !who.saved(), &g.v);
    let g = client::with(&who, || r.ask(json!({ "sql": "SELECT 1" })));
    r.check("reading is no change", g.v["ok"] == true && !who.saved(), &g.v);
    let g = client::with(&who, || r.ask(json!({ "sql": "SELECT 1", "write": true })));
    r.check("reading with --write is no change", g.v["ok"] == true && !who.saved(), &g.v);
    let cte = Client::default();
    let g = client::with(&cte, || r.ask(json!({ "sql": "WITH d AS (UPDATE orders SET status = status WHERE id = 1 RETURNING id) SELECT count(*) AS n FROM d", "write": true })));
    r.check("a change inside a SELECT is one", g.v["ok"] == true && cte.saved(), &g.v);
    let g = client::with(&who, || r.ask(json!({ "sql": "UPDATE orders SET status = 'open' WHERE id = 1", "write": true })));
    r.check("a saved change is one", g.v["ok"] == true && who.saved(), &g.v);

    // ── a plan, and what its planning writes ──
    let (path, project) = crate::identity::resolve_caller(&ws).expect("the workspace");
    let at = with_test_ops(srv, || login(&Ask { project: ws.clone(), write: true, ..Default::default() }, &path, &project)).unwrap_or_else(|r| panic!("a login: {}", r.body));
    let mut own = Conn::open(&at.login, Duration::from_secs(20), Default::default()).expect("a connection");
    own.simple("BEGIN").expect("begin");
    own.simple("EXPLAIN SELECT plan_folds(1)").expect("the plan");
    let planned = own.ask("SELECT status FROM orders WHERE id = 1", &[]).expect("read");
    own.simple("ROLLBACK").expect("rollback");
    own.close();
    r.check("planning SELECT plan_folds(1) changes a row", planned == [[Some("planned".to_string())]], &planned);
    let who = Client::default();
    let g = client::with(&who, || r.ask(json!({ "sql": "SELECT plan_folds(1)", "write": true, "explain": true })));
    r.check("a plan keeps nothing, not even what its planning wrote", g.v["ok"] == true && !who.saved() && status() == "500/500", (&g.v, status()));
    let g = r.ask(json!({ "sql": "SELECT plan_folds(1)", "explain": true }));
    r.check("a plan without --write only reads, its planning too", g.v["ok"] == false && status() == "500/500", (&g.v, status()));
    let g = client::with(&who, || r.ask(json!({ "sql": "SELECT count(*) FROM orders", "analyze": true })));
    r.check("--analyze of a read is no change", g.v["ok"] == true && !who.saved(), &g.v);
    let g = client::with(&who, || r.ask(json!({ "sql": "UPDATE orders SET status = 'x' WHERE id = 1", "write": true, "dryRun": true, "analyze": true })));
    r.check("--analyze of a dry run is no change", g.v["ok"] == true && !who.saved() && status() == "500/500", (&g.v, status()));
    let ran = Client::default();
    let g = client::with(&ran, || r.ask(json!({ "sql": "UPDATE orders SET status = 'open' WHERE id = 1", "write": true, "analyze": true })));
    r.check("--analyze with --write runs it and saves it: a change", g.v["ok"] == true && ran.saved() && !ran.maybe_saved(), &g.v);

    // ── once the COMMIT is sent ──
    // In a database of its own: a check at the end that waits is a table no
    // migration here takes, and nothing else depends on what is left.
    let late_db = crate::ops::create_database(srv, &secrets, &late, 5, None, None).expect("create db")["name"].as_str().expect("name").to_string();
    srv.script(
        &format!("{late_db}_migrator"),
        &late_db,
        "CREATE TABLE orders (id int PRIMARY KEY, status text); INSERT INTO orders VALUES (1, 'open'), (2, 'open');\n\
         CREATE TABLE parent (id int PRIMARY KEY); CREATE TABLE child (id int REFERENCES parent (id) DEFERRABLE INITIALLY DEFERRED);\n\
         CREATE TABLE waits (id int);\n\
         CREATE FUNCTION waits_for_lock() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN PERFORM pg_advisory_xact_lock(4242); RETURN NULL; END $$;\n\
         CREATE CONSTRAINT TRIGGER waits AFTER INSERT ON waits DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION waits_for_lock();",
    )
    .expect("the COMMIT's tables");
    let ask_late = |ask: Value| r.as_ws(&late, ask);
    // Whoever left, it goes to its end, and what it saved is the agent's.
    let who = Client::default();
    let w = who.clone();
    crate::db_query::wire::after_commit_sent(move || w.leave());
    let g = client::with(&who, || ask_late(json!({ "sql": "UPDATE orders SET status = 'kept' WHERE id = 2", "write": true })));
    let kept = srv.su(&late_db, "SELECT status FROM orders WHERE id = 2;");
    r.check("a COMMIT that is sent goes to its end, whoever left", g.v["ok"] == true && who.saved() && !who.maybe_saved() && kept == ["kept"], (&g.v, &kept));
    // One that Postgres refuses saved nothing.
    let who = Client::default();
    let w = who.clone();
    crate::db_query::wire::after_commit_sent(move || w.leave());
    let g = client::with(&who, || ask_late(json!({ "sql": "INSERT INTO child VALUES (7)", "write": true })));
    let n = srv.su(&late_db, "SELECT count(*) FROM child;");
    r.check("a COMMIT refused, whoever left: not saved, and not as if it might be", g.error().1 == "sql_error" && !who.saved() && !who.maybe_saved() && n == ["0"], (&g.v, &n));
    // A session that ends while its COMMIT waits (a check at the end holds
    // it): nobody knows what was saved, and the list says so. The one it
    // ends is the run's, the only one that has written.
    let (path, project) = crate::identity::resolve_caller(&late).expect("the workspace");
    let at = with_test_ops(srv, || login(&Ask { project: late.clone(), write: true, ..Default::default() }, &path, &project)).unwrap_or_else(|r| panic!("a login: {}", r.body));
    for gone in [false, true] {
        let mut lock = Conn::open(&at.login, Duration::from_secs(60), Default::default()).expect("a connection");
        let mine = lock.ask("SELECT pg_backend_pid()::text", &[]).expect("pid")[0][0].clone().expect("a pid");
        lock.simple("SELECT pg_advisory_lock(4242)").expect("the lock");
        let who = Client::default();
        let (w, ended) = (who.clone(), std::rc::Rc::new(std::cell::RefCell::new(Vec::new())));
        let (e, d) = (ended.clone(), late_db.clone());
        crate::db_query::wire::after_commit_sent(move || {
            if gone {
                w.leave();
            }
            *e.borrow_mut() = srv.su("postgres", &format!("SELECT count(pg_terminate_backend(pid)) FROM pg_stat_activity WHERE datname = '{d}' AND application_name LIKE '% db query' AND backend_xid IS NOT NULL AND pid <> {mine};"));
        });
        let g = client::with(&who, || ask_late(json!({ "sql": "INSERT INTO waits VALUES (1)", "write": true })));
        lock.close();
        let n = srv.su(&late_db, "SELECT count(*) FROM waits;");
        r.check(
            &format!("a session that ended after its COMMIT was sent, gone {gone}: may be saved, and listed so"),
            *ended.borrow() == ["1"] && g.error().1 == "outcome_unknown" && g.error().0.contains("may be saved or not") && !who.saved() && who.maybe_saved() && n == ["0"],
            (&g.v, &ended, &n),
        );
    }
    still("once the COMMIT is sent");

    // ── several at once ──
    std::thread::scope(|s| {
        let slow = s.spawn(|| r_ask(srv, &ws, json!({ "sql": "SELECT pg_sleep(4)", "timeout": 20 })));
        std::thread::sleep(Duration::from_millis(500));
        let t = Instant::now();
        let g = r.sql("SELECT 1 AS n");
        r.check("a slow one holds up no other", g.v["ok"] == true && t.elapsed() < Duration::from_secs(3), (&g.v, t.elapsed()));
        r.check("and ends well itself", slow.join().expect("the slow one")["ok"] == true, "");
    });
    let places: Vec<_> = (0..4).map(|_| slots::take(&ws).expect("a place")).collect();
    r.refused("a workspace's fifth waits for one to end", json!({ "sql": "SELECT 1" }), "busy", -1, &["4 queries of this workspace"]);
    drop(places);
    r.check("and goes when one has", r.sql("SELECT 1").v["ok"] == true, "");

    // ── while the database is held ──
    let refused_and_free = |what: &str, code: &str, words: &[&str]| {
        for write in [false, true] {
            r.refused(&format!("{what}, write {write}"), json!({ "sql": "SELECT 1", "write": write }), code, if code == "db_closed" { 1 } else { -1 }, words);
        }
    };
    crate::pgmove::maint::set_maintenance(&ws, &db, true);
    refused_and_free("a move", "not_ready", &["is moving to another Postgres major"]);
    crate::pgmove::maint::set_maintenance(&ws, &db, false);
    let removal = crate::host::removal_double::set(Some("people are being removed"), |_| ());
    refused_and_free("a removal of people", "removal_running", &["people are being removed"]);
    drop(removal);
    // One that begins while a change is under way: stopped, nothing saved,
    // while the statement waits (the second question) and before the COMMIT.
    for (what, sql) in [("while it runs", "DELETE FROM orders; SELECT pg_sleep(3)"), ("before it is saved", "DELETE FROM orders")] {
        let removal = crate::host::removal_double::from_call(2, "people are being removed");
        let t = Instant::now();
        let g = r.ask(json!({ "sql": sql, "file": true, "write": true }));
        drop(removal);
        r.check(&format!("a removal that begins {what}: refused"), g.error().1 == "removal_running" && g.error().0.contains("Nothing was changed") && t.elapsed() < Duration::from_secs(3), (&g.v, t.elapsed()));
        still(&format!("a removal that begins {what}"));
    }
    r.check("and goes when it is over", r.sql("SELECT 1").v["ok"] == true, "");
    srv.su("postgres", &format!("ALTER DATABASE \"{db}\" ALLOW_CONNECTIONS false;"));
    refused_and_free("a database closed to every login", "db_closed", &["takes no connections right now", "Try again when it is done"]);
    srv.su("postgres", &format!("ALTER DATABASE \"{db}\" ALLOW_CONNECTIONS true; ALTER DATABASE \"{db}\" CONNECTION LIMIT 0;"));
    refused_and_free("a database that is the superuser's alone", "db_closed", &["takes no connections right now"]);
    srv.su("postgres", &format!("ALTER DATABASE \"{db}\" CONNECTION LIMIT -1;"));
    srv.su("postgres", &format!("ALTER DATABASE \"{db}\" RENAME TO kept_copy;"));
    refused_and_free("a copy left behind under another name", "db_closed", &["does not exist", "Try again when it is done"]);
    srv.su("postgres", &format!("ALTER DATABASE kept_copy RENAME TO \"{db}\";"));
    // What a restore and a switch do first, and what a move and a way back do.
    for (what, shut, open) in [("a switch", "ALLOW_CONNECTIONS false", "ALLOW_CONNECTIONS true"), ("a way back", "CONNECTION LIMIT 0", "CONNECTION LIMIT -1")] {
        std::thread::scope(|s| {
            let run = s.spawn(|| r_ask(srv, &ws, json!({ "sql": "DELETE FROM orders; SELECT pg_sleep(20)", "file": true, "write": true })));
            std::thread::sleep(Duration::from_millis(1200));
            srv.su("postgres", &format!("ALTER DATABASE \"{db}\" {shut}; SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = '{db}' AND pid <> pg_backend_pid();"));
            let v = run.join().expect("the run");
            r.check(&format!("{what}: one at work when it closes ends, and says so"), v["error"]["code"] == "db_closed" && v["error"]["text"].as_str().is_some_and(|t| t.contains("Nothing was changed")), &v);
            srv.su("postgres", &format!("ALTER DATABASE \"{db}\" {open};"));
        });
        still(what);
    }
    still("a database that closed");
    r.check("open again", r.sql("SELECT 1").v["ok"] == true, "");

    // ── changing ──
    let g = r.ask(json!({ "sql": "UPDATE orders SET status = $1 WHERE id = $2", "params": ["paid", "42"], "write": true }));
    r.check("a change", g.text() == "UPDATE, 1 row\n" && status() == "499/500", &g.v);
    let g = r.ask(json!({ "sql": "UPDATE orders SET status = 'sent' WHERE id <= 300 RETURNING id", "write": true, "limit": 5, "format": "json" }));
    r.check("--limit cuts what is printed, never what is changed", (g.json()["rowCount"].as_i64(), g.json()["changed"].as_i64(), g.json()["command"].as_str()) == (Some(5), Some(300), Some("UPDATE")) && status() == "200/500", &g.v);
    let g = r.ask(json!({ "sql": "DELETE FROM orders RETURNING id", "write": true, "dryRun": true, "limit": 1 }));
    r.check("a dry run shows it and takes it back", g.text().contains("DELETE, 500 rows (dry run: not saved)") && g.notes().contains("nothing was saved") && status() == "200/500", &g.v);
    let g = r.ask(json!({ "sql": "INSERT INTO child VALUES (99)", "write": true, "dryRun": true }));
    r.check("a dry run finds what saving would", g.error().0.contains("foreign key") && g.error().0.contains("checked this at the end"), &g.v);
    let g = r.ask(json!({ "sql": "INSERT INTO child VALUES (99)", "write": true }));
    r.check("a check at the end changes nothing", g.error().1 == "sql_error" && srv.su(&db, "SELECT count(*) FROM child;") == ["0"], &g.v);
    let g = r.ask(json!({ "sql": "SELECT says('hi')" }));
    r.check("what the SQL says is a note", g.notes() == "NOTICE: I say hi", g.notes());

    // ── files ──
    let g = r.ask(json!({ "sql": "INSERT INTO parent VALUES (1), (2);\nSELECT count(*) FROM parent;\nUPDATE parent SET id = 3 WHERE id = 1;\n", "file": true, "write": true }));
    r.check("a file's results in turn", g.text() == "INSERT, 2 rows\n\n count\n-------\n     2\n(1 row)\n\nUPDATE, 1 row\n", &g.v);
    let g = r.refused("a file that fails changes nothing, and says where", json!({ "sql": "INSERT INTO parent VALUES (10);\n\nSELECT nope\nFROM parent;", "file": true, "write": true }), "sql_error", 1, &["column \"nope\" does not exist", "Statement 2 of 2, line 3, character 8", "none of the file's statements counts"]);
    r.check("the statement's number in json", g.v["error"]["statement"] == 2 && g.v["error"]["line"] == 3, &g.v);
    r.check("nothing of it stayed", srv.su(&db, "SELECT count(*) FROM parent WHERE id = 10;") == ["0"], "");
    r.refused("COMMIT names its line", json!({ "sql": "INSERT INTO parent VALUES (11);\nCOMMIT;", "file": true, "write": true }), "usage", -1, &["line 2: take COMMIT out"]);
    let g = r.ask(json!({ "sql": "SELECT 1 AS a", "file": true, "format": "json" }));
    r.check("a file's json is always results", g.json()["results"][0]["rows"] == json!([{ "a": 1 }]), &g.v);

    // ── access rules ──
    let rules = |sql: &str| {
        let g = r.ask(json!({ "sql": sql, "format": "json" }));
        g.json().get("rowSecurity").cloned().unwrap_or(Value::Null)
    };
    let g = r.sql("SELECT count(*) FROM customers");
    r.check("rules: the count is of the rows they allow, and it says so", g.text().contains("     2\n") && g.notes() == "customers has access rules: you see the rows they allow.", &g.v);
    r.check("rules: in json", rules("SELECT count(*) FROM customers") == json!(["customers"]), "");
    r.check("rules: a table with no policy at all (PostgreSQL's plan doesn't even name it)", rules("SELECT * FROM closed") == json!(["closed"]), "");
    r.check("rules: both", rules("SELECT * FROM customers c JOIN closed USING (id)") == json!(["closed", "customers"]), "");
    r.check("rules: in a subquery", rules("SELECT (SELECT count(*) FROM customers) FROM orders LIMIT 1") == json!(["customers"]), "");
    r.check("rules: a table without any: no note", rules("SELECT count(*) FROM orders") == Value::Null, "");
    r.check("rules: through a view of the tables' owner, whom none hold for: no note", rules("SELECT count(*) FROM all_customers") == Value::Null, "");
    r.check("rules: through a view that asks for the caller", rules("SELECT count(*) FROM my_customers") == json!(["customers"]), "");
    let g = r.sql("SELECT seen()");
    r.check("rules: read by a function", g.text().contains("    2\n") && g.notes() == "customers has access rules, and a function read it: it may have seen only the rows they allow.", &g.v);
    r.check("rules: read by a function, in json", rules("SELECT seen()") == json!(["customers"]), "");
    let g = r.sql("SELECT seen(), count(*) FROM customers");
    r.check("rules: named and in a function: one note", g.notes() == "customers has access rules: you see the rows they allow.", &g.v);
    let g = r.ask(json!({ "sql": "SELECT id FROM customers", "format": "csv" }));
    r.check("rules: beside a CSV too", g.notes() == "customers has access rules: you see the rows they allow." && g.text() == "id\n1\n2\n", &g.v);
    let g = r.ask(json!({ "sql": "UPDATE customers SET email = 'x' WHERE id = 3", "write": true }));
    r.check("rules: a change that found no row", g.text() == "UPDATE, 0 rows\n" && g.notes().contains("customers has access rules"), &g.v);
    let g = r.ask(json!({ "sql": "INSERT INTO customers VALUES (2, 'x')", "write": true }));
    r.check("rules: an INSERT of values reads no rows: no note, the error is the key's", g.error().0.contains("duplicate key"), &g.v);
    r.refused("rules: a row they don't allow", json!({ "sql": "INSERT INTO customers VALUES (9, 'x')", "write": true }), "sql_error", 1, &["customers has access rules (CREATE POLICY), and they don't allow this row"]);
    let g = r.ask(json!({ "sql": "INSERT INTO parent SELECT id + 100 FROM customers", "write": true, "dryRun": true, "format": "json" }));
    r.check("rules: INSERT … SELECT names the table it reads", g.json()["rowSecurity"] == json!(["customers"]), &g.v);

    // ── errors ──
    r.refused(
        "an error: the words, the place, the hint",
        json!({ "sql": "SELECT emial FROM customers" }),
        "sql_error",
        1,
        &["Error: column \"emial\" does not exist\n  SELECT emial FROM customers\n         ^\nLine 1, character 8. PostgreSQL's code: 42703.\nHint: Perhaps you meant to reference the column \"customers.email\".\nNothing was changed."],
    );
    r.refused("a syntax error", json!({ "sql": "SELEC 1" }), "sql_error", 1, &["syntax error at or near \"SELEC\"", "Line 1, character 1"]);
    r.refused("a plan's error points into the SQL given", json!({ "sql": "SELECT nope FROM orders", "explain": true }), "sql_error", 1, &["Line 1, character 8"]);
    r.refused("psql's commands", json!({ "sql": "\\dt" }), "usage", -1, &["psql's own command", "db run -- psql"]);
    r.refused("outside a transaction", json!({ "sql": "VACUUM orders", "write": true }), "sql_error", 1, &["runs everything in a transaction", "db run -- psql"]);
    r.refused("denied: a table that isn't the migrator's", json!({ "sql": "SELECT * FROM ours" }), "sql_error", 1, &["ours belongs to postgres", "only postgres can give"]);
    // A table of nobody's here stops K2's grants after a migration too.
    srv.su(&db, "DROP TABLE ours;");
    let g = r.refused("denied: whose table, and the command that helps", json!({ "sql": "SELECT * FROM secret" }), "sql_error", 1, &["permission denied for table secret", &format!("secret belongs to {mig}"), &format!("GRANT SELECT ON secret TO \"{agent}\";"), "db migrate --db", "--name grant_secret"]);
    let given = g.error().0;
    // The command, as someone would run it.
    let field = |flag: &str| given.split(&format!("{flag} ")).nth(1).and_then(|s| s.split_whitespace().next()).unwrap_or_default().to_string();
    let grant = given.lines().find(|l| l.trim_start().starts_with("GRANT ")).unwrap_or_default().trim().to_string();
    let row = crate::ops::target_row(&ws, Some(&field("--db"))).expect("the command names the database");
    let m = with_test_ops(srv, || crate::ops::migrate_sql(srv, &secrets, &row, &field("--version"), &field("--name"), &grant));
    r.check("denied: the command works as printed", m.is_ok() && r.sql("SELECT * FROM secret").v["ok"] == true, format!("{m:?} {given}"));
    r.refused("a new table belongs in a migration", json!({ "sql": "CREATE TABLE t (x int)", "write": true }), "sql_error", 1, &["this goes in a migration", "db migrate --db"]);
    r.refused("another's table too", json!({ "sql": "ALTER TABLE orders ADD COLUMN x int", "write": true }), "sql_error", 1, &["must be owner of table orders", "this goes in a migration"]);

    let g = r.sql("DO $$ BEGIN RAISE EXCEPTION 'no' USING DETAIL = repeat('x', 3000000); END $$");
    r.check("an error of any length is cut", g.v.to_string().len() < 40_000 && g.error().0.starts_with("Error: no"), g.v.to_string().len());
    srv.script(&mig, &db, "CREATE TABLE \"it's\" (id int); REVOKE ALL ON \"it's\" FROM PUBLIC;").expect("a table with a quote in its name");
    srv.su(&db, &format!("REVOKE ALL ON \"it's\" FROM \"{agent}\";"));
    let g = r.sql("SELECT * FROM \"it's\"");
    r.check("no command to copy for a name that would end the shell's quotes", g.error().1 == "sql_error" && !g.error().0.contains("GRANT"), &g.v);

    // ── which database, and who ──
    with_test_ops(srv, || crate::ops::create_test_database(srv, &secrets, &ws, 5, None)).expect("the test database");
    let g = r.ask(json!({ "sql": "SELECT current_user::text AS u", "test": true, "format": "json" }));
    r.check("--test is another database", g.json()["database"] != json!(db) && g.json()["rows"][0]["u"].as_str().is_some_and(|u| u.ends_with("_agent")), &g.v);
    let g = r.ask(json!({ "sql": "CREATE TABLE made (id int)", "test": true, "actor": "migrator", "write": true }));
    r.check("--test --actor migrator owns its tables", g.text() == "CREATE TABLE\n", &g.v);
    r.refused("denied on the test database: its own way", json!({ "sql": "ALTER TABLE made ADD COLUMN x int", "test": true, "write": true }), "sql_error", 1, &["db query --write --test --actor migrator"]);
    let g = r.as_ws(&other, json!({ "sql": "SELECT 1", "db": db }));
    r.check("another workspace's database isn't there", g.v["error"]["code"] == "not_found", &g.v);
    with_test_ops(srv, || crate::ops::grant_access(srv, &secrets, None, &db, &other, "read", false, &[])).expect("read for the other workspace");
    let g = r.as_ws(&other, json!({ "sql": "SELECT count(*) FROM orders", "db": db, "format": "json" }));
    r.check("let in to read", g.json()["rows"][0]["count"] == 500, &g.v);
    let g = r.as_ws(&other, json!({ "sql": "SELECT 1", "test": true }));
    r.check("a shared database gives no test login", g.v["error"]["code"] == "forbidden", &g.v);
    let g = r.as_ws(&other, json!({ "sql": "DELETE FROM orders", "db": db, "write": true }));
    r.check("but not to change, and it says who can allow it", g.error().0.contains("another workspace's") && g.error().0.contains("db grant"), &g.v);

    // ── nothing is written down ──
    let pw = crate::ops::dsn_for_db(srv, &secrets, &ws, 5, &db).expect("dsn")["dsn"].as_str().and_then(|d| d.split(':').nth(2)).and_then(|s| s.split('@').next()).expect("a password").to_string();
    let marker = format!("MARK{tag}");
    let fails = r.ask(json!({ "sql": "SELECT 1 / ($1::text IS NULL)::int", "params": [marker] }));
    let log = std::fs::read_to_string(format!("{}.log", srv.data())).expect("the server's log");
    r.check("PostgreSQL's log keeps no value and no password", fails.v["ok"] == false && !log.contains(&marker) && !log.contains(&pw), &fails.v);
    r.check("no answer holds the password", pw.len() > 8 && !fails.v.to_string().contains(&pw), "");
    let open = srv.su(&db, "SELECT count(*) FROM pg_stat_activity WHERE application_name LIKE '% db query';");
    r.check("no connection is left open", open == ["0"], &open);

    let fails = r.fails.into_inner();
    assert!(fails.is_empty(), "{} check(s) failed on Postgres {major}:\n{}", fails.len(), fails.join("\n"));
}
