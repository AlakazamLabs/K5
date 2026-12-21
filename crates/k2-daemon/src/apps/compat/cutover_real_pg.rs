//! Real Postgres: moving an App that already has people onto the layer,
//! and switching the layer off and on again. An App's tables refer to
//! `auth.users` with `ON DELETE CASCADE`, so a person wrongly deleted there
//! takes their memberships and profile along.
//!
//! - Turning the layer on over a database that holds people the App's user
//!   store doesn't have changes nothing and says how many.
//! - A later sync deletes whom K2 removed, and nobody else; an App that ran
//!   before this rule goes on at its next start.
//! - Off keeps the settings and puts none of them in force; on brings them
//!   back.
//!
//! `#[ignore]`: runs only with REALPG_COMPAT=1 and Postgres binaries
//! (`REALPG_BIN`), on a compute node.

use std::collections::HashMap;

use k2_core::deploy::store;
use k2_core::published_services as ps;
use k2_core::skin;
use serde_json::{json, Value as J};

use super::routes::{ISSUERS, ISSUER_ADD, OFF, ON, SET, STATUS, SYNC_USERS};
use super::{door_config, users_sync};
use crate::apps::runtime_notes::{captured, Captured};
use crate::caller_who::Who;
use crate::sql::secrets::FileSecretStore;
use crate::test_pg::{check, Server};
use k2_sql::import_supabase::standin;

#[path = "removal_dump_real_pg.rs"]
mod removal_dump;
#[path = "removal_marks_real_pg.rs"]
mod removal_marks;
#[path = "removal_guard_real_pg.rs"]
mod removal_guard;
#[path = "removal_race_real_pg.rs"]
mod removal_race;
#[path = "going_back_real_pg.rs"]
mod going_back;
#[path = "removal_drop_real_pg.rs"]
mod removal_drop;

const PORT: u16 = 5467;
const PEOPLE: [&str; 3] = ["aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa", "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb", "cccccccc-cccc-4ccc-8ccc-cccccccccccc"];
const STRANGER: &str = "dddddddd-dddd-4ddd-8ddd-dddddddddddd";

struct App {
    srv: &'static Server,
    id: &'static str,
    ws: String,
    svc: String,
    db: String,
}

impl App {
    fn new(srv: &'static Server, home: &std::path::Path, id: &'static str) -> App {
        let ws = format!("ws-{id}-{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let path = home.join(&ws);
        std::fs::create_dir_all(&path).unwrap();
        let svc = {
            let h = k2_core::db::shared();
            let conn = h.lock();
            conn.execute("INSERT INTO projects (id, name, path, handle) VALUES (?1, ?1, ?2, ?1)", rusqlite::params![ws, path.to_string_lossy()]).unwrap();
            let s = ps::insert(&conn, &ws, id, "node s.js", "/tmp", 4350, "local", "stopped", "cmd", "").unwrap();
            let new = store::NewApp { app_id: id, service_id: &s.id, seed_id: None, owner_workspace: &ws, isolation: "process", memory_limit_bytes: None, front_port: 0, created_by: "owner" };
            store::insert_app(&conn, &new).unwrap();
            s.id
        };
        k2_core::workspace::settings::set_agents_can_manage_skin(&path.to_string_lossy(), true).unwrap();
        let db = crate::sql::ops::create_database(srv, &FileSecretStore::default(), &ws, 1, None, None).expect("create db")["name"].as_str().expect("name").to_string();
        App { srv, id, ws, svc, db }
    }

    /// As `k2 db import supabase` leaves it, by the import's own statements:
    /// the roles, the `auth` schema with the dump's people, the App's own
    /// tables referring to them.
    fn with_people(&self, people: &[&str]) {
        self.srv.su("postgres", &standin::roles_sql());
        self.srv.su(&self.db, &standin::auth_sql(&format!("{}_migrator", self.db), &format!("{}_agent", self.db)));
        self.mig(
            "CREATE TABLE public.memberships (id serial PRIMARY KEY, user_id uuid NOT NULL REFERENCES auth.users(id) ON DELETE CASCADE, org text NOT NULL);\n\
             CREATE TABLE public.profiles (user_id uuid PRIMARY KEY REFERENCES auth.users(id) ON DELETE CASCADE, name text NOT NULL);",
        );
        for p in people {
            self.person_in_postgres(p);
        }
    }

    fn person_in_postgres(&self, id: &str) {
        self.srv.su(&self.db, &format!("INSERT INTO auth.users (id, email) VALUES ('{id}', '{}@example.com');", &id[..4]));
        self.mig(&format!(
            "INSERT INTO public.memberships (user_id, org) VALUES ('{id}', 'one'), ('{id}', 'two');\nINSERT INTO public.profiles VALUES ('{id}', 'p');"
        ));
    }

    fn mig(&self, sql: &str) -> Vec<String> {
        self.srv.script(&format!("{}_migrator", self.db), &self.db, sql).unwrap_or_else(|e| panic!("{e}\n{sql}"))
    }

    /// `people|memberships|profiles`.
    fn rows(&self) -> String {
        self.mig("SELECT (SELECT count(*) FROM auth.users) || '|' || (SELECT count(*) FROM public.memberships) || '|' || (SELECT count(*) FROM public.profiles);").join("")
    }

    /// What a dump holds of `auth.users`.
    fn people_in(&self, dump: &std::path::Path) -> Result<String, String> {
        crate::test_pg::run(&format!("{}/pg_restore", crate::test_pg::bin()), &["--data-only", "--schema=auth", "-t", "users", "-f", "-", &dump.to_string_lossy()], &[], None)
    }

    fn has(&self, id: &str) -> bool {
        self.mig(&format!("SELECT count(*) FROM auth.users WHERE id = '{id}';")) == ["1"]
    }

    fn door_login(&self) -> Vec<String> {
        self.srv.su("postgres", &format!("SELECT rolcanlogin FROM pg_roles WHERE rolname = '{}_authenticator';", self.db))
    }

    fn call(&self, path: &str, mut body: J) -> Result<J, String> {
        body["app"] = json!(self.id);
        self.call_as(&Who::Owner, path, body)
    }

    fn call_as(&self, who: &Who, path: &str, body: J) -> Result<J, String> {
        let q = HashMap::from([("app".to_string(), self.id.to_string())]);
        crate::sql::routes::with_test_ops(self.srv, || super::routes::handle(path, who, body.to_string().as_bytes(), &q)).map_err(|r| format!("{} {}: {}", r.status, r.code, r.hint))
    }

    /// `k2 app user import --apply` with these ids.
    fn import(&self, people: &[&str]) {
        let lines: String = people.iter().map(|p| format!("{}\n", json!({ "id": p, "email": format!("{}@example.com", &p[..4]) }))).collect();
        let (rows, bad) = skin::import::parse_jsonl(&lines, 1_700_000_000);
        let o = skin::import::Options { app: &self.svc, role: None, apply: true, agent_workspace: None, actor: "owner", reserved: &[] };
        let r = skin::import::import(&rows, &bad, o).expect("the import");
        assert_eq!(r["written"], true, "{r}");
    }

    fn username(&self, id: &str) -> String {
        skin::list_principals().unwrap().into_iter().find(|p| p.id == id).map(|p| p.username).expect("in the store")
    }

    /// One round of the daemon's background pass.
    fn round(&self) {
        crate::sql::routes::with_test_ops(self.srv, users_sync::round);
    }
}

fn notices_about(db: &str) -> Vec<String> {
    captured()
        .into_iter()
        .filter_map(|c| match c {
            Captured::Notice { title, body } if title.contains(db) || body.contains(db) => Some(body),
            _ => None,
        })
        .collect()
}

#[test]
#[ignore = "runs only with REALPG_COMPAT=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_a_cutover_deletes_nobody_k2_did_not_remove() {
    assert_eq!(std::env::var("REALPG_COMPAT").as_deref(), Ok("1"), "REALPG_COMPAT=1 marks the throwaway job");
    let (srv, _stop) = Server::start(PORT, "cut");
    let home = crate::test_support::TempHome::new();
    let _g = crate::sql::sql_server_test_lock();
    k2_core::db::init_for_tests();
    crate::vault::ensure_test_vault();
    let major = srv.major();
    {
        let h = k2_core::db::shared();
        let conn = h.lock();
        for t in ["sql_grants", "sql_server", "sql_clusters", "sql_databases", "app_compat", "app_identity_issuers"] {
            conn.execute(&format!("DELETE FROM {t}"), []).unwrap();
        }
        conn.execute("INSERT INTO sql_server (id, status, installed_major, listen, updated_at) VALUES (1, 'running', ?1, 'localhost', 1)", [major as i64]).unwrap();
    }
    let mut fails = Vec::new();

    // ── 1. on before the people are imported: nothing changes ──
    let a = App::new(srv, home.path(), "cut-a");
    a.with_people(&PEOPLE);
    let on = json!({ "db": a.db });
    let r = a.call(ON, on.clone());
    let told = r.as_ref().err().cloned().unwrap_or_default();
    check("on over people the store doesn't have is refused", told.starts_with("409 compat_unknown_people: "), &r, &mut fails);
    check("it says how many, and both ways on", told.contains("3 people") && told.contains("app user import cut-a") && told.contains("--remove-unknown"), &told, &mut fails);
    check("nobody is gone, nor what refers to them", a.rows() == "3|6|3", a.rows(), &mut fails);
    check("no other step ran: no door login, the layer off", a.door_login().is_empty() && door_config::for_app(a.id).is_none(), a.door_login(), &mut fails);
    let r = a.call(ON, json!({ "db": a.db, "removeUnknown": "2" }));
    check("a count that isn't the one there changes nothing", r.is_err() && a.rows() == "3|6|3", (&r, a.rows()), &mut fails);

    // ── 2. the people first, then on ──
    a.import(&PEOPLE);
    let r = a.call(ON, on.clone());
    check("after the import: on, everyone and everything still there", r.as_ref().is_ok_and(|v| v["users"]["deleted"] == 0) && a.rows() == "3|6|3", (&r, a.rows()), &mut fails);

    // ── 3. later syncs: a removal K2 made, and someone it doesn't know ──
    a.round();
    a.person_in_postgres(STRANGER);
    assert!(skin::remove_principal(&a.username(PEOPLE[2])).unwrap(), "removed in the store");
    let new = skin::add_principal_for_app("cut-new", Some("cut-new@example.com"), &a.svc, None, "owner").unwrap().id;
    a.round();
    check("someone removed in the store is deleted, with what refers to them", !a.has(PEOPLE[2]) && a.rows() == "4|6|3", a.rows(), &mut fails);
    check("someone the store doesn't know stays", a.has(STRANGER), a.rows(), &mut fails);
    check("and the sync went on: the new person is there", a.has(&new), a.rows(), &mut fails);
    check("the owner hears it once", notices_about(&a.db).len() == 1 && notices_about(&a.db)[0].contains("1 person"), notices_about(&a.db), &mut fails);
    skin::add_principal_for_app("cut-new2", Some("cut-new2@example.com"), &a.svc, None, "owner").unwrap();
    a.round();
    let sync = a.call(SYNC_USERS, json!({}));
    check("a sync by hand leaves them too, and says so", a.has(STRANGER) && sync.as_ref().is_ok_and(|v| v["warnings"].to_string().contains("1 person")), &sync, &mut fails);
    check("still one notice", notices_about(&a.db).len() == 1, notices_about(&a.db), &mut fails);
    let st = a.call(STATUS, json!({}));
    check("status names them", st.as_ref().is_ok_and(|v| v["warnings"].to_string().contains("1 person")), &st, &mut fails);
    let r = a.call(SYNC_USERS, json!({ "removeUnknown": "2" }));
    check("sync with another count is refused", r.as_ref().err().is_some_and(|e| e.starts_with("409 compat_unknown_people")) && a.has(STRANGER), &r, &mut fails);
    let r = a.call(SYNC_USERS, json!({ "removeUnknown": "1" }));
    check("with the count there, they are removed", r.as_ref().is_ok_and(|v| v["users"]["deleted"] == 1) && !a.has(STRANGER), (&r, a.rows()), &mut fails);
    let dump = r.as_ref().ok().and_then(|v| v["dump"].as_str()).unwrap_or("no dump").to_string();
    let listed = a.people_in(&home.path().join(&a.ws).join(&dump));
    check("after a dump that holds them, and the answer names it", listed.as_ref().is_ok_and(|s| s.contains(STRANGER)) && r.as_ref().is_ok_and(|v| v["note"].to_string().contains(&dump)), (&dump, listed.as_ref().map(|s| s.len())), &mut fails);

    // ── 4. the App's users can't be read (its service has another
    // id, or the store was put back): nobody K2 didn't remove is deleted ──
    let before = a.rows();
    let set_service = |svc: &str| {
        let h = k2_core::db::shared();
        let c = h.lock();
        c.execute("UPDATE apps SET service_id = ?1 WHERE app_id = ?2", [svc, a.id]).expect("the App's service")
    };
    set_service("svc-made-again");
    let w = crate::sql::routes::with_test_ops(srv, || users_sync::sync_database(&a.db));
    check("a store that lists nobody deletes nobody", w.is_ok() && a.rows() == before, (format!("{w:?}"), a.rows(), &before), &mut fails);
    set_service(&a.svc);

    // ── 5. an App that ran before this rule: its next start isn't stopped ──
    a.person_in_postgres(STRANGER);
    skin::add_principal_for_app("cut-new3", Some("cut-new3@example.com"), &a.svc, None, "owner").unwrap();
    let w = crate::sql::routes::with_test_ops(srv, || users_sync::sync_database(&a.db));
    check("an App in use: its sync goes on beside someone unknown", w.as_ref().is_ok_and(|w| w.inserted == 1 && w.deleted == 0) && a.has(STRANGER), format!("{w:?}"), &mut fails);
    a.mig(&format!("DELETE FROM auth.users WHERE id = '{STRANGER}';"));

    // ── 6. off keeps the settings, none in force; on brings them back ──
    for (key, value) in [("origins", "https://app.example.com"), ("anon", "on"), ("max-rows", "77"), ("sub", "user")] {
        a.call(SET, json!({ "key": key, "value": value })).expect(key);
    }
    a.call(ISSUER_ADD, json!({ "key": "phone", "issuer": "https://issuer.example.com", "audience": "aud", "jwks": "https://issuer.example.com/jwks" })).expect("issuer");
    let was = door_config::for_app(a.id).expect("on");
    let off = a.call(OFF, json!({}));
    let live = || {
        let h = k2_core::db::shared();
        let c = h.lock();
        ["app_compat", "app_identity_issuers"].map(|t| c.query_row(&format!("SELECT count(*) FROM {t} WHERE app_id = ?1"), [a.id], |r| r.get::<_, i64>(0)).unwrap())
    };
    check("off: nothing in force (no settings, no issuer, no door login)", off.is_ok() && live() == [0, 0] && a.door_login() == ["f"] && door_config::for_app(a.id).is_none(), (&off, live(), a.door_login()), &mut fails);
    let issuers = a.call(ISSUERS, json!({}));
    check("off: no issuer is trusted", issuers.as_ref().is_ok_and(|v| v["issuers"] == json!([])), &issuers, &mut fails);
    let st = a.call(STATUS, json!({})).expect("status");
    check("off: status names what is kept, and how to forget it", st["on"] == false && st["kept"]["database"] == a.db.as_str() && st["kept"]["issuers"] == json!(["phone"]) && st["note"].to_string().contains("--forget"), &st, &mut fails);
    let agent = Who::Agent { project_id: a.ws.clone(), session_id: "s".into() };
    let opens = json!(["anon on", "origins https://app.example.com", "issuers phone"]);
    let r = a.call_as(&agent, ON, json!({ "app": a.id, "db": a.db }));
    let c = door_config::for_app(a.id);
    check(
        "an agent turns it on again: the App's settings are back, what opens it to more callers isn't in force",
        c.as_ref().is_some_and(|c| !c.anon && c.origins.is_empty() && c.limits.max_rows == 77 && c.sub_mode == was.sub_mode) && live() == [1, 0],
        (&c, live(), &r),
        &mut fails,
    );
    check("and the answer names it, with what a person runs", r.as_ref().is_ok_and(|v| v["leftOff"]["settings"] == opens && v["note"].to_string().contains(&format!("compat on {} --db {}", a.id, a.db))), &r, &mut fails);
    let st = a.call(STATUS, json!({}));
    check("status names it too", st.as_ref().is_ok_and(|v| v["on"] == true && v["leftOff"]["settings"] == opens && v["note"].to_string().contains("compat on")), &st, &mut fails);
    let q = HashMap::from([(super::routes::BY_CARD.to_string(), "1".to_string())]);
    let r = crate::sql::routes::with_test_ops(srv, || super::routes::handle(ON, &Who::Owner, json!({ "app": a.id, "db": a.db }).to_string().as_bytes(), &q)).map_err(|r| r.hint);
    check("a card a person allows opens none of it either", r.as_ref().is_ok_and(|v| v["leftOff"]["settings"] == opens) && live() == [1, 0], &r, &mut fails);
    a.call_as(&agent, OFF, json!({ "app": a.id })).expect("off again");
    let r = a.call(ON, on.clone());
    let back = door_config::for_app(a.id);
    check("a person turns it on: every setting is back as it was", back.as_ref() == Some(&was) && live() == [1, 1], (&back, &was), &mut fails);
    check("and sees in the answer what that opens", r.as_ref().is_ok_and(|v| v["broughtBack"]["opened"] == opens && v["note"].to_string().contains("opens the App's data") && v.get("leftOff").is_none()), &r, &mut fails);

    // ── 7. someone removed while it was off; then forget for good ──
    a.call(OFF, json!({})).expect("off");
    assert!(skin::remove_principal("cut-new3").unwrap());
    let before = a.rows();
    let r = a.call(ON, on.clone());
    check("on never deletes: someone removed meanwhile stops it, and is named as removed", r.as_ref().err().is_some_and(|e| e.contains("1 person") && e.contains("removed in ")) && a.rows() == before, &r, &mut fails);
    let r = a.call(ON, json!({ "db": a.db, "removeUnknown": "1" }));
    check("with the flag it goes on", r.as_ref().is_ok_and(|v| v["users"]["deleted"] == 1), &r, &mut fails);
    let r = a.call(OFF, json!({ "forget": true }));
    let st = a.call(STATUS, json!({})).expect("status");
    check("off --forget keeps nothing", r.is_ok() && st["on"] == false && st.get("kept").is_none(), (&r, &st), &mut fails);
    let r = a.call(ON, on.clone());
    let fresh = door_config::for_app(a.id);
    check("on after it starts from the defaults", r.is_ok() && fresh.as_ref().is_some_and(|c| !c.anon && c.origins.is_empty() && c.limits.max_rows == 1000) && live() == [1, 0], (&r, &fresh), &mut fails);

    // ── 8. on with another database: the App's settings, not the old
    // database's reach ──
    a.call(SET, json!({ "key": "anon", "value": "on" })).expect("anon");
    a.call(SET, json!({ "key": "origins", "value": "https://app.example.com" })).expect("origins");
    a.call(OFF, json!({})).expect("off");
    let second = crate::sql::ops::create_database(srv, &FileSecretStore::default(), &a.ws, 5, Some("cut-second"), None).expect("a second db")["name"].as_str().unwrap().to_string();
    let r = a.call(ON, json!({ "db": second }));
    let c = door_config::for_app(a.id);
    check(
        "another database: origins back, the anon lane not, and both said",
        c.as_ref().is_some_and(|c| c.database == second && !c.anon && c.origins == ["https://app.example.com"] && c.authenticator == format!("{second}_authenticator")) && r.as_ref().is_ok_and(|v| v["leftOff"]["settings"] == json!(["anon on"]) && v["leftOff"]["command"].to_string().contains("compat set cut-a anon on")),
        (&r, &c),
        &mut fails,
    );
    a.call(SET, json!({ "key": "anon", "value": "off" })).expect("anon off");
    let st = a.call(STATUS, json!({}));
    check("a setting decided anew no longer waits", st.as_ref().is_ok_and(|v| v.get("leftOff").is_none()), &st, &mut fails);
    assert!(fails.is_empty(), "{} check(s) failed:\n{}", fails.len(), fails.join("\n"));
}
