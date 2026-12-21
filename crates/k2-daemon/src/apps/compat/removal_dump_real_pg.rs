//! `--remove-unknown` on real Postgres: nobody is deleted unless a dump was
//! made, whole and readable. And what it takes for a database of some GB
//! ([`real_pg_removal_dump_measured`], REALPG_DUMP_GB).

use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::Instant;

use super::*;

/// An App in use with someone in its `auth.users` the store doesn't know.
pub(super) fn in_use(srv: &'static Server, home: &Path, id: &'static str) -> App {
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

pub(super) fn dumps(a: &App, home: &Path) -> PathBuf {
    let dir = k2_core::workspace_dot_dir(home.join(&a.ws)).join("db/dumps");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

pub(super) fn files(dir: &Path) -> Vec<String> {
    let mut f: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    f.sort();
    f
}

/// `then`, with `script` in place of pg_dump (`$REAL`: the real ones' folder).
/// The dump goes to its stdout.
fn with_pg_dump<T>(home: &Path, script: &str, then: impl FnOnce() -> T) -> T {
    let (real, fake) = (crate::test_pg::bin(), home.join(format!("bin-{}", uuid::Uuid::new_v4())));
    std::fs::create_dir_all(&fake).unwrap();
    for e in std::fs::read_dir(&real).unwrap() {
        let name = e.unwrap().file_name();
        if name != "pg_dump" {
            symlink(Path::new(&real).join(&name), fake.join(&name)).unwrap();
        }
    }
    std::fs::write(fake.join("pg_dump"), format!("#!/bin/bash\nREAL='{real}'\n{script}\n")).unwrap();
    std::fs::set_permissions(fake.join("pg_dump"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let _bin = k2_core::test_env::EnvVar::set("REALPG_BIN", &fake);
    then()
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
    let r = with_pg_dump(home.path(), "exec \"$REAL/pg_dump\" \"$@\" > /dev/full", remove);
    check("the disk full during the dump: nobody is deleted, and it says why", kept(&r, "No space left"), (&r, a.rows()), &mut fails);
    check("and nothing of it is left", files(&dir).is_empty(), files(&dir), &mut fails);

    // ── too little space to begin with ──
    {
        use k2_core::disk_guard::{fake, Mode, RawStat};
        let _disk = fake::install(home.path(), "9:9", "/fake", RawStat::sized(100 << 30, 1 << 20), Some(Mode::On));
        let r = remove();
        check("too little space: refused before a dump begins", kept(&r, "free") && files(&dir).is_empty(), (&r, files(&dir)), &mut fails);
    }

    // ── a pg_dump that says all is well and leaves half a file ──
    let r = with_pg_dump(home.path(), "f=$(mktemp) || exit 9; \"$REAL/pg_dump\" \"$@\" > \"$f\" || exit 9; head -c $(( $(stat -c %s \"$f\") / 2 )) \"$f\"; rm \"$f\"", remove);
    check("half a dump: nobody is deleted, and the half is gone", kept(&r, "can't be read back") && files(&dir).is_empty(), (&r, files(&dir)), &mut fails);

    // ── a whole one ──
    let r = remove();
    check("with a whole dump the person is removed", r.as_ref().is_ok_and(|v| v["users"]["deleted"] == 1) && !a.has(STRANGER), (&r, a.rows()), &mut fails);
    let dump = home.path().join(&a.ws).join(r.as_ref().ok().and_then(|v| v["dump"].as_str()).unwrap_or("none"));
    check("and is in it", a.people_in(&dump).is_ok_and(|s| s.contains(STRANGER)), &dump, &mut fails);
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    check("only this user may read it", mode(&dump) == 0o600, format!("{:o}", mode(&dump)), &mut fails);
    let by_hand: Vec<PathBuf> = (0..3)
        .map(|_| {
            let d = crate::sql::routes::with_test_ops(srv, || crate::sql::ops::dump(srv, &FileSecretStore::default(), &a.ws, &home.path().join(&a.ws).to_string_lossy(), None)).expect("db dump").0;
            home.path().join(&a.ws).join(d["path"].as_str().expect("its path"))
        })
        .collect();
    let names: std::collections::BTreeSet<_> = by_hand.iter().collect();
    check("so it is for every db dump, and three in a moment are three files", names.len() == 3 && by_hand.iter().all(|p| mode(p) == 0o600), &by_hand, &mut fails);
    // An agent in the sandbox runs as a user of its own and has to read the
    // dump it asked for; nothing changes for the other workspaces.
    let ws = home.path().join(&a.ws).to_string_lossy().into_owned();
    let dump_mode = || {
        let d = crate::sql::routes::with_test_ops(srv, || crate::sql::ops::dump(srv, &FileSecretStore::default(), &a.ws, &ws, None)).expect("db dump").0;
        mode(&Path::new(&ws).join(d["path"].as_str().expect("its path")))
    };
    for (folder, wanted) in [("/some/other/workspace", 0o600), (ws.as_str(), 0o644)] {
        crate::sql::SANDBOXED_FOLDERS.lock().unwrap().push(folder.to_string());
        let m = dump_mode();
        crate::sql::SANDBOXED_FOLDERS.lock().unwrap().clear();
        check(&format!("a sandboxed agent in {folder}: {wanted:o}"), m == wanted, format!("{m:o}"), &mut fails);
    }
    check("and with it gone, 600 again", dump_mode() == 0o600, "", &mut fails);

    let said = r.as_ref().map(|v| v["note"].as_str().unwrap_or("").to_string()).unwrap_or_default();
    let path = r.as_ref().ok().and_then(|v| v["dump"].as_str()).unwrap_or("none").to_string();
    check("the answer says where it is, how big, and the way back", said.contains(&format!("db restore {path} --db {}", a.db)) && said.contains("iB)") && r.as_ref().is_ok_and(|v| v["dumpBytes"].as_u64() > Some(1000)), &said, &mut fails);

    // ── the way back works ──
    let ws = home.path().join(&a.ws);
    let back = crate::sql::routes::with_test_ops(srv, || crate::sql::ops::restore_db(srv, &FileSecretStore::default(), &a.ws, Some(&a.db), &ws.to_string_lossy(), &path));
    check("the restore the answer names brings them back, with what referred to them", back.is_ok() && a.has(STRANGER) && a.rows() == before, (&back.map_err(|e| e.hint().to_string()), a.rows(), &before), &mut fails);
    a.round();
    check("and a sync leaves them", a.has(STRANGER) && a.rows() == before, a.rows(), &mut fails);

    // ── all of them or nobody ──
    let other = "eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee";
    a.person_in_postgres(other);
    let both = a.rows();
    a.mig(&format!(
        "CREATE FUNCTION public.keep() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF OLD.user_id = '{other}' THEN RAISE EXCEPTION 'kept by the App'; END IF; RETURN OLD; END $$;\n\
         CREATE TRIGGER keep BEFORE DELETE ON public.memberships FOR EACH ROW EXECUTE FUNCTION public.keep();"
    ));
    let r = a.call(SYNC_USERS, json!({ "removeUnknown": "2" }));
    check("the App refuses one of two: both stay", r.as_ref().err().is_some_and(|e| e.contains("nobody was deleted") && e.contains("kept by the App") && e.contains("before-removal.dump")) && a.rows() == both, (&r, a.rows()), &mut fails);
    a.mig("DROP TRIGGER keep ON public.memberships;");
    check("the removal that failed leaves no mark: an import may write", crate::apps::compat::removal::importing(a.id).is_ok(), "", &mut fails);

    // ── the daemon is gone in the middle: its statement ends with it ──
    std::thread::scope(|s| {
        let holder = s.spawn(|| a.mig("BEGIN; LOCK TABLE public.memberships IN SHARE MODE; SELECT pg_sleep(25); COMMIT;"));
        let sql = crate::sql::compat_ops::removal_sql(&[STRANGER.to_string(), other.to_string()]);
        let waiting = || srv.su(&a.db, "SELECT count(*) FROM pg_stat_activity WHERE datname = current_database() AND query LIKE '/* k2_remove_people */%' AND state = 'active';")[0].clone();
        std::thread::sleep(std::time::Duration::from_millis(500));
        let mut gone = k2_core::bg_proc::command(format!("{}/psql", crate::test_pg::bin()))
            .args(["-X", "-h", &srv.sock(), "-p", "5469", "-U", &format!("{}_migrator", a.db), "-d", &a.db, "-c", &sql])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("psql");
        let t = Instant::now();
        while waiting() != "1" && t.elapsed().as_secs() < 10 {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        check("the statement waits for the lock", waiting() == "1" && !holder.is_finished(), waiting(), &mut fails);
        gone.kill().expect("kill it");
        gone.wait().expect("its end");
        let t = Instant::now();
        while waiting() != "0" && t.elapsed().as_secs() < 10 {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        check("its client gone, the statement ends while the lock is still held", waiting() == "0" && !holder.is_finished(), (waiting(), t.elapsed()), &mut fails);
        holder.join().unwrap();
    });
    check("and nobody is deleted", a.rows() == both, a.rows(), &mut fails);

    // ── someone holds a lock: it waits, says for what, and nobody else does ──
    // ACCESS EXCLUSIVE holds up the dump already, SHARE only the delete.
    for (i, mode) in ["ACCESS EXCLUSIVE", "SHARE"].into_iter().enumerate() {
        if i > 0 {
            [STRANGER, other].iter().for_each(|p| a.person_in_postgres(p));
        }
        std::thread::scope(|s| {
            let holder = s.spawn(|| a.mig(&format!("BEGIN; LOCK TABLE public.memberships IN {mode} MODE; SELECT pg_sleep(20); COMMIT;")));
            let held = || srv.su(&a.db, &format!("SELECT count(*) FROM pg_locks WHERE relation = 'public.memberships'::regclass AND mode = '{}Lock' AND granted;", if i == 0 { "AccessExclusive" } else { "Share" })) == ["1"];
            while !held() && !holder.is_finished() {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            let removing = s.spawn(|| a.call(SYNC_USERS, json!({ "removeUnknown": "2" })));
            let (mut heard, t) = (Vec::<String>::new(), Instant::now());
            while t.elapsed().as_secs() < 15 && !heard.last().is_some_and(|s| s.contains("waiting for a lock")) {
                let v = a.call(STATUS, json!({})).expect("status answers meanwhile");
                if let Some(says) = v["removing"]["says"].as_str().filter(|s| heard.last().map(String::as_str) != Some(*s)) {
                    heard.push(says.to_string());
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            let last = heard.last().cloned().unwrap_or_default();
            check(&format!("{mode}: status says which lock, and who holds it"), last.contains("on public.memberships that session") && last.contains("_migrator"), &heard, &mut fails);
            let again = a.call(SYNC_USERS, json!({ "removeUnknown": "2" }));
            check(&format!("{mode}: a second one meanwhile is refused"), again.as_ref().is_err_and(|e| e.contains("already")), &again, &mut fails);
            let import = |apply: bool| {
                let lines = json!({ "id": STRANGER, "email": "dddd@example.com" }).to_string();
                crate::apps::user_import::handle(&Who::Owner, json!({ "app": a.id, "lines": lines, "apply": apply }).to_string().as_bytes())
            };
            let (dry, wet) = (import(false), import(true));
            check(&format!("{mode}: an import meanwhile is refused, and says why"), wet.status.starts_with("423") && wet.body.contains("removal_running") && wet.body.contains(&format!("app compat status {}", a.id)), &wet.body, &mut fails);
            check(&format!("{mode}: a dry run isn't"), dry.status.starts_with("200"), &dry.body, &mut fails);
            let name = format!("rmd-new{i}");
            skin::add_principal_for_app(&name, Some(&format!("{name}@example.com")), &a.svc, None, "owner").unwrap();
            let t = Instant::now();
            let w = crate::sql::routes::with_test_ops(srv, || users_sync::sync_database(&a.db));
            check(&format!("{mode}: a new user of the App doesn't wait for it"), w.as_ref().is_ok_and(|w| w.inserted == 1) && !holder.is_finished(), (format!("{w:?}"), t.elapsed()), &mut fails);
            let r = removing.join().unwrap();
            check(&format!("{mode}: with the lock gone both are removed"), r.as_ref().is_ok_and(|v| v["users"]["deleted"] == 2) && !a.has(STRANGER) && !a.has(other), &r, &mut fails);
            check(&format!("{mode}: slow, but no large table lacks an index: none is named"), r.as_ref().is_ok_and(|v| !v["note"].to_string().contains("no index")), &r, &mut fails);
        });
    }
    check("and an import may write again", crate::apps::compat::removal::importing(a.id).is_ok(), "", &mut fails);
    check("nothing is under way any more", a.call(STATUS, json!({})).is_ok_and(|v| v["removing"].is_null()), "", &mut fails);

    // ── which keys have no index ──
    let keys = || crate::sql::routes::with_test_ops(srv, || crate::sql::compat_ops::keys_without_index(srv, &a.db)).expect("the keys");
    a.mig("CREATE TABLE public.seats (id int, member int REFERENCES public.memberships(id), profile uuid REFERENCES public.profiles(user_id));\nCREATE INDEX ON public.seats (id, profile);");
    let names = |k: &[crate::sql::compat_ops::NoIndex]| k.iter().map(|k| format!("{} ({})", k.table, k.columns)).collect::<std::collections::BTreeSet<_>>();
    let found = names(&keys());
    check("the keys without an index, down the cascades", found.iter().map(String::as_str).eq(["public.memberships (user_id)", "public.seats (member)", "public.seats (profile)"]), &found, &mut fails);
    a.mig("CREATE INDEX ON public.memberships (user_id); CREATE INDEX ON public.seats (member); CREATE INDEX ON public.seats (profile, id);");
    check("none is left once they have one", keys().is_empty(), keys(), &mut fails);

    // ── what the read-back notices ──
    let whole = std::fs::read(&dump).expect("the dump");
    let reads = |bytes: &[u8]| {
        let p = home.path().join("damaged.dump");
        std::fs::write(&p, bytes).unwrap();
        crate::sql::routes::with_test_ops(srv, || crate::sql::ops::dump_reads_back(srv, &a.db, &p)).map_err(|e| e.hint().to_string())
    };
    check("the whole file reads back", reads(&whole).is_ok(), reads(&whole), &mut fails);
    // Every place it can be cut: `real_pg_a_cut_dump_is_refused_or_restores_the_same`.
    for (what, len) in [("half of it", whole.len() / 2), ("four fifths of it", whole.len() * 4 / 5), ("nothing", 0)] {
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
    let d = crate::sql::routes::with_test_ops(srv, || {
        crate::sql::ops::dump_before_removal(srv, &secrets, &a.ws, &a.db, &ws.to_string_lossy(), &|s| eprintln!("MEASURED at {:.1} s: {s}", t.elapsed().as_secs_f64()))
    })
    .expect("a dump");
    let took = t.elapsed();
    let dump = ws.join(&d.0);
    eprintln!("MEASURED the dump and its read-back {:.1} s, {} MB on disk", took.as_secs_f64(), mb(std::fs::metadata(&dump).unwrap().len()));
    let t = Instant::now();
    crate::sql::routes::with_test_ops(srv, || crate::sql::ops::dump_reads_back(srv, &a.db, &dump)).expect("reads back");
    eprintln!("MEASURED the read-back alone {:.1} s", t.elapsed().as_secs_f64());

    let t = Instant::now();
    let r = a.call(SYNC_USERS, json!({ "removeUnknown": "3" }));
    eprintln!("MEASURED --remove-unknown 3, all of it {:.1} s: {r:?}", t.elapsed().as_secs_f64());
    let r = r.expect("the three are removed");
    assert!(r["users"]["deleted"] == 3 && !a.has(STRANGER), "{r}");
    let keys = crate::sql::routes::with_test_ops(srv, || crate::sql::compat_ops::keys_without_index(srv, &a.db)).expect("the keys");
    assert!(keys.first().is_some_and(|k| k.table == "public.events" && k.columns == "user_id" && k.bytes > 1 << 30), "{keys:?}");
}
