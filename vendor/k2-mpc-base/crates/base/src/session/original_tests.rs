//! A doc's original, the version its import made, stays: retention neither removes nor counts it
//! ([`crate::store::VersionInfo::original`]), and a purge takes its text as any version's.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use super::*;
use crate::doc::Edit;
use crate::store::{DocKey, DocStore, VersionReason};
use crate::text::diff::Hunk;

const MD: TextFilePack = TextFilePack::new("markdown", 16 << 20);
const ROOT: &str = TextFilePack::ROOT;
/// In the import only, whenever a row looks for it.
const SECRET: &str = "Zq7-original-words-9Kw";

struct H(Arc<AtomicU64>);

impl Host for H {
    fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
        Rights::full().with_owner(true)
    }
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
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

/// Every engine this build has: whether it is the native one.
fn engines() -> &'static [bool] {
    match cfg!(feature = "native") {
        true => &[false, true],
        false => &[false],
    }
}

struct Fx {
    dir: PathBuf,
    now: Arc<AtomicU64>,
    store: Arc<DocStore>,
    mgr: SessionManager,
    s: Arc<Session>,
    c: ConnId,
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = self.mgr.release();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Fx {
    /// A doc made from a file holding `file`, with its owner in it.
    fn new(tag: &str, native: bool, file: &str) -> Self {
        let name = format!("k2mb-original-{tag}-{native}-{}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("ws")).unwrap();
        let dir = std::fs::canonicalize(dir).unwrap();
        let root = dir.join("ws");
        std::fs::write(root.join("d.md"), file).unwrap();
        let store = Arc::new(DocStore::open(dir.join("docs.redb")).unwrap());
        let now = Arc::new(AtomicU64::new(1_800_000_000_000));
        let config = Config {
            edit_rate_per_s: 1_000_000,
            edit_burst: 1_000_000,
            idle_leave_ms: u64::MAX / 4,
            native_beta: cfg!(feature = "native"),
            ..Config::default()
        };
        let mgr = SessionManager::new(store.clone(), Arc::new(H(now.clone())), config);
        #[cfg(feature = "native")]
        let mgr = mgr.with_native_keys(Arc::new(Keys));
        #[allow(unused_mut)]
        let mut opts = OpenOptions::new();
        #[cfg(feature = "native")]
        if native {
            opts = opts.engine(DocEngine::Native);
        }
        let key = DocKey {
            space: "ws".into(),
            path: "d.md".into(),
        };
        let s = mgr.open_file_with(Arc::new(MD), &key, &root.join("d.md"), &root, &opts);
        let s = s.unwrap();
        let who = Participant::new("own", "own", "#123456", ParticipantKind::Person, "tab");
        let c = s.join(who, Stay::Held).unwrap().conn;
        Fx {
            dir,
            now,
            store,
            mgr,
            s,
            c,
        }
    }

    fn file(&self) -> PathBuf {
        self.dir.join("ws").join("d.md")
    }

    fn pass(&self, ms: u64) {
        self.now.fetch_add(ms, Ordering::SeqCst);
        let r = self.mgr.tick().unwrap();
        assert!(r.errors.is_empty(), "control: the tick: {:?}", r.errors);
    }

    fn versions(&self) -> Vec<VersionInfo> {
        self.s.versions(self.c).unwrap()
    }

    /// The original: the one version that says so, and its text.
    fn original(&self) -> Option<(VersionInfo, String)> {
        let all = self.versions();
        let mut said = all.into_iter().filter(|v| v.original);
        let one = said.next()?;
        assert!(said.next().is_none(), "row: one original at most");
        let text = self.s.show(self.c, one.id).unwrap().remove(0).1;
        Some((one, text))
    }

    /// Whether the store's file holds [`SECRET`], whole or by any 8-byte window.
    fn holds_secret(&self) -> bool {
        !self
            .store
            .scan_for(&[SECRET.as_bytes()])
            .unwrap()
            .is_empty()
    }
}

/// 600 outside saves, and then 100 edits by an agent that each replace a text of 1 MB, push out
/// other versions past both limits and never the original, whose text is the import's; nor do 400
/// quiet days. The limits hold for the others as before.
/// `MPC_BETA_PLANT=original-not-kept` (it is removed and counted as any other) fails at the saves.
#[test]
fn the_original_outlives_every_other_version() {
    let limits = Config::default();
    for &native in engines() {
        let first = format!("{SECRET}\n{}", "a line\n".repeat(20));
        let f = Fx::new("outlives", native, &first);
        let still = |when: &str| {
            let got = f.original();
            assert!(
                got.as_ref().map(|(_, text)| text.as_str()) == Some(first.as_str()),
                "row: native={native}, {when}: the original is there, as imported"
            );
            let (v, _) = got.expect("just seen");
            assert!(
                v.kit_name && v.name.as_deref() == Some(ORIGINAL_NAME),
                "row: native={native}, {when}: under the kit's name: {v:?}"
            );
            let all = f.versions();
            // beside it, the newest and the last save's two are never thinned either
            let save = all
                .iter()
                .rposition(|v| v.reason == VersionReason::External);
            let spare = |i: usize| i + 1 == all.len() || save.is_some_and(|s| i == s || i + 1 == s);
            let others = || {
                let free = all.iter().enumerate();
                free.filter(|(i, v)| !v.original && !spare(*i))
                    .map(|(_, v)| v)
            };
            let bytes: u64 = others().map(|v| v.bytes).sum();
            assert!(
                others().count() <= limits.version_max_count && bytes <= limits.version_max_bytes,
                "row: native={native}, {when}: the others within their limits"
            );
            all
        };
        let made = still("at the import");
        assert_eq!(made.len(), 1, "control: the import's version alone");
        for k in 0..600 {
            std::fs::write(f.file(), format!("save {k}\n")).unwrap();
            let got = f.s.file_changed().unwrap();
            assert!(
                matches!(got, DiskCheck::Ingested { .. }),
                "control: {got:?}"
            );
            f.pass(61_000);
        }
        let all = still("after 600 saves");
        assert!(
            all.last().unwrap().id > 600 && made.len() == 1,
            "control: the saves, after the one import"
        );
        assert_eq!(
            all.len(),
            limits.version_max_count + 3,
            "row: native={native}: the original isn't counted, nor the last save's two"
        );
        let bot = Participant::new("bot", "bot", "#654321", ParticipantKind::Agent, "cli");
        let bot = f.s.join(bot, Stay::Held).unwrap().conn;
        for k in 0..100 {
            let text = format!("{k} {}\n", "w".repeat(10_000)).repeat(100);
            f.s.replace_text(bot, ROOT, &text).unwrap();
            f.pass(1_000);
        }
        f.pass(61_000);
        let all = still("after 100 big edits by an agent");
        let of = |r| all.iter().filter(|v| v.reason == r).count();
        let big = of(VersionReason::BeforeAgent);
        assert!(
            (10..100).contains(&big),
            "control: the bytes' limit bit: {big}"
        );
        for _ in 0..4 {
            f.pass(100 * 24 * 3_600_000);
        }
        still("after 400 days");
    }
}

/// A purge takes the original's text. By the text: the store holds none of its bytes after. By the
/// version: the version shows none of it and says what is cut out, and the change that made it (the
/// import) keeps its own copy, as every version's change does; that change purged too, the store
/// holds no byte. The same scan finds them before.
#[test]
fn a_purge_takes_the_original() {
    for &native in engines() {
        for by_text in [false, true] {
            let f = Fx::new("purge", native, &format!("{SECRET}\nkept line\n"));
            let (first, _) = f.original().expect("control: an original");
            // out of the live text and the file: the history alone holds it
            let hunks = vec![Hunk {
                start: 0,
                end: SECRET.len(),
                insert: String::new(),
            }];
            let root = ROOT.to_owned();
            f.s.edit(f.c, vec![Edit::Text { root, hunks }], None)
                .unwrap();
            f.s.flush(f.c).unwrap();
            assert!(f.holds_secret(), "control: the store holds it");
            let purge = |scope| f.s.purge(f.c, PurgeRequest::new(scope)).unwrap();
            match by_text {
                true => purge(PurgeScope::Text(SECRET.to_owned())),
                false => purge(PurgeScope::Versions {
                    from: first.id,
                    to: first.id,
                }),
            };
            let (now, text) = f.original().expect("row: its entry stays");
            assert!(
                !text.contains(&SECRET[..8]) && !now.redacted.is_empty(),
                "row: native={native}, by text {by_text}: the original shows none of it"
            );
            if !by_text {
                purge(PurgeScope::Changes {
                    from: first.seq,
                    to: first.seq,
                });
            }
            assert!(
                !f.holds_secret(),
                "row: native={native}, by text {by_text}: no byte of it is left"
            );
        }
    }
}

/// A purge by text of the very word the kit names the original by: the kit's name stays, with its
/// mark, and is not counted; a person's own "Original" goes as any name does; and the original's text
/// is cut as every version's is. Where a person named the original, that name goes too, and the
/// kit's takes its place at a tick. `MPC_BETA_PLANT=purge-takes-the-kits-name` fails at the name.
#[test]
fn a_purge_by_text_leaves_the_kits_name() {
    let word = ORIGINAL_NAME;
    for &native in engines() {
        let what = format!("row: native={native}");
        let f = Fx::new(
            "kits-name",
            native,
            &format!("the {word} plan\nkept line\n"),
        );
        let (first, _) = f.original().expect("control: an original");
        assert!(first.kit_name, "control: under the kit's name");
        f.s.replace_text(f.c, ROOT, &format!("my {word} plan\nkept line\n"))
            .unwrap();
        let own = f.s.name_version(f.c, word, None).unwrap();
        f.s.replace_text(f.c, ROOT, "a plan\nkept line\n").unwrap();
        f.s.flush(f.c).unwrap();
        let purge = || {
            let scope = PurgeScope::Text(word.to_owned());
            f.s.purge(f.c, PurgeRequest::new(scope)).unwrap().counts
        };
        let name_of = |id| {
            let v = f.versions().into_iter().find(|v| v.id == id);
            v.expect("the version stays").name
        };
        assert_eq!(name_of(own).as_deref(), Some(word), "control: a person's");
        let counts = purge();
        let (now, text) = f.original().expect("row: the original stays");
        println!("KITS-NAME native={native}: {now:?}, text {text:?}, {counts:?}");
        assert_eq!(
            (now.name.as_deref(), now.kit_name),
            (Some(word), true),
            "{what}: the kit's name stays"
        );
        assert_eq!(name_of(own), None, "{what}: a person's own name goes");
        assert_eq!(counts.version_names, 1, "{what}: the one name is counted");
        assert_eq!(text, "the  plan\nkept line\n", "{what}: its text is cut");
        assert!(!now.redacted.is_empty(), "{what}: and it says so");
        for v in f.versions() {
            let text = f.s.show(f.c, v.id).unwrap().remove(0).1;
            assert!(!text.contains(word), "{what}: version {}: {text:?}", v.id);
        }
        // a person's name on the original itself
        f.s.name_version(f.c, &format!("{word} draft"), Some(first.id))
            .unwrap();
        assert_eq!(purge().version_names, 1, "{what}: theirs goes");
        assert_eq!(name_of(first.id), None, "{what}: it has no name");
        f.pass(61_000);
        let (now, _) = f.original().expect("row: still the original");
        assert!(now.kit_name, "{what}: named by the kit again: {now:?}");
    }
}

/// Where the original is gone, as after an older kit's retention (or `DocStore::delete_version`,
/// which takes it), no other version is said to be it, and none is kept for it; a doc created
/// empty never had one.
#[test]
fn a_doc_without_its_original_says_so() {
    for &native in engines() {
        let f = Fx::new("gone", native, "first\n");
        let (first, _) = f.original().expect("control: an original");
        for k in 0..5 {
            std::fs::write(f.file(), format!("save {k}\n")).unwrap();
            f.s.file_changed().unwrap();
            f.pass(61_000);
        }
        let id = f.store.find(&f.s.key().unwrap()).unwrap().unwrap();
        f.store.delete_version(id, first.id).unwrap();
        let all = f.versions();
        assert!(
            all.len() >= 5,
            "control: the others are there: {}",
            all.len()
        );
        assert!(f.original().is_none(), "row: native={native}: none is it");
        // old enough for one a day: nothing is held back
        f.pass(400 * 24 * 3_600_000);
        let left = f.versions();
        assert!(f.original().is_none(), "row: native={native}: nor later");
        let was = |v: &&VersionInfo| all.iter().any(|a| a.id == v.id);
        let old = left.iter().filter(was).count();
        assert_eq!(
            old, 3,
            "row: native={native}: thinned to one a day, beside the last save's two: {left:?}"
        );
    }
}

/// A person's own version called "Original" stays what it is: not the original, its name not the
/// kit's. A name a person gives the original takes the kit's place and stays, and holds it against
/// `DocStore::delete_version`, which the kit's name doesn't.
#[test]
fn a_persons_names_stay_theirs() {
    for &native in engines() {
        let f = Fx::new("names", native, "first\n");
        let (first, _) = f.original().expect("control: an original");
        f.s.replace_text(f.c, ROOT, "second\n").unwrap();
        let own = f.s.name_version(f.c, ORIGINAL_NAME, None).unwrap();
        f.pass(61_000);
        f.pass(61_000);
        let marks = |all: &[VersionInfo]| -> Vec<(u64, bool, bool)> {
            let named = all
                .iter()
                .filter(|v| v.name.as_deref() == Some(ORIGINAL_NAME));
            named.map(|v| (v.id, v.original, v.kit_name)).collect()
        };
        assert_eq!(
            marks(&f.versions()),
            [(first.id, true, true), (own, false, false)],
            "row: native={native}: both stay, one under the kit's mark"
        );
        f.s.name_version(f.c, "the draft", Some(first.id)).unwrap();
        f.pass(61_000);
        f.pass(61_000);
        let (now, text) = f.original().expect("row: still the original");
        assert_eq!(
            (now.id, now.name.as_deref(), now.kit_name, text.as_str()),
            (first.id, Some("the draft"), false, "first\n"),
            "row: native={native}: under the person's name"
        );
        let id = f.store.find(&f.s.key().unwrap()).unwrap().unwrap();
        for held in [first.id, own] {
            assert!(
                f.store.delete_version(id, held).is_err(),
                "row: native={native}: a person's name holds version {held}"
            );
        }
    }
}
