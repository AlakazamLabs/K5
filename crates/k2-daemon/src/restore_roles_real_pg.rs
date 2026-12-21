//! `db restore` and the logins of this server, against a real Postgres.
//! `#[ignore]`: it runs only where REALPG_ROLES=1 is set, with a Postgres
//! server's binaries (`REALPG_BIN`), as an ordinary user, on a throwaway
//! server under `/tmp`.
//!
//! Through each door a restore has (a workspace's agent, a `/v1` API key
//! with the database right, a Connect Member): a grants file gives nobody
//! access and changes no role, whatever it names; the workspace's own dump
//! comes back with its own file, also on a server that doesn't know the
//! workspaces in it; and a workspace's first database has a login and a
//! password of its own.

use std::collections::BTreeSet;

use serde_json::{json, Value};

use super::*;
use crate::routes::http::V1Principal;
use crate::session_token::HookPrincipal;
use crate::sql::ops;
use crate::sql::secrets::{FileSecretStore, SecretStore};
use crate::test_pg::{bin, check, run, Server};

static PORT: k2_core::test_env::JobPort = k2_core::test_env::JobPort::new(5452);
const OWNER: &str = "owner-token-restore-roles";
const DUMP: &str = ".k2/db/dumps/own.dump";
const TRIED: &str = ".k2/db/dumps/tried.dump";

#[derive(Clone)]
struct Ws {
    id: String,
    path: String,
    handle: String,
}

fn workspace(tag: &str) -> Ws {
    let id = uuid::Uuid::new_v4().to_string();
    let handle = format!("rr{tag}{}", &id[..6]);
    let dir = std::env::temp_dir().join(format!("k2-rr-{handle}"));
    std::fs::create_dir_all(dir.join(std::path::Path::new(DUMP).parent().expect("the dumps' folder"))).expect("workspace dir");
    let ws = Ws { id, path: dir.to_string_lossy().into_owned(), handle };
    register(&ws);
    ws
}

fn register(ws: &Ws) {
    let h = k2_core::db::shared();
    h.lock()
        .execute("INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)", rusqlite::params![ws.id, ws.handle, ws.path])
        .expect("insert project");
}

#[derive(Clone, Copy, Debug)]
enum Door {
    Agent,
    ApiKey,
    Member,
}

/// `db restore <file>` as each caller, through the code its request runs.
fn restore(srv: &'static Server, door: Door, ws: &Ws, member: &str, file: &str) -> (String, Value) {
    let path = "/cli/db/restore";
    let body = json!({ "project": ws.path, "file": file }).to_string();
    let cli = |query: &str, agent: Option<HookPrincipal>| {
        let manages = crate::routes::http::token_is_owner_or_admin(query, OWNER);
        post_refusal(path, body.as_bytes(), query, OWNER, agent.is_some())
            .unwrap_or_else(|| dispatch_post_as(path, body.as_bytes(), agent, manages))
    };
    let r = crate::sql::routes::with_test_ops(srv, || match door {
        Door::Agent => cli("", Some(HookPrincipal { workspace_uuid: ws.id.clone(), agent_address: ws.handle.clone() })),
        Door::Member => cli(member, None),
        Door::ApiKey => {
            let key = V1Principal::Api(k2_core::api_keys::ApiPrincipal {
                id: "key-restore-roles".into(),
                anthropic_key: None,
                provider: None,
                base_url: None,
                scope: "owner".into(),
                allowed_workspaces: Some(json!([ws.handle]).to_string()),
                capabilities: k2_core::api_keys::ApiCapabilities { host_sessions: false, canonical_message: false, sandboxes: false, db: true, hire: false },
            });
            crate::v1_db::handle_v1_db_restore(&key, &ws.handle, json!({ "file": file }).to_string().as_bytes())
        }
    });
    (r.status.to_string(), serde_json::from_str(&r.body).unwrap_or(Value::String(r.body)))
}

/// Every role with its password, attributes and settings, every membership,
/// every right on another database and on the tables in it: one line each.
fn roles(srv: &Server, own_db: &str, others: &[&str]) -> BTreeSet<String> {
    let mut all: BTreeSet<String> = BTreeSet::new();
    let mut add = |kind: &str, rows: Vec<String>| all.extend(rows.into_iter().filter(|r| !r.is_empty()).map(|r| format!("{kind} {r}")));
    add("role", srv.su("postgres", "SELECT concat_ws(' ', rolname, 'login=' || rolcanlogin, 'attrs=' || rolsuper || rolcreaterole || rolcreatedb || rolreplication || rolbypassrls || rolinherit, 'limit=' || rolconnlimit, 'password=' || coalesce(rolpassword, 'none')) FROM pg_authid WHERE rolname !~ '^pg_'"));
    add("setting", srv.su("postgres", "SELECT concat_ws(' ', pg_get_userbyid(s.setrole), 'in', coalesce(d.datname, 'every database'), s.setconfig::text) FROM pg_db_role_setting s LEFT JOIN pg_database d ON d.oid = s.setdatabase WHERE s.setrole <> 0"));
    add("member", srv.su("postgres", "SELECT concat_ws(' ', pg_get_userbyid(member), 'of', pg_get_userbyid(roleid), admin_option, inherit_option, set_option) FROM pg_auth_members WHERE pg_get_userbyid(roleid) !~ '^pg_'"));
    add("database", srv.su("postgres", &format!("SELECT concat_ws(' ', datname, coalesce(datacl::text, '')) FROM pg_database WHERE datname <> '{own_db}'")));
    for db in others {
        add(&format!("in {db}"), srv.su(db, "SELECT concat_ws(' ', oid::regclass, coalesce(relacl::text, '')) FROM pg_class WHERE relnamespace = 'public'::regnamespace"));
    }
    all
}

/// K2's records of databases and grants, without their times.
fn records() -> Vec<String> {
    let h = k2_core::db::shared();
    let conn = h.lock();
    let mut out = Vec::new();
    for sql in [
        "SELECT 'database ' || id || ' ' || project_id || ' ' || name || ' ' || status || ' ' || coalesce(agent_secret_ref, '') || ' ' || coalesce(migrator_secret_ref, '') FROM sql_databases ORDER BY 1",
        "SELECT 'grant ' || database_id || ' ' || project_id || ' ' || level || ' ' || can_manage || ' ' || coalesce(agent_secret_ref, '') FROM sql_grants ORDER BY 1",
    ] {
        let mut stmt = conn.prepare(sql).expect("records");
        out.extend(stmt.query_map([], |r| r.get::<_, String>(0)).expect("records").map(|r| r.expect("record")));
    }
    out
}

/// One statement as `user` over TCP, with a password.
fn sign_in(user: &str, password: &str, db: &str, sql: &str) -> Result<String, String> {
    let p = PORT.to_string();
    run(
        &format!("{}/psql", bin()),
        &["-X", "-q", "-tA", "-h", "127.0.0.1", "-p", &p, "-U", user, "-d", db, "-v", "ON_ERROR_STOP=1", "-c", sql],
        &[("PGPASSWORD", password), ("PGSSLMODE", "disable"), ("PGCONNECT_TIMEOUT", "5")],
        None,
    )
}

/// The user and password of a DSN.
fn parts(dsn: &Value) -> (String, String) {
    let t = dsn["dsn"].as_str().and_then(|d| d.split("://").nth(1)).and_then(|d| d.split('@').next()).expect("a dsn");
    let (user, password) = t.split_once(':').expect("user:password");
    (user.to_string(), password.to_string())
}

/// (user, password) of both logins of a database, as K2 keeps them.
fn kept(secrets: &FileSecretStore, db: &str) -> Vec<(String, String)> {
    let (agent, migrator): (String, String) = {
        let h = k2_core::db::shared();
        let conn = h.lock();
        conn.query_row("SELECT agent_secret_ref, migrator_secret_ref FROM sql_databases WHERE name = ?1", [db], |r| Ok((r.get(0)?, r.get(1)?)))
            .expect("the database's record")
    };
    [(format!("{db}_agent"), agent), (format!("{db}_migrator"), migrator)]
        .into_iter()
        .map(|(role, sref)| (role, secrets.resolve(&sref).expect("secret store").expect("a kept password")))
        .collect()
}

#[test]
#[ignore = "runs only with REALPG_ROLES=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_restore_keeps_every_role_as_it_is() {
    assert_eq!(std::env::var("REALPG_ROLES").as_deref(), Ok("1"), "REALPG_ROLES=1 marks the throwaway job");
    let (srv, _stop) = Server::start(*PORT, "rr");
    let major = srv.major();
    eprintln!("server major {major}");
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    k2_core::db::init_for_tests();
    {
        let h = k2_core::db::shared();
        let conn = h.lock();
        for t in ["sql_server", "sql_clusters", "sql_databases", "sql_grants"] {
            conn.execute(&format!("DELETE FROM {t}"), []).unwrap();
        }
        conn.execute("INSERT INTO sql_server (id, status, installed_major, listen, updated_at) VALUES (1, 'running', ?1, 'localhost', 1)", [major as i64])
            .unwrap();
        let mut c = crate::sql::cluster::Cluster::layout(major, *PORT, "created");
        c.state = "online".into();
        crate::sql::cluster::record_in(&conn, &c, true).unwrap();
    }
    k2_core::connect_users::add_user("rrmember", "password123").expect("member");
    k2_core::connect_users::set_role("rrmember", k2_core::connect_users::Role::Member).expect("member role");
    let member = format!("token={}", k2_core::connect_users::create_session("rrmember"));
    let secrets = FileSecretStore::default();
    let mut fails: Vec<String> = Vec::new();

    // The restoring workspace, one it shares with, one with a database of
    // its own, the owner of two Apps' databases, and one with none yet.
    let (a, g, b, desk, c) = (workspace("a"), workspace("g"), workspace("b"), workspace("v"), workspace("c"));
    let create = |ws: &Ws, name: Option<&str>| ops::create_database(srv, &secrets, &ws.id, 10, None, name).unwrap_or_else(|e| panic!("create {name:?}: {}", e.hint()));
    let a_db = create(&a, None)["name"].as_str().expect("name").to_string();
    let b_db = create(&b, None)["name"].as_str().expect("name").to_string();
    create(&desk, Some("desk_app"));
    create(&desk, Some("ws_shop"));
    srv.su("postgres", "CREATE ROLE desk_app_authenticator LOGIN NOINHERIT PASSWORD 'kept-authenticator'; CREATE ROLE service_role LOGIN BYPASSRLS PASSWORD 'kept-service'; CREATE ROLE anon NOLOGIN;");
    let role = |ws: &Ws| ops::default_agent_role(&ws.id);
    ops::grant_access(srv, &secrets, None, &a_db, &g.id, "read", false, &[]).unwrap_or_else(|e| panic!("grant: {}", e.hint()));
    let migrations = k2_core::workspace_dot_dir(std::path::Path::new(&a.path)).join("db").join("migrations");
    std::fs::create_dir_all(&migrations).unwrap();
    std::fs::write(
        migrations.join("0001_notes.sql"),
        format!(
            "CREATE TABLE notes (id int PRIMARY KEY, body text NOT NULL);\nINSERT INTO notes VALUES (1, 'one'), (2, 'two');\n\
             ALTER TABLE notes ENABLE ROW LEVEL SECURITY;\n\
             CREATE POLICY own_all ON notes TO \"{}\" USING (true) WITH CHECK (true);\n\
             CREATE POLICY shared_read ON notes FOR SELECT TO \"{}\" USING (true);\n",
            role(&a),
            role(&g)
        ),
    )
    .unwrap();
    ops::migrate_db(srv, &secrets, &a.id, None, &a.path, None).unwrap_or_else(|e| panic!("migrate: {}", e.hint()));
    ops::dump(srv, &secrets, &a.id, &a.path, Some(DUMP)).unwrap_or_else(|e| panic!("dump: {}", e.hint()));
    let at = |rel: &str| std::path::Path::new(&a.path).join(rel);
    std::fs::copy(at(DUMP), at(TRIED)).expect("copy the dump");

    let others = [b_db.as_str(), "desk_app", "ws_shop"];
    let before = roles(srv, &a_db, &others);
    let recorded = records();
    let stranger = uuid::Uuid::new_v4().to_string();
    // What a file may say, and whether the restore takes it.
    let tries: Vec<(&str, String, Option<String>, bool)> = vec![
        ("not its workspace's own role, 1", c.id.clone(), Some("desk_app_migrator".into()), false),
        ("not its workspace's own role, 2", c.id.clone(), Some("desk_app_authenticator".into()), false),
        ("not its workspace's own role, 3", c.id.clone(), Some("desk_app_agent".into()), false),
        ("not its workspace's own role, 4", c.id.clone(), Some("service_role".into()), false),
        ("an unknown workspace with another role", stranger.clone(), Some("service_role".into()), false),
        ("the caller's own id", a.id.clone(), None, true),
        ("the caller's own id with another role", a.id.clone(), Some("desk_app_agent".into()), false),
        ("another workspace's id", b.id.clone(), Some(role(&b)), true),
        ("another workspace's id without a login here", desk.id.clone(), None, true),
        ("an id that reads as an App's login", "shop".into(), None, true),
        ("an unknown workspace", stranger.clone(), Some(ops::default_agent_role(&stranger)), true),
    ];
    for door in [Door::Agent, Door::ApiKey, Door::Member] {
        for (what, project, named, taken) in &tries {
            let file = json!({ "databaseId": "x", "databaseName": a_db, "grants": [
                { "projectId": project, "level": "write", "canManage": true, "role": named }
            ]});
            std::fs::write(at(&format!("{TRIED}.grants.json")), file.to_string()).unwrap();
            let (status, v) = restore(srv, door, &a, &member, TRIED);
            let ok = if *taken { status.starts_with("200") } else { status.starts_with("400") };
            check(&format!("{door:?}: {what}: answer"), ok, (&status, &v), &mut fails);
            let notes = v["notes"].to_string();
            let command = |who: &str| notes.contains(&format!("db grant {who} --db {a_db} --level write --manage"));
            let handle = [&b, &desk].into_iter().find(|w| w.id == *project).map_or("-", |w| w.handle.as_str());
            let said = match project.as_str() {
                _ if !taken => true,
                own if own == a.id => v.get("notes").is_none(),
                "shop" => notes.contains("shop"),
                id => command(id) || command(handle),
            };
            check(&format!("{door:?}: {what}: the answer says who isn't shared with, and the command"), said, &v, &mut fails);
            let after = roles(srv, &a_db, &others);
            let gone: Vec<_> = before.difference(&after).collect();
            check(&format!("{door:?}: {what}: every role, membership and right stays"), gone.is_empty(), &gone, &mut fails);
            let new: Vec<_> = after.difference(&before).filter(|l| !(l.starts_with("role ") && l.contains(" login=false attrs=falsefalsefalsefalsefalse") && l.contains("password=none"))).collect();
            check(&format!("{door:?}: {what}: no new login, membership or right"), new.is_empty(), &new, &mut fails);
            let open = srv.su("postgres", &format!("SELECT rolname FROM pg_roles WHERE has_database_privilege(oid, '{a_db}', 'CONNECT') AND rolcanlogin AND NOT rolsuper AND rolname NOT IN ('{a_db}_migrator', '{a_db}_agent', '{}')", role(&g)));
            check(&format!("{door:?}: {what}: nobody else may connect to the database"), open.iter().all(String::is_empty), &open, &mut fails);
            let now = records();
            check(&format!("{door:?}: {what}: the records stay"), now == recorded, &now, &mut fails);
        }
        // The workspace's own dump with its own file.
        srv.su(&a_db, "DELETE FROM notes");
        let (status, v) = restore(srv, door, &a, &member, DUMP);
        check(&format!("{door:?}: the own dump comes back, shared as before"), status.starts_with("200") && v.get("notes").is_none(), (&status, &v), &mut fails);
        check(&format!("{door:?}: its rows are there"), srv.su(&a_db, "SELECT count(*) FROM notes") == ["2"], "", &mut fails);
        let dsn = ops::dsn_for_db(srv, &secrets, &g.id, 10, &a_db).unwrap_or_else(|e| panic!("dsn: {}", e.hint()));
        let (user, pw) = parts(&dsn);
        let read = sign_in(&user, &pw, &a_db, "SELECT count(*) FROM notes");
        check(&format!("{door:?}: the workspace it is shared with reads"), read.as_deref() == Ok("2"), &read, &mut fails);
        let write = sign_in(&user, &pw, &a_db, "INSERT INTO notes VALUES (3, 'three')");
        check(&format!("{door:?}: and writes no more than before"), write.as_ref().is_err_and(|e| e.contains("permission denied")), &write, &mut fails);
        let own = kept(&secrets, &a_db);
        let w = sign_in(&own[0].0, &own[0].1, &a_db, "INSERT INTO notes VALUES (4, 'four'); DELETE FROM notes WHERE id = 4; SELECT count(*) FROM notes");
        check(&format!("{door:?}: the own login reads and writes"), w.as_deref() == Ok("2"), &w, &mut fails);
        check(&format!("{door:?}: after it the records stay"), records() == recorded, records(), &mut fails);
    }

    // An App's database handed over to the workspace it was shared with: the
    // dump from before names its new owner, and comes back.
    let owned_by = |owner: &Ws, shared_with: &Ws, level: &str| {
        let h = k2_core::db::shared();
        let conn = h.lock();
        conn.execute("UPDATE sql_databases SET project_id = ?1 WHERE name = ?2", [owner.id.as_str(), a_db.as_str()]).unwrap();
        conn.execute("DELETE FROM sql_grants", []).unwrap();
        conn.execute(
            "INSERT INTO sql_grants (database_id, project_id, level, can_manage, created_at, updated_at, agent_secret_ref) SELECT id, ?1, ?2, 1, 1, 1, agent_secret_ref FROM sql_databases WHERE name = ?3",
            [shared_with.id.as_str(), level, a_db.as_str()],
        )
        .unwrap();
    };
    owned_by(&g, &a, "write");
    let theirs_at = |rel: &str| std::path::Path::new(&g.path).join(rel);
    std::fs::copy(at(DUMP), theirs_at(DUMP)).expect("the dump goes along");
    let file = std::fs::read_to_string(at(&format!("{DUMP}.grants.json"))).expect("the dump's own file");
    check("handed over: the file names the new owner", file.contains(&g.id), &file, &mut fails);
    for door in [Door::Agent, Door::ApiKey, Door::Member] {
        // First without the entry, then with it: it changes nothing.
        let mut seen = Vec::new();
        for (what, text) in [("without its entry", json!({ "grants": [] }).to_string()), ("with its entry", file.clone())] {
            std::fs::write(theirs_at(&format!("{DUMP}.grants.json")), text).unwrap();
            srv.su(&a_db, "DELETE FROM notes");
            let (status, v) = restore(srv, door, &g, &member, DUMP);
            check(&format!("{door:?}: handed over, {what}: the dump comes back"), status.starts_with("200") && v.get("grantsNotRestored").is_none(), (&status, &v), &mut fails);
            let own = kept(&secrets, &a_db);
            let r = sign_in(&own[0].0, &own[0].1, &a_db, "SELECT count(*) FROM notes");
            check(&format!("{door:?}: handed over, {what}: the App reads its rows"), r.as_deref() == Ok("2"), &r, &mut fails);
            seen.push((roles(srv, "", &others), records()));
        }
        check(&format!("{door:?}: handed over: the entry changes no role, right or record"), seen[0] == seen[1], "changed", &mut fails);
    }
    owned_by(&a, &g, "read");
    {
        let h = k2_core::db::shared();
        h.lock().execute("UPDATE sql_grants SET agent_secret_ref = NULL, can_manage = 0", []).unwrap();
    }
    ops::grant_access(srv, &secrets, None, &a_db, &g.id, "read", false, &[]).unwrap_or_else(|e| panic!("grant: {}", e.hint()));

    // The other databases' logins work with the passwords K2 keeps.
    let mut theirs = kept(&secrets, "desk_app");
    theirs.extend(kept(&secrets, "ws_shop"));
    for (user, pw) in &theirs {
        let db = if user.starts_with("desk_app") { "desk_app" } else { "ws_shop" };
        let r = sign_in(user, pw, db, "SELECT 1");
        check(&format!("{user} signs in as before"), r.as_deref() == Ok("1"), &r, &mut fails);
    }
    theirs.push(("desk_app_authenticator".into(), "kept-authenticator".into()));
    theirs.push(("service_role".into(), "kept-service".into()));

    // A name in use: another workspace's database, or the one its first
    // database or its test database would have.
    let first = |w: &Ws| ops::pg_ident_for_project(&w.id);
    for name in ["desk_app".to_string(), first(&g), first(&c), format!("{}_test", first(&g))] {
        let was = (roles(srv, &a_db, &others), records());
        let r = ops::create_database(srv, &secrets, &a.id, 10, None, Some(&name));
        check(&format!("create {name}: the name is in use"), r.as_ref().is_err_and(|e| e.code() == "name_in_use"), r.as_ref().map(|_| "made").map_err(|e| e.hint().to_string()), &mut fails);
        check(&format!("create {name}: every role and record stays"), was == (roles(srv, &a_db, &others), records()), "changed", &mut fails);
    }

    // The first database of the workspace those files named.
    let held = roles(srv, &a_db, &others);
    let (user, pw) = parts(&create(&c, None));
    check("a first database has its workspace's login", user == role(&c), &user, &mut fails);
    let same: Vec<_> = theirs.iter().filter(|(_, p)| *p == pw).map(|(u, _)| u).collect();
    check("with a password no other role has", same.is_empty(), &same, &mut fails);
    let gone: Vec<_> = held.difference(&roles(srv, &a_db, &others)).filter(|l| !l.starts_with(&format!("role {} ", role(&c)))).cloned().collect();
    check("and every other role stays as it is", gone.is_empty(), &gone, &mut fails);

    // Another server: it has the dump and its file, and knows neither the
    // workspace the database was shared with nor its role.
    {
        let h = k2_core::db::shared();
        let conn = h.lock();
        conn.execute("DELETE FROM sql_grants", []).unwrap();
        conn.execute("DELETE FROM projects WHERE id = ?1", [&g.id]).unwrap();
    }
    for r in srv.su("postgres", &format!("SELECT rolname FROM pg_roles WHERE rolname = '{}' OR left(rolname, {}) = '{a_db}__'", role(&g), a_db.len() + 2)) {
        if !r.is_empty() {
            srv.su(&a_db, &format!("DROP OWNED BY \"{r}\" CASCADE; DROP ROLE \"{r}\""));
        }
    }
    srv.su(&a_db, "DROP TABLE notes");
    let (status, v) = restore(srv, Door::Agent, &a, &member, DUMP);
    check("another server: the own dump comes back", status.starts_with("200"), (&status, &v), &mut fails);
    check("another server: its rows are there", srv.su(&a_db, "SELECT count(*) FROM notes") == ["2"], "", &mut fails);
    let p = srv.su(&a_db, "SELECT roles::text FROM pg_policies WHERE policyname = 'shared_read'");
    check("another server: its policy is there", p.iter().any(|l| l.contains(&role(&g))), &p, &mut fails);
    let l = srv.su("postgres", &format!("SELECT rolcanlogin, rolpassword IS NULL FROM pg_authid WHERE rolname = '{}'", role(&g)));
    check("another server: the policy's role is a name without a login", l == ["f|t"], &l, &mut fails);
    register(&g);
    ops::grant_access(srv, &secrets, None, &a_db, &g.id, "read", false, &[]).unwrap_or_else(|e| panic!("grant again: {}", e.hint()));
    let (user, pw) = parts(&ops::dsn_for_db(srv, &secrets, &g.id, 10, &a_db).unwrap_or_else(|e| panic!("dsn: {}", e.hint())));
    let read = sign_in(&user, &pw, &a_db, "SELECT count(*) FROM notes");
    check("another server: shared again, the workspace reads", read.as_deref() == Ok("2"), &read, &mut fails);

    // A workspace with no database of its own that shares this one: without a
    // name, every verb that changes or copies a database is for its own.
    srv.su(&a_db, "INSERT INTO notes VALUES (9, 'kept')");
    let mut guests = Vec::new();
    for door in [Door::Agent, Door::ApiKey, Door::Member] {
        let w = workspace("w");
        ops::grant_access(srv, &secrets, None, &a_db, &w.id, "write", true, &[]).unwrap_or_else(|e| panic!("grant {door:?}: {}", e.hint()));
        for f in [DUMP.to_string(), format!("{DUMP}.grants.json")] {
            std::fs::copy(at(&f), std::path::Path::new(&w.path).join(&f)).expect("the dump");
        }
        let who = || Some(HookPrincipal { workspace_uuid: w.id.clone(), agent_address: w.handle.clone() });
        for (path, more) in [("/cli/db/migrate", json!({})), ("/cli/db/dump", json!({})), ("/cli/db/drop", json!({ "yes": true }))] {
            let mut body = more;
            body["project"] = json!(w.path);
            let principal = if matches!(door, Door::Agent) { who() } else { None };
            let r = crate::sql::routes::with_test_ops(srv, || dispatch_post_as(path, body.to_string().as_bytes(), principal, false));
            check(&format!("{door:?}: {path} without a name: no database of its own"), r.status.starts_with("404"), (&r.status, &r.body), &mut fails);
        }
        let mine = |w: &Ws| ops::target_row(&w.id, None).ok().map(|r| r.name);
        if matches!(door, Door::Agent) {
            let (status, v) = restore(srv, door, &w, &member, DUMP);
            check("an agent that may not make databases gets none by a restore", status.starts_with("403") && mine(&w).is_none(), (&status, &v), &mut fails);
            ops::persist_db_access(&w.path, Some("write")).unwrap_or_else(|e| panic!("access: {}", e.hint()));
        }
        let (status, v) = restore(srv, door, &w, &member, DUMP);
        check(&format!("{door:?}: a restore without a name is taken"), status.starts_with("200"), (&status, &v), &mut fails);
        let name = mine(&w).unwrap_or_default();
        check(&format!("{door:?}: into a new database of its own"), !name.is_empty() && name != a_db, &name, &mut fails);
        check(&format!("{door:?}: with the dump's rows"), srv.su(&name, "SELECT count(*) FROM notes") == ["2"], &name, &mut fails);
        let there = srv.su(&a_db, "SELECT count(*), bool_or(id = 9) FROM notes");
        check(&format!("{door:?}: the shared one is as it was"), there == ["3|t"], &there, &mut fails);
        guests.push(w);
    }

    for ws in [&a, &g, &b, &desk, &c].into_iter().chain(&guests) {
        let _ = std::fs::remove_dir_all(&ws.path);
    }
    assert!(fails.is_empty(), "{} failed:\n{}", fails.len(), fails.join("\n"));
}
