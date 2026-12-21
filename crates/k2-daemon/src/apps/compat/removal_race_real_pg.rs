//! Real Postgres: a `--remove-unknown` and a restore that start at the same
//! time. What it deletes is in the dump it takes first, whichever is there
//! before the other, and neither waits for the other for ever.

use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::removal_dump::{dumps, files, in_use};
use super::*;
use crate::apps::compat::removal;

/// `then`, with these scripts in place of Postgres's own programs (`$REAL`:
/// their folder).
pub(super) fn with_programs<T>(home: &Path, scripts: &[(&str, String)], then: impl FnOnce() -> T) -> T {
    let (real, fake) = (crate::test_pg::bin(), home.join(format!("bin-{}", uuid::Uuid::new_v4())));
    std::fs::create_dir_all(&fake).unwrap();
    for e in std::fs::read_dir(&real).unwrap() {
        let name = e.unwrap().file_name();
        if !scripts.iter().any(|(n, _)| name == **n) {
            symlink(Path::new(&real).join(&name), fake.join(&name)).unwrap();
        }
    }
    for (name, script) in scripts {
        std::fs::write(fake.join(name), format!("#!/bin/bash\nREAL='{real}'\n{script}\n")).unwrap();
        std::fs::set_permissions(fake.join(name), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let _bin = k2_core::test_env::EnvVar::set("REALPG_BIN", &fake);
    then()
}

pub(super) fn until(what: &str, is: impl Fn() -> bool) {
    let t = Instant::now();
    while !is() {
        assert!(t.elapsed() < Duration::from_secs(60), "{what}: not within a minute");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// `db`, held as a restore or a switch at work holds it, until the sender
/// is dropped.
fn at_work<'s>(s: &'s std::thread::Scope<'s, '_>, db: &str) -> (std::sync::mpsc::Sender<()>, std::thread::ScopedJoinHandle<'s, ()>) {
    let (db, (has, had), (over, wait)) = (db.to_string(), std::sync::mpsc::channel(), std::sync::mpsc::channel::<()>());
    let t = s.spawn(move || {
        let _held = k2_sql::switch::hold_database(&db).map_err(|e| e.hint().to_string()).expect("free");
        has.send(()).unwrap();
        let _ = wait.recv();
    });
    had.recv().unwrap();
    (over, t)
}

#[test]
#[ignore = "runs only with REALPG_COMPAT=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_what_a_removal_deletes_beside_a_restore_is_in_its_dump() {
    assert_eq!(std::env::var("REALPG_COMPAT").as_deref(), Ok("1"), "REALPG_COMPAT=1 marks the throwaway job");
    let (srv, _stop) = Server::start(5486, "rmr");
    let home = crate::test_support::TempHome::new();
    let _g = crate::sql::sql_server_test_lock();
    k2_core::db::init_for_tests();
    crate::vault::ensure_test_vault();
    let mut fails = Vec::new();
    let a = in_use(srv, home.path(), "rmr-a");
    let ws = home.path().join(&a.ws);
    let ws_s = ws.to_string_lossy().into_owned();
    let dir = dumps(&a, home.path());
    let remove = || a.call(SYNC_USERS, json!({ "removeUnknown": "1" }));
    let restore = |dump: &str| {
        crate::sql::routes::with_test_ops(srv, || crate::sql::ops::restore_db(srv, &FileSecretStore::default(), &a.ws, Some(&a.db), &ws_s, dump)).map_err(|e| format!("{} {}", e.status(), e.hint()))
    };
    // How many of the stranger's memberships a dump holds.
    let theirs = |r: &Result<J, String>| -> Result<usize, String> {
        let dump = ws.join(r.as_ref().map_err(Clone::clone)?["dump"].as_str().unwrap_or("none"));
        crate::test_pg::run(&format!("{}/pg_restore", crate::test_pg::bin()), &["--data-only", "--schema=public", "-t", "memberships", "-f", "-", &dump.to_string_lossy()], &[], None).map(|s| s.matches(STRANGER).count())
    };
    let earlier = crate::sql::routes::with_test_ops(srv, || crate::sql::ops::dump(srv, &FileSecretStore::default(), &a.ws, &ws_s, None)).expect("a dump").0["path"].as_str().unwrap().to_string();
    let there = |n: usize| a.mig(&format!("SELECT count(*) FROM public.memberships WHERE user_id = '{STRANGER}';")) == [n.to_string()];
    assert!(there(2), "the stranger's rows to begin with");

    // ── a restore is half way when the removal starts: it brings back rows
    // of the person about to be deleted ──
    a.mig(&format!("DELETE FROM public.memberships WHERE user_id = '{STRANGER}';"));
    let at = home.path().join("race");
    std::fs::create_dir_all(&at).unwrap();
    let (begun, dumped, restored) = (at.join("begun"), at.join("dumped"), at.join("restored"));
    let sh = |p: &PathBuf| p.to_string_lossy().into_owned();
    // The dump goes in after a removal's dump, or in 3 s without one; a
    // removal that has its dump goes on once the restore is done.
    let scripts = [
        ("pg_restore", format!("case \" $* \" in *' --clean '*) touch {}; for i in $(seq 30); do [ -e {} ] && break; sleep 0.1; done;; esac\nexec \"$REAL/pg_restore\" \"$@\"", sh(&begun), sh(&dumped))),
        ("pg_dump", format!("\"$REAL/pg_dump\" \"$@\" || exit $?\ntouch {}\nfor i in $(seq 300); do [ -e {} ] && exit 0; sleep 0.1; done", sh(&dumped), sh(&restored))),
    ];
    let (back, r) = with_programs(home.path(), &scripts, || {
        std::thread::scope(|s| {
            let restoring = s.spawn(|| restore(&earlier));
            until("the restore begins", || begun.exists());
            let removing = s.spawn(remove);
            let back = restoring.join().unwrap();
            std::fs::write(&restored, "").unwrap();
            (back, removing.join().unwrap())
        })
    });
    check("the restore goes in", back.is_ok(), &back, &mut fails);
    check("the removal waits for it, and is carried out", r.as_ref().is_ok_and(|v| v["users"]["deleted"] == 1) && !a.has(STRANGER) && there(0), &r, &mut fails);
    check("every row it deleted is in its dump", theirs(&r) == Ok(2), theirs(&r), &mut fails);

    // ── longer than it waits: nobody is deleted, it says why and what to
    // do, and nothing stays held ──
    a.person_in_postgres(STRANGER);
    let (rows, had) = (a.rows(), files(&dir));
    std::thread::scope(|s| {
        let (over, t) = at_work(s, &a.db);
        let began = Instant::now();
        let r = remove();
        let took = began.elapsed();
        check("a restore longer than 10 s: nobody is deleted", r.is_err() && a.has(STRANGER) && a.rows() == rows, (&r, a.rows()), &mut fails);
        check("after 10 s", took >= Duration::from_secs(9) && took < Duration::from_secs(20), took, &mut fails);
        let says = |w: &str| r.as_ref().is_err_and(|e| e.contains(w));
        check("it says why, and to try again", says("nobody was deleted") && says(&format!("another change to {} is running", a.db)) && says("try again when it is done"), &r, &mut fails);
        check("no dump is left", files(&dir) == had, files(&dir), &mut fails);
        check("and no removal is on record", removal::held(&a.db).is_none() && removal::importing(a.id).is_ok(), removal::held(&a.db), &mut fails);
        drop(over);
        t.join().unwrap();
    });
    check("the database is free", k2_sql::switch::hold_database(&a.db).is_ok(), "", &mut fails);

    // ── the other way round: a restore starts while the removal's dump
    // waits, and while it is taken ──
    let t = Instant::now();
    std::thread::scope(|s| {
        let (over, third) = at_work(s, &a.db);
        let removing = s.spawn(remove);
        until("the removal is on record", || removal::held(&a.db).is_some());
        let restoring = s.spawn(|| restore(&earlier));
        std::thread::sleep(Duration::from_millis(500));
        drop(over);
        third.join().unwrap();
        let (back, r) = (restoring.join().unwrap(), removing.join().unwrap());
        check("both wait for a third: the restore is refused, the removal goes on", back.as_ref().is_err_and(|e| e.starts_with("423")) && r.as_ref().is_ok_and(|v| v["users"]["deleted"] == 1), (&back, &r), &mut fails);
        check("with every row in its dump", theirs(&r) == Ok(2), theirs(&r), &mut fails);
    });
    a.person_in_postgres(STRANGER);
    let taking = at.join("taking");
    let slow = [("pg_dump", format!("touch {}; sleep 3; exec \"$REAL/pg_dump\" \"$@\"", sh(&taking)))];
    with_programs(home.path(), &slow, || {
        std::thread::scope(|s| {
            let removing = s.spawn(remove);
            until("the dump begins", || taking.exists());
            let began = Instant::now();
            let back = restore(&earlier);
            check("while the dump is taken: a restore is refused at once", back.as_ref().is_err_and(|e| e.starts_with("423")) && began.elapsed() < Duration::from_secs(2), (&back, began.elapsed()), &mut fails);
            let r = removing.join().unwrap();
            check("and the removal goes on", r.as_ref().is_ok_and(|v| v["users"]["deleted"] == 1), &r, &mut fails);
        });
    });
    check("no wait was for ever", t.elapsed() < Duration::from_secs(30), t.elapsed(), &mut fails);
    let back = restore(&earlier);
    check("done: the restore goes in", back.is_ok() && a.has(STRANGER), &back, &mut fails);
    assert!(fails.is_empty(), "{} check(s) failed:\n{}", fails.len(), fails.join("\n"));
}
