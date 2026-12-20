//! Real Postgres: `auth.users.last_sign_in_at` after a sign-in through EACH
//! door that opens a session for an App, read as an App reads it (its own
//! SECURITY DEFINER function, the migrator's). Nobody runs `sync-users`:
//! one ordinary round of the watcher (every 2 s in the daemon) must write
//! it. A refresh must not.
//!
//! `#[ignore]`: runs only with REALPG_COMPAT=1 and Postgres binaries
//! (`REALPG_BIN`), on a compute node.

use std::collections::HashMap;

use k2_core::deploy::store;
use k2_core::skin::{self, invites};
use serde_json::{json, Value};

use super::http::DoorRequest;
use super::{door, sessions_sync, sign_ins, users_sync};
use crate::client_ip::{DoorBody, DoorCall};
use crate::test_pg::{check, Server};

static PORT: k2_core::test_env::JobPort = k2_core::test_env::JobPort::new(5464);
const APP: &str = "lsiapp";
const PASSWORD: &str = "correct horse 1";
/// RFC 7636's own example pair.
const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
const CHALLENGE: &str = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
const LONG_AGO: i64 = 1_700_000_000;

struct Rig {
    srv: &'static Server,
    db: String,
    svc: String,
    rt: tokio::runtime::Runtime,
}

impl Rig {
    /// A new person of the App with [`PASSWORD`]: their id. The username is
    /// `name`, the email `<name>@example.com`.
    fn person(&self, name: &str) -> String {
        let p = skin::add_principal_for_app(name, Some(&format!("{name}@example.com")), &self.svc, None, "owner").expect("person");
        skin::set_principal_password(name, Some(PASSWORD)).expect("password");
        p.id
    }

    fn person_without_password(&self, name: &str) -> String {
        skin::add_principal_for_app(name, Some(&format!("{name}@example.com")), &self.svc, None, "owner").expect("person").id
    }

    fn round(&self) {
        // What the daemon's threads each run every 2 s.
        crate::sql::routes::with_test_ops(self.srv, || {
            sign_ins::round();
            users_sync::round();
            sessions_sync::tick();
        });
    }

    /// What the App's own function says (unix seconds, `never`).
    fn app_reads(&self, id: &str) -> String {
        let o = self.srv.script(
            &format!("{}_agent", self.db),
            &self.db,
            &format!("SELECT coalesce(public.last_seen('{id}')::text, 'never');"),
        );
        o.map(|l| l.join(",")).unwrap_or_else(|e| format!("ERR {e}"))
    }

    /// K5's sign-in door on the App's own host (`/.k2/auth/<verb>`).
    fn app_door(&self, verb: &str, body: Value) -> Value {
        let call = DoorCall {
            method: "POST".into(),
            path: format!("/.k2/auth/{verb}"),
            host: Some("shop.example".into()),
            origin: Some("https://shop.example".into()),
            content_type: Some("application/json".into()),
            user_agent: None,
            visitor: None,
            body: DoorBody::Bytes(body.to_string().into_bytes()),
        };
        let raw = String::from_utf8(self.rt.block_on(crate::apps::auth_door::answer(APP.into(), call))).expect("text");
        let (_, b) = raw.split_once("\r\n\r\n").unwrap_or_else(|| panic!("no body: {raw}"));
        serde_json::from_str(b).unwrap_or_else(|e| panic!("{e}: {raw}"))
    }

    /// The App's server swaps the door's code for the pass.
    fn exchange(&self, code: &Value, device: Option<&str>) -> Value {
        let mut b = json!({ "code": code, "verifier": VERIFIER });
        if let Some(d) = device {
            b["device"] = json!({ "id": d, "name": "Phone" });
        }
        let r = crate::apps::auth_door::exchange_response(&self.svc, b.to_string().as_bytes());
        assert!(r.status.starts_with("200"), "{}", r.body);
        serde_json::from_str(&r.body).expect("json")
    }

    /// One `/auth/v1` request on the App's link, as supabase-js sends it.
    fn auth_v1(&self, method: &str, path: &str, bearer: Option<&str>, body: Value) -> Value {
        let (cfg, service_id) = door::config_for(APP).expect("the App's doors are on");
        let ctx = door::Ctx { cfg, service_id, ingress: door::Ingress::Link };
        let (path, query) = path.split_once('?').unwrap_or((path, ""));
        let mut headers = vec![("apikey".to_string(), door::publishable_key(&self.svc)), ("content-type".to_string(), "application/json".to_string())];
        headers.extend(bearer.map(|b| ("authorization".to_string(), format!("Bearer {b}"))));
        let req = DoorRequest { method: method.into(), path: path.into(), query: query.into(), headers, body: body.to_string().into_bytes(), ..Default::default() };
        let a = self.rt.block_on(door::handle(req, &ctx));
        let v: Value = serde_json::from_slice(&a.body).unwrap_or(Value::Null);
        assert_eq!(a.status, 200, "{method} {path}: {v}");
        v
    }

    /// K5's own login route (`/cli/skin/login`), an App's server or a phone.
    fn login_route(&self, body: Value) -> Value {
        let r = crate::skin_routes::handle_login(body.to_string().as_bytes(), "application/json").response;
        assert!(r.status.starts_with("200"), "{}", r.body);
        serde_json::from_str(&r.body).expect("json")
    }

    /// A mailed link's token for `id`.
    fn link(&self, id: &str, purpose: &str) -> String {
        let m = invites::mint(id, &self.svc, purpose, 3600, None, false, None, "owner").unwrap_or_else(|_| panic!("a link for {id}"));
        invites::activate(&m.id).expect("activate").expect("started");
        m.token
    }
}

#[test]
#[ignore = "runs only with REALPG_COMPAT=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_every_door_s_sign_in_reaches_auth_users() {
    assert_eq!(std::env::var("REALPG_COMPAT").as_deref(), Ok("1"), "REALPG_COMPAT=1 marks the throwaway job");
    let (srv, _stop) = Server::start(*PORT, "lsi");
    let home = crate::test_support::TempHome::new();
    let _g = crate::sql::sql_server_test_lock();
    k2_core::db::init_for_tests();
    crate::vault::ensure_test_vault();
    let tunnel = k2_core::tunnel::config::TunnelConfig { subdomain: "box".into(), ..Default::default() };
    k2_core::tunnel::config::save(&tunnel).expect("tunnel config");
    let mut fails = Vec::new();

    let ws = format!("ws-lsi-{}", &uuid::Uuid::new_v4().to_string()[..8]);
    let path = home.path().join(&ws);
    std::fs::create_dir_all(&path).unwrap();
    let svc = {
        use k2_core::published_services as ps;
        let h = k2_core::db::shared();
        let conn = h.lock();
        for t in ["sql_grants", "sql_server", "sql_clusters", "sql_databases", "app_compat", "app_identity_issuers"] {
            conn.execute(&format!("DELETE FROM {t}"), []).unwrap();
        }
        conn.execute("INSERT INTO sql_server (id, status, installed_major, listen, updated_at) VALUES (1, 'running', ?1, 'localhost', 1)", [srv.major() as i64]).unwrap();
        conn.execute("INSERT INTO projects (id, name, path, handle) VALUES (?1, ?1, ?2, ?1)", rusqlite::params![ws, path.to_string_lossy()]).unwrap();
        let s = ps::insert(&conn, &ws, APP, "node s.js", "/tmp", 4333, "tunnel", "running", "cmd", "").unwrap();
        let app = store::NewApp { app_id: APP, service_id: &s.id, seed_id: None, owner_workspace: &ws, isolation: "process", memory_limit_bytes: None, front_port: 0, created_by: "owner" };
        store::insert_app(&conn, &app).unwrap();
        s.id
    };
    let secrets = crate::sql::secrets::FileSecretStore::default();
    let db = crate::sql::ops::create_database(srv, &secrets, &ws, 1, None, None).expect("create db")["name"].as_str().expect("name").to_string();
    let on = crate::sql::routes::with_test_ops(srv, || {
        super::routes::handle(super::routes::ON, &crate::caller_who::Who::Owner, json!({ "app": APP, "db": db }).to_string().as_bytes(), &HashMap::new())
    });
    assert!(on.is_ok(), "compat on: {:?}", on.err().map(|r| r.hint));
    srv.script(
        &format!("{db}_migrator"),
        &db,
        "CREATE FUNCTION public.last_seen(who uuid) RETURNS bigint LANGUAGE sql STABLE SECURITY DEFINER SET search_path = '' AS \
         $$ SELECT extract(epoch FROM u.last_sign_in_at)::bigint FROM auth.users u WHERE u.id = who $$;",
    )
    .expect("the App's own function");
    let r = Rig { srv, db, svc, rt: tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap() };
    let pairing = skin::app_pairing::ConfigInput { ios: vec!["ABCDE12345.com.you.app".into()], ..Default::default() };
    skin::app_pairing::set_config(&r.svc, &pairing, "owner").expect("pairing on");
    let code_of = |v: &Value| {
        assert!(v["code"].is_string(), "the door gives a code: {v}");
        v["code"].clone()
    };
    let form = |name: &str| json!({ "username": name, "password": PASSWORD, "challenge": CHALLENGE });
    let mut refreshes: Vec<(&str, String, String)> = Vec::new();

    // ── each door, a person of its own ──
    type Door<'a> = (&'a str, &'a str, Box<dyn Fn(&str) -> Value + 'a>);
    let doors: Vec<Door> = vec![
        ("the App's sign-in form, then the code exchange", "form-web", Box::new(|_| r.exchange(&code_of(&r.app_door("sign-in", form("form-web"))), None))),
        ("the same, staying signed in on a device", "form-dev", Box::new(|_| r.exchange(&code_of(&r.app_door("sign-in", form("form-dev"))), Some("ph-form")))),
        (
            "the App's set-password page from an invite link",
            "form-link",
            Box::new(|id| {
                let t = r.link(id, invites::PURPOSE_INVITE);
                r.exchange(&code_of(&r.app_door("set-password", json!({ "token": t, "password": "my own pass 9", "challenge": CHALLENGE }))), None)
            }),
        ),
        (
            "the App's change-password page",
            "form-change",
            Box::new(|_| {
                let b = json!({ "username": "form-change", "oldPassword": PASSWORD, "password": "my own pass 9", "challenge": CHALLENGE });
                r.exchange(&code_of(&r.app_door("change-password", b)), None)
            }),
        ),
        (
            "/auth/v1/token with a password",
            "v1-password",
            Box::new(|_| r.auth_v1("POST", "/auth/v1/token?grant_type=password", None, json!({ "email": "v1-password@example.com", "password": PASSWORD }))),
        ),
        (
            "/auth/v1/token with the form's code",
            "v1-code",
            Box::new(|_| {
                let code = code_of(&r.app_door("sign-in", form("v1-code")));
                r.auth_v1("POST", "/auth/v1/token?grant_type=pkce", None, json!({ "auth_code": code, "code_verifier": VERIFIER }))
            }),
        ),
        (
            "/auth/v1 from a recovery link",
            "v1-link",
            Box::new(|id| {
                let t = r.link(id, invites::PURPOSE_RESET);
                let v = r.auth_v1("POST", "/auth/v1/verify", None, json!({ "type": "recovery", "token_hash": t }));
                r.auth_v1("PUT", "/auth/v1/user", v["access_token"].as_str(), json!({ "password": "my own pass 9" }))
            }),
        ),
        ("the login route, for the App's server", "route-web", Box::new(|_| r.login_route(json!({ "username": "route-web", "password": PASSWORD, "app": r.svc })))),
        (
            "the login route, on a device",
            "route-dev",
            Box::new(|_| r.login_route(json!({ "username": "route-dev", "password": PASSWORD, "app": r.svc, "device": { "id": "ph-route", "name": "Phone" } }))),
        ),
    ];
    for (what, name, sign_in) in &doors {
        let id = r.person(name);
        r.round();
        check(&format!("{what}: never signed in yet"), r.app_reads(&id) == "never", r.app_reads(&id), &mut fails);
        let before = chrono::Utc::now().timestamp();
        let answer = sign_in(&id);
        let t = std::time::Instant::now();
        r.round();
        let took = t.elapsed();
        let store = skin::profile::last_sign_in(&id, &r.svc).unwrap();
        let got = r.app_reads(&id);
        check(
            &format!("{what}: in auth.users after one round ({} ms)", took.as_millis()),
            store.is_some_and(|at| at >= before && got == at.to_string()),
            (&got, store, before),
            &mut fails,
        );
        for key in ["refresh", "refresh_token"] {
            if let Some(token) = answer[key].as_str().filter(|t| !t.is_empty()) {
                refreshes.push((what, id.clone(), token.to_string()));
            }
        }
    }

    // Pairing: the person's web session starts it, the phone redeems it.
    let id = r.person("pair-phone");
    let web = skin::create_app_session_token("pair-phone", &r.svc).expect("web session");
    skin::profile::age_sign_in_for_test(&id, &r.svc, LONG_AGO);
    crate::sql::routes::with_test_ops(srv, || users_sync::sync_database(&r.db)).expect("sync");
    let before = chrono::Utc::now().timestamp();
    {
        use crate::app_pairing::guest_routes as pair;
        let pass = skin::resolve_skin_token(&web.raw).expect("live pass");
        let ctx = pair::Ctx { link_app: None, ip: "203.0.113.9".into() };
        let s = pair::handle_start(&pass, b"{}", &ctx);
        let code = serde_json::from_str::<Value>(&s.body).expect("json")["code"].clone();
        assert!(code.is_string(), "a pairing code: {}", s.body);
        let b = json!({ "code": code, "app": r.svc, "device": { "id": "ph-pair", "name": "Phone" } });
        let a = pair::handle_redeem(b.to_string().as_bytes(), "POST /cli/skin/pair HTTP/1.1\r\nUser-Agent: JobsApp/1.0 CFNetwork\r\n", &ctx).response;
        assert!(a.status.starts_with("200"), "{}", a.body);
        let v: Value = serde_json::from_str(&a.body).expect("json");
        refreshes.push(("a paired phone", id.clone(), v["refresh"].as_str().expect("refresh").to_string()));
    }
    r.round();
    let store = skin::profile::last_sign_in(&id, &r.svc).unwrap();
    check("a paired phone: in auth.users after one round", store.is_some_and(|at| at >= before && r.app_reads(&id) == at.to_string()), (r.app_reads(&id), store), &mut fails);

    // ── a refresh moves nothing, through either refresh door ──
    check("the refresh tokens the doors gave", refreshes.len() >= 5, refreshes.iter().map(|x| x.0).collect::<Vec<_>>(), &mut fails);
    for (_, id, _) in &refreshes {
        skin::profile::age_sign_in_for_test(id, &r.svc, LONG_AGO);
    }
    crate::sql::routes::with_test_ops(srv, || users_sync::sync_database(&r.db)).expect("sync");
    for (i, (what, id, token)) in refreshes.iter().enumerate() {
        let device = skin::app_login::is_refresh_token(token);
        let by = if device && i % 2 == 0 {
            let a = crate::app_mobile_routes::handle_refresh(json!({ "refresh": token, "app": r.svc }).to_string().as_bytes(), None);
            assert!(a.status.starts_with("200"), "{}", a.body);
            "the refresh route"
        } else {
            r.auth_v1("POST", "/auth/v1/token?grant_type=refresh_token", None, json!({ "refresh_token": token }));
            "/auth/v1 refresh"
        };
        r.round();
        check(&format!("{what}: {by} is no sign-in"), r.app_reads(id) == LONG_AGO.to_string(), r.app_reads(id), &mut fails);
    }

    // ── a write that fails keeps its people waiting ──
    let id = r.person("write-fails");
    r.round();
    let mig = format!("{}_migrator", r.db);
    srv.script(
        &mig,
        &r.db,
        "CREATE FUNCTION public.no_change() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'not now, %', NEW.email; END $$;\n\
         CREATE TRIGGER no_change BEFORE UPDATE ON auth.users FOR EACH ROW EXECUTE FUNCTION public.no_change();",
    )
    .expect("an App's trigger");
    r.login_route(json!({ "username": "write-fails", "password": PASSWORD, "app": r.svc }));
    let sign_ins_only = || crate::sql::routes::with_test_ops(srv, sign_ins::round);
    sign_ins_only();
    srv.script(&mig, &r.db, "DROP TRIGGER no_change ON auth.users;").expect("trigger gone");
    sign_ins_only();
    check("after a failure the database is left alone for a while", r.app_reads(&id) == "never", r.app_reads(&id), &mut fails);
    sign_ins::forget_pauses(&r.db);
    sign_ins_only();
    let want = skin::profile::last_sign_in(&id, &r.svc).unwrap().map(|t| t.to_string()).unwrap_or_default();
    check("then the same sign-in is written", !want.is_empty() && r.app_reads(&id) == want, (r.app_reads(&id), &want), &mut fails);

    // ── more people than one portion ──
    let many: Vec<String> = (0..sign_ins::PORTION + 100).map(|n| r.person_without_password(&format!("many-{n}"))).collect();
    r.round();
    for n in 0..many.len() {
        skin::create_app_session_token(&format!("many-{n}"), &r.svc).expect("session");
    }
    let t = std::time::Instant::now();
    sign_ins_only();
    let took = t.elapsed();
    let n = srv.su(&r.db, "SELECT count(*) FROM auth.users WHERE email LIKE 'many-%' AND last_sign_in_at IS NOT NULL;");
    eprintln!("TIMES {} sign-ins at once, written in {took:?}", many.len());
    check("600 sign-ins at once, in one round", n == [many.len().to_string()], &n, &mut fails);

    // ── removed from the App right after signing in ──
    let id = r.person("removed");
    r.round();
    r.login_route(json!({ "username": "removed", "password": PASSWORD, "app": r.svc }));
    let grant = skin::list_grants().unwrap().into_iter().find(|g| g.subject_id == id && g.target_id == r.svc).expect("grant").id;
    skin::delete_grant_by_id(&grant).expect("removed");
    r.round();
    let n = srv.su(&r.db, &format!("SELECT count(*) FROM auth.users WHERE id = '{id}';"));
    check("someone removed isn't written back", n == ["0"], &n, &mut fails);
    assert!(fails.is_empty(), "{} check(s) failed:\n{}", fails.len(), fails.join("\n"));
}
