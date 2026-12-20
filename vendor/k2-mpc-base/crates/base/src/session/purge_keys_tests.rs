//! Words that are keys (`docs/SESSIONS.md`, "Session::purge"): after a purge of the whole history,
//! a field the live doc has no more leaves no trace of its name or its value anywhere in the store
//! (the engine's state, the versions, the change records and the element rows); a field still live
//! stays. The standard engine only: a structured doc runs on it alone.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use super::*;
use crate::doc::{Edit, Neutral};
use crate::elem::{MapOp, Value};
use crate::schema::{Kind, Schema};
use crate::store::{DocKey, DocStore, Seq};

/// A field that goes (its name and its value), and one that stays.
const GONE_KEY: &str = "qfieldgonemarkq";
const GONE_VALUE: &str = "qvaluegonemarkq";
const KEPT_KEY: &str = "qfieldkeptmarkq";
const KEPT_VALUE: &str = "qvaluekeptmarkq";
/// A value overwritten while its key stays (its row compares the store with a twin's).
const OVERWRITTEN: &str = "zq7xk2vbm9pw4jhc";

const PROPS: Schema = Schema {
    name: "props",
    roots: &[
        ("items", Kind::MovableList),
        ("props", Kind::Map),
        ("notes", Kind::Text),
    ],
};

/// One line per value of `props`: `<key>=<value>`; and each line of `notes`: `> <line>`.
struct Props;

impl Pack for Props {
    fn schema(&self) -> Schema {
        PROPS
    }
    fn decode(&self, b: &[u8]) -> std::result::Result<PackContent, Declined> {
        let all = String::from_utf8_lossy(b);
        let notes: String = all
            .lines()
            .filter_map(|l| l.strip_prefix("> "))
            .map(|l| format!("{l}\n"))
            .collect();
        let props: BTreeMap<String, Value> = all
            .lines()
            .filter_map(|l| l.split_once('='))
            .map(|(k, v)| (k.to_owned(), Value::Str(v.to_owned())))
            .collect();
        Ok(PackContent {
            roots: vec![
                ("items".to_owned(), Neutral::List(Vec::new())),
                ("props".to_owned(), Neutral::Map(props)),
                ("notes".to_owned(), Neutral::Text(notes)),
            ],
            codec: Vec::new(),
        })
    }
    fn encode(
        &self,
        content: &[(String, Neutral)],
        _: &[u8],
    ) -> std::result::Result<Vec<u8>, PackError> {
        let mut out = String::new();
        for (root, n) in content {
            if let (true, Neutral::Text(t)) = (root == "notes", n) {
                for l in t.lines() {
                    out.push_str(&format!("> {l}\n"));
                }
            }
            if let (true, Neutral::Map(m)) = (root == "props", n) {
                for (k, v) in m {
                    if let Value::Str(s) = v {
                        out.push_str(&format!("{k}={s}\n"));
                    }
                }
            }
        }
        Ok(out.into_bytes())
    }
}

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
    fn new(tag: &str) -> Self {
        static N: AtomicU64 = AtomicU64::new(0);
        let n = N.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("k2mb-keys-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("ws")).unwrap();
        let dir = std::fs::canonicalize(dir).unwrap();
        let root = dir.join("ws");
        std::fs::write(root.join("d.props"), "title=hello\n").unwrap();
        let store = Arc::new(DocStore::open(dir.join("docs.redb")).unwrap());
        let now = Arc::new(AtomicU64::new(1_800_000_000_000));
        let config = Config {
            edit_rate_per_s: 1_000_000,
            edit_burst: 1_000_000,
            idle_leave_ms: u64::MAX / 4,
            ..Config::default()
        };
        let mgr = SessionManager::new(store.clone(), Arc::new(H(now)), config);
        let key = DocKey {
            space: "ws".into(),
            path: "d.props".into(),
        };
        let s = mgr
            .open_file_with(
                Arc::new(Props),
                &key,
                &root.join("d.props"),
                &root,
                &OpenOptions::new(),
            )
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

    fn map(&self, c: ConnId, ops: Vec<MapOp>) {
        let e = Edit::Map {
            root: "props".into(),
            ops,
        };
        self.s.edit_ops(c, vec![e], &EditOptions::new()).unwrap();
        self.s.flush(c).unwrap();
    }

    fn set(&self, c: ConnId, key: &str, value: &str) {
        self.map(
            c,
            vec![MapOp::Set {
                key: key.into(),
                value: Value::Str(value.into()),
            }],
        );
    }

    /// `c` inserts `text` at byte `at` of `notes`.
    fn note(&self, c: ConnId, at: usize, text: &str) {
        let e = Edit::Text {
            root: "notes".into(),
            hunks: vec![crate::text::diff::Hunk {
                start: at,
                end: at,
                insert: text.into(),
            }],
        };
        self.s.edit_ops(c, vec![e], &EditOptions::new()).unwrap();
        self.s.flush(c).unwrap();
    }

    /// Who blame names for each line of `notes`, and the change.
    fn note_blame(&self) -> Vec<(String, String, Option<Seq>)> {
        let b = self.s.blame(self.own, "notes", None).unwrap();
        b.lines
            .into_iter()
            .map(|l| (l.text, l.author, l.change))
            .collect()
    }

    fn delete(&self, c: ConnId, key: &str) {
        self.map(c, vec![MapOp::Delete { key: key.into() }]);
    }

    /// `ed` writes both fields, a version keeps them, then the owner deletes the one that goes.
    fn with_a_field_deleted(tag: &str) -> Self {
        let f = Self::new(tag);
        f.set(f.ed, GONE_KEY, GONE_VALUE);
        f.set(f.ed, KEPT_KEY, KEPT_VALUE);
        f.s.name_version(f.own, "both fields", None).unwrap();
        f.delete(f.own, GONE_KEY);
        f
    }

    /// The 8-byte windows of `value` in the store file as it is now.
    fn windows_of(&self, value: &str) -> BTreeSet<Vec<u8>> {
        let file = self.store.file_bytes_for_tests().unwrap();
        let mut out = BTreeSet::new();
        for w in value.as_bytes().windows(8) {
            if file.windows(8).any(|x| x == w) {
                out.insert(w.to_vec());
            }
        }
        out
    }

    /// The store file's byte scan for each mark: how many findings.
    fn found(&self, marks: &[&str]) -> Vec<(String, usize)> {
        marks
            .iter()
            .map(|m| {
                let n = self.store.scan_for(&[m.as_bytes()]).unwrap().len();
                ((*m).to_owned(), n)
            })
            .collect()
    }

    /// Each place of the store that still names `mark`: the versions, the change records and the
    /// element rows, by name.
    fn places(&self, mark: &str) -> Vec<String> {
        let id = self.store.find(&self.s.key().unwrap()).unwrap().unwrap();
        let mut out = Vec::new();
        for v in self.store.version_infos(id).unwrap() {
            let c = self.store.version(id, v.id).unwrap();
            if format!("{:?} {:?}", c.content, v.redacted).contains(mark) {
                out.push(format!("version {}", v.id));
            }
        }
        for (seq, rec) in self.store.revert_records(id).unwrap() {
            if format!("{:?}", rec.elems).contains(mark) {
                out.push(format!("the record of change {seq}"));
            }
        }
        for ((root, key, facet), _) in self.store.elem_writes(id).unwrap() {
            if key.contains(mark) {
                out.push(format!("the element row {root}/{key} {facet:?}"));
            }
        }
        out
    }
}

/// The whole history goes: the deleted field's name and value are nowhere in the store file, in no
/// version, record or element row; the field still live stays, in the doc and in the file.
#[test]
fn a_deleted_fields_name_goes_with_the_whole_history() {
    let f = Fx::with_a_field_deleted("gone");
    let before = f.found(&[GONE_KEY]);
    assert!(
        before[0].1 > 0,
        "control: the store names the field: {before:?}"
    );
    let out =
        f.s.purge(f.own, PurgeRequest::new(PurgeScope::History))
            .unwrap();
    assert_eq!(
        out.reloads(),
        Some(PurgeOutcome::RELOADS),
        "row: the answer says everyone with it open reloads it ({:?})",
        out.counts
    );
    let state = f.s.engine_state_for_tests().unwrap();
    assert!(
        !String::from_utf8_lossy(&state).contains(GONE_KEY),
        "row: the engine's state holds no deleted key's name"
    );
    let places = f.places(GONE_KEY);
    assert!(
        places.is_empty(),
        "row: no version, record or element row names the field: {places:?}"
    );
    let found = f.found(&[GONE_KEY, GONE_VALUE]);
    assert!(
        found.iter().all(|(_, n)| *n == 0),
        "row: the store file's byte scan finds neither its name nor its value: {found:?}"
    );
    let kept = f.found(&[KEPT_KEY, KEPT_VALUE]);
    assert!(
        kept.iter().all(|(_, n)| *n > 0),
        "row: the field still live stays: {kept:?}"
    );
    let live = f.s.keyed_state_for_tests().unwrap();
    assert!(
        format!("{live:?}").contains(KEPT_VALUE) && !format!("{live:?}").contains(GONE_KEY),
        "row: the live doc is as it was: {live:?}"
    );
}

/// Nothing deleted is in the engine's state (a field's value only overwritten): the whole history
/// goes as for any purge, with no rebuild and no line about reloading.
#[test]
fn a_doc_with_no_deleted_key_is_not_rebuilt() {
    let f = Fx::new("none");
    f.set(f.ed, GONE_KEY, GONE_VALUE);
    f.set(f.ed, KEPT_KEY, KEPT_VALUE);
    f.set(f.own, GONE_KEY, "another value");
    let rx = f.s.subscribe(f.ed).unwrap();
    let out =
        f.s.purge(f.own, PurgeRequest::new(PurgeScope::History))
            .unwrap();
    assert_eq!(
        (out.reloads(), out.counts.rebuilt),
        (None, false),
        "row: no reload line when nothing deleted is in the state"
    );
    assert!(
        matches!(rx.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)),
        "row: the subscription goes on"
    );
    let state = f.s.engine_state_for_tests().unwrap();
    assert!(
        !String::from_utf8_lossy(&state).contains(GONE_VALUE),
        "row: the engine's state holds no overwritten value"
    );
    let places = f.places(GONE_VALUE);
    assert!(places.is_empty(), "row: no place names it: {places:?}");
}

/// An overwritten value (its key still live) after a purge of the whole history: nowhere in the
/// store file. The scan takes any 8-byte window of the value, and a window can also be part of a
/// name the store keeps (a key, a table's name), so the row counts only the windows that are in
/// this store's file and not in a twin's: the same steps with another value of the same length.
/// Before the purge the value's own windows are there (a control).
#[test]
fn an_overwritten_value_is_gone_from_the_store_file() {
    const TWIN: &str = "mmmmmmmmmmmmmmmm";
    assert_eq!(
        TWIN.len(),
        OVERWRITTEN.len(),
        "control: the twin's value is as long"
    );
    let run = |tag: &str, value: &str, purge: bool| -> BTreeSet<Vec<u8>> {
        let f = Fx::new(tag);
        f.set(f.ed, GONE_KEY, value);
        f.set(f.own, GONE_KEY, "another value");
        if purge {
            f.s.purge(f.own, PurgeRequest::new(PurgeScope::History))
                .unwrap();
        }
        f.windows_of(OVERWRITTEN)
    };
    let twin = run("over-twin", TWIN, true);
    let before: Vec<_> = run("over-before", OVERWRITTEN, false)
        .difference(&twin)
        .cloned()
        .collect();
    assert!(
        !before.is_empty(),
        "control: the value's own windows are in the file before the purge"
    );
    let left: Vec<String> = run("over", OVERWRITTEN, true)
        .difference(&twin)
        .map(|w| String::from_utf8_lossy(w).into_owned())
        .collect();
    assert!(
        left.is_empty(),
        "row: the overwritten value is gone from the store file: {left:?}"
    );
}

/// After a rebuild, a tab that was open is told to load the doc anew (its subscription ends), and
/// one that comes back with what it had before reaches nothing: its version is past
/// (`MPC-E112`), and its old engine state, sent as a client's update, is refused. Nothing of it
/// reaches the store.
#[test]
fn a_tab_from_before_the_rebuild_loads_the_doc_anew() {
    let f = Fx::new("tab");
    f.set(f.ed, GONE_KEY, GONE_VALUE);
    f.set(f.ed, KEPT_KEY, KEPT_VALUE);
    let seen = f.s.read(f.ed).unwrap().version;
    let old = f.s.engine_state_for_tests().unwrap();
    let rx = f.s.subscribe(f.ed).unwrap();
    f.delete(f.own, GONE_KEY);
    let out =
        f.s.purge(f.own, PurgeRequest::new(PurgeScope::History))
            .unwrap();
    assert_eq!(
        out.reloads(),
        Some(PurgeOutcome::RELOADS),
        "row: the answer says everyone with it open reloads it"
    );
    let queued = rx.try_iter().count();
    assert!(
        matches!(
            rx.try_recv(),
            Err(std::sync::mpsc::TryRecvError::Disconnected)
        ),
        "row: the open tab's subscription ended after its {queued} queued events"
    );
    let since = f.s.events_since(f.ed, seen).map(|e| e.len());
    assert_eq!(
        since.as_ref().map_err(|e| e.id()),
        Err("MPC-E112"),
        "row: a tab back with its old version reads the doc anew"
    );
    #[cfg(feature = "untrusted-wire")]
    {
        let old = crate::doc::Doc::load(PROPS, &old).unwrap();
        let now = crate::doc::Doc::load(PROPS, &f.s.engine_state_for_tests().unwrap()).unwrap();
        let client =
            f.s.member_clients_for_tests()
                .unwrap()
                .into_iter()
                .find(|(c, _)| *c == f.ed)
                .unwrap()
                .1;
        let update = old.encode_diff(&[0]).unwrap();
        assert!(
            now.check_client_update(&update, client).is_err(),
            "row: the old state, sent as the tab's update, is refused"
        );
    }
    let _ = old;
    let found = f.found(&[GONE_KEY, GONE_VALUE]);
    assert!(
        found.iter().all(|(_, n)| *n == 0),
        "row: nothing of the old state reaches the store: {found:?}"
    );
}

/// A rebuild gives the text roots new identities: blame still names, for each line that stays,
/// the writer and the change it named before, and the store's provenance rows are the rebuilt
/// doc's. `MPC_BETA_PLANT=rebuild-keeps-old-provenance` fails at the row's assert.
#[test]
fn blame_after_a_rebuild_names_the_same_writers() {
    let f = Fx::with_a_field_deleted("blame");
    f.note(f.ed, 0, "a line ed wrote\n");
    f.note(f.own, 0, "a line the owner wrote\n");
    let before = f.note_blame();
    assert_eq!(before.len(), 2, "control: two lines: {before:?}");
    let out =
        f.s.purge(f.own, PurgeRequest::new(PurgeScope::History))
            .unwrap();
    assert!(out.counts.rebuilt, "control: the doc was rebuilt");
    assert_eq!(
        f.note_blame(),
        before,
        "row: blame after a rebuild names the same writers and changes"
    );
}

/// After a rebuild an undo has no history to undo: it says so, and never undoes a change of
/// somebody else's or of the new identities.
#[test]
fn an_undo_after_a_rebuild_says_its_history_is_gone() {
    let f = Fx::with_a_field_deleted("undo");
    f.note(f.ed, 0, "typed\n");
    let out =
        f.s.purge(f.own, PurgeRequest::new(PurgeScope::History))
            .unwrap();
    assert!(out.counts.rebuilt, "control: the doc was rebuilt");
    let text = || {
        f.s.read(f.ed)
            .unwrap()
            .text_by_root
            .iter()
            .find(|(r, _)| *r == "notes")
            .map(|(_, t)| t.to_string())
    };
    let was = text();
    let undo = f.s.undo(f.ed, 1).unwrap();
    assert!(
        matches!(undo, UndoOutcome::ClearedByPurge),
        "row: the undo says its history went with the purge: {undo:?}"
    );
    assert_eq!(text(), was, "row: nothing was undone");
}
