//! One file, one session (`open_files.rs`): a file open as one doc is refused under any other
//! key, by whatever name it is reached, and a file nobody has open never is. Plants
//! (`MPC_BETA_PLANT`), each caught at its row's assert: `one-file-many-sessions` (no file is
//! anybody's, as it was), `one-file-refused-late` (refused once the doc is made),
//! `open-files-by-identity-alone` (the name isn't asked), `open-files-trusts-the-identity` (an
//! identity written down is taken for the file's), `open-files-keeps-a-closed-entry` (a closed
//! session keeps its entry while somebody holds it).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Barrier};

use super::disk::hook::{self, Use};
use super::open_files::{hook as look_hook, looks};
use super::*;
use crate::blob::{BlobConfig, BlobStore};
use crate::doc::Neutral;
use crate::store::{CommitInterrupt, DocKey, DocStore, BLOB_DOC_PACK, INTERRUPT_COMMIT};

/// The clock, and how many `DiskError`s the host was told.
struct H(AtomicU64, AtomicU64);

impl Host for H {
    fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
        Rights::full().with_owner(true)
    }
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
    fn on_event(&self, e: &AuditEvent) {
        if matches!(e, AuditEvent::DiskError { .. }) {
            self.1.fetch_add(1, Ordering::SeqCst);
        }
    }
}

const MD: TextFilePack = TextFilePack::new("markdown", 1 << 20);
/// Text, a grid and bytes alike.
const CONTENT: &[u8] = b"id,city\nk1,Oslo\n";

struct Fx {
    dir: PathBuf,
    ws: PathBuf,
    host: Arc<H>,
    store: Arc<DocStore>,
    mgr: SessionManager,
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = self.mgr.release();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// No limit on the edit rate: the write-back row edits in a loop.
fn config() -> Config {
    Config {
        edit_rate_per_s: 1_000_000,
        edit_burst: 1_000_000,
        ..Config::default()
    }
}

fn fx(tag: &str) -> Fx {
    let name = format!("k2mb-one-file-{tag}-{}", std::process::id());
    let dir = std::env::temp_dir().join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("ws")).unwrap();
    let ws = fs::canonicalize(dir.join("ws")).unwrap();
    let host = Arc::new(H(AtomicU64::new(1_000_000), AtomicU64::new(0)));
    let store = Arc::new(DocStore::open(dir.join("docs.redb")).unwrap());
    let h = host.clone();
    let blobs = BlobStore::open(
        store.clone(),
        dir.join("blobs"),
        BlobConfig::default(),
        Arc::new(move || h.now_ms()),
    )
    .unwrap();
    let mgr = SessionManager::new(store.clone(), host.clone(), config());
    Fx {
        dir,
        ws,
        host,
        store,
        mgr: mgr.with_blob_store(Arc::new(blobs)),
    }
}

fn key(p: &str) -> DocKey {
    DocKey {
        space: "ws".into(),
        path: p.into(),
    }
}

fn person(pid: &str) -> Participant {
    Participant::new(pid, pid, "#123456", ParticipantKind::Person, "tab")
}

/// What a file opens as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Text,
    Grid,
    Any,
}

const KINDS: [Kind; 3] = [Kind::Text, Kind::Grid, Kind::Any];

/// An open doc, kept as a host keeps it.
#[derive(Clone)]
enum Doc {
    Live(Arc<Session>),
    Any(Arc<BlobSession>),
}

impl Doc {
    fn live(&self) -> &Arc<Session> {
        match self {
            Doc::Live(s) => s,
            Doc::Any(_) => panic!("control: a live doc"),
        }
    }
}

type R = super::error::Result<Doc>;

impl Fx {
    fn write(&self, name: &str) -> PathBuf {
        let p = self.ws.join(name);
        fs::write(&p, CONTENT).unwrap();
        p
    }

    fn open(&self, k: &str, p: &Path, kind: Kind) -> R {
        let k = key(k);
        match kind {
            Kind::Text => self
                .mgr
                .open_file(Arc::new(MD), &k, p, &self.ws)
                .map(Doc::Live),
            Kind::Grid => self
                .mgr
                .open_file(Arc::new(grid_pack::GridLite), &k, p, &self.ws)
                .map(Doc::Live),
            Kind::Any => self
                .mgr
                .open_blob_file(Arc::new(AnyFile), &k, p, &self.ws)
                .map(Doc::Any),
        }
    }

    fn text(&self, k: &str, p: &Path) -> Arc<Session> {
        self.open(k, p, Kind::Text).unwrap().live().clone()
    }

    fn stored(&self, k: &str) -> bool {
        self.store.find(&key(k)).unwrap().is_some()
    }
}

/// `r` is the refusal for a file open as `theirs`; its message and report name no doc.
fn taken(r: R, theirs: &str, what: &str) {
    let e = match r {
        Ok(_) => panic!("row: {what}: a second session on one file"),
        Err(e) => e,
    };
    assert_eq!(
        e,
        SessionError::AlreadyOpen { doc: key(theirs) },
        "row: {what}: refused, the host told which doc"
    );
    let r = e.report();
    assert_eq!((r.id(), r.exit()), ("MPC-E416", 4), "row: {what}");
    for said in [e.to_string(), r.to_json(), r.plain()] {
        assert!(
            !said.contains(theirs),
            "row: {what}: the other doc isn't named: {said}"
        );
    }
}

/// An app's save: written beside the file, then renamed over it, so the file is another one.
fn app_save(p: &Path) {
    let tmp = p.with_file_name("save.tmp");
    fs::write(&tmp, b"id,city\nk1,Bergen\n").unwrap();
    fs::rename(&tmp, p).unwrap();
}

/// Every mix of text, grid and any-file: the second key is refused, before a doc is made for it,
/// and opens once the first is closed. Plants `one-file-many-sessions` and
/// `one-file-refused-late`.
#[test]
fn a_file_open_as_one_doc_is_refused_under_another_key() {
    let mut mixes = 0;
    for (n, a) in KINDS.into_iter().enumerate() {
        for (m, b) in KINDS.into_iter().enumerate() {
            let what = format!("{a:?} then {b:?}");
            let f = fx(&format!("mix-{n}-{m}"));
            let p = f.write("list.csv");
            let first = f.open("first-doc", &p, a).unwrap();
            taken(f.open("second-doc", &p, b), "first-doc", &what);
            assert!(!f.stored("second-doc"), "row: {what}: no doc made for it");
            // its own key as before: the same session
            assert!(f.open("first-doc", &p, a).is_ok(), "row: {what}: its own");
            drop(first);
            f.mgr.close(&key("first-doc"), "row").unwrap();
            let after = f.open("second-doc", &p, b);
            assert!(after.is_ok(), "row: {what}: {:?}", after.err());
            mixes += 1;
        }
    }
    assert_eq!(mixes, 9, "control: every mix ran");
}

/// Another space is another key; the message doesn't say which.
#[test]
fn a_file_open_in_one_space_is_refused_in_another() {
    let f = fx("space");
    let p = f.write("a.md");
    let _a = f.text("a-first-doc", &p);
    let theirs = DocKey {
        space: "other".into(),
        path: "a.md".into(),
    };
    let r = f.mgr.open_file(Arc::new(MD), &theirs, &p, &f.ws);
    taken(r.map(Doc::Live), "a-first-doc", "another space");
}

/// A session with only a watcher in it counts, and so does one with nobody.
#[test]
fn a_watched_doc_counts() {
    let mut f = fx("watcher");
    let mut c = config();
    c.participants_max = 1;
    f.mgr = SessionManager::new(f.store.clone(), f.host.clone(), c);
    let p = f.write("a.md");
    let s = f.text("first-doc", &p);
    let a = s.join(person("a"), Stay::Held).unwrap().conn;
    let w = s.join(person("w"), Stay::Held).unwrap().conn;
    s.leave(a).unwrap();
    let r = s.replace_text(w, TextFilePack::ROOT, "x");
    let watches = matches!(r, Err(SessionError::Watching { .. }));
    assert!(watches, "control: only a watcher is in it: {r:?}");
    taken(f.open("second-doc", &p, Kind::Text), "first-doc", "watched");
    s.leave(w).unwrap();
    taken(f.open("second-doc", &p, Kind::Text), "first-doc", "empty");
}

/// Opens of one file at the same moment, each under its own key: one gets it, the others are
/// refused, and the store holds one doc.
#[test]
fn of_opens_at_once_one_gets_the_file() {
    const AT_ONCE: usize = 6;
    let f = fx("at-once");
    let (mut open, mut opening) = (0, 0);
    for round in 0..20 {
        let p = f.write(&format!("r{round}.md"));
        let start = Barrier::new(AT_ONCE);
        let got: Vec<R> = std::thread::scope(|s| {
            let run = |k: usize| {
                let (f, p, start) = (&f, &p, &start);
                move || {
                    start.wait();
                    f.open(&format!("r{round}-{k}"), p, KINDS[k % 3])
                }
            };
            let all: Vec<_> = (0..AT_ONCE).map(|k| s.spawn(run(k))).collect();
            all.into_iter().map(|t| t.join().unwrap()).collect()
        });
        let won = got.iter().filter(|r| r.is_ok()).count();
        assert_eq!(won, 1, "row: round {round}: one gets the file");
        for r in &got {
            match r {
                Ok(_) => {}
                Err(SessionError::AlreadyOpen { .. }) => open += 1,
                Err(SessionError::FileBusy { .. }) => opening += 1,
                Err(e) => panic!("row: round {round}: refused as taken: {e}"),
            }
        }
        let docs = (0..AT_ONCE).filter(|k| f.stored(&format!("r{round}-{k}")));
        assert_eq!(docs.count(), 1, "row: round {round}: one doc");
    }
    println!("ONE-FILE at once: {open} told it is open, {opening} that it is being opened");
    assert_eq!(open + opening, 20 * (AT_ONCE - 1), "control: every refusal");
}

/// While the first open runs, its doc is made and its file not yet attached: a second key is told
/// to try again, not to go to that doc. Afterwards it is told it is open.
#[test]
fn a_file_still_opening_is_refused_to_try_again() {
    let f = Arc::new(fx("opening"));
    let p = f.write("a.md");
    let seen: Arc<std::sync::Mutex<Option<SessionError>>> = Arc::default();
    let (g, q, out) = (f.clone(), p.clone(), seen.clone());
    // the open's own read, then the attach's: there the first has its entry and its doc
    hook::before(Use::Read, move || {
        hook::before(Use::Read, move || {
            assert!(g.stored("first-doc"), "control: the first's doc is made");
            let r = g.open("second-doc", &q, Kind::Text);
            *out.lock().unwrap() = r.err();
        });
    });
    let _a = f.text("first-doc", &p);
    let e = seen.lock().unwrap().take();
    let e = e.expect("row: refused while the first is being opened");
    assert_eq!(
        e,
        SessionError::FileBusy {
            doc: key("first-doc")
        },
        "row: being opened, not open"
    );
    let r = e.report();
    assert_eq!((r.id(), r.exit()), ("MPC-E417", 1), "row: try again");
    assert!(!r.to_json().contains("first-doc"), "row: not named");
    assert!(!f.stored("second-doc"), "row: no doc made for it");
    taken(f.open("second-doc", &p, Kind::Text), "first-doc", "then");
}

/// A pack that declines every file, or stops the thread on it.
struct Fails(bool);

impl Pack for Fails {
    fn schema(&self) -> crate::schema::Schema {
        MD.schema()
    }
    fn decode(&self, b: &[u8]) -> std::result::Result<PackContent, Declined> {
        assert!(!self.0, "the pack stopped here");
        let _ = b;
        Err(Declined {
            code: "malformed",
            message: "not one of ours".into(),
        })
    }
    fn encode(
        &self,
        content: &[(String, Neutral)],
        codec: &[u8],
    ) -> std::result::Result<Vec<u8>, PackError> {
        MD.encode(content, codec)
    }
}

/// An open that fails leaves no entry: declined by its pack, or ended inside the pack by an
/// unwind.
#[test]
fn a_failed_open_leaves_the_file_free() {
    let f = fx("declined");
    let p = f.write("a.md");
    let r = f
        .mgr
        .open_file(Arc::new(Fails(false)), &key("a"), &p, &f.ws);
    let e = r.err().expect("control: declined");
    assert!(matches!(e, SessionError::Declined(_)), "control: {e}");
    assert_eq!(f.mgr.files_open_for_tests(), 0, "row: declined: no entry");
    assert!(f.open("b", &p, Kind::Text).is_ok(), "row: it opens");

    let f = fx("unwinds");
    let p = f.write("a.md");
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let r = f.mgr.open_file(Arc::new(Fails(true)), &key("a"), &p, &f.ws);
        r.map(|_| ())
    }));
    assert!(!matches!(r, Ok(Ok(()))), "control: the pack stopped");
    assert_eq!(f.mgr.files_open_for_tests(), 0, "row: an unwind: no entry");
}

/// An identity the first doc's file had, on another file now: its own file is gone, or replaced.
/// The other file opens: what counts is what the first's path shows now. Plant
/// `open-files-trusts-the-identity`.
#[test]
fn an_identity_on_another_file_refuses_nobody() {
    // the first's file is gone, and the one at `b.md` has its identity (here by a rename, as an
    // inode number given to a new file would)
    let f = fx("reused");
    let a = f.write("a.md");
    let _first = f.text("first-doc", &a);
    let b = f.ws.join("b.md");
    fs::rename(&a, &b).unwrap();
    let r = f.open("second-doc", &b, Kind::Text);
    assert!(r.is_ok(), "row: gone: the other file opens: {:?}", r.err());
    // and where a new file is at the first's path
    let f = fx("reused-replaced");
    let a = f.write("a.md");
    let _first = f.text("first-doc", &a);
    let b = f.ws.join("b.md");
    fs::rename(&a, &b).unwrap();
    f.write("a.md");
    let r = f.open("second-doc", &b, Kind::Text);
    assert!(r.is_ok(), "row: replaced: it opens: {:?}", r.err());
    taken(f.open("third-doc", &a, Kind::Text), "first-doc", "its own");
}

/// An app's save makes the file another one: just before the open, where the first session hasn't
/// looked since, and in the middle of it. Plant `open-files-by-identity-alone` at the first.
#[test]
fn a_file_an_app_just_saved_is_still_the_first_docs() {
    let f = fx("saved");
    let p = f.write("a.md");
    let _first = f.text("first-doc", &p);
    app_save(&p);
    let r = f.open("second-doc", &p, Kind::Text);
    taken(r, "first-doc", "saved before the open");
    let q = p.clone();
    look_hook::before_the_look(move || app_save(&q));
    let r = f.open("second-doc", &p, Kind::Text);
    taken(r, "first-doc", "saved during the open");
}

/// The kit's own write-backs, one after another while the file is opened under another key.
/// Each write is held to the one just before it: the new file is made while the old one is still
/// there, so those two never share an identity, while an earlier one may come round again.
#[test]
fn write_backs_during_an_open_let_nobody_in() {
    let f = fx("write-backs");
    let p = f.write("a.md");
    let s = f.text("first-doc", &p);
    let c = s.join(person("a"), Stay::Held).unwrap().conn;
    std::thread::scope(|t| {
        let writer = t.spawn(|| {
            let mut before = file_identity(&p).unwrap();
            for n in 0..60 {
                let text = format!("line {n}\n");
                s.replace_text(c, TextFilePack::ROOT, &text).unwrap();
                assert!(s.flush(c).unwrap().written, "control: written");
                let now = file_identity(&p).unwrap();
                assert_ne!(now, before, "control: write {n} made the file another");
                before = now;
            }
        });
        let mut tries = 0;
        loop {
            let r = f.open("second-doc", &p, Kind::Text);
            taken(r, "first-doc", "during write-backs");
            tries += 1;
            if writer.is_finished() {
                break;
            }
        }
        writer.join().unwrap();
        println!("ONE-FILE write-backs: {tries} opens refused meanwhile");
    });
}

/// `other` beside `name`, two spellings of one name. Where the file system takes them for one, the
/// second is refused, also right after an app's save through it; where it doesn't they are two
/// files, and both open.
fn two_spellings(tag: &str, name: &str, other: &str) {
    let f = fx(tag);
    let p = f.write(name);
    let q = f.ws.join(other);
    let one = fs::metadata(&q).is_ok();
    println!("ONE-FILE {tag}: the file system takes both names for one file: {one}");
    let _first = f.text("first-doc", &p);
    if one {
        taken(f.open("second-doc", &q, Kind::Text), "first-doc", tag);
        app_save(&q);
        let r = f.open("second-doc", &q, Kind::Text);
        taken(r, "first-doc", &format!("{tag}, just saved"));
    } else {
        f.write(other);
        let r = f.open("second-doc", &q, Kind::Text);
        assert!(r.is_ok(), "row: {tag}: two files: {:?}", r.err());
    }
}

/// A name in another case (macOS and Windows fold it, most Linux file systems don't).
#[test]
fn a_name_in_another_case() {
    two_spellings("case", "Report.md", "report.md");
}

/// A name in the other Unicode form: the accent on its letter, and after it.
#[test]
fn a_name_in_the_other_unicode_form() {
    two_spellings("unicode", "re\u{301}sume\u{301}.md", "r\u{e9}sum\u{e9}.md");
}

/// A file's case changed by a rename while it is open, as a person does it: the old session still
/// finds its file, and the new name is refused until the host renames the doc.
#[test]
fn a_rename_that_changes_the_case_alone() {
    let f = fx("case-rename");
    let p = f.write("Report.md");
    let s = f.text("Report.md", &p);
    let q = f.ws.join("report.md");
    let folds = fs::metadata(&q).is_ok();
    println!("ONE-FILE case-rename: the file system folds case: {folds}");
    fs::rename(&p, &q).unwrap();
    if folds {
        taken(f.open("report.md", &q, Kind::Text), "Report.md", "renamed");
    }
    f.mgr.rekey(&key("Report.md"), key("report.md")).unwrap();
    s.file_moved(&q).unwrap();
    let again = f.text("report.md", &q);
    assert!(Arc::ptr_eq(&s, &again), "row: the same session, renamed");
}

/// A short 8.3 name, where the volume makes them.
#[cfg(windows)]
#[test]
fn a_short_name() {
    let f = fx("short");
    let p = f.write("a longer name than eight.md");
    let plain = p.to_str().unwrap().trim_start_matches(r"\\?\").to_owned();
    let out = std::process::Command::new("cmd")
        .args([
            "/C", "for", "%I", "in", "(", &plain, ")", "do", "@echo", "%~snxI",
        ])
        .output()
        .unwrap();
    let short = String::from_utf8(out.stdout).unwrap().trim().to_owned();
    let made = !short.is_empty() && !short.contains(' ') && f.ws.join(&short).exists();
    println!("ONE-FILE short: the volume makes short names: {made} ({short})");
    if made {
        let _first = f.text("first-doc", &p);
        let q = f.ws.join(&short);
        taken(f.open("second-doc", &q, Kind::Text), "first-doc", "short");
        app_save(&p);
        let r = f.open("second-doc", &q, Kind::Text);
        taken(r, "first-doc", "short, just saved");
    }
}

/// A file renamed and its doc with it: the entry follows both, and the old name is free.
#[test]
fn a_renamed_doc_keeps_its_file_and_frees_the_old_name() {
    let f = fx("renamed");
    let a = f.write("a.md");
    let s = f.text("a-first", &a);
    let b = f.ws.join("b.md");
    fs::rename(&a, &b).unwrap();
    f.mgr.rekey(&key("a-first"), key("b-renamed")).unwrap();
    s.file_moved(&b).unwrap();
    let r = f.open("another", &b, Kind::Text);
    taken(r, "b-renamed", "under its new name");
    f.write("a.md");
    let r = f.open("a-first", &a, Kind::Text);
    assert!(r.is_ok(), "row: the old name is free: {:?}", r.err());
}

/// An entry is no owner. A closed doc and an unloaded one have no file, even while somebody still
/// holds the closed session: another key opens it. Plant `open-files-keeps-a-closed-entry`.
#[test]
fn a_session_gone_leaves_its_file_free() {
    let f = fx("closed");
    let p = f.write("a.md");
    let held = f.text("first-doc", &p);
    f.mgr.close(&key("first-doc"), "row").unwrap();
    let r = f.open("second-doc", &p, Kind::Text);
    let why = "row: closed, its handle held: the file is free";
    assert!(r.is_ok(), "{why}: {:?}", r.err());
    drop(held);
    taken(f.open("third-doc", &p, Kind::Text), "second-doc", "now");

    let f = fx("unloaded");
    let p = f.write("a.md");
    drop(f.text("first-doc", &p));
    f.host.0.fetch_add(60 * 60_000, Ordering::SeqCst);
    assert_eq!(f.mgr.unload_idle().unwrap(), 1, "control: unloaded");
    assert_eq!(f.mgr.files_open_for_tests(), 0, "row: unloaded: no entry");
    let r = f.open("second-doc", &p, Kind::Text);
    assert!(r.is_ok(), "row: unloaded: {:?}", r.err());
}

/// A doc that changes its tier keeps its file. A demotion whose file another doc has open is
/// refused before anything: the doc stays a text doc.
#[test]
fn a_tier_change_keeps_the_file_and_never_takes_anothers() {
    let f = fx("tiers");
    let p = f.write("a.md");
    let any: Arc<dyn BlobPack> = Arc::new(AnyFile);
    drop(f.open("first-doc", &p, Kind::Any).unwrap());
    let md = Arc::new(MD);
    let k = key("first-doc");
    let (s, _) = f.mgr.promote_blob_file(md.clone(), &k, &p, &f.ws).unwrap();
    taken(f.open("second-doc", &p, Kind::Any), "first-doc", "promoted");
    drop(s);
    let (b, _) = f
        .mgr
        .demote_text_file(md.clone(), any.clone(), &k, &p, &f.ws)
        .unwrap();
    taken(f.open("second-doc", &p, Kind::Text), "first-doc", "demoted");
    drop(b);

    // another doc has the file while this one isn't loaded
    let q = f.write("b.md");
    drop(f.text("b-doc", &q));
    f.mgr.close(&key("b-doc"), "row").unwrap();
    let _other = f.text("other-doc", &q);
    let r = f
        .mgr
        .demote_text_file(md, any, &key("b-doc"), &q, &f.ws)
        .map(|(b, _)| Doc::Any(b));
    taken(r, "other-doc", "a demotion");
    let id = f.store.find(&key("b-doc")).unwrap().unwrap();
    let pack = f.store.meta(id).unwrap().pack;
    assert_ne!(pack, BLOB_DOC_PACK, "row: still a text doc");
}

/// An open looks at the disk as often with many docs open as with one.
#[test]
fn an_open_costs_the_same_with_many_docs_open() {
    let f = fx("cost");
    let mut keep = Vec::new();
    let mut cost = |n: usize| {
        let p = f.write(&format!("d{n}.md"));
        let _ = looks::taken();
        keep.push(f.text(&format!("d{n}"), &p));
        looks::taken()
    };
    let first = cost(0);
    let mut last = first;
    for n in 1..300 {
        last = cost(n);
    }
    assert!(first > 0, "control: an open looks");
    assert_eq!(last, first, "row: the looks of the 300th open");
    assert_eq!(f.mgr.files_open_for_tests(), 300, "control: all open");
}

/// Runs `f` on a thread of its own and gives its answer, or `None` when there is none in ten
/// seconds: it waits for something this thread holds.
fn soon<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || tx.send(f()));
    rx.recv_timeout(std::time::Duration::from_secs(10)).ok()
}

/// An open under another name never waits for the doc that has the file. Here that doc is in the
/// middle of a write-back, its session's lock held: the refusal comes while it is.
#[test]
fn a_refusal_never_waits_for_the_other_doc() {
    let f = Arc::new(fx("no-wait"));
    let p = f.write("a.md");
    let s = f.text("first-doc", &p);
    let c = s.join(person("a"), Stay::Held).unwrap().conn;
    s.replace_text(c, TextFilePack::ROOT, "mine\n").unwrap();
    let got: Arc<std::sync::Mutex<Option<R>>> = Arc::default();
    let (g, q, out) = (f.clone(), p.clone(), got.clone());
    hook::before(Use::Write, move || {
        let answer = soon(move || g.open("second-doc", &q, Kind::Text));
        *out.lock().unwrap() = answer;
    });
    assert!(s.flush(c).unwrap().written, "control: the write-back ran");
    let r = got.lock().unwrap().take();
    let r = r.expect("row: answered while the other doc's lock is held");
    taken(r, "first-doc", "during a write-back");
}

/// While a doc closes, its last write-back running, another key is told to try again: the doc it
/// would be led to is going, and its own read would miss what is being written. Once it has
/// closed the file is free, with the last change in it.
#[test]
fn a_file_whose_doc_is_closing_is_refused_to_try_again() {
    let f = Arc::new(fx("closing"));
    let p = f.write("a.md");
    let s = f.text("first-doc", &p);
    let c = s.join(person("a"), Stay::Held).unwrap().conn;
    s.replace_text(c, TextFilePack::ROOT, "the last word\n")
        .unwrap();
    let got: Arc<std::sync::Mutex<Option<R>>> = Arc::default();
    let (g, q, out) = (f.clone(), p.clone(), got.clone());
    hook::before(Use::Write, move || {
        let answer = soon(move || g.open("second-doc", &q, Kind::Text));
        *out.lock().unwrap() = answer;
    });
    f.mgr.close(&key("first-doc"), "row").unwrap();
    let r = got.lock().unwrap().take();
    let r = r.expect("row: answered while the doc closes").err();
    let busy = SessionError::FileBusy {
        doc: key("first-doc"),
    };
    assert_eq!(r, Some(busy), "row: closing: try again");
    let b = f.text("second-doc", &p);
    let c = b.join(person("b"), Stay::Held).unwrap().conn;
    let text = b.read(c).unwrap().text_by_root.remove(0).1;
    assert_eq!(text, "the last word\n", "row: then it opens, whole");
}

/// A close whose last write-back is refused ends all the same: the host is told, the doc keeps the
/// change, the app's save stays in the file, and the file is free at once, though somebody still
/// holds the closed session. Here the disk is full while the save has yet to be recorded.
#[test]
fn a_close_that_cant_write_still_frees_the_file() {
    const THEIRS: &[u8] = b"id,city\nk1,Bergen\n";
    for kind in [Kind::Text, Kind::Any] {
        let f = fx(&format!("cant-write-{kind:?}"));
        let p = f.write("a.csv");
        let doc = f.open("first-doc", &p, kind).unwrap();
        // every commit that takes a save in is refused, as a full disk does
        let full = || INTERRUPT_COMMIT.with(|i| i.set(Some(CommitInterrupt::Before)));
        match &doc {
            Doc::Live(s) => {
                let c = s.join(person("a"), Stay::Held).unwrap().conn;
                s.replace_text(c, TextFilePack::ROOT, "mine\n").unwrap();
                app_save(&p);
                full();
            }
            Doc::Any(b) => {
                let c = b.join(person("a"), Stay::Held).unwrap().conn;
                let v = b.status().unwrap().version;
                app_save(&p);
                full();
                let r = b.write_bytes(c, b"mine\n", v);
                println!("ONE-FILE can't write: before the close: {:?}", r.err());
            }
        }
        let told = f.host.1.load(Ordering::SeqCst);
        let closed = f.mgr.close(&key("first-doc"), "row");
        INTERRUPT_COMMIT.with(|i| i.set(None));
        assert_eq!(closed, Ok(true), "control: {kind:?}: closed");
        let now = f.host.1.load(Ordering::SeqCst);
        assert_eq!(now, told + 1, "control: {kind:?}: the host was told");
        assert_eq!(fs::read(&p).unwrap(), THEIRS, "row: {kind:?}: the save");
        assert_eq!(f.mgr.files_open_for_tests(), 0, "row: {kind:?}: no entry");
        let r = f.open("second-doc", &p, kind);
        assert!(r.is_ok(), "row: {kind:?}: the file is free: {:?}", r.err());
        drop(doc);
    }
}

/// A close whose thread fails in its last write-back leaves no entry either.
#[test]
fn a_close_whose_thread_fails_still_frees_the_file() {
    let f = fx("close-fails");
    let p = f.write("a.md");
    let pack = Arc::new(StopsOnce(std::sync::atomic::AtomicBool::new(false)));
    let k = key("first-doc");
    let s = f.mgr.open_file(pack.clone(), &k, &p, &f.ws).unwrap();
    let c = s.join(person("a"), Stay::Held).unwrap().conn;
    s.replace_text(c, TextFilePack::ROOT, "mine\n").unwrap();
    pack.0.store(true, Ordering::SeqCst);
    let ended = std::thread::scope(|t| t.spawn(|| f.mgr.close(&k, "row").is_ok()).join());
    assert!(ended.is_err(), "control: the close's thread failed");
    assert_eq!(f.mgr.files_open_for_tests(), 0, "row: no entry is left");
    drop(s);
}

/// An agent's small edit that saves no version first goes the same way: the close writes it to the
/// file, the file is free at once, and the next doc on it reads the edit.
#[test]
fn an_agents_edit_without_a_version_is_in_the_file_its_close_frees() {
    let f = fx("agent-small");
    let p = f.write("a.md");
    let lines: Vec<String> = (0..5)
        .map(|n| format!("line {n} {}", "word ".repeat(40)))
        .collect();
    let text = lines.join("\n") + "\n";
    fs::write(&p, &text).unwrap();
    let s = f.text("first-doc", &p);
    // a change no version holds yet: an agent's larger edit would save one now
    let a = s.join(person("a"), Stay::Held).unwrap().conn;
    let theirs = text.replace("line 0 word", "line 0 theirs");
    s.replace_text(a, TextFilePack::ROOT, &theirs).unwrap();
    let bot = Participant::new("bot", "bot", "#123456", ParticipantKind::Agent, "cli");
    let c = s.join(bot, Stay::Held).unwrap().conn;
    let versions = || s.versions(c).unwrap().len();
    let before = versions();
    let edited = theirs.replace("line 2 word", "line 2 changed");
    let r = s.edit_with(c, TextFilePack::ROOT, |_| Ok::<_, ()>(edited.clone()));
    assert!(matches!(r, Ok(Some(_))), "control: the edit lands: {r:?}");
    assert_eq!(versions(), before, "control: it saved no version first");
    println!("ONE-FILE agent: one line of five, {before} versions before and after");
    let on_disk = || fs::read_to_string(&p).unwrap();
    assert_eq!(on_disk(), text, "control: not written");
    f.mgr.close(&key("first-doc"), "row").unwrap();
    assert_eq!(on_disk(), edited, "row: the close wrote it");
    let b = f.text("second-doc", &p);
    let c = b.join(person("b"), Stay::Held).unwrap().conn;
    let text = b.read(c).unwrap().text_by_root.remove(0).1;
    assert_eq!(text, edited, "row: free for another name, the edit in it");
}

/// A pack whose encode stops the thread once, under its session's lock.
struct StopsOnce(std::sync::atomic::AtomicBool);

impl Pack for StopsOnce {
    fn schema(&self) -> crate::schema::Schema {
        MD.schema()
    }
    fn decode(&self, b: &[u8]) -> std::result::Result<PackContent, Declined> {
        MD.decode(b)
    }
    fn encode(
        &self,
        content: &[(String, Neutral)],
        codec: &[u8],
    ) -> std::result::Result<Vec<u8>, PackError> {
        assert!(!self.0.swap(false, Ordering::SeqCst), "the pack stopped");
        MD.encode(content, codec)
    }
}

/// A session whose lock a failed thread left unusable lets its file go when the host closes it,
/// its handle still held.
#[test]
fn a_session_with_an_unusable_lock_lets_go_at_its_close() {
    let f = fx("unusable");
    let p = f.write("a.md");
    let pack = Arc::new(StopsOnce(std::sync::atomic::AtomicBool::new(false)));
    let s = f
        .mgr
        .open_file(pack.clone(), &key("first-doc"), &p, &f.ws)
        .unwrap();
    let c = s.join(person("a"), Stay::Held).unwrap().conn;
    s.replace_text(c, TextFilePack::ROOT, "mine\n").unwrap();
    pack.0.store(true, Ordering::SeqCst);
    let ended = std::thread::scope(|t| t.spawn(|| s.flush(c).map(|_| ())).join());
    println!("ONE-FILE unusable: the flush ended {ended:?}");
    let broken = matches!(s.read(c), Err(SessionError::Broken(_)));
    assert!(broken, "control: the session's lock is unusable");
    f.mgr.close(&key("first-doc"), "row").unwrap();
    let r = f.open("second-doc", &p, Kind::Text);
    assert!(r.is_ok(), "row: closed: the file is free: {:?}", r.err());
    drop(s);
}

/// What a host does with the refusal for a file whose name changed its case alone: it renames the
/// doc the refusal names (`rekey`, then `file_moved`) and opens it under the new key. The open
/// gives that doc, its changes and its versions, then and after a reload. The same steps after a
/// rename to another name, which the host pairs itself, on every file system.
#[test]
fn a_host_renames_the_doc_a_refusal_names() {
    for kind in KINDS {
        for (old, new) in [("Plan.csv", "plan.csv"), ("plan a.csv", "plan b.csv")] {
            let what = format!("{kind:?}: {old} to {new}");
            let f = fx(&format!("host-{kind:?}-{}", new.len()));
            let p = f.write(old);
            let doc = f.open(old, &p, kind).unwrap();
            let before = history(&doc, true);
            let q = f.ws.join(new);
            let folds = fs::metadata(&q).is_ok();
            fs::rename(&p, &q).unwrap();
            // the host opens the new name; a refusal names the doc, else it knows the rename
            let theirs = match folds {
                false => key(old),
                true => match f.open(new, &q, kind).err() {
                    Some(SessionError::AlreadyOpen { doc }) => doc,
                    e => panic!("row: {what}: refused, naming the doc: {e:?}"),
                },
            };
            assert_eq!(theirs, key(old), "row: {what}: the doc the file was");
            f.mgr.rekey(&theirs, key(new)).unwrap();
            match &doc {
                Doc::Live(s) => s.file_moved(&q).map(|_| ()).unwrap(),
                Doc::Any(b) => b.file_moved(&q).map(|_| ()).unwrap(),
            }
            let again = f.open(new, &q, kind);
            let again = again.unwrap_or_else(|e| panic!("row: {what}: it opens: {e}"));
            assert_eq!(history(&again, false), before, "row: {what}: its history");
            drop((doc, again));
            f.mgr.close(&key(new), "row").unwrap();
            let again = f.open(new, &q, kind);
            let again = again.unwrap_or_else(|e| panic!("row: {what}: reloaded: {e}"));
            assert_eq!(history(&again, false), before, "row: {what}: and reloaded");
            assert!(!f.stored(old), "row: {what}: nothing under the old key");
            println!("ONE-FILE host: {what}: refused first: {folds}");
        }
    }
}

/// A doc's versions and changes as text, after making some when `make`.
fn history(doc: &Doc, make: bool) -> String {
    let pid = if make { "maker" } else { "reader" };
    match doc {
        Doc::Live(s) => {
            let c = s.join(person(pid), Stay::Held).unwrap().conn;
            if make {
                s.name_version(c, "the first", None).unwrap();
                s.flush(c).unwrap();
            }
            let vs = s.versions(c).unwrap();
            let names: Vec<_> = vs.iter().map(|v| (v.id, v.name.clone())).collect();
            let text = String::from_utf8(s.read(c).unwrap().bytes).unwrap();
            s.leave(c).unwrap();
            format!("{names:?} {text}")
        }
        Doc::Any(b) => {
            let c = b.join(person(pid), Stay::Held).unwrap().conn;
            if make {
                let v = b.status().unwrap().version;
                b.write_bytes(c, b"id,city\nk1,Turku\n", v).unwrap();
            }
            let vs = b.versions(c).unwrap();
            let ids: Vec<_> = vs.iter().map(|(id, v)| (*id, v.size)).collect();
            b.leave(c).unwrap();
            format!("{ids:?}")
        }
    }
}
