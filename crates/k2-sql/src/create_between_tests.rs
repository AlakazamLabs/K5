//! What a create, a restore and a refusal do about things that are there:
//! one that appears between a create's look and its first statement stays as
//! it is, a restore looks at the dump before it makes a database, and a
//! database shared with the workspace is named for what it is.

use std::sync::Mutex;

use super::*;
use crate::host::HookPrincipal;
use crate::routes;

type Happens = Box<dyn Fn() + Send + Sync>;

/// The drills' servers, at ports in the compute job's own range.
static BETWEEN: k2_core::test_env::JobPort = k2_core::test_env::JobPort::new(5462);
static NO_DUMP: k2_core::test_env::JobPort = k2_core::test_env::JobPort::new(5494);
static CHANGES: k2_core::test_env::JobPort = k2_core::test_env::JobPort::new(5496);

/// A server on which something happens right after a create has asked which
/// names there are, or a restore what is in its dump.
struct Between {
    srv: &'static dyn SystemOps,
    then: Mutex<Option<Happens>>,
    read: Mutex<Option<Happens>>,
    /// Right after the first statement that has this text.
    after: Mutex<Option<(String, Happens)>>,
}

impl Between {
    fn new(srv: &'static dyn SystemOps) -> &'static Self {
        Box::leak(Box::new(Self { srv, then: Mutex::new(None), read: Mutex::new(None), after: Mutex::new(None) }))
    }
    fn after(&self, text: String, f: impl Fn() + Send + Sync + 'static) {
        *self.after.lock().expect("what happens") = Some((text, Box::new(f)));
    }
    fn then(&self, f: impl Fn() + Send + Sync + 'static) {
        *self.then.lock().expect("what happens") = Some(Box::new(f));
    }
}

impl SystemOps for Between {
    fn write_file(&self, path: &str, contents: &[u8], mode: u32) -> Result<(), String> {
        self.srv.write_file(path, contents, mode)
    }
    fn read_file(&self, path: &str) -> Result<Vec<u8>, String> {
        self.srv.read_file(path)
    }
    fn create_dir_all(&self, path: &str) -> Result<(), String> {
        self.srv.create_dir_all(path)
    }
    fn remove_path(&self, path: &str) -> Result<(), String> {
        self.srv.remove_path(path)
    }
    fn path_exists(&self, path: &str) -> bool {
        self.srv.path_exists(path)
    }
    fn systemctl(&self, args: &[&str]) -> Result<String, String> {
        self.srv.systemctl(args)
    }
    fn systemctl_query(&self, args: &[&str]) -> String {
        self.srv.systemctl_query(args)
    }
    fn run_helper(&self, args: &[&str], stdin: Option<&[u8]>) -> Result<String, String> {
        let r = self.srv.run_helper(args, stdin);
        let sent = String::from_utf8_lossy(stdin.unwrap_or_default()).to_string();
        let mut after = self.after.lock().expect("what happens");
        if after.as_ref().is_some_and(|(text, _)| sent.contains(text.as_str())) {
            let (_, f) = after.take().expect("there");
            drop(after);
            f();
        } else {
            drop(after);
        }
        if crate::test_pg::asks_for_names(stdin) {
            if let Some(f) = self.then.lock().expect("what happens").take() {
                f();
            }
        }
        r
    }
    fn run_cmd(&self, cmd: &str, args: &[&str], env: &[(&str, &str)], stdin: Option<&[u8]>) -> Result<Vec<u8>, String> {
        let r = self.srv.run_cmd(cmd, args, env, stdin);
        if cmd.ends_with("pg_restore") && args.first() == Some(&"-l") {
            let happens = self.read.lock().expect("what happens").take();
            if let Some(f) = happens {
                f();
            }
        }
        r
    }
    fn run_sql(&self, c: &ops::one_query::RoleSql<'_>, sql: &str) -> Result<Vec<u8>, String> {
        self.srv.run_sql(c, sql)
    }
    fn sleep_ms(&self, ms: u64) {
        self.srv.sleep_ms(ms)
    }
}

fn leaked() -> &'static FakeSystemOps {
    Box::leak(Box::new(FakeSystemOps::baked()))
}

/// A database or a role that appears after the look stops the create and
/// stays. What the create made before that goes again.
#[test]
fn what_appears_after_the_look_stays() {
    let _g = crate::sql_server_test_lock();
    k2_core::db::init_for_tests();
    let (fake, secrets) = (leaked(), MemSecretStore::default());
    let b = Between::new(fake);
    let w = Ws { ops: b, secrets: &secrets, id: first_workspace(16) };
    let has = |list: fn(&crate::sysops::FakePg) -> &Vec<String>, n: &str| list(&fake.pg.lock().expect("the server")).iter().any(|x| x == n);
    for (n, what) in ["late_db", "late_migrator", "late_agent"].into_iter().enumerate() {
        let name = format!("shop{n}");
        let theirs = if what == "late_db" { name.clone() } else { format!("{name}_{}", &what[5..]) };
        let t = theirs.clone();
        b.then(move || {
            let mut pg = fake.pg.lock().expect("the server");
            let list = if what == "late_db" { &mut pg.dbs } else { &mut pg.roles };
            list.push(t.clone());
        });
        told(fake);
        let e = w.make(None, Some(&name)).expect_err(what);
        assert_eq!(e.code(), "name_in_use", "{what}: {e:?}");
        assert!(e.hint().contains("appeared") && e.hint().contains("left as it was"), "{what}: {}", e.hint());
        let sent = told(fake);
        assert!(!sent.contains("ALTER ROLE"), "{what}: {sent}");
        assert!(!sent.contains(&format!("DROP ROLE IF EXISTS \"{theirs}\"")) && !sent.contains("DROP DATABASE"), "{what}: {sent}");
        assert!(has(|p| &p.dbs, &name) == (what == "late_db"), "{what}: the database");
        for role in [format!("{name}_migrator"), format!("{name}_agent")] {
            assert!(has(|p| &p.roles, &role) == (role == theirs), "{what}: {role}");
        }
        assert!(w.records().is_empty() && secrets.map.lock().expect("the secrets").is_empty(), "{what}: nothing is kept");
    }
}

/// A principal's answer to `body` at `door`.
fn asks(fake: &'static FakeSystemOps, id: &str, door: &dyn Fn(&[u8]) -> k2_daemon_ctx::CliResponse, body: &serde_json::Value) -> (String, serde_json::Value) {
    let who = HookPrincipal { workspace_uuid: id.to_string(), agent_address: "guest".into() };
    let r = crate::host::with_test_principal(Some(who), || routes::with_fake_ops(fake, || door(body.to_string().as_bytes())));
    (r.status.to_string(), serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("{e}: {}", r.body)))
}

/// Without a database of its own a workspace is told that, whatever its
/// right on the one shared with it.
#[test]
fn none_of_its_own_is_the_answer_whatever_is_shared() {
    let _home = k2_core::test_env::TempHome::new();
    let _g = crate::sql_server_test_lock();
    k2_core::db::init_for_tests();
    let _ = crate::host::ensure_standalone_test_vault();
    let (fake, secrets) = (leaked(), crate::secrets::FileSecretStore::default());
    let guest = first_workspace(16);
    let owner = workspace("the shop's");
    let shared = name_of(ops::create_database(fake, &secrets, &owner, 25, None, None));
    for level in ["read", "write"] {
        ops::grant_access(fake, &secrets, None, &shared, &guest, level, false, &[]).expect("shared");
        let body = serde_json::json!({ "project": format!("/tmp/again-{guest}"), "yes": true });
        for (what, door) in [("drop", routes::handle_drop as fn(&[u8]) -> _), ("migrate", routes::handle_migrate), ("dump", routes::handle_dump)] {
            let (status, v) = asks(fake, &guest, &door, &body);
            let hint = v["error"]["hint"].as_str().unwrap_or_default();
            assert!(status.starts_with("404") && v["error"]["code"] == "not_found", "{what} with {level}: {status} {v}");
            assert!(hint.contains("no database of its own") && hint.contains(&format!("{shared} (workspace the shop's")), "{what} with {level}: {hint}");
        }
    }
}

/// A route as the test calls it: the request's body, the answer.
type Door = Box<dyn Fn(&[u8]) -> k2_daemon_ctx::CliResponse>;

/// Each answer about documents and rows in a shared database says which one
/// and whose; about the workspace's own, nothing more.
#[test]
fn documents_and_rows_of_a_shared_database_say_so() {
    let _home = k2_core::test_env::TempHome::new();
    let _g = crate::sql_server_test_lock();
    k2_core::db::init_for_tests();
    let _ = crate::host::ensure_standalone_test_vault();
    let (fake, secrets) = (leaked(), crate::secrets::FileSecretStore::default());
    let guest = first_workspace(16);
    let owner = workspace("the shop's");
    let shared = name_of(ops::create_database(fake, &secrets, &owner, 25, None, None));
    ops::grant_access(fake, &secrets, None, &shared, &guest, "write", false, &[]).expect("shared");
    let path = format!("/tmp/again-{guest}");
    let get = |f: fn(&std::collections::HashMap<String, String>) -> k2_daemon_ctx::CliResponse| {
        move |b: &[u8]| {
            let v: serde_json::Value = serde_json::from_slice(b).expect("the question");
            f(&v.as_object().expect("an object").iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect())
        }
    };
    let each = |db: &str, want: serde_json::Value| {
        {
            let mut pg = fake.pg.lock().expect("the server");
            pg.tables.insert((db.to_string(), "orders".into()));
            pg.dump_rows.entry((db.to_string(), "orders".into())).or_default().insert("1".into(), serde_json::json!({ "id": "1", "n": 1 }));
        }
        let doc = serde_json::json!({ "project": path, "name": "notes", "id": "a", "json": { "x": 1 } });
        let row = serde_json::json!({ "project": path, "table": "orders", "id": "1", "row": { "n": 2 } });
        let new = serde_json::json!({ "project": path, "table": "orders", "row": { "id": "2", "n": 2 } });
        let doors: Vec<(&str, Door, &serde_json::Value)> = vec![
            ("store create", Box::new(routes::handle_store_create), &doc),
            ("store put", Box::new(routes::handle_store_put), &doc),
            ("store list", Box::new(get(routes::handle_store_list)), &doc),
            ("store get", Box::new(get(routes::handle_store_get)), &doc),
            ("store query", Box::new(get(routes::handle_store_query)), &doc),
            ("store rm", Box::new(routes::handle_store_rm), &doc),
            ("store drop", Box::new(routes::handle_store_drop), &doc),
            ("tables", Box::new(get(routes::handle_dump_tables)), &row),
            ("rows", Box::new(get(routes::handle_dump_rows)), &row),
            ("rows insert", Box::new(routes::handle_dump_insert), &new),
            ("rows update", Box::new(routes::handle_dump_update), &row),
            ("rows delete", Box::new(routes::handle_dump_delete), &row),
        ];
        for (what, door, body) in doors {
            let (status, v) = asks(fake, &guest, &door, body);
            assert!(status.starts_with("200"), "{what}: {status} {v}");
            assert_eq!(v["shared"], want, "{what}: {v}");
        }
    };
    each(&shared, serde_json::json!({ "database": shared, "workspace": "the shop's" }));
    let own = name_of(ops::create_database(fake, &secrets, &guest, 25, None, None));
    each(&own, serde_json::Value::Null);
}

/// The database a workspace's DATABASE_URL in the vault names.
fn url_names(id: &str) -> String {
    use k2_vault::SecretStore as _;
    let vault = crate::host::ensure_standalone_test_vault();
    let sel = k2_vault::Selector::user(k2_vault::Scope::workspace(id), "DATABASE_URL");
    let r = vault.resolve(&sel, k2_vault::Use::System, &k2_vault::Requester::System("db".into())).unwrap_or_else(|e| panic!("{}", e.hint));
    std::str::from_utf8(r.value.expose()).expect("text").rsplit('/').next().expect("a name").to_string()
}

/// A restore with no database left looks at the dump first, then makes one,
/// says so, and keeps its URL as a create does.
#[test]
fn a_restore_looks_before_it_makes_a_database() {
    let _home = k2_core::test_env::TempHome::new();
    let _g = crate::sql_server_test_lock();
    k2_core::db::init_for_tests();
    let _ = crate::host::ensure_standalone_test_vault();
    let fake = leaked();
    let id = first_workspace(16);
    let path = format!("/tmp/again-{id}");
    let dumps = k2_core::workspace_dot_dir(std::path::Path::new(&path)).join("db/dumps");
    std::fs::create_dir_all(&dumps).expect("a folder");
    let post = |door: fn(&[u8]) -> k2_daemon_ctx::CliResponse, body: serde_json::Value| -> (String, serde_json::Value) {
        let r = routes::with_fake_ops(fake, || door(body.to_string().as_bytes()));
        (r.status.to_string(), serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("{e}: {}", r.body)))
    };
    let (_, v) = post(routes::handle_create, serde_json::json!({ "project": path }));
    let first = v["name"].as_str().expect("its name").to_string();
    assert_eq!(url_names(&id), first);
    let (status, v) = post(routes::handle_drop, serde_json::json!({ "project": path, "yes": true }));
    assert!(status.starts_with("200"), "{v}");

    std::fs::write(dumps.join("x.dump"), b"").expect("a dump");
    let restore = || post(routes::handle_restore, serde_json::json!({ "project": path, "file": ".k2/db/dumps/x.dump" }));
    told(fake);
    for grants in [None, Some("not one"), Some(r#"{"grants":[{"projectId":"a","level":"sometimes"}]}"#)] {
        if let Some(g) = grants {
            std::fs::write(dumps.join("x.dump.grants.json"), g).expect("a grants file");
        }
        let (status, v) = restore();
        assert!(!status.starts_with("200") && v.get("created").is_none(), "{grants:?}: {v}");
        assert_eq!(told(fake), "", "{grants:?}: nothing was sent");
        let h = k2_core::db::shared();
        let live: i64 = h.lock().query_row("SELECT COUNT(*) FROM sql_databases WHERE status != 'dropped'", [], |r| r.get(0)).expect("the records");
        assert_eq!(live, 0, "{grants:?}: no database was made");
    }
    std::fs::write(dumps.join("x.dump.grants.json"), r#"{"grants":[]}"#).expect("a grants file");
    let (status, v) = restore();
    assert!(status.starts_with("200"), "{v}");
    let second = format!("{first}_2");
    assert_eq!(v["created"], second.as_str(), "{v}");
    let notes: Vec<&str> = v["notes"].as_array().expect("notes").iter().filter_map(|n| n.as_str()).collect();
    assert!(notes[0].contains(&format!("new database: {second}")), "{notes:?}");
    assert!(notes.iter().any(|n| n.contains("DATABASE_URL") && n.contains(&format!("pointed to {first}, which was dropped"))), "{notes:?}");
    assert_eq!(url_names(&id), second);
    // Into the one there is: nothing is made, and nothing said about it.
    let (_, v) = restore();
    assert!(v.get("created").is_none() && v.get("kept").is_none(), "{v}");
    let _ = std::fs::remove_dir_all(&path);
}

/// A dump in a new workspace's folder: the workspace, its folder, the path
/// to the dump's own.
fn with_dump(major: i64) -> (String, String, std::path::PathBuf) {
    let id = first_workspace(major);
    let path = format!("/tmp/again-{id}");
    let dumps = k2_core::workspace_dot_dir(std::path::Path::new(&path)).join("db/dumps");
    std::fs::create_dir_all(&dumps).expect("a folder");
    std::fs::write(dumps.join("x.dump"), b"").expect("a dump");
    (id, path, dumps)
}

/// A database that is made while a restore looks at its dump is somebody
/// else's: nothing is restored over it, and nobody is told to drop it.
#[test]
fn a_restore_writes_only_into_a_database_it_made() {
    let _home = k2_core::test_env::TempHome::new();
    let _g = crate::sql_server_test_lock();
    k2_core::db::init_for_tests();
    let _ = crate::host::ensure_standalone_test_vault();
    let fake = leaked();
    let b = Between::new(fake);
    let (id, path, dumps) = with_dump(16);
    std::fs::write(dumps.join("x.dump.grants.json"), r#"{"grants":[]}"#).expect("a grants file");
    let w = id.clone();
    *b.read.lock().expect("what happens") = Some(Box::new(move || {
        let secrets = crate::secrets::FileSecretStore::default();
        name_of(ops::create_database(fake, &secrets, &w, 25, None, Some("fresh")));
    }));
    let body = serde_json::json!({ "project": path, "file": ".k2/db/dumps/x.dump" }).to_string();
    let r = routes::with_test_ops(b, || routes::handle_restore(body.as_bytes()));
    let v: serde_json::Value = serde_json::from_str(&r.body).expect("JSON");
    assert_eq!(v["error"]["code"], "not_ready", "{v}");
    let hint = v["error"]["hint"].as_str().expect("a hint");
    assert!(hint.contains("--db fresh") && !hint.contains("db drop"), "{hint}");
    assert!(!fake.recorded().iter().any(|c| c.contains("pg_restore") && c.contains("fresh")), "{:?}", fake.recorded());
    let names: Vec<String> = Ws { ops: fake, secrets: &MemSecretStore::default(), id }.records();
    assert_eq!(names, ["active fresh"]);
    let _ = std::fs::remove_dir_all(&path);
}

/// The grants file passes the same check as the dump: a link out of the
/// workspace is refused unread.
#[test]
#[cfg(unix)]
fn a_grants_file_that_links_out_of_the_workspace_is_refused() {
    let _home = k2_core::test_env::TempHome::new();
    let _g = crate::sql_server_test_lock();
    k2_core::db::init_for_tests();
    let _ = crate::host::ensure_standalone_test_vault();
    let fake = leaked();
    let secrets = crate::secrets::FileSecretStore::default();
    let (id, path, dumps) = with_dump(16);
    let outside = std::env::temp_dir().join(format!("k2-outside-{id}.json"));
    std::fs::write(&outside, r#"{"grants":[{"projectId":"not-yours","level":"read"}]}"#).expect("a file outside");
    let at = dumps.join("x.dump.grants.json");
    std::os::unix::fs::symlink(&outside, &at).expect("a link");
    let restore = || routes::with_fake_ops(fake, || ops::restore_db(fake, &secrets, &id, None, &path, ".k2/db/dumps/x.dump"));
    let e = restore().expect_err("outside");
    assert_eq!(e.code(), "usage", "{e:?}");
    assert!(e.hint().contains("escapes the workspace") && !e.hint().contains("not-yours"), "{}", e.hint());
    // With a database there too, and a link that stays inside is fine.
    name_of(ops::create_database(fake, &secrets, &id, 25, None, None));
    assert_eq!(restore().expect_err("outside").code(), "usage");
    std::fs::write(dumps.join("real.json"), r#"{"grants":[]}"#).expect("a grants file");
    std::fs::remove_file(&at).expect("the link");
    std::os::unix::fs::symlink(dumps.join("real.json"), &at).expect("a link inside");
    restore().unwrap_or_else(|e| panic!("{}", e.hint()));
    for p in [outside, std::path::PathBuf::from(&path)] {
        let _ = std::fs::remove_file(&p).or_else(|_| std::fs::remove_dir_all(&p));
    }
}

/// After its last grant is taken back, a workspace's login is still there
/// with a password nobody keeps. Its first database gets the next
/// name, and the login stays as it is.
#[test]
fn a_first_database_after_a_revoke_gets_the_next_name() {
    let _g = crate::sql_server_test_lock();
    k2_core::db::init_for_tests();
    let (fake, secrets) = (FakeSystemOps::baked(), MemSecretStore::default());
    let id = first_workspace(16);
    let owner = workspace("the shop's");
    let shared = name_of(ops::create_database(&fake, &secrets, &owner, 25, None, None));
    ops::grant_access(&fake, &secrets, None, &shared, &id, "read", false, &[]).expect("shared");
    ops::revoke_access(&fake, None, &shared, &id).expect("taken back");
    told(&fake);
    assert_eq!(name_of(ops::create_database(&fake, &secrets, &id, 25, None, None)), format!("{}_2", ops::pg_ident_for_project(&id)));
    let sent = told(&fake);
    assert!(!sent.contains(&format!("\"{}\"", ops::default_agent_role(&id))), "its login isn't touched: {sent}");
}

/// The workspace's own login as the bind role of another database is that
/// database's: the workspace's first database gets the next name.
#[test]
fn a_login_that_binds_another_database_is_its() {
    let _g = crate::sql_server_test_lock();
    k2_core::db::init_for_tests();
    let (fake, secrets) = (FakeSystemOps::baked(), MemSecretStore::default());
    let id = first_workspace(16);
    let owner = workspace("binds it");
    sql(
        "INSERT INTO sql_databases (id, project_id, name, status, created_at, bind_role) VALUES ('bound', ?1, 'bound', 'active', 1, ?2)",
        &[&owner, &ops::default_agent_role(&id)],
    );
    assert_eq!(name_of(ops::create_database(&fake, &secrets, &id, 25, None, None)), format!("{}_2", ops::pg_ident_for_project(&id)));
    sql("DELETE FROM sql_databases", &[]);
}

/// A database made for a restore is held from its create on: a drop can't
/// come between the create and the restore into it.
#[test]
fn a_database_made_for_a_restore_is_held_from_its_create() {
    let _home = k2_core::test_env::TempHome::new();
    let _g = crate::sql_server_test_lock();
    k2_core::db::init_for_tests();
    let _ = crate::host::ensure_standalone_test_vault();
    let (fake, secrets) = (FakeSystemOps::baked(), MemSecretStore::default());
    let id = first_workspace(16);
    let (made, held) = ops::restore_grants::make_one(&fake, &secrets, &id).expect("made");
    assert_eq!(made.name, ops::pg_ident_for_project(&id));
    let e = ops::drop_database(&fake, &id).expect_err("held");
    assert_eq!(e.code(), "not_ready", "{e:?}");
    drop(held);
    ops::drop_database(&fake, &id).expect("dropped once it is free");
}

/// A --name no database may have is refused before a cluster is asked or
/// made for it.
#[test]
fn a_bad_name_is_refused_before_its_cluster() {
    let _g = crate::sql_server_test_lock();
    k2_core::db::init_for_tests();
    let (fake, secrets) = (FakeSystemOps::baked(), MemSecretStore::default());
    let id = first_workspace(16);
    for bad in ["bad__name", "bad_", "pg_shop"] {
        let e = ops::create_database_on(&fake, &secrets, &id, 25, None, Some(bad), Some(17)).expect_err("a bad name");
        assert_eq!(e.code(), "usage", "{bad}: {e:?}");
    }
    assert_eq!(told(&fake), "", "nothing was sent");
}

/// Whatever makes a database or a login waits for its turn.
#[test]
fn a_create_and_a_drop_wait_for_the_turn() {
    let _g = crate::sql_server_test_lock();
    k2_core::db::init_for_tests();
    let (fake, secrets) = (FakeSystemOps::baked(), MemSecretStore::default());
    let id = first_workspace(16);
    let done = std::sync::atomic::AtomicUsize::new(0);
    let turn = ops::turn::take();
    std::thread::scope(|s| {
        s.spawn(|| {
            name_of(ops::create_database(&fake, &secrets, &id, 25, Some("a"), None));
            done.store(1, std::sync::atomic::Ordering::SeqCst);
            ops::drop_database(&fake, &id).expect("drop");
            done.store(2, std::sync::atomic::Ordering::SeqCst);
        });
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert_eq!(done.load(std::sync::atomic::Ordering::SeqCst), 0, "it waits");
        assert!(fake.pg.lock().expect("the server").dbs.is_empty());
        drop(turn);
    });
    assert_eq!(done.load(std::sync::atomic::Ordering::SeqCst), 2);
}

/// What a drop without a name answered that waited for its turn, and what is
/// there after it.
struct Waited {
    /// The database it found first.
    first: String,
    status: String,
    code: String,
    hint: String,
    /// What was sent to Postgres from the change on.
    sent: String,
    dbs: Vec<String>,
    records: Vec<String>,
}

/// A drop finds the workspace's one database (`test`: its test database) and
/// has its lock; `meanwhile` changes the databases before its turn comes.
fn a_drop_waits_while(test: bool, meanwhile: fn(&Ws, &str)) -> Waited {
    let _home = k2_core::test_env::TempHome::new();
    let _g = crate::sql_server_test_lock();
    k2_core::db::init_for_tests();
    let _ = crate::host::ensure_standalone_test_vault();
    let (fake, secrets) = (leaked(), MemSecretStore::default());
    let w = Ws { ops: fake, secrets: &secrets, id: first_workspace(16) };
    let first = name_of(if test { w.test(None) } else { w.make(None, None) });
    let body = serde_json::json!({ "project": format!("/tmp/again-{}", w.id), "yes": true, "test": test }).to_string();
    let r = std::thread::scope(|s| {
        let turn = ops::turn::take();
        let drops = s.spawn(|| routes::with_fake_ops(fake, || routes::handle_drop(body.as_bytes())));
        let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !crate::switch::is_held(&first) {
            assert!(std::time::Instant::now() < until, "the drop never had the database");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        meanwhile(&w, &first);
        told(fake);
        drop(turn);
        drops.join().expect("the drop answers")
    });
    let v: serde_json::Value = serde_json::from_str(&r.body).expect("JSON");
    let text = |k: &str| v["error"][k].as_str().unwrap_or_else(|| panic!("an error with a {k}: {v}")).to_string();
    let dbs = fake.pg.lock().expect("the server").dbs.clone();
    Waited { first, status: r.status.to_string(), code: text("code"), hint: text("hint"), sent: told(fake), dbs, records: w.records() }
}

/// The database goes, as a drop of it does.
fn it_goes(w: &Ws, name: &str) {
    let row = ops::active_row_by_name(name).unwrap_or_else(|e| panic!("{}", e.hint()));
    ops::drop_row(w.ops, &row).unwrap_or_else(|e| panic!("{}", e.hint()));
}

/// A second database is there when its turn comes: the drop asks which one.
#[test]
fn a_drop_that_waited_asks_which_of_two() {
    let r = a_drop_waits_while(false, |w, _| {
        name_of(w.make(None, Some("second")));
    });
    assert_eq!((r.status.as_str(), r.code.as_str()), ("400 Bad Request", "usage"), "{}", r.hint);
    assert!(r.hint.contains("Nothing was dropped"), "{}", r.hint);
    for name in [r.first.as_str(), "second"] {
        assert!(r.hint.contains(&format!("{CLI_NAME} db drop --db {name} --yes")), "{}", r.hint);
    }
    assert_eq!((r.sent.as_str(), r.dbs), ("", vec![r.first.clone(), "second".into()]));
    assert_eq!(r.records, [format!("active {}", r.first), "active second".into()]);
}

/// Another database is there in its place: the drop leaves that one.
#[test]
fn a_drop_that_waited_leaves_the_one_in_its_place() {
    let r = a_drop_waits_while(false, |w, first| {
        it_goes(w, first);
        name_of(w.make(None, None));
    });
    assert_eq!((r.status.as_str(), r.code.as_str()), ("409 Conflict", "not_ready"), "{}", r.hint);
    assert!(r.hint.contains("nothing was dropped") && r.hint.contains(&format!("{CLI_NAME} db list")), "{}", r.hint);
    assert_eq!((r.sent.as_str(), r.dbs), ("", vec![format!("{}_2", r.first)]));
    assert_eq!(r.records, [format!("dropped {} (when)", r.first), format!("active {}_2", r.first)]);
}

/// None is there: the drop says so, and sends nothing.
#[test]
fn a_drop_that_waited_finds_none() {
    let r = a_drop_waits_while(false, it_goes);
    assert_eq!((r.status.as_str(), r.code.as_str()), ("404 Not Found", "not_found"), "{}", r.hint);
    assert!(r.hint.contains("no database of its own"), "{}", r.hint);
    assert_eq!((r.sent.as_str(), r.dbs), ("", vec![]));
    assert_eq!(r.records, [format!("dropped {} (when)", r.first)]);
}

/// `--test`: another test database is there in its place, and it stays.
#[test]
fn a_drop_that_waited_leaves_another_test_database() {
    let r = a_drop_waits_while(true, |w, _| {
        let row = ops::test_row(&w.id).unwrap_or_else(|e| panic!("{}", e.hint()));
        ops::drop_row(w.ops, &row).unwrap_or_else(|e| panic!("{}", e.hint()));
        name_of(w.test(None));
    });
    assert_eq!((r.status.as_str(), r.code.as_str()), ("409 Conflict", "not_ready"), "{}", r.hint);
    assert!(r.hint.contains("nothing was dropped"), "{}", r.hint);
    assert_eq!((r.sent.as_str(), r.dbs), ("", vec![format!("{}_2", r.first)]));
    assert_eq!(r.records, [format!("dropped {} (when)", r.first), format!("test {}_2", r.first)]);
}

/// Names Postgres keeps for itself, and whose a name is when one workspace's
/// is the start of another's.
#[test]
fn a_name_is_its_longest_owners() {
    let _g = crate::sql_server_test_lock();
    k2_core::db::init_for_tests();
    let (fake, secrets) = (FakeSystemOps::baked(), MemSecretStore::default());
    first_workspace(16);
    for id in ["proj", "proj_2"] {
        sql("INSERT OR REPLACE INTO projects (id, name, path) VALUES (?1, ?1, ?2)", &[&id, &format!("/tmp/again-{id}")]);
    }
    let of = |id: &str| Ws { ops: &fake, secrets: &secrets, id: id.into() };
    assert_eq!(of("proj").make(None, Some("ws_proj_2_test")).expect_err("the longer one's").code(), "name_in_use");
    assert_eq!(name_of(of("proj_2").make(None, None)), "ws_proj_2");
    assert_eq!(name_of(of("proj").make(None, None)), "ws_proj");
    let e = of("proj").make(None, Some("pg_shop")).expect_err("Postgres's own");
    assert_eq!(e.code(), "usage", "{e:?}");
    sql("DELETE FROM sql_databases", &[]);
    sql("DELETE FROM projects WHERE id IN ('proj', 'proj_2')", &[]);
}

/// Another session makes the database, or one of its roles, between the look
/// and the create: it keeps its rows, its password and its login right. The
/// workspace's own login is let in only when it can't sign in yet.
#[test]
#[ignore = "runs only with REALPG_CREATE=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_what_appears_after_the_look_stays() {
    let (srv, _stop) = drill("btw", *BETWEEN);
    let _home = k2_core::test_env::TempHome::new();
    let _g = crate::sql_server_test_lock();
    k2_core::db::init_for_tests();
    let _ = crate::host::ensure_standalone_test_vault();
    let secrets = MemSecretStore::default();
    let b = Between::new(srv);
    let w = Ws { ops: b, secrets: &secrets, id: first_workspace(srv.major() as i64) };
    let on = |f: &dyn Fn() -> Res| routes::with_test_ops(b, f).map_err(|e| format!("{}: {}", e.code(), e.hint()));
    let mut f = Vec::new();
    let roles = |like: &str| srv.su("postgres", &format!("SELECT rolname || ' ' || rolcanlogin || ' ' || coalesce(md5(rolpassword), '-') FROM pg_authid WHERE rolname LIKE '{like}' ORDER BY 1;"));
    let refused = |r: &Result<serde_json::Value, String>| r.as_ref().is_err_and(|e| e.starts_with("name_in_use") && e.contains("left as it was"));

    b.then(move || {
        srv.su("postgres", "CREATE DATABASE late;");
        srv.su("late", "CREATE TABLE kept (x int); INSERT INTO kept VALUES (7);");
    });
    let got = on(&|| w.make(None, Some("late")));
    check("a database that appears stops the create", refused(&got), &got, &mut f);
    let there = srv.su("postgres", "SELECT count(*) FROM pg_database WHERE datname = 'late';");
    check("it is still there", there == ["1"], &there, &mut f);
    if there == ["1"] {
        let rows = srv.su("late", "SELECT x FROM kept;");
        check("with its rows", rows == ["7"], &rows, &mut f);
    }
    check("the create's own roles went", roles("late\\_%").is_empty(), roles("late\\_%"), &mut f);

    for (name, theirs, made) in [
        ("latem", "latem_migrator", "CREATE ROLE latem_migrator LOGIN PASSWORD 'theirs';"),
        ("latea", "latea_agent", "CREATE ROLE latea_agent LOGIN PASSWORD 'theirs';"),
        ("laten", "laten_agent", "CREATE ROLE laten_agent NOLOGIN;"),
    ] {
        let was = std::sync::Arc::new(Mutex::new(Vec::new()));
        let seen = was.clone();
        b.then(move || {
            srv.su("postgres", made);
            *seen.lock().expect("as it was made") = srv.su("postgres", &format!("SELECT rolname || ' ' || rolcanlogin || ' ' || coalesce(md5(rolpassword), '-') FROM pg_authid WHERE rolname = '{theirs}';"));
        });
        let got = on(&|| w.make(None, Some(name)));
        check(&format!("{theirs} that appears stops the create"), refused(&got), &got, &mut f);
        let now = roles(&format!("{name}\\_%"));
        check(&format!("{theirs} is as it was, and alone"), now == *was.lock().expect("as it was made"), &now, &mut f);
        let dbs = srv.su("postgres", &format!("SELECT count(*) FROM pg_database WHERE datname = '{name}';"));
        check(&format!("{name}: no database"), dbs == ["0"], &dbs, &mut f);
    }
    let kept = secrets.map.lock().expect("the secrets").len();
    check("no secret is kept for what wasn't made", kept == 0, kept, &mut f);

    // Its own login, as a restore leaves one: let in, and only a name again
    // when the create can't finish.
    let own = ops::default_agent_role(&w.id);
    srv.su("postgres", &format!("CREATE ROLE \"{own}\" NOLOGIN;"));
    sql("CREATE TRIGGER no_more BEFORE INSERT ON sql_databases BEGIN SELECT RAISE(ABORT, 'no more'); END", &[]);
    let got = on(&|| w.make(None, None));
    sql("DROP TRIGGER no_more", &[]);
    let now = srv.su("postgres", &format!("SELECT rolcanlogin FROM pg_roles WHERE rolname = '{own}';"));
    check("a create that fails leaves the login a name", got.is_err() && now == ["f"], (&got, &now), &mut f);
    let as_it_was = srv.su("postgres", &format!("SELECT rolpassword IS NULL, rolinherit FROM pg_authid WHERE rolname = '{own}';"));
    check("without a password, and inheriting as it did", as_it_was == ["t|t"], &as_it_was, &mut f);
    // The role of a database shared with it, on record here, is no reason
    // against it.
    let other = workspace("its owner");
    sql("INSERT INTO sql_databases (id, project_id, name, status, created_at) VALUES (?1, ?1, 'shared_one', 'active', 1)", &[&other]);
    sql("INSERT INTO sql_grants (database_id, project_id, level, can_manage, created_at, updated_at) VALUES (?1, ?2, 'read', 0, 1, 1)", &[&other, &w.id]);
    let grant_role = ops::groups::group_role("shared_one", &w.id);
    srv.su("postgres", &format!("CREATE ROLE \"{grant_role}\" NOLOGIN; GRANT \"{grant_role}\" TO \"{own}\";"));
    let got = on(&|| w.make(None, None));
    let name = ops::pg_ident_for_project(&w.id);
    check("its first database has its own login", got.as_ref().is_ok_and(|v| v["name"] == name.as_str()), &got, &mut f);
    let pw = secrets.map.lock().expect("the secrets").iter().find(|(k, _)| k.contains("_agent_")).map(|(_, v)| v.clone()).unwrap_or_default();
    let port = srv.port.to_string();
    let signs_in = |role: &str, db: &str, pw: &str| {
        let args = ["-X", "-tA", "-h", "127.0.0.1", "-p", port.as_str(), "-U", role, "-d", db, "-c", "SELECT 1;"];
        crate::test_pg::run(&format!("{}/psql", crate::test_pg::bin()), &args, &[("PGPASSWORD", pw)], None)
    };
    let r = signs_in(&own, &name, &pw);
    check("which signs in", r.as_deref() == Ok("1"), &r, &mut f);

    // One that somebody switched off, gave a power or a right elsewhere, put
    // into another role or another role into it, is no name a restore left:
    // it stays as it is.
    let theirs = ops::groups::group_role("shared_one", &other);
    srv.su("postgres", &format!("CREATE ROLE boss NOLOGIN CREATEROLE; CREATE ROLE shop__ws_0123456789 NOLOGIN; CREATE ROLE \"{theirs}\" NOLOGIN; CREATE ROLE rider NOLOGIN;"));
    let in_theirs = format!("CREATE ROLE {{r}} NOLOGIN; GRANT \"{theirs}\" TO {{r}};");
    // The first workspace's own database, not shared with the others.
    let in_its_database = format!("CREATE ROLE {{r}} NOLOGIN; GRANT CONNECT ON DATABASE \"{name}\" TO {{r}};");
    for (what, make) in [
        ("with a right in a database not shared with it", "CREATE ROLE {r} NOLOGIN; GRANT CONNECT ON DATABASE postgres TO {r};"),
        ("with a right in another workspace's database", in_its_database.as_str()),
        ("with a right on a schema elsewhere", "CREATE ROLE {r} NOLOGIN; GRANT USAGE ON SCHEMA public TO {r};"),
        ("in another workspace's grant role", in_theirs.as_str()),
        ("with a member", "CREATE ROLE {r} NOLOGIN; GRANT {r} TO rider;"),
        ("switched off", "CREATE ROLE {r} LOGIN PASSWORD 'theirs'; ALTER ROLE {r} NOLOGIN;"),
        ("with a power", "CREATE ROLE {r} NOLOGIN CREATEDB;"),
        ("in another role", "CREATE ROLE {r} NOLOGIN; GRANT boss TO {r};"),
        // Named like a grant's role, with no record of one.
        ("in a role only named like a grant's", "CREATE ROLE {r} NOLOGIN; GRANT shop__ws_0123456789 TO {r};"),
        ("an owner", "CREATE ROLE {r} NOLOGIN; CREATE SCHEMA off AUTHORIZATION {r};"),
    ] {
        let c = Ws { ops: b, secrets: &secrets, id: workspace(what) };
        let own = ops::default_agent_role(&c.id);
        srv.su("postgres", &make.replace("{r}", &format!("\"{own}\"")));
        let before = roles(&own.replace('_', "\\_"));
        let got = on(&|| c.make(None, None));
        let next = format!("{}_2", ops::pg_ident_for_project(&c.id));
        check(&format!("a login {what}: its database gets the next name"), got.as_ref().is_ok_and(|v| v["name"] == next.as_str()), &got, &mut f);
        let after = roles(&own.replace('_', "\\_"));
        check(&format!("a login {what} stays as it is"), before.len() == 1 && before == after, (&before, &after), &mut f);
    }

    // Somebody sets its password at the same moment: theirs holds.
    let c = Ws { ops: b, secrets: &secrets, id: workspace("at once") };
    let own = ops::default_agent_role(&c.id);
    srv.su("postgres", &format!("CREATE ROLE \"{own}\" NOLOGIN;"));
    let r = own.clone();
    b.then(move || {
        let sql = format!("BEGIN; ALTER ROLE \"{r}\" LOGIN PASSWORD 'theirs'; SELECT pg_sleep(2); COMMIT;");
        std::thread::spawn(move || srv.su("postgres", &sql));
        std::thread::sleep(std::time::Duration::from_millis(700));
    });
    let got = on(&|| c.make(None, None));
    check("a login set at the same moment stops the create", refused(&got), &got, &mut f);
    let pw = signs_in(&own, "postgres", "theirs");
    check("and signs in with what it was given", pw.as_deref() == Ok("1"), &pw, &mut f);

    // A grant to a login with a right of its own and no password: it stays as
    // it is, and the grant goes on record and says why it can't sign in.
    let d = Ws { ops: b, secrets: &secrets, id: workspace("rights") };
    let own = ops::default_agent_role(&d.id);
    srv.su("postgres", &format!("CREATE ROLE \"{own}\" NOLOGIN CREATEDB;"));
    let before = roles(&own.replace('_', "\\_"));
    on(&|| w.make(None, Some("granted"))).expect("a database to share");
    let got = routes::with_test_ops(b, || ops::grant_access(b, &secrets, None, "granted", &d.id, "read", false, &[])).map_err(|e| e.hint().to_string());
    let notes = got.as_ref().map(|v| v["notes"].to_string()).unwrap_or_default();
    check("a grant to a login with rights of its own is on record", got.is_ok() && notes.contains("rights of its own") && !notes.contains("switched off"), &got, &mut f);
    let after = roles(&own.replace('_', "\\_"));
    check("and the login is as it was", before.len() == 1 && before == after, (&before, &after), &mut f);

    // One that signs in with a password nobody here has stays its owner's.
    let c = Ws { ops: b, secrets: &secrets, id: workspace("c") };
    let (own, name) = (ops::default_agent_role(&c.id), ops::pg_ident_for_project(&c.id));
    srv.su("postgres", &format!("CREATE ROLE \"{own}\" LOGIN PASSWORD 'by-hand';"));
    let before = srv.su("postgres", &format!("SELECT md5(rolpassword) FROM pg_authid WHERE rolname = '{own}';"));
    let got = on(&|| c.make(None, None));
    check("its database gets the next name", got.as_ref().is_ok_and(|v| v["name"] == format!("{name}_2").as_str()), &got, &mut f);
    let after = srv.su("postgres", &format!("SELECT md5(rolpassword) FROM pg_authid WHERE rolname = '{own}';"));
    check("and the login keeps its password", before == after, (&before, &after), &mut f);
    assert!(f.is_empty(), "{} check(s) failed:\n{}", f.len(), f.join("\n"));
}

/// A file that is no dump, with no database left to restore into.
#[test]
#[ignore = "runs only with REALPG_CREATE=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_a_file_that_is_no_dump_makes_no_database() {
    let (srv, _stop) = drill("nod", *NO_DUMP);
    let _home = k2_core::test_env::TempHome::new();
    let _g = crate::sql_server_test_lock();
    k2_core::db::init_for_tests();
    let _ = crate::host::ensure_standalone_test_vault();
    let secrets = MemSecretStore::default();
    let id = first_workspace(srv.major() as i64);
    let path = format!("/tmp/again-{id}");
    let dumps = k2_core::workspace_dot_dir(std::path::Path::new(&path)).join("db/dumps");
    std::fs::create_dir_all(&dumps).expect("a folder");
    std::fs::write(dumps.join("x.dump.grants.json"), r#"{"grants":[]}"#).expect("a grants file");
    let mut f = Vec::new();
    for (what, bytes) in [("text", &b"SELECT 1;"[..]), ("a cut one", &b"PGDMP\x01\x10"[..])] {
        std::fs::write(dumps.join("x.dump"), bytes).expect("a file");
        let got = routes::with_test_ops(srv, || ops::restore_db(srv, &secrets, &id, None, &path, ".k2/db/dumps/x.dump")).map_err(|e| e.hint().to_string());
        check(&format!("{what}: refused"), got.is_err(), &got, &mut f);
        let there = srv.su("postgres", "SELECT count(*) FROM pg_database WHERE datname LIKE 'ws\\_%'; SELECT count(*) FROM pg_roles WHERE rolname LIKE 'ws\\_%';");
        check(&format!("{what}: nothing was made"), there == ["0", "0"], &there, &mut f);
    }
    let _ = std::fs::remove_dir_all(&path);
    assert!(f.is_empty(), "{} check(s) failed:\n{}", f.len(), f.join("\n"));
}

/// A grant to a workspace's login that is made, given a power, or put into a
/// role between the grant's look and its statement: the grant stops, and the
/// login stays as it was made.
#[test]
#[ignore = "runs only with REALPG_CREATE=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_a_grant_leaves_a_login_that_changes_meanwhile() {
    let (srv, _stop) = drill("chg", *CHANGES);
    let _home = k2_core::test_env::TempHome::new();
    let _g = crate::sql_server_test_lock();
    k2_core::db::init_for_tests();
    let _ = crate::host::ensure_standalone_test_vault();
    let secrets = MemSecretStore::default();
    let b = Between::new(srv);
    let w = Ws { ops: b, secrets: &secrets, id: first_workspace(srv.major() as i64) };
    routes::with_test_ops(b, || w.make(None, Some("granted"))).map_err(|e| e.hint().to_string()).expect("a database to share");
    let grant = |id: &str| routes::with_test_ops(b, || ops::grant_access(b, &secrets, None, "granted", id, "read", false, &[])).map_err(|e| format!("{}: {}", e.code(), e.hint()));
    // Signs in, may make databases, has no password, is in how many roles.
    let role = |r: &str| srv.su("postgres", &format!("SELECT rolcanlogin, rolcreatedb, rolpassword IS NULL, (SELECT count(*) FROM pg_auth_members m WHERE m.member = a.oid) FROM pg_authid a WHERE rolname = '{r}';"));
    let port = srv.port.to_string();
    let signs_in = |role: &str, pw: &str| {
        let args = ["-X", "-tA", "-h", "127.0.0.1", "-p", port.as_str(), "-U", role, "-d", "postgres", "-c", "SELECT 1;"];
        crate::test_pg::run(&format!("{}/psql", crate::test_pg::bin()), &args, &[("PGPASSWORD", pw)], None)
    };
    let stopped = |r: &Result<serde_json::Value, String>| r.as_ref().is_err_and(|e| e.starts_with("not_ready") && e.contains("left as it is"));
    let mut f = Vec::new();
    srv.su("postgres", "CREATE ROLE boss NOLOGIN;");

    let c = workspace("made meanwhile");
    let own = ops::default_agent_role(&c);
    let r = own.clone();
    b.after(format!("SELECT rolname FROM pg_roles WHERE rolname = '{own}';"), move || {
        srv.su("postgres", &format!("CREATE ROLE \"{r}\" LOGIN PASSWORD 'theirs';"));
    });
    let got = grant(&c);
    check("a login made meanwhile stops the grant", stopped(&got), &got, &mut f);
    let now = role(&own);
    let pw = signs_in(&own, "theirs");
    check("and keeps what it was made with", now == ["t|f|f|0"] && pw.as_deref() == Ok("1"), (&now, &pw), &mut f);

    for (what, change) in [("given a power", "ALTER ROLE {r} CREATEDB;"), ("put into a role", "GRANT boss TO {r};")] {
        let c = workspace(what);
        let own = ops::default_agent_role(&c);
        srv.su("postgres", &format!("CREATE ROLE \"{own}\" NOLOGIN;"));
        let sql = change.replace("{r}", &format!("\"{own}\""));
        b.after(format!("THEN 'k2name' ELSE 'k2off' END FROM pg_catalog.pg_authid a WHERE a.rolname = '{own}';"), move || {
            srv.su("postgres", &sql);
        });
        let was = role(&own);
        let got = grant(&c);
        check(&format!("a login {what} meanwhile stops the grant"), stopped(&got), &got, &mut f);
        let now = role(&own);
        let want = if what == "given a power" { "f|t|t|0" } else { "f|f|t|1" };
        check(&format!("and stays as it was {what}"), was == ["f|f|t|0"] && now == [want], (&was, &now), &mut f);
    }
    assert!(f.is_empty(), "{} check(s) failed:\n{}", f.len(), f.join("\n"));
}
