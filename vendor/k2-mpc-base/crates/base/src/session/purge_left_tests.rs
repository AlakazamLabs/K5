//! What a purge leaves beside a doc's content: the claims' notes, the names given to versions, the
//! exact files kept beside versions and the file type's settings in each version. What people see
//! in the doc now stays; what is there only because it once was goes.
//!
//! - A claim's note (memory only): a purge of the whole history takes every note, one by text the
//!   notes that hold it, a person's removal the notes of their claims and of the agents acting for
//!   them. The claims stay. Seen in the claims list, the roster, a new subscriber's snapshot and the
//!   events an earlier subscriber is sent after the purge.
//! - A purge of the whole history takes every name given to a version, the kit's own for the
//!   original aside, and the names a doc promoted from tier 0 kept for its any-file versions. The
//!   versions' entries stay.
//! - A version's exact file (a pack that keeps the file's own bytes, plain or packed so no text can
//!   be seen in it): gone with the whole history, and at a person's removal for every version with a
//!   part of theirs; counted ([`crate::store::PurgeCounts::files_gone`]).
//! - A version the purge left holding nothing keeps no settings of its file type
//!   ([`crate::store::Version::codec`]).
//!
//! Plants (`MPC_BETA_PLANT`): `claim-notes-kept`, `history-keeps-names`, `version-files-kept` and
//! `emptied-versions-keep-settings`, each caught by its rows here.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use super::*;
use crate::blob::{BlobConfig, BlobStore};
use crate::doc::{Edit, Neutral};
use crate::elem::{MapOp, Value};
use crate::schema::{Kind, Schema};
use crate::store::{DocKey, DocStore, ORIGINAL_NAME};

const MD: TextFilePack = TextFilePack::new("markdown", 16 << 20);
const ROOT: &str = TextFilePack::ROOT;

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

fn who(pid: &str, kind: ParticipantKind) -> Participant {
    Participant::new(pid, pid, "#123456", kind, "tab")
}

/// A fresh folder of the test's own, removed when it goes.
fn folder(tag: &str) -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    let n = N.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("k2mb-left-{tag}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("ws")).unwrap();
    std::fs::canonicalize(dir).unwrap()
}

/// A text doc made from a file holding `file`, with its owner in it.
struct Fx {
    dir: PathBuf,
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
    fn new(tag: &str, native: bool, file: &str) -> Self {
        let dir = folder(&format!("{tag}-{native}"));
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
        let mgr = SessionManager::new(store.clone(), Arc::new(H(now)), config);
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
        let c = s.join(who("own", ParticipantKind::Person), Stay::Held);
        let c = c.unwrap().conn;
        Fx {
            dir,
            store,
            mgr,
            s,
            c,
        }
    }

    fn join(&self, p: Participant) -> ConnId {
        self.s.join(p, Stay::Held).unwrap().conn
    }

    fn versions(&self) -> Vec<VersionInfo> {
        self.s.versions(self.c).unwrap()
    }

    /// Whether the store's file holds `what`.
    fn stored(&self, what: &str) -> bool {
        !self.store.scan_for(&[what.as_bytes()]).unwrap().is_empty()
    }
}

// ---------- claims' notes ----------

const OWN_NOTE: &str = "own holds qnoteownkq here";
const ANN_WORD: &str = "qnoteannkq";
const ANN_NOTE: &str = "ann holds qnoteannkq here";
const BOT_NOTE: &str = "bot holds qnotebotkq here";

/// Three claims with notes: the owner's, ann's and an agent's acting for ann; a roster subscriber
/// from before they were taken. `how` purges (`history`, `text`: ann's word, `person`: ann), then
/// the notes the scope takes are in none of: the claims list, the roster, a new subscriber's
/// snapshot, the events the earlier subscriber is sent after the purge. The other notes stay, and
/// so does every claim of a participant still in the doc.
fn claim_notes_row(how: &str) {
    for &native in engines() {
        let what = format!("row: {how}, native={native}");
        let f = Fx::new(&format!("notes-{how}"), native, "one\ntwo\nthree\nfour\n");
        let own = f.c;
        let early = f.s.subscribe_roster(own).unwrap();
        let ann = f.join(who("ann", ParticipantKind::Person));
        let bot = f.join(who("bot", ParticipantKind::Agent).on_behalf_of("ann"));
        let line = |n| LineRange {
            root: ROOT.into(),
            first: n,
            last: n,
        };
        let mut ids = Vec::new();
        for (c, n, note) in [(own, 1, OWN_NOTE), (ann, 2, ANN_NOTE), (bot, 3, BOT_NOTE)] {
            let taken = f.s.claim(c, line(n), None, Some(note.into()), true);
            ids.push(taken.expect("control: the claim").id);
        }
        let all = [OWN_NOTE, ANN_NOTE, BOT_NOTE];
        let (scope, gone, kept): (PurgeScope, &[&str], &[&str]) = match how {
            "history" => (PurgeScope::History, &all, &[]),
            "text" => (
                PurgeScope::Text(ANN_WORD.into()),
                &[ANN_NOTE],
                &[OWN_NOTE, BOT_NOTE],
            ),
            _ => (
                PurgeScope::Participant {
                    pid: "ann".into(),
                    pseudonym: "someone".into(),
                },
                &[ANN_NOTE, BOT_NOTE],
                &[OWN_NOTE],
            ),
        };
        // every claim of a participant still in the doc: ann's go with her
        let stay = match how {
            "person" => vec![ids[0], ids[2]],
            _ => ids.clone(),
        };
        let listed = format!("{:?}", f.s.claims(own).unwrap());
        for n in all {
            assert!(listed.contains(n), "control: {n:?} in the claims list");
        }
        // what the earlier subscriber was sent before the purge was its to see
        let _: Vec<RosterEvent> = early.try_iter().collect();
        f.s.purge(own, PurgeRequest::new(scope)).unwrap();
        let claims = f.s.claims(own).unwrap();
        let listed = format!("{claims:?}");
        let roster = format!("{:?}", f.s.roster(own).unwrap());
        let fresh = f.s.subscribe_roster(own).unwrap();
        let fresh = format!("{:?}", fresh.try_iter().collect::<Vec<_>>());
        let later = format!("{:?}", early.try_iter().collect::<Vec<_>>());
        for n in gone {
            assert!(!listed.contains(n), "{what}: the claims list holds {n:?}");
            assert!(!roster.contains(n), "{what}: the roster holds {n:?}");
            assert!(!fresh.contains(n), "{what}: a new subscriber is sent {n:?}");
            assert!(
                !later.contains(n),
                "{what}: a subscriber from before is sent {n:?} after the purge"
            );
        }
        for n in kept {
            assert!(listed.contains(n), "{what}: {n:?} stays");
        }
        for id in stay {
            let there = claims.iter().any(|c| c.id == id);
            assert!(there, "{what}: claim {id:?} stays: {listed}");
        }
    }
}

#[test]
fn a_history_purge_takes_every_claims_note() {
    claim_notes_row("history");
}

#[test]
fn a_purge_by_text_takes_the_claims_notes_that_hold_it() {
    claim_notes_row("text");
}

#[test]
fn a_persons_removal_takes_the_claims_notes_they_wrote() {
    claim_notes_row("person");
}

// ---------- names given to versions ----------

const OWN_NAME: &str = "qnamegivenbyown";
const BOT_NAME: &str = "qnamegivenbybot";

/// A person and an agent name versions; a purge of the whole history takes both names, keeps the
/// kit's own for the original, and every version's entry (id, position, time). Neither name is in
/// the log or in the store's file after.
#[test]
fn a_history_purge_takes_every_name_given_to_a_version() {
    for &native in engines() {
        let what = format!("row: native={native}");
        let f = Fx::new("names", native, "first line\n");
        let bot = f.join(who("bot", ParticipantKind::Agent));
        f.s.replace_text(f.c, ROOT, "first line\nsecond\n").unwrap();
        f.s.name_version(f.c, OWN_NAME, None).unwrap();
        f.s.replace_text(f.c, ROOT, "first line\nsecond\nthird\n")
            .unwrap();
        f.s.name_version(bot, BOT_NAME, None).unwrap();
        let before = f.versions();
        let first = before.iter().find(|v| v.original).expect("control: one");
        assert!(first.kit_name, "control: the kit's name on the original");
        let named = before.iter().filter(|v| v.name.is_some()).count();
        assert_eq!(named, 3, "control: the kit's name and two given");
        assert!(f.stored(OWN_NAME), "control: in the store's file");
        let counts = f.s.purge(f.c, PurgeRequest::new(PurgeScope::History));
        let counts = counts.unwrap().counts;
        let after = f.versions();
        let entry = |v: &VersionInfo| (v.id, v.seq, v.at_ms);
        assert_eq!(
            after.iter().map(entry).collect::<Vec<_>>(),
            before.iter().map(entry).collect::<Vec<_>>(),
            "{what}: every version's entry stays"
        );
        let names: Vec<_> = after.iter().filter_map(|v| v.name.clone()).collect();
        assert_eq!(
            names,
            vec![ORIGINAL_NAME.to_owned()],
            "{what}: only the kit's name for the original stays"
        );
        assert!(
            after.iter().any(|v| v.id == first.id && v.kit_name),
            "{what}: the original under the kit's name"
        );
        assert_eq!(counts.version_names, 2, "{what}: both names counted");
        let log = format!("{:?}", f.s.log(f.c, &LogQuery::default()).unwrap());
        for n in [OWN_NAME, BOT_NAME] {
            assert!(!log.contains(n), "{what}: the log names {n:?}");
            assert!(!f.stored(n), "{what}: the store's file holds {n:?}");
        }
    }
}

const FILE_NAME: &str = "qfilenamegivenk";
const TEXT_NAME: &str = "qtextnamegivenk";

/// A file whose first version doesn't read as text (mixed line endings) is promoted: that version
/// stays in the doc's tier-0 history under the name it was given, and the text version's name goes
/// to the live doc's version. A purge of the whole history takes both names; the entries stay.
#[test]
fn a_history_purge_takes_the_names_a_promoted_files_versions_kept() {
    let dir = folder("promoted");
    let now = Arc::new(AtomicU64::new(1_000_000));
    let store = Arc::new(DocStore::open(dir.join("docs.redb")).unwrap());
    let clock = now.clone();
    let blobs = BlobStore::open(
        store.clone(),
        dir.join("blobs"),
        BlobConfig::default(),
        Arc::new(move || clock.load(Ordering::SeqCst)),
    );
    let config = Config {
        edit_rate_per_s: 1_000_000,
        edit_burst: 1_000_000,
        ..Config::default()
    };
    let mgr = SessionManager::new(store.clone(), Arc::new(H(now.clone())), config)
        .with_blob_store(Arc::new(blobs.unwrap()));
    let key = DocKey {
        space: "ws".into(),
        path: "c.md".into(),
    };
    let first: &[u8] = b"pw line\r\nx\n";
    let b = mgr.open_blob(Arc::new(AnyFile), &key, Some(&mut &first[..]));
    let b = b.unwrap();
    let a = b.join(who("alice", ParticipantKind::Person), Stay::Held);
    let a = a.unwrap().conn;
    b.name_version(a, 1, FILE_NAME).unwrap();
    now.fetch_add(1_000, Ordering::SeqCst);
    b.write_bytes(a, b"x\n", 1).unwrap();
    b.name_version(a, 2, TEXT_NAME).unwrap();
    drop(b);
    let pack = Arc::new(TextFilePack::new("markdown", 4 << 20));
    let (s, _) = mgr.promote_blob(pack, &key).unwrap();
    let c = s.join(who("alice", ParticipantKind::Person), Stay::Held);
    let c = c.unwrap().conn;
    let kept = |s: &Session| s.tier0_log(c).unwrap();
    let before = (s.versions(c).unwrap().len(), kept(&s).len());
    let held = |n: &str| !store.scan_for(&[n.as_bytes()]).unwrap().is_empty();
    assert!(
        held(FILE_NAME) && held(TEXT_NAME),
        "control: both names kept"
    );
    assert!(
        before.1 > 0,
        "control: a version kept in the tier-0 history"
    );
    let out = s.purge(c, PurgeRequest::new(PurgeScope::History)).unwrap();
    let after = (s.versions(c).unwrap().len(), kept(&s).len());
    let log = kept(&s);
    for n in [FILE_NAME, TEXT_NAME] {
        assert!(
            !held(n),
            "row: the store's file holds {n:?}: {:?}",
            out.counts
        );
    }
    assert!(
        log.iter().all(|e| e.name.is_none()),
        "row: the tier-0 history names a version: {log:?}"
    );
    assert_eq!(after, before, "row: every entry stays");
    let n = out.counts.version_names;
    assert!(n >= 2, "row: both names counted: {n}");
    drop(s);
    let _ = mgr.release();
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------- the exact files kept beside versions ----------

const FIELDS: &str = "fields";
/// What the pack's decode gives as its settings.
const SETTINGS: &[u8] = &[7];

/// A pack that keeps the file's own bytes (a carrier): one line per field, `<key>=<value>`, and
/// lines starting `#` that it never models (`encode` drops them, `encode_from` keeps them first).
/// `packed`: every byte of the file turned, so no text can be seen in it.
struct Fields {
    packed: bool,
}

impl Fields {
    fn turn(&self, b: &[u8]) -> Vec<u8> {
        match self.packed {
            true => b.iter().map(|x| x ^ 0x5a).collect(),
            false => b.to_vec(),
        }
    }

    fn lines(c: &[(String, Neutral)]) -> String {
        let mut out = String::new();
        for (_, n) in c {
            if let Neutral::Map(m) = n {
                for (k, v) in m {
                    let v = match v {
                        Value::Str(s) => s.as_str(),
                        Value::Null => "",
                    };
                    out.push_str(&format!("{k}={v}\n"));
                }
            }
        }
        out
    }
}

impl Pack for Fields {
    fn schema(&self) -> Schema {
        Schema {
            name: "fields-carrier",
            roots: &[(FIELDS, Kind::Map)],
        }
    }
    fn decode(&self, b: &[u8]) -> std::result::Result<PackContent, Declined> {
        let text = String::from_utf8(self.turn(b)).map_err(|e| Declined {
            code: "malformed",
            message: e.to_string(),
        })?;
        let m: BTreeMap<String, Value> = text
            .lines()
            .filter(|l| !l.starts_with('#'))
            .filter_map(|l| l.split_once('='))
            .map(|(k, v)| (k.to_owned(), Value::str(v)))
            .collect();
        Ok(PackContent {
            roots: vec![(FIELDS.to_owned(), Neutral::Map(m))],
            codec: SETTINGS.to_vec(),
        })
    }
    fn encode(&self, c: &[(String, Neutral)], _: &[u8]) -> std::result::Result<Vec<u8>, PackError> {
        Ok(self.turn(Self::lines(c).as_bytes()))
    }
    fn wants_carrier(&self) -> bool {
        true
    }
    fn encode_from(
        &self,
        carrier: &[u8],
        c: &[(String, Neutral)],
        _: &[u8],
    ) -> std::result::Result<Vec<u8>, PackError> {
        let old = String::from_utf8_lossy(&self.turn(carrier)).into_owned();
        let mut out: String = old
            .lines()
            .filter(|l| l.starts_with('#'))
            .map(|l| format!("{l}\n"))
            .collect();
        out.push_str(&Self::lines(c));
        Ok(self.turn(out.as_bytes()))
    }
}

/// A doc of [`Fields`], with a blob store, its owner and an agent in it.
struct CFx {
    dir: PathBuf,
    store: Arc<DocStore>,
    mgr: SessionManager,
    s: Arc<Session>,
    own: ConnId,
    bot: ConnId,
    key: DocKey,
}

impl Drop for CFx {
    fn drop(&mut self) {
        let _ = self.mgr.release();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl CFx {
    fn new(tag: &str, packed: bool) -> Self {
        let dir = folder(&format!("{tag}-{packed}"));
        let root = dir.join("ws");
        let pack = Fields { packed };
        let file = root.join("talk.cfg");
        std::fs::write(&file, pack.turn(b"# opaque head\ntitle=A\nz=9\n")).unwrap();
        let now = Arc::new(AtomicU64::new(1_800_000_000_000));
        // the history details on: a removal takes the file of the versions with a part of theirs
        // by who wrote each (off, every version's, in doubt)
        let on = crate::store::StoreSettings::DEFAULT.with_history_details(true);
        let store = Arc::new(DocStore::open_with(dir.join("docs.redb"), on).unwrap());
        let clock = now.clone();
        let blobs = BlobStore::open(
            store.clone(),
            dir.join("blobs"),
            BlobConfig::default(),
            Arc::new(move || clock.load(Ordering::SeqCst)),
        );
        let config = Config {
            edit_rate_per_s: 1_000_000,
            edit_burst: 1_000_000,
            idle_leave_ms: u64::MAX / 4,
            ..Config::default()
        };
        let mgr = SessionManager::new(store.clone(), Arc::new(H(now)), config)
            .with_blob_store(Arc::new(blobs.unwrap()));
        let key = DocKey {
            space: "ws".into(),
            path: "talk.cfg".into(),
        };
        let s = mgr.open_file(Arc::new(pack), &key, &file, &root).unwrap();
        let own = s.join(who("own", ParticipantKind::Person), Stay::Held);
        let bot = s.join(who("bot", ParticipantKind::Agent), Stay::Held);
        CFx {
            dir,
            store,
            mgr,
            own: own.unwrap().conn,
            bot: bot.unwrap().conn,
            s,
            key,
        }
    }

    /// `c` sets `field` to `value` (at the version it read, as an agent must), and the kit writes
    /// the file.
    fn set(&self, c: ConnId, field: &str, value: &str) {
        let mut opts = EditOptions::new();
        opts.base = Some(self.s.read(c).unwrap().version);
        let set = MapOp::Set {
            key: field.into(),
            value: Value::str(value),
        };
        let edit = Edit::Map {
            root: FIELDS.into(),
            ops: vec![set],
        };
        self.s.edit_ops(c, vec![edit], &opts).unwrap();
        assert!(self.s.flush(c).unwrap().written, "control: the kit wrote");
    }

    /// The versions whose exact file the doc still gives.
    fn with_files(&self) -> Vec<u64> {
        let all = self.s.versions(self.own).unwrap();
        let has = |v: &VersionInfo| self.s.file_at(self.own, v.id).is_ok();
        all.iter().filter(|v| has(v)).map(|v| v.id).collect()
    }

    fn stored_versions(&self) -> Vec<(u64, crate::store::Version)> {
        let id = self
            .store
            .find(&self.key)
            .unwrap()
            .expect("control: the doc");
        let all = self.s.versions(self.own).unwrap();
        let read = |v: &VersionInfo| self.store.version(id, v.id).unwrap();
        all.iter().map(|v| (v.id, read(v))).collect()
    }
}

/// A purge of the whole history takes every version's exact file, and says how many.
#[test]
fn a_history_purge_takes_every_versions_file_and_counts_them() {
    for packed in [false, true] {
        let what = format!("row: packed={packed}");
        let f = CFx::new("files-history", packed);
        f.set(f.bot, "title", "qvaluefromthebotk");
        f.s.name_version(f.own, "one", None).unwrap();
        f.set(f.own, "title", "clean");
        f.s.name_version(f.own, "two", None).unwrap();
        let had = f.with_files();
        assert!(had.len() >= 2, "control: versions with their file: {had:?}");
        let out = f.s.purge(f.own, PurgeRequest::new(PurgeScope::History));
        let counts = out.unwrap().counts;
        let left = f.with_files();
        assert_eq!(left, Vec::<u64>::new(), "{what}: a version's file stays");
        assert_eq!(
            counts.version_files,
            had.len() as u64,
            "{what}: the versions whose file went, counted"
        );
        let said = format!("The exact files of {} versions are gone.", had.len());
        assert_eq!(counts.files_gone(), Some(said), "{what}: told");
    }
}

/// At a person's removal every version with a part of theirs loses its exact file, also where
/// nothing of theirs can be found in it (a short value, a packed file); a version without a part of
/// theirs keeps its own.
#[test]
fn a_persons_removal_takes_the_file_of_every_version_with_a_part_of_theirs() {
    for packed in [false, true] {
        let what = format!("row: packed={packed}");
        let f = CFx::new("files-person", packed);
        f.set(f.bot, "title", "Bo1");
        let theirs = f.s.name_version(f.own, "theirs", None).unwrap();
        f.set(f.own, "title", "clean");
        let clean = f.s.name_version(f.own, "clean", None).unwrap();
        let had = f.with_files();
        assert!(
            had.contains(&theirs) && had.contains(&clean),
            "control: both versions have their file: {had:?}"
        );
        let scope = PurgeScope::Participant {
            pid: "bot".into(),
            pseudonym: "someone".into(),
        };
        let counts = f.s.purge(f.own, PurgeRequest::new(scope)).unwrap().counts;
        let left = f.with_files();
        assert!(
            !left.contains(&theirs),
            "{what}: the version with a part of theirs keeps its file: {left:?}"
        );
        assert!(
            left.contains(&clean),
            "{what}: a version without a part of theirs keeps its file: {left:?}"
        );
        let went = had.iter().filter(|v| !left.contains(v)).count() as u64;
        assert_eq!(counts.version_files, went, "{what}: counted");
        let said = match went {
            1 => "The exact file of 1 version is gone.".to_owned(),
            n => format!("The exact files of {n} versions are gone."),
        };
        assert_eq!(counts.files_gone(), Some(said), "{what}: told");
    }
}

/// What the owner is told, word for word; nothing when no file went.
#[test]
fn files_gone_says_how_many() {
    let mut c = crate::store::PurgeCounts::default();
    assert_eq!(c.files_gone(), None);
    c.version_files = 1;
    let one = c.files_gone();
    assert_eq!(one.as_deref(), Some("The exact file of 1 version is gone."));
    c.version_files = 3;
    let three = c.files_gone();
    assert_eq!(
        three.as_deref(),
        Some("The exact files of 3 versions are gone.")
    );
}

// ---------- the file type's settings in each version ----------

/// After a purge of the whole history every version holds nothing, and none keeps the settings of
/// its file type.
#[test]
fn a_history_purge_leaves_no_settings_in_an_emptied_version() {
    let f = CFx::new("settings", false);
    f.set(f.bot, "title", "qvaluefromthebotk");
    f.s.name_version(f.own, "one", None).unwrap();
    f.set(f.own, "title", "clean");
    let before = f.stored_versions();
    let coded = before.iter().filter(|(_, v)| v.codec.is_some()).count();
    assert!(coded > 0, "control: versions keep the settings: {before:?}");
    f.s.purge(f.own, PurgeRequest::new(PurgeScope::History))
        .unwrap();
    for (id, v) in f.stored_versions() {
        let empty = v.content.iter().all(|(_, n)| match n {
            Neutral::Map(m) => m.values().all(|x| x.as_str().unwrap_or("").is_empty()),
            Neutral::List(l) => l.iter().all(|(_, x)| x.as_str().unwrap_or("").is_empty()),
            Neutral::Text(t) => t.is_empty(),
        });
        assert!(empty, "control: version {id} holds nothing: {v:?}");
        assert_eq!(v.codec, None, "row: version {id} keeps its settings");
    }
}
