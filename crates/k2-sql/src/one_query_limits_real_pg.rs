//! Real Postgres: a run in an App's database ends at its limits.
//! `#[ignore]`: runs only with REALPG_ONEQUERY=1 and Postgres
//! binaries (`REALPG_BIN`), on a Linux compute node.

use std::time::{Duration, Instant};

use super::{end_backend, names, run_to_its_end, Backend, Left, Limits, RoleSql};
use crate::cluster::Cluster;
use crate::test_pg::{check, Server, Stop};

static PORT: k2_core::test_env::JobPort = k2_core::test_env::JobPort::new(5478);

/// A run that goes on after every cancel.
const DEAF: &str = "DO $$ BEGIN LOOP BEGIN PERFORM pg_sleep(60); EXCEPTION WHEN query_canceled THEN NULL; END; END LOOP; END $$;";

/// A throwaway server with a role and a database `app`, a table `t` in it.
fn app_server(port: u16) -> (&'static Server, Stop) {
    assert_eq!(std::env::var("REALPG_ONEQUERY").as_deref(), Ok("1"), "REALPG_ONEQUERY=1 marks the throwaway job");
    let (srv, stop) = Server::start(port, "lim");
    srv.su("postgres", "CREATE ROLE app LOGIN PASSWORD 'pw'; CREATE DATABASE app OWNER app;");
    srv.script("app", "app", "CREATE TABLE t (x int); INSERT INTO t VALUES (1);").expect("table");
    (srv, stop)
}

/// One run as `app`, as K2 makes them, and how long it took.
fn ask_as_app(srv: &Server, limits: Limits, sql: &str) -> (Result<String, String>, Duration) {
    let left = Left::default();
    let c = RoleSql { psql: "psql", port: srv.port, db: "app", user: "app", password: "pw", set_role: None, limits, left: &left, guest: None };
    let cl = Cluster::layout(srv.major(), srv.port, "created");
    let t = Instant::now();
    let r = run_to_its_end(srv, &cl, &c, sql).map(|b| String::from_utf8_lossy(&b).trim().to_string());
    (r, t.elapsed())
}

/// How many connections `app` has.
fn connections(srv: &Server) -> String {
    srv.su("postgres", "SELECT count(*) FROM pg_stat_activity WHERE usename = 'app';").join(",")
}

/// Whether `done` came true within 10 s: no wait here is without an end.
fn soon(mut done: impl FnMut() -> bool) -> bool {
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(10) {
        if done() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

/// A run that reaches its outer limit leaves no server process behind, not
/// after 60 of them, and not while every normal connection is taken.
#[test]
#[ignore = "runs only with REALPG_ONEQUERY=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_a_stopped_run_leaves_no_connection() {
    let (srv, _stop) = app_server(5487);
    let s = Duration::from_secs;
    let mut fails = Vec::new();
    let short = Limits { lock: s(1), statement: Duration::from_millis(500), total: s(1) };

    let (r, took) = ask_as_app(srv, short, DEAF);
    check("it says what happened and what to do", r.as_ref().is_err_and(|e| e == "stopped after 1 s with no answer from the database; its connection was ended; look at what is there before you run it again"), &r, &mut fails);
    check("its server process is gone when it answers", connections(srv) == "0", (connections(srv), took), &mut fails);
    // The net for a K2 that can't end it isn't what did it.
    let off = format!("SET client_connection_check_interval = 0; {DEAF}");
    let (r, _) = ask_as_app(srv, short, &off);
    check("the same without the server's own check", r.is_err() && connections(srv) == "0", (&r, connections(srv)), &mut fails);
    let t = Instant::now();
    let stopped = (0..60).filter(|_| ask_as_app(srv, short, &off).0.is_err_and(|e| e.contains("its connection was ended"))).count();
    check("60 in a row leave nothing", stopped == 60 && connections(srv) == "0", (stopped, connections(srv), t.elapsed()), &mut fails);

    // Exactly that process: another start time is somebody else.
    std::thread::scope(|sc| {
        sc.spawn(|| srv.script("app", "app", "SELECT pg_sleep(5);"));
        let mut row = Vec::new();
        let found = soon(|| {
            row = srv.su("postgres", "SELECT pid || '|' || (EXTRACT(epoch FROM backend_start) * 1000000)::bigint FROM pg_stat_activity WHERE usename = 'app' AND query LIKE 'SELECT pg_sleep%';");
            !row.is_empty()
        });
        assert!(found, "the sleeping connection");
        let (pid, started) = row[0].split_once('|').expect("pid|started");
        let b = Backend { pid: pid.parse().unwrap(), started: started.parse().unwrap() };
        let cl = Cluster::layout(srv.major(), srv.port, "created");
        for (what, b, user) in [("start", Backend { started: b.started + 1, ..b }, "app"), ("user", b, "postgres")] {
            let r = end_backend(srv, &cl, "app", user, b);
            check(&format!("another {what}: nothing is ended"), r.is_ok() && connections(srv) == "1", (&r, connections(srv)), &mut fails);
        }
        let r = end_backend(srv, &cl, "app", "app", b);
        check("the pair: it is", r.is_ok() && connections(srv) == "0", (&r, connections(srv)), &mut fails);
        let r = end_backend(srv, &cl, "app", "app", b);
        check("one that is gone already is fine", r.is_ok(), &r, &mut fails);
    });

    // Every normal connection taken while a run is under way.
    std::thread::scope(|sc| {
        let run = sc.spawn(|| ask_as_app(srv, Limits { total: s(12), ..short }, &off));
        check("the run is under way", soon(|| connections(srv) == "1"), connections(srv), &mut fails);
        for _ in 0..100 {
            sc.spawn(|| srv.script("app", "app", "SELECT pg_sleep(20);"));
        }
        let full = || srv.script("app", "app", "SELECT 1;").is_err_and(|e| e.contains("connection slots") || e.contains("too many clients"));
        let was_full = soon(full);
        let (r, _) = run.join().expect("the run");
        let running = srv.su("postgres", "SELECT count(*) FROM pg_stat_activity WHERE usename = 'app' AND query LIKE '%query_canceled%';");
        check("with every normal connection taken", was_full && r.as_ref().is_err_and(|e| e.contains("its connection was ended")) && running == ["0"], (was_full, &r, &running), &mut fails);
        srv.su("postgres", "SELECT count(pg_terminate_backend(pid)) FROM pg_stat_activity WHERE usename = 'app';");
    });
    assert!(fails.is_empty(), "{} check(s) failed:\n{}", fails.len(), fails.join("\n"));
}

#[test]
#[ignore = "runs only with REALPG_ONEQUERY=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_a_run_ends_at_its_limits() {
    let (srv, _stop) = app_server(*PORT);
    let s = Duration::from_secs;
    let ask = |limits: Limits, sql: &str| ask_as_app(srv, limits, sql);
    let mut fails = Vec::new();
    let tight = Limits { lock: s(1), statement: s(3), total: s(5) };

    // A reply's limit is over one row, not over all of them.
    let (r, _) = ask(Limits::ORDINARY, "SELECT repeat('x', 60000000);");
    check("a row of 60 MB comes whole", r.as_ref().is_ok_and(|t| t.len() == 60_000_000), r.as_ref().map(String::len), &mut fails);
    let (r, _) = ask(Limits::ORDINARY, "SELECT repeat('x', 1000000) FROM generate_series(1, 200);");
    check("200 MB in rows of 1 MB comes whole", r.as_ref().is_ok_and(|t| t.len() == 200_000_199), r.as_ref().map(String::len), &mut fails);
    let (r, _) = ask(Limits::ORDINARY, "SELECT repeat('x', 70000000);");
    check("a longer row is refused, and nothing is left", r.as_ref().is_err_and(|e| e.starts_with("ERROR:  the answer is over 64 MiB")) && connections(srv) == "0", (r.as_ref().map(String::len), connections(srv)), &mut fails);

    let (r, _) = ask(tight, "SHOW lock_timeout; SHOW statement_timeout; SHOW standard_conforming_strings;");
    check("the limits reach the server, strings stay standard", r.as_deref() == Ok("1s\n3s\non"), &r, &mut fails);
    srv.su("postgres", "ALTER DATABASE app SET lock_timeout = 0; ALTER ROLE app SET statement_timeout = 0;");
    let (r, _) = ask(tight, "SHOW lock_timeout; SHOW statement_timeout;");
    check("the database's and the role's own settings don't lift them", r.as_deref() == Ok("1s\n3s"), &r, &mut fails);

    srv.script("app", "app", "CREATE TABLE r (x int); INSERT INTO r VALUES (1);").expect("table r");
    std::thread::scope(|sc| {
        sc.spawn(|| srv.script("app", "app", "BEGIN; LOCK TABLE t IN ACCESS EXCLUSIVE MODE; SELECT pg_sleep(8); COMMIT;"));
        sc.spawn(|| srv.script("app", "app", "BEGIN; SELECT count(*) FROM r; SELECT pg_sleep(8); COMMIT;"));
        std::thread::sleep(s(1));
        let (r, took) = ask(tight, "UPDATE t SET x = 2;");
        check("a lock is waited for as long as allowed", r.as_ref().is_err_and(|e| e.contains("lock timeout")) && took < s(3), (&r, took), &mut fails);
        let want = "ERROR:  canceling statement due to lock timeout\nHINT:  waited 1 s for a lock on t that another session holds; nothing of it was applied; run it again when the App is quiet";
        check("it says what happened and what to do", r.as_ref().is_err_and(|e| e == want), &r, &mut fails);
        let (r, _) = ask(tight, "UPDATE t SET x = (SELECT max(x) FROM r);");
        check("a table the SQL names and somebody only reads isn't named", r.as_ref().is_err_and(|e| e.contains("for a lock on t that another session holds;")), &r, &mut fails);
        let (r, _) = ask(tight, "DO $$ BEGIN EXECUTE 'UPDATE ' || chr(116) || ' SET x = 2'; END $$;");
        check("a table the SQL doesn't name isn't guessed", r.as_ref().is_err_and(|e| e.contains("waited 1 s for a lock that another session holds;")), &r, &mut fails);
        let (r, took) = ask(Limits { lock: s(30), statement: s(30), total: s(35) }, "UPDATE t SET x = 3; SELECT x FROM t;");
        check("a run with time to spare waits and succeeds", r.as_deref() == Ok("3"), (&r, took), &mut fails);
    });
    // A row's lock, and a reader of another table the SQL names too.
    std::thread::scope(|sc| {
        sc.spawn(|| srv.script("app", "app", "BEGIN; SELECT count(*) FROM t; UPDATE r SET x = 2; SELECT pg_sleep(4); COMMIT;"));
        std::thread::sleep(s(1));
        let (r, _) = ask(tight, "SELECT count(*) FROM t; UPDATE r SET x = 3;");
        check("a row's lock names its table, and no table that is only read", r.as_ref().is_err_and(|e| e.contains("for a lock on r that another session holds;")), &r, &mut fails);
    });
    let (r, took) = ask(tight, "SELECT pg_sleep(60);");
    check("a long statement", r.as_ref().is_err_and(|e| e.contains("statement timeout")) && took < s(5), (&r, took), &mut fails);
    let want = "ERROR:  canceling statement due to statement timeout\nHINT:  one statement reached its time limit of 3 s and was stopped; nothing of it was applied; do it in smaller steps, or run it again when the App is quiet";
    check("it says what happened and what to do, too", r.as_ref().is_err_and(|e| e == want), &r, &mut fails);
    let (r, _) = ask(tight, "SET statement_timeout = '200ms'; SELECT pg_sleep(60);");
    check("a shorter limit of the SQL's own isn't given our length", r.as_ref().is_err_and(|e| e.contains("its time limit and was stopped")), &r, &mut fails);
    let (r, _) = ask(tight, "INSERT INTO t VALUES (9); SELECT pg_sleep(60);");
    let (n, _) = ask(tight, "SELECT count(*) FROM t WHERE x = 9;");
    check("nothing of it was applied", r.is_err() && n.as_deref() == Ok("0"), (&r, &n), &mut fails);
    // The outer limit.
    let (r, took) = ask(tight, DEAF);
    check("the outer limit ends a run", r.as_ref().is_err_and(|e| e.contains("stopped after 5 s")) && took < s(11), (&r, took), &mut fails);
    let (r, _) = ask(tight, "SELECT 1;");
    check("the next run is fine", r.as_deref() == Ok("1"), &r, &mut fails);
    assert!(fails.is_empty(), "{} check(s) failed:\n{}", fails.len(), fails.join("\n"));
}

/// The limits for honest long work are longer than what waits for it: the
/// CLI's hour for a migration, its six hours for an import.
#[test]
fn long_work_has_limits_of_its_own() {
    let s = Duration::from_secs;
    assert!(Limits::MIGRATION.statement >= s(3600) && Limits::IMPORT.statement >= s(6 * 3600));
    for l in [Limits::ORDINARY, Limits::MIGRATION, Limits::IMPORT, Limits::upkeep(0), Limits::upkeep(1_000_000)] {
        assert!(l.lock < l.statement && l.statement < l.total, "{l:?}");
    }
    let said = [Limits::ORDINARY.lock, Limits::ORDINARY.statement, Limits::MIGRATION.lock, Limits::MIGRATION.statement, Limits::IMPORT.statement].map(super::span);
    assert_eq!(said, ["15 s", "1 minute", "5 minutes", "1 hour", "6 hours"]);
    assert_eq!(Limits::upkeep(10_000).statement, s(60));
    assert_eq!(Limits::upkeep(0).lock, s(2));
    assert_eq!((Limits::upkeep(22_000).statement, Limits::upkeep(usize::MAX).statement), (s(120), s(120)), "two minutes at most");
}

#[test]
fn an_answer_that_never_comes_is_waited_for_up_to_the_limit() {
    let t = Instant::now();
    let r = super::within(Duration::from_secs(1), || {
        std::thread::sleep(Duration::from_secs(8));
        Ok("late".into())
    });
    assert_eq!((r, t.elapsed() < Duration::from_secs(6)), (Err("no answer after 1 s".into()), true));
    assert_eq!(super::within(Duration::from_secs(60), || Ok("here".into())), Ok("here".to_string()));
    assert_eq!(super::within(Duration::from_secs(60), || panic!("no answer at all")), Err("it stopped without an answer".into()));
}

#[test]
fn a_table_is_named_only_as_a_word_of_the_sql() {
    assert!(names("UPDATE public.Orders SET x = 1", "orders") && names("SELECT 1 FROM \"orders\"", "orders") && names("orders", "orders"));
    assert!(!names("UPDATE orders_old SET x = 1", "orders") && !names("UPDATE my_orders", "orders") && !names("", "orders") && !names("x", ""));
}
