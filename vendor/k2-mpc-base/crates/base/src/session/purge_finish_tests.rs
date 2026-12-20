//! A purge whose store part has committed finishes: every step after it passes over what it
//! can't read and says so, and the store file is rewritten and `Purged` raised whatever it met.
//!
//! The row: a doc promoted from tier 0 keeps two any-file versions, one of them damaged; a
//! person's removal and a purge of the whole history each answer `Ok`, with the kept versions
//! they didn't reach counted (`NotReached::Tier0History`), and after the second the store file
//! holds none of the text it erased.
//!
//! Plants (`MPC_BETA_PLANT`), each caught at its row's own assert: at "a person's removal
//! finishes", `purge-reads-kept-versions-strictly` (the tier-0 versions read strictly again after
//! the commit) and `names-read-kept-versions-strictly` (the names a person's removal leaves,
//! counted strictly); at "names nobody removed", `removal-keeps-kept-version-authors`; at "answers
//! Ok after its commit", `purge-fails-on-its-removals`; at "a purge of the whole history finishes",
//! `whole-purge-reads-kept-names-strictly` (the names of the kept versions forgotten strictly); at
//! "row: after a purge of the whole history: threads that count", `nobodys-removal-counts` (the
//! whole-history purge's removed mark by nobody taken for a delete, and the threads it emptied
//! counting again).

use std::cell::Cell;
use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use super::*;
use crate::blob::{BlobConfig, BlobStore};
use crate::differential::{with_chunk_hook, ChunkStep};
use crate::doc::Edit;
use crate::store::{DocId, DocKey, DocStore};
use crate::text::diff::Hunk;

const ROOT: &str = TextFilePack::ROOT;
/// Text no other byte of the store's file holds.
const BOB_TEXT: &str = "zq7-bob-wrote-0001-kfjw-gone\n";
const ANN_TEXT: &str = "zq7-ann-wrote-0002-mxqz-gone\n";

struct H(AtomicU64);

impl Host for H {
    fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
        Rights::full().with_owner(true)
    }
    fn now_ms(&self) -> u64 {
        self.0.fetch_add(1, Ordering::SeqCst)
    }
    fn on_event(&self, _: &AuditEvent) {}
}

fn key() -> DocKey {
    DocKey {
        space: "ws".into(),
        path: "notes.md".into(),
    }
}

fn person(pid: &str) -> Participant {
    Participant::new(pid, pid, "#123456", ParticipantKind::Person, "tab")
}

fn edit(s: &Session, c: ConnId, start: usize, end: usize, insert: &str) {
    let hunks = vec![Hunk {
        start,
        end,
        insert: insert.into(),
    }];
    let root = ROOT.to_owned();
    s.edit(c, vec![Edit::Text { root, hunks }], None).unwrap();
}

#[test]
fn a_removal_and_a_purge_over_an_unreadable_kept_version_finish() {
    let dir = std::env::temp_dir().join(format!("k2mb-purge-finish-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("ws")).unwrap();
    let dir = fs::canonicalize(dir).unwrap();
    let (ws, file) = (dir.join("ws"), dir.join("ws/notes.md"));
    let host = Arc::new(H(AtomicU64::new(1_800_000_000_000)));
    let store = Arc::new(DocStore::open(dir.join("docs.redb")).unwrap());
    let h = host.clone();
    let blobs = BlobStore::open(
        store.clone(),
        dir.join("blobs"),
        BlobConfig::default(),
        Arc::new(move || h.0.load(Ordering::SeqCst)),
    )
    .unwrap();
    let config = Config {
        edit_rate_per_s: 1_000_000,
        edit_burst: 1_000_000,
        idle_leave_ms: u64::MAX / 4,
        ..Config::default()
    };
    let mgr = SessionManager::new(store.clone(), host.clone(), config);
    let mgr = mgr.with_blob_store(Arc::new(blobs));
    let md: Arc<dyn Pack> = Arc::new(TextFilePack::new("markdown", 4 << 20));

    // an any-file doc: two versions that aren't text, then text
    fs::write(&file, b"\0kept one\n").unwrap();
    let b = mgr
        .open_blob_file(Arc::new(AnyFile), &key(), &file, &ws)
        .unwrap();
    let ann = b.join(person("ann"), Stay::Held).unwrap().conn;
    let bob = b.join(person("bob"), Stay::Held).unwrap().conn;
    b.write_bytes(bob, b"\0kept two\n", 1).unwrap();
    b.write_bytes(ann, b"live text\n", 2).unwrap();
    drop(b);
    let (t, done) = mgr.promote_blob_file(md, &key(), &file, &ws).unwrap();
    assert_eq!(done.tier0_kept(), 2, "control: two any-file versions kept");
    let id = store.find(&key()).unwrap().unwrap();

    // text each wrote and took out again: history only
    let ann = t.join(person("ann"), Stay::Held).unwrap().conn;
    let bob = t.join(person("bob"), Stay::Held).unwrap().conn;
    edit(&t, bob, 0, 0, BOB_TEXT);
    edit(&t, ann, 0, BOB_TEXT.len(), "");
    edit(&t, ann, 0, 0, ANN_TEXT);
    edit(&t, ann, 0, ANN_TEXT.len(), "");
    assert_eq!(t.read(ann).unwrap().text_by_root[0].1, "live text\n");
    let needles = [
        BOB_TEXT.trim_end().as_bytes(),
        ANN_TEXT.trim_end().as_bytes(),
    ];
    assert!(
        !store.scan_for(&needles).unwrap().is_empty(),
        "control: the store's file holds the text before the purge"
    );

    // the first kept version's record damaged
    store.damage_blob_version_for_tests(id, 1);
    assert!(store.blob_versions(id).is_err(), "control: it doesn't read");

    // a person's removal: committed, then every step after it
    let removal = t.purge(
        ann,
        PurgeRequest::new(PurgeScope::Participant {
            pid: "bob".into(),
            pseudonym: "erased-1".into(),
        }),
    );
    let out = match removal {
        Ok(out) => out,
        Err(e) => panic!("row: a person's removal finishes over an unreadable kept version: {e}"),
    };
    assert!(
        out.not_reached.contains(&NotReached::Tier0History(2)),
        "row: the removal says the two kept versions weren't reached, the unreadable one \
         among them: {:?}",
        out.not_reached
    );
    assert!(out.rewrite.is_some(), "row: the removal's rewrite ran");
    println!("PURGE-FINISH removal: Ok, Tier0History(2)");

    // the whole history: the readable kept version purged, the unreadable one said
    let purge = t.purge(ann, PurgeRequest::new(PurgeScope::History));
    let left = store.scan_for(&needles).unwrap();
    assert!(
        left.is_empty(),
        "row: after a purge of the whole history the store's file holds none of the erased \
         text ({} found)",
        left.len()
    );
    let out = match purge {
        Ok(out) => out,
        Err(e) => panic!("row: a purge of the whole history finishes: {e}"),
    };
    assert_eq!(
        out.counts.blob_versions, 1,
        "row: the readable kept version purged"
    );
    assert!(
        out.not_reached.contains(&NotReached::Tier0History(1)),
        "row: the purge says the unreadable kept version wasn't reached: {:?}",
        out.not_reached
    );
    assert!(out.rewrite.is_some(), "row: the purge's rewrite ran");
    println!("PURGE-FINISH history: Ok, blob_versions=1, Tier0History(1), scan clean");

    drop(t);
    let _ = mgr.release();
    let _ = fs::remove_dir_all(&dir);
}

/// A store, a blob store and a manager in a folder of their own, with the folder, the workspace
/// and the file `notes.md` in it.
struct Setup {
    dir: PathBuf,
    ws: PathBuf,
    file: PathBuf,
    store: Arc<DocStore>,
    blobs: Arc<BlobStore>,
    mgr: SessionManager,
}

fn setup(tag: &str, bc: BlobConfig) -> Setup {
    let name = format!("k2mb-purge-finish-{tag}-{}", std::process::id());
    let dir = std::env::temp_dir().join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("ws")).unwrap();
    let dir = fs::canonicalize(dir).unwrap();
    let (ws, file) = (dir.join("ws"), dir.join("ws/notes.md"));
    let host = Arc::new(H(AtomicU64::new(1_800_000_000_000)));
    let store = Arc::new(DocStore::open(dir.join("docs.redb")).unwrap());
    let h = host.clone();
    let blobs = BlobStore::open(
        store.clone(),
        dir.join("blobs"),
        bc,
        Arc::new(move || h.0.load(Ordering::SeqCst)),
    )
    .unwrap();
    let blobs = Arc::new(blobs);
    let config = Config {
        edit_rate_per_s: 1_000_000,
        edit_burst: 1_000_000,
        idle_leave_ms: u64::MAX / 4,
        ..Config::default()
    };
    let mgr = SessionManager::new(store.clone(), host, config);
    let mgr = mgr.with_blob_store(blobs.clone());
    Setup {
        dir,
        ws,
        file,
        store,
        blobs,
        mgr,
    }
}

/// A person's removal from a promoted doc reaches the any-file versions it kept, as a blob doc's
/// own removal does: the version a person wrote and the one an agent wrote on their behalf (and
/// its approval) name the pseudonym, and the person's id and display name are in none of their
/// records. Plant `removal-keeps-kept-version-authors` caught at "names nobody removed".
#[test]
fn a_removal_renames_the_person_in_the_kept_any_file_versions() {
    const PID: &str = "pid-of-bob-zq9x";
    const NAME: &str = "Display Name Of Bob Zq9x";
    const PS: &str = "erased-7";
    let Setup {
        dir,
        ws,
        file,
        store,
        mgr,
        ..
    } = setup("renames", BlobConfig::default());
    let bob = Participant::new(PID, NAME, "#123456", ParticipantKind::Person, "tab");
    let bot =
        Participant::new("bot", "Bot", "#654321", ParticipantKind::Agent, "cli").on_behalf_of(PID);
    fs::write(&file, b"\0kept one\n").unwrap();
    let b = mgr
        .open_blob_file(Arc::new(AnyFile), &key(), &file, &ws)
        .unwrap();
    let ann = b.join(person("ann"), Stay::Held).unwrap().conn;
    let cb = b.join(bob, Stay::Held).unwrap().conn;
    let ca = b.join(bot, Stay::Held).unwrap().conn;
    b.write_bytes(cb, b"\0kept two\n", 1).unwrap();
    b.write_bytes(ca, b"\0kept three\n", 2).unwrap();
    b.write_bytes(ann, b"live text\n", 3).unwrap();
    drop(b);
    let md: Arc<dyn Pack> = Arc::new(TextFilePack::new("markdown", 4 << 20));
    let (t, done) = mgr.promote_blob_file(md, &key(), &file, &ws).unwrap();
    assert_eq!(
        done.tier0_kept(),
        3,
        "control: three any-file versions kept"
    );
    let id = store.find(&key()).unwrap().unwrap();
    // every place a kept version or its approval names someone
    let names = || -> Vec<String> {
        let mut out = Vec::new();
        for (_, v) in store.blob_versions(id).unwrap() {
            out.push(v.author.clone());
            out.push(v.author_name.clone());
            out.extend(v.on_behalf_of.clone());
        }
        for (_, a) in store.blob_approvals(id).unwrap() {
            out.push(a.author.clone());
            out.push(a.on_behalf_of.clone());
            out.extend(a.by.clone());
        }
        out
    };
    let before = names();
    assert!(
        before.iter().any(|n| n == PID) && before.iter().any(|n| n == NAME),
        "control: the kept versions name the person: {before:?}"
    );
    assert!(
        !store.blob_approvals(id).unwrap().is_empty(),
        "control: the agent's version has its approval"
    );

    let ann = t.join(person("ann"), Stay::Held).unwrap().conn;
    let erase = PurgeScope::Participant {
        pid: PID.into(),
        pseudonym: PS.into(),
    };
    t.purge(ann, PurgeRequest::new(erase)).unwrap();
    let after = names();
    assert!(
        !after.iter().any(|n| n.contains(PID) || n.contains(NAME)),
        "row: the kept versions and their approvals names nobody removed: {after:?}"
    );
    let log = t.tier0_log(ann).unwrap();
    let by = |vid: u64| log.iter().find(|e| e.id == vid).unwrap();
    assert_eq!(
        (by(2).author.as_str(), by(2).author_name.as_str()),
        (PS, PS),
        "row: the version they wrote names the pseudonym"
    );
    assert_eq!(
        by(3).on_behalf_of.as_deref(),
        Some(PS),
        "row: the version written on their behalf names the pseudonym"
    );
    println!(
        "PURGE-FINISH renames: {} names before, none of the person's after",
        before.len()
    );

    drop(t);
    let _ = mgr.release();
    let _ = fs::remove_dir_all(&dir);
}

/// `n` bytes that read as no text, from `seed`.
fn noise(seed: u64, n: usize) -> Vec<u8> {
    let mut s = seed;
    (0..n)
        .map(|_| {
            s = s.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let z = (s ^ (s >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            (z >> 56) as u8
        })
        .collect()
}

/// What only the first version holds.
const MARK: &[u8] = b"purge-finish: only the first version holds these bytes, q7w2";

/// An any-file doc of chunked versions: the first a large file with [`MARK`] in it (chunks only it
/// holds), the second the same file without. Its session, a connection of `ann`, and the doc's id.
fn chunked_doc(s: &Setup) -> (Arc<BlobSession>, ConnId, DocId) {
    let base = noise(19, 3 << 20);
    let mut v1 = base.clone();
    let at = 3 << 19;
    v1[at..at + MARK.len()].copy_from_slice(MARK);
    fs::write(&s.file, &v1).unwrap();
    let b = s
        .mgr
        .open_blob_file(Arc::new(AnyFile), &key(), &s.file, &s.ws)
        .unwrap();
    let c = b.join(person("ann"), Stay::Held).unwrap().conn;
    b.write_bytes(c, &base, 1).unwrap();
    let id = s.store.find(&key()).unwrap().unwrap();
    let r = s.blobs.chunk_report("ws", id).unwrap();
    assert!(
        r.manifests.len() == 2,
        "control: two chunked versions: {:?}",
        r.manifests
    );
    (b, c, id)
}

/// A purge's removals that fail after its commit (the removal list can't be performed): every
/// segment file the list holds is made a folder no removal deletes, then the removals fail. How
/// many it made.
fn removals_fail(
    blobs: Arc<BlobStore>,
    doc: DocId,
    made: Rc<Cell<usize>>,
) -> impl FnMut(ChunkStep) -> bool {
    move |step| {
        if step != ChunkStep::Removals {
            return false;
        }
        let r = blobs.chunk_report("ws", doc).unwrap();
        let named: HashSet<u64> = r.segments.iter().map(|x| x.0).collect();
        let dir = blobs.segment_dir("ws", doc).unwrap();
        for (name, _) in &r.files {
            let seg = name
                .strip_suffix(".seg")
                .and_then(|n| n.parse::<u64>().ok());
            if seg.is_some_and(|x| !named.contains(&x)) {
                let p = dir.join(name);
                fs::remove_file(&p).unwrap();
                fs::create_dir(&p).unwrap();
                fs::write(p.join("left"), b"x").unwrap();
                made.set(made.get() + 1);
            }
        }
        true
    }
}

/// The ids a purge of version `vid` erased: its file id and the chunks only it held (`before`,
/// the doc's chunk ids before the purge).
fn erased_ids(s: &Setup, doc: DocId, file: &[u8], before: &HashSet<[u8; 32]>) -> Vec<Vec<u8>> {
    let after: HashSet<[u8; 32]> = s
        .blobs
        .chunk_report("ws", doc)
        .unwrap()
        .chunks
        .iter()
        .map(|c| c.0)
        .collect();
    let mut out = vec![file.to_vec()];
    out.extend(before.difference(&after).map(|c| c.to_vec()));
    out
}

/// The doc's chunk ids now.
fn chunk_ids(s: &Setup, doc: DocId) -> HashSet<[u8; 32]> {
    let r = s.blobs.chunk_report("ws", doc).unwrap();
    r.chunks.iter().map(|c| c.0).collect()
}

/// A tier-0 purge whose removals fail after its commit still finishes: it answers `Ok`, counts the
/// segment files left (`NotReached::LeftForBlobGc`), runs its rewrite, and the store's file holds
/// no id of what it erased. On a promoted doc (`Session::purge_tier0`) and on a blob doc
/// (`BlobSession::purge`). Plant `purge-fails-on-its-removals` caught at "answers Ok after its
/// commit".
#[test]
fn a_purge_whose_removals_fail_after_its_commit_finishes() {
    let bc = BlobConfig {
        chunked_versions: true,
        ..BlobConfig::default()
    };
    for promoted in [true, false] {
        let s = setup(&format!("removals-{promoted}"), bc.clone());
        let (b, c, id) = chunked_doc(&s);
        let file = s.store.blob_versions(id).unwrap()[0].1.blob;
        let before = chunk_ids(&s, id);
        let made = Rc::new(Cell::new(0));
        let hook = removals_fail(s.blobs.clone(), id, made.clone());
        let (out, t) = if promoted {
            b.write_bytes(c, b"live text\n", 2).unwrap();
            drop(b);
            let md: Arc<dyn Pack> = Arc::new(TextFilePack::new("markdown", 4 << 20));
            let got = s.mgr.promote_blob_file(md, &key(), &s.file, &s.ws);
            let (t, done) = got.unwrap();
            assert_eq!(done.tier0_kept(), 2, "control: both kept");
            let c = t.join(person("ann"), Stay::Held).unwrap().conn;
            let out = with_chunk_hook(hook, || t.purge_tier0(c, Some(1)));
            (out, Some(t))
        } else {
            let out = with_chunk_hook(hook, || b.purge(c, Some(1)));
            (out, None)
        };
        let out = match out {
            Ok(out) => out,
            Err(e) => panic!("row: promoted={promoted}: answers Ok after its commit: {e}"),
        };
        assert!(
            made.get() > 0,
            "control: promoted={promoted}: the purge's commit left segment files to remove"
        );
        assert!(
            out.not_reached
                .contains(&NotReached::LeftForBlobGc(made.get() as u64)),
            "row: promoted={promoted}: the segment files left are counted: {:?}",
            out.not_reached
        );
        assert!(
            out.rewrite.is_some(),
            "row: promoted={promoted}: the rewrite ran"
        );
        let needles = erased_ids(&s, id, file.as_bytes(), &before);
        assert!(
            needles.len() > 1,
            "control: chunks only the first version held"
        );
        let refs: Vec<&[u8]> = needles.iter().map(Vec::as_slice).collect();
        let found = s.store.scan_for(&refs).unwrap();
        assert!(
            found.is_empty(),
            "row: promoted={promoted}: the store's file holds no id the purge erased ({} found)",
            found.len()
        );
        println!(
            "PURGE-FINISH removals promoted={promoted}: left {}, rewritten, scan clean",
            made.get()
        );
        drop(t);
        let _ = s.mgr.release();
        let _ = fs::remove_dir_all(&s.dir);
    }
}

/// Threads counted live (the threads cap, in memory) through a promoted doc's purges, which
/// purge-finish makes finish whatever they meet: a purge of bob's text (his open thread holds only
/// his comment, which it takes), his removal (ann's thread holds hers and his reply) and a purge of
/// the whole history. After each the count the next thread write reads (a purge forgets the kept
/// one, made again from the threads) is the count the threads give (`check_live`), as the threads'
/// own rule says whether each still counts. The whole history empties every comment,
/// and no thread counts after it. Plant `nobodys-removal-counts` caught at "threads that count".
#[test]
fn a_promoted_docs_threads_count_as_they_are_after_its_purges() {
    use crate::annot::{NewAnchor, NewComment};
    let dir = std::env::temp_dir().join(format!("k2mb-purge-threads-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("ws")).unwrap();
    let dir = fs::canonicalize(dir).unwrap();
    let (ws, file) = (dir.join("ws"), dir.join("ws/notes.md"));
    let host = Arc::new(H(AtomicU64::new(1_800_000_000_000)));
    let store = Arc::new(DocStore::open(dir.join("docs.redb")).unwrap());
    let h = host.clone();
    let blobs = BlobStore::open(
        store.clone(),
        dir.join("blobs"),
        BlobConfig::default(),
        Arc::new(move || h.0.load(Ordering::SeqCst)),
    )
    .unwrap();
    let config = Config {
        edit_rate_per_s: 1_000_000,
        edit_burst: 1_000_000,
        idle_leave_ms: u64::MAX / 4,
        ..Config::default()
    };
    let mgr = SessionManager::new(store.clone(), host.clone(), config);
    let mgr = mgr.with_blob_store(Arc::new(blobs));
    let md: Arc<dyn Pack> = Arc::new(TextFilePack::new("markdown", 4 << 20));
    fs::write(&file, b"\0kept one\n").unwrap();
    let b = mgr
        .open_blob_file(Arc::new(AnyFile), &key(), &file, &ws)
        .unwrap();
    let ann = b.join(person("ann"), Stay::Held).unwrap().conn;
    let bob = b.join(person("bob"), Stay::Held).unwrap().conn;
    let note = |c, t: &str| b.comment(c, NewComment::new(NewAnchor::Doc, t)).unwrap();
    note(bob, BOB_TEXT);
    let hers = note(ann, ANN_TEXT).id;
    b.reply(bob, hers, "bob's reply".into(), Vec::new(), Vec::new())
        .unwrap();
    b.write_bytes(ann, b"live text\n", 1).unwrap();
    drop(b);
    let (t, _) = mgr.promote_blob_file(md, &key(), &file, &ws).unwrap();
    let id = store.find(&key()).unwrap().unwrap();
    let (kept, threads) = store.annot_live_for_tests(id);
    assert_eq!((kept, threads), (2, 2), "control: both threads count");
    let own = t.join(person("own"), Stay::Held).unwrap().conn;
    // each purge, and how many threads count after it: bob's comment taken by a purge of its
    // text leaves his thread with none (it stops counting: the store purge forgets the count);
    // his removal then takes his reply in ann's, which still holds hers; a purge of the whole
    // history empties every comment (a removed mark by nobody), and no thread counts: the row
    let bobs = PurgeScope::Text(BOB_TEXT.trim_end().into());
    let erase = PurgeScope::Participant {
        pid: "bob".into(),
        pseudonym: "erased-1".into(),
    };
    let whole = PurgeScope::History;
    for (what, scope, want, kind) in [
        ("a purge of bob's text", bobs, 1, "control"),
        ("bob's removal", erase, 1, "control"),
        ("a purge of the whole history", whole, 0, "row"),
    ] {
        t.purge(own, PurgeRequest::new(scope)).unwrap();
        let (kept, threads) = store.annot_live_for_tests(id);
        println!("THREADS after {what}: kept {kept}, the threads give {threads}");
        assert_eq!(
            kept, threads,
            "row: after {what}: the count is the threads'"
        );
        assert_eq!(threads, want, "{kind}: after {what}: threads that count");
        assert_eq!(
            store.annot_live_kept_for_tests(id),
            None,
            "row: after {what}: the kept count is forgotten, made again at the next write"
        );
    }
    drop(t);
    let _ = fs::remove_dir_all(&dir);
}
