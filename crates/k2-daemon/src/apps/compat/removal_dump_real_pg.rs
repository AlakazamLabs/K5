//! `--remove-unknown` on real Postgres: nobody is deleted unless a dump was
//! made, whole and readable. And what it takes for a database of some GB
//! ([`real_pg_removal_dump_measured`], REALPG_DUMP_GB).

use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::Instant;

use super::*;

/// An App in use with someone in its `auth.users` the store doesn't know.
fn in_use(srv: &'static Server, home: &Path, id: &'static str) -> App {
    {
        let h = k2_core::db::shared();
        let conn = h.lock();
        for t in ["sql_grants", "sql_server", "sql_clusters", "sql_databases", "app_compat", "app_identity_issuers"] {
            conn.execute(&format!("DELETE FROM {t}"), []).unwrap();
        }
        conn.execute("INSERT INTO sql_server (id, status, installed_major, listen, updated_at) VALUES (1, 'running', ?1, 'localhost', 1)", [srv.major() as i64]).unwrap();
    }
    let a = App::new(srv, home, id);
    a.with_people(&PEOPLE);
    a.import(&PEOPLE);
    a.call(ON, json!({ "db": a.db })).expect("on");
    a.person_in_postgres(STRANGER);
    a
}

fn dumps(a: &App, home: &Path) -> PathBuf {
    let dir = k2_core::workspace_dot_dir(home.join(&a.ws)).join("db/dumps");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn files(dir: &Path) -> Vec<String> {
    let mut f: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    f.sort();
    f
}

#[test]
#[ignore = "runs only with REALPG_COMPAT=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_nobody_is_removed_without_a_whole_dump() {
    assert_eq!(std::env::var("REALPG_COMPAT").as_deref(), Ok("1"), "REALPG_COMPAT=1 marks the throwaway job");
    let (srv, _stop) = Server::start(5469, "rmd");
    let home = crate::test_support::TempHome::new();
    let _g = crate::sql::sql_server_test_lock();
    k2_core::db::init_for_tests();
    crate::vault::ensure_test_vault();
    let mut fails = Vec::new();
    let a = in_use(srv, home.path(), "rmd-a");
    a.mig("CREATE TABLE public.noise AS SELECT i, md5(i::text) || md5((i * 7)::text) AS t FROM generate_series(1, 60000) i;");
    let dir = dumps(&a, home.path());
    let remove = || a.call(SYNC_USERS, json!({ "removeUnknown": "1" }));
    let before = a.rows();
    let kept = |r: &Result<J, String>, why: &str| r.as_ref().err().is_some_and(|e| e.contains("nobody was deleted") && e.contains(why)) && a.has(STRANGER) && a.rows() == before;

    // ── the disk gets full while pg_dump writes: every write is refused ──
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let names: Vec<PathBuf> = (now..now + 120).map(|t| dir.join(format!("{t}-before-removal.dump"))).collect();
    names.iter().for_each(|n| symlink("/dev/full", n).unwrap());
    let r = remove();
    check("the disk full during the dump: nobody is deleted, and it says why", kept(&r, "No space left"), (&r, a.rows()), &mut fails);
    check("and what was written is gone", files(&dir).len() == 119, files(&dir).len(), &mut fails);
    names.iter().for_each(|n| _ = std::fs::remove_file(n));

    // ── too little space to begin with ──
    {
        use k2_core::disk_guard::{fake, Mode, RawStat};
        let _disk = fake::install(home.path(), "9:9", "/fake", RawStat::sized(100 << 30, 1 << 20), Some(Mode::On));
        let r = remove();
        check("too little space: refused before a dump begins", kept(&r, "free") && files(&dir).is_empty(), (&r, files(&dir)), &mut fails);
    }

    // ── a pg_dump that says all is well and leaves half a file ──
    {
        let (real, fake) = (crate::test_pg::bin(), home.path().join("bin"));
        std::fs::create_dir_all(&fake).unwrap();
        for e in std::fs::read_dir(&real).unwrap() {
            let name = e.unwrap().file_name();
            if name != "pg_dump" {
                symlink(Path::new(&real).join(&name), fake.join(&name)).unwrap();
            }
        }
        let script = format!("#!/bin/bash\n{real}/pg_dump \"$@\" || exit $?\nf=\"${{@: -1}}\"\ntruncate -s $(( $(stat -c %s \"$f\") / 2 )) \"$f\"\n");
        std::fs::write(fake.join("pg_dump"), script).unwrap();
        std::fs::set_permissions(fake.join("pg_dump"), std::fs::Permissions::from_mode(0o755)).unwrap();
        std::env::set_var("REALPG_BIN", &fake);
        let r = remove();
        std::env::set_var("REALPG_BIN", &real);
        check("half a dump: nobody is deleted, and the half is gone", kept(&r, "can't be read back") && files(&dir).is_empty(), (&r, files(&dir)), &mut fails);
    }

    // ── a whole one ──
    let r = remove();
    check("with a whole dump the person is removed", r.as_ref().is_ok_and(|v| v["users"]["deleted"] == 1) && !a.has(STRANGER), (&r, a.rows()), &mut fails);
    let dump = home.path().join(&a.ws).join(r.as_ref().ok().and_then(|v| v["dump"].as_str()).unwrap_or("none"));
    check("and is in it", a.people_in(&dump).is_ok_and(|s| s.contains(STRANGER)), &dump, &mut fails);

    // ── what the read-back notices ──
    let whole = std::fs::read(&dump).expect("the dump");
    let reads = |bytes: &[u8]| {
        let p = home.path().join("damaged.dump");
        std::fs::write(&p, bytes).unwrap();
        crate::sql::routes::with_test_ops(srv, || crate::sql::ops::dump_reads_back(srv, &a.db, &p)).map_err(|e| e.hint().to_string())
    };
    check("the whole file reads back", reads(&whole).is_ok(), reads(&whole), &mut fails);
    for (what, len) in [("half of it", whole.len() / 2), ("all but the last byte", whole.len() - 1), ("nothing", 0)] {
        let r = reads(&whole[..len]);
        check(&format!("{what} doesn't"), r.is_err(), &r, &mut fails);
    }
    let mut damaged = whole.clone();
    let at = damaged.len() * 3 / 4;
    damaged[at] ^= 0xff;
    let r = reads(&damaged);
    check("nor one with a damaged byte among the rows", r.is_err(), &r, &mut fails);
    assert!(fails.is_empty(), "{} check(s) failed:\n{}", fails.len(), fails.join("\n"));
}

/// Not a limit, a measurement: `REALPG_DUMP_GB` GB of rows that refer to
/// `auth.users`, with no index on that column (the slow case).
#[test]
#[ignore = "runs only with REALPG_DUMP_GB and Postgres binaries (a Linux compute job on an idle node)"]
fn real_pg_removal_dump_measured() {
    let gb: u64 = std::env::var("REALPG_DUMP_GB").expect("REALPG_DUMP_GB: how many GB to fill").parse().expect("a number of GB");
    let (srv, _stop) = Server::start(5470, "rmg");
    // The unpacked server packages of a compute job have no LLVM library, and
    // a statement dear enough for JIT then fails to start.
    srv.su("postgres", "ALTER SYSTEM SET jit = off; SELECT pg_reload_conf();");
    let home = crate::test_support::TempHome::new();
    let _g = crate::sql::sql_server_test_lock();
    k2_core::db::init_for_tests();
    crate::vault::ensure_test_vault();
    let a = in_use(srv, home.path(), "rmg-a");
    let others = ["eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee", "ffffffff-ffff-4fff-8fff-ffffffffffff"];
    others.iter().for_each(|p| a.person_in_postgres(p));
    let size = || srv.su(&a.db, "SELECT pg_database_size(current_database());")[0].parse::<u64>().expect("a size");
    a.mig("SET jit = off; CREATE TABLE public.events (id bigint, user_id uuid REFERENCES auth.users(id) ON DELETE CASCADE, body text);");
    let mut n = 0u64;
    while size() < gb << 30 {
        a.mig(&format!(
            "SET jit = off; INSERT INTO public.events SELECT i, (ARRAY['{}', '{}', '{}', '{STRANGER}']::uuid[])[1 + i % 4], \
             (SELECT string_agg(md5((i * 16 + k)::text), ' ') FROM generate_series(1, 16) k) FROM generate_series({n}, {}) i;",
            PEOPLE[0],
            PEOPLE[1],
            PEOPLE[2],
            n + 499_999
        ));
        n += 500_000;
    }
    a.mig("VACUUM ANALYZE public.events;");
    srv.su("postgres", "CHECKPOINT;");
    let mb = |b: u64| b / (1 << 20);
    eprintln!("MEASURED database {} MB, {n} rows refer to auth.users", mb(size()));

    let ws = home.path().join(&a.ws);
    let secrets = FileSecretStore::default();
    let t = Instant::now();
    let d = crate::sql::routes::with_test_ops(srv, || crate::sql::ops::dump_file(srv, &secrets, &a.ws, Some(&a.db), &ws.to_string_lossy(), None)).expect("a dump");
    let took = t.elapsed();
    let dump = ws.join(d["path"].as_str().unwrap());
    eprintln!("MEASURED pg_dump {:.1} s, {} MB on disk", took.as_secs_f64(), mb(std::fs::metadata(&dump).unwrap().len()));
    let t = Instant::now();
    crate::sql::routes::with_test_ops(srv, || crate::sql::ops::dump_reads_back(srv, &a.db, &dump)).expect("reads back");
    eprintln!("MEASURED read back {:.1} s", t.elapsed().as_secs_f64());

    let t = Instant::now();
    let r = a.call(SYNC_USERS, json!({ "removeUnknown": "3" }));
    eprintln!("MEASURED --remove-unknown 3, all of it {:.1} s: {r:?}", t.elapsed().as_secs_f64());
    assert!(r.is_ok_and(|v| v["users"]["deleted"] == 3) && !a.has(STRANGER), "the three are removed");
}
