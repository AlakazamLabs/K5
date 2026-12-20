//! Real Postgres: what K5 reads from the catalog is what is there, whatever
//! a name holds; a session's temporary objects stop no revoke and no start;
//! a revoke closes the database for the grant's Apps too; and a grant that a
//! start moved is served from its own role even when its record couldn't be
//! written.
//!
//! `#[ignore]`: REALPG_RESTORE=1 and `REALPG_BIN`, on a Linux compute node;
//! `bash scripts/test/db-restore-drills.sh restore`.

use super::*;

/// A session of `role` that stays, after `sql`; back once Postgres shows it.
fn hold(srv: &Server, role: &str, pw: &str, sql: &str) -> std::process::Child {
    let child = std::process::Command::new(format!("{}/psql", bin()))
        .args(["-X", "-h", "127.0.0.1", "-p", &PORT.to_string(), "-U", role, "-d", DB, "-c", sql, "-c", "SELECT pg_sleep(60);"])
        .env("PGPASSWORD", pw)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("psql");
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while sessions(srv, role) != 1 || srv.su("postgres", &format!("SELECT count(*) FROM pg_stat_activity WHERE usename = '{role}' AND query LIKE '%pg_sleep(60)%';")) != ["1"] {
        assert!(std::time::Instant::now() < until, "{role} didn't sign in");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    child
}

fn sessions(srv: &Server, role: &str) -> usize {
    srv.su("postgres", &format!("SELECT count(*) FROM pg_stat_activity WHERE usename = '{role}' AND datname = '{DB}';"))[0].parse().unwrap()
}

fn stop(mut child: std::process::Child) {
    let _ = child.kill();
    let _ = child.wait();
}

/// `three`'s grant off the record, with the server's sign that it had one.
fn gone_from_the_record(x: &Fx, three: &Ws) {
    x.rig.main.su("postgres", &format!("GRANT \"{}\" TO \"{DB}_migrator\";", role(three)));
    k2_core::db::shared().lock().execute("DELETE FROM sql_grants WHERE project_id = ?1", [&three.id]).unwrap();
}

/// A name of a view or a function may hold a tab or a line break: it is one
/// name, and says nothing about another login. A grant moves to its own
/// role, and what a grant taken back left goes, whatever the names hold.
#[test]
#[ignore = "runs only with REALPG_RESTORE=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_a_name_with_a_tab_or_a_line_break_stays_one_name() {
    let _g = crate::sql_server_test_lock();
    let x = fx();
    let srv = x.rig.main;
    let mut f = Vec::new();
    x.migrate(DB, "0001_init", SCHEMA);
    let (one, two, three) = (ws("one"), ws("two"), ws("three"));
    for w in [&one, &two, &three] {
        x.grant(DB, w, "write", false, &[]).expect("grant");
    }
    let ((a1, _), (a2, _)) = (connect(&x, &one, "one"), connect(&x, &two, "two"));
    older(&x, &one, &a1);
    older(&x, &two, &a2);
    let (r1, r2, r3) = (role(&one), role(&two), role(&three));
    gone_from_the_record(&x, &three);
    let left = || written(srv, DB, &[&r3, &group(DB, &three)]);
    assert!(!left().is_empty(), "the grant taken back left rights");

    // Two's login makes a view that names it, and a function that runs as it.
    srv.su(DB, &format!("GRANT USAGE, CREATE ON SCHEMA app TO \"{r2}\";"));
    srv.su(DB, &format!(
        "SET ROLE \"{r2}\";\n\
         CREATE VIEW app.\"v\nk2names\t{r1}\ttabbed\" AS SELECT '{r2}'::text AS who;\n\
         CREATE FUNCTION app.\"f\nk2runs\t{r3}\tview z\t\tend\nx\"() RETURNS int LANGUAGE sql SECURITY DEFINER AS 'SELECT 1';\n\
         RESET ROLE;"
    ));
    let said = x.on(|| ops::groups::boot(x.rig, &x.secrets));
    check("one's grant moves: nothing names its login", member_of(srv, &a1) == [group(DB, &one)], format!("{:?} {said:?}", member_of(srv, &a1)), &mut f);
    check("two's stays on its login: its view names it", member_of(srv, &a2) == [r2.clone()], member_of(srv, &a2), &mut f);
    check("what the grant taken back left goes", left().is_empty(), format!("{:?} {said:?}", left()), &mut f);
    let (found, unread) = x.on(|| ops::ungranted::report(x.rig));
    let words = serde_json::to_string(&found).unwrap();
    check("the doctor names the view and the function as they are", words.contains("tabbed") && words.contains("view z") && unread.is_empty(), format!("{words} {unread:?}"), &mut f);
    done(x, vec![&one, &two, &three], f);
}

/// A session's temporary view goes with the session: a revoke and a start
/// pass over it, and end the session.
#[test]
#[ignore = "runs only with REALPG_RESTORE=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_a_sessions_temporary_view_stops_nothing() {
    let _g = crate::sql_server_test_lock();
    let x = fx();
    let srv = x.rig.main;
    let mut f = Vec::new();
    x.migrate(DB, "0001_init", SCHEMA);
    let (two, three) = (ws("two"), ws("three"));
    x.grant(DB, &two, "write", false, &[]).expect("grant");
    x.grant(DB, &three, "write", false, &[]).expect("grant");
    let temp = "CREATE TEMP VIEW tv AS SELECT id FROM people; CREATE TEMP TABLE tt (id int);";

    let r2 = role(&two);
    let open = hold(srv, &r2, &x.pw(&two), temp);
    let r = x.on(|| ops::revoke_access(x.rig, Some(&x.a.id), DB, &two.id));
    check("a revoke goes through", r.is_ok(), format!("{:?}", r.as_ref().map_err(|e| e.hint().to_string())), &mut f);
    check("and the session is over", sessions(srv, &r2) == 0, sessions(srv, &r2), &mut f);
    stop(open);

    let r3 = role(&three);
    let open = hold(srv, &r3, &x.pw(&three), temp);
    gone_from_the_record(&x, &three);
    let left = || written(srv, DB, &[&r3, &group(DB, &three)]);
    assert!(!left().is_empty(), "the grant taken back left rights");
    let said = x.on(|| ops::groups::boot(x.rig, &x.secrets));
    check("a start takes what a grant taken back left, its session's view aside", left().is_empty(), format!("{:?} {said:?}", left()), &mut f);
    check("and that session is over", sessions(srv, &r3) == 0, sessions(srv, &r3), &mut f);
    stop(open);
    done(x, vec![&two, &three], f);
}

/// A revoke takes the database from the grant's Apps too: they can't
/// connect, and a session of theirs ends. Granted again, they are back.
#[test]
#[ignore = "runs only with REALPG_RESTORE=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_a_revoke_closes_the_database_for_the_grants_apps() {
    let _g = crate::sql_server_test_lock();
    let x = fx();
    let srv = x.rig.main;
    let mut f = Vec::new();
    x.migrate(DB, "0001_init", SCHEMA);
    let (two, other) = (ws("two"), ws("other"));
    x.grant(DB, &two, "write", false, &[]).expect("grant");
    x.grant(DB, &other, "read", false, &[]).expect("grant");
    let (_, l2) = connect(&x, &two, "two");
    let (_, lo) = connect(&x, &other, "other");
    let reads = |l: &str| login(*PORT, l, "app-pass", DB, "SELECT count(*) FROM people;");
    assert_eq!(reads(&l2).as_deref(), Ok("1"), "it can");
    let open = hold(srv, &l2, "app-pass", "SELECT 1;");
    let r = x.on(|| ops::revoke_access(x.rig, Some(&x.a.id), DB, &two.id));
    check("the revoke goes through", r.is_ok(), format!("{:?}", r.as_ref().map_err(|e| e.hint().to_string())), &mut f);
    check("the App's session is over", sessions(srv, &l2) == 0, sessions(srv, &l2), &mut f);
    check("and it can't connect", !may(srv, DB, &l2).contains(&"CONNECT".to_string()) && reads(&l2).is_err(), format!("{:?} {:?}", may(srv, DB, &l2), reads(&l2)), &mut f);
    check("another grant's App reads as before", reads(&lo).as_deref() == Ok("1"), reads(&lo), &mut f);
    stop(open);
    x.grant(DB, &two, "write", false, &[]).expect("grant");
    check("granted again, its App reads again", reads(&l2).as_deref() == Ok("1"), reads(&l2), &mut f);
    done(x, vec![&two, &other], f);
}

/// Postgres has a grant on its own role once a start moved it. Its Apps are
/// served from there also when the records can't say so yet: a migration's
/// new table and a narrower grant reach them.
#[test]
#[ignore = "runs only with REALPG_RESTORE=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_a_move_whose_record_fails_still_serves_its_apps() {
    let _g = crate::sql_server_test_lock();
    let x = fx();
    let srv = x.rig.main;
    let mut f = Vec::new();
    x.migrate(DB, "0001_init", SCHEMA);
    let one = ws("one");
    x.grant(DB, &one, "write", false, &[]).expect("grant");
    let (a1, l1) = connect(&x, &one, "one");
    older(&x, &one, &a1);
    let id = ops::target_row(&x.a.id, Some(DB)).unwrap().id;
    let kept = k2_core::paths::k2_home().join("db").join(format!("grants-moved-{id}.json"));
    let refuse = "CREATE TRIGGER k2_no_moved_i BEFORE INSERT ON app_settings WHEN NEW.key = 'db_grants_moved_v1' BEGIN SELECT RAISE(ABORT, 'refused for the drill'); END;\n\
                  CREATE TRIGGER k2_no_moved_u BEFORE UPDATE ON app_settings WHEN NEW.key = 'db_grants_moved_v1' BEGIN SELECT RAISE(ABORT, 'refused for the drill'); END;";
    k2_core::db::shared().lock().execute_batch(refuse).unwrap();
    let start = || x.on(|| ops::groups::boot(x.rig, &x.secrets));
    let said = start();
    check("the start moves the grant in Postgres", member_of(srv, &a1) == [group(DB, &one)], format!("{:?} {said:?}", member_of(srv, &a1)), &mut f);
    check("and keeps it beside the records", kept.exists(), kept.display(), &mut f);
    x.migrate(DB, "0002_more", "CREATE TABLE more (id int); INSERT INTO more VALUES (1);");
    let more = || login(*PORT, &l1, "app-pass", DB, "SELECT count(*) FROM more;");
    check("a migration's new table reaches the App", more().as_deref() == Ok("1"), more(), &mut f);
    // A narrower grant is set anew where the records say the grant is.
    x.grant(DB, &one, "read", false, &[]).expect("grant");
    let people = || login(*PORT, &l1, "app-pass", DB, "SELECT count(*) FROM people;");
    check("a narrower grant still reaches the App", people().as_deref() == Ok("1") && more().as_deref() == Ok("1"), format!("{:?} {:?}", people(), more()), &mut f);
    k2_core::db::shared().lock().execute_batch("DROP TRIGGER k2_no_moved_i; DROP TRIGGER k2_no_moved_u;").unwrap();
    let said = start();
    let record: String = k2_core::db::shared().lock().query_row("SELECT value FROM app_settings WHERE key = 'db_grants_moved_v1'", [], |r| r.get(0)).unwrap_or_default();
    check("the next start writes the record", record.contains(&one.id) && !kept.exists(), format!("{record} {} {said:?}", kept.exists()), &mut f);
    check("and the App still reads", more().as_deref() == Ok("1") && people().as_deref() == Ok("1"), format!("{:?} {:?}", people(), more()), &mut f);
    done(x, vec![&one], f);
}
