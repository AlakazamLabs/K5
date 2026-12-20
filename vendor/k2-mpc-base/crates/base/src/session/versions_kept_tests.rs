//! Which versions of a text doc retention keeps (`docs/SESSIONS.md`, "Versions and history"): a
//! busy day doesn't empty the past, and what is never thinned stays.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use super::*;
use crate::store::{DocId, DocKey, DocStore, Version, VersionId, VersionReason, THIN_WORK};

const MD: TextFilePack = TextFilePack::new("markdown", 16 << 20);
const ROOT: &str = TextFilePack::ROOT;
const MIN: u64 = 60_000;
const H: u64 = 60 * MIN;
const D: u64 = 24 * H;

struct Clock(Arc<AtomicU64>);

impl Host for Clock {
    fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
        Rights::full().with_owner(true)
    }
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
    fn on_event(&self, _: &AuditEvent) {}
}

struct Fx {
    dir: PathBuf,
    keep: bool,
    now: Arc<AtomicU64>,
    store: Arc<DocStore>,
    mgr: SessionManager,
    s: Arc<Session>,
    /// The doc's owner, a person.
    c: ConnId,
    doc: DocId,
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = self.mgr.release();
        if !self.keep {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

impl Fx {
    /// A doc made from a file holding `file`, with at most `max` versions (`None`: the default).
    fn new(tag: &str, file: &str, max: Option<usize>) -> Self {
        let name = format!("k2mb-kept-{tag}-{}", std::process::id());
        Self::at(std::env::temp_dir().join(name), false, file, max)
    }

    /// [`Fx::new`] in folder `dir`, which stays after it (`keep`) or goes.
    fn at(dir: PathBuf, keep: bool, file: &str, max: Option<usize>) -> Self {
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("ws")).unwrap();
        let dir = std::fs::canonicalize(dir).unwrap();
        let root = dir.join("ws");
        std::fs::write(root.join("d.md"), file).unwrap();
        let store = Arc::new(DocStore::open(dir.join("docs.redb")).unwrap());
        let now = Arc::new(AtomicU64::new(1_800_000_000_000));
        let mut config = Config {
            edit_rate_per_s: 1_000_000,
            edit_burst: 1_000_000,
            idle_leave_ms: u64::MAX / 4,
            ..Config::default()
        };
        if let Some(n) = max {
            config.version_max_count = n;
        }
        let mgr = SessionManager::new(store.clone(), Arc::new(Clock(now.clone())), config);
        let key = DocKey {
            space: "ws".into(),
            path: "d.md".into(),
        };
        let s = mgr
            .open_file_with(
                Arc::new(MD),
                &key,
                &root.join("d.md"),
                &root,
                &OpenOptions::new(),
            )
            .unwrap();
        let who = Participant::new("own", "own", "#123456", ParticipantKind::Person, "tab");
        let c = s.join(who, Stay::Held).unwrap().conn;
        let doc = store.find(&key).unwrap().expect("control: the doc");
        Fx {
            dir,
            keep,
            now,
            store,
            mgr,
            s,
            c,
            doc,
        }
    }

    fn join(&self, pid: &str, kind: ParticipantKind) -> ConnId {
        let who = Participant::new(pid, pid, "#654321", kind, "cli");
        self.s.join(who, Stay::Held).unwrap().conn
    }

    fn agent(&self, pid: &str) -> ConnId {
        self.join(pid, ParticipantKind::Agent)
    }

    fn app(&self, pid: &str) -> ConnId {
        self.join(pid, ParticipantKind::App)
    }

    fn now(&self) -> u64 {
        self.now.load(Ordering::SeqCst)
    }

    /// `ms` go by, then a tick. Returns how many versions retention removed.
    fn pass(&self, ms: u64) -> usize {
        self.now.fetch_add(ms, Ordering::SeqCst);
        let r = self.mgr.tick().unwrap();
        assert!(r.errors.is_empty(), "control: the tick: {:?}", r.errors);
        r.versions_thinned
    }

    /// Another program saves the file as `text`.
    fn save(&self, text: &str) {
        std::fs::write(self.dir.join("ws").join("d.md"), text).unwrap();
        let got = self.s.file_changed().unwrap();
        assert!(
            matches!(got, DiskCheck::Ingested { .. }),
            "control: the save is taken in: {got:?}"
        );
    }

    /// A version of `text` put straight into the store, for rows about sizes a session would take
    /// long to make.
    fn put(&self, text: &str, name: Option<String>) -> VersionId {
        let seq = self
            .store
            .last_version(self.doc)
            .unwrap()
            .map_or(0, |v| v.1.seq);
        let v = Version {
            seq: seq + 1,
            at_ms: self.now(),
            reason: VersionReason::Idle,
            name,
            authors: vec![EXTERNAL_PID.to_owned()],
            content: vec![(ROOT.to_owned(), crate::doc::Neutral::Text(text.into()))],
            codec: None,
        };
        self.store.put_version(self.doc, &v).unwrap()
    }

    fn versions(&self) -> Vec<VersionInfo> {
        self.s.versions(self.c).unwrap()
    }

    fn text_of(&self, v: VersionId) -> String {
        self.s.show(self.c, v).unwrap().remove(0).1
    }

    fn live(&self) -> String {
        self.s.read(self.c).unwrap().text_by_root.remove(0).1
    }

    /// Whether a version holding exactly `text` is there.
    fn holds(&self, text: &str) -> bool {
        self.versions().iter().any(|v| self.text_of(v.id) == text)
    }
}

/// `bytes` of lines, line `k` of them changed.
fn body(bytes: usize, k: usize) -> String {
    let n = bytes / 50;
    (0..n)
        .map(|i| match i == k % n {
            true => format!("{:<49}\n", format!("line {i}, save {k}")),
            false => format!("{:<49}\n", format!("line {i}")),
        })
        .collect()
}

/// Five saves a day for 30 days, then a busy day of 1,000 in ten hours: the original and versions
/// of every week before it are still there, at 50 KB (the count's limit) and 1 MB (the bytes').
/// `MPC_BETA_PLANT=versions-oldest-first` (the order before) fails it.
#[test]
fn a_busy_day_keeps_last_month() {
    for (bytes, real, older_min) in [(50_000, true, 75), (1_000_000, false, 10)] {
        let f = Fx::new(&format!("busy-{bytes}"), &body(bytes, 0), None);
        let first = f.versions();
        assert_eq!(
            (first.len(), first[0].reason),
            (1, VersionReason::Import),
            "control: the import's version alone"
        );
        let mut k = 0;
        let mut thinned = 0;
        let mut save = |gap: u64| {
            k += 1;
            let text = body(bytes, k);
            match real {
                true => f.save(&text),
                false => drop(f.put(&text, None)),
            }
            thinned += f.pass(gap);
        };
        for _ in 0..30 {
            (0..4).for_each(|_| save(2 * H));
            save(16 * H);
        }
        let busy = f.now();
        (0..1_000).for_each(|_| save(36_000));
        assert_eq!(k, 1_150, "control: the saves made");
        assert!(thinned > 600, "control: retention removed {thinned}");
        let all = f.versions();
        let week = |w: u64| {
            all.iter()
                .skip(1)
                .filter(|v| v.at_ms < busy && (busy - v.at_ms - 1) / (7 * D) == w)
                .count()
        };
        let weeks: Vec<usize> = (0..4).map(week).collect();
        let older = all.iter().skip(1).filter(|v| v.at_ms < busy).count();
        assert!(
            weeks.iter().all(|n| *n > 0) && older >= older_min,
            "row: {bytes} bytes: of 150 versions before the busy day, {older} are left; \
             per week back: {weeks:?}"
        );
        assert_eq!(
            (all[0].id, all[0].reason),
            (first[0].id, VersionReason::Import),
            "row: {bytes} bytes: the original is there"
        );
        assert_eq!(all[0].bytes, first[0].bytes, "row: the original, whole");
        let today = all.iter().filter(|v| v.at_ms >= busy).count();
        assert!(today >= 40, "row: {bytes} bytes: {today} of the busy day");
    }
}

/// 65 named versions of 1 MB are more than the bytes' limit; the save after them is kept all the
/// same, and so are the names. `MPC_BETA_PLANT=names-counted` fails it.
#[test]
fn names_never_push_out_the_newest() {
    let f = Fx::new("names", "first\n", None);
    for k in 0..65 {
        f.put(&body(1 << 20, k), Some(format!("draft {k}")));
        f.pass(MIN);
    }
    let given = |v: &&VersionInfo| v.name.is_some() && !v.kit_name;
    let named = |f: &Fx| f.versions().iter().filter(given).count();
    let bytes: u64 = f.versions().iter().map(|v| v.bytes).sum();
    assert_eq!(named(&f), 65, "control: the names");
    assert!(
        bytes > Config::default().version_max_bytes,
        "control: over the limit: {bytes}"
    );
    for k in 0..5 {
        let text = format!("saved {k}\n");
        f.save(&text);
        f.pass(2 * MIN);
        assert!(f.holds(&text), "row: save {k}: its version is there");
    }
    for k in 0..5 {
        assert!(
            f.holds(&format!("saved {k}\n")),
            "row: the version of save {k}, not the newest, has room too"
        );
    }
    assert_eq!(named(&f), 65, "row: no name is lost");
}

/// The doc as it was before each of the last ten restores stays through a flood of saves, whether
/// the restore cut a version of it or one was there (after a save). Of twelve, the oldest two
/// compete like the rest. `MPC_BETA_PLANT=restores-not-kept` fails it.
#[test]
fn the_state_before_a_restore_stays() {
    for cut in [true, false] {
        let f = Fx::new(&format!("restore-{cut}"), "first\n", Some(20));
        let first = f.versions()[0].id;
        let mut before = Vec::new();
        for k in 0..12 {
            let text = format!("before restore {k}\n");
            match cut {
                true => drop(f.s.replace_text(f.c, ROOT, &text).unwrap()),
                false => f.save(&text),
            }
            let had = f.versions().len();
            f.s.restore(f.c, first).unwrap();
            assert_eq!(f.live(), "first\n", "control: restored");
            assert_eq!(
                f.versions().len() - had,
                usize::from(cut),
                "control: whether the restore cut a version"
            );
            assert!(f.holds(&text), "control: the state before it is there");
            before.push(text);
            f.s.flush(f.c).unwrap();
            f.pass(1_000);
        }
        let mut thinned = 0;
        for k in 0..200 {
            f.save(&format!("flood {k}\n"));
            thinned += f.pass(MIN);
        }
        assert!(thinned > 150, "control: retention removed {thinned}");
        let left: Vec<bool> = before.iter().map(|t| f.holds(t)).collect();
        assert!(
            left[2..].iter().all(|x| *x),
            "row: cut={cut}: the state before each of the last ten restores: {left:?}"
        );
        assert!(
            !left[0] || !left[1],
            "row: cut={cut}: an older one competes like the rest: {left:?}"
        );
    }
}

/// The doc before and after the last outside save stays through a flood of an agent's rewrites
/// (each cuts a version). `MPC_BETA_PLANT=outside-save-not-kept` fails it.
#[test]
fn the_states_around_the_last_outside_save_stay() {
    let f = Fx::new("outside", "first\n", Some(10));
    f.s.replace_text(f.c, ROOT, "before the save\n").unwrap();
    f.s.flush(f.c).unwrap();
    f.pass(1_000);
    f.save("after the save\n");
    assert!(
        f.holds("before the save\n") && f.holds("after the save\n"),
        "control: both are versions"
    );
    let thinned = flood(&f, 100);
    assert!(thinned > 80, "control: retention removed {thinned}");
    assert!(
        f.holds("before the save\n"),
        "row: the state before the last outside save"
    );
    assert!(
        f.holds("after the save\n"),
        "row: the state after the last outside save"
    );
}

/// The version an app has open stays through a flood of an agent's rewrites, so a save from that
/// app still merges from it. `MPC_BETA_PLANT=opened-not-kept` fails it.
#[test]
fn the_version_an_app_opened_stays() {
    let f = Fx::new("opened", "first\n", Some(10));
    f.s.replace_text(f.c, ROOT, "what the app opened\n")
        .unwrap();
    let at = f.s.note_opened(f.c, OpenedAt::FileNow).unwrap();
    assert!(
        f.holds("what the app opened\n"),
        "control: a version is there"
    );
    f.pass(1_000);
    let thinned = flood(&f, 100);
    assert!(thinned > 80, "control: retention removed {thinned}");
    assert!(f.holds("what the app opened\n"), "row: the opened version");
    let still = f.s.opened().unwrap().map(|o| o.version);
    assert_eq!(still, Some(at.version), "row: the app's version is known");
}

/// `n` rewrites by an agent, a minute apart, each cutting a version of the text before it.
/// Returns how many versions retention removed.
fn flood(f: &Fx, n: usize) -> usize {
    let bot = f.agent("bot");
    let mut thinned = 0;
    for k in 0..n {
        let text = format!("{k}\n").repeat(30);
        f.s.replace_text(bot, ROOT, &text).unwrap();
        thinned += f.pass(MIN);
    }
    thinned
}

/// A name put on a version a purge cut text from leaves it a purged version: it still says what
/// was cut, and is no base for a merge. `MPC_BETA_PLANT=name-forgets-purge` fails it.
#[test]
fn a_name_keeps_what_a_purge_cut() {
    let f = Fx::new("purged", "kept line\nZq7-secret-words\n", None);
    f.save("kept line\n");
    let first = f.versions()[0].id;
    let scope = PurgeScope::Text("Zq7-secret-words".to_owned());
    f.s.purge(f.c, PurgeRequest::new(scope)).unwrap();
    let cut = |f: &Fx| f.versions()[0].redacted.clone();
    let was = cut(&f);
    assert!(!was.is_empty(), "control: the purge cut the first version");
    f.s.name_version(f.c, "the first one", Some(first)).unwrap();
    assert_eq!(
        f.versions()[0].name.as_deref(),
        Some("the first one"),
        "control: named"
    );
    assert_eq!(cut(&f), was, "row: the version still says what was cut");
    assert!(
        f.s.remove_version_name(f.c, first).unwrap(),
        "control: the name is off"
    );
    assert_eq!(cut(&f), was, "row: and without its name");
}

/// What a tick, a minute on, read and did ([`THIN_WORK`]), and how many versions it removed.
fn tick_work(f: &Fx) -> (usize, Vec<&'static str>) {
    THIN_WORK.take();
    let t = std::time::Instant::now();
    let gone = f.pass(MIN + 1);
    let (took, work) = (t.elapsed(), THIN_WORK.take());
    let n = f.store.version_infos(f.doc).unwrap().len();
    let steps = work.len();
    eprintln!("a tick on {n} versions, {gone} removed: {took:?}, {steps} steps");
    (gone, work)
}

/// A doc at the count's limit, of 50 KB: the first minute with nothing to go reads the versions once,
/// and the next ones nothing at all, for a version's head can't be read without its text.
/// `MPC_BETA_PLANT=quiet-not-remembered` and `=tick-looks-anyway` fail it. Once a version has to go,
/// they are still read once, and the changes after them once a version at most.
#[test]
fn a_minute_with_nothing_to_go_reads_nothing() {
    let f = Fx::new("quiet", "first\n", None);
    for k in 0..501 {
        f.put(&body(50_000, k), None);
        f.now.fetch_add(MIN, Ordering::SeqCst);
    }
    // the original and the newest take no place: 500 compete
    let (gone, work) = tick_work(&f);
    let n = f.versions().len();
    assert_eq!((gone, n), (0, 502), "control: a doc at its limit");
    assert_eq!(work, ["heads"], "row: the versions read once");
    for _ in 0..3 {
        let (gone, work) = tick_work(&f);
        assert_eq!(gone, 0, "control: nothing to go");
        assert_eq!(work, [""; 0], "row: nothing read");
    }
    for k in 0..3 {
        f.put(&body(50_000, k), None);
    }
    let (gone, work) = tick_work(&f);
    assert_eq!(gone, 3, "control: three have to go");
    let count = |what: &str| work.iter().filter(|w| **w == what).count();
    assert_eq!(count("heads"), 1, "row: the versions read once: {work:?}");
    let looks = count("change after");
    assert!(looks <= n + 3, "row: one look a version at most: {looks}");
}

/// A quiet doc is read again when, and only when, a pass may have something to do: after a version
/// was added, a name taken off, the version an app has open moved, a restore, and when a
/// version comes past the 30 days (the second of one hour goes then, with no other change).
/// `MPC_BETA_PLANT=quiet-not-forgotten` fails it.
#[test]
fn a_quiet_doc_is_read_again_when_something_moved() {
    let f = Fx::new("moved", "first\n", None);
    for k in 0..3 {
        f.save(&format!("save {k}\n"));
    }
    f.pass(MIN);
    f.save("third\n");
    let named = f.s.name_version(f.c, "mine", None).unwrap();
    let quiet = |when: &str| {
        let (_, work) = tick_work(&f);
        assert_eq!(work, [""; 0], "control: quiet before {when}");
    };
    let reads = |after: &str| {
        let (gone, work) = tick_work(&f);
        assert_eq!(gone, 0, "control: nothing to go after {after}");
        assert_eq!(work, ["heads"], "row: read again after {after}");
    };
    reads("a save and a name");
    quiet("a name");
    f.s.remove_version_name(f.c, named).unwrap();
    reads("a name was taken off");
    quiet("a pin");
    f.s.note_opened(f.c, OpenedAt::FileNow).unwrap();
    reads("an app opened a version");
    quiet("a restore");
    let first = f.versions()[0].id;
    let had = f.versions().len();
    f.s.restore(f.c, first).unwrap();
    assert_eq!(f.versions().len(), had, "control: it cut no version");
    reads("a restore");
    // the restore is two minutes old: its idle version is cut
    reads("a version was cut");
    quiet("the band");
    let (gone, work) = {
        f.now.fetch_add(30 * D - 30 * MIN, Ordering::SeqCst);
        let mut all = (0, Vec::new());
        for _ in 0..40 {
            let (gone, work) = tick_work(&f);
            all.0 += gone;
            all.1.extend(work);
        }
        all
    };
    assert!(gone > 0, "row: one of two of an hour went at 30 days");
    let read = work.iter().filter(|w| **w == "heads").count();
    assert!((2..20).contains(&read), "row: read {read} times in 40");
}

/// A script that names a version at every run: the last 100 names given by agents and apps
/// together stay, whichever of them gave each, and the older ones compete like the rest. Names a
/// person gave stay, however many. `MPC_BETA_PLANT=program-names-all-kept` and
/// `=program-name-not-noted` (a program's name counts as a person's) fail it.
#[test]
fn programs_names_past_a_hundred_compete() {
    let f = Fx::new("programs", "first\n", Some(20));
    let (a, b) = (f.agent("bot-a"), f.app("app-b"));
    let mut persons = Vec::new();
    let mut programs = Vec::new();
    for k in 0..130 {
        f.save(&format!("save {k}\n"));
        if k < 10 {
            let name = format!("mine {k}");
            persons.push(f.s.name_version(f.c, &name, None).unwrap());
        }
        let who = [a, b][k % 2];
        let name = format!("run {k}");
        programs.push(f.s.name_version(who, &name, None).unwrap());
        f.pass(MIN);
    }
    for k in 0..100 {
        f.save(&format!("flood {k}\n"));
        f.pass(MIN);
    }
    let all = f.versions();
    let there = |id: &VersionId| all.iter().any(|v| v.id == *id && v.name.is_some());
    let left = |ids: &[VersionId]| ids.iter().filter(|v| there(v)).count();
    assert_eq!(left(&persons), 10, "row: a person's names stay");
    assert_eq!(left(&programs[30..]), 100, "row: programs' last hundred");
    let older = left(&programs[..30]);
    assert!(older <= 15, "row: of programs' first 30, {older} are left");
    let noted = f.store.program_names(f.doc, false).unwrap();
    assert_eq!(
        noted.len(),
        100 + older,
        "row: the note of who named holds no version that is gone"
    );
}

/// An agent or an app can neither take off a name a person gave nor put its own in its place, and
/// is told so by `MPC-E209`; its own kind's names it can, whichever program gave them, and a
/// person can any. A person's name over a program's is a person's from then on.
/// `MPC_BETA_PLANT=persons-name-unguarded` fails it.
#[test]
fn a_name_a_person_gave_is_a_persons_to_change() {
    let f = Fx::new("whose", "first\n", None);
    let (bot, app) = (f.agent("bot"), f.app("app"));
    let name_of = |v| {
        let all = f.versions();
        all.into_iter().find(|x| x.id == v).unwrap().name
    };
    let refused = |v: VersionId, when: &str| {
        for who in [bot, app] {
            let over = f.s.name_version(who, "theirs", Some(v)).err();
            let off = f.s.remove_version_name(who, v).err();
            for got in [over, off] {
                let e = got.unwrap_or_else(|| panic!("row: {when}: a program is refused"));
                assert_eq!(e, SessionError::NamedByPerson { version: v }, "row: {when}");
                assert_eq!(e.report().id(), "MPC-E209", "row: {when}");
                assert_eq!(crate::tools::session_exit(&e), 3, "row: {when}");
            }
            assert_eq!(
                name_of(v).as_deref(),
                Some("mine"),
                "row: {when}: unchanged"
            );
        }
    };
    let v = f.s.name_version(f.c, "mine", None).unwrap();
    refused(v, "a person's");
    let w = f.s.name_version(bot, "run 1", None).unwrap();
    f.s.name_version(app, "run 1, checked", Some(w)).unwrap();
    assert_eq!(name_of(w).as_deref(), Some("run 1, checked"), "row");
    assert_eq!(
        f.s.remove_version_name(bot, w),
        Ok(true),
        "row: a program's"
    );
    assert_eq!(name_of(w), None, "row: the name is off");
    assert_eq!(
        f.s.remove_version_name(bot, w),
        Ok(false),
        "row: it has none"
    );
    f.s.name_version(bot, "run 2", Some(w)).unwrap();
    f.s.name_version(f.c, "mine", Some(w)).unwrap();
    refused(w, "a person's over a program's");
    assert_eq!(
        f.s.remove_version_name(f.c, w),
        Ok(true),
        "row: a person any"
    );
    f.s.name_version(bot, "run 3", Some(w)).unwrap();
    // the kit's own name for the original is no program's to change, and nobody's to take off
    let original = f.versions().remove(0);
    assert!(original.kit_name, "control: the kit named the original");
    for who in [bot, app] {
        let e = SessionError::NamedByPerson {
            version: original.id,
        };
        let over = f.s.name_version(who, "theirs", Some(original.id));
        assert_eq!(over, Err(e.clone()), "row: the original");
        let off = f.s.remove_version_name(who, original.id);
        assert_eq!(off, Err(e), "row: the original");
    }
    let off = f.s.remove_version_name(f.c, original.id);
    assert_eq!(off, Ok(false), "row: nobody gave it a name");
    assert_eq!(f.versions().remove(0), original, "row: unchanged");
    f.s.name_version(f.c, "mine", Some(original.id)).unwrap();
    refused(original.id, "a person's name on the original");
    let gone = f.s.remove_version_name(f.c, 999);
    assert_eq!(gone, Err(SessionError::NoSuchChange(999)), "row: no such");
}

/// Nobody is refused a name for the number there are; from 100 on, the answer says how many and
/// what they take.
#[test]
fn from_a_hundred_names_the_answer_counts_them() {
    let f = Fx::new("many", "first\n", None);
    for k in 1..=105 {
        let got = f.s.name_version_counted(f.c, &format!("draft {k}"), None);
        let got = got.unwrap();
        let named: Vec<_> = f.versions();
        // the kit's own name for the original is nobody's
        let named: Vec<_> = named
            .iter()
            .filter(|v| v.name.is_some() && !v.kit_name)
            .collect();
        assert_eq!(named.len(), k, "control: the names");
        assert_eq!(named[k - 1].id, got.version, "control: the one just named");
        let many = got.many.map(|m| (m.count, m.bytes));
        let all = (k, named.iter().map(|v| v.bytes).sum::<u64>());
        assert_eq!(many, (k >= 100).then_some(all), "row: at {k} names");
    }
}

// ---------- the versions waiting notes name ----------

const AGENTS_LINE: &str = "the agent's line\n";

/// An agent's line, then an outside save that removes it: a note waits for the agent (who runs no
/// verb), naming the version before the save. Two later outside saves take the last save's keep
/// from it. Returns the agent and that version, found by its text.
fn a_note_waits(f: &Fx) -> (ConnId, VersionId) {
    let agent = f.agent("ag");
    f.s.replace_text(agent, ROOT, &format!("first\n{AGENTS_LINE}"))
        .unwrap();
    f.s.flush(f.c).unwrap();
    f.pass(10_000);
    f.save("first\nsaved\n");
    for k in 1..=2 {
        f.pass(1_000);
        f.save(&format!("first\nsaved\n{}", "again\n".repeat(k)));
    }
    let held = f.versions();
    let held: Vec<VersionId> = held
        .iter()
        .filter(|v| f.text_of(v.id) == format!("first\n{AGENTS_LINE}"))
        .map(|v| v.id)
        .collect();
    assert_eq!(held.len(), 1, "control: one version holds the agent's line");
    (agent, held[0])
}

/// The waiting note's own text and version, taken (delivered).
fn take_note(f: &Fx, agent: ConnId) -> Option<Overwrite> {
    let notes = f.s.take_notes(agent).unwrap();
    notes.notes.into_iter().find_map(|n| n.overwrite)
}

/// A doc over its count: the version a waiting note names stays through retention passes, and is
/// the version the note names when it is delivered (the long soak run: the note's version went to
/// retention while it waited). `MPC_BETA_PLANT=note-versions-not-passed` fails it.
#[test]
fn a_waiting_notes_version_stays() {
    let f = Fx::new("note-waits", "first\n", Some(0));
    let (agent, v) = a_note_waits(&f);
    let thinned = flood(&f, 3);
    assert!(thinned > 0, "control: retention removed {thinned}");
    assert!(
        f.versions().iter().any(|x| x.id == v),
        "row: the version a waiting note names is still there"
    );
    let o = take_note(&f, agent).expect("control: the agent's note");
    assert_eq!(o.yours, AGENTS_LINE, "control: the note carries the text");
    assert_eq!(o.version, Some(v), "row: the note names its version");
    assert!(
        f.text_of(v).contains(AGENTS_LINE),
        "row: the version holds the text"
    );
}

/// Nothing is kept for good: the version goes with the next pass once its note is delivered, and
/// once the revert window has passed with the note never delivered (the note is gone then too).
#[test]
fn a_notes_version_goes_once_the_note_ends() {
    let f = Fx::new("note-told", "first\n", Some(0));
    let (agent, v) = a_note_waits(&f);
    flood(&f, 2);
    let o = take_note(&f, agent).expect("control: the agent's note");
    assert_eq!(o.version, Some(v), "control: it waited with its version");
    let thinned = flood(&f, 2);
    assert!(thinned > 0, "control: retention removed {thinned}");
    assert!(
        !f.versions().iter().any(|x| x.id == v),
        "row: delivered, its version competes like the rest"
    );

    let f = Fx::new("note-expired", "first\n", Some(0));
    let (agent, v) = a_note_waits(&f);
    flood(&f, 2);
    assert!(
        f.versions().iter().any(|x| x.id == v),
        "control: kept while the note waits"
    );
    f.pass(Config::default().revert_keep_ms + D);
    flood(&f, 2);
    assert!(
        !f.versions().iter().any(|x| x.id == v),
        "row: past the revert window, its version competes like the rest"
    );
    assert_eq!(take_note(&f, agent), None, "row: and the note is gone");
}

// ---------- N-1: what the previous release's retention takes of it ----------

/// The folder the script gives this row (tools/n1/n1.sh `node-kept`).
fn n1_kept() -> PathBuf {
    let out = std::env::var("K2MB_N1_OUT").expect("K2MB_N1_OUT: run tools/n1/n1.sh");
    PathBuf::from(out).join("kept")
}

/// A doc this build's retention has thinned: a month of five saves a day with ten restores, five
/// names by a person and five by an agent in it, then a day of 1,000 saves, then an app that has the
/// file open while an agent rewrites it. Beside the store: each version's text, and what each is.
#[test]
#[ignore = "N-1: tools/n1/n1.sh node-kept"]
fn n1_kept_producer() {
    let f = Fx::at(n1_kept(), true, &body(2_000, 0), None);
    let bot = f.agent("bot");
    let first = f.versions()[0].id;
    let mut k = 0;
    let mut save = |gap: u64| {
        k += 1;
        f.save(&body(2_000, k));
        f.pass(gap);
    };
    let (mut restored, mut persons, mut agents) = (Vec::new(), Vec::new(), Vec::new());
    for day in 0..30 {
        (0..4).for_each(|_| save(2 * H));
        match day % 6 {
            0 => persons.push(f.s.name_version(f.c, "mine", None).unwrap()),
            1 => agents.push(f.s.name_version(bot, "run", None).unwrap()),
            _ => {}
        }
        if day % 3 == 2 {
            restored.push(f.live());
            f.s.restore(f.c, first).unwrap();
            f.s.flush(f.c).unwrap();
        }
        save(16 * H);
    }
    let busy = f.now();
    (0..1_000).for_each(|_| save(36_000));
    let open = f.s.note_opened(f.c, OpenedAt::FileNow).unwrap().version;
    flood(&f, 5);
    f.pass(3 * MIN);

    let all = f.versions();
    let texts = f.dir.join("texts");
    let _ = std::fs::remove_dir_all(&texts);
    std::fs::create_dir_all(&texts).unwrap();
    let save = all
        .iter()
        .rposition(|v| v.reason == VersionReason::External)
        .expect("control: a save");
    let mut kinds = String::new();
    let mut before_restores = 0;
    for (i, v) in all.iter().enumerate() {
        let text = f.text_of(v.id);
        let what = if v.original {
            "original"
        } else if persons.contains(&v.id) {
            "named by a person"
        } else if agents.contains(&v.id) {
            "named by an agent"
        } else if v.at_ms < busy && restored.contains(&text) {
            before_restores += 1;
            "before a restore"
        } else if i + 1 == all.len() {
            "newest"
        } else if v.seq == open {
            "open in an app"
        } else if i + 1 == save || i == save {
            "around the last save"
        } else if v.at_ms < busy {
            "of the month before"
        } else {
            "of the busy day"
        };
        std::fs::write(texts.join(v.id.to_string()), text).unwrap();
        kinds.push_str(&format!("{}\t{what}\n", v.id));
    }
    assert_eq!(
        (restored.len(), persons.len(), agents.len()),
        (10, 5, 5),
        "control"
    );
    assert!(
        before_restores >= 10,
        "control: {before_restores} of 10 states"
    );
    assert!(all.len() > 510, "control: past the limit: {}", all.len());
    std::fs::write(f.dir.join("kinds.txt"), kinds).unwrap();
    std::fs::write(f.dir.join("now.txt"), f.now().to_string()).unwrap();
    println!("N-1 KEPT this build: {} versions", all.len());
}

/// After the previous release thinned it: this build reads what is left, each version's text what
/// it was, with the original still marked; its own pass goes on from there.
#[test]
#[ignore = "N-1: tools/n1/n1.sh node-kept"]
fn n1_kept_after() {
    let dir = n1_kept();
    let store = Arc::new(DocStore::open(dir.join("docs.redb")).unwrap());
    let now = std::fs::read_to_string(dir.join("now.txt")).unwrap();
    let now = Arc::new(AtomicU64::new(now.parse::<u64>().unwrap() + D));
    let mgr = SessionManager::new(store, Arc::new(Clock(now.clone())), Config::default());
    let key = DocKey {
        space: "ws".into(),
        path: "d.md".into(),
    };
    let s = mgr.open(Arc::new(MD), &key, None).unwrap();
    let who = Participant::new("own", "own", "#123456", ParticipantKind::Person, "tab");
    let c = s.join(who, Stay::Held).unwrap().conn;
    for pass in 0..2 {
        let all = s.versions(c).unwrap();
        assert!(
            all[0].original && all[0].kit_name,
            "row: pass {pass}: the original"
        );
        let mut read = 0;
        for v in &all {
            let Ok(was) = std::fs::read_to_string(dir.join("texts").join(v.id.to_string())) else {
                continue; // made by the previous release
            };
            assert_eq!(
                s.show(c, v.id).unwrap().remove(0).1,
                was,
                "row: pass {pass}: version {}",
                v.id
            );
            read += 1;
        }
        assert!(read > 100, "control: {read} read");
        println!(
            "N-1 KEPT this build again, pass {pass}: {} versions, {read} of them as it left them",
            all.len()
        );
        now.fetch_add(61_000, Ordering::SeqCst);
        let r = mgr.tick().unwrap();
        assert!(r.errors.is_empty(), "row: its tick: {:?}", r.errors);
    }
    mgr.release().unwrap();
}
