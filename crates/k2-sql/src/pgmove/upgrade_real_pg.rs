//! Real Postgres: `db upgrade` from 16 to 17, by copy, through the machine's
//! own steps ([`run_move`]). The root helper's part is played here with the
//! same tools; K2's records are the fakes' ([`FakeEnv`]).
//!
//! `#[ignore]`: it runs only where REALPG_UPGRADE=1 is set, with both
//! majors' binaries (`REALPG_BIN16`, `REALPG_BIN17`), as an ordinary user on
//! a Linux compute node. Both servers are the test's own, under `/tmp`.
//! Run: `bash scripts/test/db-restore-drills.sh move` (with the helper's).

use std::path::PathBuf;

use k2_root_proto::pg_dual as pd;

use super::*;
use crate::pgmove::helper_ops::script;
use crate::table_counts::fixture::{lines, notes, sorted, ROWS, SELECT_COUNTS, TABLES};
use crate::test_pg::{check, run};

pub(super) const DB: &str = "ws_jobs";
pub(super) const OWNER: &str = "ws_jobs_migrator";

pub(super) struct Pg {
    bin: String,
    root: PathBuf,
    port: u16,
}

impl Pg {
    fn start(major: Major, port: u16, tag: &str) -> Pg {
        let var = format!("REALPG_BIN{major}");
        let bin = std::env::var(&var).unwrap_or_else(|_| format!("/usr/lib/postgresql/{major}/bin"));
        assert!(std::path::Path::new(&format!("{bin}/initdb")).exists(), "{bin}/initdb: install Postgres {major} ({var})");
        let root = PathBuf::from(format!("/tmp/k2up{major}{tag}-{}", &uuid::Uuid::new_v4().to_string()[..8]));
        std::fs::create_dir_all(root.join("sock")).unwrap();
        let s = Pg { bin, root, port };
        s.tool("initdb", &["-D", &s.at("data"), "-U", "postgres", "--auth-local=trust", "--auth-host=scram-sha-256", "-E", "UTF8"], &[], None).expect("initdb");
        let conf = s.at("data/postgresql.conf");
        let own = format!(
            "\nport = {port}\nunix_socket_directories = '{}'\nlisten_addresses = '127.0.0.1'\npassword_encryption = 'scram-sha-256'\nwal_level = logical\nautovacuum = off\nlog_line_prefix = '%b '\nlog_error_verbosity = verbose\n",
            s.at("sock")
        );
        std::fs::write(&conf, std::fs::read_to_string(&conf).unwrap() + &own).unwrap();
        s.up();
        s
    }
    pub(super) fn up(&self) {
        self.tool("pg_ctl", &["-D", &self.at("data"), "-l", &self.at("log"), "-w", "start"], &[], None).expect("pg_ctl start");
    }
    pub(super) fn down(&self) {
        self.tool("pg_ctl", &["-D", &self.at("data"), "-m", "fast", "-w", "stop"], &[], None).expect("pg_ctl stop");
    }
    fn at(&self, p: &str) -> String {
        self.root.join(p).to_string_lossy().into_owned()
    }
    fn tool(&self, tool: &str, args: &[&str], env: &[(&str, &str)], stdin: Option<&[u8]>) -> Result<String, String> {
        run(&format!("{}/{tool}", self.bin), args, env, stdin)
    }
    /// The helper's psql as postgres: its options, its cut of a long error.
    pub(super) fn su(&self, db: &str, sql: &str) -> Result<String, String> {
        let opts = k2_root_proto::pg_major::SAFE_PGOPTIONS.trim_start_matches("PGOPTIONS=");
        let (p, sock) = (self.port.to_string(), self.at("sock"));
        self.tool(
            "psql",
            &["-X", "-h", &sock, "-p", &p, "-U", "postgres", "-d", db, "-v", "ON_ERROR_STOP=1", "-tA"],
            &[("PGOPTIONS", opts), ("PGCLIENTENCODING", "UTF8")],
            Some(sql.as_bytes()),
        )
        .map_err(|e| e.chars().take(2000).collect())
    }
    /// A role's own login over TCP with its password.
    pub(super) fn login(&self, role: &str, pw: &str, db: &str, sql: &str) -> Result<String, String> {
        let p = self.port.to_string();
        self.tool("psql", &["-X", "-q", "-w", "-h", "127.0.0.1", "-p", &p, "-U", role, "-d", db, "-v", "ON_ERROR_STOP=1", "-tA"], &[("PGPASSWORD", pw)], Some(sql.as_bytes()))
    }
    pub(super) fn log(&self) -> String {
        std::fs::read_to_string(self.at("log")).unwrap_or_default()
    }
}

impl Drop for Pg {
    fn drop(&mut self) {
        let _ = self.tool("pg_ctl", &["-D", &self.at("data"), "-m", "immediate", "-w", "stop"], &[], None);
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

pub(super) struct Two {
    pub(super) old: Pg,
    pub(super) new: Pg,
}

impl Two {
    fn start(port: u16, tag: &str) -> Two {
        let job = k2_core::test_env::job_port;
        Two { old: Pg::start(16, job(port), tag), new: Pg::start(17, job(port + 1), tag) }
    }
    pub(super) fn on(&self, m: Major) -> &Pg {
        match m {
            16 => &self.old,
            17 => &self.new,
            other => panic!("no Postgres {other} here"),
        }
    }
    fn file(&self, db: &str, tag: &str) -> String {
        self.new.at(&format!("{db}-{tag}.dump"))
    }
    pub(super) fn dump_as(&self, db: &str, tag: &str, more: &[&str]) -> Result<u64, String> {
        let (p, sock, file) = (self.old.port.to_string(), self.old.at("sock"), self.file(db, tag));
        let mut args = vec!["-Fc", "--no-subscriptions", "--no-publications", "-h", &sock, "-p", &p, "-U", "postgres", "-f", &file, "-d", db];
        args.extend(more);
        let opts = k2_root_proto::pg_major::SAFE_PGOPTIONS.trim_start_matches("PGOPTIONS=");
        self.new.tool("pg_dump", &args, &[("PGOPTIONS", opts)], None)?;
        std::fs::metadata(&file).map(|m| m.len()).map_err(|e| e.to_string())
    }
    /// As the helper does: every object and row as the owner, FORCE off
    /// while it loads. Answers the tables that had FORCE.
    pub(super) fn restore_as_owner(&self, db: &str, tag: &str, role: &str, password: &str, keep_force_off: bool) -> Result<Vec<u32>, String> {
        let (p, file) = (self.new.port.to_string(), self.file(db, tag));
        let section = |s: &str| {
            let s = format!("--section={s}");
            self.new.tool("pg_restore", &[&s, "--exit-on-error", "-h", "127.0.0.1", "-p", &p, "-U", role, "-d", db, &file], &[("PGPASSWORD", password)], None)
        };
        section("pre-data")?;
        let forced: Vec<u32> = self
            .new
            .su(db, "SELECT oid FROM pg_catalog.pg_class WHERE relforcerowsecurity ORDER BY oid;")?
            .lines()
            .map(|l| l.parse().expect("an oid"))
            .collect();
        for o in &forced {
            self.new.su(db, &format!("DO $$ BEGIN EXECUTE pg_catalog.format('ALTER TABLE %s NO FORCE ROW LEVEL SECURITY', {o}::regclass); END $$;"))?;
        }
        section("data")?;
        section("post-data")?;
        if !keep_force_off && !forced.is_empty() {
            self.new.su(db, &pd::force_rls_sql(&forced))?;
        }
        Ok(forced)
    }
}

impl ClusterOps for Two {
    fn clusters(&self) -> Result<Vec<ClusterRow>, String> {
        Ok(vec![row(16, self.old.port, true), row(17, self.new.port, true)])
    }
    fn installed(&self) -> Result<Vec<Major>, String> {
        Ok(vec![16, 17])
    }
    fn band_listening(&self) -> Result<Vec<u16>, String> {
        Ok(vec![])
    }
    fn add_major(&self, _m: Major) -> Result<(), String> {
        Ok(())
    }
    fn ensure_cluster(&self, _m: Major, _port: u16) -> Result<(), String> {
        Ok(())
    }
    fn sql(&self, m: Major, db: &str, sql: &str) -> Result<String, String> {
        self.on(m).su(db, &script(db, sql))
    }
    fn copy_roles(&self, _from: Major, _to: Major, roles: &[String], dry_run: bool) -> Result<Value, String> {
        let (mut made, mut same) = (Vec::new(), Vec::new());
        for r in roles {
            if self.new.su("postgres", &format!("SELECT count(*) FROM pg_catalog.pg_roles WHERE rolname = '{r}';"))? == "1" {
                same.push(r);
                continue;
            }
            if !dry_run {
                let make = self.old.su("postgres", &format!("SELECT pg_catalog.format('CREATE ROLE %I LOGIN PASSWORD %L;', rolname, rolpassword) FROM pg_catalog.pg_authid WHERE rolname = '{r}';"))?;
                self.new.su("postgres", &make)?;
            }
            made.push(r);
        }
        Ok(if dry_run { json!({"wouldCreate": made, "same": same}) } else { json!({"created": made, "same": same}) })
    }
    fn allow_conn(&self, m: Major, db: &str, mode: ConnMode) -> Result<(), String> {
        let end = format!("SELECT count(pg_catalog.pg_terminate_backend(pid)) FROM pg_catalog.pg_stat_activity WHERE datname = '{db}' AND pid <> pg_catalog.pg_backend_pid();");
        let sql = match mode {
            ConnMode::On => format!("ALTER DATABASE \"{db}\" ALLOW_CONNECTIONS true;\nALTER DATABASE \"{db}\" CONNECTION LIMIT -1;"),
            ConnMode::Quiesce => format!("ALTER DATABASE \"{db}\" CONNECTION LIMIT 0;\n{end}"),
            ConnMode::Off => format!("ALTER DATABASE \"{db}\" ALLOW_CONNECTIONS false;\n{end}"),
            ConnMode::QuiesceRepl => pd::quiesce_repl_sql(db),
        };
        self.on(m).su("postgres", &sql).map(|_| ())
    }
    fn dump(&self, _from: Major, _to: Major, db: &str, tag: &str) -> Result<u64, String> {
        self.dump_as(db, tag, &[])
    }
    fn restore(&self, _to: Major, db: &str, tag: &str, role: &str, password: &str) -> Result<(), String> {
        self.restore_as_owner(db, tag, role, password, false).map(|_| ())
    }
    fn drop_db(&self, m: Major, db: &str) -> Result<bool, String> {
        self.on(m).su("postgres", &format!("DROP DATABASE IF EXISTS \"{db}\" WITH (FORCE);")).map(|_| true)
    }
    fn remove_dump(&self, db: &str, tag: &str) -> Result<(), String> {
        std::fs::remove_file(self.file(db, tag)).map_err(|e| e.to_string())
    }
    fn free_bytes(&self) -> Result<u64, String> {
        Ok(1 << 40)
    }
    fn extension_available(&self, _m: Major, _ext: &str) -> Option<bool> {
        Some(true)
    }
    fn login(&self, m: Major, _port: u16, db: &str, role: &str, password: &str) -> Result<(), String> {
        self.on(m).login(role, password, db, "SELECT 1;").map(|_| ())
    }
}

/// Both servers, and the fixture's database on 16 with its two logins (the
/// passwords [`FakeEnv`] has on record).
pub(super) fn jobs(port: u16, tag: &str) -> (Two, FakeEnv) {
    assert_eq!(std::env::var("REALPG_UPGRADE").as_deref(), Ok("1"), "set REALPG_UPGRADE=1 to run the real-Postgres upgrade");
    let two = Two::start(port, tag);
    two.old
        .su("postgres", &format!("CREATE ROLE {OWNER} LOGIN PASSWORD 'pw-m';\nCREATE ROLE ws_jobs_agent LOGIN PASSWORD 'pw-a';\nCREATE DATABASE {DB} OWNER {OWNER};"))
        .expect("the roles and the database");
    two.old.login(OWNER, "pw-m", DB, TABLES).expect("the owner's tables");
    let env = FakeEnv::new();
    env.0.borrow_mut().waits = true;
    (two, env)
}

pub(super) fn now() -> MoveOpts {
    MoveOpts { now: true, ..opts() }
}

/// The new copy has every row, and the counter's numbers are a `SELECT`'s.
pub(super) fn moved_whole(two: &Two, rows: &[(&str, i64)], f: &mut Vec<String>) {
    let logs = (notes(&two.old.log()), notes(&two.new.log()));
    let others: Vec<String> = [two.old.log(), two.new.log()].iter().flat_map(|l| l.lines().filter(|l| l.contains("noted f")).map(str::to_string).collect::<Vec<_>>()).collect();
    check("both wrote notes, every one a t", logs.0 .0 > 0 && logs.1 .0 > 0 && others.is_empty(), (logs, &others), f);
    let got = row_counts(two, 17, DB).expect("the new copy's counts");
    let want: Value = Value::Object(rows.iter().map(|(t, n)| (t.to_string(), (*n).into())).collect());
    check("every table with its rows", got == want, &got, f);
    let ours = lines(&got.as_object().expect("an object").iter().map(|(t, n)| (t.clone(), n.as_i64().expect("a number"))).collect::<Vec<_>>());
    let select = sorted(&two.new.su(DB, &script(DB, SELECT_COUNTS)).expect("a SELECT from each"));
    check("the same as a SELECT from each", ours == select, (&ours, &select), f);
}

#[test]
#[ignore = "needs Postgres 16 and 17 binaries (REALPG_UPGRADE=1, REALPG_BIN16, REALPG_BIN17)"]
fn real_pg_an_upgrade_by_copy() {
    let (two, env) = jobs(5495, "copy");
    let mut f: Vec<String> = Vec::new();
    // The database's own settings are for its own sessions.
    two.old
        .su(
            "postgres",
            &format!("ALTER DATABASE {DB} SET client_min_messages = 'debug5';\nALTER DATABASE {DB} SET lock_timeout = '1ms';\nALTER DATABASE {DB} SET default_transaction_read_only = on;\nALTER DATABASE {DB} SET statement_timeout = '2ms';"),
        )
        .expect("the database's settings");
    let p = run_move(&two, &env, DB, &now()).expect("the upgrade");
    let only_settings = p.warnings.iter().all(|w| w.contains("SET for this database"));
    check("it succeeds", p.state == MoveState::Succeeded && p.diff.is_empty() && only_settings, (&p.state, &p.last_error, &p.diff, &p.warnings), &mut f);
    if p.state == MoveState::Succeeded {
        moved_whole(&two, &ROWS, &mut f);
        // As they are on record: this drill's own sessions start with the
        // server's limits, whatever the database has.
        let own = format!("SELECT cfg FROM pg_db_role_setting s, unnest(s.setconfig) cfg WHERE s.setdatabase = (SELECT oid FROM pg_database WHERE datname = '{DB}') AND s.setrole = 0 ORDER BY 1;");
        let (had, kept) = (two.old.su("postgres", &own), two.new.su("postgres", &own));
        check("the settings came along", kept == had && kept.as_ref().is_ok_and(|k| k.lines().count() == 4 && k.lines().any(|l| l == "statement_timeout=2ms")), (&had, &kept), &mut f);
    }
    assert!(f.is_empty(), "{} check(s) failed:\n{}", f.len(), f.join("\n"));
}
