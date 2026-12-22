//! The store: kessel-term's files, the 0.47.7 file read when there is no
//! new one, backups kept out, the sweep, and the old files' rules.

use super::*;
use kessel_term::snapshot::Snapshot as KesselSnapshot;

/// A scratch `<home>/run/term`, removed at the end.
struct Scratch {
    home: PathBuf,
}

impl Scratch {
    fn new(tag: &str) -> Scratch {
        let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).expect("clock").as_nanos();
        let home = std::env::temp_dir().join(format!("k5-term-store-{tag}-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&home).expect("scratch home");
        Scratch { home }
    }
    fn term(&self) -> PathBuf {
        self.home.join("run").join("term")
    }
    fn store(&self) -> TermSnapshotStore {
        TermSnapshotStore::at(self.term())
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

const FIXTURE: &[u8] = include_bytes!("../../../tests/data/k2tsnap-0.47.7.snap");
const SID: &str = "1ade4322-dfe4-47d9-af31-de9b03a6baf7";

fn sid(s: &str) -> SessionId {
    SessionId::new(s).expect("a session id")
}

/// Put the real 0.47.7 file where a 0.47.7 daemon left it.
fn plant_old(s: &Scratch, id: &str) -> PathBuf {
    std::fs::create_dir_all(s.term()).expect("term dir");
    let p = s.term().join(format!("{id}.snap"));
    std::fs::write(&p, FIXTURE).expect("plant the old file");
    p
}

/// No kessel-term file: the 0.47.7 one comes back as KTSNAP01, which
/// kessel-term decodes; the old file is left as it was (never rewritten).
#[test]
fn an_old_screen_loads_as_ktsnap01_and_stays_untouched() {
    let s = Scratch::new("old");
    let old = plant_old(&s, SID);
    let got = s.store().load(&sid(SID)).expect("load").expect("the old screen");
    assert!(got.starts_with(kessel_term::snapshot::MAGIC), "KTSNAP01");
    let snap = KesselSnapshot::decode(&got).expect("kessel-term decodes it");
    assert_eq!((snap.cols, snap.rows), (40, 10));
    assert_eq!(std::fs::read(&old).expect("still there"), FIXTURE, "the K2TSNAP file is never rewritten");
    let names: Vec<String> = std::fs::read_dir(s.term()).expect("dir").flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(names, vec![format!("{SID}.snap")], "a load writes nothing");
}

/// A save writes `<sid>.ktsnap` and the backup tag and takes the 0.47.7
/// file; a kessel-term file wins over an old one; remove takes both.
#[test]
fn the_new_file_wins_and_remove_takes_both() {
    let s = Scratch::new("both");
    let store = s.store();
    plant_old(&s, SID);
    let fresh = KesselSnapshot::decode(&legacy_snapshot::upgrade(FIXTURE).expect("encode").expect("old")).expect("decode");
    let mut newer = fresh.clone();
    newer.ring_offset += 7;
    let bytes = newer.encode().expect("encode");
    store.save(&sid(SID), &bytes).expect("save");
    assert!(s.term().join(format!("{SID}.ktsnap")).is_file());
    assert!(!s.term().join(format!("{SID}.snap")).exists(), "the save takes the session's 0.47.7 file");
    plant_old(&s, SID);
    let tag = std::fs::read_to_string(s.home.join("run").join("CACHEDIR.TAG")).expect("CACHEDIR.TAG written beside term/");
    assert!(tag.starts_with("Signature: 8a477f597d28d172789f06886806bc55\n"), "{tag}");
    assert_eq!(store.load(&sid(SID)).expect("load").expect("saved"), bytes, "the new file, not the old one");
    store.remove(&sid(SID)).expect("remove");
    assert!(!s.term().join(format!("{SID}.ktsnap")).exists());
    assert!(!s.term().join(format!("{SID}.snap")).exists(), "the old file goes too");
    assert!(store.load(&sid(SID)).expect("load").is_none());
    store.remove(&sid(SID)).expect("removing nothing is no error");
}

/// The old files' rules: garbage, an oversized file and a symlink read as
/// none and are removed (the link's target is untouched); an id 0.47.7
/// could not name has no old file.
#[test]
fn an_unusable_old_file_is_removed() {
    let s = Scratch::new("bad");
    let store = s.store();
    std::fs::create_dir_all(s.term()).expect("dir");
    let garbage = s.term().join("aaaa-1.snap");
    std::fs::write(&garbage, b"K2TSNAP\0\0\0\0\x01not gzip").expect("write");
    assert!(store.load(&sid("aaaa-1")).expect("load").is_none());
    assert!(!garbage.exists(), "garbage is removed");
    let big = s.term().join("aaaa-2.snap");
    std::fs::File::create(&big).expect("create").set_len(MAX_FILE + 1).expect("grow");
    assert!(store.load(&sid("aaaa-2")).expect("load").is_none());
    assert!(!big.exists(), "an oversized file is removed");
    let good = plant_old(&s, "aaaa-3");
    let link = s.term().join("aaaa-4.snap");
    std::os::unix::fs::symlink(&good, &link).expect("symlink");
    assert!(store.load(&sid("aaaa-4")).expect("load").is_none());
    assert!(!link.exists() && good.exists(), "the link goes, its target stays");
    assert!(store.legacy_path(&sid("a_b")).is_none(), "0.47.7 never named a file with _");
    assert!(store.load(&sid("a_b")).expect("load").is_none());
}

/// The boot sweep removes both formats of every session not kept.
#[test]
fn retain_sweeps_both_formats() {
    let s = Scratch::new("sweep");
    let store = s.store();
    plant_old(&s, "keep-1");
    plant_old(&s, "gone-1");
    let bytes = legacy_snapshot::upgrade(FIXTURE).expect("encode").expect("old");
    store.save(&sid("keep-1"), &bytes).expect("save");
    store.save(&sid("gone-2"), &bytes).expect("save");
    let keep: HashSet<SessionId> = [sid("keep-1")].into_iter().collect();
    assert_eq!(store.retain(&keep), 2);
    let mut names: Vec<String> = std::fs::read_dir(s.term()).expect("dir").flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    assert_eq!(names, vec!["keep-1.ktsnap".to_string()], "the save took keep-1's 0.47.7 file too");
}

/// The sweep takes only screen files of sessions not kept: another file
/// in the folder, and a kept session's save in flight, stay.
#[test]
fn retain_takes_only_screen_files() {
    let s = Scratch::new("only");
    let store = s.store();
    let bytes = legacy_snapshot::upgrade(FIXTURE).expect("encode").expect("old");
    store.save(&sid("keep-1"), &bytes).expect("save");
    for name in [".keep-1.ktsnap.0123abcd.tmp", ".gone-1.ktsnap.0123abcd.tmp", ".gone-2.snap.99.tmp", "notes.txt", "gone-3.ktsnap.bak", ".hidden"] {
        std::fs::write(s.term().join(name), b"x").expect("write");
    }
    let keep: HashSet<SessionId> = [sid("keep-1")].into_iter().collect();
    assert_eq!(store.retain(&keep), 2);
    let mut names: Vec<String> = std::fs::read_dir(s.term()).expect("dir").flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    assert_eq!(names, vec![".hidden", ".keep-1.ktsnap.0123abcd.tmp", "gone-3.ktsnap.bak", "keep-1.ktsnap", "notes.txt"]);
}

/// The sweep never follows a symlinked folder: nothing behind it goes.
#[test]
fn retain_leaves_a_symlinked_folder_alone() {
    let s = Scratch::new("link");
    let elsewhere = s.home.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).expect("dir");
    std::fs::write(elsewhere.join("gone-1.ktsnap"), b"x").expect("write");
    std::fs::create_dir_all(s.home.join("run")).expect("run");
    std::os::unix::fs::symlink(&elsewhere, s.term()).expect("symlink");
    assert_eq!(s.store().retain(&HashSet::new()), 0);
    assert!(elsewhere.join("gone-1.ktsnap").exists(), "nothing behind the link went");
}

/// A CACHEDIR.TAG planted as a link is never written through.
#[test]
fn the_backup_tag_is_never_written_through_a_link() {
    let s = Scratch::new("tag");
    std::fs::create_dir_all(s.home.join("run")).expect("run");
    let victim = s.home.join("victim");
    std::fs::write(&victim, b"victim").expect("victim");
    std::os::unix::fs::symlink(&victim, s.home.join("run").join("CACHEDIR.TAG")).expect("symlink");
    let bytes = legacy_snapshot::upgrade(FIXTURE).expect("encode").expect("old");
    s.store().save(&sid(SID), &bytes).expect("save");
    assert_eq!(std::fs::read(&victim).expect("victim"), b"victim", "the link's target is untouched");
}

/// The daemon's store is `<home>/run/term`, beside the 0.47.7 screens.
#[test]
fn the_daemon_s_store_is_run_term() {
    let store = TermSnapshotStore::new();
    assert_eq!(store.dir(), crate::paths::k2_home().join("run").join("term"));
    assert_eq!(store.dir(), super::super::snapshot::dir(), "the same folder 0.47.7 keeps its screens in");
}

/// An old file that claims a huge screen is refused and removed, never
/// handed to kessel-term to restore.
#[test]
fn an_old_file_claiming_a_huge_screen_is_refused_and_removed() {
    let s = Scratch::new("huge");
    use super::super::snapshot::Snapshot;
    let mut t = alacritty_terminal::term::Term::new(
        alacritty_terminal::term::Config::default(),
        &crate::terminal::daemon_pty::TermSize { cols: 20, rows: 5 },
        alacritty_terminal::event::VoidListener,
    );
    let mut p: alacritty_terminal::vte::ansi::Processor = alacritty_terminal::vte::ansi::Processor::new();
    p.advance(&mut t, b"hi");
    let old = Snapshot::capture(&t, 2);
    let mut v = serde_json::to_value(&old).expect("json");
    let huge = 1usize << 20;
    for (k, val) in [("cols", huge), ("rows", huge)] {
        v[k] = val.into();
    }
    v["grid"]["columns"] = huge.into();
    v["grid"]["lines"] = huge.into();
    v["grid"]["raw"]["visible_lines"] = huge.into();
    let bytes = serde_json::from_value::<Snapshot>(v).expect("a snapshot").encode().expect("encode");
    std::fs::create_dir_all(s.term()).expect("dir");
    let p = s.term().join(format!("{SID}.snap"));
    std::fs::write(&p, &bytes).expect("plant");
    assert!(s.store().load(&sid(SID)).expect("load").is_none());
    assert!(!p.exists(), "the file is removed, as an undecodable one is");
}
