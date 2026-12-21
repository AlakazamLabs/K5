//! Real Postgres: after `k2 db restore` and after a switch to another copy,
//! a shared database gives each role what the server's records say and
//! nothing else, whatever the dump or the copy holds; nobody else gets in
//! before that is done; and when it can't be done, nobody else gets in.
//!
//! `#[ignore]`, as `restore_real_pg.rs`: REALPG_RESTORE=1 and `REALPG_BIN`,
//! on a Linux compute node; `bash scripts/test/db-restore-drills.sh`.

use crate::cluster::{self, Cluster};
use crate::ops::{self, OpsError};
use crate::secrets::{MemSecretStore, SecretStore};
use crate::sysops::SystemOps;
use crate::test_pg::{bin, check, run, Server, Stop};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

#[path = "first_start_many_real_pg.rs"]
mod many;
#[path = "settle_members_real_pg.rs"]
mod members;
#[path = "settle_starts_and_revokes_real_pg.rs"]
mod starts_and_revokes;
#[path = "settle_after_restore_real_pg.rs"]
mod after_restore;
#[path = "settle_logins_real_pg.rs"]
mod logins;
#[path = "switch_removal_real_pg.rs"]
mod switch_removal;
#[path = "switch_agent_roles_real_pg.rs"]
mod switch_agent_roles;

static PORT: k2_core::test_env::JobPort = k2_core::test_env::JobPort::new(5484);
static COPY_PORT: k2_core::test_env::JobPort = k2_core::test_env::JobPort::new(5485);
/// Two names that start alike for longer than a role's name has room for.
const DB: &str = "ws_settle_drill_of_a_database_with_a_long_name_xyz_one";
const DB2: &str = "ws_settle_drill_of_a_database_with_a_long_name_xyz_two";

type Hook = Arc<dyn Fn(&str) + Send + Sync>;

/// Two clusters as the helper sees them, and a hook called after every
/// step on either: `restoring` before and `restored` after `pg_restore`, `main: <sql>` or
/// `copy: <sql>` after each superuser run there, with its first line.
struct Rig {
    main: &'static Server,
    copy: Server,
    hook: Mutex<Option<Hook>>,
}

impl Rig {
    fn of_port(&self, port: &str) -> &Server {
        if port == COPY_PORT.to_string() {
            &self.copy
        } else {
            self.main
        }
    }
    fn at(&self, what: &str) {
        let h = self.hook.lock().unwrap().clone();
        if let Some(h) = h {
            h(what);
        }
    }
}

impl SystemOps for Rig {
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
        let copy = args.windows(2).any(|w| w[0] == "--cluster" && w[1].ends_with("-stcopy"));
        if copy && crate::test_pg::asks_for_names(stdin) {
            return Ok(String::new());
        }
        let r = if copy { &self.copy } else { self.main }.run_helper(args, stdin);
        let sql = String::from_utf8_lossy(stdin.unwrap_or_default()).into_owned();
        let step = sql.lines().find(|l| !l.starts_with("SET ") && *l != "BEGIN;").unwrap_or("").to_string();
        self.at(&format!("{}: {step}", if copy { "copy" } else { "main" }));
        r
    }
    fn run_cmd(&self, cmd: &str, args: &[&str], env: &[(&str, &str)], stdin: Option<&[u8]>) -> Result<Vec<u8>, String> {
        let port = args.windows(2).find(|w| w[0] == "-p").map_or("", |w| w[1]);
        if cmd.ends_with("pg_restore") && args.first() != Some(&"-l") {
            self.at("restoring");
        }
        let r = self.of_port(port).run_cmd(cmd, args, env, stdin);
        if cmd.ends_with("pg_restore") && args.first() != Some(&"-l") {
            self.at("restored");
        }
        r
    }
    fn run_sql(&self, c: &ops::one_query::RoleSql<'_>, sql: &str) -> Result<Vec<u8>, String> {
        self.of_port(&c.port.to_string()).run_sql(c, sql)
    }
    fn sleep_ms(&self, ms: u64) {
        self.main.sleep_ms(ms)
    }
    fn helper_pgnamed(&self) -> Result<(), String> {
        Ok(())
    }
}

/// One login over TCP with its password.
fn login(port: u16, role: &str, pw: &str, db: &str, sql: &str) -> Result<String, String> {
    let p = port.to_string();
    run(
        &format!("{}/psql", bin()),
        &["-X", "-q", "-tA", "-h", "127.0.0.1", "-p", &p, "-U", role, "-d", db, "-v", "ON_ERROR_STOP=1", "-c", sql],
        &[("PGPASSWORD", pw)],
        None,
    )
}

/// Every right written down in `db` for `roles` (and PUBLIC, when named):
/// the database, schemas, relations, columns, functions, default rights.
fn written(srv: &Server, db: &str, roles: &[&str]) -> Vec<String> {
    let names: Vec<String> = roles.iter().map(|r| format!("'{r}'")).collect();
    srv.su(
        db,
        &format!(
            "WITH a(what, acl) AS (\n\
               SELECT 'database', datacl FROM pg_database WHERE datname = '{db}'\n\
               UNION ALL SELECT 'schema ' || nspname, nspacl FROM pg_namespace WHERE nspname IN ('public', 'app')\n\
               UNION ALL SELECT n.nspname || '.' || c.relname, c.relacl FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname IN ('public', 'app')\n\
               UNION ALL SELECT n.nspname || '.' || c.relname || '.' || t.attname, t.attacl FROM pg_attribute t JOIN pg_class c ON c.oid = t.attrelid JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname IN ('public', 'app')\n\
               UNION ALL SELECT p.oid::regprocedure::text, p.proacl FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace WHERE n.nspname IN ('public', 'app')\n\
               UNION ALL SELECT 'type ' || y.typname, y.typacl FROM pg_type y JOIN pg_namespace n ON n.oid = y.typnamespace WHERE n.nspname IN ('public', 'app')\n\
               UNION ALL SELECT 'default ' || coalesce((SELECT nspname FROM pg_namespace n WHERE n.oid = d.defaclnamespace), 'everywhere') || ' ' || d.defaclobjtype::text, d.defaclacl FROM pg_default_acl d)\n\
             SELECT DISTINCT a.what || ' ' || x.privilege_type || CASE WHEN x.is_grantable THEN ' and may give it' ELSE '' END || ' ' || CASE WHEN x.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(x.grantee)::text END\n\
             FROM a, aclexplode(a.acl) x WHERE CASE WHEN x.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(x.grantee)::text END IN ({}) ORDER BY 1;",
            names.join(", ")
        ),
    )
}

/// What `role` may do, however it came by it.
fn may(srv: &Server, db: &str, role: &str) -> Vec<String> {
    srv.su(
        db,
        &format!(
            "SELECT 'CONNECT' WHERE has_database_privilege('{role}', '{db}', 'CONNECT')\n\
             UNION ALL SELECT n.nspname || '.' || c.relname || ' ' || p FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace,\n\
               unnest(ARRAY['SELECT', 'INSERT', 'UPDATE', 'DELETE', 'TRUNCATE', 'TRIGGER', 'REFERENCES']) p\n\
               WHERE n.nspname IN ('public', 'app') AND c.relkind = 'r' AND has_table_privilege('{role}', c.oid, p)\n\
             UNION ALL SELECT 'schema ' || nspname || ' ' || p FROM pg_namespace, unnest(ARRAY['USAGE', 'CREATE']) p WHERE nspname = 'app' AND has_schema_privilege('{role}', oid, p)\n\
             UNION ALL SELECT 'app.hidden()' WHERE has_function_privilege('{role}', 'app.hidden()', 'EXECUTE')\n\
             ORDER BY 1;"
        ),
    )
}

struct Ws {
    id: String,
    name: String,
    path: String,
}

struct Fx {
    rig: &'static Rig,
    _stop: Stop,
    secrets: MemSecretStore,
    a: Ws,
    _home: k2_core::test_env::TempHome,
}

fn ws(tag: &str) -> Ws {
    let dir = std::env::temp_dir().join(format!("k2-stl-{tag}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(k2_core::workspace_dot_dir(&dir).join("db/migrations")).unwrap();
    std::fs::create_dir_all(k2_core::workspace_dot_dir(&dir).join("db/dumps")).unwrap();
    let (path, id) = (dir.to_string_lossy().into_owned(), uuid::Uuid::new_v4().to_string());
    let name = format!("stl-{tag}-{}", &id[..6]);
    k2_core::db::shared()
        .lock()
        .execute("INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)", [&id, &name, &path])
        .unwrap();
    Ws { id, name, path }
}

fn fx() -> Fx {
    assert_eq!(std::env::var("REALPG_RESTORE").as_deref(), Ok("1"), "REALPG_RESTORE=1 marks the throwaway job");
    let (srv, stop) = Server::start(*PORT, "stl");
    let major = srv.major();
    let home = k2_core::test_env::TempHome::new();
    k2_core::db::init_for_tests();
    let _ = crate::host::ensure_standalone_test_vault();
    let rig: &'static Rig = Box::leak(Box::new(Rig {
        main: srv,
        copy: Server { root: srv.root.join("copy"), port: *COPY_PORT },
        hook: Mutex::new(None),
    }));
    {
        let h = k2_core::db::shared();
        let conn = h.lock();
        for t in ["sql_grants", "sql_databases", "sql_clusters", "sql_server", "pg_cluster_pitr", "pg_db_switches", "app_db_connections", "app_compat"] {
            conn.execute(&format!("DELETE FROM {t}"), []).unwrap();
        }
        conn.execute(
            "INSERT INTO sql_server (id, status, installed_major, listen, updated_at) VALUES (1, 'running', ?1, 'localhost', 1)",
            [major as i64],
        )
        .unwrap();
    }
    let a = ws("a");
    for (name, port) in [("stmain", *PORT), ("stcopy", *COPY_PORT)] {
        let mut c = Cluster::layout(major, port, "created");
        c.name = name.into();
        c.state = "online".into();
        c.owner_project = Some(a.id.clone());
        c.wal_archive = true;
        cluster::record_in(&k2_core::db::shared().lock(), &c, true).unwrap();
    }
    let f = Fx { rig, _stop: stop, secrets: MemSecretStore::default(), a, _home: home };
    f.create(DB);
    f
}

impl Fx {
    fn on<T>(&self, run: impl FnOnce() -> T) -> T {
        crate::routes::with_test_ops(self.rig, run)
    }
    fn create(&self, db: &str) {
        let major = self.rig.main.major();
        self.on(|| {
            ops::create_database_in_cluster(self.rig, &self.secrets, &self.a.id, 0, None, Some(db), Some(major), &format!("{major}/stmain"))
        })
        .unwrap_or_else(|e| panic!("create {db}: {}", e.hint()));
    }
    fn drop_db(&self) {
        self.on(|| ops::drop_database_db(self.rig, &self.a.id, Some(DB))).expect("drop");
        crate::test_pg::forget_dropped_names();
    }
    fn migrate(&self, db: &str, n: &str, sql: &str) {
        let dir = k2_core::workspace_dot_dir(std::path::Path::new(&self.a.path)).join("db/migrations");
        for f in std::fs::read_dir(&dir).unwrap().flatten() {
            std::fs::remove_file(f.path()).unwrap();
        }
        std::fs::write(dir.join(format!("{n}.sql")), sql).unwrap();
        self.on(|| ops::migrate_db(self.rig, &self.secrets, &self.a.id, Some(db), &self.a.path, None))
            .unwrap_or_else(|e| panic!("migrate {n}: {}", e.hint()));
    }
    fn grant(&self, db: &str, to: &Ws, level: &str, manage: bool, rel: &[&str]) -> Result<Value, OpsError> {
        let rel: Vec<String> = rel.iter().map(|s| s.to_string()).collect();
        self.on(|| ops::grant_access(self.rig, &self.secrets, Some(&self.a.id), db, &to.id, level, manage, &rel))
    }
    fn dump(&self, name: &str) {
        self.on(|| ops::dump_db(self.rig, &self.secrets, &self.a.id, Some(DB), &self.a.path, Some(&format!(".k2/db/dumps/{name}"))))
            .unwrap_or_else(|e| panic!("dump {name}: {}", e.hint()));
    }
    fn restore(&self, name: &str) -> Result<Value, String> {
        self.on(|| ops::restore_db(self.rig, &self.secrets, &self.a.id, Some(DB), &self.a.path, &format!(".k2/db/dumps/{name}")))
            .map_err(|e| e.hint().to_string())
    }
    fn side(&self, name: &str) -> String {
        format!("{}/.k2/db/dumps/{name}.grants.json", self.a.path)
    }
    /// `name`'s dump again under another name, with another grants file.
    fn with_file(&self, name: &str, as_: &str, file: Value) {
        std::fs::copy(format!("{}/.k2/db/dumps/{name}", self.a.path), format!("{}/.k2/db/dumps/{as_}", self.a.path)).unwrap();
        std::fs::write(self.side(as_), file.to_string()).unwrap();
    }
    fn file(&self, name: &str) -> Value {
        serde_json::from_slice(&std::fs::read(self.side(name)).unwrap()).unwrap()
    }
    /// The password on record for a workspace's login.
    fn pw(&self, w: &Ws) -> String {
        let sref: String = k2_core::db::shared()
            .lock()
            .query_row("SELECT agent_secret_ref FROM sql_grants WHERE project_id = ?1 AND agent_secret_ref IS NOT NULL", [&w.id], |r| r.get(0))
            .unwrap();
        self.secrets.resolve(&sref).unwrap().expect("a password")
    }
    fn own_pw(&self) -> String {
        let row = ops::target_row(&self.a.id, Some(DB)).unwrap();
        let sref: String = k2_core::db::shared()
            .lock()
            .query_row("SELECT agent_secret_ref FROM sql_databases WHERE id = ?1", [&row.id], |r| r.get(0))
            .unwrap();
        self.secrets.resolve(&sref).unwrap().expect("a password")
    }
    /// Level and manage per workspace the database is shared with.
    fn on_record(&self, w: &Ws) -> Option<(String, i64)> {
        let row = ops::target_row(&self.a.id, Some(DB)).unwrap();
        k2_core::db::shared()
            .lock()
            .query_row("SELECT level, can_manage FROM sql_grants WHERE database_id = ?1 AND project_id = ?2", [&row.id, &w.id], |r| Ok((r.get(0)?, r.get(1)?)))
            .ok()
    }
}

fn role(w: &Ws) -> String {
    ops::default_agent_role(&w.id)
}
fn group(db: &str, w: &Ws) -> String {
    ops::groups::group_role(db, &w.id)
}
/// The `db grant` commands an answer prints, by workspace id.
fn commands(v: &Value) -> Vec<(String, String)> {
    v["grantsNotRestored"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|g| (g["projectId"].as_str().unwrap_or("").to_string(), g["command"].as_str().unwrap_or("").to_string()))
        .collect()
}
fn say(v: &Result<Value, String>) -> String {
    v.as_ref().map_or_else(Clone::clone, Value::to_string)
}
/// The Supabase layer on record for `db`, as `k2 app compat on` keeps it.
fn layer_on_record(db: &str) {
    let row = ops::active_row_by_name(db).expect("the database");
    k2_core::db::shared()
        .lock()
        .execute(
            "INSERT INTO app_compat (app_id, database_id, database_name, authenticator_role, authenticator_secret_ref, claims_key_ref, created_by, created_at, updated_at) \
             VALUES (?1, ?2, ?3, ?4, 'ref', 'ref', 'drill', 1, 1)",
            [&uuid::Uuid::new_v4().to_string(), &row.id, db, &format!("{db}_authenticator")],
        )
        .expect("app_compat");
}

const SCHEMA: &str = "CREATE SCHEMA app;\n\
    CREATE TABLE people (id int PRIMARY KEY, name text); INSERT INTO people VALUES (1, 'a');\n\
    CREATE TABLE salaries (id int PRIMARY KEY, n int); INSERT INTO salaries VALUES (1, 100);\n\
    CREATE TABLE app.secret (id int PRIMARY KEY, s text); INSERT INTO app.secret VALUES (1, 's');\n\
    CREATE FUNCTION app.hidden() RETURNS int LANGUAGE sql AS 'SELECT 7'; REVOKE EXECUTE ON FUNCTION app.hidden() FROM PUBLIC;\n";

/// A dump may hold any right for any role. Only the records count.
#[test]
#[ignore = "runs only with REALPG_RESTORE=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_a_restore_gives_what_the_records_say_and_nothing_else() {
    let _g = crate::sql_server_test_lock();
    let x = fx();
    let srv = x.rig.main;
    let mut f = Vec::new();
    x.migrate(DB, "0001_init", SCHEMA);
    let (reader, limited, writer, gone) = (ws("reader"), ws("limited"), ws("writer"), ws("gone"));
    x.grant(DB, &reader, "read", false, &[]).expect("grant");
    x.grant(DB, &limited, "read", false, &["public.people"]).expect("grant");
    x.grant(DB, &writer, "write", false, &[]).expect("grant");
    // One it was shared with once, and whose login the server still has.
    x.grant(DB, &gone, "read", false, &[]).expect("grant");
    x.on(|| ops::revoke_access(x.rig, Some(&x.a.id), DB, &gone.id)).expect("revoke");
    let all = [&reader, &limited, &writer, &gone];
    let before: Vec<Vec<String>> = all.iter().map(|w| may(srv, DB, &role(w))).collect();
    let mig = format!("{DB}_migrator");
    let names: Vec<String> = all.iter().flat_map(|w| [role(w), group(DB, w)]).filter(|r| !srv.su("postgres", &format!("SELECT 1 FROM pg_roles WHERE rolname = '{r}';")).is_empty()).collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).chain(["PUBLIC"]).collect();
    let before_written = written(srv, DB, &refs);

    // A role made by hand, and the database's own bind role.
    // One of them has a name that only looks like a role the server makes.
    srv.su("postgres", "CREATE ROLE reporter NOLOGIN; CREATE ROLE ws_x_my_app_db__loader NOLOGIN;");
    x.on(|| ops::bind_role(x.rig, Some(DB), None, "desk_rw")).expect("bind");
    srv.su(DB, "GRANT SELECT ON public.people TO reporter, ws_x_my_app_db__loader; GRANT SELECT, INSERT ON public.people TO desk_rw;");

    // Everything a dump can hold for them.
    let mut wide = String::new();
    for r in names.iter().map(String::as_str) {
        wide.push_str(&format!(
            "GRANT INSERT, UPDATE, DELETE, TRUNCATE, TRIGGER, REFERENCES ON public.people TO \"{r}\";\n\
             GRANT SELECT ON public.salaries TO \"{r}\" WITH GRANT OPTION;\n\
             GRANT USAGE, CREATE ON SCHEMA app TO \"{r}\"; GRANT SELECT ON app.secret TO \"{r}\"; GRANT UPDATE (s) ON app.secret TO \"{r}\";\n\
             GRANT EXECUTE ON FUNCTION app.hidden() TO \"{r}\";\n\
             ALTER DEFAULT PRIVILEGES FOR ROLE \"{mig}\" GRANT ALL ON TABLES TO \"{r}\";\n\
             ALTER DEFAULT PRIVILEGES FOR ROLE \"{mig}\" GRANT EXECUTE ON FUNCTIONS TO \"{r}\";\n\
             ALTER DEFAULT PRIVILEGES FOR ROLE \"{mig}\" IN SCHEMA app GRANT UPDATE, DELETE ON TABLES TO \"{r}\";\n"
        ));
    }
    // PUBLIC has some too.
    wide.push_str(&format!(
        "GRANT SELECT, INSERT ON public.salaries TO PUBLIC; GRANT SELECT (s) ON app.secret TO PUBLIC; GRANT USAGE, CREATE ON SCHEMA app TO PUBLIC;\n\
         ALTER DEFAULT PRIVILEGES FOR ROLE \"{mig}\" GRANT SELECT ON TABLES TO PUBLIC;\n"
    ));
    srv.su(DB, &wide);
    // PUBLIC and the one taken back may open the database: no dump holds
    // that, so it is set by hand here.
    srv.su(DB, &format!("GRANT CONNECT ON DATABASE \"{DB}\" TO PUBLIC; GRANT CREATE, TEMP ON DATABASE \"{DB}\" TO \"{}\";", role(&gone)));
    x.dump("wide.dump");
    check("the file names no workspace without a grant", !x.file("wide.dump").to_string().contains(&gone.id), "", &mut f);

    let r = x.restore("wide.dump");
    check("the restore answers ok", r.is_ok(), say(&r), &mut f);
    for (w, was) in all.iter().zip(&before) {
        let now = may(srv, DB, &role(w));
        check(&format!("{} may do what it might, and nothing from the dump", w.name), now == *was, format!("{now:?} was {was:?}"), &mut f);
    }
    let now = written(srv, DB, &refs);
    check("every right on record is written, and no other one is", now == before_written, format!("{now:#?} was {before_written:#?}"), &mut f);
    x.migrate(DB, "0002_later", "CREATE TABLE later (id int); CREATE TABLE app.later (id int);");
    let later = |w: &Ws| may(srv, DB, &role(w)).into_iter().filter(|r| r.contains(".later ")).collect::<Vec<_>>();
    check("a table made later: the reader reads it", later(&reader) == ["app.later SELECT", "public.later SELECT"], later(&reader), &mut f);
    check("a table made later: not the limited one's, nor the one's taken back", later(&limited).is_empty() && later(&gone).is_empty(), format!("{:?} {:?}", later(&limited), later(&gone)), &mut f);

    // The dump drops its schema before it makes it: nothing newer in it.
    srv.su(DB, "DROP TABLE app.later;");

    // What isn't K2's to decide stays, and is listed.
    let kept = written(srv, DB, &["reporter", "desk_rw", "ws_x_my_app_db__loader"]);
    check(
        "a role made by hand and the bind role keep theirs",
        kept == ["public.people INSERT desk_rw", "public.people SELECT desk_rw", "public.people SELECT reporter", "public.people SELECT ws_x_my_app_db__loader"],
        &kept,
        &mut f,
    );
    let said = r.as_ref().map(|v| v["rightsKept"].to_string()).unwrap_or_default();
    check("and the answer lists them", ["reporter", "desk_rw", "ws_x_my_app_db__loader"].iter().all(|r| said.contains(r)), say(&r), &mut f);

    // A bind role with powers of Postgres's own keeps nothing.
    srv.su("postgres", "ALTER ROLE desk_rw BYPASSRLS;");
    let r = x.restore("wide.dump");
    let kept = written(srv, DB, &["desk_rw"]);
    check("a bind role that can do more than one may: its rights from the dump go", r.is_ok() && kept.is_empty(), format!("{kept:?} {}", say(&r)), &mut f);
    srv.su("postgres", "ALTER ROLE desk_rw NOBYPASSRLS;");

    // The grants file proposes; it gives and takes nothing.
    let id = ops::target_row(&x.a.id, Some(DB)).unwrap().id;
    let with_file = |as_: &str, database: Option<&str>, grants: Value| {
        let mut v = json!({"databaseName": DB, "grants": grants});
        if let Some(d) = database {
            v["databaseId"] = json!(d);
        }
        x.with_file("wide.dump", as_, v);
        x.restore(as_)
    };
    let upper = reader.id.to_uppercase();
    let r = with_file("case.dump", Some(&id), json!([{"projectId": upper, "level": "write", "relations": []}]));
    let now = may(srv, DB, &role(&reader));
    let want: Vec<String> = { let mut v = before[0].clone(); v.push("public.later SELECT".into()); v.sort(); v };
    check("an id spelled another way: the workspace on record keeps its access, no more", r.is_ok() && now == want, format!("{now:?} {}", say(&r)), &mut f);
    for database in [None, Some("another"), Some(id.as_str())] {
        let r = with_file("again.dump", database, json!([{"projectId": gone.id, "level": "write", "canManage": true, "relations": []}]));
        let now = may(srv, DB, &role(&gone));
        check(
            &format!("a file that names a workspace without a grant ({database:?}): no access, not on record"),
            now == before[3] && x.on_record(&gone).is_none(),
            format!("{now:?} {:?}", x.on_record(&gone)),
            &mut f,
        );
        let c = r.as_ref().map(commands).unwrap_or_default();
        check(
            &format!("and the answer has its grant command ({database:?})"),
            c.len() == 1 && c[0].1.contains(&format!("db grant {} --db {DB} --level write --manage", gone.name)),
            format!("{c:?} {}", say(&r)),
            &mut f,
        );
        x.on(|| ops::revoke_access(x.rig, Some(&x.a.id), DB, &gone.id)).expect("revoke");
    }
    let count = || srv.su("postgres", "SELECT count(*) FROM pg_roles;");
    let had = count();
    let many: Vec<Value> = (0..40).map(|_| json!({"projectId": uuid::Uuid::new_v4().to_string(), "level": "read", "relations": []})).chain([json!({"projectId": "x", "level": "all"})]).collect();
    let r = with_file("many.dump", None, json!(many));
    check("a file with an entry that can't be: refused, and no role is made", r.is_err() && count() == had, format!("{} then {}: {}", had[0], count()[0], say(&r)), &mut f);
    let r = with_file("many.dump", None, json!(many[..40]));
    check("one with workspaces this server doesn't have: no role is left", r.is_ok() && count() == had, format!("{} then {}: {}", had[0], count()[0], say(&r)), &mut f);

    // A restore Postgres refuses part of records nothing either.
    let bytes = std::fs::read(format!("{}/.k2/db/dumps/wide.dump", x.a.path)).unwrap();
    x.with_file("wide.dump", "cut.dump", json!({"databaseName": DB, "grants": [{"projectId": gone.id, "level": "write", "canManage": true, "relations": []}]}));
    std::fs::write(format!("{}/.k2/db/dumps/cut.dump", x.a.path), &bytes[..bytes.len() - 60]).unwrap();
    let r = x.restore("cut.dump");
    check("a restore that failed: nobody new is on record", r.is_err() && x.on_record(&gone).is_none(), format!("{:?} {}", x.on_record(&gone), say(&r)), &mut f);
    let r = x.restore("wide.dump");
    check("and the next one works", r.is_ok(), say(&r), &mut f);

    // After a drop: no access from the file, and the commands it prints
    // are the owner's agent's to run. They give back what was.
    x.dump("before-drop.dump");
    x.drop_db();
    let left = srv.su("postgres", "SELECT rolname FROM pg_roles WHERE rolname ~ '__ws_[0-9a-f]{10}$' AND NOT EXISTS (SELECT 1 FROM pg_shdepend WHERE refobjid = oid);");
    check("a dropped database leaves no grant's role behind", left.is_empty(), &left, &mut f);
    x.create(DB);
    let r = x.restore("before-drop.dump");
    let none: Vec<Vec<String>> = [&reader, &limited, &writer].iter().map(|w| may(srv, DB, &role(w))).collect();
    check("after a drop: the file gives no access", r.is_ok() && none.iter().all(Vec::is_empty), format!("{none:?} {}", say(&r)), &mut f);
    let c = r.as_ref().map(commands).unwrap_or_default();
    check("after a drop: a command for each", c.len() == 3, format!("{c:?}"), &mut f);
    let notes = r.as_ref().map(|v| v["notes"].to_string()).unwrap_or_default();
    check("and the agent is told it can run them", notes.contains("You can run this") && !notes.contains("needs your person"), &notes, &mut f);
    for (id, command) in c {
        let w = [&reader, &limited, &writer].into_iter().find(|w| w.id == id).unwrap();
        let words: Vec<&str> = command.split_whitespace().collect();
        let after = |flag: &str| words.windows(2).filter(|w| w[0] == flag).map(|w| w[1]).collect::<Vec<_>>();
        assert_eq!((words[1], words[2], words[3]), ("db", "grant", w.name.as_str()), "{command}");
        x.grant(DB, w, after("--level")[0], words.contains(&"--manage"), &after("--relation")).expect("the printed command");
    }
    for (w, was) in all.iter().zip(&before) {
        let now: Vec<String> = may(srv, DB, &role(w)).into_iter().filter(|r| !r.contains(".later ")).collect();
        check(&format!("{}: the printed command gives back what it had", w.name), now == *was, format!("{now:?} was {was:?}"), &mut f);
    }
    done(x, all.into_iter().chain([]).collect(), f);
}

/// A row policy may call a SECURITY DEFINER function. Postgres asks whether
/// the role that reads may run it. So the database's own roles get it by
/// name when PUBLIC loses it; without that, the App's own reads fail.
#[test]
#[ignore = "runs only with REALPG_RESTORE=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_functions_that_run_as_their_owner() {
    let _g = crate::sql_server_test_lock();
    let x = fx();
    let srv = x.rig.main;
    let mut f = Vec::new();
    let mig = format!("{DB}_migrator");
    // As the Supabase layer leaves a database: its roles, its schema's mark.
    srv.su("postgres", "CREATE ROLE anon NOLOGIN; CREATE ROLE authenticated NOLOGIN; CREATE ROLE service_role NOLOGIN BYPASSRLS;");
    srv.su(
        DB,
        &format!("CREATE SCHEMA auth AUTHORIZATION \"{mig}\"; COMMENT ON SCHEMA auth IS '{}'; GRANT USAGE ON SCHEMA public TO anon, authenticated, service_role;", k2_root_proto::k2_auth::AUTH_SCHEMA_MARK_K2),
    );
    layer_on_record(DB);
    x.migrate(
        DB,
        "0001_init",
        &format!(
            "{SCHEMA}GRANT USAGE ON SCHEMA app TO authenticated;\n\
             CREATE TABLE members (id int); INSERT INTO members VALUES (1);\n\
             CREATE FUNCTION app.is_member() RETURNS boolean LANGUAGE sql STABLE SECURITY DEFINER SET search_path = public AS 'SELECT EXISTS (SELECT 1 FROM members)';\n\
             CREATE FUNCTION app.closed() RETURNS int LANGUAGE sql SECURITY DEFINER AS 'SELECT 1'; REVOKE EXECUTE ON FUNCTION app.closed() FROM PUBLIC;\n\
             CREATE FUNCTION app.plain() RETURNS int LANGUAGE sql AS 'SELECT 2';\n\
             CREATE TABLE docs (id int, body text); INSERT INTO docs VALUES (1, 'shown'); ALTER TABLE docs ENABLE ROW LEVEL SECURITY;\n\
             CREATE POLICY members_read ON docs FOR SELECT USING (app.is_member());\n\
             GRANT SELECT ON docs TO authenticated;"
        ),
    );
    let reader = ws("reader");
    x.grant(DB, &reader, "read", false, &[]).expect("grant");
    let reads = |r: &str| srv.script(r, DB, "SELECT body FROM docs;");
    let agent = format!("{DB}_agent");
    let as_authenticated = || srv.script("postgres", DB, "SET ROLE authenticated; SELECT body FROM docs;");
    check("before: the App, its users and the reader read", [reads(&agent), as_authenticated(), reads(&role(&reader))].iter().all(|r| r.as_deref() == Ok(&["shown".to_string()][..])), "", &mut f);
    x.dump("fn.dump");
    let r = x.restore("fn.dump");
    check("the restore answers ok", r.is_ok(), say(&r), &mut f);

    let has = |r: &str, sig: &str| srv.su(DB, &format!("SELECT has_function_privilege('{r}', '{sig}', 'EXECUTE');")) == ["t"];
    let public = |sig: &str| !srv.su(DB, &format!("SELECT 1 FROM pg_proc p, aclexplode(coalesce(p.proacl, acldefault('f', p.proowner))) a WHERE p.oid = '{sig}'::regprocedure AND a.grantee = 0;")).is_empty();
    check("PUBLIC may not run it", !public("app.is_member()"), "", &mut f);
    check("PUBLIC still runs one that runs as its caller", public("app.plain()"), "", &mut f);
    check("the database's own roles may, by name", [agent.as_str(), "anon", "authenticated", "service_role"].iter().all(|r| has(r, "app.is_member()")), "", &mut f);
    check("one PUBLIC couldn't run isn't given to them", ["anon", "authenticated"].iter().all(|r| !has(r, "app.closed()")), "", &mut f);
    check("the App still reads", reads(&agent).as_deref() == Ok(&["shown".to_string()][..]), reads(&agent), &mut f);
    check("its users still read", as_authenticated().as_deref() == Ok(&["shown".to_string()][..]), as_authenticated(), &mut f);
    // What that step is for: take it away and an ordinary App stops.
    srv.su(DB, "REVOKE EXECUTE ON FUNCTION app.is_member() FROM authenticated;");
    let e = as_authenticated();
    check("without it: permission denied for function", e.as_ref().is_err_and(|e| e.contains("permission denied for function is_member")), &e, &mut f);
    srv.su(DB, "GRANT EXECUTE ON FUNCTION app.is_member() TO authenticated;");

    let e = reads(&role(&reader));
    check("another workspace is refused", e.as_ref().is_err_and(|e| e.contains("permission denied for function is_member")), &e, &mut f);
    let closed = r.as_ref().map(|v| v["functionsClosed"].clone()).unwrap_or_default();
    check(
        "the answer names the function with the GRANT that opens it again",
        closed.as_array().is_some_and(|a| a.len() == 1)
            && closed[0]["function"] == "app.is_member()"
            && closed[0]["grant"] == "GRANT EXECUTE ON ROUTINE app.is_member() TO PUBLIC;"
            && r.as_ref().unwrap()["notes"].to_string().contains("app.is_member()"),
        say(&r),
        &mut f,
    );
    // Sharing it again says what is missing, and that GRANT is enough.
    let v = x.grant(DB, &reader, "read", false, &[]).expect("grant");
    let want = format!("GRANT EXECUTE ON FUNCTION app.is_member() TO \"{}\";", group(DB, &reader));
    check("db grant says which GRANT is missing", v["notes"].as_array().is_some_and(|n| n.len() == 1 && n[0].as_str().unwrap().contains(&want)), &v, &mut f);
    x.migrate(DB, "0002_open", &want);
    check("with it the workspace reads", reads(&role(&reader)).as_deref() == Ok(&["shown".to_string()][..]), reads(&role(&reader)), &mut f);
    let v = x.grant(DB, &reader, "read", false, &[]).expect("grant");
    check("and db grant has nothing more to say", v.get("notes").is_none(), &v, &mut f);
    done(x, vec![&reader], f);
}

/// Nobody else is in the database from the restore's first step until the
/// records are set, and when they can't be, nobody else gets in at all.
#[test]
#[ignore = "runs only with REALPG_RESTORE=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_nobody_gets_in_before_the_records_are_set() {
    let _g = crate::sql_server_test_lock();
    let x = fx();
    let srv = x.rig.main;
    let mut f = Vec::new();
    x.migrate(DB, "0001_init", SCHEMA);
    let (one, two) = (ws("one"), ws("two"));
    x.grant(DB, &one, "write", false, &[]).expect("grant");
    x.grant(DB, &two, "read", false, &[]).expect("grant");
    x.dump("wide.dump");
    x.grant(DB, &one, "read", false, &["public.people"]).expect("limit");
    let pw = x.pw(&one);
    let (r1, db) = (role(&one), DB);
    let tries = move || login(*PORT, &r1, &pw, db, "SELECT n FROM public.salaries;");
    check("the narrowed one is refused that table", tries().is_err_and(|e| e.contains("permission denied")), tries(), &mut f);

    // A session of its own, open across the restore, and a try in between.
    let spawn = || {
        k2_core::bg_proc::command(format!("{}/psql", bin()))
            .args(["-X", "-h", "127.0.0.1", "-p", &PORT.to_string(), "-U", &role(&one), "-d", DB, "-c", "SELECT pg_sleep(90);"])
            .env("PGPASSWORD", x.pw(&one))
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("psql")
    };
    let mut open = spawn();
    let inside = format!("SELECT count(*) FROM pg_stat_activity WHERE usename = '{}';", role(&one));
    for _ in 0..50 {
        if srv.su("postgres", &inside) == ["1"] {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    type Seen = (Result<String, String>, Vec<String>);
    let seen: Arc<Mutex<Vec<Seen>>> = Arc::default();
    let (s, t, i) = (seen.clone(), tries.clone(), inside.clone());
    *x.rig.hook.lock().unwrap() = Some(Arc::new(move |at| {
        if at == "restored" {
            let got = (t(), srv.su("postgres", &i));
            s.lock().unwrap().push(got);
        }
    }));
    let r = x.restore("wide.dump");
    *x.rig.hook.lock().unwrap() = None;
    let _ = open.kill();
    let _ = open.wait();
    let got = seen.lock().unwrap().clone();
    check(
        "while the dump's rights are there: no way in, and no session left",
        got.len() == 1 && got[0].0.as_ref().is_err_and(|e| e.contains("permission denied for database") || e.contains("CONNECT")) && got[0].1 == ["0"],
        &got,
        &mut f,
    );
    check("then it may what the records say", r.is_ok() && may(srv, DB, &role(&one)) == ["CONNECT", "public.people SELECT"], format!("{:?} {}", may(srv, DB, &role(&one)), say(&r)), &mut f);

    // The records can't be set: something else has the name of a grant's
    // role. Everyone else stays out, the database's own login doesn't.
    let squat = group(DB, &two);
    srv.su("postgres", &format!("ALTER ROLE \"{squat}\" LOGIN;"));
    let r = x.restore("wide.dump");
    let (a, b) = (tries(), login(*PORT, &role(&two), &x.pw(&two), DB, "SELECT 1;"));
    check("it can't be set: an error, with the reason", r.as_ref().is_err_and(|e| e.contains(&squat)), say(&r), &mut f);
    check("nobody it is shared with gets in", [&a, &b].iter().all(|r| r.as_ref().is_err_and(|e| e.contains("permission denied for database"))), format!("{a:?} {b:?}"), &mut f);
    let own = login(*PORT, &format!("{DB}_agent"), &x.own_pw(), DB, "SELECT n FROM public.salaries;");
    check("the database's own login does", own.as_deref() == Ok("100"), &own, &mut f);
    let g = x.grant(DB, &two, "read", false, &[]);
    let b = login(*PORT, &role(&two), &x.pw(&two), DB, "SELECT 1;");
    check("a grant meanwhile doesn't open it", g.is_err() && b.is_err(), format!("{g:?} {b:?}"), &mut f);
    srv.su("postgres", &format!("ALTER ROLE \"{squat}\" NOLOGIN;"));
    let said = x.on(|| ops::groups::boot(x.rig, &x.secrets));
    check("once it can be: the next try sets the records and lets them in", may(srv, DB, &role(&one)) == ["CONNECT", "public.people SELECT"] && login(*PORT, &role(&two), &x.pw(&two), DB, "SELECT n FROM public.salaries;").as_deref() == Ok("100"), format!("{said:?} {:?}", may(srv, DB, &role(&one))), &mut f);
    done(x, vec![&one, &two], f);
}

/// A dump of one database into a second one of the same workspace, the way
/// to try a migration on a copy: all of it is the second one's own, nothing
/// there is the first one's, and only what is really missing is an error.
#[test]
#[ignore = "runs only with REALPG_RESTORE=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_a_dump_into_a_second_database_is_that_databases_own() {
    let _g = crate::sql_server_test_lock();
    let x = fx();
    let srv = x.rig.main;
    let mut f = Vec::new();
    let (agent, agent2, mig2) = (format!("{DB}_agent"), format!("{DB2}_agent"), format!("{DB2}_migrator"));
    let reader = ws("reader");
    x.migrate(
        DB,
        "0001_init",
        &format!(
            "{SCHEMA}CREATE TABLE docs (id int, body text); INSERT INTO docs VALUES (1, 'shown'), (2, 'hidden'); ALTER TABLE docs ENABLE ROW LEVEL SECURITY;\n\
             CREATE POLICY mine ON docs FOR SELECT TO \"{agent}\" USING (id = 1); COMMENT ON POLICY mine ON docs IS 'its own rows';\n\
             CREATE FUNCTION app.twice(n int) RETURNS int LANGUAGE sql AS 'SELECT 2 * n';\n\
             CREATE VIEW app.names AS SELECT name FROM people; GRANT EXECUTE ON FUNCTION app.hidden() TO \"{agent}\";"
        ),
    );
    x.grant(DB, &reader, "read", false, &[]).expect("grant");
    x.dump("copy.dump");
    let first = || (written(srv, DB, &[&agent, &group(DB, &reader)]), srv.script(&agent, DB, "SELECT body FROM docs;"));
    let was = first();
    x.create(DB2);
    let into = |name: &str| {
        x.on(|| ops::restore_db(x.rig, &x.secrets, &x.a.id, Some(DB2), &x.a.path, &format!(".k2/db/dumps/{name}"))).map_err(|e| e.hint().to_string())
    };
    // Twice: a copy is refreshed the same way.
    for time in ["once", "again"] {
        let r = into("copy.dump");
        check(&format!("{time}: the restore answers ok"), r.is_ok(), say(&r), &mut f);
        let others = srv.su(
            DB2,
            &format!(
                "SELECT c.oid::regclass::text || ' ' || pg_get_userbyid(c.relowner) FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname IN ('public', 'app') AND pg_get_userbyid(c.relowner) <> '{mig2}' \
                 UNION ALL SELECT p.oid::regprocedure::text || ' ' || pg_get_userbyid(p.proowner) FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace WHERE n.nspname IN ('public', 'app') AND pg_get_userbyid(p.proowner) <> '{mig2}' \
                 UNION ALL SELECT 'schema app ' || pg_get_userbyid(nspowner) FROM pg_namespace WHERE nspname = 'app' AND pg_get_userbyid(nspowner) <> '{mig2}';"
            ),
        );
        check(&format!("{time}: every object is the second database's own"), others.is_empty(), &others, &mut f);
        let of_first = srv.su(
            DB2,
            &format!(
                "SELECT DISTINCT r.rolname::text FROM pg_shdepend s JOIN pg_roles r ON r.oid = s.refobjid JOIN pg_database d ON d.oid = s.dbid WHERE d.datname = current_database() \
                 AND r.rolname IN ('{DB}_agent', '{DB}_migrator', '{}');",
                group(DB, &reader)
            ),
        );
        check(&format!("{time}: nothing in it names a role of the first one"), of_first.is_empty(), &of_first, &mut f);
        let read = srv.script(&agent2, DB2, "SELECT body FROM docs; SELECT count(*) FROM people; SELECT s FROM app.secret; SELECT app.hidden() + app.twice(4); SELECT name FROM app.names;");
        let want: Vec<String> = ["shown", "1", "s", "15", "a"].iter().map(|s| s.to_string()).collect();
        check(&format!("{time}: its login reads it all, and the policy for the login holds"), read.as_ref() == Ok(&want), &read, &mut f);
        check(&format!("{time}: the first database is as it was"), first() == was, format!("{:?} was {was:?}", first()), &mut f);
        let theirs = may(srv, DB2, &role(&reader));
        let c = r.as_ref().map(commands).unwrap_or_default();
        check(
            &format!("{time}: the one the first is shared with has no access to the copy, and the answer has the command"),
            theirs.is_empty() && c.len() == 1 && c[0].1.contains(&format!("--db {DB2} ")),
            format!("{theirs:?} {c:?}"),
            &mut f,
        );
    }
    // What the copy is for.
    x.migrate(DB2, "0002_try", "ALTER TABLE people ADD COLUMN tried int; ALTER TABLE docs ADD COLUMN tried int; DROP POLICY mine ON docs;");
    check("a migration can be tried on the copy", srv.script(&agent2, DB2, "SELECT count(tried) FROM people;").as_deref() == Ok(&["0".to_string()][..]), "", &mut f);

    // A role that isn't there any more is really missing: it is said, by
    // name, and the rest is there.
    srv.su("postgres", "CREATE ROLE left_us NOLOGIN;");
    srv.su(DB, "GRANT SELECT ON public.people TO left_us;");
    x.dump("missing.dump");
    srv.su(DB, "REVOKE ALL ON public.people FROM left_us;");
    srv.su("postgres", "DROP ROLE left_us;");
    let r = into("missing.dump");
    let read = srv.script(&agent2, DB2, "SELECT body FROM docs; SELECT count(*) FROM people;");
    check("a role that is gone is named in the error", r.as_ref().is_err_and(|e| e.contains("left_us") && !e.contains("SET ROLE")), say(&r), &mut f);
    check("and the rest is restored", read.as_ref().is_ok_and(|v| v[..] == ["shown".to_string(), "1".to_string()]), &read, &mut f);

    // A copy whose policy and rights are still the first one's. A start leaves it, and says what it is. The owner's query: every
    // policy for some login, but not this database's.
    let odd = || {
        srv.script(
            &agent2,
            DB2,
            "SELECT tablename, policyname, roles FROM pg_policies WHERE roles::text ~ '_agent' AND NOT roles && ARRAY['public', current_user]::name[];",
        )
    };
    check("a copy by this version: the query finds nothing", odd().as_ref().is_ok_and(Vec::is_empty), odd(), &mut f);
    srv.su(DB2, &format!("ALTER POLICY mine ON docs TO \"{agent}\"; GRANT USAGE ON SCHEMA app TO \"{agent}\"; GRANT SELECT ON app.secret TO \"{agent}\";"));
    let sees = || srv.script(&agent2, DB2, "SELECT count(*) FROM docs;");
    check("a copy with the first one's policy: its login sees no row", sees().as_deref() == Ok(&["0".to_string()][..]), sees(), &mut f);
    check("and the query names the policy and whose it is", odd().as_ref().is_ok_and(|v| v.len() == 1 && v[0].starts_with("docs|mine|") && v[0].contains(&agent)), odd(), &mut f);
    x.on(|| ops::groups::boot(x.rig, &x.secrets));
    check("a start doesn't repair it", sees().as_deref() == Ok(&["0".to_string()][..]), sees(), &mut f);
    let (listed, _) = ops::ungranted::report(x.rig);
    let it: Vec<&Value> = listed.iter().filter(|v| v["database"] == json!(DB2)).collect();
    check(
        "the doctor says it is a copy, and how to make it again",
        it.len() == 1 && it[0]["copyOf"] == json!(DB) && it[0]["grant"].is_null() && it[0]["takeAway"].as_str().is_some_and(|t| t.contains(&format!("db dump --db {DB} ")) && t.ends_with(&format!("--db {DB2}"))),
        &listed,
        &mut f,
    );
    let r = into("copy.dump");
    check("made again, it is right", r.is_ok() && sees().as_deref() == Ok(&["1".to_string()][..]) && odd().as_ref().is_ok_and(Vec::is_empty), format!("{} {:?}", say(&r), sees()), &mut f);
    done(x, vec![&reader], f);
}

/// Stops the copy, whatever the test did.
struct StopCopy(String);
impl Drop for StopCopy {
    fn drop(&mut self) {
        let _ = run(&format!("{}/pg_ctl", bin()), &["-D", &self.0, "-m", "immediate", "-w", "stop"], &[], None);
    }
}

/// The second cluster, started as a copy of this moment, and on record as a
/// point-in-time restore of the first. `locked`: as the root helper hands a
/// restore over, with every login off and every database closed. Without
/// it, both are open, which is harder on the switch than a real restore.
fn copy_now(x: &Fx, locked: bool) -> StopCopy {
    let (srv, p, data) = (x.rig.main, PORT.to_string(), x.rig.copy.data());
    std::fs::create_dir_all(x.rig.copy.root.join("sock")).unwrap();
    run(&format!("{}/pg_basebackup", bin()), &["-h", &srv.sock(), "-p", &p, "-U", "postgres", "-D", &data, "-X", "stream", "-c", "fast"], &[], None).expect("pg_basebackup");
    let stop = StopCopy(data.clone());
    let o = format!("-p {COPY_PORT} -k {} -c listen_addresses=127.0.0.1 -c password_encryption=scram-sha-256", x.rig.copy.sock());
    run(&format!("{}/pg_ctl", bin()), &["-D", &data, "-o", &o, "-l", &format!("{data}.log"), "-w", "start"], &[], None).expect("start the copy");
    if locked {
        x.rig.copy.su("postgres", k2_root_proto::pg_restore::LOCK_LOGINS_SQL);
    }
    k2_core::db::shared()
        .lock()
        .execute("INSERT INTO pg_cluster_pitr (major, name, restored_from, restored_to) VALUES (?1, 'stcopy', 'stmain', 1700000000)", [srv.major() as i64])
        .unwrap();
    stop
}

/// After an App's handover the database has another owner, and its live
/// login still has the old one's name. Nothing done for the old owner, as
/// someone it is shared with, may reach that login.
#[test]
#[ignore = "runs only with REALPG_RESTORE=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_a_handed_over_database_keeps_its_own_login() {
    let _g = crate::sql_server_test_lock();
    let x = fx();
    let srv = x.rig.main;
    let mut f = Vec::new();
    // Workspace A's default database: named after it, as its login is.
    let db = ops::pg_ident_for_project(&x.a.id);
    x.create(&db);
    x.migrate(&db, "0001_init", SCHEMA);
    let (new_owner, reader) = (ws("new"), ws("reader"));
    let live = format!("{db}_agent");
    assert_eq!(live, role(&x.a), "the login of the database is the login of the workspace");
    x.grant(&db, &reader, "read", false, &[]).expect("grant");
    let target = ops::app_db_target(&x.a.id, &db).expect("target");
    let (group_role, app) = ("ws_stl_app_shop", "ws_stl_app_shop__g1");
    x.on(|| ops::provision_app_roles(x.rig, &target, group_role, app, "app-pass")).expect("connect");
    {
        let h = k2_core::db::shared();
        let conn = h.lock();
        conn.execute(
            "INSERT INTO app_db_connections (app_id, database_name, database_project, group_role, login_role, inherit_from, created_by, created_at) VALUES ('shop', ?1, ?2, ?3, ?4, ?5, 'owner', 1)",
            rusqlite::params![db, x.a.id, group_role, app, live],
        )
        .unwrap();
        // The handover; and a grant to the old owner that is on record.
        conn.execute("UPDATE sql_databases SET project_id = ?1 WHERE name = ?2", [&new_owner.id, &db]).unwrap();
        conn.execute("UPDATE sql_clusters SET owner_project = ?1", [&new_owner.id]).unwrap();
        conn.execute(
            "INSERT INTO sql_grants (database_id, project_id, level, can_manage, created_at, updated_at) SELECT id, ?1, 'read', 0, 1, 1 FROM sql_databases WHERE name = ?2",
            [&x.a.id, &db],
        )
        .unwrap();
    }
    let state = |s: &Server| {
        let mut v = written(s, &db, &[&live]);
        v.extend(s.su("postgres", &format!(
            "SELECT pg_get_userbyid(roleid) || ' > ' || pg_get_userbyid(member) || ' ' || inherit_option || ' ' || set_option FROM pg_auth_members WHERE '{live}' IN (pg_get_userbyid(roleid), pg_get_userbyid(member)) ORDER BY 1;"
        )));
        v
    };
    let works = |port: u16| {
        let r = login(port, app, "app-pass", &db, "INSERT INTO people VALUES (9, 'x'); DELETE FROM people WHERE id = 9; SELECT count(*) FROM salaries;");
        (r.as_deref() == Ok("1"), r)
    };
    let before = state(srv);
    let unharmed = |what: &str, s: &Server, port: u16, f: &mut Vec<String>| {
        let (ok, r) = works(port);
        check(&format!("{what}: the live App reads and writes"), ok, &r, f);
        let now = state(s);
        check(&format!("{what}: its login has what it had"), now == before, format!("{now:#?} was {before:#?}"), f);
        let from: String = k2_core::db::shared().lock().query_row("SELECT inherit_from FROM app_db_connections WHERE app_id = 'shop'", [], |r| r.get(0)).unwrap();
        check(&format!("{what}: the App is on record with it"), from == live, &from, f);
    };
    unharmed("handed over", srv, *PORT, &mut f);

    let said = x.on(|| ops::groups::boot(x.rig, &x.secrets));
    unharmed("the first start", srv, *PORT, &mut f);
    check("the first start took nothing", !said.iter().any(|s| s.contains("no grant on record")), &said, &mut f);
    // The old owner isn't let in through that grant.
    check("the old owner has no way in by its old name", x.on(|| ops::dsn_for_db(x.rig, &x.secrets, &x.a.id, 1, &db)).is_err(), "", &mut f);
    let r = x.on(|| ops::grant_access(x.rig, &x.secrets, Some(&new_owner.id), &db, &x.a.id, "read", false, &["public.people".to_string()]));
    check("a grant to the old owner is refused", r.as_ref().is_err_and(|e| e.code() == "own_login"), &r, &mut f);
    unharmed("after that", srv, *PORT, &mut f);

    let (path, file) = (new_owner.path.clone(), ".k2/db/dumps/h.dump");
    x.on(|| ops::dump_db(x.rig, &x.secrets, &new_owner.id, Some(&db), &path, Some(file))).unwrap_or_else(|e| panic!("dump: {}", e.hint()));
    let r = x.on(|| ops::restore_db(x.rig, &x.secrets, &new_owner.id, Some(&db), &path, file)).map_err(|e| e.hint().to_string());
    check("the restore answers ok", r.is_ok(), say(&r), &mut f);
    unharmed("a restore", srv, *PORT, &mut f);

    let stop_copy = copy_now(&x, true);
    let shut = login(*COPY_PORT, &role(&reader), &x.pw(&reader), &db, "SELECT 1;");
    check("a restored copy lets nobody in before the switch", shut.is_err(), &shut, &mut f);
    // Last in a switch, each App is connected again: its login on the new
    // server, with a new password.
    let connect_again = || {
        let t = ops::app_db_target(&new_owner.id, &db).expect("target");
        x.on(|| ops::provision_app_roles(x.rig, &t, group_role, app, "app-pass")).expect("connect again");
    };
    let switch = |to: &str| x.on(|| crate::switch::switch(x.rig, &x.secrets, &db, to, true, "owner")).map_err(|e| format!("{e:?}"));
    let v = switch("stcopy");
    check("the switch answers ok", v.as_ref().is_ok_and(|v| v["ok"] == json!(true)), format!("{v:?}"), &mut f);
    connect_again();
    unharmed("a switch", &x.rig.copy, *COPY_PORT, &mut f);
    let v = switch("stmain");
    check("the switch back answers ok", v.as_ref().is_ok_and(|v| v["ok"] == json!(true)), format!("{v:?}"), &mut f);
    connect_again();
    unharmed("the way back", srv, *PORT, &mut f);

    // Taking the old grant back takes it off the record, and nothing else.
    x.on(|| ops::revoke_access(x.rig, Some(&new_owner.id), &db, &x.a.id)).expect("revoke");
    unharmed("a revoke of the old owner", srv, *PORT, &mut f);
    let left: i64 = k2_core::db::shared().lock().query_row("SELECT count(*) FROM sql_grants WHERE project_id = ?1", [&x.a.id], |r| r.get(0)).unwrap();
    check("and its grant is off the record", left == 0, left, &mut f);
    drop(stop_copy); // before its folder goes with the first server's
    check("the one it is shared with still reads", login(*PORT, &role(&reader), &x.pw(&reader), &db, "SELECT count(*) FROM people;").as_deref() == Ok("1"), "", &mut f);
    done(x, vec![&new_owner, &reader], f);
}

/// A switch, and the way back, with a second database whose name starts
/// like this one's.
#[test]
#[ignore = "runs only with REALPG_RESTORE=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_a_switch_opens_after_the_records_are_set() {
    let _g = crate::sql_server_test_lock();
    let x = fx();
    let srv = x.rig.main;
    let mut f = Vec::new();
    x.migrate(DB, "0001_init", &format!("{SCHEMA}CREATE TABLE newer (id int);"));
    let (one, two) = (ws("one"), ws("two"));
    x.create(DB2);
    x.migrate(DB2, "0001_init", "CREATE TABLE theirs (v text); INSERT INTO theirs VALUES ('two');");
    for (w, db) in [(&one, DB), (&two, DB), (&one, DB2)] {
        x.grant(db, w, "write", false, &[]).expect("grant");
    }
    let mig = format!("{DB}_migrator");
    srv.su(DB, &format!("ALTER DEFAULT PRIVILEGES FOR ROLE \"{mig}\" GRANT ALL ON TABLES TO \"{}\"; GRANT SELECT ON public.salaries TO PUBLIC; DROP TABLE newer;", role(&one)));
    // And a right the other one has and passed on to it.
    srv.su(DB, &format!("GRANT SELECT ON app.secret TO \"{two}\" WITH GRANT OPTION; SET ROLE \"{two}\"; GRANT SELECT ON app.secret TO \"{}\"; RESET ROLE;", role(&one), two = role(&two)));

    let stop_copy = copy_now(&x, false);

    // Since then: one narrowed (to a table the copy has and one it hasn't).
    x.migrate(DB, "0002_newer", "CREATE TABLE newer (id int); REVOKE ALL ON salaries FROM PUBLIC;");
    x.grant(DB, &one, "read", false, &["public.people", "public.newer"]).expect("limit");
    check("narrowed here: a right passed on to it is gone too", may(srv, DB, &role(&one)) == ["CONNECT", "public.newer SELECT", "public.people SELECT"], may(srv, DB, &role(&one)), &mut f);
    check("a right passed on: the one who has it on record keeps it", may(srv, DB, &role(&two)).contains(&"app.secret SELECT".to_string()), may(srv, DB, &role(&two)), &mut f);
    let (r1, pw) = (role(&one), x.pw(&one));
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let s = seen.clone();
    let (r, p) = (r1.clone(), pw.clone());
    *x.rig.hook.lock().unwrap() = Some(Arc::new(move |at| {
        if at.starts_with("copy") && login(*COPY_PORT, &r, &p, DB, "SELECT n FROM public.salaries;").is_ok() {
            s.lock().unwrap().push(at.to_string());
        }
    }));
    let switch = |to: &str| x.on(|| crate::switch::switch(x.rig, &x.secrets, DB, to, true, "owner")).map_err(|e| format!("{e:?}"));

    // It can't be set there: nothing is switched, the copy stays shut.
    let squat = group(DB, &two);
    x.rig.copy.su("postgres", &format!("ALTER ROLE \"{squat}\" LOGIN;"));
    let v = switch("stcopy");
    let at = cluster::for_db(DB).unwrap().name;
    let (here, there) = (login(*PORT, &r1, &pw, DB, "SELECT id FROM public.people;"), login(*COPY_PORT, &r1, &pw, DB, "SELECT 1;"));
    check("the copy can't be set: an error, and the database stays where it was, open", v.is_err() && at == "stmain" && here.as_deref() == Ok("1"), format!("{v:?} {at} {here:?}"), &mut f);
    check("and the copy is closed", there.as_ref().is_err_and(|e| e.contains("not currently accepting connections")), &there, &mut f);
    x.rig.copy.su("postgres", &format!("ALTER ROLE \"{squat}\" NOLOGIN;"));

    let v = switch("stcopy");
    let got = seen.lock().unwrap().clone();
    eprintln!("let in on an unlocked copy after: {got:?}");
    // This copy was open all along; a real one is locked until here. The
    // switch first reads whose the database is, and then shuts it.
    let reads_the_owner = |at: &String| at.contains("pg_get_userbyid(datdba)");
    check("no step of the switch let it in with the copy's rights, but the read before its first change", got.len() == 1 && got.iter().all(reads_the_owner), &got, &mut f);
    check("the switch answers ok", v.as_ref().is_ok_and(|v| v["ok"] == json!(true)), format!("{v:?}"), &mut f);
    let now = may(&x.rig.copy, DB, &r1);
    check("on the copy it may what the records say, as far as the copy has it", now == ["CONNECT", "public.people SELECT"], &now, &mut f);
    check("and the answer names the table it hasn't", v.as_ref().is_ok_and(|v| v["limitsMissing"].to_string().contains("public.newer")), format!("{v:?}"), &mut f);

    // And back, narrowed again meanwhile. The other database lives there
    // all along: its sharing is its own.
    x.grant(DB, &one, "read", false, &["public.salaries"]).expect("limit");
    let theirs = login(*PORT, &r1, &pw, DB2, "SELECT v FROM theirs;");
    check("the other database is read while this one is away", theirs.as_deref() == Ok("two"), &theirs, &mut f);
    // The old server's logins are live: no step there may let it read what
    // the narrowed grant leaves out.
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let (s, r, p) = (seen.clone(), r1.clone(), pw.clone());
    *x.rig.hook.lock().unwrap() = Some(Arc::new(move |at| {
        if at.starts_with("main") && login(*PORT, &r, &p, DB, "SELECT id FROM public.people;").is_ok() {
            s.lock().unwrap().push(at.to_string());
        }
    }));
    let v = switch("stmain");
    let got = seen.lock().unwrap().clone();
    check("no step of the way back let it in with its old rights", got.is_empty(), &got, &mut f);
    check("the switch back answers ok", v.as_ref().is_ok_and(|v| v["ok"] == json!(true)), format!("{v:?}"), &mut f);
    let now = may(srv, DB, &r1);
    check("back there it may what the records say", now == ["CONNECT", "public.salaries SELECT"], &now, &mut f);
    let theirs = login(*PORT, &r1, &pw, DB2, "INSERT INTO theirs VALUES ('x') RETURNING v;");
    check("and still writes the database whose name starts like it", theirs.as_deref() == Ok("x"), &theirs, &mut f);
    *x.rig.hook.lock().unwrap() = None;
    drop(stop_copy);
    done(x, vec![&one, &two], f);
}

/// An App of `w`'s on the database: its group role and login, connected and
/// on record, as `db connect` leaves them.
fn connect(x: &Fx, w: &Ws, app: &str) -> (String, String) {
    connect_to(x, DB, w, app)
}
fn connect_to(x: &Fx, db: &str, w: &Ws, app: &str) -> (String, String) {
    let target = ops::app_db_target(&w.id, db).expect("target");
    let (g, l) = (format!("ws_stl_app_{app}"), format!("ws_stl_app_{app}__g1"));
    x.on(|| ops::provision_app_roles(x.rig, &target, &g, &l, "app-pass")).expect("connect");
    k2_core::db::shared()
        .lock()
        .execute(
            "INSERT OR REPLACE INTO app_db_connections (app_id, database_name, database_project, group_role, login_role, inherit_from, created_by, created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'owner', 1)",
            [app, db, &x.a.id, &g, &l, &target.inherit_from],
        )
        .unwrap();
    (g, l)
}

/// `w`'s grant kept on its login itself, as the first start may find it.
fn older(x: &Fx, w: &Ws, app_group: &str) {
    older_on(x, DB, w, app_group);
}
fn older_on(x: &Fx, db: &str, w: &Ws, app_group: &str) {
    let (g, l, mig) = (group(db, w), role(w), format!("{db}_migrator"));
    let mut sql = String::new();
    for rel in x.rig.main.su(db, &format!("SELECT DISTINCT a.privilege_type || ' ON TABLE ' || c.oid::regclass FROM pg_class c, aclexplode(c.relacl) a WHERE pg_get_userbyid(a.grantee) = '{g}' AND c.relkind = 'r';")) {
        sql.push_str(&format!("GRANT {rel} TO \"{l}\"; REVOKE {rel} FROM \"{g}\";\n"));
    }
    sql.push_str(&format!(
        "GRANT \"{l}\" TO \"{mig}\"; GRANT \"{l}\" TO \"{app_group}\"; REVOKE \"{g}\" FROM \"{app_group}\", \"{l}\", \"{mig}\";"
    ));
    x.rig.main.su(db, &sql);
    k2_core::db::shared().lock().execute("DELETE FROM app_settings WHERE key = 'db_grants_moved_v1'", []).unwrap();
    k2_core::db::shared()
        .lock()
        .execute("UPDATE app_db_connections SET inherit_from = ?1 WHERE group_role = ?2", [l.as_str(), app_group])
        .unwrap();
}

fn member_of(srv: &Server, member: &str) -> Vec<String> {
    srv.su("postgres", &format!("SELECT DISTINCT pg_get_userbyid(roleid) FROM pg_auth_members WHERE pg_get_userbyid(member) = '{member}' ORDER BY 1;"))
}

/// The first start after the update: grants move to their own roles, and
/// an App never loses its database on the way.
#[test]
#[ignore = "runs only with REALPG_RESTORE=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_the_first_start_moves_grants_and_no_app_is_locked_out() {
    let _g = crate::sql_server_test_lock();
    let x = fx();
    let srv = x.rig.main;
    let mut f = Vec::new();
    x.migrate(DB, "0001_init", &format!("{SCHEMA}CREATE TABLE gone (id int); CREATE TABLE docs (id int); INSERT INTO docs VALUES (1); ALTER TABLE docs ENABLE ROW LEVEL SECURITY;"));
    let (one, two) = (ws("one"), ws("two"));
    x.grant(DB, &one, "read", false, &["public.people", "public.docs", "public.gone"]).expect("grant");
    x.grant(DB, &two, "read", false, &[]).expect("grant");
    let ((g1, l1), (g2, _)) = (connect(&x, &one, "one"), connect(&x, &two, "two"));
    let reads = || login(*PORT, &l1, "app-pass", DB, "SELECT id FROM public.people;");
    let start = || x.on(|| ops::groups::boot(x.rig, &x.secrets));
    let mig = format!("{DB}_migrator");
    check("before: the App reads", reads().as_deref() == Ok("1"), reads(), &mut f);

    // A limit on a table that is gone must not stop the move.
    srv.su(DB, "DROP TABLE gone;");
    older(&x, &one, &g1);
    // It passed a right on to a role made by hand.
    srv.su("postgres", "CREATE ROLE handed NOLOGIN;");
    srv.su(DB, &format!(
        "GRANT USAGE ON SCHEMA app TO \"{o}\" WITH GRANT OPTION; GRANT SELECT ON app.secret TO \"{o}\" WITH GRANT OPTION; GRANT EXECUTE ON FUNCTION app.hidden() TO \"{o}\" WITH GRANT OPTION; \
         SET ROLE \"{o}\"; GRANT USAGE ON SCHEMA app TO handed; GRANT SELECT ON app.secret TO handed; GRANT EXECUTE ON FUNCTION app.hidden() TO handed; RESET ROLE;",
        o = role(&one)
    ));
    let handed = written(srv, DB, &["handed"]);
    assert_eq!(handed.len(), 3, "{handed:?}");
    check("before the start, the App reads", reads().as_deref() == Ok("1"), reads(), &mut f);
    let said = start();
    check("a start with a limit on a table that is gone: the App still reads", reads().as_deref() == Ok("1"), format!("{:?} {said:?}", reads()), &mut f);
    check("a role made by hand keeps what a workspace passed on to it", written(srv, DB, &["handed"]) == handed, written(srv, DB, &["handed"]), &mut f);
    check("and the workspace itself is limited to its grant", !may(srv, DB, &role(&one)).iter().any(|r| r.contains("secret") || r.contains("hidden")), may(srv, DB, &role(&one)), &mut f);
    check("and acts as no workspace's login", member_of(srv, &g1) == [group(DB, &one)], member_of(srv, &g1), &mut f);
    x.grant(DB, &one, "read", false, &["public.people", "public.docs"]).expect("grant");

    // A password changed by hand doesn't stop it either, and stays.
    older(&x, &one, &g1);
    srv.su("postgres", &format!("ALTER ROLE \"{mig}\" PASSWORD 'another';"));
    let said = start();
    check("a changed migrator password: the start moves the grant all the same", member_of(srv, &mig).iter().all(|r| r.contains("__ws_") || *r == format!("{DB}_agent")) && reads().as_deref() == Ok("1"), format!("{:?} {said:?}", member_of(srv, &mig)), &mut f);

    check("and the changed password goes on working", login(*PORT, &mig, "another", DB, "SELECT 1;").as_deref() == Ok("1") && said.iter().any(|s| s.contains("nothing was changed")), &said, &mut f);
    let reset = |who: Option<&str>, login: &str, yes: bool| x.on(|| ops::passwords::reset(srv, &x.secrets, who, login, yes)).map_err(|e| format!("{} {}", e.code(), e.hint()));
    let r = reset(Some(&x.a.id), &mig, true);
    check("the command sets the vault's", r.as_ref().is_ok_and(|v| v["changed"] == true) && login(*PORT, &mig, "another", DB, "SELECT 1;").is_err(), &r, &mut f);

    // A busy table holds the start up for a moment, not the App, and the
    // next try finishes.
    older(&x, &one, &g1);
    srv.su(DB, &format!("CREATE POLICY seen ON docs FOR SELECT TO \"{}\" USING (true);", role(&one)));
    let mut busy = k2_core::bg_proc::command(format!("{}/psql", bin()))
        .args(["-X", "-h", &srv.sock(), "-p", &PORT.to_string(), "-U", "postgres", "-d", DB, "-c", "BEGIN; LOCK TABLE docs IN ACCESS SHARE MODE; SELECT pg_sleep(25);"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("psql");
    for _ in 0..50 {
        if srv.su(DB, "SELECT 1 FROM pg_locks WHERE relation = 'docs'::regclass AND granted;") == ["1"] {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (s, l) = (stop.clone(), l1.clone());
    let watch = std::thread::spawn(move || {
        let mut bad = Vec::new();
        while !s.load(std::sync::atomic::Ordering::SeqCst) {
            if let Err(e) = login(*PORT, &l, "app-pass", DB, "SELECT id FROM public.people;") {
                bad.push(e);
            }
            std::thread::sleep(std::time::Duration::from_millis(150));
        }
        bad
    });
    let t = std::time::Instant::now();
    let said = start();
    let took = t.elapsed().as_secs();
    let _ = busy.kill();
    let _ = busy.wait();
    srv.su("postgres", "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE query LIKE '%pg_sleep(25)%' AND pid <> pg_backend_pid();");
    check("a busy table: the start doesn't wait for it", took < 15, (took, &said), &mut f);
    let again = start();
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    let bad = watch.join().unwrap();
    check("and the App read all the while", bad.is_empty(), &bad, &mut f);
    check("the next try finishes it", member_of(srv, &g1) == [group(DB, &one)], format!("{:?} {again:?}", member_of(srv, &g1)), &mut f);

    // Grants taken back on record alone: the rights go, and nobody else's do. No login comes
    // back to that workspace's App.
    older(&x, &two, &g2);
    srv.su("postgres", "CREATE ROLE reporter NOLOGIN;");
    srv.su(DB, &format!(
        "GRANT USAGE ON SCHEMA app TO \"{t}\"; GRANT SELECT ON app.secret TO \"{t}\"; GRANT EXECUTE ON FUNCTION app.hidden() TO \"{t}\"; GRANT SELECT ON people TO reporter; \
         ALTER DEFAULT PRIVILEGES FOR ROLE \"{mig}\" GRANT SELECT ON TABLES TO \"{t}\"; ALTER DEFAULT PRIVILEGES FOR ROLE \"{mig}\" IN SCHEMA app GRANT SELECT ON TABLES TO \"{t}\";",
        t = role(&two)
    ));
    // One that never had a grant: a migration gave it something on purpose.
    let never = ws("never");
    srv.su("postgres", &format!("CREATE ROLE \"{}\" LOGIN PASSWORD 'kept';", role(&never)));
    let given = format!("GRANT CONNECT ON DATABASE \"{DB}\" TO \"{n}\"; GRANT USAGE ON SCHEMA app TO \"{n}\"; GRANT SELECT ON app.secret TO \"{n}\";", n = role(&never));
    x.migrate(DB, "0003_given", &given);
    srv.su(DB, &format!("GRANT SELECT ON public.salaries TO \"{}\";", role(&never)));
    let one_had = may(srv, DB, &role(&one));
    let given_read = || login(*PORT, &role(&never), "kept", DB, "SELECT s FROM app.secret;");
    check("the one a migration let in reads its table", given_read().as_deref() == Ok("s"), given_read(), &mut f);
    k2_core::db::shared().lock().execute("DELETE FROM sql_grants WHERE project_id = ?1", [&two.id]).unwrap();
    let said = start();
    let left = written(srv, DB, &[&role(&two), &group(DB, &two)]);
    check("rights without a grant on record are gone after a start, and it is said", left.is_empty() && may(srv, DB, &role(&two)).is_empty() && said.iter().any(|s| s.contains("no grant on record")), format!("{left:?} {said:?}"), &mut f);
    check("a recorded workspace and a role made by hand keep theirs", may(srv, DB, &role(&one)) == one_had && written(srv, DB, &["reporter"]) == ["public.people SELECT reporter"], may(srv, DB, &role(&one)), &mut f);
    check("what a migration gave a workspace that never had a grant stays, and it is said", given_read().as_deref() == Ok("s") && may(srv, DB, &role(&never)).contains(&"public.salaries SELECT".to_string()) && said.iter().any(|s| s.contains("through a migration")), format!("{:?} {said:?}", given_read()), &mut f);
    let (listed, unread) = ops::ungranted::report(x.rig);
    let words = serde_json::to_string(&listed).unwrap();
    check(
        "the doctor lists it, with both commands",
        listed.len() == 1 && unread.is_empty() && words.contains("read 2 tables (app.secret, public.salaries)")
            && words.contains(&format!("db grant {} --db {DB} --level read --relation app.secret --relation public.salaries", never.name))
            && words.contains(&format!("db revoke {} --db {DB}", never.name)),
        (&words, &unread),
        &mut f,
    );
    let quiet = start();
    check("the start after has nothing more to take or to tell", quiet.is_empty() && given_read().is_ok(), &quiet, &mut f);
    x.on(|| ops::revoke_access(x.rig, Some(&x.a.id), DB, &never.id)).expect("revoke");
    check("db revoke takes it away, with no grant on record", may(srv, DB, &role(&never)).is_empty() && given_read().is_err(), may(srv, DB, &role(&never)), &mut f);
    // The same in a dump is strict: only the records count, and it is named.
    srv.su(DB, &given);
    x.dump("given.dump");
    let r = x.restore("given.dump");
    check("a restore doesn't bring it back, and names it", r.is_ok() && may(srv, DB, &role(&never)).is_empty() && r.as_ref().unwrap()["notBroughtBack"].to_string().contains(&never.name), say(&r), &mut f);
    // A grant once: the approved card says so, though nothing in Postgres does.
    srv.su(DB, &given);
    k2_core::db::shared()
        .lock()
        .execute(
            "INSERT INTO permission_requests (id, workspace_id, action, params_json, params_hash, text_hash, why, state, floor, created_at, expires_at) VALUES ('pr_drill', ?1, 'db.read', ?2, 'h', 'h', 'why', 'approved', 'admin', 1, 2)",
            [&never.id, &json!({"db": DB}).to_string()],
        )
        .unwrap();
    let said = start();
    check("with an approved card on record it was a grant: taken away", may(srv, DB, &role(&never)).is_empty() && said.iter().any(|s| s.contains("no grant on record")), &said, &mut f);
    // Or the migrator is still a member of its login: only db grant did that.
    k2_core::db::shared().lock().execute("DELETE FROM permission_requests WHERE id = 'pr_drill'", []).unwrap();
    srv.su(DB, &given);
    srv.su("postgres", &format!("GRANT \"{}\" TO \"{mig}\";", role(&never)));
    let said = start();
    check("with the migrator's membership left, too", may(srv, DB, &role(&never)).is_empty() && !member_of(srv, &mig).contains(&role(&never)), &said, &mut f);
    let _ = std::fs::remove_dir_all(&never.path);
    check("an App whose workspace lost its grant is a member of nothing", member_of(srv, &g2).is_empty(), format!("{:?} {said:?}", member_of(srv, &g2)), &mut f);

    // Many passwords at once that aren't the vault's: none is changed.
    x.grant(DB, &two, "read", false, &[]).expect("grant");
    let logins = [mig.clone(), format!("{DB}_agent"), role(&one), role(&two)];
    for l in &logins {
        srv.su("postgres", &format!("ALTER ROLE \"{l}\" PASSWORD 'theirs';"));
    }
    let said = start();
    let same = logins.iter().all(|l| login(*PORT, l, "theirs", DB, "SELECT 1;").as_deref() == Ok("1"));
    check("four passwords at once that aren't the vault's: the same, and it is said", same && said.iter().any(|s| s.contains("nothing was changed")), &said, &mut f);
    let all: Vec<_> = logins.iter().map(|l| reset(None, l, true)).collect();
    let back = logins.iter().all(|l| login(*PORT, l, "theirs", DB, "SELECT 1;").is_err());
    check("and the command sets each one, for an Owner too", back && all.iter().all(|r| r.as_ref().is_ok_and(|v| v["changed"] == true)), &all, &mut f);

    // A database shared with nobody: its migrator is a member of no one's.
    for w in [&one, &two] {
        k2_core::db::shared().lock().execute("DELETE FROM sql_grants WHERE project_id = ?1", [&w.id]).unwrap();
    }
    k2_core::db::shared().lock().execute("DELETE FROM app_db_connections", []).unwrap();
    srv.su("postgres", &format!("GRANT \"{}\" TO \"{mig}\"; ALTER ROLE \"{mig}\" PASSWORD '{}';", role(&one), {
        let row = ops::target_row(&x.a.id, Some(DB)).unwrap();
        ops::migrator_creds(&x.secrets, &row).unwrap().1
    }));
    x.migrate(DB, "0002_more", "CREATE TABLE more (id int);");
    check("a migration takes an old membership away", !member_of(srv, &mig).contains(&role(&one)), member_of(srv, &mig), &mut f);
    done(x, vec![&one, &two], f);
}

/// Sharing, narrowing and taking back while the database is in use, bind
/// roles and Apps.
#[test]
#[ignore = "runs only with REALPG_RESTORE=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_less_is_less() {
    let _g = crate::sql_server_test_lock();
    let x = fx();
    let srv = x.rig.main;
    let mut f = Vec::new();
    x.migrate(DB, "0001_init", SCHEMA);
    let (one, two) = (ws("one"), ws("two"));
    let mig = format!("{DB}_migrator");
    x.grant(DB, &one, "write", false, &[]).expect("grant");
    let wide = |w: &Ws| {
        for r in [role(w), group(DB, w)] {
            srv.su(DB, &format!(
                "GRANT TRUNCATE ON public.people TO \"{r}\" WITH GRANT OPTION; GRANT USAGE, CREATE ON SCHEMA app TO \"{r}\"; GRANT EXECUTE ON FUNCTION app.hidden() TO \"{r}\"; \
                 ALTER DEFAULT PRIVILEGES FOR ROLE \"{mig}\" GRANT ALL ON TABLES TO \"{r}\";"
            ));
        }
    };
    let only_people = ["CONNECT".to_string(), "public.people SELECT".to_string()];
    wide(&one);
    x.grant(DB, &one, "read", false, &["public.people"]).expect("limit");
    x.migrate(DB, "0002_later", "CREATE TABLE later (id int); CREATE TABLE app.later (id int);");
    check("write on all made read on one table: that and nothing more", may(srv, DB, &role(&one)) == only_people, may(srv, DB, &role(&one)), &mut f);

    // From one table to every one and back: no trace of the list is left.
    x.grant(DB, &one, "read", false, &["public.salaries"]).expect("another table");
    check("another table instead of the first", may(srv, DB, &role(&one)) == ["CONNECT", "public.salaries SELECT"], may(srv, DB, &role(&one)), &mut f);
    x.grant(DB, &one, "read", false, &["public.people"]).expect("limit");

    // A function an App's migration opened for the login of a limited grant
    // isn't handed on.
    x.migrate(DB, "0003_fn", &format!("GRANT EXECUTE ON FUNCTION app.hidden() TO \"{}\";", role(&one)));
    check("a limited grant stays limited after a migration", may(srv, DB, &role(&one)) == only_people, may(srv, DB, &role(&one)), &mut f);

    // The record fails after Postgres was set: Postgres goes back.
    x.grant(DB, &one, "read", false, &[]).expect("read all");
    let was = may(srv, DB, &role(&one));
    let sqlite = |sql: &str| k2_core::db::shared().lock().execute_batch(sql).unwrap();
    sqlite("CREATE TRIGGER k2_drill_no BEFORE INSERT ON sql_grant_relations BEGIN SELECT RAISE(ABORT, 'no room'); END;");
    let r = x.grant(DB, &one, "write", false, &["public.people"]);
    sqlite("DROP TRIGGER k2_drill_no;");
    check("a grant that can't be recorded leaves what was", r.is_err() && may(srv, DB, &role(&one)) == was, format!("{:?} was {was:?}", may(srv, DB, &role(&one))), &mut f);

    // Taken back: nothing is left, and the grant's role goes with its
    // place in a policy.
    x.migrate(DB, "0004_docs", &format!("CREATE TABLE docs (id int); ALTER TABLE docs ENABLE ROW LEVEL SECURITY; CREATE POLICY p ON docs TO \"{}\" USING (true);", role(&one)));
    let (g, l) = connect(&x, &one, "one");
    wide(&one);
    srv.su(DB, &format!("CREATE TYPE app.kind AS ENUM ('a'); GRANT USAGE ON TYPE app.kind TO \"{r}\"; GRANT CREATE, TEMP ON DATABASE \"{DB}\" TO \"{r}\";", r = role(&one)));
    older(&x, &one, &g);
    x.on(|| ops::revoke_access(x.rig, Some(&x.a.id), DB, &one.id)).expect("revoke");
    let (r1, g1) = (role(&one), group(DB, &one));
    check("taken back: no right is written anywhere", written(srv, DB, &[&r1, &g1]).is_empty(), written(srv, DB, &[&r1, &g1]), &mut f);
    check("taken back before the first start: its App has nothing of it", member_of(srv, &g).is_empty() && login(*PORT, &l, "app-pass", DB, "SELECT id FROM public.people;").is_err(), member_of(srv, &g), &mut f);
    let there = srv.su("postgres", &format!("SELECT 1 FROM pg_roles WHERE rolname = '{g1}';"));
    check("taken back: the grant's role is gone", there.is_empty(), &there, &mut f);

    // Bind roles with a name or powers a new one can't have.
    x.grant(DB, &two, "read", false, &[]).expect("grant");
    let (own, own_login) = connect(&x, &x.a, "own");
    let acts = |r: &str| login(*PORT, &own_login, "app-pass", DB, &format!("SET ROLE \"{r}\"; SELECT current_user;"));
    srv.su("postgres", &format!("CREATE ROLE old_desk NOLOGIN; GRANT \"{}\" TO old_desk; CREATE ROLE old_maker NOLOGIN CREATEDB;", role(&two)));
    let bound = |r: &str| k2_core::db::shared().lock().execute("UPDATE sql_databases SET bind_role = ?1 WHERE name = ?2", [r, DB]).unwrap();
    for (r, why) in [("old_desk", role(&two)), ("old_maker", "CREATEDB".to_string())] {
        bound(r);
        let again = x.on(|| ops::bind_role(x.rig, Some(DB), None, r)).map_err(|e| e.hint().to_string());
        check(&format!("{r} isn't bound again"), again.as_ref().is_err_and(|e| e.contains(&why)), &again, &mut f);
        x.on(|| ops::groups::boot(x.rig, &x.secrets));
        check(&format!("an App can't act as {r}"), acts(r).is_err(), acts(r), &mut f);
    }
    let theirs = role(&two);
    bound(&theirs);
    let _ = x.on(|| ops::dsn_for_db(x.rig, &x.secrets, &x.a.id, 1, DB));
    check("another workspace's login on record as bind role isn't given again", !member_of(srv, &format!("{DB}_agent")).contains(&theirs), member_of(srv, &format!("{DB}_agent")), &mut f);
    k2_core::db::shared().lock().execute("UPDATE sql_databases SET bind_role = NULL", []).unwrap();

    // Dropped behind the server's back: its grants can still be taken back.
    x.create(DB2);
    x.grant(DB2, &two, "read", false, &[]).expect("grant");
    srv.su("postgres", &format!("DROP DATABASE \"{DB2}\";"));
    let r = x.on(|| ops::revoke_access(x.rig, Some(&x.a.id), DB2, &two.id));
    check("a grant on a database that is gone can be taken back", r.is_ok(), &r, &mut f);

    // Disconnected: the bind role goes too.
    x.on(|| ops::bind_role(x.rig, Some(DB), None, "desk_rw")).expect("bind");
    check("an App acts as the bind role", acts("desk_rw").as_deref() == Ok("desk_rw"), acts("desk_rw"), &mut f);
    x.on(|| ops::revoke_app_roles(x.rig, None, DB, &own, std::slice::from_ref(&own_login), true, false)).expect("disconnect");
    check("a disconnected App is a member of nothing", member_of(srv, &own).is_empty(), member_of(srv, &own), &mut f);
    done(x, vec![&one, &two], f);
}

fn done(x: Fx, others: Vec<&Ws>, f: Vec<String>) {
    for w in others.into_iter().chain([&x.a]) {
        let _ = std::fs::remove_dir_all(&w.path);
    }
    assert!(f.is_empty(), "{} check(s) failed:\n{}", f.len(), f.join("\n"));
}
