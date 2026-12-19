//! A major move's dump and restore against REAL Postgres servers: the
//! helper's own `pg move-dump 16 17` and `pg move-restore 17` carry a
//! database set up as `k2 db create` sets it up (K2's `k2.*` helpers, most
//! of them postgres's, `k2.set_principal` for the server login alone, the
//! built-ins that run SQL given as text taken from PUBLIC). The owner's
//! part of the restore stops at its first error, so one entry only a
//! superuser may run fails the whole move.
//!
//! Only the box is a stand-in: `runuser` runs the program as the current
//! user, `pg_lsclusters` names the two servers this test started, and every
//! `/var/lib/postgresql` path sits under the test's temp root.
//!
//! `#[ignore]`: it runs only where REALPG_MOVE=1 is set, with both majors'
//! binaries (`REALPG_BIN16`, `REALPG_BIN17`), as an ordinary user:
//! `bash scripts/test/db-restore-drills.sh`.

use super::*;
use std::process::{Command, Stdio};

use k2_root_proto::k2_db;
use k2_root_proto::pg_major::PG_SOCKET_DIR;

const DB: &str = "ws_jobs";
/// The two clusters' ports, in the compute job's range when it runs in one.
fn ports() -> [(u32, u16); 2] {
    [(16, super::job_port(5479)), (17, super::job_port(5480))]
}

struct Pg {
    root: PathBuf,
    sock: String,
}

impl Pg {
    fn bin(m: u32, tool: &str) -> String {
        let dir = std::env::var(format!("REALPG_BIN{m}"))
            .unwrap_or_else(|_| format!("/usr/lib/postgresql/{m}/bin"));
        format!("{dir}/{tool}")
    }
    fn data(&self, m: u32) -> String {
        self.map(&format!("/var/lib/postgresql/{m}/main"))
    }
    fn map(&self, a: &str) -> String {
        if let Some(rest) = a.strip_prefix("of=") {
            return format!("of={}", self.map(rest));
        }
        if a.starts_with("/var/lib/postgresql/") || a == "/var/lib/postgresql" {
            return under(&self.root, a).to_string_lossy().into_owned();
        }
        if a == PG_SOCKET_DIR {
            return self.sock.clone();
        }
        if let Some((m, tool)) = a
            .strip_prefix("/usr/lib/postgresql/")
            .and_then(|r| r.split_once("/bin/"))
        {
            return Self::bin(m.parse().unwrap(), tool);
        }
        a.to_string()
    }
    fn start(&self, m: u32, port: u16) {
        let o = Command::new(Self::bin(m, "initdb"))
            .args([
                "-D",
                &self.data(m),
                "-U",
                "postgres",
                "--auth-local=trust",
                "--auth-host=scram-sha-256",
                "-E",
                "UTF8",
            ])
            .output()
            .unwrap();
        assert!(
            o.status.success(),
            "initdb {m}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        let opts = format!("-p {port} -k {} -c listen_addresses=127.0.0.1", self.sock);
        let o = Command::new(Self::bin(m, "pg_ctl"))
            .args([
                "-D",
                &self.data(m),
                "-o",
                &opts,
                "-l",
                &format!("{}.log", self.data(m)),
                "-w",
                "start",
            ])
            .output()
            .unwrap();
        assert!(
            o.status.success(),
            "pg_ctl {m}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
    }
    fn sql(&self, m: u32, db: &str, sql: &str) -> String {
        let port = ports().iter().find(|p| p.0 == m).unwrap().1.to_string();
        let args: Vec<String> = [
            "-X",
            "-q",
            "-h",
            &self.sock,
            "-p",
            &port,
            "-d",
            db,
            "-v",
            "ON_ERROR_STOP=1",
            "-tA",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let o = run_real(&Self::bin(m, "psql"), &args, &[], Some(sql.as_bytes()));
        assert_eq!(
            o.status,
            0,
            "psql on {m}: {}\n{sql}",
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    }
}

impl Drop for Pg {
    fn drop(&mut self) {
        for (m, _) in ports() {
            let _ = Command::new(Self::bin(m, "pg_ctl"))
                .args(["-D", &self.data(m), "-m", "immediate", "-w", "stop"])
                .output();
        }
        let _ = std::fs::remove_dir_all(&self.sock);
    }
}

fn run_real(
    prog: &str,
    args: &[String],
    envs: &[(String, String)],
    stdin: Option<&[u8]>,
) -> ExecOut {
    use std::io::Write;
    let mut c = Command::new(prog);
    c.args(args)
        .env("PGUSER", "postgres")
        .env("LC_ALL", "C")
        .env("PSQLRC", "/dev/null");
    for (k, v) in envs {
        c.env(k, v);
    }
    c.stdin(if stdin.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    })
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    let mut ch = c.spawn().unwrap_or_else(|e| panic!("{prog}: {e}"));
    if let Some(b) = stdin {
        ch.stdin.take().unwrap().write_all(b).unwrap();
    }
    let o = ch.wait_with_output().unwrap();
    ExecOut {
        status: o.status.code().unwrap_or(1),
        stdout: o.stdout,
        stderr: o.stderr,
    }
}

/// The helper's `runuser -u postgres -- …`, run here as this user.
fn wire(t: &T, pg: &Rc<Pg>) {
    let s = pg.clone();
    t.exec.0.borrow_mut().programs_in.insert(
        RUNUSER.into(),
        Rc::new(move |a, stdin| {
            assert_eq!(&a[..3], &["-u", "postgres", "--"], "everything runs as postgres: {a:?}");
            let mut rest: Vec<String> = a[3..].to_vec();
            let mut envs = Vec::new();
            if rest[0] == ENV_BIN {
                rest.remove(0);
                while rest[0].contains('=') && !rest[0].starts_with('-') {
                    let kv = rest.remove(0);
                    let (k, v) = kv.split_once('=').unwrap();
                    envs.push((k.to_string(), s.map(v)));
                }
            }
            if rest[0] == PG_LSCLUSTERS {
                let rows: String = ports()
                    .iter()
                    .map(|(m, p)| format!("{m} main {p} online postgres /var/lib/postgresql/{m}/main /var/log/postgresql/postgresql-{m}-main.log\n"))
                    .collect();
                return out(0, &rows);
            }
            let args: Vec<String> = rest[1..].iter().map(|x| s.map(x)).collect();
            let mut o = run_real(&s.map(&rest[0]), &args, &envs, stdin);
            if rest[0].ends_with("/stat") {
                let me = String::from_utf8_lossy(&Command::new("id").arg("-un").output().unwrap().stdout).trim().to_string();
                o.stdout = String::from_utf8_lossy(&o.stdout).replace(&me, "postgres").into_bytes();
            }
            if o.status != 0 {
                eprintln!("{} exit {}: {}", rest[0], o.status, String::from_utf8_lossy(&o.stderr));
            }
            o
        }),
    );
}

/// K2's roles on one server: `k2 db create`'s attributes and memberships.
fn roles(pg: &Pg, m: u32) {
    pg.sql(
        m,
        "postgres",
        "CREATE ROLE ws_other_agent LOGIN PASSWORD 'pw' NOINHERIT;",
    );
    for r in ["migrator", "agent"] {
        pg.sql(m, "postgres", &format!("CREATE ROLE {DB}_{r} LOGIN PASSWORD 'pw' NOSUPERUSER NOCREATEDB NOCREATEROLE NOBYPASSRLS NOINHERIT;"));
    }
    pg.sql(
        m,
        "postgres",
        &format!("GRANT {DB}_agent TO {DB}_migrator;"),
    );
    pg.sql(
        m,
        "postgres",
        &format!("CREATE DATABASE {DB} OWNER {DB}_migrator;"),
    );
}

/// K2's setup in the database: the helpers with their owners and grants,
/// and the built-ins that run text as SQL taken from PUBLIC (what
/// `k2-sql`'s `seal_k2_internal_tables_sql` ends with).
fn k2_setup(pg: &Pg, m: u32) {
    let sql = [
        k2_db::PRINCIPAL_HELPERS_SQL,
        k2_db::ACTOR_HELPERS_SQL,
        k2_db::INTERNAL_TABLE_OK_SQL,
        k2_db::PLATFORM_ROLES_SQL,
        &format!("ALTER SCHEMA k2 OWNER TO {DB}_migrator;\n"),
        &format!("ALTER FUNCTION k2.skin_uid() OWNER TO {DB}_migrator;\nALTER FUNCTION k2.actor_info() OWNER TO {DB}_migrator;\nALTER FUNCTION k2.internal_table_ok() OWNER TO {DB}_migrator;\nALTER FUNCTION k2.platform_roles() OWNER TO {DB}_migrator;\n\
         CREATE OR REPLACE FUNCTION k2.of_a_newer_daemon() RETURNS int LANGUAGE sql AS 'SELECT 1';\nREVOKE EXECUTE ON FUNCTION k2.of_a_newer_daemon() FROM PUBLIC;\n\
         GRANT EXECUTE ON FUNCTION k2.of_a_newer_daemon() TO {DB}_agent;\nALTER FUNCTION k2.of_a_newer_daemon() OWNER TO {DB}_migrator;\n"),
        &k2_db::platform_readers_sql(&[format!("{DB}_agent")], &[]),
        &k2_db::server_role_grant_sql(&format!("{DB}_agent"), &[]),
        "\n",
        &k2_db::revoke_string_runners_sql(),
    ]
    .concat();
    pg.sql(m, DB, &sql);
}

#[test]
#[ignore = "needs Postgres 16 and 17 binaries (REALPG_MOVE=1, REALPG_BIN16, REALPG_BIN17)"]
fn move_real_pg() {
    assert_eq!(
        std::env::var("REALPG_MOVE").as_deref(),
        Ok("1"),
        "set REALPG_MOVE=1 to run the real-Postgres move"
    );
    let mut t = box_root();
    t.ctx.waits = true;
    t.ctx.lock_timeout_ms = 5_000;
    for (m, _) in ports() {
        bins(&t.root, m);
    }
    for b in [PG_LSCLUSTERS, PG_CREATECLUSTER, SS] {
        touch(&t.root, b);
    }
    let sock = format!("/tmp/k2mv-{}", std::process::id());
    std::fs::create_dir_all(&sock).unwrap();
    let pg = Rc::new(Pg {
        root: t.root.clone(),
        sock,
    });
    mkdirs(
        &t.root,
        &["/var/lib/postgresql/16", "/var/lib/postgresql/17"],
    );
    wire(&t, &pg);
    for (m, port) in ports() {
        pg.start(m, port);
        roles(&pg, m);
    }
    // Made before the built-ins were taken from PUBLIC: its owner may not
    // run the query any more, and the copy has to fill it all the same.
    pg.sql(
        16,
        DB,
        &format!(
            "CREATE EXTENSION dblink; CREATE EXTENSION tablefunc; SET ROLE {DB}_migrator;\n\
             CREATE MATERIALIZED VIEW public.filled AS SELECT query_to_xml('SELECT 7 AS n', true, true, '')::text AS x;"
        ),
    );
    k2_setup(&pg, 16);
    pg.sql(
        16,
        DB,
        &format!(
            "SET ROLE {DB}_migrator; CREATE EXTENSION pgcrypto; CREATE EXTENSION \"uuid-ossp\";\n\
             CREATE TABLE public.notes (id int PRIMARY KEY, owner uuid, body text);\n\
             INSERT INTO public.notes SELECT g, NULL, 'n' || g FROM generate_series(1, 30) g;\n\
             ALTER TABLE public.notes ENABLE ROW LEVEL SECURITY;\n\
             CREATE POLICY own ON public.notes USING (owner = k2.skin_uid());\n\
             CREATE TABLE public.pay (id bigserial PRIMARY KEY, n int);\n\
             ALTER DEFAULT PRIVILEGES IN SCHEMA public GRANT SELECT, INSERT ON TABLES TO {DB}_agent;\n\
             GRANT SELECT ON public.notes, public.pay TO {DB}_agent;\n\
             GRANT USAGE ON SCHEMA public TO ws_other_agent;\n\
             GRANT SELECT ON public.notes TO ws_other_agent;"
        ),
    );

    let tag = "20261218T101500Z";
    let o = t.call(&["pg", "move-dump", "16", "17", DB, tag]);
    assert_eq!(o.code, exit::OK, "move-dump: {}", o.stderr);
    let o = t.call_in(
        &["pg", "move-restore", "17", DB, tag],
        &serde_json::to_vec(&json!({"role": format!("{DB}_migrator"), "password": "pw"})).unwrap(),
    );
    assert_eq!(o.code, exit::OK, "move-restore: {}", o.stderr);

    // The move's own verify compares rows and K2's helpers, owner and
    // grants, before the daemon's setup runs on the target.
    let rows =
        "SELECT count(*) || ' ' || md5(string_agg(body, ',' ORDER BY id)) FROM public.notes;";
    assert_eq!(pg.sql(17, DB, rows), pg.sql(16, DB, rows));
    let functions = |which: &str| {
        format!(
            "SELECT p.oid::regprocedure::text || ' ' || pg_get_userbyid(p.proowner) || ' ' || \
             array_to_string(ARRAY(SELECT x::text FROM unnest(coalesce(p.proacl, acldefault('f', p.proowner))) x ORDER BY 1), ',') \
             FROM pg_proc p WHERE {which} ORDER BY 1;"
        )
    };
    // So does every grant: a workspace shared one table only still has one.
    let tables = "SELECT c.relname || ' ' || coalesce(array_to_string(ARRAY(SELECT split_part(x::text, '/', 1) FROM unnest(c.relacl) x \
                  WHERE x::text NOT LIKE 'ws_jobs_migrator=%' ORDER BY 1), ','), '') FROM pg_class c \
                  WHERE c.relnamespace = 'public'::regnamespace AND c.relkind IN ('r', 'S') ORDER BY 1;";
    let there = pg.sql(17, DB, tables);
    assert_eq!(
        there,
        pg.sql(16, DB, tables),
        "who may do what on each table"
    );
    assert!(
        there.contains("notes ws_jobs_agent=r,ws_other_agent=r")
            && there.contains("pay ws_jobs_agent=r\n"),
        "{there}"
    );
    let helpers = functions("p.pronamespace = 'k2'::regnamespace");
    assert_eq!(
        pg.sql(17, DB, &helpers),
        pg.sql(16, DB, &helpers),
        "the k2.* helpers, owner and grants"
    );
    let filled = "SELECT md5(x) FROM public.filled;";
    assert_eq!(
        pg.sql(17, DB, filled),
        pg.sql(16, DB, filled),
        "the materialized view is filled"
    );
    // Apps start on the target before the daemon's setup runs there, so the
    // restore itself has taken the built-ins from PUBLIC, and the
    // extensions' functions of the same kind.
    let names = k2_db::STRING_RUNNERS
        .iter()
        .map(|n| format!("'{n}'"))
        .collect::<Vec<_>>()
        .join(", ");
    let builtins = functions(&format!(
        "(p.pronamespace = 'pg_catalog'::regnamespace AND p.proname IN ({names})) OR p.proname ~ '^(dblink|crosstab|connectby)'"
    ));
    assert_eq!(
        pg.sql(17, DB, &builtins),
        pg.sql(16, DB, &builtins),
        "the built-ins that run text as SQL"
    );
    for role in ["migrator", "agent"] {
        let can = pg.sql(
            17,
            DB,
            &format!("SELECT count(*) FROM pg_proc p WHERE (p.proname IN ({names}) OR p.proname ~ '^(dblink|crosstab|connectby)') AND has_function_privilege('{DB}_{role}', p.oid, 'EXECUTE');"),
        );
        assert_eq!(can, "0", "the {role} runs none of them");
    }
    // The setup changes nothing the restore hasn't set.
    k2_setup(&pg, 17);
    assert_eq!(pg.sql(17, DB, &builtins), pg.sql(16, DB, &builtins));
    assert_eq!(pg.sql(17, DB, &helpers), pg.sql(16, DB, &helpers));
}
