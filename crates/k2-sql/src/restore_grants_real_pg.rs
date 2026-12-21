//! Real Postgres: what the workspaces a database is shared with may do
//! stays what it was through `k2 db dump` and `k2 db restore`, and through
//! a switch to a point-in-time copy: the tables a grant is limited to, read
//! or write, and whether it may manage.
//!
//! `#[ignore]`, as `restore_real_pg.rs`: REALPG_RESTORE=1 and `REALPG_BIN`,
//! on a Linux compute node; `bash scripts/test/db-restore-drills.sh`.

use crate::cluster::{self, Cluster};
use crate::ops::{self, OpsError};
use crate::secrets::MemSecretStore;
use crate::sysops::SystemOps;
use crate::test_pg::{bin, check, run, Server};
use serde_json::{json, Value};

static PORT: k2_core::test_env::JobPort = k2_core::test_env::JobPort::new(5481);
static COPY_PORT: k2_core::test_env::JobPort = k2_core::test_env::JobPort::new(5482);

/// Two clusters, as the helper sees them: `<M>-rgcopy` is the copy a
/// point-in-time restore made, anything else the first server.
struct Two {
    main: &'static Server,
    copy: Server,
}

impl Two {
    fn of_port(&self, port: &str) -> &Server {
        if port == COPY_PORT.to_string() {
            &self.copy
        } else {
            self.main
        }
    }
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
        let copy = args
            .windows(2)
            .any(|w| w[0] == "--cluster" && w[1].ends_with("-rgcopy"));
        if copy && crate::test_pg::asks_for_names(stdin) {
            return Ok(String::new());
        }
        if copy { &self.copy } else { self.main }.run_helper(args, stdin)
    }
    fn run_cmd(
        &self,
        cmd: &str,
        args: &[&str],
        env: &[(&str, &str)],
        stdin: Option<&[u8]>,
    ) -> Result<Vec<u8>, String> {
        let port = args.windows(2).find(|w| w[0] == "-p").map_or("", |w| w[1]);
        self.of_port(port).run_cmd(cmd, args, env, stdin)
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

/// Stops the copy, whatever the test did.
struct StopCopy(String);
impl Drop for StopCopy {
    fn drop(&mut self) {
        let _ = run(
            &format!("{}/pg_ctl", bin()),
            &["-D", &self.0, "-m", "immediate", "-w", "stop"],
            &[],
            None,
        );
    }
}

/// What `role` may do in `db`, one line each: the database's door, the
/// schemas, every table and sequence.
fn may(srv: &Server, db: &str, role: &str) -> Vec<String> {
    srv.su(
        db,
        &format!(
            "SELECT 'CONNECT' WHERE has_database_privilege('{role}', '{db}', 'CONNECT') \
             UNION ALL SELECT n.nspname || '.' || c.relname || ' ' || p FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace, \
               unnest(ARRAY['SELECT', 'INSERT', 'UPDATE', 'DELETE']) p \
               WHERE n.nspname IN ('public', 'app') AND c.relkind = 'r' AND has_table_privilege('{role}', c.oid, p) \
             UNION ALL SELECT n.nspname || '.' || c.relname || ' USAGE' FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
               WHERE n.nspname IN ('public', 'app') AND CASE WHEN c.relkind = 'S' THEN has_sequence_privilege('{role}', c.oid, 'USAGE') ELSE false END \
             ORDER BY 1;"
        ),
    )
}

fn tables_of(rights: &[String]) -> Vec<String> {
    rights.iter().filter(|r| *r != "CONNECT").cloned().collect()
}

#[test]
#[ignore = "runs only with REALPG_RESTORE=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_grants_stay_what_they_were() {
    assert_eq!(
        std::env::var("REALPG_RESTORE").as_deref(),
        Ok("1"),
        "REALPG_RESTORE=1 marks the throwaway job"
    );
    let (srv, _stop) = Server::start(*PORT, "rgr");
    let major = srv.major();
    let _home = k2_core::test_env::TempHome::new();
    let _g = crate::sql_server_test_lock();
    k2_core::db::init_for_tests();
    let _ = crate::host::ensure_standalone_test_vault();
    let copy_root = srv.root.join("copy");
    let two: &'static Two = Box::leak(Box::new(Two {
        main: srv,
        copy: Server {
            root: copy_root.clone(),
            port: *COPY_PORT,
        },
    }));
    {
        let h = k2_core::db::shared();
        let conn = h.lock();
        for t in [
            "sql_grants",
            "sql_databases",
            "sql_clusters",
            "sql_server",
            "pg_cluster_pitr",
            "pg_db_switches",
        ] {
            conn.execute(&format!("DELETE FROM {t}"), []).unwrap();
        }
        conn.execute(
            "INSERT INTO sql_server (id, status, installed_major, listen, updated_at) VALUES (1, 'running', ?1, 'localhost', 1)",
            [major as i64],
        )
        .unwrap();
    }
    let secrets = MemSecretStore::default();
    let mut f = Vec::new();
    let mk = |tag: &str| {
        let dir = std::env::temp_dir().join(format!("k2-rgr-{tag}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(k2_core::workspace_dot_dir(&dir).join("db/migrations")).unwrap();
        let path = dir.to_string_lossy().into_owned();
        let id = uuid::Uuid::new_v4().to_string();
        let name = format!("rgr-{tag}-{}", &id[..6]);
        k2_core::db::shared()
            .lock()
            .execute(
                "INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)",
                [&id, &name, &path],
            )
            .unwrap();
        (id, name, path)
    };
    let (a, _, path) = mk("a");
    let record = |name: &str, port: u16| {
        let mut c = Cluster::layout(major, port, "created");
        c.name = name.into();
        c.state = "online".into();
        c.owner_project = Some(a.clone());
        c.wal_archive = true;
        cluster::record_in(&k2_core::db::shared().lock(), &c, true).unwrap();
    };
    record("rgmain", *PORT);
    record("rgcopy", *COPY_PORT);
    let db = "ws_rgr_app";
    let create = || {
        crate::routes::with_test_ops(two, || {
            ops::create_database_in_cluster(
                two,
                &secrets,
                &a,
                0,
                None,
                Some(db),
                Some(major),
                &format!("{major}/rgmain"),
            )
        })
        .expect("create");
    };
    create();
    let migrate = |n: &str, sql: &str| {
        let dir = k2_core::workspace_dot_dir(std::path::Path::new(&path)).join("db/migrations");
        std::fs::write(dir.join(format!("{n}.sql")), sql).unwrap();
        crate::routes::with_test_ops(two, || {
            ops::migrate_db(two, &secrets, &a, Some(db), &path, None)
        })
        .expect("migrate");
    };
    migrate(
        "0001_init",
        "CREATE SCHEMA app;\nCREATE TABLE people (id int PRIMARY KEY, name text);\nCREATE TABLE salaries (id int PRIMARY KEY, n int);\n\
         CREATE TABLE app.tags (id bigserial PRIMARY KEY, tag text);\nCREATE TABLE app.keys (id int PRIMARY KEY, k text);\n\
         INSERT INTO people VALUES (1, 'a'); INSERT INTO salaries VALUES (1, 100);\n",
    );

    // Five workspaces it is shared with, each its own way.
    let who: Vec<(String, String, String)> = ["limread", "limwrite", "read", "write", "manage"]
        .iter()
        .map(|t| mk(t))
        .collect();
    let role = |i: usize| ops::default_agent_role(&who[i].0);
    let grant = |i: usize, level: &str, manage: bool, rel: &[&str]| -> Result<Value, OpsError> {
        let rel: Vec<String> = rel.iter().map(|s| s.to_string()).collect();
        ops::grant_access(two, &secrets, None, db, &who[i].0, level, manage, &rel)
    };
    let usual = || {
        grant(0, "read", false, &["public.people"]).expect("grant");
        grant(1, "write", false, &["app.tags"]).expect("grant");
        grant(2, "read", false, &[]).expect("grant");
        grant(3, "write", false, &[]).expect("grant");
        grant(4, "read", true, &[]).expect("grant");
    };
    usual();
    let all = |s: &Server| -> Vec<Vec<String>> { (0..5).map(|i| may(s, db, &role(i))).collect() };
    // The record: level, manage and tables per workspace.
    let recorded = || -> Vec<String> {
        let h = k2_core::db::shared();
        let conn = h.lock();
        let mut st = conn
            .prepare(
                "SELECT g.project_id, g.level, g.can_manage, coalesce((SELECT group_concat(schema_name || '.' || relation_name) FROM sql_grant_relations r \
                 WHERE r.database_id = g.database_id AND r.project_id = g.project_id), '') \
                 FROM sql_grants g JOIN sql_databases d ON d.id = g.database_id WHERE d.status = 'active' ORDER BY 1",
            )
            .unwrap();
        let mut v: Vec<String> = st
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    format!(
                        "{} {} {}",
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, String>(3)?
                    ),
                ))
            })
            .unwrap()
            .map(|r| r.unwrap())
            .map(|(p, rest)| {
                format!(
                    "{} {rest}",
                    who.iter()
                        .position(|w| w.0 == p)
                        .map_or(p.clone(), |i| i.to_string())
                )
            })
            .collect();
        v.sort();
        v
    };
    let (rights, record0) = (all(srv), recorded());
    check(
        "before: the limited reader reads its table and nothing else",
        rights[0] == ["CONNECT", "public.people SELECT"],
        &rights[0],
        &mut f,
    );
    check(
        "before: the limited writer writes its table (and its sequence) and nothing else",
        rights[1]
            == [
                "CONNECT",
                "app.tags DELETE",
                "app.tags INSERT",
                "app.tags SELECT",
                "app.tags UPDATE",
                "app.tags_id_seq USAGE",
            ],
        &rights[1],
        &mut f,
    );
    check(
        "before: the reader writes nothing",
        !rights[2].iter().any(|r| r.contains("INSERT")),
        &rights[2],
        &mut f,
    );

    let dump = |name: &str| {
        crate::routes::with_test_ops(two, || {
            ops::dump_db(
                two,
                &secrets,
                &a,
                Some(db),
                &path,
                Some(&format!(".k2/db/dumps/{name}")),
            )
        })
        .expect("dump");
    };
    let restore = |name: &str| {
        crate::routes::with_test_ops(two, || {
            ops::restore_db(
                two,
                &secrets,
                &a,
                Some(db),
                &path,
                &format!(".k2/db/dumps/{name}"),
            )
        })
        .map_err(|e| e.hint().to_string())
    };
    let side = |name: &str| format!("{path}/.k2/db/dumps/{name}.grants.json");
    // A dump whose grants file doesn't say anything about the tables.
    let older = |name: &str| {
        dump(name);
        let mut v: Value = serde_json::from_slice(&std::fs::read(side(name)).unwrap()).unwrap();
        for g in v["grants"].as_array_mut().unwrap() {
            g.as_object_mut().unwrap().remove("relations");
        }
        std::fs::write(side(name), serde_json::to_vec(&v).unwrap()).unwrap();
    };
    let drop_db = || {
        crate::routes::with_test_ops(two, || ops::drop_database_db(two, &a, Some(db)))
            .expect("drop");
        crate::test_pg::forget_dropped_names();
        create();
    };
    let notes = |v: &Value| {
        v["notes"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|n| n.as_str().unwrap_or("").to_string())
            .collect::<Vec<_>>()
    };

    // 1. Dump, drop, restore: the file gives nobody access, and the
    // grants made again give what they gave.
    dump("now.dump");
    older("older.dump");
    drop_db();
    let r = restore("now.dump");
    check("after a drop: the restore answers ok", r.is_ok(), &r, &mut f);
    for (i, w) in who.iter().enumerate() {
        let now = may(srv, db, &role(i));
        check(&format!("after a drop: {} has no access from the file", w.1), now.is_empty(), &now, &mut f);
    }
    check("after a drop: nothing is on record", recorded().is_empty(), recorded(), &mut f);
    usual();
    for (i, w) in who.iter().enumerate() {
        let now = may(srv, db, &role(i));
        check(&format!("granted again: {} may do exactly what it might", w.1), now == rights[i], &now, &mut f);
    }
    check("granted again: level, manage and tables are on record again", recorded() == record0, recorded(), &mut f);
    let read = srv.script(&role(0), db, "SELECT n FROM public.salaries;");
    check(
        "after a drop: the limited reader is refused another table",
        read.as_ref()
            .is_err_and(|e| e.contains("permission denied")),
        &read,
        &mut f,
    );
    migrate("0002_more", "CREATE TABLE later (id int PRIMARY KEY);\n");
    let later: Vec<usize> = (0..5)
        .filter(|i| {
            may(srv, db, &role(*i))
                .iter()
                .any(|r| r.starts_with("public.later"))
        })
        .collect();
    check(
        "after a drop: a new table is the unlimited ones' only",
        later == [2, 3, 4],
        &later,
        &mut f,
    );

    let rights_later = all(srv);

    // 1b. A grants file with names that aren't its workspaces' own: every
    // role stays as it is.
    let login = |role: &str, pw: &str| {
        let p = PORT.to_string();
        run(
            &format!("{}/psql", bin()),
            &[
                "-X",
                "-tA",
                "-h",
                "127.0.0.1",
                "-p",
                &p,
                "-U",
                role,
                "-d",
                "postgres",
                "-c",
                "SELECT 1;",
            ],
            &[("PGPASSWORD", pw)],
            None,
        )
    };
    let (elsewhere, nowhere) = (
        uuid::Uuid::new_v4().to_string(),
        uuid::Uuid::new_v4().to_string(),
    );
    let theirs = ops::default_agent_role(&elsewhere);
    srv.su(
        "postgres",
        &format!("CREATE ROLE \"{theirs}\" LOGIN PASSWORD 'kept'; CREATE ROLE other_app_migrator LOGIN PASSWORD 'kept';"),
    );
    let name_it = |grant: Value| {
        std::fs::copy(
            format!("{path}/.k2/db/dumps/now.dump"),
            format!("{path}/.k2/db/dumps/named.dump"),
        )
        .unwrap();
        std::fs::write(
            side("named.dump"),
            json!({"databaseId": "another", "grants": [grant]}).to_string(),
        )
        .unwrap();
        restore("named.dump")
    };
    let r = name_it(json!({"projectId": elsewhere, "level": "write", "relations": []}));
    let has = may(srv, db, &theirs);
    check(
        "a workspace this server doesn't have: no access",
        r.is_ok() && has.is_empty(),
        format!("{r:?} {has:?}"),
        &mut f,
    );
    let l = login(&theirs, "kept");
    check(
        "its role keeps its password",
        l.as_deref() == Ok("1"),
        &l,
        &mut f,
    );
    let r = name_it(json!({"projectId": nowhere, "level": "write", "relations": []}));
    let can = srv.su(
        "postgres",
        &format!(
            "SELECT rolcanlogin FROM pg_roles WHERE rolname = '{}';",
            ops::default_agent_role(&nowhere)
        ),
    );
    check(
        "a role made for the dump alone goes again",
        r.is_ok() && can.is_empty(),
        format!("{r:?} {can:?}"),
        &mut f,
    );
    let r = name_it(
        json!({"projectId": who[0].0, "level": "read", "relations": [], "role": "other_app_migrator"}),
    );
    check(
        "a role that isn't its workspace's is refused",
        r.is_err(),
        &r,
        &mut f,
    );
    let l = login("other_app_migrator", "kept");
    check(
        "and keeps its password",
        l.as_deref() == Ok("1"),
        &l,
        &mut f,
    );
    let now = all(srv);
    check(
        "and the workspaces it is shared with keep their access",
        now == rights_later,
        &now,
        &mut f,
    );

    // 2. An older dump after a drop: the limit isn't known, so no access,
    // and the answer says so with the command that gives it back.
    drop_db();
    let r = restore("older.dump");
    check(
        "an older dump: the restore answers ok",
        r.is_ok(),
        &r,
        &mut f,
    );
    let said = notes(r.as_ref().unwrap_or(&Value::Null));
    for (i, w) in who.iter().enumerate() {
        let now = may(srv, db, &role(i));
        check(
            &format!("an older dump: {} has no access", w.1),
            now.is_empty(),
            &now,
            &mut f,
        );
        let line = said
            .iter()
            .find(|n| n.contains(&w.1))
            .cloned()
            .unwrap_or_default();
        check(
            &format!(
                "an older dump: the answer names {} and its grant command",
                w.1
            ),
            line.contains(&format!("db grant {} --db {db} --level ", w.1)),
            &said,
            &mut f,
        );
    }
    check(
        "an older dump: nothing is on record",
        recorded().is_empty(),
        recorded(),
        &mut f,
    );
    usual();
    let now = all(srv);
    check(
        "an older dump: the grants given again work",
        now == rights,
        &now,
        &mut f,
    );

    // 3. An older dump over the same database: the server still knows.
    let r = restore("older.dump");
    check(
        "over the same database, an older dump: ok",
        r.is_ok(),
        &r,
        &mut f,
    );
    let now = all(srv);
    check(
        "over the same database, an older dump: every right as the server has it",
        now == rights,
        &now,
        &mut f,
    );
    check(
        "over the same database, an older dump: the record stands",
        recorded() == record0,
        recorded(),
        &mut f,
    );

    // 4. Grants made narrower, or taken back, since the dump.
    dump("wide.dump");
    grant(3, "read", false, &[]).expect("write to read");
    let now = may(srv, db, &role(3));
    check(
        "a grant lowered from write to read writes nothing",
        now == rights[2],
        &now,
        &mut f,
    );
    grant(1, "read", false, &[]).expect("write on one table to read");
    let now = may(srv, db, &role(1));
    check(
        "a grant to write one table made one to read all writes nothing",
        now == rights[2],
        &now,
        &mut f,
    );
    let r = restore("wide.dump");
    let now = may(srv, db, &role(1));
    check(
        "nor does it after a dump from when it wrote",
        r.is_ok() && now == rights[2],
        &now,
        &mut f,
    );
    grant(2, "read", false, &["public.people"]).expect("limit");
    grant(4, "read", false, &[]).expect("manage off");
    ops::revoke_access(two, None, db, &who[1].0).expect("revoke");
    let (narrow, narrow_record) = (all(srv), recorded());
    for name in ["wide.dump", "older.dump"] {
        let r = restore(name);
        check(
            &format!("{name} over narrower grants: ok"),
            r.is_ok(),
            &r,
            &mut f,
        );
        for (i, w) in who.iter().enumerate() {
            let now = may(srv, db, &role(i));
            check(
                &format!(
                    "{name} over narrower grants: {} may do no more than now",
                    w.1
                ),
                now == narrow[i],
                &now,
                &mut f,
            );
        }
        check(
            &format!("{name} over narrower grants: the record stands"),
            recorded() == narrow_record,
            recorded(),
            &mut f,
        );
    }

    // 5. A limit on a table the restored database doesn't have: said, and
    // nothing instead of it; the others are set.
    migrate(
        "0003_gone",
        "CREATE TABLE IF NOT EXISTS gone (id int PRIMARY KEY);\n",
    );
    grant(2, "read", false, &["public.gone"]).expect("limit");
    srv.su(db, "DROP TABLE gone;");
    let r = restore("wide.dump");
    check(
        "a limit on a missing table: the answer names it",
        r.as_ref().is_ok_and(|v| notes(v).iter().any(|n| n.contains("limited to public.gone"))),
        &r,
        &mut f,
    );
    let now = may(srv, db, &role(2));
    check(
        "a limit on a missing table: no table for that workspace",
        tables_of(&now).is_empty(),
        &now,
        &mut f,
    );
    grant(2, "read", false, &["public.people"]).expect("limit");
    usual();

    // 6. A switch to a point-in-time copy made before grants were narrowed.
    let p = PORT.to_string();
    std::fs::create_dir_all(copy_root.join("sock")).unwrap();
    let data = two.copy.data();
    run(
        &format!("{}/pg_basebackup", bin()),
        &[
            "-h",
            &srv.sock(),
            "-p",
            &p,
            "-U",
            "postgres",
            "-D",
            &data,
            "-X",
            "stream",
            "-c",
            "fast",
        ],
        &[],
        None,
    )
    .expect("pg_basebackup");
    let opts = format!(
        "-p {COPY_PORT} -k {} -c listen_addresses=127.0.0.1 -c password_encryption=scram-sha-256",
        two.copy.sock()
    );
    let _stop_copy = StopCopy(data.clone());
    run(
        &format!("{}/pg_ctl", bin()),
        &[
            "-D",
            &data,
            "-o",
            &opts,
            "-l",
            &format!("{data}.log"),
            "-w",
            "start",
        ],
        &[],
        None,
    )
    .expect("start the copy");
    k2_core::db::shared()
        .lock()
        .execute(
            "INSERT INTO pg_cluster_pitr (major, name, restored_from, restored_to) VALUES (?1, 'rgcopy', 'rgmain', 1700000000)",
            [major as i64],
        )
        .unwrap();
    // One workspace more since then: its login isn't in the copy.
    let (late, ..) = mk("late");
    ops::grant_access(
        two,
        &secrets,
        None,
        db,
        &late,
        "read",
        false,
        &["public.people".to_string()],
    )
    .expect("grant");
    grant(3, "read", false, &[]).expect("write to read");
    grant(2, "read", false, &["public.people"]).expect("limit");
    ops::revoke_access(two, None, db, &who[1].0).expect("revoke");
    let narrow = all(srv);
    let was = may(&two.copy, db, &role(2));
    check(
        "the copy: it still has the wider grants",
        tables_of(&was).len() > tables_of(&narrow[2]).len(),
        &was,
        &mut f,
    );
    let v = crate::routes::with_test_ops(two, || {
        crate::switch::switch(two, &secrets, db, "rgcopy", true, "owner")
    });
    check(
        "the switch answers ok",
        v.as_ref().is_ok_and(|v| v["ok"] == json!(true)),
        format!("{v:?}"),
        &mut f,
    );
    for (i, w) in who.iter().enumerate() {
        let now = may(&two.copy, db, &role(i));
        check(
            &format!(
                "after the switch: {} may do exactly what the server records now",
                w.1
            ),
            now == narrow[i],
            &now,
            &mut f,
        );
    }
    let now = may(&two.copy, db, &ops::default_agent_role(&late));
    check(
        "after the switch: a workspace it was shared with since has its access",
        now == ["CONNECT", "public.people SELECT"],
        &now,
        &mut f,
    );
    // And back: changed again meanwhile.
    ops::revoke_access(two, None, db, &who[4].0).expect("revoke");
    grant(0, "read", false, &["app.keys"]).expect("limit");
    let narrow = all(&two.copy);
    let v = crate::routes::with_test_ops(two, || {
        crate::switch::switch(two, &secrets, db, "rgmain", true, "owner")
    });
    check(
        "the switch back answers ok",
        v.as_ref().is_ok_and(|v| v["ok"] == json!(true)),
        format!("{v:?}"),
        &mut f,
    );
    for (i, w) in who.iter().enumerate() {
        let now = may(srv, db, &role(i));
        check(
            &format!(
                "after the switch back: {} may do exactly what the server records now",
                w.1
            ),
            now == narrow[i],
            &now,
            &mut f,
        );
    }

    for p in who.iter().map(|w| &w.2).chain([&path]) {
        let _ = std::fs::remove_dir_all(p);
    }
    assert!(
        f.is_empty(),
        "{} check(s) failed:\n{}",
        f.len(),
        f.join("\n")
    );
}
