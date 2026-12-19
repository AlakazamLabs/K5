//! A new database has its name and its roles to itself, and a dropped one's
//! name is not given to another: the same `--id` makes a new, empty database
//! under a new name, so whatever remembers a dropped name finds nothing.
//!
//! The last tests are `#[ignore]`: they run only with REALPG_CREATE=1 and a
//! Postgres server's binaries (`REALPG_BIN`), on Linux.
//! Run: `bash scripts/test/db-restore-drills.sh create` (Postgres 16 and 17).

use k2_core::brand::CLI_NAME;

use crate::ops;
use crate::secrets::MemSecretStore;
use crate::sysops::{FakeSystemOps, SystemOps};
use crate::test_pg::{check, Server};

#[path = "create_between_tests.rs"]
mod between;

type Res = Result<serde_json::Value, ops::OpsError>;

fn sql(sql: &str, args: &[&dyn rusqlite::ToSql]) {
    k2_core::db::shared().lock().execute(sql, args).unwrap_or_else(|e| panic!("{sql}: {e}"));
}

/// A workspace; its id.
fn workspace(name: &str) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    sql("INSERT INTO projects (id, name, path) VALUES (?1, ?2, ?3)", &[&id, &name, &format!("/tmp/again-{id}")]);
    id
}

/// One on an empty record of databases.
fn first_workspace(major: i64) -> String {
    for t in ["sql_grants", "sql_server", "sql_clusters", "sql_databases", "app_db_connections", "app_compat"] {
        sql(&format!("DELETE FROM {t}"), &[]);
    }
    sql("INSERT INTO sql_server (id, status, installed_major, listen, updated_at) VALUES (1, 'running', ?1, 'localhost', 1)", &[&major]);
    workspace("again")
}

struct Ws<'a> {
    ops: &'a dyn SystemOps,
    secrets: &'a MemSecretStore,
    id: String,
}

impl Ws<'_> {
    fn make(&self, id: Option<&str>, name: Option<&str>) -> Res {
        ops::create_database(self.ops, self.secrets, &self.id, 25, id, name)
    }
    fn create(&self, id: &str) -> Res {
        self.make(Some(id), None)
    }
    fn test(&self, id: Option<&str>) -> Res {
        ops::create_test_database(self.ops, self.secrets, &self.id, 25, id)
    }
    fn name(&self, id: &str) -> String {
        name_of(self.create(id))
    }
    fn drop(&self, id: &str) {
        ops::drop_database_db(self.ops, &self.id, Some(id)).unwrap_or_else(|e| panic!("drop {id}: {}", e.hint()));
    }
    /// The records: `status name`, oldest first.
    fn records(&self) -> Vec<String> {
        let h = k2_core::db::shared();
        let conn = h.lock();
        let mut st = conn.prepare("SELECT status || ' ' || name || CASE WHEN dropped_at IS NULL THEN '' ELSE ' (when)' END FROM sql_databases WHERE project_id = ?1 ORDER BY rowid").expect("records");
        let v = st.query_map([&self.id], |r| r.get(0)).expect("records").map(|r| r.expect("a record")).collect();
        v
    }
}

fn name_of(r: Res) -> String {
    let v = r.unwrap_or_else(|e| panic!("{}", e.hint()));
    v["name"].as_str().expect("its name").to_string()
}

/// What the fake server was told since the last look, names only asked for
/// left out.
fn told(fake: &FakeSystemOps) -> String {
    std::mem::take(&mut fake.pg.lock().expect("the server").helper_sql)
        .into_iter()
        .filter(|s| !s.contains("SELECT 'd ' || datname") && !s.contains("SELECT coalesce(rolpassword"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// An App of `ws` with an App's connection to database `db`.
fn app_on(app: &str, ws: &str, db: &str, as_name: &str) -> (String, String) {
    sql("INSERT OR IGNORE INTO apps (app_id, service_id, owner_workspace, state, created_by, created_at, updated_at) VALUES (?1, ?1, ?2, 'running', 'owner', 1, 1)", &[&app, &ws]);
    let (group, login) = (format!("{db}_app_{app}"), format!("{db}_app_{app}__g1"));
    sql(
        "INSERT INTO app_db_connections (app_id, as_name, database_id, database_name, database_project, group_role, login_role, inherit_from, created_by, created_at) \
         SELECT ?1, ?2, id, name, project_id, ?4, ?5, name || '_agent', 'owner', 1 FROM sql_databases WHERE name = ?3 AND status = 'active'",
        &[&app, &as_name, &db, &group, &login],
    );
    (group, login)
}

#[test]
fn the_same_id_makes_a_new_database_under_a_new_name() {
    let _g = crate::sql_server_test_lock();
    k2_core::db::init_for_tests();
    let (fake, secrets) = (FakeSystemOps::baked(), MemSecretStore::default());
    let w = Ws { ops: &fake, secrets: &secrets, id: first_workspace(16) };
    let first = w.name("try");
    assert_eq!(w.create("try").expect("the one there")["existing"], true);
    let mut want = vec![];
    for round in 2..=4 {
        w.drop("try");
        let v = w.create("try").unwrap_or_else(|e| panic!("round {round}: {}", e.hint()));
        let name = format!("{first}_{round}");
        assert_eq!((&v["name"], &v["existing"]), (&serde_json::json!(name), &serde_json::json!(false)));
        want.push(name);
    }
    let mut records = vec![format!("dropped {first} (when)"), format!("dropped {} (when)", want[0]), format!("dropped {} (when)", want[1])];
    records.push(format!("active {}", want[2]));
    assert_eq!(w.records(), records, "each dropped one keeps its record");
    assert_eq!(name_of(w.create("try")), want[2], "and the id answers the new one");

    // A create with no id and no name answers the workspace's default one,
    // also after a drop; a new id gets its own name beside it.
    assert_eq!(w.make(None, None).expect("the default one")["existing"], true);
    let other = w.name("Other one");
    assert_eq!(other, format!("{first}_other_one"));
    w.drop("Other one");
    assert_eq!(w.name("Other one"), format!("{first}_other_one_2"));
    w.drop("try");
    let v = w.make(None, None).expect("a new default one");
    assert_eq!((&v["name"], &v["existing"]), (&serde_json::json!(format!("{first}_5")), &serde_json::json!(false)));
    assert_eq!(w.make(None, None).expect("the default one")["existing"], true);

    // Another workspace's id of the same name is its own.
    let b = Ws { ops: &fake, secrets: &secrets, id: workspace("b") };
    assert!(!b.name("try").starts_with(&first));
}

#[test]
fn a_test_database_gets_a_new_name_too() {
    let _g = crate::sql_server_test_lock();
    k2_core::db::init_for_tests();
    let (fake, secrets) = (FakeSystemOps::baked(), MemSecretStore::default());
    let w = Ws { ops: &fake, secrets: &secrets, id: first_workspace(16) };
    let first = name_of(w.test(Some("t")));
    for round in 2..=3 {
        ops::drop_test_database(&fake, &w.id).expect("drop");
        let v = w.test(Some("t")).unwrap_or_else(|e| panic!("round {round}: {}", e.hint()));
        assert_eq!((&v["name"], &v["existing"]), (&serde_json::json!(format!("{first}_{round}")), &serde_json::json!(false)));
    }
    let sent = told(&fake);
    for role in [format!("{first}_agent"), format!("{first}_2_migrator")] {
        assert!(sent.contains(&format!("DROP ROLE IF EXISTS \"{role}\"")), "the dropped ones' roles go: {sent}");
    }
    // The live database never takes the test one's name.
    let e = w.make(None, Some(&format!("{}_test", ops::pg_ident_for_project(&w.id)))).expect_err("the test one's");
    assert_eq!(e.code(), "name_in_use", "{e:?}");
}

/// A name someone chose that something has is refused before anything is
/// made, and the answer names what has it.
#[test]
fn a_chosen_name_that_is_taken_is_refused() {
    let _g = crate::sql_server_test_lock();
    k2_core::db::init_for_tests();
    let (fake, secrets) = (FakeSystemOps::baked(), MemSecretStore::default());
    let w = Ws { ops: &fake, secrets: &secrets, id: first_workspace(16) };
    let b = Ws { ops: &fake, secrets: &secrets, id: workspace("b") };
    name_of(b.make(None, Some("theirs")));
    name_of(w.make(None, Some("gone")));
    w.drop("gone");
    {
        let mut pg = fake.pg.lock().expect("the server");
        pg.dbs.push("kept_copy".into());
        pg.roles.extend(["made_by_hand_migrator".into(), "reporting_agent".into()]);
    }
    sql("UPDATE sql_databases SET bind_role = 'auditor_agent' WHERE name = 'theirs'", &[]);
    told(&fake);
    let records = || k2_core::db::shared().lock().query_row("SELECT COUNT(*) FROM sql_databases", [], |r| r.get::<_, i64>(0)).expect("records");
    let before = records();
    let theirs = ops::pg_ident_for_project(&b.id);
    for (name, says) in [
        ("theirs", "another database"),
        ("gone", "was dropped"),
        ("kept_copy", "has a database named kept_copy"),
        ("made_by_hand", "role named made_by_hand_migrator"),
        ("reporting", "role named reporting_agent"),
        ("postgres", "has a database named postgres"),
        ("auditor", "bind role"),
        (&theirs, "another workspace's own"),
        (&format!("{theirs}_test"), "another workspace's own"),
        (&format!("{theirs}_2"), "another workspace's own"),
        // One this server doesn't have.
        ("ws_01234567_89ab_4cde_8f01_23456789abcd_test", "another workspace's own"),
    ] {
        if name == "postgres" {
            fake.pg.lock().expect("the server").dbs.push("postgres".into());
        }
        let e = w.make(None, Some(name)).expect_err(name);
        assert_eq!(e.code(), "name_in_use", "{name}: {e:?}");
        assert!(e.hint().contains(says) && e.hint().contains("--name"), "{name}: {}", e.hint());
        assert_eq!(told(&fake), "", "{name}: nothing was sent");
    }
    assert_eq!(records(), before);
    // The owner of a live one gets it back.
    assert_eq!(b.make(None, Some("theirs")).expect("theirs")["existing"], true);
}

/// A name chosen here moves on past whatever the server has, and leaves it.
#[test]
fn a_name_the_server_holds_is_left_alone() {
    let _g = crate::sql_server_test_lock();
    k2_core::db::init_for_tests();
    let (fake, secrets) = (FakeSystemOps::baked(), MemSecretStore::default());
    let w = Ws { ops: &fake, secrets: &secrets, id: first_workspace(16) };
    let base = ops::pg_ident_for_project(&w.id);
    {
        let mut pg = fake.pg.lock().expect("the server");
        pg.dbs.push(base.clone());
        pg.roles.push(format!("{base}_2_migrator"));
    }
    assert_eq!(w.name("try"), format!("{base}_3"));
    let sent = told(&fake);
    assert!(!sent.contains(&format!("\"{base}\"")) && !sent.contains(&format!("\"{base}_2_")) && !sent.contains("DROP DATABASE"), "{sent}");
}

/// The workspace's own login, made when another workspace shared a database
/// with it, is no reason for another name: its first database uses it.
#[test]
fn the_workspaces_own_login_is_its_own() {
    let _g = crate::sql_server_test_lock();
    k2_core::db::init_for_tests();
    let (fake, secrets) = (FakeSystemOps::baked(), MemSecretStore::default());
    let w = Ws { ops: &fake, secrets: &secrets, id: first_workspace(16) };
    let owner = Ws { ops: &fake, secrets: &secrets, id: workspace("b") };
    let shared = owner.name("shop");
    ops::grant_access(&fake, &secrets, None, &shared, &w.id, "read", false, &[]).expect("shared");
    let login = ops::default_agent_role(&w.id);
    assert!(fake.pg.lock().expect("the server").roles.contains(&login), "its login is there");
    assert_eq!(name_of(w.make(None, None)), ops::pg_ident_for_project(&w.id));
}

/// Every cluster is asked, and one that doesn't answer stops the create.
#[test]
fn every_cluster_is_asked_for_the_name() {
    let _g = crate::sql_server_test_lock();
    k2_core::db::init_for_tests();
    let (fake, secrets) = (FakeSystemOps::baked(), MemSecretStore::default());
    let w = Ws { ops: &fake, secrets: &secrets, id: first_workspace(17) };
    {
        let h = k2_core::db::shared();
        let conn = h.lock();
        for (major, port) in [(16, 5432), (17, 5433)] {
            let mut c = crate::cluster::Cluster::layout(major, port, "baked");
            c.role = "k2".into();
            c.state = "online".into();
            crate::cluster::record_in(&conn, &c, true).expect("a cluster");
        }
    }
    let make = |id: &str| ops::create_database_on(&fake, &secrets, &w.id, 25, Some(id), None, Some(17));
    name_of(make("try"));
    let asked = |what: &str| fake.recorded().iter().filter(|c| c.starts_with("helper psql") && c.contains("-tA") && c.contains(what)).count();
    assert!(asked("--cluster 17") > 0 && fake.recorded().iter().any(|c| c.starts_with("helper psql -d postgres") && c.contains("-tA")), "{:?}", fake.recorded());

    told(&fake);
    fake.pg.lock().expect("the server").refuse_sql = Some("SELECT 'd ' || datname".into());
    let e = make("more").expect_err("no answer");
    assert_eq!(e.code(), "not_ready", "{e:?}");
    assert!(e.hint().contains("no database was made") && e.hint().contains(&format!("{CLI_NAME} db clusters")), "{}", e.hint());
    assert_eq!((told(&fake).as_str(), w.records().len()), ("", 1));
}

/// `<name>_migrator` has to fit Postgres's 63 bytes.
#[test]
fn a_new_name_leaves_room_for_its_roles() {
    let _g = crate::sql_server_test_lock();
    k2_core::db::init_for_tests();
    let (fake, secrets) = (FakeSystemOps::baked(), MemSecretStore::default());
    let w = Ws { ops: &fake, secrets: &secrets, id: first_workspace(16) };
    for n in 55..=63 {
        let name = "a".repeat(n);
        // What Postgres makes of `<name>_agent` is a role that is there.
        fake.pg.lock().expect("the server").roles.push(format!("{name}_agent").chars().take(63).collect());
        let e = w.make(None, Some(&name)).expect_err("too long");
        assert_eq!(e.code(), "usage", "{e:?}");
        assert!(e.hint().contains(&n.to_string()) && e.hint().contains("54"), "{}", e.hint());
    }
    assert_eq!(told(&fake), "", "nothing was sent");
    fake.pg.lock().expect("the server").roles.clear();
    assert_eq!(name_of(w.make(None, Some(&"a".repeat(54)))).len(), 54);
    // However it is made: every length of id, a test database, and again
    // after each drop (as a restore does with no database left).
    let fits = |name: &str| assert!(name.len() <= 54 && name.starts_with("ws_"), "{name} ({})", name.len());
    let other = Ws { ops: &fake, secrets: &secrets, id: workspace("lengths") };
    fits(&other.name("first"));
    for n in (1..=70).step_by(3) {
        let id = "x".repeat(n);
        fits(&other.name(&id));
        other.drop(&id);
        fits(&other.name(&id));
        other.drop(&id);
    }
    for _ in 0..12 {
        fits(&name_of(other.test(Some(&"t".repeat(70)))));
        ops::drop_test_database(&fake, &other.id).expect("drop");
    }
    for _ in 0..12 {
        ops::drop_database(&fake, &other.id).expect("drop");
        fits(&name_of(other.make(None, None)));
    }
    // Ids that are the same up to there are still two databases.
    w.name("base");
    let long = |end: &str| format!("a-rather-long-name-for-a-database-{end}");
    let (one, two) = (w.name(&long("one")), w.name(&long("two")));
    assert!(one != two && one.len() <= 54 && two.len() <= 54, "{one} {two}");
    w.drop(&long("one"));
    let again = w.name(&long("one"));
    assert!(again != one && again != two && again.len() <= 54, "{again}");
    // A database on record with a longer name works.
    let old = "b".repeat(60);
    sql("UPDATE sql_databases SET name = ?1 WHERE name = ?2", &[&old, &two]);
    assert_eq!(w.make(None, Some(&old)).expect("there")["existing"], true);
    w.drop(&old);
}

/// `<database>__…` starts the names of one database's own roles, so no new
/// database has a `__`, or a `_` at its end that would make one.
#[test]
fn a_new_name_has_no_double_underscore() {
    let _g = crate::sql_server_test_lock();
    k2_core::db::init_for_tests();
    let (fake, secrets) = (FakeSystemOps::baked(), MemSecretStore::default());
    let w = Ws { ops: &fake, secrets: &secrets, id: first_workspace(16) };
    let base = w.name("first");
    for (id, name) in [
        ("a--b", "a_b"),
        ("a__b", "a_b_2"),
        ("-lead", "lead"),
        ("trail_", "trail"),
        ("Shop: EU / 2", "shop_eu_2"),
        // Cut in the middle of it, where a _ comes last.
        ("1234567890abc--tail", "1234567890abc"),
    ] {
        assert_eq!(w.name(id), format!("{base}_{name}"), "--id {id}");
        assert_eq!(w.create(id).expect("the one there")["existing"], true, "--id {id}");
    }
    assert_eq!(w.name("--"), format!("{base}_2"), "an id of nothing else");
    w.drop("trail_");
    assert_eq!(w.name("trail_"), format!("{base}_trail_2"));
    // A name someone chose is refused, with one that is fine.
    told(&fake);
    for (name, fine) in [("shop__eu", "--name shop_eu "), ("shop_", "--name shop "), ("Shop - EU", "--name shop_eu ")] {
        let e = w.make(None, Some(name)).expect_err(name);
        assert_eq!(e.code(), "usage", "{e:?}");
        assert!(e.hint().contains(fine), "{name}: {}", e.hint());
    }
    assert_eq!(told(&fake), "", "nothing was sent");
    // One on record works.
    sql("UPDATE sql_databases SET name = 'old__one_' WHERE name = ?1", &[&format!("{base}_a_b")]);
    assert_eq!(w.make(None, Some("old__one_")).expect("there")["existing"], true);
    w.drop("old__one_");
}

/// One `--id`, one database: the live and the test one don't share it.
#[test]
fn an_id_in_use_is_refused_before_anything_is_made() {
    let _g = crate::sql_server_test_lock();
    k2_core::db::init_for_tests();
    let (fake, secrets) = (FakeSystemOps::baked(), MemSecretStore::default());
    let w = Ws { ops: &fake, secrets: &secrets, id: first_workspace(16) };
    let live = w.name("a");
    told(&fake);
    let e = w.test(Some("a")).expect_err("the live one's id");
    assert_eq!(e.code(), "id_in_use", "{e:?}");
    assert!(e.hint().contains(&live), "{}", e.hint());
    let test = name_of(w.test(Some("t")));
    told(&fake);
    let e = w.create("t").expect_err("the test one's id");
    assert_eq!(e.code(), "id_in_use", "{e:?}");
    assert!(e.hint().contains(&test), "{}", e.hint());
    assert_eq!(told(&fake), "", "nothing was sent");
    assert_eq!(w.records(), [format!("active {live}"), format!("test {test}")]);
}

/// A create that fails half-way leaves nothing behind.
#[test]
fn a_create_that_fails_leaves_nothing() {
    let _g = crate::sql_server_test_lock();
    k2_core::db::init_for_tests();
    let (fake, secrets) = (FakeSystemOps::baked(), MemSecretStore::default());
    let w = Ws { ops: &fake, secrets: &secrets, id: first_workspace(16) };
    let name = ops::pg_ident_for_project(&w.id);
    fake.pg.lock().expect("the server").refuse_sql = Some("CREATE TABLE IF NOT EXISTS public._k2_store".into());
    let e = w.create("try").expect_err("the server refused a step");
    assert_eq!(e.code(), "engine", "{e:?}");
    {
        let mut pg = fake.pg.lock().expect("the server");
        pg.refuse_sql = None;
        assert!(!pg.dbs.contains(&name), "the database: {:?}", pg.dbs);
        assert!(!pg.roles.contains(&format!("{name}_migrator")), "its role: {:?}", pg.roles);
    }
    // Refused at the very end, by the records.
    sql("CREATE TRIGGER no_more BEFORE INSERT ON sql_databases BEGIN SELECT RAISE(ABORT, 'no more'); END", &[]);
    let e = w.create("try").expect_err("no record");
    sql("DROP TRIGGER no_more", &[]);
    assert!(e.hint().contains("no more"), "{}", e.hint());
    assert!(!fake.pg.lock().expect("the server").dbs.contains(&name), "the database went");
    assert!(w.records().is_empty());
    assert_eq!(w.name("try"), name, "and the name is free");
}

/// Creates at the same moment: one database for one id, and no more than
/// the cap.
#[test]
fn creates_at_the_same_moment_take_turns() {
    let _g = crate::sql_server_test_lock();
    k2_core::db::init_for_tests();
    let (fake, secrets) = (FakeSystemOps::baked(), MemSecretStore::default());
    let id = first_workspace(16);
    let at_once = |make: &(dyn Fn(usize) -> Res + Sync)| -> Vec<Res> {
        let start = std::sync::Barrier::new(8);
        std::thread::scope(|s| {
            let all: Vec<_> = (0..8)
                .map(|n| {
                    let start = &start;
                    s.spawn(move || {
                        start.wait();
                        make(n)
                    })
                })
                .collect();
            all.into_iter().map(|t| t.join().expect("a create")).collect()
        })
    };
    let names: std::collections::HashSet<String> = at_once(&|_| ops::create_database(&fake, &secrets, &id, 25, Some("same"), None)).into_iter().map(name_of).collect();
    assert_eq!(names.len(), 1, "{names:?}");
    let made = at_once(&|n| ops::create_database(&fake, &secrets, &id, 4, Some(&format!("n{n}")), None));
    assert_eq!(made.iter().filter(|r| r.is_ok()).count(), 3, "{made:?}");
    assert!(made.iter().filter_map(|r| r.as_ref().err()).all(|e| e.code() == "cap_reached"), "{made:?}");
    let w = Ws { ops: &fake, secrets: &secrets, id };
    assert_eq!(w.records().len(), 4);
}

/// A drop can't be undone, so with more than one database it has to say
/// which.
#[test]
fn a_drop_without_a_name_takes_the_only_one_or_nothing() {
    let _g = crate::sql_server_test_lock();
    k2_core::db::init_for_tests();
    let (fake, secrets) = (FakeSystemOps::baked(), MemSecretStore::default());
    let w = Ws { ops: &fake, secrets: &secrets, id: first_workspace(16) };
    let (shop, scratch) = (w.name("shop"), w.name("scratch"));
    told(&fake);
    let e = ops::drop_database_db(&fake, &w.id, None).expect_err("which one?");
    assert_eq!(e.code(), "usage", "{e:?}");
    for (name, id) in [(&shop, "shop"), (&scratch, "scratch")] {
        assert!(e.hint().contains(&format!("{CLI_NAME} db drop --db {name} --yes")), "the exact command for {name}: {}", e.hint());
        assert!(e.hint().contains(&format!("--id {id}")), "{}", e.hint());
    }
    assert_eq!(told(&fake), "", "nothing was sent");
    assert_eq!(w.records(), [format!("active {shop}"), format!("active {scratch}")]);
    // A blank name is no name.
    assert!(ops::drop_database_db(&fake, &w.id, Some("  ")).is_err());
    // The test database doesn't count, and one left needs no name.
    name_of(w.test(None));
    w.drop("scratch");
    let v = ops::drop_database_db(&fake, &w.id, None).expect("the only one");
    assert_eq!(v["dropped"], shop.as_str());
    assert_eq!(ops::drop_database_db(&fake, &w.id, None).expect_err("none left").code(), "not_found");
}

/// With no database of its own a workspace is told so, and whose the ones
/// are that it only shares.
#[test]
fn no_database_of_its_own_names_the_shared_ones_and_their_owner() {
    let _g = crate::sql_server_test_lock();
    k2_core::db::init_for_tests();
    let (fake, secrets) = (FakeSystemOps::baked(), MemSecretStore::default());
    let w = Ws { ops: &fake, secrets: &secrets, id: first_workspace(16) };
    let e = ops::drop_database_db(&fake, &w.id, None).expect_err("none");
    assert!(e.hint().contains("no database of its own") && !e.hint().contains("shared"), "{}", e.hint());
    let owner = Ws { ops: &fake, secrets: &secrets, id: workspace("the shop's") };
    let shared = owner.name("shop");
    ops::grant_access(&fake, &secrets, None, &shared, &w.id, "write", true, &[]).expect("shared");
    told(&fake);
    let dropped = ops::drop_database_db(&fake, &w.id, None).map_err(|e| (e.code(), e.hint().to_string()));
    let dumped = ops::dump_db(&fake, &secrets, &w.id, None, "/tmp", None).map(|(v, _)| v).map_err(|e| (e.code(), e.hint().to_string()));
    for r in [dropped, dumped] {
        let (code, hint) = r.expect_err("not its own");
        assert_eq!(code, "not_found", "{hint}");
        assert!(hint.contains("no database of its own") && hint.contains(&format!("{shared} (workspace the shop's")), "{hint}");
    }
    assert_eq!(told(&fake), "", "nothing was sent");
    assert_eq!(owner.records(), [format!("active {shared}")]);
}

/// A database an App uses stays until the App is off it. The answer has the
/// commands.
#[test]
fn a_database_an_app_uses_is_not_dropped() {
    let _g = crate::sql_server_test_lock();
    k2_core::db::init_for_tests();
    let (fake, secrets) = (FakeSystemOps::baked(), MemSecretStore::default());
    let w = Ws { ops: &fake, secrets: &secrets, id: first_workspace(16) };
    let (db, free) = (w.name("shop"), w.name("free"));
    let other = workspace("b");
    app_on("front", &w.id, &db, "REPORTS_URL");
    app_on("theirs", &other, &db, "DATABASE_URL");
    sql(
        "INSERT INTO app_compat (app_id, database_id, database_name, authenticator_role, authenticator_secret_ref, claims_key_ref, created_by, created_at, updated_at) \
         SELECT 'front', id, name, name || '_authenticator', 'a', 'b', 'owner', 1, 1 FROM sql_databases WHERE name = ?1",
        &[&db],
    );
    told(&fake);
    let e = ops::drop_database_db(&fake, &w.id, Some(&db)).expect_err("in use");
    assert_eq!(e.code(), "db_in_use", "{e:?}");
    let lines: Vec<&str> = e.hint().lines().skip(1).map(str::trim).collect();
    assert_eq!(
        lines,
        [
            format!("{CLI_NAME} app compat off front"),
            format!("{CLI_NAME} app db disconnect front --as REPORTS_URL"),
            format!("{CLI_NAME} app db disconnect theirs --as DATABASE_URL   (another workspace's App: for its agent, or a person)"),
        ],
        "{}",
        e.hint()
    );
    assert_eq!(told(&fake), "", "nothing was sent");
    w.drop(&free);
    sql("DELETE FROM app_compat", &[]);
    assert!(ops::drop_database_db(&fake, &w.id, Some(&db)).is_err(), "still connected");
    sql("DELETE FROM app_db_connections", &[]);
    w.drop(&db);
    sql("DELETE FROM apps WHERE app_id IN ('front', 'theirs')", &[]);
}

/// The server and a second one, as one computer's two clusters: `<M>/main`
/// on 5432 and `<M + 1>/main`.
struct Two {
    main: &'static Server,
    second: &'static Server,
}

impl SystemOps for Two {
    fn write_file(&self, path: &str, contents: &[u8], mode: u32) -> Result<(), String> {
        self.main.write_file(path, contents, mode)
    }
    fn read_file(&self, path: &str) -> Result<Vec<u8>, String> {
        self.main.read_file(path)
    }
    fn create_dir_all(&self, path: &str) -> Result<(), String> {
        self.main.create_dir_all(path)
    }
    fn remove_path(&self, path: &str) -> Result<(), String> {
        self.main.remove_path(path)
    }
    fn path_exists(&self, path: &str) -> bool {
        self.main.path_exists(path)
    }
    fn systemctl(&self, args: &[&str]) -> Result<String, String> {
        self.main.systemctl(args)
    }
    fn systemctl_query(&self, args: &[&str]) -> String {
        self.main.systemctl_query(args)
    }
    fn run_helper(&self, args: &[&str], stdin: Option<&[u8]>) -> Result<String, String> {
        let second = args.contains(&"--cluster");
        (if second { self.second } else { self.main }).run_helper(args, stdin)
    }
    fn run_cmd(&self, cmd: &str, args: &[&str], env: &[(&str, &str)], stdin: Option<&[u8]>) -> Result<Vec<u8>, String> {
        self.main.run_cmd(cmd, args, env, stdin)
    }
    fn run_sql(&self, c: &ops::one_query::RoleSql<'_>, sql: &str) -> Result<Vec<u8>, String> {
        self.main.run_sql(c, sql)
    }
    fn sleep_ms(&self, ms: u64) {
        self.main.sleep_ms(ms)
    }
}

/// The drills' servers, at ports in the compute job's own range.
static AGAIN: k2_core::test_env::JobPort = k2_core::test_env::JobPort::new(5468);
static MAIN: k2_core::test_env::JobPort = k2_core::test_env::JobPort::new(5458);
static SECOND: k2_core::test_env::JobPort = k2_core::test_env::JobPort::new(5476);

fn drill(tag: &str, port: u16) -> (&'static Server, crate::test_pg::Stop) {
    assert_eq!(std::env::var("REALPG_CREATE").as_deref(), Ok("1"), "REALPG_CREATE=1 marks the throwaway job");
    Server::start(port, tag)
}

#[test]
#[ignore = "runs only with REALPG_CREATE=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_the_same_id_again() {
    let (srv, _stop) = drill("agn", *AGAIN);
    let _home = k2_core::test_env::TempHome::new();
    let _g = crate::sql_server_test_lock();
    k2_core::db::init_for_tests();
    let _ = crate::host::ensure_standalone_test_vault();
    let secrets = MemSecretStore::default();
    let w = Ws { ops: srv, secrets: &secrets, id: first_workspace(srv.major() as i64) };
    let on = |f: &dyn Fn() -> Res| crate::routes::with_test_ops(srv, f).map_err(|e| e.hint().to_string());
    let made = |r: &Result<serde_json::Value, String>| r.as_ref().ok().and_then(|v| v["name"].as_str().map(String::from)).unwrap_or_default();
    let mut f = Vec::new();
    let dbs = || srv.su("postgres", "SELECT datname FROM pg_database WHERE datname LIKE 'ws\\_%' ORDER BY 1;");

    let first = made(&on(&|| w.create("try")));
    srv.script(&format!("{first}_migrator"), &first, "CREATE TABLE notes (x int); INSERT INTO notes VALUES (1);").expect("rows");

    // An App on it, with its own login.
    let (group, login) = app_on("again-app", &w.id, &first, "DATABASE_URL");
    let target = ops::app_db_target(&w.id, &first).expect("the App's target");
    crate::routes::with_test_ops(srv, || ops::provision_app_roles(srv, &target, &group, &login, "app-password")).expect("the App's roles");
    let count = "SELECT count(*) FROM notes;";
    let got = srv.script(&login, &first, count);
    check("the App reads its database", got.as_deref() == Ok(&["1".to_string()][..]), &got, &mut f);
    let got = on(&|| ops::drop_database_db(srv, &w.id, Some("try")));
    check("no drop while the App is connected", got.as_ref().is_err_and(|e| e.contains(&format!("{CLI_NAME} app db disconnect again-app"))), &got, &mut f);
    check("and the rows are there", srv.su(&first, count) == ["1"], "", &mut f);

    // Dropped by its record, with the App's login left.
    sql("DELETE FROM app_db_connections", &[]);
    crate::routes::with_test_ops(srv, || w.drop("try"));
    check("the drop took the database", dbs().is_empty(), dbs(), &mut f);
    let can = format!("SELECT rolcanlogin FROM pg_roles WHERE rolname = '{login}';");
    check("the App's login is still there", srv.su("postgres", &can) == ["t"], srv.su("postgres", &can), &mut f);

    let second = made(&on(&|| w.create("try")));
    check("the same id makes a new one under a new name", second == format!("{first}_2"), &second, &mut f);
    check("exactly one database", dbs() == [second.clone()], dbs(), &mut f);
    let tables = srv.script(&format!("{second}_agent"), &second, "SELECT count(*) FROM pg_tables WHERE tablename = 'notes'; SELECT count(*) FROM _k2_migrations;");
    check("it's empty, and its login works", tables.as_deref() == Ok(&["0".to_string(), "0".to_string()][..]), &tables, &mut f);
    let old = srv.script(&login, &first, "SELECT 1;");
    check("the App's old address finds nothing", old.is_err(), &old, &mut f);
    let new = srv.script(&login, &second, "SELECT 1;");
    check("nor may its login into the new one", new.as_ref().is_err_and(|e| e.contains("permission denied for database")), &new, &mut f);
    // Taking the App off works though its database is gone.
    let off = crate::routes::with_test_ops(srv, || ops::revoke_app_roles(srv, None, &first, &group, std::slice::from_ref(&login), true, false)).map_err(|e| e.hint().to_string());
    check("an App comes off a dropped database", off.is_ok(), &off, &mut f);
    check("and its login is shut", srv.su("postgres", &can) == ["f"], srv.su("postgres", &can), &mut f);
    let member = srv.su("postgres", &format!("SELECT count(*) FROM pg_auth_members WHERE member = '\"{group}\"'::regrole;"));
    check("in no other role", member == ["0"], &member, &mut f);

    // Another workspace asks for a name that is in use, dropped or on the
    // server: refused, and the login of the one that has it still works.
    let b = Ws { ops: srv, secrets: &secrets, id: workspace("b") };
    on(&|| w.make(None, Some("shop"))).expect("shop");
    let password = || srv.su("postgres", "SELECT md5(string_agg(rolpassword, ',' ORDER BY rolname)) FROM pg_authid WHERE rolname LIKE 'shop\\_%';");
    let before = password();
    srv.su("postgres", "CREATE DATABASE orphan;");
    srv.su("orphan", "CREATE TABLE kept (x int); INSERT INTO kept VALUES (7);");
    srv.su("postgres", "CREATE ROLE report_migrator LOGIN PASSWORD 'theirs';");
    for name in ["shop", "orphan", "report", first.as_str()] {
        let got = on(&|| b.make(None, Some(name)));
        check(&format!("--name {name} is refused"), got.as_ref().is_err_and(|e| e.contains("so no new one was made")), &got, &mut f);
    }
    check("no password changed", password() == before, "", &mut f);
    check("the orphan is as it was", srv.su("orphan", "SELECT x FROM kept;") == ["7"], "", &mut f);
    let made_roles = srv.su("postgres", "SELECT count(*) FROM pg_roles WHERE rolname IN ('orphan_migrator', 'orphan_agent', 'report_agent');");
    check("and no role was made", made_roles == ["0"], &made_roles, &mut f);

    // Roles that are there: a bind role, those of a copy kept for going
    // back, and one a longer name would be cut to. None is touched.
    let cut = format!("{}__ws_0123456789", "v".repeat(48));
    srv.su("postgres", &format!("CREATE ROLE reader_agent NOLOGIN; CREATE ROLE moved_migrator LOGIN PASSWORD 'kept'; CREATE ROLE moved_agent LOGIN PASSWORD 'kept'; CREATE ROLE \"{cut}\" NOLOGIN;"));
    let all = || srv.su("postgres", "SELECT rolname || ' ' || rolcanlogin || ' ' || coalesce(md5(rolpassword), '-') FROM pg_authid ORDER BY 1;");
    let before = all();
    for name in ["reader", "moved", cut.as_str(), &cut[..62], &cut[..55]] {
        let got = on(&|| b.make(None, Some(name)));
        check(&format!("--name {name} ({}) is refused", name.len()), got.is_err(), &got, &mut f);
    }
    let theirs = format!("{}_test", ops::pg_ident_for_project(&w.id));
    let got = on(&|| b.make(None, Some(&theirs)));
    check("another workspace's test name is refused", got.as_ref().is_err_and(|e| e.contains("another workspace's own")), &got, &mut f);
    check("every role is as it was", all() == before, "", &mut f);

    // A create that fails at its last step leaves nothing.
    sql("CREATE TRIGGER no_more BEFORE INSERT ON sql_databases BEGIN SELECT RAISE(ABORT, 'no more'); END", &[]);
    let got = on(&|| b.create("late"));
    sql("DROP TRIGGER no_more", &[]);
    let name = ops::pg_ident_for_project(&b.id);
    check("a create that can't be recorded fails", got.as_ref().is_err_and(|e| e.contains("no more")), &got, &mut f);
    let left = srv.su("postgres", &format!("SELECT count(*) FROM pg_database WHERE datname = '{name}'; SELECT count(*) FROM pg_roles WHERE rolname = '{name}_migrator';"));
    check("and leaves no database and no migrator", left == ["0", "0"], &left, &mut f);
    let got = on(&|| b.create("late"));
    check("the next one has the name", made(&got) == name, &got, &mut f);
    let works = srv.script(&format!("{name}_migrator"), &name, "CREATE TABLE t (x int); SELECT count(*) FROM t;");
    check("and works", works.as_deref() == Ok(&["0".to_string()][..]), &works, &mut f);

    // The longest name: two roles, and both log in to it.
    let long = "n".repeat(54);
    let got = on(&|| b.make(None, Some(&long)));
    check("54 characters are fine", got.is_ok(), &got, &mut f);
    let roles = srv.su("postgres", &format!("SELECT rolname FROM pg_roles WHERE rolname IN ('{long}_agent', '{long}_migrator') ORDER BY 1;"));
    check("with two roles of its own", roles == [format!("{long}_agent"), format!("{long}_migrator")], &roles, &mut f);
    sql("DELETE FROM apps WHERE app_id = 'again-app'", &[]);
    assert!(f.is_empty(), "{} check(s) failed:\n{}", f.len(), f.join("\n"));
}

/// Two clusters: what the one has is not made on the other.
#[test]
#[ignore = "runs only with REALPG_CREATE=1 and the binaries of Postgres 16 and 17 (REALPG_BIN16, REALPG_BIN17; a Linux compute job)"]
fn real_pg_a_name_on_another_cluster_is_taken() {
    let _home = k2_core::test_env::TempHome::new();
    let _g = crate::sql_server_test_lock();
    // Each is the major it is on record as, whichever one this run is for.
    let of = |major: u32, tag: &str, port: u16| {
        let bin = std::env::var(format!("REALPG_BIN{major}")).unwrap_or_else(|_| panic!("REALPG_BIN{major}: Postgres {major}'s binaries"));
        let _bin = k2_core::test_env::EnvVar::set("REALPG_BIN", bin);
        let (srv, stop) = drill(tag, port);
        assert_eq!(srv.major(), major, "REALPG_BIN{major}");
        (srv, stop)
    };
    let (main, _stop) = of(16, "cra", *MAIN);
    let (second, _stop_second) = of(17, "crb", *SECOND);
    let two: &'static Two = Box::leak(Box::new(Two { main, second }));
    k2_core::db::init_for_tests();
    let _ = crate::host::ensure_standalone_test_vault();
    let secrets = MemSecretStore::default();
    let w = Ws { ops: two, secrets: &secrets, id: first_workspace(16) };
    {
        let h = k2_core::db::shared();
        let conn = h.lock();
        for (major, port) in [(16, 5432), (17, *SECOND)] {
            let mut c = crate::cluster::Cluster::layout(major, port, "baked");
            c.role = "k2".into();
            c.state = "online".into();
            crate::cluster::record_in(&conn, &c, true).expect("a cluster");
        }
    }
    let mut f = Vec::new();
    let on = |major: u32, id: Option<&str>, name: Option<&str>| {
        crate::routes::with_test_ops(two, || ops::create_database_on(two, &secrets, &w.id, 25, id, name, Some(major))).map_err(|e| e.hint().to_string())
    };
    let first = on(16, Some("try"), None).expect("on 16")["name"].as_str().expect("its name").to_string();
    crate::routes::with_test_ops(two, || w.drop("try"));
    // A copy a move kept on the second cluster, and a role of the next name.
    second.su("postgres", "CREATE DATABASE kept_copy;");
    second.su("postgres", &format!("CREATE ROLE \"{first}_2_agent\";"));
    let got = on(16, None, Some("kept_copy"));
    check("a name the second cluster has", got.as_ref().is_err_and(|e| e.contains("has a database named kept_copy")), &got, &mut f);
    // A login has one password everywhere: where its own signs in with
    // another one, the workspace's first name isn't used at all.
    let c = workspace("c");
    let own = ops::default_agent_role(&c);
    second.su("postgres", &format!("CREATE ROLE \"{own}\" LOGIN PASSWORD 'by-hand';"));
    let got = crate::routes::with_test_ops(two, || ops::create_database_on(two, &secrets, &c, 25, None, None, Some(16))).map_err(|e| e.hint().to_string());
    let next = format!("{}_2", ops::pg_ident_for_project(&c));
    check("its own login has another password on the second cluster", got.as_ref().is_ok_and(|v| v["name"] == next.as_str()), &got, &mut f);
    crate::routes::with_test_ops(two, || ops::drop_database(two, &c)).expect("drop");
    second.su("postgres", &format!("DROP ROLE \"{own}\";"));
    let got = on(17, Some("try"), None);
    let want = format!("{first}_3");
    check("past the dropped one and the other cluster's role", got.as_ref().is_ok_and(|v| v["name"] == want.as_str()), &got, &mut f);
    let there = second.su("postgres", "SELECT datname FROM pg_database WHERE datname LIKE 'ws\\_%';");
    check("on the cluster asked for", there == [want], &there, &mut f);
    drop(_stop_second);
    let got = on(16, Some("more"), None);
    check("a cluster that is down stops a create", got.as_ref().is_err_and(|e| e.contains("no database was made")), &got, &mut f);
    let there = main.su("postgres", "SELECT count(*) FROM pg_database WHERE datname LIKE 'ws\\_%'; SELECT count(*) FROM pg_roles WHERE rolname LIKE 'ws\\_%';");
    check("and nothing was made", there.first().is_some_and(|n| n == "0"), &there, &mut f);
    assert!(f.is_empty(), "{} check(s) failed:\n{}", f.len(), f.join("\n"));
}
