//! Who wrote a version, kept beside it when it is cut (`store/version_authors.rs`,
//! `live/who_wrote.rs`), and who gave a version its name. Plants (`MPC_BETA_PLANT`), each caught
//! at its row's assert: `version-without-authors`, `version-authors-by-restorer`,
//! `version-authors-by-owner-alone`, `version-people-keep-the-name`, `erasure-keeps-names-given`.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use super::grid_pack;
use super::*;
use crate::blob::{BlobConfig, BlobStore};
use crate::doc::Edit;
use crate::elem::{Key, MapOp, Value};
use crate::store::{DocId, DocKey, DocStore, VersionId, VersionReason};
use crate::table;
use crate::text::diff::Hunk;

const ROOT: &str = TextFilePack::ROOT;
const MD: TextFilePack = TextFilePack::new("markdown", 16 << 20);
/// Ids no other byte of a store's file holds.
const ANN: &str = "ann.lee.smith@example.test";
const BEA: &str = "bea.ortiz@example.test";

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

/// Every engine this build has: whether it is the native one.
fn engines() -> &'static [bool] {
    match cfg!(feature = "native") {
        true => &[false, true],
        false => &[false],
    }
}

struct Fx {
    dir: PathBuf,
    ws: PathBuf,
    now: Arc<AtomicU64>,
    store: Arc<DocStore>,
    mgr: SessionManager,
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = self.mgr.release();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn key(p: &str) -> DocKey {
    DocKey {
        space: "ws".into(),
        path: p.into(),
    }
}

/// Runs of (bytes or values, who).
type Runs = Vec<(u64, String)>;

fn runs(want: &[(u64, &str)]) -> Runs {
    want.iter().map(|(n, p)| (*n, (*p).to_owned())).collect()
}

impl Fx {
    fn new(tag: &str) -> Self {
        Self::with(tag, |_| ())
    }

    /// [`Self::new`] under the configuration as `set` leaves it.
    fn with(tag: &str, set: impl Fn(&mut Config)) -> Self {
        Self::opened(tag, true, set)
    }

    /// A store with the history details off (the default): versions keep no authors and no
    /// namers.
    fn off(tag: &str) -> Self {
        Self::opened(tag, false, |_| ())
    }

    /// A store with the history details on (`details`) or off, under the configuration as `set`
    /// leaves it.
    fn opened(tag: &str, details: bool, set: impl Fn(&mut Config)) -> Self {
        static N: AtomicU64 = AtomicU64::new(0);
        let n = N.fetch_add(1, Ordering::SeqCst);
        let name = format!("k2mb-version-authors-{tag}-{}-{n}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("ws")).unwrap();
        let dir = fs::canonicalize(dir).unwrap();
        let now = Arc::new(AtomicU64::new(1_800_000_000_000));
        let settings = crate::store::StoreSettings::DEFAULT.with_history_details(details);
        let path = dir.join("docs.redb");
        let store = DocStore::open_with(path, settings).unwrap();
        let store = Arc::new(store);
        let t = now.clone();
        let blobs = BlobStore::open(
            store.clone(),
            dir.join("blobs"),
            BlobConfig::default(),
            Arc::new(move || t.load(Ordering::SeqCst)),
        )
        .unwrap();
        let mut config = Config {
            edit_rate_per_s: 1_000_000,
            edit_burst: 1_000_000,
            idle_leave_ms: u64::MAX / 4,
            native_beta: cfg!(feature = "native"),
            ..Config::default()
        };
        set(&mut config);
        let mgr = SessionManager::new(store.clone(), Arc::new(H(now.clone())), config);
        #[cfg(feature = "native")]
        let mgr = mgr.with_native_keys(Arc::new(Keys));
        Self {
            ws: dir.join("ws"),
            dir,
            now,
            store,
            mgr: mgr.with_blob_store(Arc::new(blobs)),
        }
    }

    /// The text doc `name`, from a file that holds `file`.
    fn text(&self, name: &str, native: bool, file: &str) -> Arc<Session> {
        #[allow(unused_mut)]
        let mut opts = OpenOptions::new();
        #[cfg(feature = "native")]
        if native {
            opts = opts.engine(DocEngine::Native);
        }
        let _ = native;
        let p = self.ws.join(name);
        fs::write(&p, file).unwrap();
        let s = self
            .mgr
            .open_file_with(Arc::new(MD), &key(name), &p, &self.ws, &opts);
        s.unwrap()
    }

    fn id(&self, name: &str) -> DocId {
        self.store.find(&key(name)).unwrap().unwrap()
    }

    /// Who wrote version `vid` of `name`, all its roots after one another.
    fn wrote(&self, name: &str, vid: VersionId) -> Option<Runs> {
        let a = self.store.version_authors(self.id(name), vid).unwrap()?;
        let mut out: Runs = Vec::new();
        for (n, who) in a.runs().into_iter().flatten() {
            let who = who.unwrap_or("nobody known");
            match out.last_mut() {
                Some(l) if l.1 == who => l.0 += n,
                _ => out.push((n, who.to_owned())),
            }
        }
        Some(out)
    }

    /// The newest version of `name` cut for `reason`.
    fn last(&self, name: &str, reason: VersionReason) -> VersionId {
        let all = self.store.version_infos(self.id(name)).unwrap();
        let last = all.iter().rev().find(|v| v.reason == reason);
        last.unwrap_or_else(|| panic!("control: a version cut for {reason:?}"))
            .id
    }

    fn name_of(&self, name: &str, vid: VersionId) -> Option<String> {
        self.store.version(self.id(name), vid).unwrap().name
    }

    /// Whether the store's file holds `text`.
    fn file_has(&self, text: &str) -> bool {
        let b = self.store.file_bytes_for_tests().unwrap();
        b.windows(text.len()).any(|w| w == text.as_bytes())
    }
}

fn person(pid: &str) -> Participant {
    Participant::new(pid, pid, "#123456", ParticipantKind::Person, "tab")
}

fn join(s: &Session, pid: &str) -> ConnId {
    s.join(person(pid), Stay::Held).unwrap().conn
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

/// What blame says of the live text, as [`Fx::wrote`] gives a version's (the texts are ASCII).
fn live(s: &Session) -> Runs {
    let all = s.authors_for_tests(ROOT).unwrap();
    all.into_iter().map(|(p, n)| (n as u64, p)).collect()
}

fn remove(s: &Session, own: ConnId, pid: &str, pseudonym: &str) -> PurgeOutcome {
    let scope = PurgeScope::Participant {
        pid: pid.into(),
        pseudonym: pseudonym.into(),
    };
    s.purge(own, PurgeRequest::new(scope)).unwrap()
}

/// Every way a live text doc cuts a version: named, before an agent's large change, before an
/// outside save and of the save itself, before a restore, idle. Each knows who wrote it, as blame
/// had it at that moment, on every engine. The original needs no row. `version-without-authors`
/// fails at the first.
#[test]
fn every_version_knows_who_wrote_it() {
    const N: &str = "d.md";
    for &native in engines() {
        let what = format!("native={native}");
        let f = Fx::new("every");
        let s = f.text(N, native, "one two three\n");
        let (ann, bea) = (join(&s, ANN), join(&s, BEA));
        let first = f.store.version_infos(f.id(N)).unwrap()[0].id;
        let import = runs(&[(14, IMPORT_PID)]);
        assert_eq!(f.wrote(N, first), Some(import), "row: {what}: the original");

        edit(&s, ann, 0, 0, "ann wrote this line\n");
        edit(&s, bea, 20, 20, "bea wrote this one\n");
        edit(&s, ann, 0, 0, "ann's second\n");
        let mut told = 0;
        let mut is = |how: &str, vid: VersionId, want: &Runs| {
            let got = f.wrote(N, vid);
            assert_eq!(got.as_ref(), Some(want), "row: {what}: {how}");
            assert!(want.len() > 2, "control: {what}: {how}: several people");
            told += 1;
        };
        let want = runs(&[(33, ANN), (19, BEA), (14, IMPORT_PID)]);
        let v = s.name_version(ann, "named", None).unwrap();
        is("named", v, &want);
        assert_eq!(live(&s), want, "control: {what}: as blame");

        // an agent writes most of it anew
        edit(&s, bea, 0, 0, "bea again\n");
        let before = live(&s);
        let bot = Participant::new("bot", "bot", "#123456", ParticipantKind::Agent, "cli");
        let bot = s.join(bot, Stay::Held).unwrap().conn;
        s.replace_text(bot, ROOT, "bot one\nbot two\none two three\nbot\n")
            .unwrap();
        is(
            "before an agent's change",
            f.last(N, VersionReason::BeforeAgent),
            &before,
        );

        // another program saves the file
        edit(&s, ann, 0, 0, "ann's third\n");
        let before = live(&s);
        s.flush(ann).unwrap();
        let text = s.read(ann).unwrap().text_by_root[0].1.to_string();
        fs::write(f.ws.join(N), format!("{text}saved by a program\n")).unwrap();
        let got = s.file_changed().unwrap();
        assert!(matches!(got, DiskCheck::Ingested { .. }), "control: taken");
        let v = f.last(N, VersionReason::BeforeExternal);
        is("before an outside save", v, &before);
        let after = live(&s);
        let v = f.last(N, VersionReason::External);
        is("an outside save", v, &after);
        let saved = after
            .iter()
            .any(|(n, p)| (*n, p.as_str()) == (19, EXTERNAL_PID));
        assert!(
            saved,
            "row: {what}: the saved line is nobody's here: {after:?}"
        );

        // a restore
        edit(&s, bea, 0, 0, "bea's fourth\n");
        let before = live(&s);
        s.restore(ann, first).unwrap();
        let v = f.last(N, VersionReason::BeforeRestore);
        is("before a restore", v, &before);

        // nobody types for a while
        edit(&s, ann, 0, 0, "ann's fifth\n");
        edit(&s, bea, 0, 0, "bea's sixth\n");
        let want = live(&s);
        f.now.fetch_add(3_600_000, Ordering::SeqCst);
        f.mgr.tick().unwrap();
        is("idle", f.last(N, VersionReason::Idle), &want);
        assert_eq!(told, 6, "control: {what}: every way");

        // loaded again, the same
        s.reload_for_tests().unwrap();
        let v = f.last(N, VersionReason::Idle);
        assert_eq!(f.wrote(N, v), Some(want), "row: {what}: loaded again");
    }
}

/// Text somebody took away and an undo, a redo or a revert put back is its first writer's, as in
/// blame. `version-authors-by-restorer` fails here.
#[test]
fn text_put_back_stays_its_first_writers() {
    const N: &str = "d.md";
    for &native in engines() {
        let what = format!("native={native}");
        let f = Fx::new("back");
        let s = f.text(N, native, "");
        let (ann, bea) = (join(&s, ANN), join(&s, BEA));
        edit(&s, ann, 0, 0, "ann wrote this line\n");
        let wrote = s.status().unwrap().version;
        s.replace_text(bea, ROOT, "bea's\n").unwrap();
        let took = s.status().unwrap().version;
        assert!(took > wrote, "control: {what}: taken away");
        s.revert(bea, took, false).unwrap();
        let text = s.read(ann).unwrap().text_by_root[0].1.to_string();
        assert_eq!(text, "ann wrote this line\n", "control: {what}: back");
        let v = s.name_version(bea, "back", None).unwrap();
        let want = runs(&[(20, ANN)]);
        assert_eq!(f.wrote(N, v), Some(want), "row: {what}: ann's still");
    }
}

/// A writer that is several people's has no owner: each change says who wrote its characters, and
/// one whose change can't be read is nobody's, which never stops a version.
/// `version-authors-by-owner-alone` fails at the first.
#[test]
fn shared_text_is_told_apart_by_its_changes() {
    const N: &str = "d.md";
    for &native in engines() {
        let what = format!("native={native}");
        // a writer each, so that the row makes one several people's itself (where everybody
        // shares, `native_beta_tests/shared_writer.rs` asks the same of the doc's shared writer)
        let f = Fx::with("shared", |c| c.writers_max = 0);
        let s = f.text(N, native, "");
        let ann = join(&s, ANN);
        let mut made = Vec::new();
        for t in ["one ", "two ", "three "] {
            let end = s.read(ann).unwrap().text_by_root[0].1.len();
            edit(&s, ann, end, end, t);
            made.push(s.status().unwrap().version);
        }
        // three people's under one writer, in the store with the doc closed (a native session's
        // close writes its person writers' rows, owner rows with them, at the end)
        let id = f.id(N);
        drop(s);
        f.mgr.close(&key(N), "row").unwrap();
        f.store
            .share_writer_for_tests(id, ANN, &[(made[1], BEA), (made[2], "cy")]);
        let p = f.ws.join(N);
        let s = f.mgr.open_file(Arc::new(MD), &key(N), &p, &f.ws).unwrap();
        let own = join(&s, "own");
        edit(&s, own, 14, 14, "own");
        let v = s.name_version(own, "shared", None).unwrap();
        let text = s.read(own).unwrap().text_by_root[0].1.to_string();
        let owners = f.store.clients_of(f.id(N)).unwrap();
        println!(
            "VERSION-AUTHORS shared {what}: text {text:?}, owner rows {owners:?}, kept {:?}",
            f.wrote(N, v)
        );
        let want = runs(&[(4, ANN), (4, BEA), (6, "cy"), (3, "own")]);
        assert_eq!(f.wrote(N, v), Some(want), "row: {what}: each their own");

        f.store.damage_change(id, made[1]);
        edit(&s, own, 17, 17, "!");
        let v = s.name_version(own, "damaged", None).unwrap();
        let want = runs(&[(4, ANN), (4, "nobody known"), (6, "cy"), (4, "own")]);
        assert_eq!(
            f.wrote(N, v),
            Some(want),
            "row: {what}: that one is nobody's, and the version is cut"
        );
    }
}

/// Where everybody shares (cap 1), ann, bea and cy write under the doc's one writer, which nobody
/// owns: a version's authors still name each by their changes, live and loaded again, and one whose
/// change can't be read is nobody's, which never stops a version. The twin of
/// [`shared_text_is_told_apart_by_its_changes`], on the shared writer itself.
/// `version-authors-by-owner-alone` fails at the first.
#[test]
fn text_under_the_shared_writer_is_told_apart_by_its_changes() {
    const N: &str = "d.md";
    for &native in engines() {
        let what = format!("native={native}, cap 1");
        let f = Fx::with("shared-cap1", |c| c.writers_max = 1);
        let s = f.text(N, native, "");
        let mut made = Vec::new();
        for (pid, t) in [(ANN, "one "), (BEA, "two "), ("cy", "three ")] {
            let c = join(&s, pid);
            let end = s.read(c).unwrap().text_by_root[0].1.len();
            edit(&s, c, end, end, t);
            made.push(s.status().unwrap().version);
        }
        let id = f.id(N);
        let owners = f.store.clients_of(id).unwrap();
        assert!(
            !owners
                .iter()
                .any(|(_, p)| [ANN, BEA, "cy"].contains(&p.as_str())),
            "control: {what}: none of them owns a writer: {owners:?}"
        );
        let own = join(&s, "own");
        edit(&s, own, 14, 14, "own");
        let v = s.name_version(own, "shared", None).unwrap();
        let want = runs(&[(4, ANN), (4, BEA), (6, "cy"), (3, "own")]);
        assert_eq!(f.wrote(N, v), Some(want), "row: {what}: each their own");

        drop(s);
        f.mgr.close(&key(N), "row").unwrap();
        let p = f.ws.join(N);
        let s = f.mgr.open_file(Arc::new(MD), &key(N), &p, &f.ws).unwrap();
        let own = join(&s, "own");
        edit(&s, own, 17, 17, "!");
        let v = s.name_version(own, "loaded again", None).unwrap();
        let want = runs(&[(4, ANN), (4, BEA), (6, "cy"), (4, "own")]);
        assert_eq!(
            f.wrote(N, v),
            Some(want),
            "row: {what}: each their own, loaded again"
        );

        f.store.damage_change(id, made[1]);
        edit(&s, own, 18, 18, "?");
        let v = s.name_version(own, "damaged", None).unwrap();
        let want = runs(&[(4, ANN), (4, "nobody known"), (6, "cy"), (5, "own")]);
        assert_eq!(
            f.wrote(N, v),
            Some(want),
            "row: {what}: that one is nobody's, and the version is cut"
        );
    }
}

/// A person is removed: every version's text of theirs is the pseudonym's, whatever its age, by
/// the one row that names them, and their id is in no byte of the store's file. The same again
/// under the pseudonym. `version-people-keep-the-name` fails at the first.
#[test]
fn a_removed_person_is_the_pseudonym_in_every_version() {
    const N: &str = "d.md";
    for &native in engines() {
        let what = format!("native={native}");
        let f = Fx::new("removed");
        let s = f.text(N, native, "");
        let (ann, own) = (join(&s, ANN), join(&s, "own"));
        edit(&s, ann, 0, 0, "ann\n");
        edit(&s, own, 4, 4, "owner\n");
        let one = s.name_version(own, "one", None).unwrap();
        edit(&s, ann, 10, 10, "ann again\n");
        let two = s.name_version(own, "two", None).unwrap();
        s.flush(own).unwrap();
        assert!(f.file_has(ANN), "control: {what}: the store names her");
        for (pid, ps) in [(ANN, "user-1"), ("user-1", "user-2")] {
            remove(&s, own, pid, ps);
            let want = |v: &[(u64, &str)]| Some(runs(v));
            // (the purge empties the spans, and the runs keep the lengths they had)
            let a = [(4, ps), (6, "own")];
            let b = [(4, ps), (6, "own"), (10, ps)];
            assert_eq!(f.wrote(N, one), want(&a), "row: {what}: {ps}: the first");
            assert_eq!(f.wrote(N, two), want(&b), "row: {what}: {ps}: the second");
            assert!(!f.file_has(pid), "row: {what}: {pid} is in the file");
        }
    }
}

/// Names of versions, live: the one the removed person gave goes, the owner's stays, the kit's
/// stays, and one nobody is known to have given stays and is counted: from before the kit kept
/// who, or given by an older kit since. `erasure-keeps-names-given` fails at the first.
#[test]
fn a_removed_persons_names_for_versions_go() {
    const N: &str = "d.md";
    for &native in engines() {
        let what = format!("native={native}");
        let f = Fx::new("names");
        let s = f.text(N, native, "x\n");
        let (ann, own) = (join(&s, ANN), join(&s, "own"));
        let cut = |c, name: &str| {
            edit(&s, own, 0, 0, "y");
            s.name_version(c, name, None).unwrap()
        };
        let hers = cut(ann, "what ann called it");
        let later = cut(own, "the owner's name");
        s.name_version(ann, "renamed by ann", Some(later)).unwrap();
        let owners = cut(ann, "ann's first");
        s.name_version(own, "the owner's", Some(owners)).unwrap();
        let id = f.id(N);
        let before = cut(own, "x");
        f.store.name_version(id, before, "from before").unwrap();
        let older = cut(ann, "ann's too");
        f.store.name_as_an_older_kit(id, older, "an older kit's");

        let out = remove(&s, own, ANN, "user-1");
        let name = |v| f.name_of(N, v);
        assert_eq!(name(hers), None, "row: {what}: the name she gave");
        assert_eq!(name(later), None, "row: {what}: the one she gave later");
        let said = |v: &str| Some(v.to_owned());
        assert_eq!(name(owners), said("the owner's"), "row: {what}: not hers");
        assert_eq!(name(before), said("from before"), "row: {what}: not known");
        assert_eq!(name(older), said("an older kit's"), "row: {what}: nor this");
        let first = f.store.version_infos(id).unwrap().remove(0);
        assert!(first.kit_name, "row: {what}: the kit's own name");
        assert_eq!(out.counts.version_names, 2, "row: {what}: counted");
        let left = NotReached::VersionNames(2);
        assert!(
            out.not_reached.contains(&left),
            "row: {what}: told: {out:?}"
        );
        assert!(!f.file_has("called it"), "row: {what}: the name's bytes");
        // the versions are all there
        assert_eq!(f.store.version_infos(id).unwrap().len(), 6, "row: {what}");
    }
}

/// The same for an any-file doc's versions.
#[test]
fn a_removed_persons_names_for_file_versions_go() {
    const N: &str = "a.bin";
    let f = Fx::new("any");
    let p = f.ws.join(N);
    fs::write(&p, b"one").unwrap();
    let s = f
        .mgr
        .open_blob_file(Arc::new(AnyFile), &key(N), &p, &f.ws)
        .unwrap();
    let j = |pid| s.join(person(pid), Stay::Held).unwrap().conn;
    let (ann, own) = (j(ANN), j("own"));
    let mut all = vec![s.status().unwrap().version];
    for t in ["two", "three", "four"] {
        let at = *all.last().unwrap();
        all.push(s.write_bytes(own, t.as_bytes(), at).unwrap().version);
    }
    s.name_version(ann, all[0], "what ann called it").unwrap();
    s.name_version(own, all[1], "the owner's").unwrap();
    let id = f.id(N);
    f.store
        .name_blob_version(id, all[2], "from before")
        .unwrap();
    let out = s.erase_participant(own, ANN, "user-1").unwrap();
    let names: Vec<Option<String>> = {
        let v = f.store.blob_versions(id).unwrap();
        v.into_iter().map(|(_, v)| v.name).collect()
    };
    let said = |v: &str| Some(v.to_owned());
    let want = [None, said("the owner's"), said("from before"), None];
    assert_eq!(names, want, "row: any file: hers goes, no other");
    assert_eq!(out.counts.version_names, 1, "row: any file: counted");
    let left = NotReached::VersionNames(1);
    assert!(out.not_reached.contains(&left), "row: any file: told");
    assert!(!f.file_has(ANN), "row: any file: her id is in the file");
}

/// The history details off (the default) and on, on every engine: off, no version keeps who wrote
/// it or who named it (live and any-file), blame of the live text is as it was, and the store gets
/// none of the tables and no bit; a person's removal leaves the names they gave, nobody being
/// known to have given them, and tells how many. On, the same calls keep both and stamp the bit.
#[test]
fn versions_keep_who_wrote_and_named_them_only_with_the_history_details() {
    use crate::store::FEATURE_HISTORY_DETAILS;
    const N: &str = "d.md";
    const B: &str = "a.bin";
    for &native in engines() {
        for details in [false, true] {
            let what = format!("native={native} details={details}");
            let f = match details {
                true => Fx::new("details-on"),
                false => Fx::off("details-off"),
            };
            assert_eq!(f.store.keeps_history_details(), details, "control: {what}");
            let s = f.text(N, native, "one two three\n");
            let (ann, bea) = (join(&s, ANN), join(&s, BEA));
            edit(&s, ann, 0, 0, "ann wrote this line\n");
            edit(&s, bea, 20, 20, "bea wrote this one\n");
            let want = runs(&[(20, ANN), (19, BEA), (14, IMPORT_PID)]);
            assert_eq!(live(&s), want, "row: {what}: blame of the live text");
            let v = s.name_version(ann, "named", None).unwrap();
            let kept = |x: Option<Runs>| x.is_some();
            assert_eq!(kept(f.wrote(N, v)), details, "row: {what}: its authors");
            let namer = f.store.version_namer(f.id(N), v).unwrap();
            let want_namer = details.then(|| ANN.to_owned());
            assert_eq!(namer, want_namer, "row: {what}: who named it");
            // an idle version, and one before an agent's large change
            edit(&s, ann, 0, 0, "ann's second\n");
            f.now.fetch_add(3_600_000, Ordering::SeqCst);
            f.mgr.tick().unwrap();
            let idle = f.last(N, VersionReason::Idle);
            assert_eq!(kept(f.wrote(N, idle)), details, "row: {what}: idle");
            // changes since the idle version: the agent's change cuts one before it
            edit(&s, bea, 0, 0, "bea again\n");
            let bot = Participant::new("bot", "bot", "#123456", ParticipantKind::Agent, "cli");
            let bot = s.join(bot, Stay::Held).unwrap().conn;
            s.replace_text(bot, ROOT, "bot one\nbot two\n").unwrap();
            let agent = f.last(N, VersionReason::BeforeAgent);
            assert_eq!(kept(f.wrote(N, agent)), details, "row: {what}: agent");

            // an any-file doc's version named
            let p = f.ws.join(B);
            fs::write(&p, b"one").unwrap();
            let b = f
                .mgr
                .open_blob_file(Arc::new(AnyFile), &key(B), &p, &f.ws)
                .unwrap();
            let bann = b.join(person(ANN), Stay::Held).unwrap().conn;
            let at = b.status().unwrap().version;
            b.name_version(bann, at, "ann's file").unwrap();
            let namer = f.store.blob_namer(f.id(B), at).unwrap();
            let want_namer = details.then(|| ANN.to_owned());
            assert_eq!(namer, want_namer, "row: {what}: who named the file's");

            let tables = f.store.history_detail_tables_for_tests();
            let want: &[&str] = match details {
                true => &["blob_version_namers", "version_authors", "version_people"],
                false => &[],
            };
            assert_eq!(tables, want, "row: {what}: the tables in the store's file");
            let word = f.store.required_features().unwrap();
            assert_eq!(
                word & FEATURE_HISTORY_DETAILS != 0,
                details,
                "row: {what}: the bit ({word:#x})"
            );

            // her removal: on, the name she gave goes; off, it stays, told as nobody's
            let own = join(&s, "own");
            let out = remove(&s, own, ANN, "user-1");
            let gone = f.name_of(N, v).is_none();
            assert_eq!(gone, details, "row: {what}: the name she gave");
            let told = out.not_reached.contains(&NotReached::VersionNames(1));
            assert_eq!(told, !details, "row: {what}: told: {out:?}");
            drop(b);
        }
    }
}

/// A table: each text value's version says who set it, a save's values are the outside
/// participant's, and a change of one cell leaves the others'.
#[test]
fn a_tables_version_knows_who_set_each_value() {
    const N: &str = "t.csv";
    let f = Fx::new("table");
    let p = f.ws.join(N);
    fs::write(&p, "id,city\nk1,Oslo\nk2,Bergen\n").unwrap();
    let s = f
        .mgr
        .open_file(Arc::new(grid_pack::GridLite), &key(N), &p, &f.ws)
        .unwrap();
    let (ann, own) = (join(&s, ANN), join(&s, "own"));
    let set = |c, r: &str, col: &str, v: &str| {
        let k = |x: &str| Key::new(x).unwrap();
        let ops = vec![MapOp::Set {
            key: table::cell_key(&k(r), &k(col)),
            value: Value::str(v),
        }];
        let root = table::CELLS.to_owned();
        s.edit_ops(c, vec![Edit::Map { root, ops }], &EditOptions::new())
            .unwrap();
    };
    // how many values each person set, whatever their order
    let by = |v| {
        let mut n = std::collections::BTreeMap::<String, u64>::new();
        for (k, who) in f.wrote(N, v).expect("row: a table: its authors") {
            *n.entry(who).or_default() += k;
        }
        n.into_iter().collect::<Vec<_>>()
    };
    let want = |v: &[(&str, u64)]| -> Vec<(String, u64)> {
        let mut v: Vec<_> = v.iter().map(|(p, n)| ((*p).to_owned(), *n)).collect();
        v.sort();
        v
    };
    let first = s.name_version(own, "first", None).unwrap();
    let all: u64 = by(first).iter().map(|x| x.1).sum();
    assert!(all >= 6, "control: every value of the file: {all}");
    set(ann, "r1", "c2", "Ann was here");
    set(own, "r2", "c2", "and the owner");
    let v = s.name_version(own, "second", None).unwrap();
    let w = want(&[(IMPORT_PID, all - 2), (ANN, 1), ("own", 1)]);
    assert_eq!(by(v), w, "row: a table: one each");

    set(ann, "r1", "c1", "ann's key");
    s.flush(own).unwrap();
    let text = fs::read_to_string(&p).unwrap();
    fs::write(&p, text.replace("and the owner", "saved")).unwrap();
    let got = s.file_changed().unwrap();
    assert!(matches!(got, DiskCheck::Ingested { .. }), "control: taken");
    let v = f.last(N, VersionReason::BeforeExternal);
    let w = want(&[(IMPORT_PID, all - 3), (ANN, 2), ("own", 1)]);
    assert_eq!(by(v), w, "row: a table: before the save");
    let v = f.last(N, VersionReason::External);
    let w = want(&[(IMPORT_PID, all - 3), (ANN, 2), (EXTERNAL_PID, 1)]);
    assert_eq!(by(v), w, "row: a table: the save");

    remove(&s, own, ANN, "user-1");
    let w = want(&[(IMPORT_PID, all - 3), ("user-1", 2), (EXTERNAL_PID, 1)]);
    assert_eq!(by(v), w, "row: a table: a removed person");
    assert!(!f.file_has(ANN), "row: a table: her id is in the file");
}

/// A file becomes a live doc and a file again: each version that became text says who wrote what,
/// as its versions' authors did, and who named a version is kept both ways.
#[test]
fn a_promoted_docs_versions_know_who_wrote_them() {
    const N: &str = "a.md";
    let f = Fx::new("promoted");
    let p = f.ws.join(N);
    fs::write(&p, "from the file\n").unwrap();
    let s = f
        .mgr
        .open_blob_file(Arc::new(AnyFile), &key(N), &p, &f.ws)
        .unwrap();
    let j = |pid| s.join(person(pid), Stay::Held).unwrap().conn;
    let (ann, bea) = (j(ANN), j(BEA));
    let mut at = s.status().unwrap().version;
    let made = [
        (ann, "from the file\nann's line\n"),
        (bea, "bea's\nfrom the file\nann's line\n"),
    ];
    for (c, t) in made {
        at = s.write_bytes(c, t.as_bytes(), at).unwrap().version;
    }
    s.name_version(ann, at, "ann's name").unwrap();
    s.flush(ann).unwrap();
    drop(s);
    let (s, _) = f
        .mgr
        .promote_blob_file(Arc::new(MD), &key(N), &p, &f.ws)
        .unwrap();
    let id = f.id(N);
    let all = f.store.version_infos(id).unwrap();
    let last = all.last().unwrap().id;
    let file = all[0].authors[0].clone();
    let want = runs(&[(6, BEA), (14, &file), (11, ANN)]);
    assert_eq!(f.wrote(N, last), Some(want), "row: promoted: each line");
    let namer = |v| f.store.version_namer(id, v).unwrap();
    assert_eq!(
        namer(last).as_deref(),
        Some(ANN),
        "row: promoted: the namer"
    );
    let own = join(&s, "own");
    s.flush(own).unwrap();
    drop(s);

    let to = Arc::new(AnyFile);
    let (s, _) = f
        .mgr
        .demote_text_file(Arc::new(MD), to, &key(N), &p, &f.ws)
        .unwrap();
    let named: Vec<VersionId> = {
        let v = f.store.blob_versions(id).unwrap();
        let v = v.into_iter().filter(|(_, v)| v.name.is_some());
        v.map(|(vid, _)| vid).collect()
    };
    assert_eq!(named.len(), 1, "control: demoted: one name");
    let namer = f.store.blob_namer(id, named[0]).unwrap();
    assert_eq!(namer.as_deref(), Some(ANN), "row: demoted: the namer");
    let own = s.join(person("own"), Stay::Held).unwrap().conn;
    let out = s.erase_participant(own, ANN, "user-1").unwrap();
    assert_eq!(out.counts.version_names, 1, "row: demoted: the name goes");
}

/// An engine switch gives every writer a new id, and the versions keep who wrote them: the older
/// ones, the one the switch cuts, and the next. Back to the old engine, the same.
#[cfg(feature = "native")]
#[test]
fn an_engine_switch_keeps_who_wrote_each_version() {
    const N: &str = "d.md";
    let f = Fx::new("switch");
    let s = f.text(N, false, "from the file\n");
    let (ann, bea) = (join(&s, ANN), join(&s, BEA));
    edit(&s, ann, 0, 0, "ann\n");
    let one = s.name_version(ann, "one", None).unwrap();
    edit(&s, bea, 4, 4, "bea\n");
    s.flush(ann).unwrap();
    for c in [ann, bea] {
        s.leave(c).unwrap();
    }
    drop(s);
    f.mgr.close(&key(N), "row").unwrap();
    let opts = SwitchOptions::default();
    let done = f.mgr.switch_to_native(Arc::new(MD), &key(N), "own", &opts);
    let cut = done.unwrap().version;
    let older = runs(&[(4, ANN), (14, IMPORT_PID)]);
    let both = runs(&[(4, ANN), (4, BEA), (14, IMPORT_PID)]);
    let is = |v, want: &Runs, what: &str| {
        assert_eq!(f.wrote(N, v).as_ref(), Some(want), "row: switch: {what}");
    };
    is(one, &older, "an older version");
    is(cut, &both, "the version it cut");
    let s = f.mgr.open(Arc::new(MD), &key(N), None).unwrap();
    let ann = join(&s, ANN);
    let next = s.name_version(ann, "next", None).unwrap();
    is(next, &both, "the next version");
    assert_eq!(
        f.store.names_of_nobody(f.id(N)).unwrap(),
        0,
        "row: switch: the kit's name isn't somebody's"
    );
}

/// The two stores `tools/n1/n1.sh node-version-authors` gives the previous release: this one with
/// the history details on, which it must refuse at open by the bit, its bytes unchanged...
const N1_ON: &str = "version-authors";
/// ...and this one with them off, which it must purge and rewrite as a store of its own.
const N1_OFF: &str = "version-authors-off";

/// The store of `tools/n1/n1.sh node-version-authors` in the folder `sub`, opened with the
/// history details as `details` says.
fn n1_store(sub: &str, details: bool) -> (Arc<DocStore>, SessionManager) {
    let dir = PathBuf::from(std::env::var("K2MB_N1_OUT").expect("K2MB_N1_OUT"));
    let dir = dir.join(sub);
    fs::create_dir_all(&dir).unwrap();
    let settings = crate::store::StoreSettings::DEFAULT.with_history_details(details);
    let path = dir.join("docs.redb");
    let store = Arc::new(DocStore::open_with(path, settings).unwrap());
    let blobs = BlobStore::open(
        store.clone(),
        dir.join("blobs"),
        BlobConfig::default(),
        Arc::new(|| 1_800_000_000_000),
    )
    .unwrap();
    let at = Arc::new(AtomicU64::new(1_800_000_000_000));
    let mgr = SessionManager::new(store.clone(), Arc::new(H(at)), Config::default());
    (store, mgr.with_blob_store(Arc::new(blobs)))
}

/// What this build writes for the previous release (`tools/n1/consumer-version-authors`): the same
/// docs in both stores, one with the history details (and so the bit), one without.
#[test]
#[ignore = "run by tools/n1/n1.sh"]
fn n1_version_authors_producer() {
    use crate::store::FEATURE_HISTORY_DETAILS;
    for (sub, details) in [(N1_ON, true), (N1_OFF, false)] {
        let (store, mgr) = n1_store(sub, details);
        let s = mgr.open(Arc::new(MD), &key("a.md"), Some(b"")).unwrap();
        let (ann, bea) = (join(&s, ANN), join(&s, BEA));
        edit(&s, ann, 0, 0, "ann\n");
        edit(&s, bea, 4, 4, "bea\n");
        s.name_version(ann, "ann's name", None).unwrap();
        edit(&s, ann, 8, 8, "ann again\n");
        s.name_version(ann, "ann's other name", None).unwrap();
        edit(&s, bea, 0, 0, "bea's\n");
        // one with no name, the newest: the restore's own
        let all = store.version_infos(store.find(&key("a.md")).unwrap().unwrap());
        s.restore(ann, all.unwrap().last().unwrap().id).unwrap();
        let blob = mgr.open_blob(Arc::new(AnyFile), &key("b.bin"), Some(&mut &b"one"[..]));
        let blob = blob.unwrap();
        let c = blob.join(person(ANN), Stay::Held).unwrap().conn;
        let at = blob.status().unwrap().version;
        blob.name_version(c, at, "ann's file").unwrap();
        let word = store.required_features().unwrap();
        let bit = word & FEATURE_HISTORY_DETAILS != 0;
        assert_eq!(bit, details, "n1_version_authors_producer: {sub}: the bit");
        drop((s, blob));
        mgr.release().unwrap();
        println!("N-1 VERSION AUTHORS producer: {sub}: the bit {bit}");
    }
}

/// What the previous release left. The store with the history details, which it refused at open:
/// as this build wrote it (each row beside its own version, both names she gave hers, kept with
/// the store opened off: the bit keeps them), and this build's removal there. The store without
/// them, which it purged and rewrote: no table of them and no bit, her id in no byte of it.
#[test]
#[ignore = "run by tools/n1/n1.sh"]
fn n1_version_authors_after() {
    let (store, mgr) = n1_store(N1_ON, false);
    assert!(store.keeps_history_details(), "row: on: the bit keeps them");
    let id = store.find(&key("a.md")).unwrap().unwrap();
    let all = store.version_infos(id).unwrap();
    let at = |name: &str| {
        let v = all.iter().find(|v| v.name.as_deref() == Some(name));
        v.unwrap_or_else(|| panic!("control: the version {name:?}"))
            .id
    };
    let (one, two) = (at("ann's name"), at("ann's other name"));
    let wrote = |v| {
        let a = store.version_authors(id, v).unwrap();
        a.map(|a| {
            let runs = a.runs().remove(0);
            let run = |(n, p): (u64, Option<&str>)| (n, p.unwrap_or("").to_owned());
            runs.into_iter().map(run).collect::<Runs>()
        })
    };
    let both = |ann: &str| runs(&[(4, ann), (4, BEA), (10, ann)]);
    assert_eq!(wrote(one), Some(runs(&[(4, ANN), (4, BEA)])), "row: one");
    assert_eq!(wrote(two), Some(both(ANN)), "row: two");
    let namer = |v| store.version_namer(id, v).unwrap();
    assert_eq!(namer(one).as_deref(), Some(ANN), "row: she named it");
    assert_eq!(namer(two).as_deref(), Some(ANN), "row: and this one");

    let s = mgr.open(Arc::new(MD), &key("a.md"), None).unwrap();
    let own = join(&s, "own");
    let out = remove(&s, own, ANN, "user-1");
    assert_eq!(wrote(two), Some(both("user-1")), "row: removed");
    let name = |v| store.version(id, v).unwrap().name;
    assert_eq!((name(one), name(two)), (None, None), "row: her names went");
    assert_eq!(out.counts.version_names, 2, "row: both counted");
    let blob = mgr
        .open_blob(Arc::new(AnyFile), &key("b.bin"), None)
        .unwrap();
    let c = blob.join(person("own"), Stay::Held).unwrap().conn;
    let out = blob.erase_participant(c, ANN, "user-1").unwrap();
    assert_eq!(out.counts.version_names, 1, "row: any file: the name went");
    let b = store.file_bytes_for_tests().unwrap();
    let named = b.windows(ANN.len()).any(|w| w == ANN.as_bytes());
    assert!(!named, "row: her id is in no byte of the store's file");
    println!(
        "N-1 VERSION AUTHORS this build: {} versions read",
        all.len()
    );
    drop((s, blob));
    mgr.release().unwrap();

    let (store, mgr) = n1_store(N1_OFF, false);
    assert!(!store.keeps_history_details(), "row: off: no bit");
    let none: [&str; 0] = [];
    let tables = store.history_detail_tables_for_tests();
    assert_eq!(tables, none, "row: off: no table of them");
    let id = store.find(&key("a.md")).unwrap().unwrap();
    let all = store.version_infos(id).unwrap();
    let cut = all.iter().filter(|v| v.reason != VersionReason::Import);
    let told = cut.filter(|v| store.version_authors(id, v.id).unwrap().is_some());
    assert_eq!(told.count(), 0, "row: off: no version says who wrote it");
    let s = mgr.open(Arc::new(MD), &key("a.md"), None).unwrap();
    let own = join(&s, "own");
    let text = s.read(own).unwrap().text_by_root[0].1.to_string();
    let b = store.file_bytes_for_tests().unwrap();
    let named = b.windows(ANN.len()).any(|w| w == ANN.as_bytes());
    assert!(!named, "row: off: her id is in no byte of the file");
    println!(
        "N-1 VERSION AUTHORS this build (off): {} versions read, the text {text:?}",
        all.len()
    );
    drop(s);
    mgr.release().unwrap();
}

/// What it costs, measured, not judged: the row's size and the cut's time, with the authors and
/// without, on 1 MB (prints `VERSION-AUTHORS`). The measures part runs its two smallest points once
/// (`MEASURE_SMALL`), its figures not judged.
#[test]
#[ignore = "a measurement, its figures never judged: run by name; the measures part once, small: tools/tests/full.sh"]
fn what_the_authors_of_a_version_cost() {
    const N: &str = "d.md";
    let points = [1usize, 100, 1_000, 10_000];
    let points = &points[..if crate::differential::small() { 2 } else { 4 }];
    for &native in engines() {
        for &hands in points {
            let f = Fx::new("cost");
            let s = f.text(N, native, "");
            let people: Vec<ConnId> = [ANN, BEA, "cy"].iter().map(|p| join(&s, p)).collect();
            let part = format!("{}\n", "word ".repeat((1 << 20) / hands / 5));
            for k in 0..hands {
                edit(&s, people[k % 3], 0, 0, &part);
            }
            let t = std::time::Instant::now();
            let v = s.name_version(people[0], "x", None).unwrap();
            let cold = t.elapsed();
            let text = s.read(people[0]).unwrap().text_by_root[0].1.len();
            let row = f.store.version_author_row_for_tests(f.id(N), v);
            let mut warm = Vec::new();
            for _ in 0..5 {
                let t = std::time::Instant::now();
                s.name_version(people[0], "x", None).unwrap();
                warm.push(t.elapsed());
            }
            warm.sort();
            let bare = {
                let v = f.store.version(f.id(N), v).unwrap();
                let t = std::time::Instant::now();
                f.store.put_version(f.id(N), &v).unwrap();
                t.elapsed()
            };
            println!(
                "VERSION-AUTHORS native={native} text {text} hands {hands}: row {row} bytes, cut {cold:?} \
                 then {:?}, the version alone in the store {bare:?}",
                warm[2]
            );
        }
    }
}
