//! Real Postgres (16 or 17, `REALPG_MAJOR`): a box with no 5432 cluster, only named clusters K2
//! made (16/one on 5433, then 16/two on 5434). `#[ignore]`: it runs only where
//! REALPG_NOMAIN=1 is set and Postgres 16's binaries are there
//! (`REALPG_BIN`, default `/usr/lib/postgresql/16/bin`), as an ordinary
//! user, with throwaway servers it makes itself under /tmp.
//!
//! The helper stand-in ([`NoMainOps::run_helper`]) answers `clusters`,
//! `ensure-cluster 16[-<name>]`, `psql --cluster 16[-<name>]` and the
//! enable steps the way the root helper does, and a bare `psql` the way
//! pg_wrapper does: the only cluster, else the one on 5432, else "No
//! existing cluster is suitable as a default target". It starts where an
//! older enable left such a box: a `16/main` on 5432 record read from
//! pg_wrapper's pick while 16/one was the only cluster, a database recorded
//! there that is in 16/one, and the sidecar in `error`.
//!
//! Checks: enable runs and no call reaches pg_wrapper; the 5432 record is
//! gone and the stray is recorded in 16/one; status lists the two clusters and
//! the default for new databases; the poller is healthy; each workspace's
//! data answers. Then a plain `db create` makes K2's own 16/main on 5432,
//! and the box with a main beside named clusters answers the same.
//!
//! Run: `REALPG_NOMAIN=1 cargo test -p k2-sql --lib real_pg_no_main -- --ignored --nocapture`
//! with every K2_* variable cleared. Every check prints PASS/FAIL; the test
//! fails if any failed.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use super::*;
use crate::cluster;
use crate::secrets::MemSecretStore;
use crate::sysops::{RealSystemOps, SystemOps, PG_UNIT_PATHS, PSQL_PATH};

fn bin() -> String {
    std::env::var("REALPG_BIN").unwrap_or_else(|_| format!("/usr/lib/postgresql/{}/bin", m()))
}
/// The rig's major (`REALPG_MAJOR`, default 16): every cluster is on it.
fn m() -> u32 {
    std::env::var("REALPG_MAJOR").ok().and_then(|v| v.parse().ok()).unwrap_or(16)
}
/// `<M>/<name>` and `<M>-<name>`.
fn label(name: &str) -> String {
    format!("{}/{name}", m())
}
fn wire(name: &str) -> String {
    format!("{}-{name}", m())
}
const PORTS: [(&str, u16); 3] = [("main", 5432), ("one", 5433), ("two", 5434)];
const NO_DEFAULT: &str = "Error: No existing cluster is suitable as a default target. Please see man pg_wrapper(1) how to specify one.";

fn tcp(port: u16) -> u16 {
    k2_core::test_env::job_port(port)
}

fn on_tcp(arg: &str) -> String {
    let mut a = arg.to_string();
    for (_, p) in PORTS {
        if a == p.to_string() {
            return tcp(p).to_string();
        }
        a = a.replace(&format!(":{p}/"), &format!(":{}/", tcp(p)));
    }
    a
}

fn run(prog: &str, args: &[&str], stdin: Option<&[u8]>) -> Result<String, String> {
    let out = RealSystemOps.run_cmd(prog, args, &[("PSQLRC", "/dev/null"), ("LC_ALL", "C")], stdin)?;
    Ok(String::from_utf8_lossy(&out).trim().to_string())
}

struct NoMainOps {
    root: PathBuf,
    /// name → port of the clusters on the box.
    made: Mutex<BTreeMap<String, u16>>,
    calls: Mutex<Vec<String>>,
}

impl NoMainOps {
    fn sock(&self) -> String {
        self.root.join("sock").to_string_lossy().into_owned()
    }
    fn make(&self, name: &str, port: u16) -> Result<(), String> {
        let d = self.root.join(name).to_string_lossy().into_owned();
        run(&format!("{}/initdb", bin()), &["-D", &d, "-U", "postgres", "--auth-local=trust", "--auth-host=scram-sha-256", "-E", "UTF8"], None)?;
        let opts = format!("-p {} -k {} -c listen_addresses=localhost -c password_encryption=scram-sha-256", tcp(port), self.sock());
        run(&format!("{}/pg_ctl", bin()), &["-D", &d, "-o", &opts, "-l", &format!("{d}.log"), "-w", "start"], None)?;
        self.made.lock().unwrap().insert(name.to_string(), port);
        Ok(())
    }
    fn stop_all(&self) {
        for n in self.made.lock().unwrap().keys() {
            let d = self.root.join(n).to_string_lossy().into_owned();
            let _ = run(&format!("{}/pg_ctl", bin()), &["-D", &d, "-m", "immediate", "-w", "stop"], None);
        }
    }
    fn psql(&self, port: u16, rest: &[&str], stdin: Option<&[u8]>) -> Result<String, String> {
        let p = tcp(port).to_string();
        let sock = self.sock();
        let mut a: Vec<&str> = vec!["-X", "-h", &sock, "-p", &p, "-U", "postgres"];
        a.extend_from_slice(rest);
        run(&format!("{}/psql", bin()), &a, stdin)
    }
    fn row(&self, name: &str, port: u16) -> serde_json::Value {
        let dir = if name == "main" { k2_root_proto::pg_major::data_dir(m()) } else { k2_root_proto::pg_named::data_dir(m(), name) };
        let mut v = serde_json::json!({"major": m(), "name": name, "port": port, "dataDir": dir, "running": true, "startConf": "auto"});
        if name != "main" {
            v["k2Named"] = serde_json::json!(true);
            v["walArchive"] = serde_json::json!(false);
        }
        v
    }
    /// pg_wrapper's pick for a bare `psql`.
    fn wrapper_pick(&self) -> Result<u16, String> {
        let made = self.made.lock().unwrap();
        if made.len() == 1 {
            return Ok(*made.values().next().unwrap());
        }
        made.get("main").copied().ok_or_else(|| format!("psql exit 1: {NO_DEFAULT}"))
    }
    fn bare_calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().iter().filter(|l| l.starts_with("psql ") && !l.starts_with("psql --cluster")).cloned().collect()
    }
}

impl SystemOps for NoMainOps {
    fn write_file(&self, path: &str, contents: &[u8], mode: u32) -> Result<(), String> {
        RealSystemOps.write_file(path, contents, mode)
    }
    fn read_file(&self, path: &str) -> Result<Vec<u8>, String> {
        RealSystemOps.read_file(path)
    }
    fn create_dir_all(&self, path: &str) -> Result<(), String> {
        RealSystemOps.create_dir_all(path)
    }
    fn remove_path(&self, path: &str) -> Result<(), String> {
        RealSystemOps.remove_path(path)
    }
    /// Postgres is "baked" here: the unit and psql are there.
    fn path_exists(&self, path: &str) -> bool {
        path == PG_UNIT_PATHS[0] || path == PSQL_PATH || RealSystemOps.path_exists(path)
    }
    fn systemctl(&self, args: &[&str]) -> Result<String, String> {
        Err(format!("systemctl {} is not part of the drill", args.join(" ")))
    }
    fn systemctl_query(&self, _args: &[&str]) -> String {
        "active".into()
    }
    fn helper_pgmajor(&self) -> Result<(), String> {
        Ok(())
    }
    fn helper_pgnamed(&self) -> Result<(), String> {
        Ok(())
    }
    fn helper_pgarchive(&self) -> Result<(), String> {
        Ok(())
    }
    fn run_helper(&self, args: &[&str], stdin: Option<&[u8]>) -> Result<String, String> {
        self.calls.lock().unwrap().push(args.join(" "));
        match args {
            ["clusters"] => {
                let rows: Vec<serde_json::Value> = self.made.lock().unwrap().iter().map(|(n, p)| self.row(n, *p)).collect();
                Ok(serde_json::json!({ "clusters": rows }).to_string())
            }
            ["ensure-cluster", r, rest @ ..] => {
                let (name, port) = match k2_root_proto::pg_named::parse_ref(r) {
                    Some((_, n)) => (n.as_str().to_string(), rest.iter().find_map(|t| t.parse::<u16>().ok()).ok_or("the drill gives a port")?),
                    None if *r == m().to_string() => ("main".to_string(), 5432),
                    None => return Err("refused arguments".into()),
                };
                if !self.made.lock().unwrap().contains_key(&name) {
                    self.make(&name, port)?;
                }
                let mut v = self.row(&name, port);
                v["created"] = serde_json::json!(true);
                Ok(v.to_string())
            }
            ["install-ram-fence"] | ["systemctl", ..] => Ok(String::new()),
            ["psql", "--cluster", r, rest @ ..] => {
                let name = match k2_root_proto::pg_named::parse_ref(r) {
                    Some((_, n)) => n.as_str().to_string(),
                    None if *r == m().to_string() => "main".to_string(),
                    None => return Err("refused arguments".into()),
                };
                let port = self.made.lock().unwrap().get(&name).copied().ok_or_else(|| format!("no_cluster: no {} cluster on this box", label(&name)))?;
                self.psql(port, rest, stdin)
            }
            ["psql", rest @ ..] => {
                let port = self.wrapper_pick()?;
                self.psql(port, rest, stdin)
            }
            _ => Err(format!("helper {} is not part of the drill", args.join(" "))),
        }
    }
    fn run_cmd(&self, cmd: &str, args: &[&str], env: &[(&str, &str)], stdin: Option<&[u8]>) -> Result<Vec<u8>, String> {
        let mut env: Vec<(&str, &str)> = env.to_vec();
        env.push(("PSQLRC", "/dev/null"));
        let tool = cmd.rsplit('/').next().unwrap_or(cmd);
        let cmd = if ["psql", "pg_dump", "pg_restore"].contains(&tool) { format!("{}/{tool}", bin()) } else { cmd.to_string() };
        let args: Vec<String> = args.iter().map(|a| on_tcp(a)).collect();
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        RealSystemOps.run_cmd(&cmd, &args, &env, stdin)
    }
    fn run_sql(&self, c: &crate::ops::one_query::RoleSql<'_>, sql: &str) -> Result<Vec<u8>, String> {
        let here = crate::ops::one_query::RoleSql { port: tcp(c.port), ..*c };
        crate::ops::one_query::run(&here, sql)
    }
    fn sleep_ms(&self, ms: u64) {
        std::thread::sleep(std::time::Duration::from_millis(ms));
    }
}

fn want(cond: bool, msg: String) -> Result<(), String> {
    if cond {
        Ok(())
    } else {
        Err(msg)
    }
}

struct Checks(Vec<(String, Result<(), String>)>);

impl Checks {
    fn check(&mut self, name: &str, r: Result<(), String>) {
        match &r {
            Ok(()) => println!("PASS {name}"),
            Err(e) => println!("FAIL {name}: {e}"),
        }
        self.0.push((name.to_string(), r));
    }
}

fn set_status(s: &str) {
    k2_core::db::shared().lock().execute("UPDATE sql_server SET status = ?1 WHERE id = 1", [s]).unwrap();
}

fn ports_recorded() -> Vec<u16> {
    cluster::list().iter().map(|c| c.port).collect()
}

/// The rig, and the projects of its workspaces.
struct Rig {
    ops: &'static NoMainOps,
    root: PathBuf,
    dir: PathBuf,
    pa: String,
    pb: String,
    pd: String,
}

impl Rig {
    fn done(&self) {
        self.ops.stop_all();
        let _ = std::fs::remove_dir_all(&self.root);
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The box as an older K5 left it: M/one (the first cluster) and M/two, each
/// with a workspace's database; the `M/main` on 5432 record an older enable
/// read from pg_wrapper's pick while M/one was alone, and a database made
/// through that record, which pg_wrapper sent to M/one. pg_wrapper has no
/// default from here. The caller holds the test lock and a temp home.
fn field_box(c: &mut Checks, secrets: &MemSecretStore) -> Rig {
    assert_eq!(std::env::var("REALPG_NOMAIN").as_deref(), Ok("1"), "REALPG_NOMAIN=1 marks the throwaway job");
    assert!(Path::new(&format!("{}/initdb", bin())).exists(), "{}/initdb: install Postgres (REALPG_BIN, REALPG_MAJOR)", bin());
    let root = PathBuf::from(format!("/tmp/k2rnm-{}", &uuid::Uuid::new_v4().to_string()[..8]));
    std::fs::create_dir_all(root.join("sock")).unwrap();
    let ops: &'static NoMainOps = Box::leak(Box::new(NoMainOps { root: root.clone(), made: Mutex::new(BTreeMap::new()), calls: Mutex::new(Vec::new()) }));
    k2_core::db::init_for_tests();
    seed_running_sidecar();
    let dir = std::env::temp_dir().join(format!("k2-realpgnm-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.to_string_lossy().into_owned();
    let project = |n: &str| {
        std::fs::create_dir_all(format!("{path}/{n}")).unwrap();
        insert_project_handle(n, &format!("{path}/{n}"), &format!("{n}{}", &uuid::Uuid::new_v4().to_string()[..6]))
    };
    let (pa, pb, px, pd) = (project("rnma"), project("rnmb"), project("rnmx"), project("rnmd"));

    // M/one, the box's first cluster, and a database in it.
    let made_a = cluster::ensure_named_cluster(ops, m(), "one", Some(5433), false, &pa);
    c.check("M/one made", made_a.as_ref().map(|_| ()).map_err(|e| format!("{e:?}")));
    let alpha = ops::create_database_in_cluster(ops, secrets, &pa, 5, None, Some("alpha"), Some(m()), "one");
    c.check("a database in M/one", alpha.as_ref().map(|_| ()).map_err(|e| format!("{e:?}")));
    // Then M/two, and a database in it.
    let made_b = cluster::ensure_named_cluster(ops, m(), "two", Some(5434), false, &pb);
    c.check("M/two made", made_b.as_ref().map(|_| ()).map_err(|e| format!("{e:?}")));
    let beta = ops::create_database_in_cluster(ops, secrets, &pb, 5, None, Some("beta"), Some(m()), "two");
    c.check("a database in M/two", beta.as_ref().map(|_| ()).map_err(|e| format!("{e:?}")));
    // What an older enable left: `M/main` on 5432 read from pg_wrapper's
    // pick while M/one was alone, and a database made through that record
    // (pg_wrapper sent it to M/one).
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let mut phantom = cluster::Cluster::layout(m(), 5432, "baked");
        phantom.state = "online".into();
        cluster::record_in(&conn, &phantom, false).unwrap();
        conn.execute("UPDATE sql_clusters SET created_at = 1 WHERE port = 5432", []).unwrap();
        conn.execute(
            "INSERT INTO sql_databases (id, project_id, name, status, created_at, cluster_major) VALUES ('d-stray', ?1, 'ws_stray', 'active', 1, ?2)",
            rusqlite::params![&px, m()],
        )
        .unwrap();
    }
    ops.psql(5433, &["-d", "postgres", "-v", "ON_ERROR_STOP=1"], Some(b"CREATE DATABASE ws_stray;\n")).expect("the stray in M/one");
    c.check(
        "pg_wrapper has no default here",
        match ops.run_helper(&["psql", "-d", "postgres", "-tA"], Some(b"SELECT 1;")) {
            Err(e) => want(e.contains("No existing cluster is suitable"), e),
            Ok(o) => Err(format!("answered {o}")),
        },
    );
    ops.calls.lock().unwrap().clear();
    let _ = px;
    Rig { ops, root, dir, pa, pb, pd }
}

#[test]
#[ignore = "runs only with REALPG_NOMAIN=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_named_clusters_and_no_5432_cluster() {
    let _home = k2_core::test_env::TempHome::new();
    let _g = sql_server_test_lock();
    let mut c = Checks(Vec::new());
    let secrets = MemSecretStore::default();
    let rig = field_box(&mut c, &secrets);
    let (ops, pa, pb, pd) = (rig.ops, &rig.pa, &rig.pb, &rig.pd);
    ops.calls.lock().unwrap().clear();
    set_status("error");

    // `k2 db enable` again.
    let en = crate::supervisor::enable_with(ops);
    c.check(
        "enable: running on the rig's major",
        en.as_ref().map_err(|e| format!("{e:?}")).and_then(|v| want(v["state"] == "running" && v["installedMajor"] == m(), v.to_string())),
    );
    c.check("no call leaned on pg_wrapper", want(ops.bare_calls().is_empty(), format!("{:?}", ops.bare_calls())));
    c.check("the records: M/one and M/two only", want(ports_recorded() == [5433, 5434], format!("{:?}", cluster::list())));
    c.check(
        "the stray is recorded in M/one",
        cluster::for_db("ws_stray").and_then(|cl| want(cl.label() == label("one"), cl.label())),
    );
    let s = crate::supervisor::status_json(false);
    c.check(
        "status: the default for new databases and the home cluster",
        want(
            s["state"] == "running"
                && s["defaultMajor"] == m()
                && s["defaultMajorSource"] == "home"
                && s["defaultCluster"].as_str().is_some_and(|n| n.starts_with(&format!("in {}, which", label("main"))))
                && s["homeCluster"]["label"] == label("one")
                && s["clusters"].as_array().map(|a| a.len()) == Some(2),
            s.to_string(),
        ),
    );
    ops.calls.lock().unwrap().clear();
    let h = crate::supervisor::refresh_health_with(ops);
    let polled = ops.calls.lock().unwrap().clone();
    c.check(
        "the poller: healthy, its ping names M/one",
        want(h["state"] == "running" && polled.iter().any(|l| l.starts_with(&format!("psql --cluster {} -d postgres", wire("one")))) && ops.bare_calls().is_empty(), format!("{h}; {polled:?}")),
    );
    c.check(
        "the doctor reads the major from M/one",
        want(crate::supervisor::doctor_with(ops)["liveMajor"] == m() && ops.bare_calls().is_empty(), format!("{:?}", ops.bare_calls())),
    );
    for (p, name) in [(&pa, "alpha"), (&pb, "beta")] {
        c.check(
            &format!("{name}: its workspace's data answers"),
            ops::store_put(ops, &secrets, p, "cards", "c1", &serde_json::json!({"t": name}))
                .and_then(|_| ops::store_get(ops, &secrets, p, "cards", "c1", false))
                .map_err(|e| format!("{e:?}"))
                .and_then(|v| want(v.to_string().contains(name), v.to_string())),
        );
    }

    // A database whose record names no cluster, made before records named
    // one (it is in M/two): before the next read it leads to the 5432
    // cluster the box doesn't have, never to another; the read finds it.
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("INSERT INTO sql_databases (id, project_id, name, status, created_at) VALUES ('d-old', 'p-old', 'ws_old', 'active', 1)", []).unwrap();
    }
    ops.psql(5434, &["-d", "postgres", "-v", "ON_ERROR_STOP=1"], Some(b"CREATE DATABASE ws_old;\n")).expect("ws_old in M/two");
    c.check("no major: before the read, the 5432 cluster, not another", cluster::for_db("ws_old").and_then(|cl| want(cl.port == 5432 && cl.synthesized, cl.label())));
    c.check("no major: the read finds it in M/two", cluster::reconcile(ops).and_then(|_| cluster::for_db("ws_old")).and_then(|cl| want(cl.label() == label("two"), cl.label())));
    // A plain `db create` from another workspace: never someone's named
    // cluster; K2's own M/main, made on 5432.
    let delta = ops::create_database(ops, &secrets, pd, 5, None, Some("delta"));
    c.check(
        "a plain create makes K2's own M/main on 5432",
        delta.as_ref().map_err(|e| format!("{e:?}")).and_then(|_| {
            let cl = cluster::for_db("delta")?;
            want(cl.label() == label("main") && cl.port == 5432 && ports_recorded() == [5432, 5433, 5434], format!("{cl:?}"))
        }),
    );

    // The box with a 5432 main beside named clusters.
    set_status("error");
    ops.calls.lock().unwrap().clear();
    let en = crate::supervisor::enable_with(ops);
    c.check("main beside named: enable runs", en.as_ref().map(|_| ()).map_err(|e| format!("{e:?}")));
    let s = crate::supervisor::status_json(false);
    c.check(
        "main beside named: status says the 5432 cluster, three clusters",
        want(s["defaultMajorSource"] == "primary" && s["defaultCluster"].is_null() && s["clusters"].as_array().map(|a| a.len()) == Some(3), s.to_string()),
    );
    let h = crate::supervisor::refresh_health_with(ops);
    let calls = ops.calls.lock().unwrap().clone();
    c.check(
        "main beside named: healthy, every call names its cluster",
        want(h["state"] == "running" && ops.bare_calls().is_empty() && calls.iter().any(|l| l.starts_with(&format!("psql --cluster {} -d postgres", m()))), format!("{h}; {calls:?}")),
    );
    c.check("the stray stays in M/one", cluster::for_db("ws_stray").and_then(|cl| want(cl.label() == label("one"), cl.label())));
    for (p, name) in [(&pa, "alpha"), (&pb, "beta"), (&pd, "delta")] {
        c.check(
            &format!("main beside named: {name} answers"),
            ops::store_put(ops, &secrets, p, "cards", "c2", &serde_json::json!({"t": name}))
                .and_then(|_| ops::store_get(ops, &secrets, p, "cards", "c2", false))
                .map_err(|e| format!("{e:?}"))
                .and_then(|v| want(v.to_string().contains(name), v.to_string())),
        );
    }

    rig.done();
    let failed: Vec<&String> = c.0.iter().filter(|(_, r)| r.is_err()).map(|(n, _)| n).collect();
    assert!(failed.is_empty(), "failed: {failed:?}");
}

/// Each cluster's databases, asked directly (not through the stand-in).
fn datnames(ops: &NoMainOps) -> BTreeMap<String, String> {
    let made = ops.made.lock().unwrap().clone();
    made.into_iter()
        .map(|(n, p)| {
            let o = ops.psql(p, &["-d", "postgres", "-tA"], Some(b"SELECT string_agg(datname, ',' ORDER BY datname) FROM pg_database WHERE NOT datistemplate;\n"));
            let o = o.unwrap_or_else(|e| panic!("datnames({n}): {e}"));
            (n, o)
        })
        .collect()
}

/// The upgrade of a box an older K5 left as [`field_box`] and that was
/// worked around by hand with an empty `M/main` on 5432 (so pg_wrapper has
/// a default again). What the new daemon does at its first boot (it reads
/// the clusters, then polls) keeps it healthy, keeps each database on its
/// own cluster, sends nothing but reads, and creates, moves or drops
/// nothing; only the record of the database pg_wrapper sent to M/one says
/// M/one now.
#[test]
#[ignore = "runs only with REALPG_NOMAIN=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_an_upgrade_after_an_empty_main_was_added_by_hand() {
    let _home = k2_core::test_env::TempHome::new();
    let _g = sql_server_test_lock();
    let mut c = Checks(Vec::new());
    let secrets = MemSecretStore::default();
    let rig = field_box(&mut c, &secrets);
    let ops = rig.ops;
    // The workaround: an empty M/main on 5432, made outside K5; the older
    // daemon's enable then ran through pg_wrapper's pick (5432).
    ops.make("main", 5432).expect("an empty main on 5432");
    set_status("running");
    let before = datnames(ops);
    ops.calls.lock().unwrap().clear();

    // The new daemon's first boot: the clusters read, then the poller.
    let folded = cluster::reconcile(ops);
    c.check("the clusters are read", folded.as_ref().map(|_| ()).map_err(String::clone));
    let h = crate::supervisor::refresh_health_with(ops);
    c.check("healthy", want(h["state"] == "running", h.to_string()));
    c.check("the records: main, one and two", want(ports_recorded() == [5432, 5433, 5434], format!("{:?}", cluster::list())));
    for (db, on) in [("alpha", "one"), ("beta", "two"), ("ws_stray", "one")] {
        c.check(
            &format!("{db} is recorded on M/{on}"),
            cluster::for_db(db).and_then(|cl| want(cl.label() == label(on), cl.label())),
        );
    }
    let calls = ops.calls.lock().unwrap().clone();
    c.check(
        "only reads: the cluster list and named psql in postgres, never pg_wrapper",
        want(
            !calls.is_empty() && calls.iter().all(|l| l == "clusters" || (l.starts_with("psql --cluster ") && l.contains(" -d postgres"))),
            format!("{calls:?}"),
        ),
    );
    c.check(
        "the poller asks the 5432 cluster, named",
        want(calls.iter().any(|l| l.starts_with(&format!("psql --cluster {} -d postgres", m()))), format!("{calls:?}")),
    );
    c.check("no database made, moved or dropped", want(datnames(ops) == before, format!("{before:?} → {:?}", datnames(ops))));
    let s = crate::supervisor::status_json(false);
    c.check(
        "status: the 5432 cluster's major for new databases, three clusters",
        want(s["defaultMajorSource"] == "primary" && s["defaultCluster"].is_null() && s["clusters"].as_array().map(|a| a.len()) == Some(3), s.to_string()),
    );
    c.check(
        "the doctor reads the major from the 5432 cluster, named",
        want(crate::supervisor::doctor_with(ops)["liveMajor"] == m() && ops.bare_calls().is_empty(), format!("{:?}", ops.bare_calls())),
    );
    // A second boot changes nothing more.
    ops.calls.lock().unwrap().clear();
    let again = cluster::reconcile(ops).map(|v| v.len());
    c.check("a second read: the same three records", want(again == Ok(3) && ports_recorded() == [5432, 5433, 5434], format!("{again:?}")));
    c.check("a second read: still each on its own", cluster::for_db("ws_stray").and_then(|cl| want(cl.label() == label("one"), cl.label())));
    for (p, name) in [(&rig.pa, "alpha"), (&rig.pb, "beta")] {
        c.check(
            &format!("{name}: its workspace's data answers"),
            ops::store_put(ops, &secrets, p, "cards", "c1", &serde_json::json!({"t": name}))
                .and_then(|_| ops::store_get(ops, &secrets, p, "cards", "c1", false))
                .map_err(|e| format!("{e:?}"))
                .and_then(|v| want(v.to_string().contains(name), v.to_string())),
        );
    }
    let _ = &rig.pd;
    rig.done();
    let failed: Vec<&String> = c.0.iter().filter(|(_, r)| r.is_err()).map(|(n, _)| n).collect();
    assert!(failed.is_empty(), "failed: {failed:?}");
}
