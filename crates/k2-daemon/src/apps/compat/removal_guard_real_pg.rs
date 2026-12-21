//! Real Postgres: while a `--remove-unknown` deletes people from a
//! database, nothing makes anyone a user of an App there (whose rows the
//! delete would take with them), puts a dump back into it, or changes its
//! Apps' layers. An App that leaves a database takes no other App's people
//! with it. And the dump made first is whole on any disk, and only this
//! user's.

use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::Path;

use super::removal_dump::{dumps, in_use};
use super::removal_marks::{beside, off_the_app};
use super::*;

const OTHER: &str = "eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee";

#[test]
#[ignore = "runs only with REALPG_COMPAT=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_while_people_are_removed_nobody_comes_back_among_them() {
    assert_eq!(std::env::var("REALPG_COMPAT").as_deref(), Ok("1"), "REALPG_COMPAT=1 marks the throwaway job");
    let (srv, _stop) = Server::start(5473, "rmg");
    let home = crate::test_support::TempHome::new();
    let _g = crate::sql::sql_server_test_lock();
    k2_core::db::init_for_tests();
    crate::vault::ensure_test_vault();
    let mut fails = Vec::new();
    let a = in_use(srv, home.path(), "rmg-a");
    let ws = home.path().join(&a.ws).to_string_lossy().into_owned();
    let dir = dumps(&a, home.path());

    // A second App on the database, its layer on, with the same people; the
    // stranger was its user and isn't any more (that removal waits).
    let e = beside(&a, "rmg-e");
    e.import(&[PEOPLE[0], PEOPLE[1], PEOPLE[2], STRANGER]);
    e.call(ON, json!({ "db": e.db })).expect("on for the second App");
    off_the_app(&e, STRANGER);
    // A third whose layer there is switched off, and a fourth with no layer
    // that knows both people about to be deleted.
    let c = beside(&a, "rmg-c");
    {
        let h = k2_core::db::shared();
        h.lock()
            .execute(
                "INSERT INTO app_compat_kept (app_id, database_id, database_name, authenticator_role, authenticator_secret_ref, claims_key_ref, created_by, created_at, updated_at, kept_at, kept_by) \
                 SELECT ?1, database_id, database_name, authenticator_role, authenticator_secret_ref, claims_key_ref, created_by, 1, 1, 1, 'owner' FROM app_compat WHERE app_id = ?2",
                [c.id, a.id],
            )
            .unwrap();
    }
    a.person_in_postgres(OTHER);
    let b = beside(&a, "rmg-b");
    b.import(&[STRANGER, OTHER]);
    let earlier = crate::sql::routes::with_test_ops(srv, || crate::sql::ops::dump(srv, &FileSecretStore::default(), &a.ws, &ws, None)).expect("a dump").0["path"].as_str().unwrap().to_string();

    // ── a dump asked for never writes through a link ──
    let outside = home.path().join("outside.txt");
    std::fs::write(&outside, "kept").unwrap();
    symlink(&outside, dir.join("link.dump")).unwrap();
    let r = crate::sql::routes::with_test_ops(srv, || crate::sql::ops::dump(srv, &FileSecretStore::default(), &a.ws, &ws, Some(".k2/db/dumps/link.dump")));
    check("--out naming a link is refused, and what it points at stays", r.is_err() && std::fs::read_to_string(&outside).unwrap() == "kept", r.map(|v| v.0).map_err(|e| e.hint().to_string()), &mut fails);

    // ── the delete waits for a lock: meanwhile ──
    crate::sql::SANDBOXED_FOLDERS.lock().unwrap().push(ws.clone());
    std::thread::scope(|s| {
        let holder = s.spawn(|| a.mig("BEGIN; LOCK TABLE public.memberships IN SHARE MODE; SELECT pg_sleep(20); COMMIT;"));
        let held = || srv.su(&a.db, "SELECT count(*) FROM pg_locks WHERE relation = 'public.memberships'::regclass AND mode = 'ShareLock' AND granted;") == ["1"];
        while !held() && !holder.is_finished() {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let removing = s.spawn(|| a.call(SYNC_USERS, json!({ "removeUnknown": "2" })));
        let t = std::time::Instant::now();
        let mut waits = false;
        while !waits && t.elapsed().as_secs() < 15 && !removing.is_finished() {
            waits = a.call(STATUS, json!({})).is_ok_and(|v| v["removing"]["says"].as_str().is_some_and(|s| s.contains("waiting for a lock")));
        }
        check("the delete waits", waits && !holder.is_finished(), "", &mut fails);
        let locked = |r: &Result<J, String>| r.as_ref().is_err_and(|e| e.starts_with("423 removal_running"));

        let lines = json!({ "id": OTHER, "email": "eeee@example.com" }).to_string();
        let imp = crate::apps::user_import::handle(&Who::Owner, json!({ "app": c.id, "lines": lines, "apply": true }).to_string().as_bytes());
        check("an import into the App whose layer is switched off there: 423", imp.status.starts_with("423") && imp.body.contains("removal_running"), &imp.body, &mut fails);
        let r = b.call(ON, json!({ "db": b.db }));
        check("another App's layer on, with them among its users: 423", locked(&r), &r, &mut fails);
        let grant = json!({ "subjectKind": "principal", "subjectId": STRANGER, "kind": "app", "targetId": a.svc, "rooms": [] });
        let g = crate::skin_routes::handle_grants_post(grant.to_string().as_bytes(), "owner");
        check("one of them made the App's user again: 423", g.status.starts_with("423") && g.body.contains("removal_running"), &g.body, &mut fails);
        let r = a.call(OFF, json!({}));
        check("the App's layer off: 423", locked(&r), &r, &mut fails);
        let r = e.call(SET, json!({ "key": "max-rows", "value": "50" }));
        check("a setting of another App there: 423", locked(&r), &r, &mut fails);
        let r = e.call(SYNC_USERS, json!({ "removeUnknown": "2" }));
        check("a second removal from the same database, by another App: refused", locked(&r) && r.as_ref().is_err_and(|e| e.contains("already")), &r, &mut fails);
        let r = crate::sql::routes::with_test_ops(srv, || crate::sql::ops::restore_db(srv, &FileSecretStore::default(), &a.ws, Some(&a.db), &ws, &earlier)).map_err(|e| (e.status(), e.code().to_string()));
        check("a dump put back: 423", r == Err(("423 Locked", "removal_running".to_string())), r.map(|_| ()), &mut fails);
        let o = k2_sql::import_supabase::Opts { project_id: &a.ws, ws_path: &ws, file: &earlier, db: &a.db, allow_unresolved: false, dry_run: false, keep_schema_migrations: true };
        let r = crate::sql::routes::with_test_ops(srv, || k2_sql::import_supabase::import(srv, &FileSecretStore::default(), &o));
        check("an import of a Supabase dump: 423", matches!(&r, Err(k2_sql::import_supabase::Refusal::Ops(e)) if e.code() == "removal_running"), format!("{r:?}"), &mut fails);

        let r = crate::sql::routes::with_test_ops(srv, || crate::sql::ops::drop_database_db(srv, &a.ws, Some(&a.db))).map_err(|e| (e.status(), e.code().to_string()));
        let there = srv.su("postgres", &format!("SELECT count(*) FROM pg_database WHERE datname = '{}';", a.db));
        check("a drop of the database: 423, and it is there", r == Err(("423 Locked", "removal_running".to_string())) && there == ["1"], (r.map(|_| ()), there), &mut fails);

        let r = removing.join().unwrap();
        holder.join().unwrap();
        check("the two are deleted, nobody else", r.as_ref().is_ok_and(|v| v["users"]["deleted"] == 2) && !a.has(STRANGER) && !a.has(OTHER) && PEOPLE.iter().all(|p| a.has(p)), (&r, a.rows()), &mut fails);
        let dump = Path::new(&ws).join(r.as_ref().ok().and_then(|v| v["dump"].as_str()).unwrap_or("none"));
        let mode = std::fs::metadata(&dump).map(|m| m.permissions().mode() & 0o777);
        check("its dump is this user's only, a sandboxed agent in the workspace or not", mode.as_ref().is_ok_and(|m| *m == 0o600), mode.map(|m| format!("{m:o}")).map_err(|e| e.to_string()), &mut fails);
    });
    crate::sql::SANDBOXED_FOLDERS.lock().unwrap().clear();
    check("the switched-off App's layer stayed as it was", door_config::kept(c.id).is_ok_and(|k| k.is_some()) && door_config::for_app(b.id).is_none(), "", &mut fails);
    let grant = json!({ "subjectKind": "principal", "subjectId": STRANGER, "kind": "app", "targetId": a.svc, "rooms": [] });
    let g = crate::skin_routes::handle_grants_post(grant.to_string().as_bytes(), "owner");
    check("done: the grant goes through", g.status.starts_with("200"), &g.body, &mut fails);

    // ── a disk the dump would fill: refused whatever the guard's mode ──
    a.person_in_postgres("ffffffff-ffff-4fff-8fff-ffffffffffff");
    let before = a.rows();
    {
        use k2_core::disk_guard::{fake, Mode, RawStat};
        let _disk = fake::install(home.path(), "9:8", "/fake", RawStat::sized(100 << 30, 1 << 20), Some(Mode::Warn));
        let r = a.call(SYNC_USERS, json!({ "removeUnknown": "1" }));
        check("the guard only warns here: still nobody is deleted without room for the dump", r.as_ref().is_err_and(|e| e.contains("nobody was deleted")) && a.rows() == before, (&r, a.rows()), &mut fails);
    }
    assert!(fails.is_empty(), "{} check(s) failed:\n{}", fails.len(), fails.join("\n"));
}

#[test]
#[ignore = "runs only with REALPG_COMPAT=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_an_app_that_leaves_takes_no_one_with_it() {
    assert_eq!(std::env::var("REALPG_COMPAT").as_deref(), Ok("1"), "REALPG_COMPAT=1 marks the throwaway job");
    let (srv, _stop) = Server::start(5474, "rml");
    let home = crate::test_support::TempHome::new();
    let _g = crate::sql::sql_server_test_lock();
    k2_core::db::init_for_tests();
    crate::vault::ensure_test_vault();
    let mut fails = Vec::new();
    let a = in_use(srv, home.path(), "rml-a");
    a.call(SYNC_USERS, json!({ "removeUnknown": "1" })).expect("only the App's people to begin with");
    let sync = || crate::sql::routes::with_test_ops(srv, || users_sync::sync_database(&a.db)).expect("a sync");
    let e = beside(&a, "rml-e");
    e.import(&PEOPLE);
    e.call(ON, json!({ "db": e.db })).expect("on for the second App");

    // ── she leaves the first App, and before that is written the second
    // App leaves the database: she was still its user, so she stays ──
    let ann = PEOPLE[0];
    for gone in ["forgotten", "uninstalled"] {
        off_the_app(&a, ann);
        let before = a.rows();
        if gone == "forgotten" {
            e.call(OFF, json!({ "forget": true })).expect("forget the second App's layer");
        } else {
            crate::sql::routes::with_test_ops(srv, || super::super::routes::forget_for_uninstall(e.id, &e.svc));
        }
        sync();
        check(&format!("{gone}: she stays, with her rows"), a.has(ann) && a.rows() == before, (a.rows(), &before), &mut fails);
        e.call(ON, json!({ "db": e.db })).expect("on again for the second App");
        a.import(&[ann]);
    }
    assert!(fails.is_empty(), "{} check(s) failed:\n{}", fails.len(), fails.join("\n"));
}
