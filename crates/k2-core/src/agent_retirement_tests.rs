//! Tests for the retired-agent store (prd-retire-agent-v1 S1): the note's
//! cap and cleanup (T12), the counted refusals (T13), the successor's shape,
//! the peer snapshot, and the name rule (a retired workspace never answers
//! to a display name or a folder name; T9's core half).

use super::*;
use crate::workspace::handle::{resolve_workspace_token, resolve_workspace_token_via, TokenMatch, WorkspaceTokenResolve};

fn add(conn: &Connection, id: &str, name: &str, handle: &str, path: &str) {
    conn.execute("INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?4)", params![id, name, path, handle])
        .expect("a workspace");
}

fn retire(conn: &Connection, id: &str) {
    set(
        conn,
        &Retirement {
            project_id: id.into(),
            retired_at: 1_764_115_200_000,
            retired_by: "owner-token".into(),
            door: "owner-token".into(),
            note: "ask support-desk::office.k2.dev".into(),
            successor: "support-desk::office.k2.dev".into(),
        },
        &["peer-a".to_string()],
    )
    .expect("retire");
}

/// T12: a note is one line of at most 200 characters after cleanup: 201 is
/// refused (not cut), and control characters, ESC sequences' ESC, bidi
/// overrides and zero-width characters are stripped. Bite: drop the strip
/// in `sanitize_note`, or count before cleanup.
#[test]
fn t12_the_note_is_capped_and_stripped_at_set() {
    assert_eq!(check_note(&"a".repeat(200)).expect("200 is fine").chars().count(), 200);
    let e = check_note(&"a".repeat(201)).expect_err("201 is refused");
    assert!(e.contains("201") && e.contains("200"), "{e}");
    // Hidden characters don't count toward the cap.
    let padded = format!("{}{}", "a".repeat(200), "\u{200B}".repeat(10));
    assert_eq!(check_note(&padded).expect("zero-width chars are stripped first"), "a".repeat(200));
    assert_eq!(sanitize_note("line one\nline two\r\n\tend"), "line one line two end");
    assert_eq!(sanitize_note("\x1b[31mred\x1b[0m"), "[31mred[0m", "ESC goes; the rest is plain text");
    assert_eq!(sanitize_note("ok\u{202E}evil\u{2066}x\u{FEFF}y\u{200D}z"), "okevilxyz");
    assert_eq!(sanitize_note("   "), "");
}

/// T12 (read side): every reader strips the note again, so a row written
/// past the setter (a hand edit) reads clean. Bite: drop the strip in
/// `get`.
#[test]
fn t12_a_reader_strips_the_note_again() {
    let _db = crate::db::scoped_for_test();
    let db = crate::db::shared();
    let conn = db.lock();
    add(&conn, "p-1", "Support Desk", "support-desk", "/tmp/k2-ar-1");
    retire(&conn, "p-1");
    conn.execute("UPDATE agent_retirements SET note = ?1 WHERE project_id = 'p-1'", ["a\x1b[2Jb\nc\u{202E}d"]).expect("hand edit");
    assert_eq!(get(&conn, "p-1").expect("retired").note, "a[2Jb cd");
    assert_eq!(note_for_display(&format!("{}\x07", "x".repeat(300))).chars().count(), NOTE_MAX, "a peer's long note is cut for display");
}

/// T13: a caller that loops costs one row: 100 refusals from one sender on
/// one path are one row with count 100; another path is its own row. No
/// content column exists. Bite: insert a row per call.
#[test]
fn t13_refusals_upsert_one_row_per_sender_and_path() {
    let _db = crate::db::scoped_for_test();
    let db = crate::db::shared();
    let conn = db.lock();
    add(&conn, "p-2", "Web Team", "web-team", "/tmp/k2-ar-2");
    retire(&conn, "p-2");
    for i in 0..100 {
        note_refusal_on(&conn, "p-2", "sales", path::MSG, 1000 + i).expect("count");
    }
    note_refusal_on(&conn, "p-2", "sales", path::THREAD, 5000).expect("count");
    let rows = refusals(&conn, "p-2");
    assert_eq!(rows.len(), 2, "{rows:?}");
    let msg = rows.iter().find(|r| r.path == path::MSG).expect("the msg row");
    assert_eq!((msg.count, msg.first_at, msg.last_at), (100, 1000, 1099));
    let cols: Vec<String> = conn
        .prepare("SELECT name FROM pragma_table_info('agent_retired_refusals')")
        .expect("columns")
        .query_map([], |r| r.get(0))
        .expect("rows")
        .map(|c| c.expect("a column"))
        .collect();
    assert_eq!(cols, ["project_id", "sender", "path", "count", "first_at", "last_at"], "no content is ever stored");
}

/// The counted line through the shared database (the hot paths' door).
#[test]
fn note_refusal_counts_through_the_shared_database() {
    let _db = crate::db::scoped_for_test();
    {
        let db = crate::db::shared();
        let conn = db.lock();
        add(&conn, "p-3", "Ops", "ops", "/tmp/k2-ar-3");
        retire(&conn, "p-3");
    }
    note_refusal("p-3", "heartbeat:triage", path::HEARTBEAT);
    note_refusal("p-3", "heartbeat:triage", path::HEARTBEAT);
    let db = crate::db::shared();
    let conn = db.lock();
    let rows = refusals(&conn, "p-3");
    assert_eq!(rows.len(), 1);
    assert_eq!((rows[0].sender.as_str(), rows[0].count), ("heartbeat:triage", 2));
}

/// The successor is a handle or `agent::host`; never a path, URL or id.
#[test]
fn a_successor_is_a_handle_or_an_agent_at_a_host() {
    assert_eq!(parse_successor("").expect("none"), Successor::None);
    assert_eq!(parse_successor(" Support-Desk ").expect("a handle"), Successor::Local("support-desk".into()));
    assert_eq!(parse_successor("support-desk::OFFICE.k2.dev").expect("remote"), Successor::Remote("support-desk::office.k2.dev".into()));
    for bad in [
        "/srv/agents/x",
        "~/x",
        "./x",
        "https://evil.example/x",
        "5e2c9a10-0000-4000-8000-00000000b007",
        "a b",
        "x\u{202E}y",
        "fp::ws::agent",
        "agent::nothost",
        "a@b",
        "a/b",
    ] {
        assert!(parse_successor(bad).is_err(), "{bad:?} must be refused");
    }
}

/// Set, the snapshot, then clear: the row and its peers go together, and
/// a second set is `already_retired`.
#[test]
fn set_snapshot_and_clear() {
    let _db = crate::db::scoped_for_test();
    let db = crate::db::shared();
    let conn = db.lock();
    add(&conn, "p-4", "Ops", "ops", "/tmp/k2-ar-4");
    retire(&conn, "p-4");
    assert!(get(&conn, "p-4").is_some());
    assert!(peer_in_snapshot(&conn, "p-4", "peer-a"));
    assert!(!peer_in_snapshot(&conn, "p-4", "peer-b"));
    let again = set(
        &conn,
        &Retirement { project_id: "p-4".into(), retired_at: 1, retired_by: "x".into(), door: "login".into(), note: String::new(), successor: String::new() },
        &[],
    );
    assert_eq!(again, Err("already_retired".to_string()));
    assert!(clear(&conn, "p-4").expect("clear"));
    assert!(get(&conn, "p-4").is_none());
    assert!(snapshot_peers(&conn, "p-4").is_empty(), "unretire clears the snapshot");
    assert!(!clear(&conn, "p-4").expect("again"), "nothing left to clear");
}

/// T9 (core): a retired workspace answers to its handle (so a message gets
/// the forwarding answer) but never to its display name or folder name.
/// Two live workspaces with one name stay ambiguous. Bite: let retired
/// rows match a display name.
#[test]
fn t9_a_retired_workspace_never_matches_a_display_name() {
    let _db = crate::db::scoped_for_test();
    let db = crate::db::shared();
    let conn = db.lock();
    add(&conn, "p-pb", "Support Desk", "support-desk", "/tmp/k2-ar/Support Desk");
    add(&conn, "p-kw", "Web Team", "web-team", "/tmp/k2-ar/web-team-folder");
    for name in ["Support Desk", "support desk"] {
        let (r, how) = resolve_workspace_token_via(&conn, name);
        assert_eq!(r, WorkspaceTokenResolve::Found { path: "/tmp/k2-ar/Support Desk".into() }, "live: {name}");
        assert_eq!(how, Some(TokenMatch::Name));
    }
    retire(&conn, "p-pb");
    retire(&conn, "p-kw");
    assert_eq!(resolve_workspace_token(&conn, "Support Desk"), WorkspaceTokenResolve::Miss, "display name");
    assert_eq!(resolve_workspace_token(&conn, "Web Team"), WorkspaceTokenResolve::Miss, "display name");
    assert_eq!(resolve_workspace_token(&conn, "web-team-folder"), WorkspaceTokenResolve::Miss, "folder name");
    let (r, how) = resolve_workspace_token_via(&conn, "support-desk");
    assert_eq!(r, WorkspaceTokenResolve::Found { path: "/tmp/k2-ar/Support Desk".into() }, "the handle still reaches it");
    assert_eq!(how, Some(TokenMatch::Handle));
    assert_eq!(resolve_workspace_token_via(&conn, "p-kw").1, None, "not uuid-shaped: no id match");
    // Two LIVE workspaces with one display name stay ambiguous.
    add(&conn, "p-a", "Twin", "twin-a", "/tmp/k2-ar/twin-a");
    add(&conn, "p-b", "Twin", "twin-b", "/tmp/k2-ar/twin-b");
    assert_eq!(resolve_workspace_token(&conn, "Twin"), WorkspaceTokenResolve::Ambiguous { handles: vec!["twin-a".into(), "twin-b".into()] });
    // One of them retired: the other is the only match.
    retire(&conn, "p-a");
    assert_eq!(resolve_workspace_token(&conn, "Twin"), WorkspaceTokenResolve::Found { path: "/tmp/k2-ar/twin-b".into() });
}

/// The hot-path check and the folder lookup (a cwd inside the folder).
#[test]
fn is_retired_and_the_folder_lookup() {
    let _db = crate::db::scoped_for_test();
    {
        let db = crate::db::shared();
        let conn = db.lock();
        add(&conn, "p-5", "Ops", "ops", "/tmp/k2-ar5/ops");
        add(&conn, "p-6", "Inner", "inner", "/tmp/k2-ar5/ops/inner");
        retire(&conn, "p-5");
    }
    assert!(is_retired("p-5"));
    assert!(!is_retired("p-6"));
    assert!(!is_retired(""));
    assert_eq!(project_id_for_path("/tmp/k2-ar5/ops/").as_deref(), Some("p-5"));
    assert_eq!(project_id_for_path("/tmp/k2-ar5/ops/src/x").as_deref(), Some("p-5"));
    assert_eq!(project_id_for_path("/tmp/k2-ar5/ops/inner/y").as_deref(), Some("p-6"), "the nested workspace owns its own folder");
    assert_eq!(project_id_for_path("/tmp/k2-ar5/ops-2"), None, "a name-prefix sibling is not inside");
    assert!(is_path_retired("/tmp/k2-ar5/ops/src"));
    assert!(!is_path_retired("/tmp/k2-ar5/ops/inner"));
}

// ── The set in memory ────────────────────────────────────────────────

fn ids(v: &[&str]) -> HashSet<String> {
    v.iter().map(|s| s.to_string()).collect()
}

fn no_read() -> Result<HashSet<String>, String> {
    panic!("it was read already: the database isn't asked again")
}

/// A database in a file, as the daemon's is, with two agents in it.
fn file_db(name: &str) -> (std::path::PathBuf, std::sync::Arc<crate::db::DbLock>) {
    let dir = std::env::temp_dir().join(format!("k2-ar-{name}-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).expect("a folder");
    let path = dir.join("k2.db");
    let conn = Connection::open(&path).expect("open");
    conn.busy_timeout(std::time::Duration::from_millis(50)).expect("timeout");
    conn.execute_batch("PRAGMA foreign_keys = ON;").expect("pragma");
    crate::db::run_migrations(&conn).expect("migrations");
    add(&conn, "p-a", "Sales", "sales", "/tmp/k2-ar-race/sales");
    add(&conn, "p-b", "Support", "support", "/tmp/k2-ar-race/support");
    (dir, std::sync::Arc::new(crate::db::DbLock::new(conn)))
}

/// The race, forced on a real database: one check reads who is retired; the
/// read is done but not kept yet when B's retire runs to its end on another
/// thread; then the old read goes on. B is retired for that check, for
/// every check after it, and for good. Bite: in `RetiredSet::fill`, keep
/// the read without the changes laid over it (B reads as live until the
/// next restart).
#[test]
fn m1_a_retire_that_finishes_during_the_first_read_is_never_lost() {
    let (dir, db) = file_db("race");
    let (read_done, wait_read) = std::sync::mpsc::channel::<()>();
    let (retired, wait_retired) = std::sync::mpsc::channel::<()>();
    let reader = {
        let db = db.clone();
        std::thread::spawn(move || {
            db.retired().standing("p-b", || {
                let before = db.read(read_retired_ids).expect("the read");
                assert!(before.is_empty(), "it was read before the retire");
                read_done.send(()).expect("signal");
                wait_retired.recv().expect("the retire ran");
                Ok(before)
            })
        })
    };
    wait_read.recv().expect("the read is done");
    crate::db::with_scoped_handle(db.clone(), || {
        let conn = db.lock();
        retire(&conn, "p-b");
    });
    retired.send(()).expect("signal");
    assert_eq!(reader.join().expect("the check"), Standing::Retired, "the check that raced the retire");
    assert_eq!(db.retired().standing("p-b", no_read), Standing::Retired, "and every one after it");
    assert_eq!(db.retired().standing("p-a", no_read), Standing::Live, "the other agent works");
    // The other way round: an unretire during a first read isn't lost
    // either (a new set, as after a restart).
    let again = RetiredSet::default();
    let got = again.standing("p-b", || {
        let before = db.read(read_retired_ids).expect("the read");
        again.changed("p-b", false);
        Ok(before)
    });
    assert_eq!(got, Standing::Live);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Many checks and many retires and unretires at once, from an empty start:
/// the set ends as the database does, and a check that starts after a
/// retire returned never says live. Bite: as above.
#[test]
fn m1_checks_and_changes_at_once_end_as_the_database_does() {
    for round in 0..20 {
        let (dir, db) = file_db("many");
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let checks: Vec<_> = (0..4)
            .map(|_| {
                let (db, stop) = (db.clone(), stop.clone());
                std::thread::spawn(move || {
                    while !stop.load(std::sync::atomic::Ordering::SeqCst) {
                        let _ = standing_on(&db, "p-b");
                    }
                })
            })
            .collect();
        crate::db::with_scoped_handle(db.clone(), || {
            for _ in 0..10 {
                retire(&db.lock(), "p-b");
                assert_eq!(standing_on(&db, "p-b"), Standing::Retired, "round {round}: after the retire returned");
                assert!(clear(&db.lock(), "p-b").expect("unretire"));
                assert_eq!(standing_on(&db, "p-b"), Standing::Live, "round {round}: after the unretire returned");
            }
            retire(&db.lock(), "p-b");
        });
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        for c in checks {
            c.join().expect("a checker");
        }
        assert_eq!(db.retired().standing("p-b", no_read), Standing::Retired);
        // The other agent may be asked about for the first time here: a check
        // of "p-b" reads nothing once a change of it is known, and on a slow
        // machine no checker ran before the first retire.
        assert_eq!(standing_on(&db, "p-a"), Standing::Live);
        assert_eq!(db.retired().standing("p-a", no_read), Standing::Live, "read once, then known");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Nobody can say: a failed read answers `Unreadable` (a wake refuses),
/// keeps nothing, and the next check reads again. A retire made meanwhile
/// is known for sure. Bite: keep an empty set on a failed read (every
/// retired agent wakes until the next restart).
#[test]
fn m1_a_failed_read_refuses_and_is_read_again() {
    let set = RetiredSet::default();
    let reads = std::sync::atomic::AtomicUsize::new(0);
    let failing = || -> Result<HashSet<String>, String> {
        reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Err("disk I/O error".to_string())
    };
    assert_eq!(set.standing("x", failing), Standing::Unreadable);
    assert!(!set.none(failing), "something may be retired");
    assert_eq!(set.standing("x", failing), Standing::Unreadable, "read again, still refusing");
    assert_eq!(reads.load(std::sync::atomic::Ordering::SeqCst), 3, "nothing was kept");
    set.changed("z", true);
    assert_eq!(set.standing("z", no_read), Standing::Retired, "a retire made now is known without a read");
    // The database answers again: the real set, kept.
    assert_eq!(set.standing("x", || Ok(ids(&["y"]))), Standing::Live);
    assert_eq!(set.standing("y", no_read), Standing::Retired);
    assert_eq!(set.standing("z", no_read), Standing::Retired);
}

/// The whole way, on a database whose table can't be read.
#[test]
fn m1_is_retired_refuses_when_the_read_fails() {
    let _db = crate::db::scoped_for_test();
    {
        let db = crate::db::shared();
        let conn = db.lock();
        add(&conn, "p-9", "Nine", "nine", "/tmp/k2-ar9/nine");
        conn.execute_batch("ALTER TABLE agent_retirements RENAME TO agent_retirements_moved").expect("move the table");
        conn.execute_batch("CREATE VIEW agent_retirements AS SELECT X'00ff' AS project_id").expect("an unreadable row");
    }
    assert_eq!(standing("p-9"), Standing::Unreadable);
    assert!(is_retired("p-9"), "a wake check refuses");
    assert!(any_retired(), "and nothing takes the fast exit");
    {
        let db = crate::db::shared();
        let conn = db.lock();
        conn.execute_batch("DROP VIEW agent_retirements; ALTER TABLE agent_retirements_moved RENAME TO agent_retirements").expect("back");
    }
    assert_eq!(standing("p-9"), Standing::Live, "read again once it can be");
}

/// Busy isn't retired. Once read, a database someone else holds locked
/// changes no answer and no check waits for it. Before that, the first read
/// waits for a busy one instead of refusing every agent. Bites: ask the
/// database on every check; give up at the first BUSY.
#[test]
fn m1_a_busy_database_locks_nobody_out() {
    let (dir, db) = file_db("busy");
    let path = dir.join("k2.db");
    crate::db::with_scoped_handle(db.clone(), || retire(&db.lock(), "p-b"));
    let other = Connection::open(&path).expect("another process's connection");
    other.execute_batch("BEGIN EXCLUSIVE").expect("it holds the database");
    assert!(db.read(read_retired_ids).is_err(), "the database really is busy");

    // Read already (the retire above did it through the first check).
    let known = RetiredSet::default();
    known.fill(|| Ok(ids(&["p-b"]))).expect("read");
    let t = std::time::Instant::now();
    assert_eq!(known.standing("p-a", || load_from(&db)), Standing::Live, "a live agent works");
    assert_eq!(known.standing("p-b", || load_from(&db)), Standing::Retired, "a retired one doesn't");
    assert!(t.elapsed() < std::time::Duration::from_millis(40), "and nobody waited: {:?}", t.elapsed());

    // A daemon that just started, and the other one lets go after 300 ms.
    let free = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(300));
        other.execute_batch("COMMIT").expect("let go");
        other
    });
    let fresh = RetiredSet::default();
    assert_eq!(fresh.standing("p-a", || load_from(&db)), Standing::Live, "it waited, then answered");
    assert_eq!(fresh.standing("p-b", no_read), Standing::Retired);
    let other = free.join().expect("the other process");

    // It never lets go: no answer, nothing kept, and only for as long.
    other.execute_batch("BEGIN EXCLUSIVE").expect("held again");
    let stuck = RetiredSet::default();
    let t = std::time::Instant::now();
    assert_eq!(stuck.standing("p-a", || load_from(&db)), Standing::Unreadable);
    assert!(t.elapsed() < BUSY_WAIT + std::time::Duration::from_secs(2), "{:?}", t.elapsed());
    other.execute_batch("COMMIT").expect("let go");
    assert_eq!(stuck.standing("p-a", || load_from(&db)), Standing::Live, "then it is read");
    let _ = std::fs::remove_dir_all(&dir);
}

/// S1: one folder, any spelling: `/./`, `//`, `..`, a trailing slash, and
/// a link to it. Bite: compare the raw strings (the old lookup).
#[test]
fn s1_the_folder_lookup_reads_any_spelling_of_the_folder() {
    let _db = crate::db::scoped_for_test();
    let base = std::env::temp_dir().join(format!("k2-ar-norm-{}", uuid::Uuid::new_v4().simple()));
    let ops = base.join("ops");
    std::fs::create_dir_all(ops.join("src")).expect("folders");
    let ops_s = ops.to_string_lossy().into_owned();
    {
        let db = crate::db::shared();
        let conn = db.lock();
        add(&conn, "p-n", "Norm", "norm", &ops_s);
        retire(&conn, "p-n");
    }
    for spelling in [
        format!("{ops_s}/./src"),
        format!("{ops_s}//src"),
        format!("{ops_s}/src/.."),
        format!("{}/ops/../ops/src", base.to_string_lossy()),
    ] {
        assert_eq!(project_id_for_path(&spelling).as_deref(), Some("p-n"), "{spelling}");
        assert!(is_path_retired(&spelling), "{spelling}");
    }
    #[cfg(unix)]
    {
        let link = base.join("link-to-ops");
        std::os::unix::fs::symlink(&ops, &link).expect("a link");
        let via_link = format!("{}/src", link.to_string_lossy());
        assert_eq!(project_id_for_path(&via_link).as_deref(), Some("p-n"), "{via_link}");
    }
    assert_eq!(lexical_path("/a/./b//c/../d/"), "/a/b/d");
    assert_eq!(lexical_path(r"C:\a\.\b"), "C:/a/b");
    let _ = std::fs::remove_dir_all(&base);
}
