//! Real Postgres: `app compat on --remove-unknown` and a drop of the same
//! database. Between the delete and the App's record the drop is refused,
//! and when that record can't be kept the answer names the dump, which a
//! drop of the database leaves where it is.

use std::path::Path;
use std::time::{Duration, Instant};

use super::removal_dump::{dumps, files, in_use};
use super::*;
use crate::apps::compat::removal;

static PORT: k2_core::test_env::JobPort = k2_core::test_env::JobPort::new(5457);

fn until(what: &str, is: impl Fn() -> bool) {
    let t = Instant::now();
    while !is() {
        assert!(t.elapsed() < Duration::from_secs(60), "{what}: not within a minute");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
#[ignore = "runs only with REALPG_COMPAT=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_a_drop_beside_a_removal_loses_nobody() {
    assert_eq!(std::env::var("REALPG_COMPAT").as_deref(), Ok("1"), "REALPG_COMPAT=1 marks the throwaway job");
    let (srv, _stop) = Server::start(*PORT, "rmx");
    let home = crate::test_support::TempHome::new();
    let _g = crate::sql::sql_server_test_lock();
    k2_core::db::init_for_tests();
    crate::vault::ensure_test_vault();
    let mut fails = Vec::new();
    let a = in_use(srv, home.path(), "rmx-a");
    let ws = home.path().join(&a.ws);
    let dir = dumps(&a, home.path());
    let on = || a.call(ON, json!({ "db": a.db, "removeUnknown": "1" }));
    let drop_it = || crate::sql::routes::with_test_ops(srv, || crate::sql::ops::drop_database_db(srv, &a.ws, Some(&a.db))).map(|_| ()).map_err(|e| format!("{} {}: {}", e.status(), e.code(), e.hint()));
    let is_there = || srv.su("postgres", &format!("SELECT count(*) FROM pg_database WHERE datname = '{}';", a.db)) == ["1"];
    let recorded = || door_config::load(a.id).expect("read").is_some();
    // The dumps of a removal that are in the workspace.
    let made = || files(&dir).into_iter().filter(|f| f.ends_with("-before-removal.dump")).collect::<Vec<_>>();

    // ── the people are deleted, and the App isn't on record yet ──
    a.call(OFF, json!({ "forget": true })).expect("off");
    a.mig(
        "CREATE FUNCTION public.slowly() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN PERFORM pg_sleep(2); RETURN OLD; END $$;\n\
         CREATE TRIGGER slowly BEFORE DELETE ON public.profiles FOR EACH ROW EXECUTE FUNCTION public.slowly();",
    );
    let r = std::thread::scope(|s| {
        let turning = s.spawn(on);
        until("the delete runs", || a.call(STATUS, json!({})).is_ok_and(|v| v["removing"]["says"].as_str().is_some_and(|s| s.contains("deleting"))));
        // With the turn taken here the App's record waits.
        let turn = users_sync::turn(&a.db);
        let waits = turn.lock.lock();
        until("they are deleted", || !a.has(STRANGER));
        let d = drop_it();
        check("deleted, and not on record yet: a drop is refused", d.as_ref().is_err_and(|e| e.starts_with("423 Locked removal_running")) && is_there() && !recorded(), &d, &mut fails);
        drop(waits);
        turning.join().unwrap()
    });
    let named = r.as_ref().ok().and_then(|v| v["dump"].as_str()).unwrap_or("none").to_string();
    check("then the layer is on, and the answer names the dump", recorded() && ws.join(&named).is_file(), &r, &mut fails);
    let d = drop_it();
    check("on record: a drop is refused for the App", d.as_ref().is_err_and(|e| e.contains("db_in_use")) && is_there(), &d, &mut fails);

    // ── the App's record can't be kept ──
    a.call(OFF, json!({ "forget": true })).expect("off");
    a.person_in_postgres(STRANGER);
    let had = made();
    let sqlite = |sql: &str| k2_core::db::shared().lock().execute_batch(sql).expect("the records");
    sqlite("CREATE TRIGGER no_more BEFORE INSERT ON app_compat BEGIN SELECT RAISE(ABORT, 'no more'); END;");
    let r = on();
    sqlite("DROP TRIGGER no_more;");
    let new: Vec<String> = made().into_iter().filter(|f| !had.contains(f)).collect();
    let path = format!(".k2/db/dumps/{}", new.first().map(String::as_str).unwrap_or("none"));
    check("deleted, and the layer isn't on", r.is_err() && !a.has(STRANGER) && !recorded() && removal::held(&a.db).is_none(), &r, &mut fails);
    check("the error names the one dump and the way back", new.len() == 1 && r.as_ref().is_err_and(|e| e.contains("no more") && e.contains(&format!("db restore {path} --db {}", a.db))), (&r, &new), &mut fails);
    let d = drop_it();
    check("nothing holds the database now: a drop goes through", d.is_ok() && !is_there(), &d, &mut fails);
    let dump: &Path = &ws.join(&path);
    check("the dump stays, with them in it", a.people_in(dump).is_ok_and(|s| s.contains(STRANGER) && PEOPLE.iter().all(|p| s.contains(p))), dump, &mut fails);
    let back = crate::sql::routes::with_test_ops(srv, || crate::sql::ops::restore_db(srv, &FileSecretStore::default(), &a.ws, None, &ws.to_string_lossy(), &path)).map_err(|e| e.hint().to_string());
    let new_db = srv.su("postgres", &format!("SELECT datname FROM pg_database WHERE datname LIKE '{}\\_%';", a.db.replace('_', "\\_")));
    let people = new_db.first().map(|db| srv.su(db, "SELECT count(*) FROM auth.users;")).unwrap_or_default();
    check("a restore of it into a new database brings everyone back", back.is_ok() && new_db.len() == 1 && people == ["4"], (&back, &new_db, &people), &mut fails);
    assert!(fails.is_empty(), "{} check(s) failed:\n{}", fails.len(), fails.join("\n"));
}
