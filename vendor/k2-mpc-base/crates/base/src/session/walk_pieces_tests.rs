//! A purge reaches every version and record that holds a piece of what it takes, by character,
//! whatever the history still keeps of the changes between (`live/walk.rs`, "What versions
//! teach"), and no revert puts a piece of it back; a version it can't follow by character is
//! told, never taken as clean. Both engines. Plants (`MPC_BETA_PLANT`), each caught at its row's
//! assert: `walk-versions-teach-nothing`, `walk-skips-agent-versions`, `walk-unchecked-untold`,
//! `purge-cuts-once`, `walk-pieces-unmarked`, `walk-pieces-mark-live`,
//! `walk-pieces-took-live-kept`, `purge-put-back-unchecked`.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use super::*;
use crate::store::{DocId, DocKey, DocStore, VersionId, VersionReason};

const MD: TextFilePack = TextFilePack::new("markdown", 16 << 20);
const ROOT: &str = TextFilePack::ROOT;
const NAME: &str = "Ann Lee Smith";
const PIECES: [&str; 3] = ["Ann", "Lee", "Smith"];
const REST: &str = " wrote this today\nkept line\n";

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

/// A doc whose revert window keeps the last change's record only, and where every change of an
/// agent cuts a version of the text before it. `own` and `ed` are people, `bot` an agent.
struct Fx {
    dir: PathBuf,
    store: Arc<DocStore>,
    mgr: SessionManager,
    s: Arc<Session>,
    own: ConnId,
    ed: ConnId,
    bot: ConnId,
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
        let dir =
            std::env::temp_dir().join(format!("k2mb-pieces-{tag}-{}-{n}", std::process::id()));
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
            agent_version_lines: 0,
            agent_version_percent: 0,
            revert_keep_changes: 1,
            revert_keep_ms: 0,
            history_tick_ms: 0,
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
        let join = |pid: &str, kind| {
            let p = Participant::new(pid, pid, "#123456", kind, "tab");
            s.join(p, Stay::Held).unwrap().conn
        };
        let own = join("own", ParticipantKind::Person);
        let ed = join("ed", ParticipantKind::Person);
        let bot = join("bot", ParticipantKind::Agent);
        Fx {
            dir,
            store,
            mgr,
            s,
            own,
            ed,
            bot,
        }
    }

    fn id(&self) -> DocId {
        self.store.find(&self.s.key().unwrap()).unwrap().unwrap()
    }

    fn head(&self) -> u64 {
        self.s.status().unwrap().version
    }

    /// `c` makes the text `t` in front of the rest.
    fn put(&self, c: ConnId, t: &str) {
        self.s.replace_text(c, ROOT, &format!("{t}{REST}")).unwrap();
    }

    /// Changes after it, no undo step holding a record, and the revert window moved: of the
    /// changes so far only the last one's record is left.
    fn forget_records(&self) {
        for i in 0..3 {
            self.s
                .replace_text(self.own, ROOT, &format!("{REST}pad {i}\n"))
                .unwrap();
        }
        self.s.clear_undo_history().unwrap();
        self.s.history_tick().unwrap();
    }

    /// `ed` types the name's second piece first; the agent types the first in front of it, and a
    /// version of the text before its change is cut, holding only the second piece; the owner
    /// takes the name away. Then the records of those changes leave the window. Returns the
    /// version and the changes that wrote and took the name.
    fn pieces(&self) -> (VersionId, Vec<u64>) {
        self.put(self.ed, " Smith");
        let first = self.head();
        self.put(self.bot, NAME);
        self.put(self.own, "");
        let changes: Vec<u64> = (first..=self.head()).collect();
        self.forget_records();
        let agent: Vec<_> = self
            .s
            .versions(self.own)
            .unwrap()
            .into_iter()
            .filter(|v| v.reason == VersionReason::BeforeAgent)
            .collect();
        assert_eq!(
            agent.len(),
            1,
            "control: one version before the agent's change"
        );
        let vid = agent[0].id;
        let t = self.shown(vid);
        assert!(
            t.contains("Smith") && !t.contains(NAME),
            "control: the version holds the second piece only: {t:?}"
        );
        let id = self.id();
        for c in &changes {
            assert!(
                self.store.revert_record(id, *c).unwrap().is_none(),
                "control: the record of change {c} left the window"
            );
        }
        (vid, changes)
    }

    fn text(&self) -> String {
        self.s.read(self.own).unwrap().text_by_root[0].1.to_string()
    }

    fn shown(&self, vid: VersionId) -> String {
        self.s.show(self.own, vid).unwrap().remove(0).1
    }

    /// Every place a piece of the name is still kept: each version's text, each revert record's
    /// inserted and deleted text, each told (authored) hunk.
    fn left(&self, what: &[&str]) -> Vec<String> {
        let holds = |t: &str| what.iter().any(|p| t.contains(p));
        let mut out = Vec::new();
        for v in self.s.versions(self.own).unwrap() {
            let t = self.shown(v.id);
            if holds(&t) {
                out.push(format!("version {} ({:?}): {t:?}", v.id, v.reason));
            }
        }
        let id = self.id();
        for (seq, rec) in self.store.revert_records(id).unwrap() {
            for h in rec.roots.iter().flat_map(|r| &r.hunks) {
                if holds(&h.insert) || holds(&h.deleted) {
                    out.push(format!("record of {seq}: {h:?}"));
                }
            }
        }
        for seq in 1..=self.head() {
            let told = self
                .store
                .authored_hunks(id, seq)
                .unwrap()
                .unwrap_or_default();
            for (root, hunks) in told {
                for h in hunks.iter().filter(|h| holds(&h.insert)) {
                    out.push(format!("told hunk of {seq} in {root}: {h:?}"));
                }
            }
        }
        out
    }
}

fn unchecked(out: &PurgeOutcome) -> u64 {
    out.not_reached
        .iter()
        .map(|t| match t {
            NotReached::VersionsUnchecked(n) => *n,
            _ => 0,
        })
        .sum()
}

/// A text typed in two pieces, a version cut between them (before an agent's change) holding only
/// the second, and no record left of the changes between: a purge of the text takes the piece from
/// the version, and no version, record or told hunk keeps a byte of it. The walk followed it by
/// character, so nothing is told as unchecked. Both engines. `walk-versions-teach-nothing` and
/// `walk-skips-agent-versions` fail at what still shows a piece.
#[test]
fn no_piece_of_a_purged_text_survives_in_a_version() {
    for &native in engines() {
        let what = format!("native={native}");
        let f = Fx::new("text", native);
        f.pieces();
        let out =
            f.s.purge(f.own, PurgeRequest::new(PurgeScope::Text(NAME.into())))
                .unwrap();
        let left = f.left(&PIECES);
        assert_eq!(
            left,
            Vec::<String>::new(),
            "row: what still shows a piece ({what})"
        );
        assert_eq!(
            unchecked(&out),
            0,
            "row: followed by character, nothing told as unchecked ({what}): {:?}",
            out.not_reached
        );
        let scan = f.store.scan_for(&[NAME.as_bytes()]).unwrap();
        assert!(scan.is_empty(), "row: the store's file ({what}): {scan:?}");
    }
}

/// The same history, and the person who typed the second piece removed: the version loses it (by
/// the row of its authors), and no record or told hunk keeps it. Both engines.
/// `walk-skips-agent-versions` fails at what still shows a piece.
#[test]
fn no_piece_of_a_removed_persons_text_survives_in_a_version() {
    for &native in engines() {
        let what = format!("native={native}");
        let f = Fx::new("person", native);
        f.pieces();
        f.s.purge(
            f.own,
            PurgeRequest::new(PurgeScope::Participant {
                pid: "ed".into(),
                pseudonym: "user-1".into(),
            }),
        )
        .unwrap();
        let left = f.left(&["Smith"]);
        assert_eq!(
            left,
            Vec::<String>::new(),
            "row: what still shows a piece ({what})"
        );
    }
}

/// A version where the search by string takes a piece whose two sides, joined, hold a piece again:
/// it takes that too, until nothing is left. Both engines. `purge-cuts-once` fails at what the
/// version shows.
#[test]
fn a_version_holds_no_window_of_a_purged_text() {
    for &native in engines() {
        let what = format!("native={native}");
        let f = Fx::new("joined", native);
        let v = crate::store::Version {
            seq: f.head(),
            at_ms: 1,
            reason: VersionReason::Idle,
            name: None,
            authors: vec!["own".into()],
            content: vec![(
                ROOT.into(),
                crate::doc::Neutral::Text(format!("Ann LeLee Smithe Smi{REST}")),
            )],
            codec: None,
        };
        let vid = f.store.put_version(f.id(), &v).unwrap();
        f.s.purge(f.own, PurgeRequest::new(PurgeScope::Text(NAME.into())))
            .unwrap();
        let t = f.shown(vid);
        let windows: Vec<&str> = (0..=NAME.len() - 8).map(|i| &NAME[i..i + 8]).collect();
        let held: Vec<&&str> = windows.iter().filter(|w| t.contains(**w)).collect();
        assert!(
            held.is_empty(),
            "row: the version shows {held:?} after the cut joined ({what}): {t:?}"
        );
    }
}

/// A short piece of the text a change took away, which a revert would put back between pieces the
/// document still holds, making a piece of the text again: the purge takes it from the change's
/// record, so the revert puts nothing of it back, and no record keeps it. The text was typed whole,
/// taken away, and typed again with another last letter. Both engines. `walk-pieces-unmarked`
/// fails at what the revert puts back.
#[test]
fn no_revert_puts_back_a_piece_of_a_purged_text() {
    let pieces: Vec<&str> = (0..=NAME.len() - 8).map(|i| &NAME[i..i + 8]).collect();
    for &native in engines() {
        let what = format!("native={native}");
        let f = Fx::new("revert", native);
        f.put(f.ed, NAME);
        f.put(f.ed, "");
        f.put(f.ed, "Ann Lee Smitx");
        f.put(f.own, "Ann- Smitx");
        let took = f.head();
        f.s.purge(f.own, PurgeRequest::new(PurgeScope::Text(NAME.into())))
            .unwrap();
        let before = f.text();
        let r = f.s.revert(f.own, took, false);
        let after = f.text();
        let back: Vec<&&str> = pieces
            .iter()
            .filter(|p| after.contains(**p) && !before.contains(**p))
            .collect();
        assert!(
            back.is_empty(),
            "row: what the revert puts back ({what}): {back:?} in {after:?} ({r:?})"
        );
        let left = f.left(&["Lee"]);
        assert_eq!(
            left,
            Vec::<String>::new(),
            "row: what still keeps a piece ({what})"
        );
    }
}

/// A piece of the text that stands beside a live copy of part of it is taken by its own characters
/// only: the live copy, and the change of another person that wrote only live text, stay as they
/// were. The text was typed whole and taken away; `ed` typed "Ann Lee" again and `bob` typed
/// " Smitx" after it; the owner took " Lee" away. Both engines. `walk-pieces-mark-live` fails at
/// what is left of bob's change.
#[test]
fn a_live_copy_beside_a_purged_piece_is_untouched() {
    for &native in engines() {
        let what = format!("native={native}");
        let f = Fx::new("live", native);
        let p = Participant::new("bob", "bob", "#654321", ParticipantKind::Person, "tab");
        let bob = f.s.join(p, Stay::Held).unwrap().conn;
        f.put(f.ed, NAME);
        f.put(f.ed, "");
        f.put(f.ed, "Ann Lee");
        f.put(bob, "Ann Lee Smitx");
        let bobs = f.head();
        f.put(f.own, "Ann Smitx");
        let now = f.text();
        let id = f.id();
        let record = |seq| f.store.revert_record(id, seq).unwrap();
        let bob_before = record(bobs);
        assert!(bob_before.is_some(), "control: bob's change has its record");
        f.s.purge(f.own, PurgeRequest::new(PurgeScope::Text(NAME.into())))
            .unwrap();
        assert_eq!(f.text(), now, "row: the document as it was ({what})");
        assert_eq!(
            record(bobs),
            bob_before,
            "row: what is left of bob's change ({what})"
        );
        let left = f.left(&["Lee"]);
        assert_eq!(
            left,
            Vec::<String>::new(),
            "row: what still keeps a piece ({what})"
        );
    }
}

/// A piece of the text made only of characters live now, one of which a change took away and an
/// undo put back: the record of the change that took it loses what it took (a copy of a character
/// of the piece), and the document stays as it is. The text was typed whole and taken away, then
/// "Lee Smith" typed again. Both engines. `walk-pieces-took-live-kept` fails at what that record
/// keeps.
#[test]
fn a_record_that_took_a_live_piece_of_a_purged_text_loses_it() {
    for &native in engines() {
        let what = format!("native={native}");
        let f = Fx::new("took", native);
        f.put(f.ed, NAME);
        f.put(f.ed, "");
        f.put(f.ed, "Lee Smith");
        f.put(f.own, "Lee mith");
        let took = f.head();
        f.s.undo(f.own, 1).unwrap();
        let now = f.text();
        assert!(
            now.starts_with("Lee Smith"),
            "control: the undo put it back: {now:?}"
        );
        f.s.purge(f.own, PurgeRequest::new(PurgeScope::Text(NAME.into())))
            .unwrap();
        assert_eq!(f.text(), now, "row: the document as it was ({what})");
        let kept: Vec<String> = f
            .store
            .revert_record(f.id(), took)
            .unwrap()
            .into_iter()
            .flat_map(|r| r.roots)
            .flat_map(|r| r.hunks)
            .map(|h| h.deleted)
            .filter(|d| !d.is_empty())
            .collect();
        assert!(
            kept.is_empty(),
            "row: what the record of the change that took it keeps ({what}): {kept:?}"
        );
    }
}

/// A short piece of the text in a kept version, its characters once in a piece of the text in an
/// earlier state, the version itself holding no piece the search by string could find: the purge
/// cuts it from the version, no revert involved. "Ann Lee Smitx" was typed; an agent wrote "Xyz"
/// for "Ann", then "Q" for "S", then a "Q" at the end (each change cutting a version first); the
/// owner took " Lee" away. The last version kept "Xyz Lee Qmitx". Both engines.
/// `walk-pieces-unmarked` fails at what still keeps a piece.
#[test]
fn a_piece_in_a_kept_version_is_cut_without_a_revert() {
    for &native in engines() {
        let what = format!("native={native}");
        let f = Fx::new("vpiece", native);
        f.put(f.ed, "Ann Lee Smitx");
        f.put(f.bot, "Xyz Lee Smitx");
        f.put(f.bot, "Xyz Lee Qmitx");
        f.put(f.bot, "Xyz Lee Qmitx Q");
        f.put(f.own, "Xyz Qmitx Q");
        let kept =
            f.s.versions(f.own)
                .unwrap()
                .into_iter()
                .any(|v| f.shown(v.id).starts_with("Xyz Lee Qmitx "));
        assert!(kept, "control: a version kept \"Xyz Lee Qmitx\"");
        f.s.purge(f.own, PurgeRequest::new(PurgeScope::Text(NAME.into())))
            .unwrap();
        let left = f.left(&["Lee"]);
        assert_eq!(
            left,
            Vec::<String>::new(),
            "row: what still keeps a piece ({what})"
        );
    }
}

/// A piece of the text that starts inside another character longer than a byte (the second byte of
/// "ɩ" is that of "é"), its characters known from a kept version only: the purge cuts the version
/// at whole characters (the whole "ɩ" goes, one too many), never inside it. "Ann Lɩe Smith" was
/// typed, an agent's change cut a version, the owner took "Lɩe " away, and those changes' records
/// left the window. Both engines. `walk-cuts-inside-characters` fails at the row's assert.
#[test]
fn a_piece_starting_inside_a_character_is_cut_at_whole_characters() {
    use std::panic::{catch_unwind, AssertUnwindSafe};
    let text = "Ann Lée Smith";
    for &native in engines() {
        let what = format!("native={native}");
        let f = Fx::new("mbpiece", native);
        f.put(f.ed, "Ann Lɩe Smith");
        f.put(f.bot, "Ann Lɩe Smith Q");
        f.put(f.own, "Ann Smith Q");
        f.forget_records();
        let out = catch_unwind(AssertUnwindSafe(|| {
            f.s.purge(f.own, PurgeRequest::new(PurgeScope::Text(text.into())))
        }));
        assert!(
            matches!(out, Ok(Ok(_))),
            "row: the purge cuts at whole characters ({what}): {:?}",
            out.as_ref().map(|r| r.as_ref().err())
        );
        let left: Vec<String> =
            f.s.versions(f.own)
                .unwrap()
                .into_iter()
                .map(|v| f.shown(v.id))
                .filter(|t| t.contains("e Smith") && t.contains('ɩ'))
                .collect();
        assert_eq!(
            left,
            Vec::<String>::new(),
            "row: what still keeps the piece ({what})"
        );
    }
}

/// A short piece a change took away, put back by a revert beside letters that came to stand around
/// its place later, would make the text again: the purge takes it from the record, by the bytes a
/// revert would put back there. "Bob Lee Jones" had "Lee" replaced; later another person wrote
/// "Ann" and "Smith" around the replacement. The text never stood whole, nor any piece of it with
/// that piece in it. Both engines. `purge-put-back-unchecked` fails at what the revert puts back.
#[test]
fn no_revert_makes_a_piece_of_a_purged_text_again() {
    let pieces: Vec<&str> = (0..=NAME.len() - 8).map(|i| &NAME[i..i + 8]).collect();
    for &native in engines() {
        let what = format!("native={native}");
        let f = Fx::new("rejoin", native);
        let p = Participant::new("bob", "bob", "#654321", ParticipantKind::Person, "tab");
        let bob = f.s.join(p, Stay::Held).unwrap().conn;
        f.put(f.ed, "Bob Lee Jones");
        f.put(f.own, "Bob Xyz Jones");
        let took = f.head();
        f.put(bob, "Ann Xyz Smith");
        f.s.purge(f.own, PurgeRequest::new(PurgeScope::Text(NAME.into())))
            .unwrap();
        let before = f.text();
        let r = f.s.revert(f.own, took, false);
        let after = f.text();
        let back: Vec<&&str> = pieces
            .iter()
            .filter(|p| after.contains(**p) && !before.contains(**p))
            .collect();
        assert!(
            back.is_empty(),
            "row: what the revert puts back ({what}): {back:?} in {after:?} ({r:?})"
        );
    }
}

/// The same short piece where the letters around its place make no piece of the text with it: the
/// record keeps what it took, and the document stays as it is. Both engines.
#[test]
fn a_short_piece_that_makes_no_piece_when_put_back_stays() {
    for &native in engines() {
        let what = format!("native={native}");
        let f = Fx::new("nojoin", native);
        f.put(f.ed, "Bob Lee Jones");
        f.put(f.own, "Bob Xyz Jones");
        let took = f.head();
        let now = f.text();
        f.s.purge(f.own, PurgeRequest::new(PurgeScope::Text(NAME.into())))
            .unwrap();
        assert_eq!(f.text(), now, "row: the document as it was ({what})");
        let kept: Vec<String> = f
            .store
            .revert_record(f.id(), took)
            .unwrap()
            .into_iter()
            .flat_map(|r| r.roots)
            .flat_map(|r| r.hunks)
            .map(|h| h.deleted)
            .collect();
        assert_eq!(
            kept,
            vec!["Lee".to_owned()],
            "row: what the record of the change keeps ({what})"
        );
    }
}

/// The put-back rule reads, for each record hunk it looks at, the piece and the bytes beside its
/// place only: twice the records, at most twice the bytes read (and some), whatever the length of
/// the text. Both engines.
#[test]
fn the_put_back_rule_reads_in_proportion_to_the_records() {
    for &native in engines() {
        let what = format!("native={native}");
        let read = |n: usize| {
            let f = Fx::new("cost", native);
            let line: String = "aaa ".repeat(n);
            f.put(f.ed, &line);
            for k in 0..n {
                let mut t = line.clone().into_bytes();
                t[4 * k..4 * k + 3].copy_from_slice(b"bbb");
                f.put(f.own, std::str::from_utf8(&t).unwrap());
                f.put(f.own, &line);
            }
            let before = super::live::put_back_work();
            f.s.purge(f.own, PurgeRequest::new(PurgeScope::Text(NAME.into())))
                .unwrap();
            super::live::put_back_work() - before
        };
        let (one, two) = (read(20), read(40));
        println!("PUT-BACK WORK ({what}): 20 changes {one} bytes, 40 changes {two} bytes");
        assert!(one > 0, "control: the rule read something ({what})");
        assert!(
            two <= 2 * one + 64,
            "row: the bytes read grow with the records ({what}): {one} then {two}"
        );
    }
}
