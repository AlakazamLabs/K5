//! Real Postgres, the daemon's own watcher threads: the queries K2 runs in
//! App databases end at their limits, and its writes arrive. Prints how long
//! they took.
//!
//! `#[ignore]`: runs only with REALPG_COMPAT=1 and Postgres binaries
//! (`REALPG_BIN`), on a compute node.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use k2_core::deploy::store;
use k2_core::published_services as ps;
use k2_core::skin;
use serde_json::json;

use super::{door, http::DoorRequest};
use crate::sql::compat_ops;
use crate::sql::secrets::FileSecretStore;
use crate::test_pg::{check, Server};

static PORT: k2_core::test_env::JobPort = k2_core::test_env::JobPort::new(5465);
/// Longer than the upkeep's limits.
const HELD: Duration = Duration::from_secs(40);
/// A round is every 2 s; a few of them.
const SOON: Duration = Duration::from_secs(10);

struct App {
    id: String,
    ws: String,
    svc: String,
    db: String,
}

/// App `id` in a workspace of its own, its doors on, on a new database.
fn app(srv: &'static Server, home: &std::path::Path, id: &str) -> App {
    let ws = format!("ws-{id}-{}", &uuid::Uuid::new_v4().to_string()[..8]);
    let path = home.join(&ws);
    std::fs::create_dir_all(&path).unwrap();
    let svc = {
        let h = k2_core::db::shared();
        let conn = h.lock();
        conn.execute("INSERT INTO projects (id, name, path, handle) VALUES (?1, ?1, ?2, ?1)", rusqlite::params![ws, path.to_string_lossy()]).unwrap();
        let s = ps::insert(&conn, &ws, id, "node s.js", "/tmp", 4340, "local", "stopped", "cmd", "").unwrap();
        let new = store::NewApp { app_id: id, service_id: &s.id, seed_id: None, owner_workspace: &ws, isolation: "process", memory_limit_bytes: None, front_port: 0, created_by: "owner" };
        store::insert_app(&conn, &new).unwrap();
        s.id
    };
    let db = crate::sql::ops::create_database(srv, &FileSecretStore::default(), &ws, 1, None, None).expect("create db")["name"].as_str().expect("name").to_string();
    let on = crate::sql::routes::with_test_ops(srv, || {
        super::routes::handle(super::routes::ON, &crate::caller_who::Who::Owner, json!({ "app": id, "db": db }).to_string().as_bytes(), &HashMap::new())
    });
    assert!(on.is_ok(), "compat on: {:?}", on.err().map(|r| r.hint));
    App { id: id.to_string(), ws, svc, db }
}

/// How long until `done`, `most` at most.
fn until(most: Duration, done: impl Fn() -> bool) -> Option<Duration> {
    let t = Instant::now();
    while t.elapsed() < most {
        if done() {
            return Some(t.elapsed());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    None
}

/// What a test keeps until its end: the server, the home, the test lock.
type World = (&'static Server, crate::test_pg::Stop, crate::test_support::TempHome, k2_core::test_env::SerialGuard);

/// A throwaway server on `port`, on record as the cluster this daemon has.
fn world(port: u16) -> World {
    assert_eq!(std::env::var("REALPG_COMPAT").as_deref(), Ok("1"), "REALPG_COMPAT=1 marks the throwaway job");
    let (srv, stop) = Server::start(port, "wat");
    let home = crate::test_support::TempHome::new();
    let guard = crate::sql::sql_server_test_lock();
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
        // The watcher runs on threads of its own and connects to the port on
        // record: this server's.
        let mut cl = k2_sql::cluster::Cluster::layout(major, port, "created");
        cl.state = "online".into();
        k2_sql::cluster::record_in(&conn, &cl, true).unwrap();
    }
    (srv, stop, home, guard)
}

#[test]
#[ignore = "runs only with REALPG_COMPAT=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_queries_in_an_app_database_end_at_their_limit() {
    let (srv, _stop, home, _g) = world(*PORT);
    let (a, b) = (app(srv, home.path(), "lock-a"), app(srv, home.path(), "lock-b"));
    let mut fails = Vec::new();
    let person = |app: &App, name: &str| skin::add_principal_for_app(name, Some(&format!("{name}@example.com")), &app.svc, None, "owner").expect("person").id;
    let has = |app: &App, table: &str, key: &str, id: &str| srv.su(&app.db, &format!("SELECT count(*) FROM {table} WHERE {key} = '{id}';")) == ["1"];
    let ann = person(&a, "wat-ann");
    let bea = person(&b, "wat-bea");
    let bo = person(&b, "wat-bo");
    let pass = |name: &str| skin::create_app_session_token(name, &b.svc).expect("session");
    let (first, second) = (pass("wat-bea"), pass("wat-bo"));
    let live = |raw: &str| skin::resolve_skin_token(raw).is_some();
    let gone = person(&a, "wat-gone");
    let gone_pass = skin::create_app_session_token("wat-gone", &a.svc).expect("session");
    super::users_sync::spawn_watcher();
    let listed = until(Duration::from_secs(60), || has(&a, "auth.users", "id", &ann) && has(&b, "auth.sessions", "user_id", &bea) && has(&b, "auth.sessions", "user_id", &bo));
    assert!(listed.is_some(), "the watcher writes both databases");

    let sign_out = |id: &str| srv.script(&format!("{}_migrator", b.db), &b.db, &format!("DELETE FROM auth.sessions WHERE user_id = '{id}';")).expect("the DELETE");
    sign_out(&bea);
    let calm = until(Duration::from_secs(60), || !live(&first.raw));
    check("a sign-out", calm.is_some_and(|t| t < SOON), calm, &mut fails);

    // ── limits reached ──
    std::thread::scope(|s| {
        let held = Instant::now();
        let holder = s.spawn(|| {
            let sql = format!("BEGIN;\nLOCK TABLE auth.users IN ACCESS EXCLUSIVE MODE;\nSELECT pg_sleep({});\nCOMMIT;", HELD.as_secs());
            srv.script(&format!("{}_migrator", a.db), &a.db, &sql).expect("the lock")
        });
        let locked = || srv.su(&a.db, "SELECT count(*) FROM pg_locks l JOIN pg_class c ON c.oid = l.relation WHERE c.relname = 'users' AND l.mode = 'AccessExclusiveLock' AND l.granted;") == ["1"];
        assert!(until(SOON, locked).is_some(), "the lock is held");
        let late = person(&a, "wat-late");
        // A sign-in meanwhile.
        skin::create_app_session_token("wat-ann", &a.svc).expect("session");
        // Someone removed is refused at their next request: the doors ask
        // K5's own store, never the App's database.
        let grant = skin::list_grants().unwrap().into_iter().find(|g| g.subject_id == gone && g.target_id == a.svc).expect("grant").id;
        assert!(live(&gone_pass.raw), "signed in");
        skin::delete_grant_by_id(&grant).expect("removed");
        check("someone removed is refused at once", !live(&gone_pass.raw), (), &mut fails);
        // Two rounds.
        std::thread::sleep(Duration::from_secs(4));
        sign_out(&bo);
        let out = until(HELD * 2, || !live(&second.raw));
        let still = held.elapsed() < HELD;
        check("a queued sign-out is carried out", out.is_some_and(|t| t < SOON) && still, (out, still), &mut fails);
        let new = person(&b, "wat-new");
        let arrived = until(HELD * 2, || has(&b, "auth.users", "id", &new));
        let still = held.elapsed() < HELD;
        check("a new person is in auth.users", arrived.is_some_and(|t| t < SOON) && still, (arrived, still), &mut fails);
        pass("wat-new");
        let at = skin::profile::last_sign_in(&new, &b.svc).unwrap().expect("signed in").to_string();
        let time_of = |app: &App, id: &str| srv.su(&app.db, &format!("SELECT extract(epoch FROM last_sign_in_at)::bigint FROM auth.users WHERE id = '{id}';"));
        let signed = until(HELD * 2, || time_of(&b, &new) == [at.clone()]);
        let still = held.elapsed() < HELD;
        check("a sign-in time arrives", signed.is_some_and(|t| t < SOON) && still, (signed, still), &mut fails);
        eprintln!("TIMES a sign-in time {signed:?}");
        holder.join().expect("the holder");
        let at = skin::profile::last_sign_in(&ann, &a.svc).unwrap().expect("signed in").to_string();
        check("a sign-in time that reached its limit arrives later", until(Duration::from_secs(120), || time_of(&a, &ann) == [at.clone()]).is_some(), time_of(&a, &ann), &mut fails);
        let after = until(Duration::from_secs(120), || has(&a, "auth.users", "id", &late));
        check("a write that reached its limit arrives later", after.is_some(), after, &mut fails);
        eprintln!("TIMES {calm:?} {out:?} {arrived:?} {after:?}");
    });

    // ── a first full write of 10,000 people ──
    let rows: Vec<_> = (0..10_000)
        .map(|n| {
            json!({ "id": uuid::Uuid::new_v4(), "email": format!("p{n}@example.com"), "raw_app_meta_data": { "provider": "email", "k2_app": "lock-b" },
                    "raw_user_meta_data": { "full_name": format!("Person {n}") }, "created_at": 1_700_000_000, "last_sign_in_at": 1_700_000_500, "email_confirmed": true, "banned": false })
        })
        .collect();
    let people = serde_json::Value::Array(rows).to_string();
    let write = |full: bool, rows: &str| {
        let t = Instant::now();
        let w = compat_ops::write_users(srv, &FileSecretStore::default(), &b.ws, &b.db, rows, full, &[]).expect("write");
        (t.elapsed(), w)
    };
    let (quiet, w) = write(false, &people);
    check("10,000 people written", w.inserted == 10_000, w, &mut fails);
    srv.su(&b.db, "DELETE FROM auth.users WHERE email LIKE 'p%@example.com';");
    let busy = std::thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(|| srv.su(&a.db, "SET jit = off; SELECT count(*) FROM generate_series(1, 30000000);"));
        }
        std::thread::sleep(Duration::from_millis(500));
        write(false, &people).0
    });
    eprintln!("TIMES a first write of 10,000 people: quiet {quiet:?}, with 8 busy queries beside it {busy:?}");
    check("well inside its limit of a minute", busy < Duration::from_secs(20), busy, &mut fails);
    assert!(fails.is_empty(), "{} check(s) failed:\n{}", fails.len(), fails.join("\n"));
}

/// Changes of users at the same moment: each call answers soon, one write at
/// a time, and every person arrives.
#[test]
#[ignore = "runs only with REALPG_COMPAT=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_changes_at_the_same_moment_share_a_write() {
    let (srv, _stop, home, _g) = world(5488);
    let a = app(srv, home.path(), "many-a");
    let mut fails = Vec::new();
    let rt = tokio::runtime::Runtime::new().expect("a runtime");
    let change = |name: String| {
        let t = Instant::now();
        // As the routes do it.
        let (id, changes) = super::users_sync::noting(|| {
            let id = skin::add_principal_for_app(&name, Some(&format!("{name}@example.com")), &a.svc, None, "owner").expect("saved").id;
            super::users_sync::after_user_change(&a.svc);
            id
        });
        rt.block_on(super::users_sync::settled(changes));
        (id, t.elapsed())
    };
    let there = |id: &str| srv.su(&a.db, &format!("SELECT count(*) FROM auth.users WHERE id = '{id}';")) == ["1"];
    let at_once = |n: usize, tag: &str| -> Vec<(String, Duration, bool)> {
        std::thread::scope(|s| {
            let all: Vec<_> = (0..n)
                .map(|i| {
                    let (change, there, name) = (&change, &there, format!("{tag}-{i}"));
                    s.spawn(move || {
                        let (id, took) = change(name);
                        let arrived = there(&id);
                        (id, took, arrived)
                    })
                })
                .collect();
            all.into_iter().map(|t| t.join().expect("a change")).collect()
        })
    };
    let calm = at_once(20, "calm");
    check("20 at once: each is in auth.users when its call answers", calm.iter().all(|c| c.2), &calm, &mut fails);

    let migrator = format!("{}_migrator", a.db);
    let open = || srv.su("postgres", &format!("SELECT count(*) FROM pg_stat_activity WHERE usename = '{migrator}';"))[0].parse::<u32>().expect("a count");
    let done = std::sync::atomic::AtomicBool::new(false);
    let (many, most) = std::thread::scope(|s| {
        let holder = s.spawn(|| srv.script(&migrator, &a.db, "BEGIN;\nLOCK TABLE auth.users IN ACCESS EXCLUSIVE MODE;\nSELECT pg_sleep(15);\nCOMMIT;").expect("the lock"));
        assert!(until(SOON, || open() == 1).is_some(), "the one connection of the test's own");
        std::thread::sleep(Duration::from_millis(500));
        let count = s.spawn(|| {
            let (mut most, t) = (0, Instant::now());
            while !done.load(std::sync::atomic::Ordering::SeqCst) && t.elapsed() < Duration::from_secs(60) {
                most = most.max(open());
            }
            most
        });
        let many: Vec<(String, Duration)> = std::thread::scope(|s| {
            let all: Vec<_> = (0..50)
                .map(|i| {
                    let (change, name) = (&change, format!("many-{i}"));
                    s.spawn(move || change(name))
                })
                .collect();
            all.into_iter().map(|t| t.join().expect("a change")).collect()
        });
        done.store(true, std::sync::atomic::Ordering::SeqCst);
        let most = count.join().expect("the count");
        holder.join().expect("the holder");
        (many, most)
    });
    let slowest = many.iter().map(|m| m.1).max().unwrap_or_default();
    check("50 at once: every call answers soon", many.len() == 50 && slowest < SOON, slowest, &mut fails);
    check("with one write at a time", (2..=3).contains(&most), most, &mut fails);
    check("none of them is in auth.users yet", !there(&many[0].0), (), &mut fails);
    super::users_sync::spawn_watcher();
    let all = until(Duration::from_secs(120), || srv.su(&a.db, "SELECT count(*) FROM auth.users WHERE email LIKE 'many-%';") == ["50"]);
    check("all 50 arrive", all.is_some(), all, &mut fails);
    eprintln!("TIMES the slowest of 50 {slowest:?}, {most} connections at most, all there after {all:?}");

    // A change no access write goes with (the App's own metadata), made when
    // the database can't be written: a later round brings it, not the next
    // full check.
    let id = many[0].0.clone();
    let tier = || srv.su(&a.db, &format!("SELECT coalesce(raw_app_meta_data ->> 'tier', 'none') FROM auth.users WHERE id = '{id}';")).join(",");
    std::thread::sleep(Duration::from_secs(5));
    std::thread::scope(|s| {
        let holder = s.spawn(|| srv.script(&migrator, &a.db, "BEGIN;\nLOCK TABLE auth.users IN ACCESS EXCLUSIVE MODE;\nSELECT pg_sleep(8);\nCOMMIT;").expect("the lock"));
        let locked = || srv.su(&a.db, "SELECT count(*) FROM pg_locks l JOIN pg_class c ON c.oid = l.relation WHERE c.relname = 'users' AND l.mode = 'AccessExclusiveLock' AND l.granted;") == ["1"];
        assert!(until(SOON, locked).is_some(), "the lock is held");
        assert_eq!(skin::compat::set_metadata(&a.svc, &id, Some(&json!({ "tier": "gold" })), None), Ok(true));
        let t = Instant::now();
        super::users_sync::after_user_change(&a.svc);
        check("the call answers soon", t.elapsed() < SOON, t.elapsed(), &mut fails);
        holder.join().expect("the holder");
    });
    let came = until(Duration::from_secs(90), || tier() == "gold");
    check("the metadata arrives with a later round", came.is_some(), (came, tier()), &mut fails);
    assert!(fails.is_empty(), "{} check(s) failed:\n{}", fails.len(), fails.join("\n"));
}

/// `n` people signed up at the same moment by App `a`'s server
/// (`auth.admin.createUser`): each answer's status, the new id and how long
/// it took; `then` runs right after each answer.
async fn sign_ups<F: std::future::Future<Output = Result<(), String>>>(a: &App, n: usize, then: impl Fn(uuid::Uuid) -> F) -> Vec<(u16, Duration, Result<(), String>)> {
    let key = k2_core::api_keys::create_app_key("srv", &a.svc, r#"{"scopes":["service"]}"#).expect("server key").1;
    let (cfg, service_id) = door::config_for(&a.id).expect("the App's doors are on");
    let ctx = door::Ctx { cfg, service_id, ingress: door::Ingress::Link };
    let one = |i: usize| {
        let (key, ctx, then) = (&key, &ctx, &then);
        async move {
            let t = Instant::now();
            let v = door_call(ctx, "POST", "/auth/v1/admin/users", key, json!({ "email": format!("new-{i}@example.com") })).await;
            let took = t.elapsed();
            let after = match v.1["id"].as_str().map(|id| id.parse()) {
                Some(Ok(id)) => then(id).await,
                _ => Err(v.1.to_string()),
            };
            (v.0, took, after)
        }
    };
    futures_util::future::join_all((0..n).map(one)).await
}

/// One request to an App's door with its server key.
async fn door_call(ctx: &door::Ctx, method: &str, path: &str, key: &str, body: serde_json::Value) -> (u16, serde_json::Value) {
    let headers = [("apikey", key.to_string()), ("authorization", format!("Bearer {key}")), ("content-type", "application/json".to_string())];
    let req = DoorRequest { method: method.into(), path: path.into(), headers: headers.map(|(k, v)| (k.to_string(), v)).to_vec(), body: body.to_string().into_bytes(), ..Default::default() };
    let a = door::handle(req, ctx).await;
    (a.status, serde_json::from_slice(&a.body).unwrap_or_default())
}

/// 200 sign-ups in the same moment: the App's own row that references the new
/// id goes in right after each answer.
#[test]
#[ignore = "runs only with REALPG_COMPAT=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_a_new_person_is_there_when_the_call_answers() {
    let (srv, _stop, home, _g) = world(5489);
    let a = app(srv, home.path(), "fk-a");
    let migrator = format!("{}_migrator", a.db);
    srv.script(&migrator, &a.db, "CREATE TABLE public.profiles (id uuid PRIMARY KEY REFERENCES auth.users (id));").expect("the App's table");
    let rt = tokio::runtime::Runtime::new().expect("a runtime");
    let all = rt.block_on(async {
        let mut cfg = tokio_postgres::Config::new();
        cfg.host(srv.sock()).port(srv.port).user(&migrator).dbname(&a.db);
        let (db, conn) = cfg.connect(tokio_postgres::NoTls).await.expect("the App's connection");
        tokio::spawn(conn);
        let insert = db.prepare("INSERT INTO public.profiles (id) VALUES ($1::text::uuid)").await.expect("the insert");
        sign_ups(&a, 200, |id| {
            let (db, insert) = (&db, &insert);
            async move { db.execute(insert, &[&id.to_string()]).await.map(|_| ()).map_err(|e| format!("{e:?}")) }
        })
        .await
    });
    let wrong: Vec<_> = all.iter().filter(|(status, _, after)| *status != 200 || after.is_err()).collect();
    let rows = srv.su(&a.db, "SELECT count(*) FROM public.profiles;");
    eprintln!("TIMES 200 sign-ups at once: the slowest answer {:?}, {} without their row", all.iter().map(|x| x.1).max(), wrong.len());
    assert!(wrong.is_empty() && rows == ["200"], "{} of 200 went wrong, {rows:?} rows: {:?}", wrong.len(), wrong.first());
}

/// 200 changes while each write takes 6 s: their answers wait, and hold no
/// thread. With 9 threads for all blocking work another App is served as
/// ever, and everybody arrives.
#[test]
#[ignore = "runs only with REALPG_COMPAT=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_answers_that_wait_hold_no_thread() {
    let (srv, _stop, home, _g) = world(5491);
    let (a, b) = (app(srv, home.path(), "long-a"), app(srv, home.path(), "long-b"));
    srv.script(
        &format!("{}_migrator", a.db),
        &a.db,
        "CREATE FUNCTION public.take_long() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN PERFORM pg_sleep(6); RETURN NULL; END $$;\n\
         CREATE TRIGGER take_long AFTER INSERT ON auth.users FOR EACH STATEMENT EXECUTE FUNCTION public.take_long();",
    )
    .expect("an App's trigger");
    let key = k2_core::api_keys::create_app_key("srv", &b.svc, r#"{"scopes":["service"]}"#).expect("server key").1;
    let rt = tokio::runtime::Builder::new_multi_thread().max_blocking_threads(9).enable_all().build().expect("a runtime");
    let (all, others) = rt.block_on(async {
        let done = std::sync::atomic::AtomicBool::new(false);
        let ours = async {
            let all = sign_ups(&a, 200, |_| async { Ok(()) }).await;
            done.store(true, std::sync::atomic::Ordering::SeqCst);
            all
        };
        let others = async {
            let (cfg, service_id) = door::config_for(&b.id).expect("the App's doors are on");
            let ctx = door::Ctx { cfg, service_id, ingress: door::Ingress::Link };
            let mut took = Vec::new();
            while !done.load(std::sync::atomic::Ordering::SeqCst) {
                let t = Instant::now();
                let (status, _) = door_call(&ctx, "GET", "/auth/v1/admin/users", &key, json!(null)).await;
                took.push((status, t.elapsed()));
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            took
        };
        tokio::join!(ours, others)
    });
    let mut fails = Vec::new();
    check("all 200 are answered, after about 5 s at most", all.iter().all(|(status, took, _)| *status == 200 && *took < Duration::from_secs(9)), all.iter().map(|x| (x.0, x.1)).max_by_key(|x| x.1), &mut fails);
    let slowest = others.iter().map(|o| o.1).max();
    check("another App's requests are served meanwhile", others.len() >= 20 && others.iter().all(|(status, took)| *status == 200 && *took < Duration::from_secs(3)), (others.len(), slowest), &mut fails);
    super::users_sync::spawn_watcher();
    let there = until(Duration::from_secs(120), || srv.su(&a.db, "SELECT count(*) FROM auth.users WHERE email LIKE 'new-%';") == ["200"]);
    check("all 200 arrive", there.is_some(), there, &mut fails);
    eprintln!("TIMES the slowest of 200 {:?}, another App's slowest of {} {slowest:?}, all there {there:?} later", all.iter().map(|x| x.1).max(), others.len());
    assert!(fails.is_empty(), "{} check(s) failed:\n{}", fails.len(), fails.join("\n"));
}
