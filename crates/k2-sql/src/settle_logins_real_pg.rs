//! Real Postgres: `db reset-password` for a login that can't sign in, and
//! the server's own steps in a database whose owner set it read-only or
//! gave it a very short time limit.
//!
//! `#[ignore]`: REALPG_RESTORE=1 and `REALPG_BIN`, on a Linux compute node;
//! `bash scripts/test/db-restore-drills.sh restore`.

use super::*;

/// A login switched off, left as a name, or gone in Postgres: the answer
/// says so, never "nothing to do", and nothing is changed.
#[test]
#[ignore = "runs only with REALPG_RESTORE=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_reset_password_says_when_a_login_cant_sign_in() {
    let _g = crate::sql_server_test_lock();
    let x = fx();
    let srv = x.rig.main;
    let mut f = Vec::new();
    x.migrate(DB, "0001_init", SCHEMA);
    let one = ws("one");
    x.grant(DB, &one, "read", false, &[]).expect("grant");
    let r1 = role(&one);
    let reset = |yes: bool| x.on(|| ops::passwords::reset(srv, &x.secrets, Some(&one.id), &r1, yes)).map_err(|e| format!("{} {}", e.code(), e.hint()));
    let note = |r: &Result<Value, String>| r.as_ref().map_or_else(Clone::clone, |v| v["note"].as_str().unwrap_or("").to_string());
    let state = || srv.su("postgres", &format!("SELECT rolcanlogin || ' ' || (rolpassword IS NULL) FROM pg_authid WHERE rolname = '{r1}';"));

    srv.su("postgres", &format!("ALTER ROLE \"{r1}\" NOLOGIN;"));
    for yes in [false, true] {
        let r = reset(yes);
        check(
            &format!("switched off (--yes {yes}): said as it is, never 'nothing to do'"),
            r.as_ref().is_ok_and(|v| v["changed"] == false) && note(&r).contains("switched off") && !note(&r).contains("nothing to do"),
            &r,
            &mut f,
        );
    }
    check("and it stays off with its password", state() == ["false false"], state(), &mut f);

    srv.su("postgres", &format!("ALTER ROLE \"{r1}\" PASSWORD NULL;"));
    let r = reset(true);
    check("a name only: said as it is", note(&r).contains("a name only") && !note(&r).contains("nothing to do"), &r, &mut f);
    check("and left so", state() == ["false true"], state(), &mut f);

    // Gone from Postgres altogether.
    srv.su(DB, &format!("REASSIGN OWNED BY \"{r1}\" TO postgres; DROP OWNED BY \"{r1}\";"));
    srv.su("postgres", &format!("DROP OWNED BY \"{r1}\"; DROP ROLE \"{r1}\";"));
    let r = reset(true);
    check("a login Postgres hasn't got: not found, and said so", r.as_ref().is_err_and(|e| e.starts_with("not_found") && e.contains("has no role") && !e.contains("nothing to do")), &r, &mut f);
    done(x, vec![&one], f);
}

/// The database's owner may set what every session in it starts with:
/// read-only transactions, a time limit of a millisecond (on 17 also one for
/// the whole transaction). The server's own steps there (who may use it, a
/// revoke) work all the same.
#[test]
#[ignore = "runs only with REALPG_RESTORE=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_the_servers_steps_run_whatever_the_database_starts_with() {
    let _g = crate::sql_server_test_lock();
    let x = fx();
    let srv = x.rig.main;
    let mut f = Vec::new();
    x.migrate(DB, "0001_init", SCHEMA);
    let one = ws("one");
    let row = ops::target_row(&x.a.id, Some(DB)).unwrap();
    let cl = cluster::for_db(DB).unwrap();
    let mut cases = vec![
        ("read-only transactions", "default_transaction_read_only = on"),
        ("a time limit of a millisecond", "statement_timeout = '1ms'"),
    ];
    // Postgres 17 on: a limit on the whole transaction as well.
    if srv.major() >= 17 {
        cases.push(("a transaction limit of a millisecond", "transaction_timeout = '1ms'"));
    }
    for (what, set) in cases {
        x.grant(DB, &one, "read", false, &[]).expect("grant");
        // As the database's owner may (as the superuser here, the same setting).
        srv.su("postgres", &format!("ALTER DATABASE \"{DB}\" SET {set};"));
        let s = x.on(|| ops::settle::settle(x.rig, &row, &cl, false, true)).map(|_| ()).map_err(|e| e.hint().to_string());
        check(&format!("{what}: who may use it is set"), s.is_ok(), &s, &mut f);
        let v = x.on(|| ops::revoke_access(x.rig, Some(&x.a.id), DB, &one.id)).map(|_| ()).map_err(|e| e.hint().to_string());
        check(&format!("{what}: a revoke works"), v.is_ok(), &v, &mut f);
        srv.su("postgres", &format!("ALTER DATABASE \"{DB}\" RESET ALL;"));
    }
    done(x, vec![&one], f);
}
