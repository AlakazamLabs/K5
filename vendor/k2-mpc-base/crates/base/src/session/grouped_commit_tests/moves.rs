//! Moving docs' keys with their files (`session/manager/moves.rs`): a folder or one file renamed,
//! open docs and stored ones, all or none, the host's own writes in the same step, so a stop at any
//! point leaves what the host can finish (`docs/SESSIONS.md`, "Moving documents").
//!
//! Plants (`MPC_BETA_PLANT`), one per run: `move-leaves-the-hosts-ops-behind` (the host's writes in a
//! transaction of their own), `barrier-skipped-move` (the move left to its group),
//! `move-leaves-a-session-behind` (an open doc keeps its old key), `move-not-announced` (a move looks
//! again and again whether a doc is free, as it did: somebody who writes without a pause keeps it
//! out), `move-waits-alone` (a move makes its own wait for the disk at once, as a barrier did),
//! `move-releases-before-its-commit` (its docs let go before its commit), `unmove-puts-back-only` (a
//! move the disk refused puts the manager back while a busy doc keeps the new key).

use std::sync::atomic::AtomicBool;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::*;
use crate::blob::{BlobConfig, BlobStore};
use crate::session::manager::{passed, BUSY_AFTER};
use crate::store::damage::{damage, How};
use crate::store::power_loss::PowerLoss;
use crate::store::AFTER_MOVE;
use crate::store::{HostOp, Unwritten};

const INTENT: (&str, &str) = ("host", "intent");

struct Rig {
    d: PathBuf,
    h: Arc<H>,
    store: Arc<DocStore>,
    m: SessionManager,
}

impl Rig {
    fn over(d: PathBuf, h: Arc<H>, store: DocStore) -> Self {
        let store = Arc::new(store);
        let clock = h.clone();
        let blobs = BlobStore::open(
            store.clone(),
            d.join("blobs"),
            BlobConfig::default(),
            Arc::new(move || clock.now_ms()),
        );
        let m = manager(&store, &h).with_blob_store(Arc::new(blobs.unwrap()));
        Self { d, h, store, m }
    }

    fn new(tag: &str) -> Self {
        Self::with(tag, grouped_as(1024, 100))
    }

    fn with(tag: &str, settings: StoreSettings) -> Self {
        let d = dir(tag);
        let store = DocStore::open_with(d.join("docs.redb"), settings).unwrap();
        Self::over(d, host(1_000_000), store)
    }

    fn add(&self, path: &str) -> Arc<Session> {
        self.m
            .open(Arc::new(MD), &key(path), Some(b"start\n"))
            .unwrap()
    }

    /// Every key under `path`.
    fn keys(&self, path: &str) -> Vec<String> {
        let page = self.m.keys_under("ws", path, None, 10_000).unwrap();
        page.keys.into_iter().map(|k| k.path).collect()
    }

    fn mv(&self, from: &str, to: &str) -> MoveAnswer {
        self.m
            .move_under("ws", from, to, &MoveOptions::new())
            .unwrap()
    }
}

fn join(s: &Session, pid: &str) -> ConnId {
    let p = Participant::new(pid, pid, "#123456", ParticipantKind::Person, "tab");
    s.join(p, Stay::Held).unwrap().conn
}

fn text(s: &Session, c: ConnId) -> String {
    s.read(c).unwrap().text_by_root[0].1.clone()
}

fn moved(a: &MoveAnswer) -> u64 {
    match a {
        MoveAnswer::Moved { docs, .. } => *docs,
        other => panic!("row: it moves: {other:?}"),
    }
}

/// Whole parts, loaded and stored docs alike; into a folder that has others; out of a folder into the
/// one above it, where a new place is another's old one; only the case changed. What can't be is
/// refused and moves nothing.
#[test]
fn a_folders_docs_move_to_the_same_places_under_the_new_one() {
    let r = Rig::new("move-paths");
    for p in [
        "a/x.md",
        "a/b/x.md",
        "a/b/b/x.md",
        "a/b.md",
        "a/bc/x.md",
        "z.md",
    ] {
        r.add(p);
    }
    let mut any: &[u8] = b"any file\n";
    r.m.open_blob(Arc::new(AnyFile), &key("a/b/any.bin"), Some(&mut any))
        .unwrap();
    for p in ["a/b/x.md", "a/b.md"] {
        assert!(
            r.m.close(&key(p), "test").unwrap(),
            "control: {p} is stored"
        );
    }
    let plan = r.m.plan_move("ws", "a/b/", "c/d").unwrap();
    assert_eq!(
        (plan.docs, plan.loaded, plan.taken_count),
        (3, 2, 0),
        "row: {plan:?}"
    );
    assert_eq!(moved(&r.mv("a/b", "c/d")), 3);
    assert_eq!(r.keys("c"), ["c/d/any.bin", "c/d/b/x.md", "c/d/x.md"]);
    assert_eq!(
        r.keys("a"),
        ["a/b.md", "a/bc/x.md", "a/x.md"],
        "row: whole parts"
    );
    // up, over its own places: d/b/x.md -> b/x.md, d/x.md -> x.md
    assert_eq!(moved(&r.mv("c/d", "c")), 3);
    assert_eq!(r.keys("c"), ["c/any.bin", "c/b/x.md", "c/x.md"]);
    assert_eq!(moved(&r.mv("c", "C")), 3);
    assert_eq!(r.keys("C"), ["C/any.bin", "C/b/x.md", "C/x.md"]);
    // into a folder that has others, none in the way
    assert_eq!(moved(&r.mv("C/b", "a/b")), 1);
    assert_eq!(r.keys("a/b"), ["a/b/x.md"]);
    // the open ones are found at their new keys, with who was in them
    for (p, loaded) in [("a/b/x.md", true), ("C/x.md", false), ("a/x.md", true)] {
        assert_eq!(r.m.get(&key(p)).is_some(), loaded, "row: {p}");
    }
    assert!(r.m.get_blob(&key("C/any.bin")).is_some());
    let all = r.keys("");
    for (from, to) in [
        ("a", "a"),
        ("a", "a/b"),
        ("a/", "a/q/"),
        ("", "x"),
        ("a", ""),
    ] {
        let out = r.m.move_under("ws", from, to, &MoveOptions::new());
        assert!(
            out.as_ref()
                .is_err_and(|e| e.report().exit() == 2 || matches!(e, SessionError::BadPath(_))),
            "row: {from:?} to {to:?}: {out:?}"
        );
    }
    assert_eq!(moved(&r.mv("nothing", "there")), 0, "row: an empty folder");
    assert_eq!(r.keys(""), all, "row: none of these moved anything");
    // one file
    let one = |a: &str, b: &str| r.m.rekey_with(&key(a), &key(b), &MoveOptions::new());
    assert_eq!(moved(&one("z.md", "y/z.md").unwrap()), 1);
    assert!(matches!(
        one("z.md", "q.md"),
        Err(SessionError::NotFound(_))
    ));
    let other = DocKey {
        space: "other".into(),
        path: "z.md".into(),
    };
    assert!(r
        .m
        .rekey_with(&key("y/z.md"), &other, &MoveOptions::new())
        .is_err());
    assert_eq!(r.keys("y"), ["y/z.md"]);
    r.m.release().unwrap();
    let _ = std::fs::remove_dir_all(&r.d);
}

/// Somebody who writes without a pause: one line after another at the top of the text (always a
/// line's start, whatever the others do), each call begun as the last one ends. How many lines they
/// wrote, and the longest any call took.
struct Hand<'a> {
    s: &'a Arc<Session>,
    pid: String,
    c: ConnId,
    done: &'a AtomicU64,
}

impl Hand<'_> {
    fn write(&self, stop: &AtomicBool, wrong: &Mutex<Vec<String>>) -> (u64, Duration) {
        let (mut n, mut longest) = (0, Duration::ZERO);
        while !stop.load(Ordering::SeqCst) {
            let at = Instant::now();
            let line = hunk("start\n".len(), &format!("{}-{n}\n", self.pid));
            if let Err(e) = self.s.edit(self.c, line, None) {
                let what = format!("{}, line {n}: {e:?}", self.pid);
                wrong.lock().unwrap().push(what);
                break;
            }
            longest = longest.max(at.elapsed());
            n += 1;
            self.done.fetch_add(1, Ordering::SeqCst);
        }
        (n, longest)
    }
}

fn hunk(at: usize, insert: &str) -> Vec<Edit> {
    vec![Edit::Text {
        root: ROOT.into(),
        hunks: vec![Hunk {
            start: at,
            end: at,
            insert: insert.to_owned(),
        }],
    }]
}

/// `pid`'s connection: an agent's when it is called one, else a person's.
fn join_hand(s: &Session, pid: &str) -> ConnId {
    let (kind, via) = match pid.starts_with("bot") {
        true => (ParticipantKind::Agent, "cli"),
        false => (ParticipantKind::Person, "tab"),
    };
    let p = Participant::new(pid, pid, "#123456", kind, via);
    s.join(p, Stay::Held).unwrap().conn
}

/// Until every hand has written `more` lines more, or one of them failed. A hand that writes nothing
/// for 20 s is named as what is wrong: the row says where it waits instead of hanging.
fn all_write_on(done: &[AtomicU64], more: u64, wrong: &Mutex<Vec<String>>) {
    let from: Vec<u64> = done.iter().map(|d| d.load(Ordering::SeqCst)).collect();
    let behind = || -> Vec<usize> {
        let late = done.iter().zip(&from).enumerate();
        let late = late.filter(|(_, (d, f))| d.load(Ordering::SeqCst) < **f + more);
        late.map(|(i, _)| i).collect()
    };
    let end = Instant::now() + Duration::from_secs(20);
    while wrong.lock().unwrap().is_empty() && !behind().is_empty() {
        if Instant::now() > end {
            let what = format!("hands {:?} wrote nothing for 20 s, at {from:?}", behind());
            wrong.lock().unwrap().push(what);
            return;
        }
        std::thread::yield_now();
    }
}

/// Every line of `hands` (who, and how many) is in `s`'s text once, each one's newest first, and
/// nothing else is.
fn all_there(row: &str, s: &Session, hands: &[(&str, u64)]) {
    let t = text(s, join(s, "reader"));
    let mut lines = t.lines();
    assert_eq!(lines.next(), Some("start"), "row {row}");
    let lines: Vec<&str> = lines.collect();
    for (pid, n) in hands {
        let theirs: Vec<&str> = lines
            .iter()
            .filter(|l| l.strip_prefix(pid).is_some_and(|r| r.starts_with('-')))
            .copied()
            .collect();
        let want: Vec<String> = (0..*n).rev().map(|i| format!("{pid}-{i}")).collect();
        assert!(theirs == want, "row {row}: every line of {pid}'s, once");
    }
    let all: u64 = hands.iter().map(|(_, n)| n).sum();
    assert_eq!(lines.len() as u64, all, "row {row}: and nothing else");
}

/// People and agents write without a pause while their folder is moved back and forth. Every move
/// gets through: no more calls go into a doc ahead of it than were already waiting there when it
/// asked, one per hand but the one inside (counted in the lock's queue, no clock). Nothing written is
/// lost or there twice, no call is refused, and every doc is at one key alone, the open ones too.
/// Printed: how long the moves took, and the longest anybody waited.
#[test]
fn nobody_notices_a_move_while_typing() {
    // an odd number, so that the last place isn't the first one
    const MOVES: usize = 61;
    let hands: [(usize, &str); 6] = [
        (0, "ann"),
        (0, "ben"),
        (0, "bot-a"),
        (1, "cy"),
        (2, "bot-b"),
        (2, "bot-c"),
    ];
    // K2's group of 32 changes; its time bound out of the way, so that only the writing closes groups
    let r = Rig::with("move-typing", grouped_as(32, 10_000));
    let sessions: Vec<Arc<Session>> = (0..3).map(|i| r.add(&format!("a/{i}.md"))).collect();
    for i in 3..40 {
        r.add(&format!("a/sub/{i}.md"));
    }
    let of = |d: usize| hands.iter().filter(move |(x, _)| *x == d).count() as u64;
    let done: Vec<AtomicU64> = hands.iter().map(|_| AtomicU64::new(0)).collect();
    let (stop, wrong) = (AtomicBool::new(false), Mutex::new(Vec::new()));
    let mut took = Vec::new();
    let mut most = 0;
    // (the disk's waits, the lines, the moves' own waits on this store, and every store's in the
    // process) before and after each part
    let mut parts = [(0, 0, 0, 0); 3];
    passed::take();
    let typed: Vec<(u64, Duration)> = std::thread::scope(|t| {
        let running: Vec<_> = hands
            .iter()
            .zip(&done)
            .map(|((d, pid), done)| {
                let s = &sessions[*d];
                let c = join_hand(s, pid);
                let pid = pid.to_string();
                let (stop, wrong) = (&stop, &wrong);
                t.spawn(move || Hand { s, pid, c, done }.write(stop, wrong))
            })
            .collect();
        let now = || {
            let (syncs, forced) = r.store.syncs_for_tests();
            let lines = done.iter().map(|d| d.load(Ordering::SeqCst)).sum::<u64>();
            // the process's count beside it: rows run beside this one make their own
            let everywhere = DocStore::forced_in_process_for_tests();
            (syncs, lines, forced, everywhere)
        };
        // the same writing without moves first: how often it waits for the disk alone
        parts[0] = now();
        for _ in 0..MOVES {
            all_write_on(&done, 2, &wrong);
        }
        parts[1] = now();
        for i in 0..MOVES {
            all_write_on(&done, 2, &wrong);
            let (from, to) = [("a", "b"), ("b", "a")][i % 2];
            let at = Instant::now();
            let out = r.mv(from, to);
            took.push(at.elapsed());
            let past = passed::take();
            let say = |what: String| wrong.lock().unwrap().push(what);
            if !matches!(out, MoveAnswer::Moved { docs: 40, .. }) {
                say(format!("move {i}: it gets its turn: {out:?}"));
            }
            for (k, calls) in past {
                let name = k.path.rsplit('/').next().unwrap();
                let d = name.trim_end_matches(".md").parse::<usize>().unwrap();
                most = most.max(calls);
                if calls > of(d).saturating_sub(1) {
                    let here = of(d);
                    say(format!(
                        "move {i}: {calls} calls passed it at {k:?}, of {here} hands"
                    ));
                }
            }
            for (d, s) in sessions.iter().enumerate() {
                let (is, want) = (s.status().unwrap().key, key(&format!("{to}/{d}.md")));
                if is != want {
                    say(format!("move {i}: an open doc knows its key: {is:?}"));
                }
            }
            if !wrong.lock().unwrap().is_empty() {
                break;
            }
        }
        parts[2] = now();
        stop.store(true, Ordering::SeqCst);
        running.into_iter().map(|h| h.join().unwrap()).collect()
    });
    took.sort_unstable();
    let per = |a: (u64, u64, u64, u64), b: (u64, u64, u64, u64)| {
        (b.0 - a.0) as f64 * 1000.0 / (b.1 - a.1).max(1) as f64
    };
    // this store's moves alone; the process's count meanwhile is printed, not held
    let forced = parts[2].2 - parts[1].2;
    let everywhere = parts[2].3 - parts[1].3;
    let people = hands
        .iter()
        .zip(&typed)
        .filter(|((_, p), _)| !p.starts_with("bot"));
    let person = people.map(|(_, (_, l))| *l).max().unwrap();
    println!(
        "MOVE-TYPING | the disk waited for {:.1} times a 1,000 lines without moves, {:.1} with them; \
         the moves made {forced} waits of their own (this store; {everywhere} in the whole process \
         meanwhile); a person's longest line {person:?} (250 ms \
         on a quiet disk; printed, not held)",
        per(parts[0], parts[1]),
        per(parts[1], parts[2])
    );
    let written: u64 = typed.iter().map(|(n, _)| n).sum();
    let waited = typed.iter().map(|(_, l)| *l).max().unwrap();
    println!(
        "MOVE-TYPING | {} moves of 40 docs, {} hands, {written} lines: at most {most} calls passed a \
         move; a move {:?}, the longest {:?}; the longest wait of a line {waited:?}",
        took.len(),
        hands.len(),
        took[took.len() / 2],
        took[took.len() - 1],
    );
    let wrong = wrong.into_inner().unwrap();
    assert!(wrong.is_empty(), "row: {wrong:?}");
    assert_eq!(took.len(), MOVES, "control");
    assert_eq!(
        forced, 0,
        "row: a move made a wait for the disk of its own while others wrote"
    );
    assert_eq!(r.keys("b").len(), 40);
    assert_eq!(r.keys("a"), [""; 0], "row: none under the old key");
    for (d, s) in sessions.iter().enumerate() {
        let there = r.m.get(&key(&format!("b/{d}.md")));
        assert!(
            there.is_some_and(|x| Arc::ptr_eq(&x, s)),
            "row: the open doc is the one at its new key"
        );
        let theirs: Vec<(&str, u64)> = hands
            .iter()
            .zip(&typed)
            .filter(|((x, _), _)| *x == d)
            .map(|((_, pid), (n, _))| (*pid, *n))
            .collect();
        all_there(&format!("doc {d}"), s, &theirs);
    }
    r.m.release().unwrap();
    let _ = std::fs::remove_dir_all(&r.d);
}

/// An any-file doc whose agent writes it again and again: its folder's move gets through as well.
#[test]
fn a_move_gets_its_turn_at_an_any_file_doc() {
    const MOVES: usize = 21;
    let r = Rig::new("move-typing-any");
    let b =
        r.m.open_blob(Arc::new(AnyFile), &key("a/x.bin"), Some(&mut &b"0"[..]))
            .unwrap();
    let bot = |pid: &str| {
        let p = Participant::new(pid, pid, "#123456", ParticipantKind::Agent, "cli");
        b.join(p, Stay::Held).unwrap().conn
    };
    let (writer, reader) = (bot("bot-a"), bot("bot-b"));
    let done = [AtomicU64::new(0), AtomicU64::new(0)];
    let (stop, wrong) = (AtomicBool::new(false), Mutex::new(Vec::new()));
    std::thread::scope(|t| {
        t.spawn(|| {
            while !stop.load(Ordering::SeqCst) {
                let at = b.status().unwrap().version;
                let n = done[0].fetch_add(1, Ordering::SeqCst);
                if let Err(e) = b.write_bytes(writer, format!("{n}").as_bytes(), at) {
                    wrong.lock().unwrap().push(format!("write {n}: {e:?}"));
                    break;
                }
            }
        });
        t.spawn(|| {
            while !stop.load(Ordering::SeqCst) {
                if let Err(e) = b.read(reader) {
                    wrong.lock().unwrap().push(format!("read: {e:?}"));
                    break;
                }
                done[1].fetch_add(1, Ordering::SeqCst);
            }
        });
        passed::take();
        for i in 0..MOVES {
            all_write_on(&done, 2, &wrong);
            let (from, to) = [("a", "b"), ("b", "a")][i % 2];
            let out = r.mv(from, to);
            // two hands: one inside, one waiting
            let past: u64 = passed::take().iter().map(|(_, n)| n).sum();
            let there = b.status().unwrap().key == key(&format!("{to}/x.bin"));
            if !matches!(out, MoveAnswer::Moved { docs: 1, .. }) || past > 1 || !there {
                let what = format!("move {i}: {out:?}, {past} calls passed it, there: {there}");
                wrong.lock().unwrap().push(what);
                break;
            }
        }
        stop.store(true, Ordering::SeqCst);
    });
    let wrong = wrong.into_inner().unwrap();
    assert!(wrong.is_empty(), "row: {wrong:?}");
    r.m.release().unwrap();
    let _ = std::fs::remove_dir_all(&r.d);
}

/// Two who move at once while others write: each their own folder, every move gets through; then both
/// the same folder to the same place, and one of them finds it moved.
#[test]
fn two_movers_at_once_both_get_through() {
    const MOVES: usize = 21;
    let r = Rig::new("move-two");
    let hands = [("a", "ann"), ("a", "bot-a"), ("x", "ben"), ("x", "bot-b")];
    let a = r.add("a/0.md");
    let x = r.add("x/0.md");
    for i in 1..10 {
        r.add(&format!("a/{i}.md"));
        r.add(&format!("x/{i}.md"));
    }
    let done: Vec<AtomicU64> = hands.iter().map(|_| AtomicU64::new(0)).collect();
    let (stop, wrong) = (AtomicBool::new(false), Mutex::new(Vec::new()));
    let at_once = std::sync::Barrier::new(2);
    let typed: Vec<(u64, Duration)> = std::thread::scope(|t| {
        let running: Vec<_> = hands
            .iter()
            .zip(&done)
            .map(|((f, pid), done)| {
                let s = if *f == "a" { &a } else { &x };
                let c = join_hand(s, pid);
                let pid = pid.to_string();
                let (stop, wrong) = (&stop, &wrong);
                t.spawn(move || Hand { s, pid, c, done }.write(stop, wrong))
            })
            .collect();
        let movers: Vec<_> = [("a", "b"), ("x", "y")]
            .into_iter()
            .map(|(one, two)| {
                let (r, done, wrong) = (&r, &done, &wrong);
                t.spawn(move || {
                    for i in 0..MOVES {
                        all_write_on(done, 1, wrong);
                        let (from, to) = [(one, two), (two, one)][i % 2];
                        let out = r.mv(from, to);
                        if !matches!(out, MoveAnswer::Moved { docs: 10, .. }) {
                            let what = format!("{from} to {to}, move {i}: {out:?}");
                            wrong.lock().unwrap().push(what);
                            break;
                        }
                    }
                })
            })
            .collect();
        for m in movers {
            m.join().unwrap();
        }
        // both at once, the same
        let both: Vec<_> = (0..2)
            .map(|_| {
                t.spawn(|| {
                    at_once.wait();
                    moved(&r.mv("b", "c"))
                })
            })
            .collect();
        let mut both: Vec<u64> = both.into_iter().map(|b| b.join().unwrap()).collect();
        both.sort_unstable();
        if both != [0, 10] {
            let what = format!("the same move twice: one moves them, the other none: {both:?}");
            wrong.lock().unwrap().push(what);
        }
        stop.store(true, Ordering::SeqCst);
        running.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let wrong = wrong.into_inner().unwrap();
    assert!(wrong.is_empty(), "row: {wrong:?}");
    assert_eq!((r.keys("c").len(), r.keys("y").len()), (10, 10));
    assert_eq!(a.status().unwrap().key, key("c/0.md"));
    assert_eq!(x.status().unwrap().key, key("y/0.md"));
    let wrote = |i: usize| (hands[i].1, typed[i].0);
    all_there("a's", &a, &[wrote(0), wrote(1)]);
    all_there("x's", &x, &[wrote(2), wrote(3)]);
    r.m.release().unwrap();
    let _ = std::fs::remove_dir_all(&r.d);
}

/// A doc closed and opened again, over and over, with somebody writing in it, while its folder
/// moves: every move gets through, the doc is found at one key or the other, and every line that was
/// answered is there.
#[test]
fn a_move_and_a_closing_doc_leave_each_other_whole() {
    const MOVES: usize = 41;
    let r = Rig::new("move-closing");
    for i in 0..10 {
        r.add(&format!("a/{i}.md"));
    }
    // the doc, wherever it is now
    let open = || loop {
        for at in ["a/0.md", "b/0.md"] {
            match r.m.open(Arc::new(MD), &key(at), None) {
                Ok(s) => return s,
                Err(SessionError::NotFound(_)) => {}
                Err(e) => panic!("row: it opens where it is: {e:?}"),
            }
        }
    };
    let (stop, wrong) = (AtomicBool::new(false), Mutex::new(Vec::new()));
    let done = [AtomicU64::new(0), AtomicU64::new(0)];
    let written = std::thread::scope(|t| {
        let writer = t.spawn(|| {
            let mut written = Vec::new();
            let mut n = 0;
            while !stop.load(Ordering::SeqCst) {
                let s = open();
                let p = Participant::new("ann", "ann", "#123456", ParticipantKind::Person, "tab");
                let Ok(j) = s.join(p, Stay::Held) else {
                    continue;
                };
                // (a close ends the session: what it refused isn't there)
                while try_append(&s, j.conn, &format!("ann-{n}")).is_ok() {
                    written.push(format!("ann-{n}"));
                    n += 1;
                    done[0].fetch_add(1, Ordering::SeqCst);
                    if stop.load(Ordering::SeqCst) {
                        break;
                    }
                }
                n += 1;
            }
            written
        });
        t.spawn(|| {
            while !stop.load(Ordering::SeqCst) {
                for at in ["a/0.md", "b/0.md"] {
                    match r.m.close(&key(at), "test") {
                        Ok(true) => {
                            done[1].fetch_add(1, Ordering::SeqCst);
                        }
                        Ok(false) => {}
                        Err(e) => wrong.lock().unwrap().push(format!("a close: {e:?}")),
                    }
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        });
        for i in 0..MOVES {
            all_write_on(&done, 1, &wrong);
            let (from, to) = [("a", "b"), ("b", "a")][i % 2];
            let out = r.mv(from, to);
            if !matches!(out, MoveAnswer::Moved { docs: 10, .. }) {
                wrong.lock().unwrap().push(format!("move {i}: {out:?}"));
                break;
            }
        }
        stop.store(true, Ordering::SeqCst);
        writer.join().unwrap()
    });
    let wrong = wrong.into_inner().unwrap();
    assert!(wrong.is_empty(), "row: {wrong:?}");
    assert_eq!((r.keys("a").len(), r.keys("b").len()), (0, 10));
    let s = r.m.open(Arc::new(MD), &key("b/0.md"), None).unwrap();
    let t = text(&s, join(&s, "reader"));
    let lines: Vec<&str> = t.lines().skip(1).collect();
    assert_eq!(lines, written, "row: every line answered, once, in order");
    r.m.release().unwrap();
    let _ = std::fs::remove_dir_all(&r.d);
}

/// K2's way, stopped at each point, for a folder and for one file: the intent on disk, the folder
/// renamed, the docs moved with the intent's delete in the same step. A power loss after any of them
/// leaves the old keys with the intent, or the new ones without it: never one without the other,
/// also when another doc's group makes the disk wait right after the move's transaction ("in it").
/// A disk that refuses the step moves nothing.
#[test]
fn a_stop_never_parts_the_move_from_the_hosts_own_record_of_it() {
    for (folder, how) in [true, false]
        .into_iter()
        .flat_map(|f| ["before", "in it", "after", "refused"].map(|h| (f, h)))
    {
        let row = format!("{how}, a folder: {folder}");
        let (d, h, layer) = (dir("move-stop"), host(1_000_000), PowerLoss::default());
        let open = |l: &PowerLoss| {
            let path = d.join("docs.redb");
            let s = DocStore::open_on_backend_for_tests(l.clone(), path, grouped_as(1024, 100));
            Rig::over(d.clone(), h.clone(), s.unwrap())
        };
        let r = open(&layer);
        let s = r.add("a/x.md");
        r.add("a/b/y.md");
        r.add("other.md");
        append(&s, join(&s, "ann"), "typed");
        let (ns, name) = INTENT;
        let put = HostOp::Put {
            ns,
            key: name,
            value: b"a -> b",
        };
        r.store.host_batch_durable(&[put]).unwrap();
        // (the host renames the folder here)
        let done = [HostOp::Delete { ns, key: name }];
        let opts = MoveOptions::new().host_ops(&done);
        let go = || match folder {
            true => r.m.move_under("ws", "a", "b", &opts),
            false => r.m.rekey_with(&key("a/x.md"), &key("b/x.md"), &opts),
        };
        let in_it = std::rc::Rc::new(std::cell::RefCell::new(None));
        let image = match how {
            "before" => layer.lose_power(0, true),
            "in it" => {
                // right after the move's transaction, a commit of somebody's that waits for the disk
                // (another doc's group falling due), then the power lost
                let (l, seen, st) = (layer.clone(), in_it.clone(), r.store.clone());
                let look = move || {
                    st.flush().unwrap();
                    *seen.borrow_mut() = Some(l.lose_power(0, true));
                };
                AFTER_MOVE.with(|f| *f.borrow_mut() = Some(Box::new(look)));
                moved(&go().unwrap());
                in_it.borrow_mut().take().expect("control: the hook ran")
            }
            "after" => {
                moved(&go().unwrap());
                layer.lose_power(0, true)
            }
            _ => {
                layer.fail_next_sync();
                let out = go();
                assert!(out.is_err(), "control {row}: refused: {out:?}");
                r.m.tick().unwrap();
                assert_eq!(r.keys("b"), [""; 0], "row {row}: nothing moved");
                assert!(
                    r.m.get(&key("a/x.md")).is_some(),
                    "row {row}: nor in memory"
                );
                layer.lose_power(0, true)
            }
        };
        drop((s, r));
        let r = open(&PowerLoss::from_image(image));
        let old = r.store.host_get(ns, name).unwrap().is_some();
        // (in it: the move's transaction and its host writes together, made durable by the commit
        // somebody made right after)
        let went = matches!(how, "in it" | "after");
        assert_eq!(old, !went, "row {row}: the intent goes with the move");
        let (from, to) = match (went, folder) {
            (false, _) => (vec!["a/b/y.md", "a/x.md"], vec![]),
            (true, true) => (vec![], vec!["b/b/y.md", "b/x.md"]),
            (true, false) => (vec!["a/b/y.md"], vec!["b/x.md"]),
        };
        assert_eq!(
            (r.keys("a"), r.keys("b")),
            (
                from.into_iter().map(str::to_owned).collect::<Vec<_>>(),
                to.into_iter().map(str::to_owned).collect::<Vec<_>>(),
            ),
            "row {row}: the keys are the intent's"
        );
        // and the host finishes what was left, as at its start
        if old {
            let opts = MoveOptions::new().host_ops(&done);
            moved(&r.m.move_under("ws", "a", "b", &opts).unwrap());
            assert_eq!(r.keys("b").len(), 2, "row {row}: finished at the start");
        }
        drop(r);
        let _ = std::fs::remove_dir_all(&d);
    }
}

/// The move is made in the store's group and lets its docs go before the disk has it; a change typed
/// into a moved doc right then is in the group after it. A stop there (the process killed with the
/// power on, or the power lost) keeps the move with the change, or neither: never the change without
/// the move under it. Once `move_under` has answered, a power loss keeps both: the answer means on
/// disk. Both engines. Plants: `barrier-skipped-move` (the move answers before the disk has it),
/// `move-releases-before-its-commit` (the docs let go before the move's commit: the change, made
/// durable by somebody's commit, is on disk without the move).
#[test]
fn a_stop_after_the_release_keeps_the_move_with_what_followed_or_neither() {
    #[allow(unused_mut)]
    let mut paths = vec![("y", OpenOptions::new())];
    #[cfg(feature = "native")]
    paths.push(("n", OpenOptions::new().engine(DocEngine::Native)));
    for (name, o) in paths {
        for when in ["killed", "power lost", "answered"] {
            let row = format!("{name}, {when}");
            let (d, h, layer) = (dir("move-release"), host(1_000_000), PowerLoss::default());
            let open = |l: &PowerLoss| {
                let path = d.join("docs.redb");
                let s = DocStore::open_on_backend_for_tests(l.clone(), path, grouped_as(1024, 100));
                Rig::over(d.clone(), h.clone(), s.unwrap())
            };
            let r = open(&layer);
            let k = key(&format!("a/{name}.md"));
            let s =
                r.m.open_with(Arc::new(MD), &k, Some(b"start\n"), &o)
                    .unwrap();
            let c = join(&s, "ann");
            append(&s, c, "before");
            r.store.flush().unwrap();
            let image = std::rc::Rc::new(std::cell::RefCell::new(None));
            if when != "answered" {
                let (s, l, seen, w) = (s.clone(), layer.clone(), image.clone(), when);
                let st = r.store.clone();
                passed::on_release(move || {
                    // the doc is let go: a change typed now, a commit of somebody's that waits for
                    // the disk, then the stop
                    append(&s, c, "after");
                    st.flush().unwrap();
                    let im = match w {
                        "killed" => l.stopped(),
                        _ => l.lose_power(0, true),
                    };
                    *seen.borrow_mut() = Some(im);
                });
            }
            let out = r.m.move_under("ws", "a", "b", &MoveOptions::new());
            if when == "answered" {
                // the power lost as soon as it answered: nothing of anybody's in between
                moved(&out.unwrap());
                *image.borrow_mut() = Some(layer.lose_power(0, true));
            }
            let img = image
                .borrow_mut()
                .take()
                .expect("control: the stop was made");
            drop((s, r));
            let r = open(&PowerLoss::from_image(img));
            let (at_a, at_b) = (r.keys("a"), r.keys("b"));
            let moved_too = at_b.len() == 1 && at_a.is_empty();
            let at = if moved_too { "b" } else { "a" };
            let k = key(&format!("{at}/{name}.md"));
            let s = r.m.open_with(Arc::new(MD), &k, None, &o).unwrap();
            let t = text(&s, join(&s, "reader"));
            let after = t.contains("after");
            assert!(
                t.contains("before") && (at_a.len() + at_b.len()) == 1,
                "control {row}: the doc, once: {at_a:?} {at_b:?} {t:?}"
            );
            assert!(
                !after || moved_too,
                "row {row}: the change is on disk without the move: {at_a:?} {at_b:?} {t:?}"
            );
            if when == "answered" {
                assert!(
                    moved_too,
                    "row {row}: answered means on disk: {at_a:?} {at_b:?} {t:?}"
                );
            }
            println!(
                "MOVE-STOP | {row}: the move {}, the change {}",
                if moved_too { "kept" } else { "not kept" },
                if after { "kept" } else { "not kept" }
            );
            drop((s, r));
            let _ = std::fs::remove_dir_all(&d);
        }
    }
}

/// A place another doc has: all are named, nothing moves, no write of the host's is done. The caller
/// may have them set aside in the same step: their words go to the answer, and the list says why.
#[test]
fn a_taken_place_is_named_or_made_free_on_the_callers_word() {
    let r = Rig::new("move-taken");
    r.add("a/x.md");
    r.add("a/y.md");
    r.add("a/free.md");
    let there = r.add("b/x.md");
    r.add("b/y.md");
    append(&there, join(&there, "ann"), "a word of b's");
    let (ns, name) = INTENT;
    let put = [HostOp::Put {
        ns,
        key: name,
        value: b"1",
    }];
    let go = |aside: &[DocKey]| {
        let opts = MoveOptions::new().host_ops(&put).aside_first(aside);
        r.m.move_under("ws", "a", "b", &opts).unwrap()
    };
    let all = r.keys("");
    let want = MoveAnswer::Taken {
        keys: vec![key("b/x.md"), key("b/y.md")],
        count: 2,
    };
    let plan = r.m.plan_move("ws", "a", "b").unwrap();
    assert_eq!(
        (plan.docs, plan.taken_count),
        (3, 2),
        "row: the plan says so"
    );
    assert_eq!(go(&[]), want, "row: each is named");
    let left = MoveAnswer::Taken {
        keys: vec![key("b/y.md")],
        count: 1,
    };
    assert_eq!(go(&[key("b/x.md")]), left, "row: the one not named");
    assert_eq!(r.keys(""), all, "row: nothing moved");
    assert_eq!(r.m.docs_aside().unwrap(), [], "row: nor was set aside");
    assert!(r.m.get(&key("b/x.md")).is_some(), "row: nor closed");
    assert_eq!(
        r.store.host_get(ns, name).unwrap(),
        None,
        "row: nor written"
    );

    let MoveAnswer::Moved { docs, aside, .. } = go(&[key("b/x.md"), key("b/y.md")]) else {
        panic!("row: they make room");
    };
    assert_eq!((docs, aside.len()), (3, 2));
    assert_eq!(
        aside[0].unwritten,
        Some(Unwritten::File(b"start\na word of b's\n".to_vec())),
        "row: what was typed there is in the answer"
    );
    assert!(aside.iter().all(|a| a.what == "replaced by a move"));
    let listed = r.m.docs_aside_under("ws", "b/x.md").unwrap();
    assert_eq!(
        listed.len(),
        1,
        "row: the list has it by its place: {listed:?}"
    );
    assert_eq!(r.keys("b"), ["b/free.md", "b/x.md", "b/y.md"]);
    assert!(r.store.host_get(ns, name).unwrap().is_some());
    r.m.release().unwrap();
    let _ = std::fs::remove_dir_all(&r.d);
}

/// A doc whose own row is damaged moves with the others and is named; a copy set aside follows its
/// folder; and a doc busy for long makes the whole answer "busy", soon, with nothing moved.
#[test]
fn a_damaged_doc_moves_along_and_a_busy_one_holds_nobody_up() {
    let r = Rig::new("move-odd");
    for p in ["a/x.md", "a/bad.md", "a/twice.md"] {
        r.add(p);
    }
    let ids = ["a/bad.md", "a/twice.md"].map(|p| r.store.find(&key(p)).unwrap().unwrap());
    let (d, h) = (r.d.clone(), r.h.clone());
    r.m.release().unwrap();
    drop(r);
    for id in ids {
        assert!(damage(&d.join("docs.redb"), "docs", id, How::Garbage) > 0);
    }
    let store = DocStore::open_with(d.join("docs.redb"), grouped_as(1024, 100)).unwrap();
    let r = Rig::over(d, h, store);
    r.m.set_aside(Arc::new(MD), &key("a/twice.md")).unwrap();
    let s = r.add("a/x.md");
    let c = join(&s, "ann");

    let held = Arc::new(std::sync::Barrier::new(2));
    std::thread::scope(|t| {
        let (s, there) = (s.clone(), held.clone());
        t.spawn(move || {
            let g = s.ask_hold().until(Instant::now()).unwrap();
            assert!(g.is_some(), "control: free");
            there.wait();
            std::thread::sleep(Duration::from_millis(900));
            drop(g);
        });
        barrier(&r, &held);
    });

    fn barrier(r: &Rig, held: &std::sync::Barrier) {
        held.wait();
        let from = Instant::now();
        let out = r.mv("a", "b");
        let took = from.elapsed();
        assert_eq!(
            out,
            MoveAnswer::Busy { key: key("a/x.md") },
            "row: it says which"
        );
        assert!(
            took >= Duration::from_millis(200) && took < Duration::from_millis(800),
            "row: soon, not when the doc is free: {took:?}"
        );
        assert_eq!(r.keys("b"), [""; 0], "row: nothing moved");
        // who came after it isn't kept waiting by a move that gave up
        let s = r.m.get(&key("a/x.md")).unwrap();
        let (_, waiting, handed, _, prompt) = s.lock_snapshot_for_tests();
        assert_eq!(
            (waiting, handed, prompt),
            (0, false, 0),
            "row: it left the queue"
        );
    }

    let MoveAnswer::Moved {
        docs, unreadable, ..
    } = r.mv("a", "b")
    else {
        panic!("row: it moves");
    };
    assert_eq!((docs, unreadable), (2, vec![key("b/bad.md")]), "row: named");
    let bad = r.m.open(Arc::new(MD), &key("b/bad.md"), None).map(drop);
    assert!(
        bad.as_ref().is_err_and(|e| e.report().id() == "MPC-E503"),
        "row: it refuses as it did: {bad:?}"
    );
    r.m.set_aside(Arc::new(MD), &key("b/bad.md")).unwrap();
    assert_eq!(
        r.m.docs_aside_under("ws", "b/twice.md").unwrap().len(),
        1,
        "row: the copy set aside before follows its folder"
    );
    assert_eq!(
        append(&s, c, "still here").version,
        2,
        "row: the tab goes on"
    );
    r.m.release().unwrap();
    let _ = std::fs::remove_dir_all(&r.d);
}

/// A folder moved back and forth, as K2 moves one (renamed on disk, then `move_under` with the
/// files, under the host's own lock so that nothing uses the new place in between), while in it
/// its text docs are demoted to any-file docs and promoted back one after another (a native one's
/// demote refused, as always) and an any-file doc is written and its oldest version purged, over
/// and over: the calls that take more than one lock (the purge takes the blob store's lock of its
/// doc, then the session's, then the store's turn). Every move gets through, each demote and
/// promote lands, each purge takes its version, and every doc ends at one key with its file.
#[test]
fn a_move_beside_a_demote_and_a_purge_leaves_each_whole() {
    const MOVES: usize = 21;
    const TEXTS: usize = 6;
    let r = Rig::new("move-demote-purge");
    let root = r.d.join("ws");
    std::fs::create_dir_all(root.join("a")).unwrap();
    let mut native = Vec::new();
    for i in 0..TEXTS {
        #[allow(unused_mut)]
        let mut o = OpenOptions::new();
        #[cfg(feature = "native")]
        if i % 2 == 1 {
            o = o.engine(DocEngine::Native);
        }
        native.push(i % 2 == 1 && cfg!(feature = "native"));
        let path = format!("a/t{i}.md");
        std::fs::write(root.join(&path), "start\n").unwrap();
        let s =
            r.m.open_file_with(Arc::new(MD), &key(&path), &root.join(&path), &root, &o);
        drop(s.unwrap());
    }
    std::fs::write(root.join("a/x.bin"), "0").unwrap();
    let b = r.m.open_blob_file(
        Arc::new(AnyFile),
        &key("a/x.bin"),
        &root.join("a/x.bin"),
        &root,
    );
    let b = b.unwrap();
    let p = Participant::new("bot-a", "bot-a", "#123456", ParticipantKind::Agent, "cli");
    let cb = b.join(p, Stay::Held).unwrap().conn;
    // the host's own record of where the folder is, held while it moves it
    let folder = std::sync::RwLock::new("a");
    let done = [AtomicU64::new(0), AtomicU64::new(0)];
    let (stop, wrong) = (AtomicBool::new(false), Mutex::new(Vec::new()));
    let say = |what: String| wrong.lock().unwrap().push(what);
    let (demoted, promoted, refused) = std::thread::scope(|t| {
        let switching = t.spawn(|| {
            let mut blob = [false; TEXTS];
            let (mut demoted, mut promoted, mut refused) = (0, 0, 0);
            let mut n = 0;
            while !stop.load(Ordering::SeqCst) {
                let i = n % TEXTS;
                n += 1;
                let at = folder.read().unwrap();
                let name = format!("{}/t{i}.md", *at);
                let (k, path) = (key(&name), root.join(&name));
                let out = match blob[i] {
                    false => {
                        r.m.demote_text_file(Arc::new(MD), Arc::new(AnyFile), &k, &path, &root)
                            .map(drop)
                    }
                    true => {
                        r.m.promote_blob_file(Arc::new(MD), &k, &path, &root)
                            .map(drop)
                    }
                };
                drop(at);
                match (out, native[i]) {
                    (Ok(()), false) => {
                        blob[i] = !blob[i];
                        if blob[i] {
                            demoted += 1;
                        } else {
                            promoted += 1;
                        }
                    }
                    (Err(SessionError::NativeNoTier0 { .. }), true) => refused += 1,
                    (out, _) => {
                        say(format!("{name} (native {}): {out:?}", native[i]));
                        break;
                    }
                }
                done[0].fetch_add(1, Ordering::SeqCst);
            }
            (demoted, promoted, refused)
        });
        t.spawn(|| {
            let mut n = 0u64;
            while !stop.load(Ordering::SeqCst) {
                n += 1;
                let at = folder.read().unwrap();
                let step = || -> Result<(), SessionError> {
                    let now = b.status()?.version;
                    b.write_bytes(cb, format!("{n}").as_bytes(), now)?;
                    let cur = b.status()?.version;
                    let old = b.versions(cb)?.into_iter().map(|(v, x)| (v, x.redacted));
                    let old = old
                        .filter(|(v, gone)| *v != cur && !gone)
                        .map(|(v, _)| v)
                        .min();
                    if let Some(v) = old {
                        b.purge(cb, Some(v))?;
                        let gone = b.versions(cb)?.iter().any(|(x, e)| *x == v && e.redacted);
                        if !gone {
                            say(format!("purge {n}: version {v:?} is still there"));
                        }
                    }
                    Ok(())
                };
                let out = step();
                drop(at);
                if let Err(e) = out {
                    say(format!("write and purge {n}: {e:?}"));
                    break;
                }
                done[1].fetch_add(1, Ordering::SeqCst);
            }
        });
        for i in 0..MOVES {
            all_write_on(&done, 1, &wrong);
            if !wrong.lock().unwrap().is_empty() {
                break;
            }
            let (from, to) = [("a", "b"), ("b", "a")][i % 2];
            let mut at = folder.write().unwrap();
            let (old, new) = (root.join(from), root.join(to));
            std::fs::rename(&old, &new).unwrap();
            let opts = MoveOptions::new().files(&old, &new);
            let out = r.m.move_under("ws", from, to, &opts);
            *at = to;
            drop(at);
            let there = b
                .status()
                .is_ok_and(|s| s.key == key(&format!("{to}/x.bin")));
            let all =
                matches!(&out, Ok(MoveAnswer::Moved { docs, .. }) if *docs == TEXTS as u64 + 1);
            if !all || !there {
                say(format!(
                    "move {i}: {out:?}, the any-file doc there: {there}"
                ));
                break;
            }
        }
        stop.store(true, Ordering::SeqCst);
        switching.join().unwrap()
    });
    println!(
        "MOVE-DEMOTE-PURGE | {MOVES} moves; {demoted} demotes, {promoted} promotes, {refused} native \
         demotes refused; {} writes and purges",
        done[1].load(Ordering::SeqCst)
    );
    let wrong = wrong.into_inner().unwrap();
    assert!(wrong.is_empty(), "row: {wrong:?}");
    assert!(
        demoted > 0 && done[1].load(Ordering::SeqCst) > 0,
        "control: both ran"
    );
    let last = ["b", "a"][(MOVES - 1) % 2];
    assert_eq!(
        r.keys(last).len(),
        TEXTS + 1,
        "row: every doc at its new key"
    );
    assert_eq!(
        r.keys(["a", "b"][(MOVES - 1) % 2]),
        [""; 0],
        "row: none at the old"
    );
    for i in 0..TEXTS {
        let file = root.join(format!("{last}/t{i}.md"));
        assert!(file.is_file(), "row: t{i}'s file is at the new place");
    }
    r.m.release().unwrap();
    let _ = std::fs::remove_dir_all(&r.d);
}

/// The folder renamed on disk, then its docs: each open one writes to its file's new place, takes a
/// save made there in, and never makes the old one again. A text doc and an any-file one.
#[test]
fn an_open_docs_file_is_the_one_at_the_new_place() {
    let r = Rig::new("move-files");
    let root = r.d.join("ws");
    let at = |p: &str| root.join(p);
    std::fs::create_dir_all(at("a/sub")).unwrap();
    std::fs::write(at("a/sub/x.md"), "one\n").unwrap();
    std::fs::write(at("a/y.bin"), "any\n").unwrap();
    let s =
        r.m.open_file(Arc::new(MD), &key("a/sub/x.md"), &at("a/sub/x.md"), &root)
            .unwrap();
    let b =
        r.m.open_blob_file(Arc::new(AnyFile), &key("a/y.bin"), &at("a/y.bin"), &root)
            .unwrap();
    let c = join(&s, "ann");
    let cb = b
        .join(
            Participant::new("ann", "ann", "#1", ParticipantKind::Person, "tab"),
            Stay::Held,
        )
        .unwrap()
        .conn;
    append(&s, c, "typed before");
    std::fs::rename(at("a"), at("b")).unwrap();
    let (from, to) = (at("a"), at("b"));
    let opts = MoveOptions::new().files(&from, &to);
    moved(&r.m.move_under("ws", "a", "b", &opts).unwrap());
    append(&s, c, "typed after");
    s.flush(c).unwrap();
    let read = |p: &str| std::fs::read_to_string(at(p)).unwrap();
    assert_eq!(read("b/sub/x.md"), "one\ntyped before\ntyped after\n");
    let v = b.status().unwrap().version;
    b.write_bytes(cb, b"any two\n", v).unwrap();
    b.flush(cb).unwrap();
    assert_eq!(read("b/y.bin"), "any two\n");
    assert!(!at("a").exists(), "row: the old place stays gone");
    // a save made at the new place
    r.h.now.fetch_add(10_000, Ordering::SeqCst);
    std::fs::write(at("b/sub/x.md"), "one\ntyped before\ntyped after\nsaved\n").unwrap();
    r.m.tick().unwrap();
    s.file_changed().unwrap();
    assert!(text(&s, c).ends_with("saved\n"), "row: taken in");
    // one that opens it again finds the same doc
    let again =
        r.m.open_file(Arc::new(MD), &key("b/sub/x.md"), &at("b/sub/x.md"), &root);
    assert!(Arc::ptr_eq(&again.unwrap(), &s), "row: one doc, one file");
    r.m.release().unwrap();
    let _ = std::fs::remove_dir_all(&r.d);
}

/// A move whose commit the disk refuses, in the process (no stop): the call answers the store's
/// error, and each open doc, a text one and an any-file one, is back at its old key and its file's
/// old path, the key the manager finds it by. When a call holds each doc for longer than the move
/// waits for one (`BUSY_AFTER`), the move doesn't wait for it: it takes the doc out, and the
/// manager has nothing at either key. Once that call ends the doc refuses, it leaves the manager's
/// list of such docs at the next tick, and the doc's next open is at the old key with the old
/// path. After the tick the store is back at the old keys, the text doc writes its old file, and
/// the move can be made again. Plant: `unmove-puts-back-only` (the manager's entry goes back to the
/// old key while the held doc keeps the new one).
#[test]
fn a_move_the_disk_refuses_leaves_each_doc_with_the_manager_at_its_old_key() {
    let hold = BUSY_AFTER * 8;
    for held in [false, true] {
        let row = if held {
            "each doc held past the move's wait"
        } else {
            "nothing in the docs"
        };
        let (d, h, layer) = (dir("move-refused"), host(1_000_000), PowerLoss::default());
        let path = d.join("docs.redb");
        let st = DocStore::open_on_backend_for_tests(layer.clone(), path, grouped_as(1024, 100));
        let r = Rig::over(d.clone(), h, st.unwrap());
        let root = r.d.join("ws");
        let at = |p: &str| root.join(p);
        std::fs::create_dir_all(at("a/sub")).unwrap();
        std::fs::write(at("a/sub/x.md"), "one\n").unwrap();
        std::fs::write(at("a/y.bin"), "any\n").unwrap();
        let (xa, xb, ya, yb) = (
            key("a/sub/x.md"),
            key("b/sub/x.md"),
            key("a/y.bin"),
            key("b/y.bin"),
        );
        let s =
            r.m.open_file(Arc::new(MD), &xa, &at("a/sub/x.md"), &root)
                .unwrap();
        let b =
            r.m.open_blob_file(Arc::new(AnyFile), &ya, &at("a/y.bin"), &root)
                .unwrap();
        append(&s, join(&s, "ann"), "typed before");
        r.store.flush().unwrap();
        // (the host renames the folder, then the move, whose commit the disk refuses)
        std::fs::rename(at("a"), at("b")).unwrap();
        let (from, to) = (at("a"), at("b"));
        let holder = Arc::new(Mutex::new(None));
        if held {
            let (s, b, holder) = (s.clone(), b.clone(), holder.clone());
            passed::on_release(move || {
                // every doc given back: a call takes each, before the move's wait for the disk
                // fails, and keeps it for longer than the move waits for a doc
                let there = Arc::new(std::sync::Barrier::new(2));
                let here = there.clone();
                let t = std::thread::spawn(move || {
                    let long = Instant::now() + Duration::from_secs(5);
                    let g = s.ask_hold().until(long).unwrap();
                    let gb = b.ask_hold().until(long).unwrap();
                    assert!(g.is_some() && gb.is_some(), "control: free");
                    here.wait();
                    std::thread::sleep(hold);
                    drop((g, gb));
                });
                there.wait();
                *holder.lock().unwrap() = Some(t);
            });
        }
        layer.fail_next_sync();
        let started = Instant::now();
        let out =
            r.m.move_under("ws", "a", "b", &MoveOptions::new().files(&from, &to));
        let took = started.elapsed();
        assert!(
            out.as_ref()
                .is_err_and(|e| e.to_string().contains("planted sync failure")),
            "control {row}: the disk refused the move: {out:?}"
        );
        assert_eq!(
            holder.lock().unwrap().is_some(),
            held,
            "control {row}: the docs were held as asked"
        );
        assert!(
            r.m.get(&xb).is_none() && r.m.get_blob(&yb).is_none(),
            "control {row}: the manager has nothing at the new keys"
        );
        // before the tick: what the manager has at the old key is at that key, with that path
        let at_old = r.m.get(&xa).map(|x| x.key_and_file_for_tests());
        let at_old_b = r.m.get_blob(&ya).map(|x| x.key_and_file_for_tests());
        let out_of_it = r.m.retired_for_tests();
        println!(
            "MOVE-REFUSED | {row}: took {took:?}; at the old keys {at_old:?} {at_old_b:?}; taken out {out_of_it}"
        );
        let one_key = |got: &Option<(DocKey, Option<PathBuf>)>, k: &DocKey, p: &str| match got {
            None => true,
            Some((gk, gf)) => gk == k && *gf == Some(at(p)),
        };
        assert!(
            one_key(&at_old, &xa, "a/sub/x.md") && one_key(&at_old_b, &ya, "a/y.bin"),
            "row {row}: the doc and the manager on one key: what the manager has at the old key \
             is at it, with the file's old path: {at_old:?} {at_old_b:?}"
        );
        if held {
            assert!(
                at_old.is_none() && at_old_b.is_none() && out_of_it == 2 && took < hold,
                "row {row}: the move doesn't wait for the held docs, it takes them out: {took:?}"
            );
        } else {
            let same = r.m.get(&xa).is_some_and(|x| Arc::ptr_eq(&x, &s))
                && r.m.get_blob(&ya).is_some_and(|x| Arc::ptr_eq(&x, &b));
            assert!(
                same && out_of_it == 0,
                "row {row}: each doc is back where it was"
            );
        }
        // the held calls end; the host puts its folder back; the tick reopens the store at its
        // last durable state
        let t = holder.lock().unwrap().take();
        if let Some(t) = t {
            t.join().unwrap();
        }
        std::fs::rename(at("b"), at("a")).unwrap();
        r.m.tick().unwrap();
        assert_eq!(
            r.m.retired_for_tests(),
            0,
            "row {row}: the docs taken out leave once their calls have ended"
        );
        if held {
            let (k, kb) = (s.key(), b.key());
            assert!(
                k.as_ref().is_err_and(|e| e.report().id() == "MPC-E528")
                    && kb.as_ref().is_err_and(|e| e.report().id() == "MPC-E528"),
                "row {row}: a doc taken out refuses once its call has ended: {k:?} {kb:?}"
            );
        }
        assert_eq!(
            (r.keys("a"), r.keys("b")),
            (vec!["a/sub/x.md".to_owned(), "a/y.bin".to_owned()], vec![]),
            "row {row}: the store has the old keys"
        );
        // each doc's next use: at the old key, with its file's old path
        let s =
            r.m.open_file(Arc::new(MD), &xa, &at("a/sub/x.md"), &root)
                .unwrap();
        let b =
            r.m.open_blob_file(Arc::new(AnyFile), &ya, &at("a/y.bin"), &root)
                .unwrap();
        assert_eq!(
            (s.key_and_file_for_tests(), b.key_and_file_for_tests()),
            (
                (xa.clone(), Some(at("a/sub/x.md"))),
                (ya.clone(), Some(at("a/y.bin")))
            ),
            "row {row}: each doc's next use is at the old key, with the old path"
        );
        let c = join(&s, "ann");
        append(&s, c, "typed after");
        s.flush(c).unwrap();
        assert_eq!(
            std::fs::read_to_string(at("a/sub/x.md")).unwrap(),
            "one\ntyped before\ntyped after\n",
            "row {row}: the text doc writes its old file"
        );
        assert!(!at("b").exists(), "row {row}: and makes no new one");
        // and the move goes through when made again
        std::fs::rename(at("a"), at("b")).unwrap();
        let opts = MoveOptions::new().files(&from, &to);
        assert_eq!(moved(&r.m.move_under("ws", "a", "b", &opts).unwrap()), 2);
        assert_eq!(
            (s.key().unwrap(), b.key().unwrap()),
            (xb, yb),
            "row {row}: made again, it moves"
        );
        r.m.release().unwrap();
        drop((s, b, r));
        let _ = std::fs::remove_dir_all(&d);
    }
}

/// How long everybody else waits: 1, 10, 1,000 and 10,000 docs, a tenth of them open (at most 100).
/// The bar is 100 ms for 1,000 (`docs/SESSIONS.md`). By hand: a timing; the measures part runs its
/// two smallest points once (`MEASURE_SMALL`).
#[test]
#[ignore = "how long a move holds everybody, timed: in release on one node, run by name; the measures part once, small: tools/tests/full.sh"]
fn move_timing() {
    let points = [1u64, 10, 1_000, 10_000];
    for &n in &points[..if crate::differential::small() { 2 } else { 4 }] {
        let r = Rig::new("move-time");
        let open = (n / 10).clamp(1, 100);
        let mut kept = Vec::new();
        for i in 0..n {
            let s = r.add(&format!("a/{i}.md"));
            match i < open {
                true => kept.push(s),
                false => {
                    drop(s);
                    r.m.close(&key(&format!("a/{i}.md")), "test").unwrap();
                }
            }
        }
        let mut took = Vec::new();
        for i in 0..9 {
            let (from, to) = [("a", "b"), ("b", "a")][i % 2];
            let at = Instant::now();
            assert_eq!(moved(&r.mv(from, to)), n);
            took.push(at.elapsed());
        }
        took.sort_unstable();
        println!(
            "MOVE | {n} docs, {open} open | middle {:?}, longest {:?}",
            took[4], took[8]
        );
        r.m.release().unwrap();
        let _ = std::fs::remove_dir_all(&r.d);
    }
}

/// The same with a real file behind every open doc, and what comes after it: each file's first look
/// (`Session::check_disk`) beside one before the move and the next one, the first tick, and the
/// first change written back. By hand: a timing; the measures part runs its smallest point once
/// (`MEASURE_SMALL`).
#[test]
#[ignore = "a move with real files, timed: in release on one node, run by name; the measures part once, small: tools/tests/full.sh"]
fn move_timing_with_files() {
    let points = [(1_000u64, 8 << 10), (1_000, 900 << 10), (10_000, 8 << 10)];
    for &(n, bytes) in &points[..if crate::differential::small() { 1 } else { 3 }] {
        let r = Rig::new("move-files-time");
        let root = r.d.join("ws");
        std::fs::create_dir_all(root.join("a")).unwrap();
        let body = "a line of some words in a file\n".repeat(bytes / 31);
        let open: Vec<_> = (0..100)
            .map(|i| {
                let path = format!("a/{i}.md");
                let file = root.join(&path);
                std::fs::write(&file, &body).unwrap();
                let s = r.m.open_file(Arc::new(MD), &key(&path), &file, &root);
                let s = s.unwrap();
                let c = join(&s, "ann");
                append(&s, c, "typed");
                s.flush(c).unwrap();
                (s, c)
            })
            .collect();
        for i in 100..n {
            drop(r.add(&format!("a/{i}.md")));
            r.m.close(&key(&format!("a/{i}.md")), "test").unwrap();
        }
        let timed = |f: &dyn Fn()| {
            let at = Instant::now();
            f();
            at.elapsed()
        };
        // the middle one and the longest of the hundred
        let each = |f: &dyn Fn(&Session, ConnId)| {
            let mut t: Vec<_> = open.iter().map(|(s, c)| timed(&|| f(s, *c))).collect();
            t.sort_unstable();
            format!(
                "{:?} (longest {:?}, all {:?})",
                t[50],
                t[99],
                t.iter().sum::<Duration>()
            )
        };
        let look = |s: &Session, _| drop(s.check_disk().unwrap());
        // (a look right after a write has to read: its file time can't tell yet)
        std::thread::sleep(Duration::from_secs(3));
        each(&look);
        let before = each(&look);
        let tick_before = timed(&|| drop(r.m.tick().unwrap()));
        let mut took = Vec::new();
        for i in 0..9 {
            let (from, to) = [("a", "b"), ("b", "a")][i % 2];
            let (old, new) = (root.join(from), root.join(to));
            std::fs::rename(&old, &new).unwrap();
            let opts = MoveOptions::new().files(&old, &new);
            took.push(timed(&|| {
                assert_eq!(moved(&r.m.move_under("ws", from, to, &opts).unwrap()), n)
            }));
        }
        took.sort_unstable();
        let (first, second) = (each(&look), each(&look));
        let tick_after = timed(&|| drop(r.m.tick().unwrap()));
        let write = each(&|s, c| {
            append(s, c, "after");
            s.flush(c).unwrap();
        });
        println!(
            "MOVE | {n} docs, 100 open, files of {} KiB | middle {:?}, longest {:?}\n\
             MOVE |   a look: before {before}\n\
             MOVE |   the first after {first}\n\
             MOVE |   the next {second}\n\
             MOVE |   a tick: before {tick_before:?}, after {tick_after:?}\n\
             MOVE |   a change written back after {write}",
            bytes >> 10,
            took[4],
            took[8]
        );
        assert!(root.join("b/7.md").exists() && !root.join("a").exists());
        for (s, c) in &open {
            assert!(text(s, *c).ends_with("after\n"));
        }
        r.m.release().unwrap();
        let _ = std::fs::remove_dir_all(&r.d);
    }
}
