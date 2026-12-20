//! Real Postgres: the first start on a cluster with many shared databases,
//! three of them with a busy table. It prints how long the start takes, how
//! long the server's own records are held up meanwhile, and how the Apps'
//! sign-ins go (`MEASURED` lines).
//!
//! `#[ignore]`: REALPG_MANY=1 and REALPG_RESTORE=1 with `REALPG_BIN`, alone on
//! a Linux compute node; `bash scripts/test/db-restore-drills.sh many`.

use super::*;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const COUNT: usize = 40;
const BUSY: usize = 3;

/// What the Apps and the records see while `run` is at work: the Apps'
/// sign-ins (count, failed, slowest) and the records' slowest answer.
struct Seen {
    signed_in: usize,
    refused: Vec<String>,
    slowest_app: Duration,
    records_asked: usize,
    slowest_record: Duration,
    took: Duration,
}

/// Ends the watching however the work ends.
struct Halt<'a>(&'a AtomicBool);
impl Drop for Halt<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

fn watch<T>(apps: &[(String, String)], run: impl FnOnce() -> T) -> (T, Seen) {
    let (stop, count, asked) = (AtomicBool::new(false), AtomicUsize::new(0), AtomicUsize::new(0));
    let (refused, slow_app, slow_rec) = (Mutex::new(Vec::new()), Mutex::new(Duration::ZERO), Mutex::new(Duration::ZERO));
    let keep = |m: &Mutex<Duration>, d: Duration| {
        let mut had = m.lock().unwrap();
        *had = d.max(*had);
    };
    let (out, took) = std::thread::scope(|s| {
        let _halt = Halt(&stop);
        for t in 0..4 {
            let (stop, count, refused, slow_app, keep) = (&stop, &count, &refused, &slow_app, &keep);
            s.spawn(move || {
                let mut i = t;
                while !stop.load(Ordering::SeqCst) {
                    let (db, l) = &apps[i % apps.len()];
                    let at = Instant::now();
                    let r = login(*PORT, l, "app-pass", db, "INSERT INTO public.docs VALUES (2); SELECT min(id) FROM public.docs;");
                    keep(slow_app, at.elapsed());
                    count.fetch_add(1, Ordering::SeqCst);
                    if r.as_deref() != Ok("1") {
                        refused.lock().unwrap().push(format!("{db}: {r:?}"));
                    }
                    i += 4;
                    // Every App in turn, whatever the step and the count share.
                    if i >= apps.len() {
                        i = (i + 1) % 4;
                    }
                }
            });
        }
        s.spawn(|| {
            while !stop.load(Ordering::SeqCst) {
                let at = Instant::now();
                let n = ops::catalog_json(None);
                keep(&slow_rec, at.elapsed());
                assert!(n.is_object());
                asked.fetch_add(1, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        // Each App at least once before and after.
        let until = |n: usize| {
            let goal = count.load(Ordering::SeqCst) + n;
            while count.load(Ordering::SeqCst) < goal {
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        until(apps.len());
        let at = Instant::now();
        let out = run();
        let took = at.elapsed();
        until(apps.len());
        (out, took)
    });
    let (slowest_app, slowest_record) = (*slow_app.lock().unwrap(), *slow_rec.lock().unwrap());
    let seen = Seen {
        signed_in: count.load(Ordering::SeqCst),
        refused: refused.into_inner().unwrap(),
        slowest_app,
        records_asked: asked.load(Ordering::SeqCst),
        slowest_record,
        took,
    };
    (out, seen)
}

fn say_measured(what: &str, s: &Seen) {
    eprintln!(
        "MEASURED {what}: took {:.2} s; Apps signed in {} times, {} failed, slowest {} ms; records asked {} times, slowest {} ms",
        s.took.as_secs_f64(),
        s.signed_in,
        s.refused.len(),
        s.slowest_app.as_millis(),
        s.records_asked,
        s.slowest_record.as_millis()
    );
}

#[test]
#[ignore = "runs only with REALPG_MANY=1 and Postgres binaries, alone on a Linux compute node"]
fn real_pg_a_start_with_many_databases() {
    assert_eq!(std::env::var("REALPG_MANY").as_deref(), Ok("1"), "REALPG_MANY=1 marks the job that has its node to itself");
    let _g = crate::sql_server_test_lock();
    let x = fx();
    let srv = x.rig.main;
    let mut f = Vec::new();
    let mut all: Vec<(String, Ws, String)> = Vec::new();
    let mut apps: Vec<(String, String)> = Vec::new();
    for i in 0..COUNT {
        let (db, w) = (format!("many_{i:02}"), ws(&format!("m{i:02}")));
        x.create(&db);
        x.migrate(&db, "0001_init", &format!("CREATE TABLE docs (id int); INSERT INTO docs VALUES (1); CREATE TABLE more (id int); ALTER TABLE docs ENABLE ROW LEVEL SECURITY; CREATE POLICY own ON docs TO \"{db}_agent\" USING (true);"));
        x.grant(&db, &w, "write", false, &[]).unwrap_or_else(|e| panic!("grant {db}: {}", e.hint()));
        let (g, l) = connect_to(&x, &db, &w, &format!("m{i:02}"));
        older_on(&x, &db, &w, &g);
        srv.su(&db, &format!("CREATE POLICY shared ON docs TO \"{}\" USING (true) WITH CHECK (true);", role(&w)));
        apps.push((db.clone(), l));
        all.push((db, w, g));
    }
    let moved = |(db, w, g): &(String, Ws, String)| member_of(srv, g) == [group(db, w)] && !member_of(srv, &format!("{db}_migrator")).contains(&role(w));
    assert!(!all.iter().any(moved), "every grant is on its login before the start");

    let mut holds: Vec<std::process::Child> = all[..BUSY]
        .iter()
        .map(|(db, ..)| {
            std::process::Command::new(format!("{}/psql", bin()))
                .args(["-X", "-h", &srv.sock(), "-p", &PORT.to_string(), "-U", "postgres", "-d", db, "-c", "BEGIN; LOCK TABLE docs IN ACCESS SHARE MODE; SELECT pg_sleep(900);"])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .expect("psql")
        })
        .collect();
    for (db, ..) in &all[..BUSY] {
        let held = || srv.su(db, "SELECT count(*) FROM pg_locks WHERE relation = 'docs'::regclass AND granted AND mode = 'AccessShareLock';");
        for _ in 0..100 {
            if held() == ["1"] {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(held(), ["1"], "{db} is busy");
    }

    // As usual, for comparison.
    let ((), usual) = watch(&apps, || std::thread::sleep(Duration::from_secs(3)));
    say_measured("as usual", &usual);
    assert!(usual.refused.is_empty(), "{:?}", usual.refused.first());

    let mut done = std::collections::BTreeSet::new();
    let (said, first) = watch(&apps, || x.on(|| ops::groups::pass(x.rig, &x.secrets, &mut done)));
    say_measured(&format!("the first start, {COUNT} databases, {BUSY} busy"), &first);
    check("no App is refused during the first start", first.refused.is_empty(), first.refused.iter().take(5).collect::<Vec<_>>(), &mut f);
    check("the records answer within a second all the while", first.slowest_record < Duration::from_secs(1), first.slowest_record, &mut f);
    check("every database but the busy ones is done", all[BUSY..].iter().all(moved), &said, &mut f);
    check("the busy ones are as they were, and are said", !all[..BUSY].iter().any(moved) && ops::groups::left(&done) && said.iter().filter(|l| l.contains("as they were")).count() == BUSY, &said, &mut f);

    for h in &mut holds {
        let _ = h.kill();
        let _ = h.wait();
    }
    srv.su("postgres", "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE query LIKE '%pg_sleep(900)%' AND pid <> pg_backend_pid();");
    let (again, second) = watch(&apps, || x.on(|| ops::groups::pass(x.rig, &x.secrets, &mut done)));
    say_measured("the next try", &second);
    check("the next try does the rest, and no App is refused", all.iter().all(moved) && second.refused.is_empty(), (&again, second.refused.first()), &mut f);
    let (_, idle) = watch(&apps, || x.on(|| ops::groups::boot(x.rig, &x.secrets)));
    say_measured("a later start with nothing to move", &idle);
    check("nor at a later start", idle.refused.is_empty(), idle.refused.first(), &mut f);
    for (_, w, _) in &all {
        let _ = std::fs::remove_dir_all(&w.path);
    }
    assert!(f.is_empty(), "{} check(s) failed:\n{}", f.len(), f.join("\n"));
}
