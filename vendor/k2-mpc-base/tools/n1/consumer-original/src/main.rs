//! N−1 of a doc's original version (tools/n1/n1.sh `layout-original`), built against the previous
//! release, which thins a doc's versions with no word for the original: it keeps named versions, and
//! this build names the original for that.
//!
//! - **This build's doc** (`o.md` in `$K2MB_N1_OUT/original`, from this repo's
//!   `n1_original_producer`): the import, named by the kit, and 500 versions after it. This side adds
//!   some, ticks past its limit, and finds versions gone and the import's still first, with its text.
//! - **The control:** a doc of its own (`old.md`), whose import nobody named, under the same edits:
//!   it is gone. And `few.md`, never over the limit, keeps its unnamed import for this build to name.
//!
//! Its line `N1-CHECKED opened=<docs it opened> read=<docs whose texts it held to what they must be>`
//! is counted where it does so; the script wants neither to be zero.
use std::path::{Path, PathBuf};
use std::cell::Cell;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use k2_mpc_base::session::{
    AuditEvent, Config, ConnId, Host, Participant, ParticipantKind, Rights, Session,
    SessionManager, Stay, TextFilePack,
};
use k2_mpc_base::store::{DocKey, DocStore, VersionReason};

const ROOT: &str = TextFilePack::ROOT;

struct H(AtomicU64);

impl Host for H {
    fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
        Rights::full().with_owner(true)
    }
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
    fn on_event(&self, _: &AuditEvent) {}
}

fn open(m: &SessionManager, path: &str, text: Option<&str>) -> (Arc<Session>, ConnId) {
    let pack = Arc::new(TextFilePack::new("markdown", 4 << 20));
    let key = DocKey {
        space: "ws".into(),
        path: path.into(),
    };
    let s = m.open(pack, &key, text.map(str::as_bytes)).unwrap();
    let who = Participant::new("bot", "bot", "#654321", ParticipantKind::Agent, "cli");
    let c = s.join(who, Stay::Held).unwrap().conn;
    (s, c)
}

fn main() {
    let dir: PathBuf = PathBuf::from(std::env::var("K2MB_N1_OUT").expect("K2MB_N1_OUT"));
    let db: &Path = &dir.join("original").join("docs.redb");
    let host = Arc::new(H(AtomicU64::new(1_900_000_000_000)));
    let mut config = Config::default();
    config.edit_rate_per_s = 1_000_000;
    config.edit_burst = 1_000_000;
    let most = config.version_max_count;
    // the previous release is v0.29.0 or later (N1_PREV_029, set by tools/n1/n1.sh)
    let prev_029 = match std::env::var("N1_PREV_029").as_deref() {
        Ok("1") => true,
        Ok("0") => false,
        v => panic!("N1_PREV_029: 0 or 1, not {v:?} (set by tools/n1/n1.sh)"),
    };
    let m = SessionManager::new(Arc::new(DocStore::open(db).unwrap()), host.clone(), config);
    // what the script wants to hear (the header)
    let (opened, read) = (Cell::new(0), Cell::new(0));
    let open = |path: &str, text: Option<&str>| {
        let doc = open(&m, path, text);
        opened.set(opened.get() + 1);
        doc
    };
    let holds = |got: &str, want: &str, what: &str| {
        assert_eq!(got, want, "{what}");
        read.set(read.get() + 1);
    };
    let tick = || {
        host.0.fetch_add(61_000, Ordering::SeqCst);
        let r = m.tick().unwrap();
        assert!(r.errors.is_empty(), "the tick: {:?}", r.errors);
    };
    let edits = |s: &Session, c: ConnId, n: usize| {
        for k in 0..n {
            // every line another: each edit saves a version first
            let text: String = (0..30).map(|l| format!("prev {k} line {l}\n")).collect();
            s.replace_text(c, ROOT, &text).unwrap();
        }
    };
    let (few, few_c) = open("few.md", Some("few first\n"));
    edits(&few, few_c, 3);
    let (old, old_c) = open("old.md", Some("old first\n"));
    edits(&old, old_c, most + 20);
    let (o, c) = open("o.md", None);
    let before = o.versions(c).unwrap();
    assert!(before.len() > most, "control: {} versions in o.md", before.len());
    assert_eq!(before[0].reason, VersionReason::Import, "control: the import first");
    assert!(before[0].name.is_some(), "control: this build named it");
    edits(&o, c, 20);
    let held = o.versions(c).unwrap().len();
    tick();
    tick();
    let after = o.versions(c).unwrap();
    let gone = before.iter().filter(|b| after.iter().all(|a| a.id != b.id)).count();
    assert!(gone >= 20, "control: the previous release thinned o.md ({gone} gone)");
    assert_eq!(after[0].id, before[0].id, "o.md: its original is gone");
    let show = |s: &Session, c: ConnId, v: u64| s.show(c, v).unwrap()[0].1.clone();
    holds(
        &show(&o, c, after[0].id),
        "this build's first\n",
        "o.md: its original's text",
    );
    let left = old.versions(old_c).unwrap();
    if prev_029 {
        // v0.29.0: store/thin.rs:113-119 (the original never thinned) and session/live.rs:2600
        // (named at the import), as this build does
        assert_eq!(
            (left[0].reason, left[0].name.as_deref()),
            (VersionReason::Import, Some("Original")),
            "old.md: the previous release keeps its original, named"
        );
        holds(&show(&old, old_c, left[0].id), "old first\n", "old.md: its original's text");
    } else {
        assert!(
            left.iter().all(|v| v.reason != VersionReason::Import),
            "control: the previous release drops an import nobody named"
        );
    }
    let last: String = (0..30)
        .map(|l| format!("prev {} line {l}\n", most + 19))
        .collect();
    let live = |s: &Session, c: ConnId| s.read(c).unwrap().text_by_root[0].1.clone();
    holds(&live(&old, old_c), &last, "old.md: its text");
    let first = few.versions(few_c).unwrap()[0].id;
    holds(&show(&few, few_c, first), "few first\n", "few.md: its first version");
    drop((few, old, o));
    m.release().unwrap();
    println!(
        "N-1 ORIGINAL previous release: o.md thinned by {gone}, its original kept; {}",
        if prev_029 { "old.md's original kept and named" } else { "old.md's own gone" }
    );
    println!(
        "N-1 ORIGINAL previous release: o.md held {held} versions and holds {}, its limit {most}",
        after.len()
    );
    println!("N1-CHECKED opened={} read={}", opened.get(), read.get());
}
