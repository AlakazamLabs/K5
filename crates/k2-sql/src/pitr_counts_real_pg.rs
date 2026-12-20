//! Real Postgres: the restore drill end to end, with its row counts. The
//! helper's part is played by Postgres itself: `pg_basebackup`, a WAL
//! archive, and a recovery to the drill's moment on a second server.
//!
//! `#[ignore]`: it runs only where REALPG_DRILL=1 is set, with a Postgres
//! server's binaries (`REALPG_BIN`), as an ordinary user on a Linux compute
//! node. Both servers are the test's own, under `/tmp`.
//! Run: `bash scripts/test/db-restore-drills.sh restore` (Postgres 16 and 17).

use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::*;
use crate::table_counts::fixture::{lines, notes, sorted, ROWS, SELECT_COUNTS, TABLES};
use crate::test_pg::{bin, check, run, Server};

static PORT: k2_core::test_env::JobPort = k2_core::test_env::JobPort::new(5493);

struct Box1 {
    src: &'static Server,
    copy: Server,
    /// What the copy's log said before the copy went.
    copy_log: Mutex<String>,
    calls: Mutex<Vec<String>>,
}

fn pg(tool: &str, args: &[&str]) -> Result<String, String> {
    run(&format!("{}/{tool}", bin()), args, &[], None)
}

fn wait(what: &str, mut done: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(60);
    while !done() {
        assert!(Instant::now() < end, "waited 60 s for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

impl Box1 {
    fn log_of(s: &Server) -> String {
        std::fs::read_to_string(format!("{}.log", s.data())).unwrap_or_default()
    }
    fn at(&self, p: &str) -> String {
        self.src.root.join(p).to_string_lossy().into_owned()
    }
    /// The helper's psql: the client encoding it sets, its cut of a long error.
    fn psql(&self, args: &[&str], stdin: Option<&[u8]>) -> Result<String, String> {
        let on_copy = args[..2] == ["--cluster", "17-feedback_da602"];
        assert!(on_copy || args[..2] == ["--cluster", "17-feedback"], "{args:?}");
        let s = if on_copy { &self.copy } else { self.src };
        let (p, sock) = (s.port.to_string(), s.sock());
        let mut full = vec!["-X", "-h", &sock, "-p", &p, "-U", "postgres"];
        full.extend(&args[2..]);
        run(&format!("{}/psql", bin()), &full, &[("PGCLIENTENCODING", "UTF8")], stdin).map_err(|e| e.chars().take(2000).collect())
    }
    fn basebackup(&self) {
        let (p, sock, base) = (self.src.port.to_string(), self.src.sock(), self.at("base"));
        pg("pg_basebackup", &["-h", &sock, "-p", &p, "-U", "postgres", "-D", &base, "-c", "fast", "-X", "stream"]).expect("pg_basebackup");
    }
    /// The copy, recovered to `stamp` (`20251122T101501Z`).
    fn restore(&self, stamp: &str) {
        let seg = self.src.su("postgres", "SELECT pg_catalog.pg_walfile_name(pg_catalog.pg_switch_wal());").concat();
        wait("the WAL archive", || std::path::Path::new(&self.at(&format!("wal/{seg}"))).exists());
        std::fs::create_dir_all(self.copy.root.join("sock")).unwrap();
        run("cp", &["-a", &self.at("base"), &self.copy.data()], &[], None).expect("copy the base backup");
        let t = |a: usize, b: usize| &stamp[a..b];
        let conf = format!(
            "\narchive_mode = off\nrestore_command = 'cp {}/%f %p'\nrecovery_target_time = '{}-{}-{} {}:{}:{}+00'\nrecovery_target_action = 'promote'\n",
            self.at("wal"), t(0, 4), t(4, 6), t(6, 8), t(9, 11), t(11, 13), t(13, 15)
        );
        let auto = format!("{}/postgresql.auto.conf", self.copy.data());
        std::fs::write(&auto, std::fs::read_to_string(&auto).unwrap() + &conf).unwrap();
        std::fs::write(format!("{}/recovery.signal", self.copy.data()), "").unwrap();
        let opts = format!("-p {} -k {} -c listen_addresses=", self.copy.port, self.copy.sock());
        pg("pg_ctl", &["-D", &self.copy.data(), "-o", &opts, "-l", &format!("{}.log", self.copy.data()), "-w", "start"])
            .unwrap_or_else(|e| panic!("{e}\n{}", Self::log_of(&self.copy)));
        wait("the recovery", || self.copy.su("postgres", "SELECT pg_catalog.pg_is_in_recovery();") == ["f"]);
    }
    fn drop_copy(&self) -> bool {
        if !self.copy.root.exists() {
            return false;
        }
        self.copy_log.lock().unwrap().push_str(&Self::log_of(&self.copy));
        let _ = pg("pg_ctl", &["-D", &self.copy.data(), "-m", "immediate", "-w", "stop"]);
        std::fs::remove_dir_all(&self.copy.root).unwrap();
        true
    }
}

impl Drop for Box1 {
    fn drop(&mut self) {
        self.drop_copy();
    }
}

impl SystemOps for Box1 {
    fn write_file(&self, path: &str, contents: &[u8], mode: u32) -> Result<(), String> {
        self.src.write_file(path, contents, mode)
    }
    fn read_file(&self, path: &str) -> Result<Vec<u8>, String> {
        self.src.read_file(path)
    }
    fn create_dir_all(&self, path: &str) -> Result<(), String> {
        self.src.create_dir_all(path)
    }
    fn remove_path(&self, path: &str) -> Result<(), String> {
        self.src.remove_path(path)
    }
    fn path_exists(&self, path: &str) -> bool {
        self.src.path_exists(path)
    }
    fn systemctl(&self, args: &[&str]) -> Result<String, String> {
        self.src.systemctl(args)
    }
    fn systemctl_query(&self, args: &[&str]) -> String {
        self.src.systemctl_query(args)
    }
    fn run_cmd(&self, cmd: &str, args: &[&str], env: &[(&str, &str)], stdin: Option<&[u8]>) -> Result<Vec<u8>, String> {
        self.src.run_cmd(cmd, args, env, stdin)
    }
    fn sleep_ms(&self, ms: u64) {
        self.src.sleep_ms(ms)
    }
    fn helper_pgrestore(&self) -> Result<(), String> {
        Ok(())
    }
    fn run_helper(&self, args: &[&str], stdin: Option<&[u8]>) -> Result<String, String> {
        self.calls.lock().unwrap().push(args[0].to_string());
        match args[0] {
            "psql" => self.psql(&args[1..], stdin),
            "backups" => Ok(json!({"baseBackups": [{"stamp": "base", "complete": true}]}).to_string()),
            "restore-to" => {
                self.restore(args[3]);
                Ok(named_answer(args[2], self.copy.port, json!({"baseBackup": "base", "drill": true})))
            }
            "drop-drill" => Ok(json!({"dropped": self.drop_copy()}).to_string()),
            other => Err(format!("helper {other} is not part of the test")),
        }
    }
}

#[test]
#[ignore = "needs Postgres binaries (REALPG_DRILL=1, REALPG_BIN)"]
fn real_pg_the_drill_counts_every_table() {
    assert_eq!(std::env::var("REALPG_DRILL").as_deref(), Ok("1"), "set REALPG_DRILL=1 to run the real-Postgres drill");
    let _g = crate::sql_server_test_lock();
    reset();
    let (pid, _) = insert_project("pitr-real");
    let c = feedback(&pid);
    let (src, _stop) = Server::start(*PORT, "drill");
    eprintln!("server: Postgres {}", src.major());
    let copy = Server { root: format!("{}-copy", src.root.display()).into(), port: *PORT + 1 };
    let ops = Box1 { src, copy, copy_log: Mutex::default(), calls: Mutex::default() };
    let mut f: Vec<String> = Vec::new();

    std::fs::create_dir_all(ops.at("wal")).unwrap();
    src.su(
        "postgres",
        &format!("ALTER SYSTEM SET autovacuum = off;\nALTER SYSTEM SET log_statement = 'all';\nALTER SYSTEM SET archive_mode = on;\nALTER SYSTEM SET archive_command = 'cp %p {0}/%f.part && mv {0}/%f.part {0}/%f';\n", ops.at("wal")),
    );
    pg("pg_ctl", &["-D", &src.data(), "-l", &format!("{}.log", src.data()), "-m", "fast", "-w", "restart"]).expect("restart with the archive on");
    src.su("postgres", "CREATE ROLE shop_owner LOGIN;\nCREATE ROLE other LOGIN;\nCREATE DATABASE shop OWNER shop_owner;\nCREATE DATABASE raw ENCODING 'SQL_ASCII' TEMPLATE template0 LOCALE 'C';\nCREATE DATABASE kin OWNER shop_owner;");
    src.script("shop_owner", "shop", TABLES).expect("the owner's tables");
    src.su("shop", "CREATE TABLE app.theirs AS SELECT generate_series(1, 6) AS id;\nALTER TABLE app.theirs OWNER TO other;");
    src.su("raw", "CREATE TABLE bytes (t text);\nINSERT INTO bytes VALUES (E'\\xff'), ('b');");
    // A table with a child on another server, in a database whose own
    // settings are for its own sessions.
    src.su(
        "kin",
        "CREATE TABLE near (id int);\nINSERT INTO near VALUES (1), (2);\nCREATE FOREIGN DATA WRAPPER elsewhere;\nCREATE SERVER far FOREIGN DATA WRAPPER elsewhere;\n\
         CREATE FOREIGN TABLE near_far () INHERITS (near) SERVER far;\nALTER TABLE near OWNER TO shop_owner;\n\
         ALTER DATABASE kin SET client_min_messages = 'debug5';\nALTER DATABASE kin SET lock_timeout = '1ms';\nALTER DATABASE kin SET statement_timeout = '1ms';",
    );
    if src.major() >= 17 {
        src.su("postgres", "ALTER DATABASE kin SET transaction_timeout = '5ms';");
    }
    ops.basebackup();
    src.script("shop_owner", "shop", "INSERT INTO app.orders VALUES ('after the backup', 8);").expect("one more row");

    // The drill itself.
    let v = drill(&ops, &c, None).expect("the drill");
    check("the drill is good", v["ok"] == true && v["markers"] == json!({"before": true, "after": false}) && v["dropped"] == true, &v, &mut f);
    let dbs: Vec<_> = v["databases"].as_array().expect("databases").iter().map(|d| (d["database"].clone(), d["tables"].clone(), d["rows"].clone(), d["rowsMatch"].clone())).collect();
    // The fixture's 17 tables with 44 rows, the row after the backup, and `theirs` with 6.
    let want = [(json!("kin"), json!(1), json!(2), json!(true)), (json!("raw"), json!(1), json!(2), json!(true)), (json!("shop"), json!(18), json!(51), json!(true))];
    check("its numbers", dbs == want, &dbs, &mut f);

    // Table by table, and the same numbers a SELECT gives.
    let shop = table_counts(&ops, &c, "shop").expect("the counts");
    let rows = ROWS.map(|(t, n)| (t, if t == "app.orders" { n + 1 } else { n }));
    for (t, n) in rows.into_iter().chain([("app.theirs", 6)]) {
        check(t, shop.contains(&(t.to_string(), n)), &shop, &mut f);
    }
    let logs = (notes(&Box1::log_of(src)), notes(&ops.copy_log.lock().unwrap()));
    check("every note is a t", logs.0 .0 > 0 && logs.0 .1 + logs.1 .1 == 0, logs, &mut f);
    check("the shortest column is read", Box1::log_of(src).contains("COPY app.tags (tag) TO"), "no such line", &mut f);
    let (ours, select) = (lines(&shop), sorted(&src.su("shop", SELECT_COUNTS).join("\n")));
    check("the same as a SELECT from each", ours == select, (&ours, &select), &mut f);

    // A table that is changed after it was listed and before its turn comes.
    k2_core::db::shared().lock().execute("DELETE FROM pg_cluster_pitr", []).unwrap();
    src.su("postgres", "ALTER DATABASE shop SET client_min_messages = 'debug5';");
    src.script("shop_owner", "shop", "CREATE TABLE app.a_first (id int);").expect("a table that is counted first");
    for (before, change, names) in [
        ("CREATE TABLE app.b_later (id int);", "DROP TABLE app.b_later;\nCREATE VIEW app.b_later AS SELECT app.note(v) AS id FROM generate_series(1, 3) v;", "b_later"),
        ("DROP VIEW app.b_later;\nCREATE TABLE app.b_later (id int);", "DROP TABLE app.b_later;", "b_later"),
        ("CREATE TABLE app.b_later (id int);", "ALTER TABLE app.b_later RENAME COLUMN id TO nr;", "b_later"),
        ("DROP TABLE app.b_later;\nCREATE TABLE app.b_later (id int);", "ALTER TABLE app.b_later DROP COLUMN id;\nALTER TABLE app.b_later ADD COLUMN id int GENERATED ALWAYS AS (1) STORED;", "\"id\""),
    ] {
        src.script("shop_owner", "shop", before).expect("the later table");
        ops.calls.lock().unwrap().clear();
        let quiet = notes(&Box1::log_of(src)).1;
        let swap = std::thread::spawn(move || {
            src.script(
                "shop_owner",
                "shop",
                &format!(
                    "BEGIN;\nLOCK TABLE app.a_first IN ACCESS EXCLUSIVE MODE;\n\
                     DO $$ BEGIN FOR i IN 1..1200 LOOP \
                       IF EXISTS (SELECT 1 FROM pg_catalog.pg_locks WHERE relation = 'app.a_first'::regclass AND NOT granted) THEN RETURN; END IF; \
                       PERFORM pg_catalog.pg_sleep(0.05); END LOOP; RAISE EXCEPTION 'nobody asked for the table'; END $$;\n\
                     {change}\nCOMMIT;"
                ),
            )
        });
        wait("the lock", || {
            src.su("shop", "SELECT count(*) FROM pg_catalog.pg_locks WHERE relation = 'app.a_first'::regclass AND mode = 'AccessExclusiveLock' AND granted;") == ["1"]
        });
        let got = drill(&ops, &c, None);
        swap.join().unwrap().expect("the change");
        let said = got.as_ref().err().map(|e| (e.code(), e.hint())).unwrap_or_default();
        check(change, said.0 == "cluster_refused" && said.1.contains(names) && said.1.contains("database shop"), &said, &mut f);
        let after = notes(&Box1::log_of(src)).1;
        check("nothing new is noted", after == quiet, (quiet, after), &mut f);
        let calls = ops.calls.lock().unwrap().clone();
        check("nothing was restored", !calls.iter().any(|x| x == "restore-to"), &calls, &mut f);
        let left = src.su("postgres", "SELECT count(*) FROM pg_catalog.pg_namespace WHERE nspname = 'k2_restore_drill';");
        check("no marker stays", left == ["0"], &left, &mut f);
    }

    assert!(f.is_empty(), "{} check(s) failed:\n{}", f.len(), f.join("\n"));
}
