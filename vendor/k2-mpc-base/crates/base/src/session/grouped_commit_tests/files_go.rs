//! A file of the blob store goes only once the disk has the commit that stopped naming it. With
//! grouped commits (`CommitDurability::Grouped`) a commit may still be lost when the process
//! stops, and the store then names again what it named before: a file removed on that commit's
//! word is missing for good.
//!
//! Each row runs a call that removes files in a child process (this test binary run again), and
//! kills it (`SIGKILL`) with the files gone and no later commit made. The store is grouped at
//! 1,024 changes and 10 s of a clock that stands still, so no group goes to disk by itself. After
//! the kill every version kept reads back byte for byte, and no version is listed without its
//! content.
//!
//! - `gc`'s compaction, and a purge's, of a chunked doc, also of a segment retention emptied; a
//!   rechunk; a purge of a whole-file version; a space's key destroyed.
//! - `a_compaction_whose_commit_fails_keeps_what_it_wrote`: the disk refuses the compaction's
//!   commit, but what it wrote stays readable, as a process reads it after its own failed sync:
//!   the store opened again may name the new segments.
//! - `only_the_commits_a_removal_stands_on_wait`: writes, retention and a `gc` with nothing to
//!   remove wait for the disk as often as before, which is never here; a `gc` that removes does.
//!
//! Plants (`MPC_BETA_PLANT`), one per run: `barrier-skipped-compaction`,
//! `barrier-skipped-version-purge`, `barrier-skipped-rechunk`, `barrier-skipped-space-erase`,
//! `barrier-skipped-blob-gc`, `failed-compaction-removes-its-files`.

use std::collections::BTreeSet;
use std::io::Read;

use super::*;
use crate::blob::{BlobConfig, BlobStore};
use crate::differential::{with_chunk_hook, ChunkStep};
use crate::store::power_loss::PowerLoss;
use crate::store::DocId;

const CHILD: &str = "K2MB_FILES_CHILD";
const MIB: usize = 1 << 20;
const BIG: &str = "big.bin";

/// Deterministic bytes (splitmix64 from `seed`).
fn data(seed: u64, n: usize) -> Vec<u8> {
    let mut s = seed;
    (0..n)
        .map(|_| {
            s = s.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let z = (s ^ (s >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            (z >> 56) as u8
        })
        .collect()
}

struct Kit {
    store: Arc<DocStore>,
    blobs: Arc<BlobStore>,
    m: SessionManager,
}

impl Kit {
    fn on(store: DocStore, d: &Path, h: &Arc<H>, chunked: bool) -> Self {
        let store = Arc::new(store);
        let bc = BlobConfig {
            chunked_versions: chunked,
            // the store's clock stands still in these rows: what nothing references goes at once
            gc_grace_ms: 0,
            ..BlobConfig::default()
        };
        let clock = h.clone();
        let blobs = Arc::new(
            BlobStore::open(
                store.clone(),
                d.join("blobs"),
                bc,
                Arc::new(move || clock.now_ms()),
            )
            .unwrap(),
        );
        let m = manager(&store, h).with_blob_store(blobs.clone());
        Self { store, blobs, m }
    }

    fn open(d: &Path, h: &Arc<H>, chunked: bool) -> Self {
        let store = DocStore::open_with(d.join("docs.redb"), grouped_as(1024, 10_000)).unwrap();
        Self::on(store, d, h, chunked)
    }

    fn close(self) {
        self.m.release().unwrap();
    }

    /// The doc of `BIG`, made from `bytes` if it isn't there, and a connection of Ann's.
    fn doc(&self, bytes: &[u8]) -> (Arc<BlobSession>, ConnId, DocId) {
        let k = key(BIG);
        let s = self
            .m
            .open_blob(Arc::new(AnyFile), &k, Some(&mut &bytes[..]))
            .unwrap();
        let c = s
            .join(
                Participant::new("ann", "Ann", "#123456", ParticipantKind::Person, "cli"),
                Stay::Held,
            )
            .unwrap()
            .conn;
        (s, c, self.store.find(&k).unwrap().unwrap())
    }
}

fn write(s: &BlobSession, c: ConnId, bytes: &[u8]) {
    let base = s.status().unwrap().version;
    assert!(s.write_bytes(c, bytes, base).unwrap().changed);
}

/// Every file of the blob store's folder.
fn files(d: &Path) -> BTreeSet<PathBuf> {
    let (mut out, mut dirs) = (BTreeSet::new(), vec![d.join("blobs")]);
    while let Some(at) = dirs.pop() {
        for e in std::fs::read_dir(at).into_iter().flatten().flatten() {
            match e.path().is_dir() {
                true => dirs.push(e.path()),
                false => {
                    out.insert(e.path());
                }
            }
        }
    }
    out
}

/// In the child: run `act`, and once files that were there are gone, say so and wait for the
/// kill.
fn until_files_go(d: &Path, act: impl FnOnce()) {
    let (before, at) = (files(d), d.to_owned());
    with_chunk_hook(
        move |step| {
            if step == ChunkStep::FilesRemoved {
                let gone = before.difference(&files(&at)).count();
                if gone > 0 {
                    println!("FILES-CHILD GONE {gone}");
                    loop {
                        std::thread::park();
                    }
                }
            }
            false
        },
        act,
    );
    println!("FILES-CHILD KEPT");
}

/// Row `row` of this module: in the child, `act` on its folder; in the parent, that folder once
/// the child said its files were gone and was killed (`None`: this is the child).
fn killed_once_files_went(row: &str, act: impl FnOnce(&Path, &Arc<H>)) -> Option<PathBuf> {
    if let Ok(d) = std::env::var(CHILD) {
        act(Path::new(&d), &host(1_000_000));
        return None;
    }
    let d = dir("files");
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            format!("session::grouped_commit_tests::files_go::{row}").as_str(),
            "--exact",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(CHILD, &d)
        .stdout(std::process::Stdio::piped())
        .stderr(std::fs::File::create(d.join("child.err")).unwrap())
        .spawn()
        .unwrap();
    let mut gone = None;
    for line in BufReader::new(child.stdout.take().unwrap()).lines() {
        let line = line.unwrap();
        if let Some(at) = line.find("FILES-CHILD GONE ") {
            gone = line[at + "FILES-CHILD GONE ".len()..].parse::<u64>().ok();
            break;
        }
        if line.contains("FILES-CHILD KEPT") {
            break;
        }
    }
    child.kill().unwrap();
    let _ = child.wait();
    assert!(
        gone.is_some_and(|n| n > 0),
        "control {row}: the child's call removed files before the kill ({gone:?}; its stderr: {})",
        std::fs::read_to_string(d.join("child.err")).unwrap_or_default()
    );
    Some(d)
}

/// What [`BIG`] reads after the loss: `kept` (by version) byte for byte, and every version listed
/// has its content.
fn whole(row: &str, k: &Kit, kept: &[(u64, &[u8])]) {
    let (s, c, id) = k.doc(b"");
    let at = |vid: u64| {
        let mut out = Vec::new();
        s.file_at_to(c, vid, &mut out).map(|_| out)
    };
    for (vid, bytes) in kept {
        let got = at(*vid);
        assert!(
            got.as_ref().is_ok_and(|b| b == bytes),
            "row {row}: version {vid}, which was kept, reads back byte for byte: {:?}",
            got.map(|b| b.len())
        );
    }
    let listed = k.store.blob_versions(id).unwrap();
    let empty: Vec<u64> = listed
        .iter()
        .filter(|(vid, v)| !v.redacted && at(*vid).is_err())
        .map(|(vid, _)| *vid)
        .collect();
    assert!(
        empty.is_empty(),
        "row {row}: no version is listed without its content: {empty:?} of {}",
        listed.len()
    );
}

/// A doc's three versions: the second keeps the first MiB of the first, the third edits the
/// second, so once the first is gone a third of its segment is live.
fn three() -> [Vec<u8>; 3] {
    let v1 = data(1, 3 * MIB);
    let mut v2 = v1[..MIB].to_vec();
    v2.extend(data(2, 2 * MIB));
    let mut v3 = v2.clone();
    v3.extend_from_slice(b"and a line at the end");
    [v1, v2, v3]
}

/// The kit in `d`, the doc of [`three`] in it, every commit on disk.
fn with_three(d: &Path, h: &Arc<H>, chunked: bool) -> (Kit, Arc<BlobSession>, ConnId, DocId) {
    let [v1, v2, v3] = three();
    let k = Kit::open(d, h, chunked);
    let (s, c, id) = k.doc(&v1);
    write(&s, c, &v2);
    write(&s, c, &v3);
    k.store.flush().unwrap();
    (k, s, c, id)
}

#[test]
fn a_compaction_at_gc_never_loses_a_kept_version() {
    let row = "a_compaction_at_gc_never_loses_a_kept_version";
    let Some(d) = killed_once_files_went(row, |d, h| {
        let (k, _s, _c, id) = with_three(d, h, true);
        k.store.delete_blob_version(id, 1, h.now_ms()).unwrap();
        // the retention's commit is on disk: only the compaction's own can be lost
        k.store.flush().unwrap();
        until_files_go(d, || {
            k.blobs.gc().unwrap();
        });
    }) else {
        return;
    };
    let [_, v2, v3] = three();
    let k = Kit::open(&d, &host(2_000_000), true);
    whole("compaction", &k, &[(2, &v2), (3, &v3)]);
    k.close();
}

#[test]
fn a_purges_compaction_never_loses_a_kept_version() {
    let row = "a_purges_compaction_never_loses_a_kept_version";
    let Some(d) = killed_once_files_went(row, |d, h| {
        let (_k, s, c, _) = with_three(d, h, true);
        until_files_go(d, || {
            s.purge(c, Some(1)).unwrap();
        });
    }) else {
        return;
    };
    let [_, v2, v3] = three();
    let k = Kit::open(&d, &host(2_000_000), true);
    whole("purge, chunked", &k, &[(2, &v2), (3, &v3)]);
    k.close();
}

#[test]
fn a_purged_version_is_never_listed_without_its_content() {
    let row = "a_purged_version_is_never_listed_without_its_content";
    let Some(d) = killed_once_files_went(row, |d, h| {
        let (_k, s, c, _) = with_three(d, h, false);
        until_files_go(d, || {
            s.purge(c, Some(1)).unwrap();
        });
    }) else {
        return;
    };
    let [_, v2, v3] = three();
    let k = Kit::open(&d, &host(2_000_000), false);
    whole("purge, whole files", &k, &[(2, &v2), (3, &v3)]);
    k.close();
}

#[test]
fn a_version_retention_dropped_is_never_listed_without_its_content() {
    let row = "a_version_retention_dropped_is_never_listed_without_its_content";
    let Some(d) = killed_once_files_went(row, |d, h| {
        let k = Kit::open(d, h, true);
        let (s, c, id) = k.doc(&data(1, 2 * MIB));
        write(&s, c, &data(2, 2 * MIB));
        k.store.flush().unwrap();
        // nothing in the first version's segment is live once this is committed
        k.store.delete_blob_version(id, 1, h.now_ms()).unwrap();
        until_files_go(d, || {
            k.blobs.gc().unwrap();
        });
    }) else {
        return;
    };
    let k = Kit::open(&d, &host(2_000_000), true);
    whole("retention", &k, &[(2, &data(2, 2 * MIB))]);
    k.close();
}

/// A whole-file version retention dropped, its blob taken by a `gc` whose grace is shorter than a
/// group may wait (here none at all): the version isn't listed again without it.
#[test]
fn a_blob_gc_takes_at_once_was_let_go_for_good() {
    let row = "a_blob_gc_takes_at_once_was_let_go_for_good";
    let Some(d) = killed_once_files_went(row, |d, h| {
        let (k, _s, _c, id) = with_three(d, h, false);
        k.store.delete_blob_version(id, 1, h.now_ms()).unwrap();
        until_files_go(d, || {
            k.blobs.gc().unwrap();
        });
    }) else {
        return;
    };
    let [_, v2, v3] = three();
    let k = Kit::open(&d, &host(2_000_000), false);
    whole("gc with no grace", &k, &[(2, &v2), (3, &v3)]);
    k.close();
}

#[test]
fn a_rechunk_never_loses_a_version_it_converts() {
    let row = "a_rechunk_never_loses_a_version_it_converts";
    let Some(d) = killed_once_files_went(row, |d, h| {
        let (k, s, _, id) = with_three(d, h, false);
        drop(s);
        k.close();
        let k = Kit::open(d, h, true);
        until_files_go(d, || {
            k.blobs.rechunk("ws", id).unwrap();
        });
    }) else {
        return;
    };
    let [v1, v2, v3] = three();
    let k = Kit::open(&d, &host(2_000_000), true);
    whole("rechunk", &k, &[(1, &v1), (2, &v2), (3, &v3)]);
    k.close();
}

#[test]
fn a_spaces_key_is_gone_before_its_files_are() {
    let row = "a_spaces_key_is_gone_before_its_files_are";
    let Some(d) = killed_once_files_went(row, |d, h| {
        let (k, s, _, _) = with_three(d, h, false);
        drop(s);
        until_files_go(d, || {
            k.blobs.purge_space_key("ws").unwrap();
        });
    }) else {
        return;
    };
    let k = Kit::open(&d, &host(2_000_000), false);
    assert!(
        k.store.blob_space("ws").unwrap().is_none(),
        "row space: the key is destroyed once the space's files went"
    );
    k.close();
}

/// The disk refuses the compaction's commit, its writes still readable: the store opened on them
/// may hold the commit or not, and every kept version reads back either way.
#[test]
fn a_compaction_whose_commit_fails_keeps_what_it_wrote() {
    let [v1, v2, v3] = three();
    for settings in [StoreSettings::DEFAULT, grouped_as(1024, 10_000)] {
        let (d, h, layer) = (dir("files-fail"), host(1_000_000), PowerLoss::default());
        let path = d.join("docs.redb");
        let on = |l: &PowerLoss, h: &Arc<H>| {
            let store =
                DocStore::open_on_backend_for_tests(l.clone(), path.clone(), settings).unwrap();
            Kit::on(store, &d, h, true)
        };
        let k = on(&layer, &h);
        let (s, c, id) = k.doc(&v1);
        write(&s, c, &v2);
        write(&s, c, &v3);
        k.store.delete_blob_version(id, 1, h.now_ms()).unwrap();
        k.store.flush().unwrap();
        let disk = layer.clone();
        let out = with_chunk_hook(
            move |step| {
                if step == ChunkStep::CompactionRenamed {
                    disk.fail_next_sync_kept();
                }
                false
            },
            || k.blobs.gc(),
        );
        assert!(
            out.as_ref()
                .is_err_and(|e| e.to_string().contains("planted sync failure")),
            "control {settings:?}: the compaction's commit failed at the disk: {out:?}"
        );
        let image = layer.stopped();
        drop((s, k));
        let k = on(&PowerLoss::from_image(image), &host(2_000_000));
        whole("a failed commit", &k, &[(2, &v2), (3, &v3)]);
        k.close();
    }
}

/// The syncs of the store file, over each kind of call: none for what a host does all day, and
/// one commit for each removal that needs it.
#[test]
fn only_the_commits_a_removal_stands_on_wait() {
    for chunked in [false, true] {
        let (d, h, layer) = (dir("files-waits"), host(1_000_000), PowerLoss::default());
        let store = DocStore::open_on_backend_for_tests(
            layer.clone(),
            d.join("docs.redb"),
            grouped_as(1024, 10_000),
        )
        .unwrap();
        let k = Kit::on(store, &d, &h, chunked);
        let [v1, v2, v3] = three();
        let waits = |what: &str, want: bool, act: &mut dyn FnMut()| {
            let before = layer.syncs();
            act();
            let n = layer.syncs() - before;
            println!("chunked {chunked}: {what}: {n} syncs of the store file");
            assert_eq!(
                n > 0,
                want,
                "row waits (chunked {chunked}): {what} waits for the disk: {n} syncs"
            );
        };
        let (s, c, id) = k.doc(&v1);
        // a doc's first write raises its version floor, which waits (`seq_floor.rs`)
        write(&s, c, &v2);
        waits("a write", false, &mut || write(&s, c, &v3));
        waits("a gc with nothing to remove", false, &mut || {
            k.blobs.gc().unwrap();
        });
        waits("a version dropped by retention", false, &mut || {
            k.store.delete_blob_version(id, 1, h.now_ms()).unwrap();
        });
        // the whole file goes; of a chunked doc, the segment a third live is compacted
        waits("a gc that removes", true, &mut || {
            let n = files(&d);
            k.blobs.gc().unwrap();
            assert!(
                n.difference(&files(&d)).count() > 0,
                "control (chunked {chunked}): the gc removed a file"
            );
        });
        let mut now = Vec::new();
        s.read(c).unwrap().reader.read_to_end(&mut now).unwrap();
        assert!(now == v3, "control (chunked {chunked}): the doc reads");
    }
}
