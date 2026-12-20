//! What a damaged native doc (`store/native_sweep.rs`) means to the sessions around it: its own
//! session is refused once and closes, never loaded over and over; and the purge it stands in
//! the way of leaves another doc's unmerged save where it is.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use super::*;
use crate::doc::Edit;
use crate::engine::adapter_plant::{fault_next, EngineCall};
use crate::store::{
    CommitInterrupt, Damage, DocKey, DocStore, StoreError, INTERRUPT_COMMIT, NOT_A_LEFTOVER,
    NO_GENERATION,
};
use crate::text::diff::Hunk;

const MD: TextFilePack = TextFilePack::new("markdown", 1 << 20);
const ROOT: &str = TextFilePack::ROOT;
const SAVE: &str = "keep\none\nsaved\n";

/// The host: every right, a clock, the events it was told.
struct H(AtomicU64, Mutex<Vec<AuditEvent>>);

impl Host for H {
    fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
        Rights::full().with_owner(true)
    }
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
    fn on_event(&self, ev: &AuditEvent) {
        self.1.lock().unwrap().push(ev.clone());
    }
}

/// The host's keys: each doc's derived from its id.
struct Keys;

impl NativeKeysFor for Keys {
    fn keys(&self, _: &DocKey, id: &crate::NativeDocId) -> Option<crate::NativeKeys> {
        let at = |label: &[u8]| crate::hash::sha256(&[label, &id.bytes()[..]].concat());
        Some(crate::NativeKeys::new(at(b"digest"), at(b"secret")))
    }
}

struct Fx {
    dir: PathBuf,
    store: Arc<DocStore>,
    host: Arc<H>,
    mgr: SessionManager,
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = self.mgr.release();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn fx(tag: &str) -> Fx {
    let dir = std::env::temp_dir().join(format!("k2mb-damaged-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("ws")).unwrap();
    let dir = fs::canonicalize(dir).unwrap();
    let store = Arc::new(DocStore::open(dir.join("docs.redb")).unwrap());
    let host = Arc::new(H(AtomicU64::new(1_000_000), Default::default()));
    let c = Config {
        idle_leave_ms: u64::MAX / 4,
        native_beta: true,
        ..Config::default()
    };
    let mgr = SessionManager::new(store.clone(), host.clone(), c).with_native_keys(Arc::new(Keys));
    Fx {
        dir,
        store,
        host,
        mgr,
    }
}

fn key(path: &str) -> DocKey {
    DocKey {
        space: "ws".into(),
        path: path.into(),
    }
}

fn native(on: bool) -> OpenOptions {
    match on {
        true => OpenOptions::new().engine(DocEngine::Native),
        false => OpenOptions::new(),
    }
}

impl Fx {
    /// A doc at `path` made from its file's `bytes`, with its owner in it.
    fn make(&self, path: &str, bytes: &str, on: bool) -> (Arc<Session>, ConnId) {
        let file = self.dir.join("ws").join(path);
        fs::write(&file, bytes).unwrap();
        let root = self.dir.join("ws");
        let s = self
            .mgr
            .open_file_with(Arc::new(MD), &key(path), &file, &root, &native(on))
            .unwrap();
        let own = Participant::new("own", "own", "#123456", ParticipantKind::Person, "tab");
        let c = s.join(own, Stay::Held).unwrap().conn;
        (s, c)
    }

    fn events(&self, pick: impl Fn(&AuditEvent) -> bool) -> usize {
        self.host
            .1
            .lock()
            .unwrap()
            .iter()
            .filter(|e| pick(e))
            .count()
    }
}

fn ins(s: &Session, c: ConnId, at: usize, t: &str) -> Result<(), SessionError> {
    let hunk = Hunk {
        start: at,
        end: at,
        insert: t.into(),
    };
    let edit = Edit::Text {
        root: ROOT.into(),
        hunks: vec![hunk],
    };
    s.edit(c, vec![edit], None).map(|_| ())
}

fn text(s: &Session, c: ConnId) -> String {
    s.read(c).unwrap().text_by_root[0].1.clone()
}

/// A doc whose rows are damaged while a session has it open, when the session must load it again:
/// its change's commit refused by the store (the generation row gone), or its engine failing (a
/// record past the next generation, which the open doc never meets). The load is refused, once:
/// the session closes, each call after it is one typed error, and nothing is loaded again. The
/// doc's next open is refused as the damage it is, `MPC-E503`, as often as it is asked, with every
/// row where it was; another doc goes on, and the tick still writes its file.
#[test]
fn a_doc_damaged_while_open_is_loaded_once_and_closes() {
    for (how, want) in [
        (Damage::NoGeneration, NO_GENERATION),
        (Damage::PastTheNext, NOT_A_LEFTOVER),
    ] {
        let f = fx(&format!("open-{how:?}"));
        let (other, oc) = f.make("other.md", "other\n", true);
        let (s, c) = f.make("bad.md", "keep\n", true);
        ins(&s, c, 0, "first\n").expect("control: the doc takes edits");
        let id = f.store.find(&key("bad.md")).unwrap().unwrap();
        f.store.damage_native_for_tests(id, how);
        let rows = f.store.native_records_for_tests(id).unwrap();
        let loads = DocStore::native_load_checks_for_tests;
        let n = loads();
        if how == Damage::PastTheNext {
            let refusal = kessel_crdt::refusal::Refusal::Invariant {
                name: "a row's fault",
            };
            fault_next(EngineCall::Edit, refusal);
        }
        ins(&s, c, 0, "lost\n").expect_err("control: the edit fails");
        assert_eq!(loads(), n + 1, "row: {how:?}: one load was tried");
        for i in 0..3 {
            let e = ins(&s, c, 0, "again\n").expect_err("row: the session is closed");
            assert!(
                matches!(&e, SessionError::Broken(m) if m.contains(want)),
                "row: {how:?}: call {i} after it says why, typed: {e:?}"
            );
        }
        ins(&other, oc, 0, "more\n").expect("row: another doc goes on");
        f.host.0.fetch_add(60_000, Ordering::SeqCst);
        let rep = f.mgr.tick();
        let rep = rep.unwrap_or_else(|e| panic!("row: {how:?}: the tick runs: {e:?}"));
        assert!(
            rep.written.contains(&key("other.md")),
            "row: {how:?}: the tick writes the other doc's file"
        );
        assert!(
            rep.errors.iter().any(|(k, _)| *k == key("bad.md")),
            "row: {how:?}: and names the closed one"
        );
        assert_eq!(loads(), n + 1, "row: {how:?}: nothing was loaded again");
        let told = f.events(|e| matches!(e, AuditEvent::Recovered { .. }));
        assert_eq!(told, 0, "row: {how:?}: no reload is reported");
        drop(s);
        // the host closes it, as after any reload that failed, and asks again
        let _ = f.mgr.close(&key("bad.md"), "row");
        for i in 0..2 {
            let e = f.mgr.open(Arc::new(MD), &key("bad.md"), None).err();
            assert_eq!(
                e,
                Some(SessionError::Store(StoreError::Corrupt(want))),
                "row: {how:?}: open {i} is refused as the damage it is"
            );
            assert_eq!(e.unwrap().report().id(), "MPC-E503");
        }
        assert!(
            f.store.native_records_for_tests(id).unwrap() == rows,
            "row: {how:?}: every row is where it was"
        );
        assert_eq!(text(&other, oc), "more\nother\n");
        println!("DAMAGED-OPEN {how:?}: 1 load, then closed");
    }
}

/// A purge refused because another doc of the store is damaged touches nothing of its own doc:
/// with an outside save its file holds and the doc doesn't (its merge failed), the file, the
/// text, the version and the synced state stay as they are, the save is still the unmerged one,
/// and the next write-back merges it first. The damaged doc deleted, the purge runs. Both engines.
#[test]
fn a_refused_purge_leaves_an_unmerged_save_alone() {
    let long_past = |p: &Path| {
        let f = fs::File::options().write(true).open(p).unwrap();
        let at = std::time::SystemTime::now() - std::time::Duration::from_secs(3_600);
        f.set_modified(at).unwrap();
    };
    for on in [false, true] {
        let f = fx(&format!("unmerged-{on}"));
        let (bad, _) = f.make("bad.md", "bad\n", true);
        drop(bad);
        f.mgr.close(&key("bad.md"), "row").unwrap();
        let (s, c) = f.make("a.md", "keep\n", on);
        let path = f.dir.join("ws").join("a.md");
        ins(&s, c, 5, "one\n").unwrap();
        s.flush(c).unwrap();
        fs::write(&path, SAVE).unwrap();
        long_past(&path);
        INTERRUPT_COMMIT.with(|i| i.set(Some(CommitInterrupt::Before)));
        let _ = s.check_disk();
        let _ = s.check_disk();
        INTERRUPT_COMMIT.with(|i| i.set(None));
        let disk = || s.status().unwrap().disk.expect("a doc in a file");
        assert_eq!(disk(), DiskState::Unmerged, "control: the merge failed");
        let id = f.store.find(&key("bad.md")).unwrap().unwrap();
        f.store.damage_native_for_tests(id, Damage::NoGeneration);
        let synced = || {
            f.store
                .sync_states(f.store.find(&key("a.md")).unwrap().unwrap())
        };
        let (before, version) = (synced().unwrap(), s.read(c).unwrap().version);
        for _ in 0..3 {
            let e = s.purge(c, PurgeRequest::new(PurgeScope::History)).err();
            let id = e.as_ref().map(|e| e.report().id());
            assert_eq!(id, Some("MPC-E503"), "row: the purge is refused: {e:?}");
        }
        let blocked = |e: &AuditEvent| matches!(e, AuditEvent::PurgeBlocked { key: Some(k), .. } if *k == key("bad.md"));
        assert_eq!(f.events(blocked), 3, "row: the host is told which doc");
        assert_eq!(disk(), DiskState::Unmerged, "row: still the unmerged save");
        assert_eq!(fs::read_to_string(&path).unwrap(), SAVE, "row: the file");
        assert_eq!(text(&s, c), "keep\none\n", "row: the doc");
        assert_eq!(s.read(c).unwrap().version, version, "row: its version");
        assert!(synced().unwrap() == before, "row: its synced state");
        ins(&s, c, 0, "mine\n").unwrap();
        s.flush(c).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            format!("mine\n{SAVE}"),
            "row: the next write-back merges the save first"
        );
        f.mgr.delete_doc(&key("bad.md")).unwrap();
        let out = s.purge(c, PurgeRequest::new(PurgeScope::History));
        let out = out.expect("row: the purge runs once the damaged doc is gone");
        assert!(out.rewrite.is_some(), "row: and rewrites the file");
        println!("DAMAGED-PURGE native={on}: refused 3 times, the save merged after");
    }
}

/// A session that closed because its reload failed is that doc's alone, on either engine: the
/// next tick runs, writes the other doc's file and names the closed one. (The reload fails here
/// because the doc's rows are gone from the store under its session.)
#[test]
fn a_closed_session_stops_no_other_docs_tick() {
    for on in [false, true] {
        let f = fx(&format!("tick-{on}"));
        let (other, oc) = f.make("other.md", "other\n", on);
        let (s, c) = f.make("bad.md", "keep\n", on);
        let id = f.store.find(&key("bad.md")).unwrap().unwrap();
        f.store.delete_doc(id, 1).unwrap();
        INTERRUPT_COMMIT.with(|i| i.set(Some(CommitInterrupt::Before)));
        let failed = ins(&s, c, 0, "lost\n");
        INTERRUPT_COMMIT.with(|i| i.set(None));
        failed.expect_err("control: the edit fails");
        let e = ins(&s, c, 0, "again\n").expect_err("control: the session is closed");
        assert!(matches!(e, SessionError::Broken(_)), "control: {e:?}");
        ins(&other, oc, 0, "more\n").unwrap();
        f.host.0.fetch_add(60_000, Ordering::SeqCst);
        let rep = f.mgr.tick();
        let rep = rep.unwrap_or_else(|e| panic!("row: native {on}: the tick runs: {e:?}"));
        assert!(
            rep.written.contains(&key("other.md")),
            "row: native {on}: the other doc's file is written"
        );
        assert!(
            rep.errors.iter().any(|(k, _)| *k == key("bad.md")),
            "row: native {on}: the closed one is named"
        );
    }
}

/// Every record and the generation row of a native doc damaged in turn, four ways each: the open
/// that meets it, the next purge and the tick say what is wrong, the engine's own words among
/// them, and no path: not the store's, not one of the machine the engine was built on.
#[test]
fn a_damaged_native_store_names_no_path() {
    use redb::{ReadableTable, TableDefinition};
    const RECORDS: TableDefinition<(u64, u64, u64), &[u8]> = TableDefinition::new("native_records");
    const GENS: TableDefinition<u64, &[u8]> = TableDefinition::new("native_gens");
    type Harm = (&'static str, fn(&mut Vec<u8>));
    const HARMS: [Harm; 4] = [
        ("cut in half", |b| b.truncate(b.len() / 2)),
        ("a bit changed", |b| {
            let at = b.len() / 2;
            b[at] ^= 0x10;
        }),
        ("all zeros", |b| b.fill(0)),
        ("a byte more", |b| b.push(7)),
    ];
    let (mut at, mut said) = (0, Vec::new());
    'rows: loop {
        for (how, harm) in HARMS {
            let f = fx(&format!("paths-{at}-{}", how.len()));
            let (bad, c) = f.make("bad.md", "keep\n", true);
            for n in 0..4 {
                ins(&bad, c, 0, &format!("line {n}\n")).expect("control: an edit");
            }
            let (other, oc) = f.make("other.md", "other\n", true);
            drop(bad);
            f.mgr.close(&key("bad.md"), "row").unwrap();
            let id = f.store.find(&key("bad.md")).unwrap().unwrap();
            let w = f.store.begin_write(crate::store::KIT).unwrap();
            {
                // the doc's generation row first, then its records in order
                let mut gens = w.open_table(GENS).unwrap();
                let mut records = w.open_table(RECORDS).unwrap();
                let of = (id, 0, 0)..=(id, u64::MAX, u64::MAX);
                let keys: Vec<_> = records
                    .range(of)
                    .unwrap()
                    .map(|r| r.unwrap().0.value())
                    .collect();
                assert!(!keys.is_empty(), "control: the doc has records");
                if at == 0 {
                    let mut row = gens.get(id).unwrap().unwrap().value().to_vec();
                    harm(&mut row);
                    gens.insert(id, row.as_slice()).unwrap();
                } else if let Some(k) = keys.get(at - 1) {
                    let mut row = records.get(k).unwrap().unwrap().value().to_vec();
                    harm(&mut row);
                    records.insert(k, row.as_slice()).unwrap();
                } else {
                    break 'rows;
                }
            }
            w.commit().unwrap();
            let mut tell = |what: &str, e: SessionError| {
                let r = e.report();
                for text in [e.to_string(), r.to_json(), r.plain()] {
                    said.push((format!("row {at}, {how}: {what}"), text));
                }
            };
            let opened = f.mgr.open(Arc::new(MD), &key("bad.md"), None);
            if let Err(e) = opened {
                tell("the open", e);
            }
            let purge = PurgeRequest::new(PurgeScope::History);
            if let Err(e) = other.purge(oc, purge) {
                tell("a purge", e);
            }
            f.host.0.fetch_add(60_000, Ordering::SeqCst);
            for (_, e) in f.mgr.tick().unwrap().errors {
                tell("the tick", e);
            }
            for e in f.host.1.lock().unwrap().iter() {
                said.push((format!("row {at}, {how}: an event"), format!("{e:?}")));
            }
        }
        at += 1;
    }
    let refused = said.iter().filter(|(w, _)| w.ends_with("the open")).count();
    println!(
        "DAMAGED-PATHS rows={at} texts={} from opens={refused}",
        said.len()
    );
    assert!(at >= 2, "control: the generation row and a record");
    assert!(refused > 0, "control: some damage refused the open");
    for (what, text) in said {
        // the net finds an absolute path in any text, and has nothing to do here
        let shown = crate::errors::redact(&text, Path::new("/nowhere"));
        assert_eq!(shown, text, "row: {what}: an absolute path");
        assert!(!text.contains("k2mb-damaged"), "row: {what}: {text}");
    }
}
