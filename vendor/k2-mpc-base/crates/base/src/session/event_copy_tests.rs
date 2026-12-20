//! A committed text change's hunks, copied once: the list the change keeps is the one it read,
//! moved there, and each root's [`ChangeEvent`] takes one copy of it for its `hunks`, the list
//! itself going into its `applied` form. At 400,000 places a copy is a large list, made under
//! the session's lock: an edit, an undo and a redo each made three before (one to read the hunks
//! by, two for the event), one now.
//!
//! Every row runs on each engine a doc can be made on (the columns, [`cols`]):
//!
//! - [`a_change_copies_its_hunks_once`]: an edit, its undo and its redo, of one place and of
//!   several, and an undo and a redo of two steps as one request, with the steps held and with
//!   each undo and redo planned off the lock: one copy of a root's hunks per change
//!   (`commit.hunks_copied`, a test count), one event per change.
//! - [`a_change_event_is_as_before`]: each change's event: its `hunks` and its applied form's
//!   hunks the same list, the change as made (the edit's own hunks; the undo's and the redo's
//!   take the text from before to after), and a line per event (`EVENT-COPY`) to compare with
//!   the same row on the kit before the change.
//! - [`every_subscriber_shares_one_event`]: 1, 4 and 8 readers subscribed, an edit, its undo and
//!   its redo: no copy of the event for any reader (`broadcast.event_copied`, a test count), each
//!   sent the one shared event.
//!
//! Plants (`MPC_BETA_PLANT`, `crate::beta_plant`): `event-hunks-copied-twice` (the event's applied
//! form a second copy) and `told-hunks-copied` (a copy of the hunks to read the change by) each
//! fail [`a_change_copies_its_hunks_once`] at its copies assert; `event-copied-per-subscriber` (a
//! copy of the event for each reader) fails [`every_subscriber_shares_one_event`] at its copies
//! assert.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::Arc;

use super::*;
use crate::doc::Edit;
use crate::store::{DocKey, DocStore};
use crate::text::diff::Hunk;

struct H;

impl Host for H {
    fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
        Rights::full()
    }
    fn now_ms(&self) -> u64 {
        1_000_000
    }
    fn on_event(&self, _: &AuditEvent) {}
}

const MD: TextFilePack = TextFilePack::new("markdown", 16 << 20);
const ROOT: &str = TextFilePack::ROOT;

/// The host's keys (a build with the native engine): per doc, two values derived from its id.
#[cfg(feature = "native")]
struct Keys;

#[cfg(feature = "native")]
impl NativeKeysFor for Keys {
    fn keys(&self, _doc: &DocKey, id: &crate::NativeDocId) -> Option<crate::NativeKeys> {
        let at = |label: &str| {
            let mut m = b"host master".to_vec();
            m.extend_from_slice(label.as_bytes());
            m.extend_from_slice(&id.bytes());
            crate::hash::sha256(&m)
        };
        Some(crate::NativeKeys::new(at("digest"), at("secret")))
    }
}

/// An engine column: the same row on each engine a doc can be made on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Col {
    Yrs,
    #[cfg(feature = "native")]
    Native,
}

/// Every column this build has: Yrs, and with feature `native` the native engine.
fn cols() -> Vec<Col> {
    let yrs = [Col::Yrs];
    #[cfg(feature = "native")]
    return yrs.into_iter().chain([Col::Native]).collect();
    #[cfg(not(feature = "native"))]
    yrs.to_vec()
}

impl Col {
    fn opts(self) -> OpenOptions {
        #[cfg(feature = "native")]
        if self == Col::Native {
            return OpenOptions::new().engine(DocEngine::Native);
        }
        OpenOptions::new()
    }
}

/// `m` with the host's native keys ([`Keys`]) in a build with the native engine.
#[cfg(feature = "native")]
fn with_keys(m: SessionManager) -> SessionManager {
    m.with_native_keys(Arc::new(Keys))
}

/// `m` as it is: a build without the native engine has no keys to give.
#[cfg(not(feature = "native"))]
fn with_keys(m: SessionManager) -> SessionManager {
    m
}

struct Fx {
    dir: PathBuf,
    mgr: SessionManager,
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = self.mgr.release();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// The rows' configuration: no rate limit, nobody leaves, the native engine's Beta on.
fn config() -> Config {
    Config {
        edit_rate_per_s: 1_000_000,
        edit_burst: 1_000_000,
        idle_leave_ms: u64::MAX / 4,
        native_beta: true,
        ..Config::default()
    }
}

/// How the steps are kept: held, or let go and each undo and redo rebuilt and planned off the
/// lock (`undo.plan.off`).
fn bounds() -> Vec<(&'static str, Config)> {
    let off = Config {
        undo_max_bytes: 1,
        undo_rebuild_locked_max: 0,
        undo_plan_locked_max: 0,
        ..config()
    };
    vec![("held", config()), ("planned off the lock", off)]
}

/// A subscriber's queue: each event shared ([`Session::subscribe`]).
type Events = Receiver<Arc<ChangeEvent>>;

/// A store and a manager of their own, and doc `a.md` made from `seed` on `col`'s engine; a
/// person who edits and a reader subscribed to its changes.
fn doc(tag: &str, seed: &str, col: Col) -> (Fx, Arc<Session>, ConnId, Events) {
    doc_in(tag, seed, col, config())
}

/// As [`doc`], configured `c`.
fn doc_in(tag: &str, seed: &str, col: Col, c: Config) -> (Fx, Arc<Session>, ConnId, Events) {
    let (fx, s, ann, mut rxs) = doc_with(tag, seed, col, 1, c);
    (fx, s, ann, rxs.pop().expect("one reader"))
}

/// As [`doc_in`], with `readers` readers subscribed, each a connection of its own.
fn doc_with(
    tag: &str,
    seed: &str,
    col: Col,
    readers: usize,
    c: Config,
) -> (Fx, Arc<Session>, ConnId, Vec<Events>) {
    static N: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "k2mb-event-copy-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let store = Arc::new(DocStore::open(dir.join("docs.redb")).unwrap());
    let mgr = with_keys(SessionManager::new(store, Arc::new(H), c));
    let key = DocKey {
        space: "ws".into(),
        path: "a.md".into(),
    };
    let s = mgr
        .open_with(Arc::new(MD), &key, Some(seed.as_bytes()), &col.opts())
        .unwrap();
    let ann = s.join(person("ann"), Stay::Held).unwrap().conn;
    let rxs = (0..readers)
        .map(|k| {
            let reader = s.join(person(&format!("rex{k}")), Stay::Held).unwrap().conn;
            s.subscribe(reader).unwrap()
        })
        .collect();
    (Fx { dir, mgr }, s, ann, rxs)
}

fn person(pid: &str) -> Participant {
    Participant::new(pid, pid, "#123456", ParticipantKind::Person, "tab")
}

fn text(s: &Session, c: ConnId) -> String {
    s.read(c).unwrap().text_by_root[0].1.clone()
}

fn hunk(start: usize, end: usize, insert: &str) -> Hunk {
    Hunk {
        start,
        end,
        insert: insert.into(),
    }
}

/// The text `t` with `hunks` (in the text before, in order) applied.
fn applied_to(t: &str, hunks: &[Hunk]) -> String {
    let (mut out, mut at) = (String::new(), 0);
    for h in hunks {
        out.push_str(&t[at..h.start]);
        out.push_str(&h.insert);
        at = h.end;
    }
    out.push_str(&t[at..]);
    out
}

/// The events sent since the last call.
fn sent(rx: &Events) -> Vec<ChangeEvent> {
    rx.try_iter().map(Arc::unwrap_or_clone).collect()
}

/// This thread's counts of the kit's loops set to nothing (`loop_work!`).
fn reset_work() {
    crate::differential::take_loop_work();
}

/// What was counted since [`reset_work`]: the copies of a change's hunks
/// (`commit.hunks_copied`), and the plans made off the lock (`undo.plan.off`).
fn counted() -> Counted {
    let work = crate::differential::take_loop_work();
    let n = |k: &str| work.get(k).copied().unwrap_or(0);
    Counted {
        copies: n("commit.hunks_copied"),
        plans_off: n("undo.plan.off"),
    }
}

/// A call's counts ([`counted`]).
struct Counted {
    copies: u64,
    plans_off: u64,
}

/// One case: the seed text, and the person's edits (each a change), then undone and redone in
/// one request of all of them.
struct Case {
    name: &'static str,
    seed: &'static str,
    edits: Vec<Vec<Hunk>>,
}

fn cases() -> Vec<Case> {
    vec![
        Case {
            name: "one place",
            seed: "one two three\n",
            edits: vec![vec![hunk(4, 7, "2")]],
        },
        Case {
            name: "several places",
            seed: "the cat and the dog and the bird\n",
            edits: vec![vec![
                hunk(0, 3, "that"),
                hunk(12, 15, "that"),
                hunk(24, 27, "that"),
            ]],
        },
        Case {
            name: "two steps, undone and redone as one request",
            seed: "alpha beta gamma\nsecond line here\n",
            edits: vec![
                vec![hunk(6, 10, "BETA"), hunk(17, 23, "2nd")],
                vec![hunk(0, 5, "")],
            ],
        },
    ]
}

/// What `call` sent and what it counted ([`counted`]): counted on this thread (the change
/// commits on the caller's, and an undo plans off the lock there too).
fn run<T: std::fmt::Debug>(
    rx: &Events,
    what: &str,
    call: impl FnOnce() -> T,
) -> (Vec<ChangeEvent>, Counted) {
    let _ = sent(rx);
    reset_work();
    let out = call();
    let n = counted();
    let evs = sent(rx);
    assert!(!evs.is_empty(), "control: {what}: sent an event ({out:?})");
    (evs, n)
}

/// An edit, its undo and its redo, of one place and of several, and two steps undone and redone
/// as one request: one copy of a root's hunks per change, one event per change (one root each).
#[test]
fn a_change_copies_its_hunks_once() {
    for col in cols() {
        for ((bound, c), case) in bounds()
            .into_iter()
            .flat_map(|b| cases().into_iter().map(move |k| (b.clone(), k)))
        {
            let what = format!("{col:?}, {bound}, {}", case.name);
            let (_fx, s, ann, rx) = doc_in("copies", case.seed, col, c);
            let mut calls = Vec::new();
            for (k, hunks) in case.edits.iter().enumerate() {
                let e = Edit::Text {
                    root: ROOT.into(),
                    hunks: hunks.clone(),
                };
                calls.push((
                    format!("edit {k}"),
                    run(&rx, &what, || s.edit(ann, vec![e], None).unwrap()),
                ));
            }
            let n = case.edits.len();
            calls.push((
                "undo".to_owned(),
                run(&rx, &what, || s.undo(ann, n).unwrap()),
            ));
            calls.push((
                "redo".to_owned(),
                run(&rx, &what, || s.redo(ann, n).unwrap()),
            ));
            for (call, (evs, n)) in calls {
                let versions: std::collections::BTreeSet<_> =
                    evs.iter().map(|e| e.version).collect();
                assert_eq!(
                    versions.len(),
                    evs.len(),
                    "control: {what}: {call}: one event per change (one root)"
                );
                if bound != "held" && call == "undo" {
                    assert!(
                        n.plans_off > 0,
                        "control: {what}: {call}: planned off the lock"
                    );
                }
                assert_eq!(
                    n.copies,
                    evs.len() as u64,
                    "row: {what}: {call}: copies of the hunks, one per root per change"
                );
            }
        }
    }
}

/// One call's events, checked: each one's hunks and its applied form's the same list (`want`,
/// the edit's own, when given), all of them taking the text from `before` to `after`; an
/// `EVENT-COPY` line each, returned.
fn check(
    what: &str,
    call: &str,
    evs: &[ChangeEvent],
    (before, after): (&str, &str),
    want: Option<&[Hunk]>,
) -> Vec<String> {
    let (mut t, mut lines) = (before.to_owned(), Vec::new());
    for ev in evs {
        let crate::elem::Applied::Text { root, hunks } = &ev.applied else {
            panic!("row: {what}: {call}: a text change's applied form is text");
        };
        assert_eq!(root, &ev.root, "row: {what}: {call}: the applied root");
        assert_eq!(
            hunks, &ev.hunks,
            "row: {what}: {call}: the event's hunks and its applied form's"
        );
        if let Some(w) = want {
            assert_eq!(ev.hunks, w, "row: {what}: {call}: the edit's own hunks");
        }
        t = applied_to(&t, &ev.hunks);
        lines.push(format!(
            "EVENT-COPY {what}: {call}: v{} {} {} {:?} {:?} {:?} {:?}",
            ev.version, ev.pid, ev.root, ev.kind, ev.verb, ev.hunks, ev.applied
        ));
    }
    assert_eq!(t, after, "row: {what}: {call}: the events take the text");
    lines
}

/// Each change's event: its hunks and its applied form's the same list, the change as made (the
/// edit's own hunks; the undo's and the redo's take the text from before to after), and an
/// `EVENT-COPY` line each, the same on the kit before one copy was made of them.
#[test]
fn a_change_event_is_as_before() {
    for col in cols() {
        for case in cases() {
            let what = format!("{col:?}, {}", case.name);
            let (_fx, s, ann, rx) = doc("same", case.seed, col);
            let n = case.edits.len();
            let mut lines = Vec::new();
            let mut before = text(&s, ann);
            for (k, hunks) in case.edits.iter().enumerate() {
                let e = Edit::Text {
                    root: ROOT.into(),
                    hunks: hunks.clone(),
                };
                let (evs, _) = run(&rx, &what, || s.edit(ann, vec![e], None).unwrap());
                let after = text(&s, ann);
                let call = format!("edit {k}");
                let got = check(&what, &call, &evs, (&before, &after), Some(hunks));
                lines.extend(got);
                before = after;
            }
            let (evs, _) = run(&rx, &what, || s.undo(ann, n).unwrap());
            let after = text(&s, ann);
            assert_eq!(after, case.seed, "control: {what}: the undo");
            lines.extend(check(&what, "undo", &evs, (&before, &after), None));
            let (evs, _) = run(&rx, &what, || s.redo(ann, n).unwrap());
            let end = text(&s, ann);
            lines.extend(check(&what, "redo", &evs, (&after, &end), None));
            for l in lines {
                println!("{l}");
            }
        }
    }
}

/// The event copies the broadcast made since [`reset_work`] (`broadcast.event_copied`).
fn event_copies() -> u64 {
    let work = crate::differential::take_loop_work();
    work.get("broadcast.event_copied").copied().unwrap_or(0)
}

/// What each of `rxs` was sent since the last call, as sent (shared).
fn sent_to(rxs: &[Events]) -> Vec<Vec<Arc<ChangeEvent>>> {
    rxs.iter().map(|rx| rx.try_iter().collect()).collect()
}

/// A change with 1, 4 and 8 readers subscribed, an edit, its undo and its redo: no copy of its
/// event for any of them (`broadcast.event_copied`), every reader sent the same event, one
/// shared allocation.
#[test]
fn every_subscriber_shares_one_event() {
    let cases = cases();
    let case = &cases[1];
    for col in cols() {
        for readers in [1, 4, 8] {
            let what = format!("{col:?}, {readers} readers");
            let (_fx, s, ann, rxs) = doc_with("shared", case.seed, col, readers, config());
            let mut edit = Some(Edit::Text {
                root: ROOT.into(),
                hunks: case.edits[0].clone(),
            });
            for call in ["edit", "undo", "redo"] {
                let _ = sent_to(&rxs);
                reset_work();
                match call {
                    "edit" => {
                        let e = edit.take().expect("one edit");
                        let _ = s.edit(ann, vec![e], None).unwrap();
                    }
                    "undo" => {
                        let _ = s.undo(ann, 1).unwrap();
                    }
                    _ => {
                        let _ = s.redo(ann, 1).unwrap();
                    }
                }
                let copies = event_copies();
                let got = sent_to(&rxs);
                let n = got[0].len();
                assert!(n > 0, "control: {what}: {call}: an event sent");
                assert_eq!(
                    copies, 0,
                    "row: {what}: {call}: event copies for its readers"
                );
                for (k, evs) in got.iter().enumerate() {
                    assert_eq!(evs.len(), n, "row: {what}: {call}: reader {k}'s events");
                    for (a, b) in evs.iter().zip(&got[0]) {
                        assert!(
                            Arc::ptr_eq(a, b),
                            "row: {what}: {call}: reader {k} sent the one shared event"
                        );
                    }
                }
            }
        }
    }
}
