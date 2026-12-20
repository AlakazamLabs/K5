//! N−1 of which versions retention keeps (tools/n1/n1.sh `layout-kept`), built against the previous
//! release: what going back to it costs. Its retention counts every version, the ones this build
//! keeps on top too, and removes the oldest nobody named first.
//!
//! It opens the doc this build thinned (`n1_kept_producer`), reads every version and holds each text
//! to what this build wrote, ticks, and says what of it is gone, by what each version was kept for;
//! then the same after 100 edits by an agent, each of which saves a version first. What must hold:
//! nothing but unnamed versions goes, the original (the kit's name on it) and the newest stay, and
//! what is left reads as before. The numbers are a report, for the note on going back. From
//! v0.29.0 (`N1_PREV_029=1`) its retention counts what it never thins towards neither limit, as
//! this build's does.
//!
//! Its line `N1-CHECKED opened=<docs it opened> read=<texts it held to what they must be>` is counted
//! where it does so; the script wants neither to be zero.
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use k2_mpc_base::session::{
    AuditEvent, Config, ConnId, Host, Participant, ParticipantKind, Rights, Session,
    SessionManager, Stay, TextFilePack,
};
use k2_mpc_base::store::{DocKey, DocStore};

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

/// Every version this build left that is still there has its text. How many.
fn read_all(s: &Session, c: ConnId, texts: &HashMap<u64, String>) -> usize {
    let mut read = 0;
    for v in s.versions(c).unwrap() {
        if let Some(want) = texts.get(&v.id) {
            assert_eq!(&s.show(c, v.id).unwrap()[0].1, want, "version {}", v.id);
            read += 1;
        }
    }
    read
}

fn main() {
    let dir = PathBuf::from(std::env::var("K2MB_N1_OUT").expect("K2MB_N1_OUT")).join("kept");
    let file = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap();
    let kinds: BTreeMap<u64, String> = file("kinds.txt")
        .lines()
        .map(|l| l.split_once('\t').unwrap())
        .map(|(id, what)| (id.parse().unwrap(), what.to_owned()))
        .collect();
    let texts: HashMap<u64, String> = kinds
        .keys()
        .map(|id| (*id, file(&format!("texts/{id}"))))
        .collect();
    let start: u64 = file("now.txt").parse().unwrap();
    let host = Arc::new(H(AtomicU64::new(start)));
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
    let store = Arc::new(DocStore::open(dir.join("docs.redb")).unwrap());
    let m = SessionManager::new(store, host.clone(), config);
    let pack = Arc::new(TextFilePack::new("markdown", 16 << 20));
    let key = DocKey {
        space: "ws".into(),
        path: "d.md".into(),
    };
    let s = m.open(pack, &key, None).unwrap();
    let who = Participant::new("old", "old", "#654321", ParticipantKind::Agent, "cli");
    let c = s.join(who, Stay::Held).unwrap().conn;

    let held: Vec<u64> = s.versions(c).unwrap().iter().map(|v| v.id).collect();
    let all: Vec<u64> = kinds.keys().copied().collect();
    assert_eq!(held, all, "it lists every version this build left");
    let mut read = read_all(&s, c, &texts);
    assert_eq!(read, held.len(), "and reads each");

    // v0.29.0: store/thin.rs:4-9 (and kept_of, :111-134): what is never thinned counts towards
    // neither limit: the producer's kinds of it, and the newest (whichever is last)
    const EXEMPT: [&str; 6] = [
        "original",
        "named by a person",
        "named by an agent",
        "before a restore",
        "open in an app",
        "around the last save",
    ];
    let exempt = |id: u64, newest: bool| {
        newest
            || kinds
                .get(&id)
                .is_some_and(|w| EXEMPT.contains(&w.as_str()))
    };
    let tick = || {
        host.0.fetch_add(61_000, Ordering::SeqCst);
        let r = m.tick().unwrap();
        assert!(r.errors.is_empty(), "the tick: {:?}", r.errors);
    };
    let report = |when: &str| {
        let left = s.versions(c).unwrap();
        let mut of: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
        for (id, what) in &kinds {
            let n = of.entry(what).or_default();
            n.1 += 1;
            n.0 += usize::from(left.iter().all(|v| v.id != *id));
        }
        let gone: usize = of.values().map(|n| n.0).sum();
        println!(
            "N-1 KEPT previous release, {when}: {gone} of the {} versions are gone",
            kinds.len()
        );
        for (what, (gone, had)) in &of {
            println!("N-1 KEPT   {what}: {gone} of {had} gone");
            if what.starts_with("named") || *what == "original" || *what == "newest" {
                assert_eq!(*gone, 0, "{when}: {what}");
            }
        }
        let oldest = left.iter().find(|v| v.name.is_none()).unwrap().at_ms;
        let days = (host.now_ms() - oldest) as f64 / 86_400_000.0;
        println!("N-1 KEPT   the oldest nobody named is now {days:.1} days old");
        let never = left
            .iter()
            .enumerate()
            .filter(|(i, v)| exempt(v.id, i + 1 == left.len()))
            .count();
        let counted = if prev_029 { left.len() - never } else { left.len() };
        assert!(
            counted <= most,
            "{when}: at its limit: {} ({never} never thinned, counted: {})",
            left.len(),
            !prev_029
        );
        gone
    };
    tick();
    tick();
    let gone = report("its first tick");
    let never = held
        .iter()
        .enumerate()
        .filter(|(i, id)| exempt(**id, i + 1 == held.len()))
        .count();
    let over = if prev_029 { held.len() - never - most } else { held.len() - most };
    assert_eq!(gone, over, "one gone for each over its limit ({never} never thinned)");
    read += read_all(&s, c, &texts);
    for k in 0..100 {
        // every line another: each edit saves a version first
        let text: String = (0..30).map(|l| format!("prev {k} line {l}\n")).collect();
        s.replace_text(c, ROOT, &text).unwrap();
        tick();
    }
    let later = report("after 100 edits by an agent");
    assert!(later > gone, "control: the edits saved versions: {later}");
    read += read_all(&s, c, &texts);
    drop(s);
    m.release().unwrap();
    println!("N1-CHECKED opened=1 read={read}");
}
