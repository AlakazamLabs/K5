//! N−1 of the two paths on which an earlier release rewrites the store file by itself, with no
//! purge or erasure asked of it (tools/n1/n1.sh `node-open-sweep` and `node-blob-purge`):
//!
//! - **its open-time sweep**: an open that removes a verb log whose version is gone (what a kit
//!   before the verb log's table leaves after its retention) marks the store `rewrite_pending`, and
//!   the same open then rewrites the file; a rewrite that fails fails the whole store's open, and
//!   the mark stays for the next one;
//! - **its blob purge**: an owner's purge of an any-file version commits `rewrite_pending` with the
//!   purge, then rewrites the file.
//!
//! `n1_open_paths_producer` writes a store (`K2MB_N1_OUT`) holding every kind of data this release
//! can store: a live doc whose versions two people wrote and named, with an undo and its redo (the
//! versions' index, their authors and people, the undo steps' windows); an any-file doc with a
//! named version and a comment thread (the version's namer, the thread count); a doc set aside
//! after damage; and a file type's verb log. For `K2MB_N1_OPEN_PATH=open-sweep` the logged
//! version's row is then removed as such a kit's retention removes it, so the earlier release's
//! open sweeps the log; for `blob-purge` it stays, and the earlier release purges a version of the
//! any-file doc. `K2MB_N1_SWITCH`:
//!
//! - `off`: what this build writes by default. The earlier release must open the store, rewrite
//!   it, and read every doc (`tools/n1/consumer-open-paths`).
//! - `on`: with the stored-history switch on (`stored_history_switch`, below). The earlier release
//!   must refuse the store at open, naming the required feature the switch stamps, before it
//!   changes anything.
//! - `packed`: off, and a large undo whose runs are packed: refused at open the same way, by the
//!   packed provenance bit, before the earlier release's sweep.
//!
//! An earlier release from v0.29.0 (`N1_PREV_029=1`) knows both bits: it opens every variant as
//! `off`'s (the producer writes `open` in `expect.txt`).
//!
//! `n1_open_paths_after` then reads what the earlier release left. Both rows are `#[ignore]`d:
//! they read and write the directory n1.sh gives them, around the earlier release's program.

mod index_pack;

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use index_pack::{IxPack, VERB_SET};
use k2_mpc_base::annot::{NewAnchor, NewComment};
use k2_mpc_base::blob::{BlobConfig, BlobStore};
use k2_mpc_base::doc::Edit;
use k2_mpc_base::session::{
    AnyFile, AuditEvent, BlobSession, Config, ConnId, Host, Participant, ParticipantKind, Rights,
    Session, SessionManager, Stay, TextFilePack, UndoOutcome,
};
use k2_mpc_base::store::{
    table_rows_for_tests, DocKey, DocStore, LoggedCall, StoreSettings, VerbLog, VersionId,
    FEATURE_HISTORY_DETAILS, FEATURE_PACKED_PROVENANCE,
};
use k2_mpc_base::text::diff::Hunk;
use k2_mpc_base::tools::ToolOptions;

const MD: TextFilePack = TextFilePack::new("markdown", 16 << 20);
const ROOT: &str = TextFilePack::ROOT;

/// The verb log's argument: in no other byte of the store's file.
const STALE: &str = "zq90STALELOGk3";

/// The bytes of the any-file version the earlier release purges.
const PURGED: &[u8] = b"zq90PURGEDBYTESk5\n";

/// The file type's doc: three nodes, a doc attribute's line before each.
const IDX: &str = "IDX\n#attr a=0123456789\n@n:1|layer|Walls|-|1|-|-|-\n#attr b=0123456789\n\
                   @n:2|line|L2|0|1|-|-|-\n#attr c=0123456789\n@n:3|line|L3|0|1|-|-|-\n";

/// The host's clock, across every open of the run.
static NOW: AtomicU64 = AtomicU64::new(1_950_000_000_000);

struct H;

impl Host for H {
    fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
        Rights::full().with_owner(true)
    }
    fn now_ms(&self) -> u64 {
        NOW.fetch_add(1, Ordering::SeqCst)
    }
    fn on_event(&self, _: &AuditEvent) {}
}

fn key(p: &str) -> DocKey {
    DocKey {
        space: "ws".into(),
        path: p.into(),
    }
}

fn out() -> PathBuf {
    let d = std::env::var("K2MB_N1_OUT").expect("K2MB_N1_OUT: set by tools/n1/n1.sh");
    let d = PathBuf::from(d);
    fs::create_dir_all(&d).unwrap();
    d
}

/// Which of the earlier release's paths the store is for (`K2MB_N1_OPEN_PATH`): its open-time
/// sweep (true) or its blob purge (false).
fn sweep() -> bool {
    match std::env::var("K2MB_N1_OPEN_PATH").as_deref() {
        Ok("open-sweep") => true,
        Ok("blob-purge") => false,
        v => panic!("K2MB_N1_OPEN_PATH: open-sweep or blob-purge, not {v:?}"),
    }
}

/// `K2MB_N1_SWITCH` (the module's docs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Switch {
    Off,
    On,
    Packed,
}

fn switch() -> Switch {
    match std::env::var("K2MB_N1_SWITCH").as_deref() {
        Ok("off") => Switch::Off,
        Ok("on") => Switch::On,
        Ok("packed") => Switch::Packed,
        v => panic!("K2MB_N1_SWITCH: off, on or packed, not {v:?}"),
    }
}

/// The stored-history switch, as a host turns it on: with `on`, the store setting
/// `StoreSettings::with_history_details` (versions' authors and people, blob versions' namers,
/// the undo steps' windows), and the required feature bit its first row stamps,
/// [`FEATURE_HISTORY_DETAILS`]: the bit an earlier release names when it refuses the store at
/// open. `Config::store` is not the place: `SessionManager::new` takes the store's own settings.
/// With `on` false: nothing, `None` (the store as this build writes it by default).
fn stored_history_switch(
    on: bool,
    settings: &mut StoreSettings,
    config: &mut Config,
) -> Option<u64> {
    let _ = config;
    if !on {
        return None;
    }
    *settings = settings.with_history_details(true);
    Some(FEATURE_HISTORY_DETAILS)
}

/// A host's store, blob store and manager on `dir`, the switch as `sw` says; with the required
/// feature bit the switch stamps.
struct Opened {
    store: Arc<DocStore>,
    blobs: Arc<BlobStore>,
    m: SessionManager,
}

fn open(dir: &Path, sw: Switch) -> (Opened, Option<u64>) {
    let mut settings = StoreSettings::DEFAULT;
    let mut config = Config::default();
    config.edit_rate_per_s = 1_000_000;
    config.edit_burst = 1_000_000;
    let bit = stored_history_switch(sw == Switch::On, &mut settings, &mut config);
    let store = Arc::new(DocStore::open_with(dir.join("docs.redb"), settings).unwrap());
    let blobs = BlobStore::open(
        store.clone(),
        dir.join("blobs"),
        BlobConfig::default(),
        Arc::new(|| NOW.load(Ordering::SeqCst)),
    );
    let blobs = Arc::new(blobs.unwrap());
    let m = SessionManager::new(store.clone(), Arc::new(H), config).with_blob_store(blobs.clone());
    (Opened { store, blobs, m }, bit)
}

impl Opened {
    /// Everything let go: nothing holds the store's file after.
    fn close(self) {
        self.m.release().unwrap();
        drop(self.m);
        drop(self.blobs);
        assert!(
            Arc::try_unwrap(self.store).is_ok(),
            "control: the store is held nowhere once its manager is released"
        );
    }
}

fn person(pid: &str) -> Participant {
    Participant::new(pid, pid, "#123456", ParticipantKind::Person, "tab")
}

fn join(s: &Session, pid: &str) -> ConnId {
    s.join(person(pid), Stay::Held).unwrap().conn
}

fn text(s: &Session, c: ConnId) -> String {
    s.read(c).unwrap().text_by_root[0].1.clone()
}

fn bytes_at(s: &BlobSession, c: ConnId, v: VersionId) -> Vec<u8> {
    let mut r = s.read_version(c, v).unwrap();
    let mut out = Vec::new();
    r.reader.read_to_end(&mut out).unwrap();
    out
}

fn num(dir: &Path, f: &str) -> u64 {
    let t = fs::read_to_string(dir.join(f)).unwrap_or_else(|e| panic!("{f}: {e}"));
    t.trim().parse().unwrap_or_else(|e| panic!("{f}: {e}"))
}

fn file(dir: &Path, f: &str) -> String {
    fs::read_to_string(dir.join(f)).unwrap_or_else(|e| panic!("{f}: {e}"))
}

/// How many times `what` is in the store file's bytes (the file closed).
fn in_file(db: &Path, what: &[u8]) -> usize {
    let b = fs::read(db).unwrap();
    b.windows(what.len()).filter(|w| *w == what).count()
}

/// A write transaction on the store file at `db`, nothing else holding it: what another kit did.
fn raw(db: &Path, f: impl FnOnce(&redb::WriteTransaction)) {
    let d = redb::Database::open(db).unwrap();
    let w = d.begin_write().unwrap();
    f(&w);
    w.commit().unwrap();
}

fn undone(o: UndoOutcome, what: &str) {
    match o {
        UndoOutcome::Applied { .. } => {}
        o => panic!("n1_open_paths_producer: {what}: {o:?}"),
    }
}

/// The store the module's docs describe, in `K2MB_N1_OUT`, with the files the earlier release's
/// program and `n1_open_paths_after` read beside it.
#[test]
#[ignore = "N-1: tools/n1/n1.sh node-open-sweep and node-blob-purge"]
fn n1_open_paths_producer() {
    let (dir, sw, sweep) = (out(), switch(), sweep());
    let db = dir.join("docs.redb");
    let (o, bit) = open(&dir, sw);

    // a live doc: two people's versions, named; an undo and its redo
    let s = o.m.open(Arc::new(MD), &key("a.md"), Some(b"")).unwrap();
    let (ann, bea) = (join(&s, "ann"), join(&s, "bea"));
    s.replace_text(ann, ROOT, "ann\n").unwrap();
    s.replace_text(bea, ROOT, "ann\nbea\n").unwrap();
    s.name_version(ann, "the first", None).unwrap();
    fs::write(dir.join("a-first.txt"), text(&s, ann)).unwrap();
    s.replace_text(ann, ROOT, "ann\nbea\nann again\n").unwrap();
    undone(s.undo(ann, 1).unwrap(), "ann's undo");
    assert_eq!(text(&s, ann), "ann\nbea\n", "control: the undo");
    undone(s.redo(ann, 1).unwrap(), "ann's redo");
    assert_eq!(text(&s, ann), "ann\nbea\nann again\n", "control: the redo");
    s.name_version(bea, "the second", None).unwrap();
    fs::write(dir.join("a-second.txt"), text(&s, bea)).unwrap();
    fs::write(dir.join("a.txt"), text(&s, bea)).unwrap();

    // an any-file doc: a named version, a comment thread, and the version the purge takes
    let b =
        o.m.open_blob(Arc::new(AnyFile), &key("b.bin"), Some(&mut &b"one\n"[..]));
    let b = b.unwrap();
    let bc = b.join(person("ann"), Stay::Held).unwrap().conn;
    let first = b.status().unwrap().version;
    b.name_version(bc, first, "ann's file").unwrap();
    let gone = b.write_bytes(bc, PURGED, first).unwrap();
    let head = b.write_bytes(bc, b"three\n", gone.version).unwrap();
    assert!(
        gone.changed && head.changed,
        "control: two versions written"
    );
    b.comment(bc, NewComment::new(NewAnchor::Doc, "a thread on b.bin"))
        .unwrap();
    fs::write(dir.join("b-purge.txt"), gone.version.to_string()).unwrap();
    fs::write(dir.join("b-head.txt"), head.version.to_string()).unwrap();
    fs::write(dir.join("b-head.bytes"), bytes_at(&b, bc, head.version)).unwrap();

    // a file type's verb log: an agent's verb made a version and logged it; a person's on top
    let pack = IxPack {
        verbs: VERB_SET,
        merge: true,
        verb_log: true,
        ..IxPack::default()
    };
    let v =
        o.m.open_blob(Arc::new(pack), &key("v.idx"), Some(&mut IDX.as_bytes()));
    let v = v.unwrap();
    if let Some(j) = v.index_job(None).unwrap() {
        j.run().unwrap();
    }
    let own = v.join(person("own"), Stay::Held).unwrap().conn;
    let bot = Participant::new("bot", "bot", "#123456", ParticipantKind::Agent, "cli");
    let bot = v.join(bot, Stay::Held).unwrap().conn;
    let base = v.status().unwrap().version;
    let argv = ["part", "set", "@n:2", "note", "bot"].map(str::to_owned);
    let o2 = v.run_tool(bot, &argv, &ToolOptions::new().result_json(true));
    assert_eq!(
        o2.expect("a result").exit,
        0,
        "control: the agent's verb lands"
    );
    let logged = v.status().unwrap().version;
    assert_ne!(logged, base, "control: the verb made a version");
    let call = LoggedCall::new(
        ["part", "set", "@n:2", "note", STALE]
            .map(str::to_owned)
            .to_vec(),
        vec!["@n:2".into()],
        vec!["@n:2".into()],
    );
    v.record_verb_log(bot, logged, &VerbLog::new(Some(base), base, vec![call]))
        .unwrap();
    let top = format!("{IDX}#attr d=on-top\n");
    let vhead = v.write_bytes(own, top.as_bytes(), logged).unwrap();
    assert!(vhead.changed, "control: a person's version on top");
    fs::write(dir.join("v-logged.txt"), logged.to_string()).unwrap();
    fs::write(dir.join("v-head.txt"), vhead.version.to_string()).unwrap();
    fs::write(dir.join("v-head.bytes"), bytes_at(&v, own, vhead.version)).unwrap();
    let vdoc = o.store.find(&key("v.idx")).unwrap().expect("v.idx");

    // the doc to set aside, and (packed) a large undo whose runs are packed
    let bad =
        o.m.open(Arc::new(MD), &key("bad.md"), Some(b"bad\n"))
            .unwrap();
    let c = join(&bad, "ann");
    bad.replace_text(c, ROOT, "bad\nstill bad\n").unwrap();
    let bad_id = o.store.find(&key("bad.md")).unwrap().expect("bad.md");
    if sw == Switch::Packed {
        let big: String = (0..700).map(|i| format!("w{i} apple\n")).collect();
        let p =
            o.m.open(Arc::new(MD), &key("p.md"), Some(big.as_bytes()))
                .unwrap();
        let c = join(&p, "ann");
        let hunks = big.match_indices("apple").take(600).map(|(at, _)| Hunk {
            start: at,
            end: at + 5,
            insert: "pear".into(),
        });
        let root = ROOT.to_owned();
        let hunks: Vec<Hunk> = hunks.collect();
        p.edit(c, vec![Edit::Text { root, hunks }], None).unwrap();
        undone(p.undo(c, 1).unwrap(), "the large undo");
        let id = o.store.find(&key("p.md")).unwrap().expect("p.md");
        let packed = o.store.packed_provenance_rows_for_tests(id).unwrap();
        assert!(packed > 0, "control: the large undo's runs are packed");
    }
    drop((s, b, v, bad));
    o.close();

    // its snapshot row damaged, as a disk does it: the doc's open refuses it, and it is set aside
    const SNAPSHOTS: redb::TableDefinition<u64, &[u8]> = redb::TableDefinition::new("snapshots");
    raw(&db, |w| {
        let mut t = w.open_table(SNAPSHOTS).unwrap();
        t.insert(bad_id, [0xffu8; 3].as_slice()).unwrap();
    });
    let (o, _) = open(&dir, sw);
    let aside = o.m.set_aside(Arc::new(MD), &key("bad.md")).unwrap();
    assert_eq!(aside.was, Some(key("bad.md")), "control: set aside");
    assert_eq!(o.m.docs_aside().unwrap().len(), 1, "control: listed");
    o.close();

    // open-sweep: the logged version's row removed as a kit before the verb log's table removes it
    // (its retention): an earlier release's open finds the log stale. Nothing of this build opens
    // the store after it (its own open would sweep the log first)
    assert!(
        in_file(&db, STALE.as_bytes()) > 0,
        "control: the log is in the file"
    );
    if sweep {
        const BLOB_VERSIONS: redb::TableDefinition<(u64, u64), &[u8]> =
            redb::TableDefinition::new("blob_versions");
        raw(&db, |w| {
            let mut t = w.open_table(BLOB_VERSIONS).unwrap();
            let had = t.remove((vdoc, logged)).unwrap().is_some();
            assert!(had, "control: the logged version's row");
        });
        println!("N-1 OPEN PATHS v.idx's version {logged} removed: its verb log is stale");
    }

    // the earlier release is v0.29.0 or later (N1_PREV_029, set by tools/n1/n1.sh): it knows both
    // bits and opens every variant as `off`'s (v0.29.0: store/features.rs:64, :72, :75-80)
    let prev_029 = match std::env::var("N1_PREV_029").as_deref() {
        Ok("1") => true,
        Ok("0") => false,
        v => panic!("N1_PREV_029: 0 or 1, not {v:?} (set by tools/n1/n1.sh)"),
    };
    let expect = match sw {
        _ if prev_029 => "open".to_owned(),
        Switch::Off => "open".to_owned(),
        Switch::On => bit.map_or("refuse unwired".to_owned(), |b| format!("refuse {b}")),
        Switch::Packed => format!("refuse {FEATURE_PACKED_PROVENANCE}"),
    };
    fs::write(dir.join("expect.txt"), &expect).unwrap();
    let tables: Vec<String> = table_rows_for_tests(&db)
        .unwrap()
        .into_iter()
        .filter(|t| t.1 > 0)
        .map(|t| format!("{}={}", t.0, t.1))
        .collect();
    println!(
        "N-1 OPEN PATHS the store's tables (rows): {}",
        tables.join(" ")
    );
    println!(
        "N-1 OPEN PATHS this build wrote it ({}, switch {sw:?}); the earlier release: {expect}",
        if sweep { "open-sweep" } else { "blob-purge" }
    );
}

/// What the earlier release left, read by this build: every doc, its edit where it opened the
/// store, the version its purge took gone, the doc set aside still listed, the stale verb log gone.
#[test]
#[ignore = "N-1: tools/n1/n1.sh node-open-sweep and node-blob-purge"]
fn n1_open_paths_after() {
    let (dir, sw, sweep) = (out(), switch(), sweep());
    let db = dir.join("docs.redb");
    let opened = file(&dir, "expect.txt") == "open";
    let (o, _) = open(&dir, sw);
    let s = o.m.open(Arc::new(MD), &key("a.md"), None).unwrap();
    let c = join(&s, "own");
    let now = if opened { "a-prev.txt" } else { "a.txt" };
    assert_eq!(text(&s, c), file(&dir, now), "row: a.md, as {now}");
    let all = s.versions(c).unwrap();
    for (name, f) in [("the first", "a-first.txt"), ("the second", "a-second.txt")] {
        let v = all.iter().find(|v| v.name.as_deref() == Some(name));
        let v = v.unwrap_or_else(|| panic!("row: a.md's version {name:?}"));
        assert_eq!(s.show(c, v.id).unwrap()[0].1, file(&dir, f), "row: {name}");
    }

    let b =
        o.m.open_blob(Arc::new(AnyFile), &key("b.bin"), None)
            .unwrap();
    let bc = b.join(person("own"), Stay::Held).unwrap().conn;
    let head = num(&dir, "b-head.txt");
    assert_eq!(b.status().unwrap().version, head, "row: b.bin's head");
    let held = fs::read(dir.join("b-head.bytes")).unwrap();
    assert_eq!(bytes_at(&b, bc, head), held, "row: b.bin's head bytes");
    let gone = num(&dir, "b-purge.txt");
    let purged = !sweep && opened;
    match b.read_version(bc, gone) {
        Ok(_) if purged => panic!("row: the version the earlier release purged reads"),
        Err(e) if !purged => panic!("row: b.bin's version {gone}: {e:?}"),
        _ => {}
    }

    let v =
        o.m.open_blob(Arc::new(AnyFile), &key("v.idx"), None)
            .unwrap();
    let vc = v.join(person("own"), Stay::Held).unwrap().conn;
    let vhead = num(&dir, "v-head.txt");
    let held = fs::read(dir.join("v-head.bytes")).unwrap();
    assert_eq!(bytes_at(&v, vc, vhead), held, "row: v.idx's head bytes");
    let logged = num(&dir, "v-logged.txt");
    if !sweep {
        let log = v
            .verb_log(vc, logged)
            .unwrap()
            .expect("row: v.idx's verb log");
        assert_eq!(
            log.log.calls[0].argv[4], STALE,
            "row: the verb log as recorded"
        );
    }

    let aside = o.m.docs_aside().unwrap();
    assert_eq!(
        aside.len(),
        1,
        "row: the doc set aside is listed: {aside:?}"
    );
    assert_eq!(aside[0].was, Some(key("bad.md")), "row: where it was");
    drop((s, b, v));
    o.close();
    // open-sweep: the earlier release's open swept the log, or (refused) this build's did
    let stale = in_file(&db, STALE.as_bytes());
    assert_eq!(
        stale > 0,
        !sweep,
        "row: the verb log in the file ({stale} times)"
    );
    println!(
        "N-1 OPEN PATHS this build read a.md, b.bin, v.idx ({}, switch {sw:?}; the earlier: {})",
        if sweep { "open-sweep" } else { "blob-purge" },
        if opened {
            "opened the store"
        } else {
            "refused it"
        }
    );
}
