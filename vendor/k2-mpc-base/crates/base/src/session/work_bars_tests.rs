//! What one call of a session costs, counted and never timed: the bytes of text it reads and
//! copies (`text_work!`) and the bytes the store reads and writes (a counting storage layer), on
//! every engine, on a text of 10k and of 1M characters.
//!
//! **The bars.** [`today`] holds what each call counted when its bar was set. A count is held to
//! that number plus a quarter, or plus [`Work::FLOOR`] where that is more (a page or two of the
//! store, a block of the text's index). A call that must not grow with the text
//! ([`Op::growth`]) is also held to a difference between the two sizes, whatever its bar says.
//! Each run prints every count beside its bar and its limit (`WORK-BAR`), so a slow creep shows
//! before a limit is met.
//!
//! **A bar is today's count, not a goal.** An outside save and a write on an older base still read and
//! copy the text several times: their bars hold that from getting worse, and come down with the
//! changes that take passes out.
//!
//! **The plants** (`MPC_BETA_PLANT`), each alone red at its own call's row: see [`Op`].
//!
//! What isn't counted: work that neither reads text through a counted walk nor reaches the store
//! (a scan of the records in memory, say).

use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use super::*;
use crate::differential::take_text_work;
use crate::doc::Edit;
use crate::store::{DocKey, DocStore, StoreSettings};
use crate::text::diff::Hunk;

const MD: TextFilePack = TextFilePack::new("markdown", 16 << 20);
const ROOT: &str = TextFilePack::ROOT;
/// The texts, all ASCII: characters are bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Text {
    /// 10k characters in lines of [`LINE`].
    Small,
    /// 1M characters in such lines.
    Large,
    /// 1M characters in one line without a space.
    OneLine,
}

impl Text {
    fn of(self) -> String {
        let lines = |chars: usize| {
            (0..chars / LINE)
                .map(|i| format!("{i:08} {}\n", "x".repeat(LINE - 10)))
                .collect()
        };
        match self {
            Text::Small => lines(10_000),
            Text::Large => lines(1_000_000),
            Text::OneLine => "{\"k\":1},".repeat(1_000_000 / 8),
        }
    }
}

/// A line's bytes, its newline among them.
const LINE: usize = 64;
/// How often a call is counted at one size: spread over the text, the most counts.
const TIMES: usize = 8;

/// The calls that have a bar, each with the plant that breaks it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    /// Undo of the last edit. Plant `undo-copies-the-text`: the plan makes the text it leaves.
    Undo,
    /// Its redo. Plant `undo-copies-the-text`.
    Redo,
    /// Revert of an earlier change. Plant `undo-copies-the-text`.
    Revert,
    /// Blame of one line. Plant `blame-reads-from-the-top`.
    BlameLine,
    /// Blame of the whole text. Plant `blame-rebuilds-the-map`: who wrote what, worked out afresh.
    BlameAll,
    /// A second participant joins. Plant `join-reads-the-text`.
    Join,
    /// `write --base` of one changed line onto a text changed elsewhere since. Plant
    /// `write-base-merges-twice`.
    WriteBase,
    /// Another program's save of one changed line. Plant `outside-save-merges-twice`.
    OutsideSave,
    /// The doc written to its file after one edit. Plant `write-back-renders-twice`.
    WriteBack,
    /// The store opened, the doc opened on its file, and a first join. Plant
    /// `open-renders-to-compare`: the doc rendered to learn what the store already says.
    Open,
}

impl Op {
    /// The texts the call is counted on: one that changes a place is also counted in one huge
    /// line.
    fn texts(self) -> &'static [Text] {
        match self {
            Op::Undo | Op::Redo | Op::Revert => &[Text::Small, Text::Large, Text::OneLine],
            _ => &[Text::Small, Text::Large],
        }
    }

    /// The most a call that must cost the same whatever the text's size may count more on a
    /// large text than on the small; `None` for a call whose work is the text's. A change still
    /// makes the changed text as one new copy.
    fn growth(self) -> Option<Work> {
        match self {
            Op::Join | Op::BlameLine => Some(w(16 << 10, 4 << 10, 64 << 10, 32 << 10)),
            Op::Undo | Op::Redo | Op::Revert => Some(w(16 << 10, 1_004_096, 64 << 10, 32 << 10)),
            _ => None,
        }
    }
}

/// What a call counted, in bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Work {
    /// Text read by a search, a count, a comparison or a hash.
    walked: u64,
    /// Text copied: a changed text, a rendering, an encoding, a file's bytes.
    copied: u64,
    /// Read from the store's file (what the store's cache holds isn't read again).
    read: u64,
    /// Written to the store's file.
    written: u64,
}

impl Work {
    /// The least a limit leaves above its bar. Reads: the store drops its cache when its file grows,
    /// and a call after that reads a few pages again.
    const FLOOR: Work = w(2 << 10, 2 << 10, 64 << 10, 8 << 10);

    fn each(self) -> [(&'static str, u64); 4] {
        [
            ("walked", self.walked),
            ("copied", self.copied),
            ("read", self.read),
            ("written", self.written),
        ]
    }
}

const fn w(walked: u64, copied: u64, read: u64, written: u64) -> Work {
    Work {
        walked,
        copied,
        read,
        written,
    }
}

/// Counts known to grow with the text, with no bar set until what they do is taken out: printed
/// as `WORK-OWED` by every run, never held to a limit and never given one. A blame on the standard
/// engine asks the store whether a line's change was purged, and an imported line's change is the
/// whole import. An outside save calls `version_infos` nine times in this row, on both engines, and
/// each call reads every stored version whole (a version's head and its text are one value): once
/// in `outside_removals`, and once for each note in `finish_removals` (through `version_at`).
const OWED: &[(Op, bool, &str)] = &[
    (Op::BlameLine, false, "read"),
    (Op::OutsideSave, false, "read"),
    (Op::OutsideSave, true, "read"),
];

/// What each call counted when its bar was set, a bar for each of [`Op::texts`]. A bar is moved
/// with its reason in the change that moves it, never to make a red row green.
fn today(op: Op, native: bool) -> Vec<Work> {
    match (op, native) {
        (Op::Undo | Op::Redo | Op::Revert, false) => vec![
            w(6_258, 10_090, 0, 49_472),
            w(7_534, 1_000_130, 0, 49_472),
            w(14_419, 1_000_130, 0, 45_376),
        ],
        (Op::Undo | Op::Redo | Op::Revert, true) => vec![
            w(3_249, 10_090, 0, 57_664),
            w(3_887, 1_000_130, 0, 57_664),
            w(10_814, 1_000_130, 0, 53_568),
        ],
        (Op::BlameLine, _) => vec![w(6_085, 0, 0, 0), w(7_361, 0, 0, 0)],
        (Op::BlameAll, false) => vec![w(19_984, 0, 0, 0), w(2_000_016, 0, 1_048_576, 0)],
        (Op::BlameAll, true) => vec![w(19_984, 0, 0, 0), w(2_000_016, 0, 0, 0)],
        (Op::Join, _) => vec![w(36, 0, 0, 0), w(36, 0, 0, 0)],
        (Op::WriteBase, false) => vec![
            w(62_888, 20_640, 0, 45_376),
            w(5_015_635, 2_000_672, 0, 45_376),
        ],
        (Op::WriteBase, true) => vec![
            w(59_928, 20_640, 0, 53_568),
            w(5_011_988, 2_000_672, 0, 53_568),
        ],
        (Op::OutsideSave, false) => vec![
            w(53_907, 90_345, 0, 119_424),
            w(5_004_605, 9_000_488, 2_134_016, 3_216_000),
        ],
        (Op::OutsideSave, true) => vec![
            w(50_903, 90_224, 0, 127_616),
            w(5_000_983, 9_000_368, 1_048_576, 3_224_192),
        ],
        (Op::WriteBack, false) => vec![
            w(19_983, 50_173, 0, 70_272),
            w(2_000_015, 5_000_260, 0, 2_134_656),
        ],
        (Op::WriteBack, true) => vec![
            w(19_983, 59_951, 0, 70_272),
            w(2_000_015, 6_000_047, 0, 2_134_656),
        ],
        (Op::Open, false) => vec![
            w(29_976, 39_968, 1_700_169, 17_024),
            w(3_000_024, 4_000_032, 4_796_745, 17_024),
        ],
        (Op::Open, true) => vec![
            w(30_012, 49_960, 1_716_553, 17_024),
            w(3_000_060, 5_000_040, 4_813_129, 17_024),
        ],
    }
}

/// The store's file in memory, counting what is read from it and written to it. Clones share it.
#[derive(Debug, Clone, Default)]
struct Counted(Arc<Image>);

#[derive(Debug, Default)]
struct Image {
    bytes: Mutex<Vec<u8>>,
    read: AtomicU64,
    written: AtomicU64,
}

impl Counted {
    /// What was read and written since the last take.
    fn take(&self) -> (u64, u64) {
        let take = |n: &AtomicU64| n.swap(0, Ordering::SeqCst);
        (take(&self.0.read), take(&self.0.written))
    }
}

impl redb::StorageBackend for Counted {
    fn len(&self) -> io::Result<u64> {
        Ok(self.0.bytes.lock().unwrap().len() as u64)
    }
    fn read(&self, offset: u64, len: usize) -> io::Result<Vec<u8>> {
        self.0.read.fetch_add(len as u64, Ordering::SeqCst);
        let at = offset as usize;
        let bytes = self.0.bytes.lock().unwrap();
        let run = bytes.get(at..at + len).map(<[u8]>::to_vec);
        run.ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "a read past the end"))
    }
    fn set_len(&self, len: u64) -> io::Result<()> {
        self.0.bytes.lock().unwrap().resize(len as usize, 0);
        Ok(())
    }
    fn sync_data(&self, _: bool) -> io::Result<()> {
        Ok(())
    }
    fn write(&self, offset: u64, data: &[u8]) -> io::Result<()> {
        let n = data.len();
        self.0.written.fetch_add(n as u64, Ordering::SeqCst);
        let at = offset as usize;
        self.0.bytes.lock().unwrap()[at..at + n].copy_from_slice(data);
        Ok(())
    }
}

struct H;

impl Host for H {
    fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
        Rights::full().with_owner(true)
    }
    fn now_ms(&self) -> u64 {
        1_000_000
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

/// A doc on its file, in a counted store.
struct Fx {
    dir: PathBuf,
    layer: Counted,
    #[cfg_attr(not(feature = "native"), allow(dead_code))]
    native: bool,
    len: usize,
    most: Work,
    counted: usize,
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A loaded session: its manager, the session and the typist's connection.
struct Loaded {
    mgr: SessionManager,
    s: Arc<Session>,
    c: ConnId,
}

impl Loaded {
    fn edit(&self, at: usize, insert: &str) -> u64 {
        let hunks = vec![Hunk {
            start: at,
            end: at,
            insert: insert.into(),
        }];
        let root = ROOT.to_owned();
        let edits = vec![Edit::Text { root, hunks }];
        self.s.edit(self.c, edits, None).unwrap().version
    }

    /// Everything let go of, as a host that stops.
    fn stop(self) {
        self.s.leave(self.c).unwrap();
        drop(self.s);
        self.mgr.release().unwrap();
    }
}

impl Fx {
    fn new(op: Op, native: bool, text: Text) -> Self {
        let name = format!(
            "k2mb-workbar-{op:?}-{native}-{text:?}-{}",
            std::process::id()
        );
        let dir = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("ws")).unwrap();
        let dir = std::fs::canonicalize(dir).unwrap();
        let text = text.of();
        std::fs::write(dir.join("ws").join("d.md"), &text).unwrap();
        Fx {
            dir,
            layer: Counted::default(),
            native,
            len: text.len(),
            most: Work::default(),
            counted: 0,
        }
    }

    fn file(&self) -> PathBuf {
        self.dir.join("ws").join("d.md")
    }

    /// The file as one nobody saved for a while, and looked at since: until then the kit reads it
    /// again at each look, since an equal time can't vouch for a save this recent.
    fn settle(&self, l: &Loaded) {
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
        let file = std::fs::File::options().write(true).open(self.file());
        file.unwrap().set_modified(old).unwrap();
        l.s.file_changed().unwrap();
    }

    /// Inside the `k`th of [`TIMES`] lines spread over the text, the first and the last among
    /// them.
    fn place(&self, k: usize) -> usize {
        (self.len / LINE - 1) * (k % TIMES) / (TIMES - 1) * LINE + 20
    }

    fn load(&self) -> Loaded {
        let path = self.dir.join("docs.redb");
        let settings = StoreSettings::DEFAULT;
        let store = DocStore::open_on_backend_for_tests(self.layer.clone(), path, settings);
        let config = Config {
            edit_rate_per_s: 1_000_000,
            edit_burst: 1_000_000,
            idle_leave_ms: u64::MAX / 4,
            // the runtime checks sample: they would land on some calls and not on others
            edit_check_every: 0,
            blame_check_every: 0,
            blame_check_every_large: 0,
            native_beta: cfg!(feature = "native"),
            ..Config::default()
        };
        let mgr = SessionManager::new(Arc::new(store.unwrap()), Arc::new(H), config);
        #[cfg(feature = "native")]
        let mgr = mgr.with_native_keys(Arc::new(Keys));
        #[allow(unused_mut)]
        let mut opts = OpenOptions::new();
        #[cfg(feature = "native")]
        if self.native {
            opts = opts.engine(DocEngine::Native);
        }
        let key = DocKey {
            space: "ws".into(),
            path: "d.md".into(),
        };
        let (file, root) = (self.file(), self.dir.join("ws"));
        let s = mgr
            .open_file_with(Arc::new(MD), &key, &file, &root, &opts)
            .unwrap();
        let c = s.join(person("own"), Stay::Held).unwrap().conn;
        Loaded { mgr, s, c }
    }

    /// `f`, counted.
    fn count<R>(&mut self, f: impl FnOnce(&Self) -> R) -> R {
        take_text_work();
        self.layer.take();
        let r = f(self);
        let (text, (read, written)) = (take_text_work(), self.layer.take());
        self.most = Work {
            walked: self.most.walked.max(text.walked),
            copied: self.most.copied.max(text.copied),
            read: self.most.read.max(read),
            written: self.most.written.max(written),
        };
        println!(
            "WORK-CALL native={} len={} k={} walked={} copied={} read={read} written={written}",
            self.native, self.len, self.counted, text.walked, text.copied
        );
        self.counted += 1;
        r
    }
}

fn person(pid: &str) -> Participant {
    Participant::new(pid, pid, "#123456", ParticipantKind::Person, "tab")
}

fn applied(r: UndoOutcome, what: &str) {
    let ok = matches!(r, UndoOutcome::Applied { .. });
    assert!(ok, "control: the {what} applies: {r:?}");
}

/// The most one call of `op` counts on `text`.
fn counted(op: Op, native: bool, text: Text) -> Work {
    let mut f = Fx::new(op, native, text);
    let mut l = f.load();
    // the first change after an open builds what later ones keep, and so do the first revert and
    // the first blame
    let first = l.edit(9, "a");
    applied(l.s.revert(l.c, first, false).unwrap(), "first revert");
    l.s.blame(l.c, ROOT, None).unwrap();
    l.s.flush(l.c).unwrap();
    f.settle(&l);
    let mut all = f.layer.take().1;
    for k in 0..TIMES {
        let at = f.place(k);
        match op {
            Op::Undo => {
                l.edit(at, "a");
                applied(f.count(|_| l.s.undo(l.c, 1)).unwrap(), "undo");
            }
            Op::Redo => {
                l.edit(at, "a");
                applied(l.s.undo(l.c, 1).unwrap(), "undo");
                applied(f.count(|_| l.s.redo(l.c, 1)).unwrap(), "redo");
            }
            Op::Revert => {
                let change = l.edit(at, "a");
                // another place than `at`, never beside it
                l.edit(f.place(k + TIMES / 2), "b");
                let r = f.count(|_| l.s.revert(l.c, change, false));
                applied(r.unwrap(), "revert");
            }
            Op::BlameLine => {
                l.edit(at, "a");
                let (root, line) = (ROOT.to_owned(), at / LINE + 1);
                let (first, last) = (line, line);
                let lines = LineRange { root, first, last };
                let b = f.count(|_| l.s.blame(l.c, ROOT, Some(lines))).unwrap();
                assert_eq!(b.lines.len(), 1, "control: the line asked for");
            }
            Op::BlameAll => {
                l.edit(at, "a");
                let b = f.count(|_| l.s.blame(l.c, ROOT, None)).unwrap();
                assert_eq!(b.lines.len(), f.len / LINE, "control: every line");
            }
            Op::Join => {
                let who = person(&format!("p{k}"));
                f.count(|_| l.s.join(who, Stay::Held)).unwrap();
            }
            Op::WriteBase => {
                let base = l.s.read(l.c).unwrap();
                // another line than `at`, never beside it
                l.edit(f.place(k + TIMES / 2), "b");
                let mut mine = base.text_by_root[0].1.clone();
                mine.insert(at, 'c');
                let r = f.count(|_| l.s.write_base(l.c, ROOT, base.version, &mine));
                let r = r.unwrap();
                let ok = matches!(r, WriteOutcome::Applied(_));
                assert!(ok, "control: the write applies: {r:?}");
            }
            Op::OutsideSave => {
                let mut saved = std::fs::read_to_string(f.file()).unwrap();
                saved.insert(at, 'd');
                std::fs::write(f.file(), saved).unwrap();
                let r = f.count(|_| l.s.file_changed()).unwrap();
                let ok = matches!(r, DiskCheck::Ingested { .. });
                assert!(ok, "control: the save is taken: {r:?}");
            }
            Op::WriteBack => {
                l.edit(at, "a");
                let r = f.count(|_| l.s.flush(l.c)).unwrap();
                assert!(r.written, "control: the file was behind");
            }
            Op::Open => {
                l.edit(at, "a");
                l.s.flush(l.c).unwrap();
                l.stop();
                l = f.count(Fx::load);
            }
        }
        all += f.layer.take().1;
    }
    assert_eq!(f.counted, TIMES, "control: every call counted");
    assert!(
        all + f.most.written > 0,
        "control: the store writes through the counted layer"
    );
    l.stop();
    f.most
}

fn hold(op: Op) {
    let engines: &[bool] = match cfg!(feature = "native") {
        true => &[false, true],
        false => &[false],
    };
    let mut over = Vec::new();
    for &native in engines {
        let texts = op.texts();
        let now: Vec<Work> = texts.iter().map(|t| counted(op, native, *t)).collect();
        // as `today` holds it
        println!("WORK-NOW op={op:?} native={native} {now:?}");
        let text = now[1].walked + now[1].copied;
        assert!(
            text > 0 || op == Op::Join,
            "control: the call's text is counted"
        );
        for (text, large) in texts.iter().zip(&now).skip(1) {
            let Some(most) = op.growth() else { break };
            for (i, (what, n)) in large.each().into_iter().enumerate() {
                let (grew, most) = (n.saturating_sub(now[0].each()[i].1), most.each()[i].1);
                if OWED.contains(&(op, native, what)) {
                    continue; // printed with the bars, below
                }
                println!(
                    "WORK-GROWTH op={op:?} native={native} text={text:?} what={what} \
                     grew={grew} most={most}"
                );
                if grew > most {
                    over.push(format!(
                        "{what} grows by {grew} bytes on {text:?}, at most {most} \
                         (native={native})"
                    ));
                }
            }
        }
        let bars = today(op, native);
        assert_eq!(bars.len(), texts.len(), "control: a bar for each text");
        let floor = Work::FLOOR.each();
        for ((text, now), bar) in texts.iter().zip(now).zip(bars) {
            for (i, (what, n)) in now.each().into_iter().enumerate() {
                if OWED.contains(&(op, native, what)) {
                    // every count owed, every run: none of them can vanish
                    println!(
                        "WORK-OWED op={op:?} native={native} text={text:?} what={what} now={n}"
                    );
                    continue;
                }
                let bar = bar.each()[i].1;
                let limit = (bar + bar / 4).max(bar + floor[i].1);
                println!(
                    "WORK-BAR op={op:?} native={native} text={text:?} what={what} now={n} \
                     bar={bar} limit={limit} used={}%",
                    n * 100 / limit
                );
                if n > limit {
                    over.push(format!(
                        "{what} {n} bytes on {text:?}, at most {limit} (native={native})"
                    ));
                }
            }
        }
    }
    assert!(over.is_empty(), "row {op:?}: {}", over.join("; "));
}

#[test]
fn a_blame_of_the_text_holds_its_bar() {
    hold(Op::BlameAll);
}

#[test]
fn a_join_holds_its_bar() {
    hold(Op::Join);
}

#[test]
fn a_write_on_a_base_holds_its_bar() {
    hold(Op::WriteBase);
}

#[test]
fn an_outside_save_holds_its_bar() {
    hold(Op::OutsideSave);
}

#[test]
fn a_write_back_holds_its_bar() {
    hold(Op::WriteBack);
}

#[test]
fn an_open_holds_its_bar() {
    hold(Op::Open);
}

#[test]
fn an_undo_holds_its_bar() {
    hold(Op::Undo);
}

#[test]
fn a_redo_holds_its_bar() {
    hold(Op::Redo);
}

#[test]
fn a_revert_holds_its_bar() {
    hold(Op::Revert);
}

#[test]
fn a_blame_of_one_line_holds_its_bar() {
    hold(Op::BlameLine);
}

/// A blame of some lines is those lines of the whole text's blame, and the whole text's lines are
/// git's (each with its break, no empty one after the last break): at both ends of the text, with
/// a break at its end and without, empty lines, and lines longer than a block of the index.
/// `MPC_BETA_PLANT=line-starts-at-its-break` fails at a line.
#[test]
fn a_blame_of_some_lines_is_those_of_the_whole_text() {
    let long = "x".repeat(9_000);
    let texts = [
        "".to_owned(),
        "one".to_owned(),
        "a\né😀\n\nlast".to_owned(),
        "\n".to_owned(),
        "\n\nthree\n\n".to_owned(),
        format!("a\n{long}\n\n{long}\nz"),
        "line\n".repeat(2_000),
        // the kit holds a break as one character: the lines are the text's, not the argument's
        "a\r\n\r\nthree\r\nlast".to_owned(),
        "a\r\nb\r\n".to_owned(),
    ];
    let engines: &[bool] = match cfg!(feature = "native") {
        true => &[false, true],
        false => &[false],
    };
    let mut asked = 0;
    for &native in engines {
        let f = Fx::new(Op::BlameLine, native, Text::Small);
        let l = f.load();
        for text in &texts {
            l.s.replace_text(l.c, ROOT, text).unwrap();
            let text = l.s.read(l.c).unwrap().text_by_root[0].1.clone();
            let want: Vec<&str> = text.split_inclusive('\n').collect();
            let all = l.s.blame(l.c, ROOT, None).unwrap().lines;
            let got: Vec<&str> = all.iter().map(|b| b.text.as_str()).collect();
            let shown = |w: &&str| w.strip_suffix('\n').unwrap_or(w).to_owned();
            let shown: Vec<String> = want.iter().map(shown).collect();
            assert!(got == shown, "row: native={native}: the whole text's lines");
            let n = want.len();
            // the last two end past the last line: the blame ends with the text
            let ends = [
                (1, 1),
                (1, n),
                (n, n),
                (n / 2 + 1, n / 2 + 1),
                (n, n + 1),
                (2, n + 5),
            ];
            for (first, last) in ends.into_iter().filter(|(a, _)| (1..=n).contains(a)) {
                let root = ROOT.to_owned();
                let lines = LineRange { root, first, last };
                let some = l.s.blame(l.c, ROOT, Some(lines)).unwrap().lines;
                let whole = &all[first - 1..last.min(n)];
                assert!(
                    some == whole,
                    "row: native={native}: lines {first}..{last} of {n}"
                );
                asked += 1;
            }
            let root = ROOT.to_owned();
            let (first, last) = (n + 1, n + 1);
            let past = LineRange { root, first, last };
            let r = l.s.blame(l.c, ROOT, Some(past));
            assert!(r.is_err(), "row: native={native}: a line past the last");
        }
        l.stop();
    }
    assert!(asked >= 25 * engines.len(), "control: {asked} asked");
}
