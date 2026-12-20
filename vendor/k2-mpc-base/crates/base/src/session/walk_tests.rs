//! The walk back by character (`live/walk.rs`): whatever pieces a text was written in, after a purge
//! no version shows it and no revert, one after another, brings it back; a person's removal and a
//! purge of the changes that wrote it the same. Both engines. Plants (`MPC_BETA_PLANT`), each caught
//! at its row's assert: `walk-marks-dropped`, `walk-blank-fits-nothing`, `walk-versions-by-string`,
//! `walk-read-back-skipped`, `walk-stays-narrow`, `walk-unknown-authors-clean`,
//! `walk-wider-for-live-copies`, `walk-made-ranges-stale`.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use super::*;
use crate::store::{DocKey, DocStore};

const MD: TextFilePack = TextFilePack::new("markdown", 16 << 20);
const ROOT: &str = TextFilePack::ROOT;
const NAME: &str = "Ann Lee Smith";
const PIECES: [&str; 3] = ["Ann", "Lee", "Smith"];
const REST: &str = " wrote this today\nkept line\n";
/// Every way of writing the probe found a hole in.
const WAYS: [&str; 6] = [
    "letters",
    "letters there and back",
    "two pastes",
    "one word changed",
    "a save by another program",
    "one paste",
];

struct H(Arc<AtomicU64>);

impl Host for H {
    fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
        Rights::full().with_owner(true)
    }
    fn now_ms(&self) -> u64 {
        self.0.fetch_add(1, Ordering::SeqCst)
    }
    fn on_event(&self, _: &AuditEvent) {}
}

#[cfg(feature = "native")]
struct Keys;

#[cfg(feature = "native")]
impl NativeKeysFor for Keys {
    fn keys(&self, _: &DocKey, id: &crate::NativeDocId) -> Option<crate::NativeKeys> {
        let at = |label: &[u8]| crate::hash::sha256(&[label, &id.bytes()[..]].concat());
        Some(crate::NativeKeys::new(at(b"digest"), at(b"secret")))
    }
}

fn engines() -> &'static [bool] {
    match cfg!(feature = "native") {
        true => &[false, true],
        false => &[false],
    }
}

struct Fx {
    dir: PathBuf,
    store: Arc<DocStore>,
    mgr: SessionManager,
    s: Arc<Session>,
    own: ConnId,
    ed: ConnId,
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = self.mgr.release();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Fx {
    fn new(tag: &str, native: bool) -> Self {
        static N: AtomicU64 = AtomicU64::new(0);
        let n = N.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("k2mb-walk-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("ws")).unwrap();
        let dir = std::fs::canonicalize(dir).unwrap();
        let root = dir.join("ws");
        std::fs::write(root.join("d.md"), REST).unwrap();
        // the history details on: a removal goes by who wrote each version
        let on = crate::store::StoreSettings::DEFAULT.with_history_details(true);
        let store = Arc::new(DocStore::open_with(dir.join("docs.redb"), on).unwrap());
        let now = Arc::new(AtomicU64::new(1_800_000_000_000));
        let config = Config {
            edit_rate_per_s: 1_000_000,
            edit_burst: 1_000_000,
            idle_leave_ms: u64::MAX / 4,
            native_beta: cfg!(feature = "native"),
            ..Config::default()
        };
        let mgr = SessionManager::new(store.clone(), Arc::new(H(now)), config);
        #[cfg(feature = "native")]
        let mgr = mgr.with_native_keys(Arc::new(Keys));
        #[allow(unused_mut)]
        let mut opts = OpenOptions::new();
        #[cfg(feature = "native")]
        if native {
            opts = opts.engine(DocEngine::Native);
        }
        let _ = native;
        let key = DocKey {
            space: "ws".into(),
            path: "d.md".into(),
        };
        let s = mgr
            .open_file_with(Arc::new(MD), &key, &root.join("d.md"), &root, &opts)
            .unwrap();
        let join = |pid: &str| {
            let p = Participant::new(pid, pid, "#123456", ParticipantKind::Person, "tab");
            s.join(p, Stay::Held).unwrap().conn
        };
        let (own, ed) = (join("own"), join("ed"));
        Fx {
            dir,
            store,
            mgr,
            s,
            own,
            ed,
        }
    }

    fn file(&self) -> PathBuf {
        self.dir.join("ws").join("d.md")
    }

    fn text(&self) -> String {
        self.s.read(self.own).unwrap().text_by_root[0].1.to_string()
    }

    /// `ed` writes the name in front of the rest, the way `how` says; a version holds it. Returns
    /// the changes that wrote it (`from..=to`).
    fn write(&self, how: &str) -> (u64, u64) {
        let put = |c, t: &str| {
            self.s.replace_text(c, ROOT, &format!("{t}{REST}")).unwrap();
        };
        let from = self.s.status().unwrap().version + 1;
        match how {
            "letters" => (1..=NAME.len()).for_each(|n| put(self.ed, &NAME[..n])),
            "letters there and back" => (1..=NAME.len())
                .chain((1..NAME.len()).rev())
                .chain(1..=NAME.len())
                .for_each(|n| put(self.ed, &NAME[..n])),
            "two pastes" => {
                put(self.ed, "Ann Lee");
                put(self.ed, NAME);
            }
            _ => put(self.ed, NAME),
        }
        let to = self.s.status().unwrap().version;
        self.s.name_version(self.own, "with it", None).unwrap();
        (from, to)
    }

    /// The owner takes it away, the way `how` says.
    fn take(&self, how: &str) {
        match how {
            "one word changed" => {
                let t = format!("Bob Lee Smith{REST}");
                self.s.replace_text(self.own, ROOT, &t).unwrap();
                self.s.replace_text(self.own, ROOT, REST).unwrap();
            }
            "a save by another program" => {
                self.s.flush(self.own).unwrap();
                std::fs::write(self.file(), format!("Bob{REST}")).unwrap();
                self.s.file_changed().unwrap();
                self.s.replace_text(self.own, ROOT, REST).unwrap();
            }
            _ => {
                self.s.replace_text(self.own, ROOT, REST).unwrap();
            }
        };
        self.s.flush(self.own).unwrap();
    }

    /// What every version shows, and every text a revert brings back, one change after another,
    /// newest first: each that holds `what`.
    fn shows(&self, what: &[&str]) -> Vec<String> {
        let mut out = Vec::new();
        let holds = |t: &str| what.iter().any(|p| t.contains(p));
        for v in self.s.versions(self.own).unwrap() {
            let t = self.s.show(self.own, v.id).unwrap().remove(0).1;
            if holds(&t) {
                out.push(format!("version {}: {t:?}", v.id));
            }
        }
        let to = self.s.status().unwrap().version;
        for c in (1..=to).rev() {
            let r = self.s.revert(self.own, c, true);
            let t = self.text();
            if holds(&t) {
                out.push(format!("revert of {c} ({}): {t:?}", r.is_ok()));
            }
        }
        out
    }

    fn purge(&self, scope: PurgeScope) -> PurgeOutcome {
        self.s.purge(self.own, PurgeRequest::new(scope)).unwrap()
    }
}

/// A purge by text, every way it was written, both engines: no version shows a piece of it, no
/// revert brings one back, and the store's file has none of its bytes. The first pass found it all
/// (the read-back found nothing more). `walk-marks-dropped` fails at the read-back's rounds,
/// `walk-blank-fits-nothing` and `walk-versions-by-string` at what versions show.
#[test]
fn a_purged_text_is_gone_whatever_pieces_it_was_written_in() {
    for &native in engines() {
        for how in WAYS {
            let what = format!("row: native={native}: {how}");
            let f = Fx::new("text", native);
            f.write(how);
            f.take(how);
            assert!(
                !f.shows(&[NAME]).is_empty() || how == "one paste",
                "control: {what}: it was there"
            );
            let f = Fx::new("text", native);
            f.write(how);
            f.take(how);
            let out = f.purge(PurgeScope::Text(NAME.into()));
            assert_eq!(
                out.counts.read_back_rounds, 0,
                "{what}: the first pass found it all"
            );
            // "Bob Lee Smith" was a text of its own: its "Lee Smith" goes too, one too many
            let left = f.shows(&["Ann", NAME]);
            assert_eq!(left, Vec::<String>::new(), "{what}: what still shows it");
            let scan = f.store.scan_for(&[NAME.as_bytes()]).unwrap();
            assert!(scan.is_empty(), "{what}: the store's file: {scan:?}");
        }
    }
}

/// A person's removal: whatever they wrote, in whatever pieces, is in no version and comes back
/// with no revert. `walk-marks-dropped` fails here too.
#[test]
fn a_removed_persons_text_is_gone_whatever_pieces() {
    for &native in engines() {
        for how in WAYS.iter().filter(|w| **w != "a save by another program") {
            let what = format!("row: native={native}: {how}");
            let f = Fx::new("person", native);
            f.write(how);
            f.take(how);
            let scope = PurgeScope::Participant {
                pid: "ed".into(),
                pseudonym: "user-1".into(),
            };
            f.purge(scope);
            let left = f.shows(&PIECES);
            let left: Vec<_> = left
                .into_iter()
                .filter(|l| !l.contains("Bob Lee Smith"))
                .collect();
            assert_eq!(
                left,
                Vec::<String>::new(),
                "{what}: what still shows theirs"
            );
        }
    }
}

/// A purge of the changes that wrote it: the same.
#[test]
fn the_changes_that_wrote_it_take_it_everywhere() {
    for &native in engines() {
        for how in ["letters", "two pastes", "one paste"] {
            let what = format!("row: native={native}: {how}");
            let f = Fx::new("changes", native);
            let (from, to) = f.write(how);
            f.take(how);
            f.purge(PurgeScope::Changes { from, to });
            let left = f.shows(&PIECES);
            assert_eq!(left, Vec::<String>::new(), "{what}: what still shows it");
        }
    }
}

/// A version the history can't line up (one an older kit stored, its text another than the state
/// there) is searched for the text as written, short words too, and said: "versions older than the
/// history can tell apart". `walk-read-back-skipped` fails at the version's text.
#[test]
fn a_version_the_walk_cant_line_up_is_searched_and_told() {
    for &native in engines() {
        let what = format!("row: native={native}");
        let f = Fx::new("unlined", native);
        let id = f.store.find(&f.s.key().unwrap()).unwrap().unwrap();
        let seq = f.s.status().unwrap().version;
        let v = crate::store::Version {
            seq,
            at_ms: 1,
            reason: crate::store::VersionReason::Idle,
            name: None,
            authors: vec!["ed".into()],
            content: vec![(ROOT.into(), crate::doc::Neutral::Text(format!("Ann{REST}")))],
            codec: None,
        };
        let vid = f.store.put_version(id, &v).unwrap();
        let out = f.purge(PurgeScope::Text("Ann".into()));
        let t = f.s.show(f.own, vid).unwrap().remove(0).1;
        assert!(!t.contains("Ann"), "{what}: the version's own text: {t:?}");
        assert!(
            out.not_reached.contains(&NotReached::VersionsUnchecked(1)),
            "{what}: told: {:?}",
            out.not_reached
        );
    }
}

/// A text an earlier purge blanked a part of is still found where it stood: its blanked part fits
/// any character, so the rest of it goes too, both engines. The name is pasted in two pieces and
/// taken away in two; a purge of the first paste blanks "Ann Lee" where the second take-away
/// deleted it, and a purge by the name then takes " Smith" from the second paste and from the
/// change that deleted it. `walk-blank-fits-nothing` fails at what still shows a piece of it.
#[test]
fn a_text_partly_blanked_by_an_earlier_purge_is_still_found() {
    for &native in engines() {
        let what = format!("row: native={native}");
        let f = Fx::new("blanked", native);
        let (first, _) = f.write("two pastes");
        // taken away in two: " Smith", then "Ann Lee"
        let put = |t: &str| {
            f.s.replace_text(f.own, ROOT, &format!("{t}{REST}"))
                .unwrap();
        };
        put("Ann Lee");
        put("");
        f.purge(PurgeScope::Changes {
            from: first,
            to: first,
        });
        f.purge(PurgeScope::Text(NAME.into()));
        let left = f.shows(&PIECES);
        assert_eq!(
            left,
            Vec::<String>::new(),
            "{what}: what still shows a piece of it"
        );
    }
}

/// A person's removal, by the versions' authors, both engines. A version whose authors' row names
/// them loses their runs, though the walk can't line it up, and isn't told as unchecked. A version
/// the store can't say who wrote (no row) is searched for what they wrote and told: "versions that
/// couldn't be checked by who wrote them", never taken as clean. `walk-unknown-authors-clean`
/// fails at what is told.
#[test]
fn versions_are_cut_by_their_authors_and_one_without_is_searched_and_told() {
    for &native in engines() {
        let what = format!("row: native={native}");
        let f = Fx::new("authors", native);
        f.write("one paste");
        f.take("one paste");
        let id = f.store.find(&f.s.key().unwrap()).unwrap().unwrap();
        let seq = f.s.status().unwrap().version;
        let version = |at_ms: u64, text: &str| crate::store::Version {
            seq,
            at_ms,
            reason: crate::store::VersionReason::Idle,
            name: None,
            authors: vec!["own".into(), "ed".into()],
            content: vec![(ROOT.into(), crate::doc::Neutral::Text(text.into()))],
            codec: None,
        };
        // with its authors: "Bob wrote " by own, "quietly" by ed (in none of their changes: only the
        // row says it is theirs), the rest by own
        let mut a = crate::store::Authors::default();
        a.root();
        a.push("Bob wrote ".len() as u64, Some("own"));
        a.push("quietly".len() as u64, Some("ed"));
        a.push(REST.len() as u64, Some("own"));
        let cut = crate::store::Cut {
            version: version(2, &format!("Bob wrote quietly{REST}")),
            authors: Some(a),
            named_by: None,
        };
        let with = f.store.put_cut(id, cut, crate::store::KIT).unwrap();
        // without: an older kit's
        let without = f
            .store
            .put_version(id, &version(3, &format!("{NAME}{REST}")))
            .unwrap();
        let out = f.purge(PurgeScope::Participant {
            pid: "ed".into(),
            pseudonym: "user-1".into(),
        });
        let told = &out.not_reached;
        assert!(
            told.contains(&NotReached::VersionsNotCheckedByAuthor(1)),
            "{what}: told: {told:?}"
        );
        assert!(
            !told
                .iter()
                .any(|t| matches!(t, NotReached::VersionsUnchecked(_))),
            "{what}: told: {told:?}"
        );
        let shown = |v| f.s.show(f.own, v).unwrap().remove(0).1;
        assert_eq!(
            shown(with),
            format!("Bob wrote {REST}"),
            "{what}: by its authors"
        );
        let t = shown(without);
        assert!(
            !t.contains(NAME),
            "{what}: searched for what they wrote: {t:?}"
        );
    }
}

/// A read-back that still finds the text after its rounds goes wider, never stops: the whole
/// history before now goes, and the answer says so (`went_wider`), both engines. (The read-back is
/// made to find more every round, a test switch.) `walk-stays-narrow` fails at the answer.
#[test]
fn a_read_back_that_keeps_finding_takes_the_whole_history() {
    for &native in engines() {
        let what = format!("row: native={native}");
        let f = Fx::new("wider", native);
        f.write("two pastes");
        f.take("two pastes");
        super::live::read_back_always_finds(true);
        let out = f.purge(PurgeScope::Text(NAME.into()));
        super::live::read_back_always_finds(false);
        assert!(
            out.counts.went_wider,
            "{what}: went wider: {:?}",
            out.counts
        );
        assert_eq!(out.counts.read_back_rounds, 3, "{what}: its rounds");
        let scan = f.store.scan_for(&[NAME.as_bytes(), b"Ann Lee"]).unwrap();
        assert!(scan.is_empty(), "{what}: the store's file: {scan:?}");
    }
}

/// r10: the text still stands in the document, split by a line break typed inside it later.
/// `--and-remove` takes only whole copies, so it stays, and the walk finds it whole in a state made
/// only of live characters: erasing history can't change that, so the purge doesn't go wider. The
/// history before stays (a change that never touched the text reverts), and the preview and the
/// answer say where the text still stands (`NotReached::SplitInDocument(1)`, its two places in the
/// live text). Both engines. `walk-wider-for-live-copies` fails at "takes no history".
#[test]
fn a_copy_split_in_the_document_is_told_and_takes_no_history() {
    for &native in engines() {
        let what = format!("row: native={native}");
        let f = Fx::new("split", native);
        let put = |at: usize, insert: &str| {
            let hunk = crate::text::diff::Hunk {
                start: at,
                end: at,
                insert: insert.into(),
            };
            let edit = crate::Edit::Text {
                root: ROOT.into(),
                hunks: vec![hunk],
            };
            f.s.edit(f.ed, vec![edit], None).unwrap().version
        };
        let unrelated = put(REST.len() - 1, "s"); // "kept line" to "kept lines"
        put(0, NAME);
        put(7, "\n"); // "Ann Lee\n Smith"
        let now = format!("Ann Lee\n Smith{}", REST.replace("kept line", "kept lines"));
        assert_eq!(f.text(), now, "{what}: the text");
        let req = PurgeRequest::new(PurgeScope::Text(NAME.into())).and_remove();
        let split = vec![SplitCopy {
            root: ROOT.into(),
            spans: vec![0..7, 8..14],
        }];
        let preview = f.s.purge_preview(f.own, &req).unwrap();
        assert_eq!(preview.split, split, "{what}: the preview lists it first");
        let out = f.s.purge(f.own, req).unwrap();
        assert!(
            !out.counts.went_wider && out.counts.read_back_rounds == 0,
            "{what}: takes no history for it: {:?}",
            out.counts
        );
        assert!(
            out.removed.is_none(),
            "{what}: and_remove takes whole copies only"
        );
        assert!(
            out.not_reached.contains(&NotReached::SplitInDocument(1)),
            "{what}: told: {:?}",
            out.not_reached
        );
        assert_eq!(out.split, split, "{what}: its places");
        assert_eq!(f.text(), now, "{what}: the document as it was");
        let r = f.s.revert(f.own, unrelated, false).unwrap();
        assert!(
            matches!(r, UndoOutcome::Applied { .. }),
            "{what}: a change that never touched it reverts: {r:?}"
        );
        assert!(f.text().ends_with("kept line\n"), "{what}: {:?}", f.text());
    }
}

/// A text written whole is told by the words that changed: a word another person changed is theirs
/// whole, the letters it kept included. Ann writes two words, a version is cut; bob writes the text
/// whole with one word changed inside ("alpha" to "alpaca") and a new one, a version is cut. Both
/// engines, each person's removal in a run of its own:
/// - the walk's writer of every byte, in the live text and in each version as it was cut, is
///   blame's (in the live text by line, in a version by the row of its authors, blame's at the cut);
/// - what each version keeps is the version less exactly the bytes blame gave the person removed.
#[test]
fn the_walks_writers_are_blames_for_a_text_written_whole() {
    for &native in engines() {
        for gone in ["ed", "bob"] {
            let what = format!("row: native={native}: {gone} removed");
            let f = Fx::new("whole", native);
            let id = f.store.find(&f.s.key().unwrap()).unwrap().unwrap();
            let p = Participant::new("bob", "bob", "#654321", ParticipantKind::Person, "tab");
            let bob = f.s.join(p, Stay::Held).unwrap().conn;
            let put = |c, t: &str| {
                f.s.replace_text(c, ROOT, &format!("{t}{REST}"))
                    .unwrap()
                    .version
            };
            let ann_wrote = put(f.ed, "alpha\nbeta\n");
            let v1 = f.s.name_version(f.own, "ann's", None).unwrap();
            let bob_wrote = put(bob, "alpaca\nbeta\ngamma\n");
            let v2 = f.s.name_version(f.own, "bob's", None).unwrap();
            let who = |w: Option<u64>| match w {
                Some(s) if s == ann_wrote => "ed",
                Some(s) if s == bob_wrote => "bob",
                _ => "other",
            };
            // what blame says now, by line, and at each version, by byte (the row of its authors)
            let blame = f.s.blame(f.own, ROOT, None).unwrap();
            let by_line: Vec<(String, Option<u64>, String)> = blame
                .lines
                .iter()
                .map(|l| (l.text.clone(), l.change, l.author.clone()))
                .collect();
            let author = |t: &str| by_line.iter().find(|l| l.0 == t).map(|l| l.2.clone());
            assert_eq!(
                author("alpaca").as_deref(),
                Some("bob"),
                "{what}: {by_line:?}"
            );
            assert_eq!(author("beta").as_deref(), Some("ed"), "{what}: {by_line:?}");
            let at_cut = |vid| -> (String, Vec<&'static str>) {
                let text = f.s.show(f.own, vid).unwrap().remove(0).1;
                let runs = f
                    .store
                    .version_authors(id, vid)
                    .unwrap()
                    .expect("its authors");
                let mut by = Vec::new();
                for (len, p) in &runs.runs()[0] {
                    let p = match *p {
                        Some("ed") => "ed",
                        Some("bob") => "bob",
                        _ => "other",
                    };
                    by.extend(std::iter::repeat(p).take(*len as usize));
                }
                assert_eq!(by.len(), text.len(), "row: the authors cover the version");
                (text, by)
            };
            let cuts = [(v1, at_cut(v1), 11), (v2, at_cut(v2), 18)];
            f.purge(PurgeScope::Participant {
                pid: gone.into(),
                pseudonym: "user-1".into(),
            });
            // the live text, by line
            let writers = super::live::last_live_writers();
            let (_, wrote) = writers
                .iter()
                .find(|(r, _)| r == ROOT)
                .expect("the root walked");
            let text = f.text();
            let mut at = 0;
            let (mut differ, mut compared) = (Vec::new(), 0);
            // the lines ann and bob wrote (the rest is the file's first content: no change wrote it)
            for (t, change, by) in &by_line {
                let theirs = &wrote[at..at + t.len()];
                at += t.len() + 1;
                if by != "ed" && by != "bob" {
                    continue;
                }
                compared += 1;
                if theirs.iter().any(|w| w != change) {
                    differ.push(format!("{t:?}: blame {change:?}, walk {theirs:?}"));
                }
            }
            assert_eq!(at, text.len(), "{what}: lines cover the text");
            assert_eq!(compared, 3, "{what}: alpaca, beta and gamma compared");
            assert_eq!(
                differ,
                Vec::<String>::new(),
                "{what}: the walk's writers, live"
            );
            // each version as it was cut, by byte; and what it keeps
            let versions = super::live::last_version_writers();
            for (vid, (was, by), theirs) in &cuts {
                let (_, roots) = versions
                    .iter()
                    .find(|(v, _)| v == vid)
                    .unwrap_or_else(|| panic!("{what}: version {vid} lined up"));
                let (_, bytes, wrote) = roots.iter().find(|(r, _, _)| r == ROOT).unwrap();
                assert_eq!(
                    bytes.as_slice(),
                    was.as_bytes(),
                    "{what}: version {vid} as cut"
                );
                let walk: Vec<&str> = wrote.iter().map(|w| who(*w)).collect();
                let theirs_n = by.iter().filter(|p| **p != "other").count();
                assert_eq!(
                    theirs_n, *theirs,
                    "{what}: version {vid}: bytes ann and bob wrote"
                );
                let differ: Vec<usize> = (0..by.len()).filter(|i| walk[*i] != by[*i]).collect();
                assert_eq!(
                    differ,
                    Vec::<usize>::new(),
                    "{what}: version {vid}: the walk's writers"
                );
                let keeps: Vec<u8> = was
                    .bytes()
                    .zip(by)
                    .filter(|(_, p)| **p != gone)
                    .map(|(b, _)| b)
                    .collect();
                let now = f.s.show(f.own, *vid).unwrap().remove(0).1;
                assert_eq!(
                    now.as_bytes(),
                    keeps.as_slice(),
                    "{what}: version {vid} keeps"
                );
            }
        }
    }
}

/// The walk's time on a long history, both engines: the name written letter by letter, then 10,000
/// changes that take the text to 500 KB, then the name taken out. The purge finds it all, and the
/// time of the map built from scratch and of the walk after it are printed (`RUNREC`).
#[test]
fn the_walk_on_ten_thousand_changes_of_500_kb() {
    const CHANGES: u64 = 10_000;
    for &native in engines() {
        let what = format!("row: native={native}");
        let f = Fx::new("long", native);
        f.write("letters");
        let line = format!("{:<49}\n", "a line of the long history, kept as it was");
        let mut len = NAME.len() + REST.len();
        for n in 0..CHANGES {
            let hunk = crate::text::diff::Hunk {
                start: len,
                end: len,
                insert: line.clone(),
            };
            let edit = crate::Edit::Text {
                root: ROOT.into(),
                hunks: vec![hunk],
            };
            f.s.edit(f.ed, vec![edit], None).unwrap();
            len += line.len();
            if n % 1_000 == 999 {
                f.s.flush(f.ed).unwrap();
            }
        }
        let text = f.text();
        assert_eq!(text.len(), len, "{what}");
        assert!(len >= 500_000, "{what}: {len} bytes");
        f.s.replace_text(f.own, ROOT, &text[NAME.len()..]).unwrap();
        f.s.flush(f.own).unwrap();
        let changes = f.s.status().unwrap().version;
        assert!(changes > CHANGES, "{what}: {changes} changes");
        let out = f.purge(PurgeScope::Text(NAME.into()));
        let (map, walk) = super::live::last_walk_times();
        assert_eq!(
            out.counts.read_back_rounds, 0,
            "{what}: the first pass found it all"
        );
        let scan = f.store.scan_for(&[NAME.as_bytes()]).unwrap();
        assert!(scan.is_empty(), "{what}: the store's file: {scan:?}");
        eprintln!(
            "RUNREC {{\"run\":\"walk_time\",\"native\":{native},\"changes\":{changes},\"bytes\":{len},\"map_ms\":{},\"walk_ms\":{}}}",
            map.as_millis(),
            walk.as_millis()
        );
    }
}

/// Text of characters longer than a byte (é, 日, an emoji, a letter with a combining mark), written
/// and taken out in pieces by two people, with versions between, then purged again and again in
/// every scope: a purge walks back over what an earlier one blanked (one unknown byte each) and cuts
/// a version only at whole characters, never inside one. Seeded walks, both engines.
/// The widening itself is held by `live::walk::tests::a_cut_is_widened_to_whole_characters`, where
/// `MPC_BETA_PLANT=walk-cuts-inside-characters` (the spans left at bytes) fails: since the versions
/// teach the walk what such a blank held, these walks do not mark part of a character.
#[test]
fn a_multi_byte_text_is_never_cut_inside_a_character() {
    use std::panic::{catch_unwind, AssertUnwindSafe};
    const PIECES: [&str; 9] = ["é", "日", "😀", "e\u{301}", "ab", "日本", " ", "\n", "x"];
    let mut cut_once = 0;
    for &native in engines() {
        for seed in 0..24u64 {
            let mut r = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            let mut next = |n: usize| {
                r = r
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                ((r >> 33) as usize) % n.max(1)
            };
            let f = Fx::new("mb", native);
            let purges = [
                PurgeScope::Text("日本".into()),
                PurgeScope::Text("ab".into()),
                PurgeScope::Text("é x".into()),
                PurgeScope::History,
            ];
            for step in 0..60 {
                let who = if next(2) == 0 { f.ed } else { f.own };
                let t = f.text();
                let at: Vec<usize> = t.char_indices().map(|(i, _)| i).chain([t.len()]).collect();
                let a = at[next(at.len())];
                let kind = next(10);
                let edit = if kind < 6 || t.len() < 4 {
                    format!("{}{}{}", &t[..a], PIECES[next(PIECES.len())], &t[a..])
                } else {
                    let b = at[(at.iter().position(|x| *x == a).unwrap() + 1 + next(4))
                        .min(at.len() - 1)];
                    format!("{}{}", &t[..a], &t[b..])
                };
                f.s.replace_text(who, ROOT, &edit).unwrap();
                if next(6) == 0 {
                    f.s.name_version(f.own, &format!("v{step}"), None).unwrap();
                }
                if next(9) == 0 {
                    let scope = match next(5) {
                        4 => {
                            let to = f.s.status().unwrap().version;
                            let from = 1 + next(to as usize) as u64;
                            PurgeScope::Changes { from, to: from }
                        }
                        k => purges[k].clone(),
                    };
                    let what = format!("native={native}, seed {seed}, step {step}, {scope:?}");
                    let out = catch_unwind(AssertUnwindSafe(|| {
                        f.s.purge(f.own, PurgeRequest::new(scope))
                    }));
                    assert!(
                        matches!(out, Ok(Ok(_))),
                        "row: the purge cuts at whole characters ({what}): {:?}",
                        out.as_ref().map(|r| r.as_ref().err())
                    );
                    cut_once += 1;
                }
            }
        }
    }
    assert!(cut_once > 40, "control: the walks purged ({cut_once})");
}

/// `and_remove` takes at least the text asked: one asked with its line break takes the line break
/// (no empty line left), one asked with a blank after it takes the blank; the word rule only widens.
/// Both engines. `MPC_BETA_PLANT=and-remove-trims` (the copies alone) fails at the row's assert.
#[test]
fn a_text_removed_with_its_line_break_takes_the_line_break() {
    let cases = [
        (
            "keep a\nsec:0001\nkeep b\n",
            "sec:0001\n",
            "keep a\nkeep b\n",
        ),
        ("a sec:0002 b\n", "sec:0002 ", "a b\n"),
        // a copy without the asked space goes too, by the word rule: alone
        ("sec:0003\nx sec:0003 y\n", "sec:0003\n", "x  y\n"),
    ];
    for &native in engines() {
        for (start, asked, left) in cases {
            let f = Fx::new("andrm", native);
            f.s.replace_text(f.ed, ROOT, &format!("{start}{REST}"))
                .unwrap();
            let req = PurgeRequest::new(PurgeScope::Text(asked.into())).and_remove();
            f.s.purge(f.own, req).unwrap();
            let got = f.text();
            let want = format!("{left}{REST}");
            assert_eq!(
                got, want,
                "row: and_remove takes the text asked, {asked:?} (native {native})"
            );
        }
    }
}

/// One change of two hunks whose first puts back other than it takes: the walk undoes the last hunk
/// first and looks again where each was made, so the first hunk's undo moves the place of the
/// second. A word `ed` typed, a line past the first hunk's reach, and the change took at its second
/// hunk stands only between the two changes: the purge finds it there, so no revert brings it back
/// and the store's file holds none of it, both engines. With the first hunk longer than the text
/// after it, the window passed the end of the text (the large trace runs of the undo spec
/// stopped there). The plant `walk-made-ranges-stale` (the later hunks' places not moved) fails at
/// what still shows it, with the shorter first hunk.
#[test]
fn a_change_of_two_hunks_is_looked_at_where_each_was_made() {
    const WORD: &str = "Qzxq";
    for &native in engines() {
        for pad in [31usize, 80] {
            let what = format!("row: native={native} pad={pad}");
            let f = Fx::new("two-hunks", native);
            // past the reach of the look around the first hunk's place
            let before = format!("head\n{}\n{WORD} tail\n{REST}", "f".repeat(40));
            f.s.replace_text(f.ed, ROOT, &before).unwrap();
            let line = format!("{}\n", "p".repeat(pad - 1));
            let at = before.find(WORD).expect("control: the word");
            let hunk = |start, end, insert: &str| crate::text::diff::Hunk {
                start,
                end,
                insert: insert.into(),
            };
            let hunks = vec![hunk(0, 0, &line), hunk(at, at + WORD.len(), "")];
            let edit = crate::doc::Edit::Text {
                root: ROOT.into(),
                hunks,
            };
            let v = f.s.status().unwrap().version;
            f.s.edit(f.own, vec![edit], None).unwrap();
            let one = f.s.status().unwrap().version == v + 1;
            let want = format!("{line}{}", before.replacen(WORD, "", 1));
            assert!(one && f.text() == want, "control: {what}: one change");
            let out = f.purge(PurgeScope::Text(WORD.into()));
            let left = f.shows(&[WORD]);
            assert_eq!(
                left,
                Vec::<String>::new(),
                "{what}: what still shows it: {out:?}"
            );
            let scan = f.store.scan_for(&[WORD.as_bytes()]).unwrap();
            assert!(scan.is_empty(), "{what}: the store's file: {scan:?}");
        }
    }
}
