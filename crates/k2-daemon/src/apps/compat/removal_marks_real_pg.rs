//! Real Postgres: whom K2 may delete from `auth.users`, over time and beside
//! other Apps. A removal K2 made is an order for one delete: it must not
//! come back for someone who is there for another reason later. And who may
//! ask for a delete, and who hears of it.

use super::removal_dump::{dumps, files, in_use};
use super::*;
use crate::apps::runtime_notes::NOTICES_FAIL;

/// A second App of the same workspace, on the same database.
pub(super) fn beside(a: &App, id: &'static str) -> App {
    let h = k2_core::db::shared();
    let conn = h.lock();
    let s = ps::insert(&conn, &a.ws, id, "node s.js", "/tmp", 4351, "local", "stopped", "cmd", "").unwrap();
    let new = store::NewApp { app_id: id, service_id: &s.id, seed_id: None, owner_workspace: &a.ws, isolation: "process", memory_limit_bytes: None, front_port: 0, created_by: "owner" };
    store::insert_app(&conn, &new).unwrap();
    App { srv: a.srv, id, ws: a.ws.clone(), svc: s.id, db: a.db.clone() }
}

fn marks(a: &App) -> usize {
    skin::compat::removals(std::slice::from_ref(&a.svc)).unwrap().len()
}

pub(super) fn off_the_app(a: &App, id: &str) {
    assert!(skin::delete_grant_by_key("principal", id, "app", &a.svc).unwrap(), "{id} was no user of {}", a.id);
}

#[test]
#[ignore = "runs only with REALPG_COMPAT=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_a_removal_is_carried_out_once() {
    assert_eq!(std::env::var("REALPG_COMPAT").as_deref(), Ok("1"), "REALPG_COMPAT=1 marks the throwaway job");
    let (srv, _stop) = Server::start(5471, "rmk");
    let home = crate::test_support::TempHome::new();
    let _g = crate::sql::sql_server_test_lock();
    k2_core::db::init_for_tests();
    crate::vault::ensure_test_vault();
    let mut fails = Vec::new();
    let a = in_use(srv, home.path(), "rmk-a");
    a.call(SYNC_USERS, json!({ "removeUnknown": "1" })).expect("only the App's people to begin with");
    let sync = || crate::sql::routes::with_test_ops(srv, || users_sync::sync_database(&a.db)).expect("a sync");
    let [ann, bob, cy] = PEOPLE;

    // ── two Apps on one database: a person leaves one, and later the other
    // App's layer is forgotten ──
    let b = beside(&a, "rmk-b");
    b.import(&[ann, bob]);
    b.call(ON, json!({ "db": b.db })).expect("on for the second App");
    off_the_app(&a, ann);
    check("the removal waits for a sync", marks(&a) == 1, marks(&a), &mut fails);
    sync();
    check("she stays, as the other App's user, and the removal is carried out", a.has(ann) && marks(&a) == 0, (a.rows(), marks(&a)), &mut fails);
    b.call(OFF, json!({ "forget": true })).expect("forget the second App's layer");
    let before = a.rows();
    sync();
    check("the other App's layer forgotten: she stays, with her rows", a.has(ann) && a.rows() == before, (a.rows(), &before), &mut fails);

    // ── a removal that still waits when the layer is forgotten, or the App
    // is uninstalled ──
    for gone in ["forgotten", "uninstalled"] {
        b.call(ON, json!({ "db": b.db })).expect("on again");
        b.call(OFF, json!({})).expect("off, its settings kept");
        off_the_app(&b, ann);
        sync();
        check(&format!("{gone}: switched off, the removal waits"), marks(&b) == 1 && a.has(ann), marks(&b), &mut fails);
        if gone == "forgotten" {
            b.call(OFF, json!({ "forget": true })).expect("forget");
        } else {
            crate::sql::routes::with_test_ops(srv, || super::super::routes::forget_for_uninstall(b.id, &b.svc));
        }
        check(&format!("{gone}: none waits any more"), marks(&b) == 0, marks(&b), &mut fails);
        b.import(&[ann]);
    }
    sync();
    check("ann is still there", a.has(ann) && a.rows() == before, (a.rows(), &before), &mut fails);

    // ── the dump of a --remove-unknown put back: who is in it stays ──
    a.call(OFF, json!({})).expect("off");
    off_the_app(&a, bob);
    let full = a.rows();
    let n = crate::sql::routes::with_test_ops(srv, || users_sync::unlisted(&a.db, &a.ws, Some(&a.svc))).expect("who is unknown").ids.len();
    let r = a.call(ON, json!({ "db": a.db, "removeUnknown": n.to_string() })).expect("on, without them");
    check("the removed person is deleted, and no removal waits", !a.has(bob) && marks(&a) == 0, (&r, marks(&a)), &mut fails);
    let ws = home.path().join(&a.ws);
    let restore = |dump: &str| crate::sql::routes::with_test_ops(srv, || crate::sql::ops::restore_db(srv, &FileSecretStore::default(), &a.ws, Some(&a.db), &ws.to_string_lossy(), dump)).map_err(|e| e.hint().to_string());
    let back = restore(r["dump"].as_str().expect("its dump"));
    check("the dump put back: everyone is there", back.is_ok() && a.rows() == full, (&back, a.rows(), &full), &mut fails);
    sync();
    sync();
    check("and no later sync takes them again", a.has(bob) && a.rows() == full, (a.rows(), &full), &mut fails);

    // ── a removal that no sync carried out yet, then a restore ──
    let dump = crate::sql::routes::with_test_ops(srv, || crate::sql::ops::dump(srv, &FileSecretStore::default(), &a.ws, &ws.to_string_lossy(), None)).expect("a dump").0["path"].as_str().unwrap().to_string();
    off_the_app(&a, cy);
    check("cy's removal waits", marks(&a) == 1, marks(&a), &mut fails);
    let back = restore(&dump);
    check("a restore clears the removals from before it", back.is_ok() && marks(&a) == 0, (&back, marks(&a)), &mut fails);
    sync();
    check("cy, back with the dump, stays", a.has(cy) && a.rows() == full, (a.rows(), &full), &mut fails);
    assert!(fails.is_empty(), "{} check(s) failed:\n{}", fails.len(), fails.join("\n"));
}

#[test]
#[ignore = "runs only with REALPG_COMPAT=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_who_may_remove_people_and_who_hears_of_it() {
    assert_eq!(std::env::var("REALPG_COMPAT").as_deref(), Ok("1"), "REALPG_COMPAT=1 marks the throwaway job");
    let (srv, _stop) = Server::start(5472, "rmw");
    let home = crate::test_support::TempHome::new();
    let _g = crate::sql::sql_server_test_lock();
    k2_core::db::init_for_tests();
    crate::vault::ensure_test_vault();
    let mut fails = Vec::new();
    let a = in_use(srv, home.path(), "rmw-a");
    let dir = dumps(&a, home.path());
    let other = "eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee";

    // ── the refusal says how to see who they are, not a command to paste ──
    let r = a.call(SYNC_USERS, json!({ "removeUnknown": "7" })).expect_err("another number");
    check("first how to list them, and no finished delete", r.contains("app compat status rmw-a --db") && r.contains("--unknown") && !r.contains("--remove-unknown 1"), &r, &mut fails);
    let list = |who: &Who| {
        let q = HashMap::from([("app".to_string(), a.id.to_string()), ("unknown".to_string(), "1".to_string())]);
        crate::sql::routes::with_test_ops(srv, || super::super::routes::handle(STATUS, who, b"", &q)).map_err(|r| r.hint)
    };
    let agent = Who::Agent { project_id: a.ws.clone(), session_id: "s".into() };
    let l = list(&agent);
    check("the list names the one, with the e-mail", l.as_ref().is_ok_and(|v| v["unknown"] == 1 && v["people"][0]["id"] == STRANGER && v["people"][0]["email"] == "dddd@example.com"), &l, &mut fails);

    // ── a card never does it, nor opens anything: the handlers say so ──
    let by_card = |path: &str, mut body: J| {
        body["app"] = json!(a.id);
        let q = HashMap::from([(super::super::routes::BY_CARD.to_string(), "1".to_string())]);
        crate::sql::routes::with_test_ops(srv, || super::super::routes::handle(path, &Who::Owner, body.to_string().as_bytes(), &q)).map(|v| v.to_string()).map_err(|r| (r.status, r.code.to_string()))
    };
    let no = Err((403, k2_core::deploy::codes::OWNER_ONLY.to_string()));
    for (path, body) in [
        (SYNC_USERS, json!({ "removeUnknown": "1" })),
        (ON, json!({ "db": a.db, "removeUnknown": "1" })),
        (SET, json!({ "key": "anon", "value": "on" })),
        (SET, json!({ "key": "service-key-public", "value": "on" })),
        (SET, json!({ "key": "unknown-email", "value": "authenticated" })),
        (SET, json!({ "key": "origins", "value": "https://new.example.com" })),
        (ISSUER_ADD, json!({ "key": "k", "issuer": "https://i.example.com", "audience": "a", "jwks": "https://i.example.com/jwks" })),
    ] {
        let r = by_card(path, body.clone());
        check(&format!("by a card, refused: {path} {body}"), r == no, &r, &mut fails);
    }
    let r = by_card(SET, json!({ "key": "max-rows", "value": "50" }));
    check("a card may still do what opens nothing", r.is_ok(), &r, &mut fails);
    check("nobody is gone, nothing is open, no dump was made", a.has(STRANGER) && door_config::for_app(a.id).is_some_and(|c| !c.anon && c.origins.is_empty()) && files(&dir).is_empty(), files(&dir), &mut fails);

    // ── the App's own agent may; the owner hears of it once ──
    let heard = || notices_about(a.id).into_iter().filter(|n| n.contains("deleted 1 person")).collect::<Vec<_>>();
    let r = a.call_as(&agent, SYNC_USERS, json!({ "app": a.id, "removeUnknown": "1" }));
    check("the App's agent removes them itself", r.as_ref().is_ok_and(|v| v["users"]["deleted"] == 1) && !a.has(STRANGER), &r, &mut fails);
    let dump = r.as_ref().ok().and_then(|v| v["dump"].as_str()).unwrap_or("none").to_string();
    let by = super::super::super::routes::actor(&agent);
    check("the owner hears once: which App, how many, by whom, where the dump is", heard().len() == 1 && heard()[0].contains(a.id) && heard()[0].contains(&by) && heard()[0].contains(&format!("db restore {dump} --db {}", a.db)), (heard(), &by), &mut fails);

    // ── the notice about unknown people is told when it is filed, not before ──
    let about = || notices_about(&a.db).into_iter().filter(|n| n.contains("didn't remove")).count();
    let sync = || crate::sql::routes::with_test_ops(srv, || users_sync::sync_database(&a.db)).expect("a sync");
    let before = about();
    a.person_in_postgres(STRANGER);
    NOTICES_FAIL.store(true, std::sync::atomic::Ordering::SeqCst);
    sync();
    NOTICES_FAIL.store(false, std::sync::atomic::Ordering::SeqCst);
    check("it couldn't be filed", about() == before, about(), &mut fails);
    sync();
    sync();
    check("so the next sync files it, once", about() == before + 1, about(), &mut fails);

    // ── never written yet: sync-users answers as on does ──
    {
        let h = k2_core::db::shared();
        h.lock().execute("UPDATE app_compat SET users_synced_at = NULL", []).unwrap();
    }
    let r = a.call(SYNC_USERS, json!({}));
    check("a first write by hand over unknown people: 409, with their list", r.as_ref().is_err_and(|e| e.starts_with("409 compat_unknown_people") && e.contains("--unknown")), &r, &mut fails);

    // ── while the dump runs, one of two becomes a user of an App whose layer
    // is switched off here: nobody is deleted ──
    a.person_in_postgres(other);
    let c = beside(&a, "rmw-c");
    c.import(&[PEOPLE[0]]);
    let held = a.rows();
    {
        // Its layer on this database, switched off.
        let h = k2_core::db::shared();
        h.lock()
            .execute(
                "INSERT INTO app_compat_kept (app_id, database_id, database_name, authenticator_role, authenticator_secret_ref, claims_key_ref, created_by, created_at, updated_at, kept_at, kept_by) \
                 SELECT ?1, database_id, database_name, authenticator_role, authenticator_secret_ref, claims_key_ref, created_by, 1, 1, 1, 'owner' FROM app_compat WHERE app_id = ?2",
                [c.id, a.id],
            )
            .unwrap();
    }
    std::thread::scope(|s| {
        let holder = s.spawn(|| a.mig("BEGIN; LOCK TABLE public.memberships IN ACCESS EXCLUSIVE MODE; SELECT pg_sleep(6); COMMIT;"));
        std::thread::sleep(std::time::Duration::from_millis(500));
        let removing = s.spawn(|| a.call(SYNC_USERS, json!({ "removeUnknown": "2" })));
        let mut waits = false;
        while !waits && !removing.is_finished() {
            waits = a.call(STATUS, json!({})).is_ok_and(|v| v["removing"]["says"].as_str().is_some_and(|s| s.contains("waiting for a lock")));
        }
        check("the dump waits", waits && !holder.is_finished(), "", &mut fails);
        c.import(&[other]);
        let r = removing.join().unwrap();
        check("she is an App's user now: nobody is deleted", r.as_ref().is_err_and(|e| e.starts_with("409 compat_unknown_people") && e.contains("1 person")), &r, &mut fails);
    });
    check("both are still there", a.has(other) && a.has(STRANGER) && a.rows() == held, (a.rows(), &held), &mut fails);
    assert!(fails.is_empty(), "{} check(s) failed:\n{}", fails.len(), fails.join("\n"));
}
