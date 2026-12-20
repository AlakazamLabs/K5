//! The version numbers a stop lost (`store/seq_floor.rs`) are no changes: nothing happened at
//! them, so nothing that reads the changes since a version stops there. With grouped commits a
//! recovery passes over every number the store may have given out, and the next change comes after
//! them (3, then 34): a tab that was asleep, an edit or a caret made before the stop, a revert, a
//! note and the count of the live window all have to step over them.
//!
//! A stop here is the store opened again on every byte the process had written (the power on), its
//! old session and store never closed. Grouped at 32 changes: one stop loses up to 32 numbers.
//!
//! Plants (`MPC_BETA_PLANT`), one per run: `lost-numbers-taken-for-changes` (the doc's lost numbers
//! unknown to it, as they were), `lost-numbers-not-filled` (`events_since` leaves them out, so a
//! client that counts by one asks for them without end), `notes-count-by-one` (a note names the
//! number after the doc's version as its change), `note-version-by-number` (an outside save's note
//! looks for the version at the number before the save's), `logged-ids-by-changes` (at a load, the
//! ids of the live window are taken over its changes, not its numbers).

use super::*;
use crate::session::grid_pack;
use crate::store::power_loss::PowerLoss;
use crate::store::{DocId, Seq};
use crate::table::{self, Table};
use crate::text::diff;

/// A doc's store that stops ([`Life::stop`]) and goes on.
struct Life {
    d: PathBuf,
    h: Arc<H>,
    c: Config,
    layer: PowerLoss,
    store: Arc<DocStore>,
    m: SessionManager,
}

impl Life {
    fn new(tag: &str, c: Config) -> Self {
        Self::on(dir(tag), host(1_000_000), c, PowerLoss::default())
    }

    fn on(d: PathBuf, h: Arc<H>, c: Config, layer: PowerLoss) -> Self {
        let path = d.join("docs.redb");
        let store =
            DocStore::open_on_backend_for_tests(layer.clone(), path, grouped_as(32, 10_000));
        let store = Arc::new(store.unwrap());
        let m = manager_with(&store, &h, c.clone());
        Self {
            d,
            h,
            c,
            layer,
            store,
            m,
        }
    }

    /// Everything so far on disk, then the process gone and the store opened again.
    fn stop(self) -> Self {
        self.store.flush().unwrap();
        let image = self.layer.stopped();
        drop((self.m, self.store));
        self.h.now.fetch_add(60_000, Ordering::SeqCst);
        let next = Self::on(self.d, self.h, self.c, PowerLoss::from_image(image));
        assert!(
            next.store.recovered().is_some(),
            "control: the open was a recovery"
        );
        next
    }

    fn open(&self, (k, opts): &(DocKey, OpenOptions)) -> Arc<Session> {
        self.m
            .open_with(Arc::new(MD), k, Some(b"start\n"), opts)
            .unwrap()
    }

    fn id(&self, k: &DocKey) -> DocId {
        self.store.find(k).unwrap().unwrap()
    }
}

fn person(s: &Session, pid: &str) -> Joined {
    s.join(
        Participant::new(pid, pid, "#123456", ParticipantKind::Person, "tab"),
        Stay::Held,
    )
    .unwrap()
}

fn text(s: &Session, c: ConnId) -> String {
    s.read(c).unwrap().text_by_root[0].1.clone()
}

fn hunk(start: usize, end: usize, insert: &str) -> Vec<Hunk> {
    vec![Hunk {
        start,
        end,
        insert: insert.to_owned(),
    }]
}

/// The changes since `had`, as a tab with `before` as its text takes them: numbered one by one up
/// to the doc's version, its text then the doc's, each number nothing happened at empty and
/// nobody's. The real changes.
fn caught_up(row: &str, s: &Session, c: ConnId, had: Seq, before: &str) -> Vec<ChangeEvent> {
    let evs = s.events_since(c, had);
    let evs = evs.unwrap_or_else(|e| {
        panic!("row {row}: the changes since {had} are told across the lost numbers: {e:?}")
    });
    let now = s.read(c).unwrap();
    let numbers: Vec<Seq> = evs.iter().map(|e| e.version).collect();
    let want: Vec<Seq> = (had + 1..=now.version).collect();
    assert_eq!(
        numbers, want,
        "row {row}: every number after {had} is told, once, in order"
    );
    let mut t = before.to_owned();
    for e in &evs {
        assert_eq!(e.root, ROOT, "row {row}: {e:?}");
        t = diff::apply(&t, &e.hunks);
    }
    assert_eq!(
        t, now.text_by_root[0].1,
        "row {row}: the tab's text is the doc's"
    );
    let (real, lost): (Vec<_>, Vec<_>) = evs.into_iter().partition(|e| !e.is_filler());
    for e in &lost {
        assert!(
            e.pid == LOST_PID && e.hunks.is_empty() && e.client == 0 && e.turn.is_none(),
            "row {row}: a lost number changes nothing and is nobody's: {e:?}"
        );
    }
    real
}

/// K2's case: a tab's edit landed and its answer didn't arrive; a stop; somebody else's change; a
/// second stop; the tab comes back with the version it had. It is told every change once, its own
/// under its own id; and a tab whose edit never arrived finds none of its own.
#[test]
fn a_tab_back_after_two_stops_gets_every_change_and_its_own_once() {
    for doc in docs() {
        for landed in [true, false] {
            let row = format!("two stops, {:?}, landed {landed}", doc.0.path);
            let l = Life::new("lost-tab", config());
            let s = l.open(&doc);
            let ann = person(&s, "ann");
            append(&s, ann.conn, "earlier");
            let (had, before) = (s.read(ann.conn).unwrap().version, text(&s, ann.conn));
            if landed {
                append(&s, ann.conn, "ann's");
            }
            let l = l.stop();
            let s = l.open(&doc);
            let bob = person(&s, "bob");
            let theirs = append(&s, bob.conn, "bob's").version;
            assert!(
                theirs > had + 30,
                "control {row}: the stop lost numbers ({had}, then {theirs})"
            );
            let l = l.stop();
            let s = l.open(&doc);
            let back = person(&s, "ann");
            let real = caught_up(&row, &s, back.conn, had, &before);
            let own: Vec<Seq> = real
                .iter()
                .filter(|e| e.client == ann.wire_id)
                .map(|e| e.version)
                .collect();
            let mine: &[Seq] = match landed {
                true => &[had + 1],
                false => &[],
            };
            assert_eq!(own, mine, "row {row}: its own edit, named as its own, once");
            assert_eq!(real.len(), mine.len() + 1, "row {row}: and bob's: {real:?}");
        }
    }
}

/// Five stops while one tab sleeps, with a change after some of them and none after others: the
/// tab asks once.
#[test]
fn five_stops_in_one_sleep_are_caught_up_with_one_question() {
    for doc in docs() {
        let row = format!("five stops, {:?}", doc.0.path);
        let mut l = Life::new("lost-five", config());
        let s = l.open(&doc);
        let ann = person(&s, "ann");
        let (had, before) = (s.read(ann.conn).unwrap().version, text(&s, ann.conn));
        drop(s);
        let mut made = 0;
        for stop in 0..5 {
            l = l.stop();
            let s = l.open(&doc);
            if stop % 2 == 0 {
                append(&s, person(&s, "bob").conn, &format!("bob {stop}"));
                made += 1;
            }
        }
        let s = l.open(&doc);
        let back = person(&s, "ann");
        let real = caught_up(&row, &s, back.conn, had, &before);
        assert_eq!(real.len(), made, "row {row}: {real:?}");
    }
}

/// An edit and a caret made at a version from before a stop go through the changes since, and a
/// conflict names the version its text can really be read at.
#[test]
fn an_edit_and_a_caret_from_before_a_stop_are_carried_over_it() {
    for doc in docs() {
        let row = format!("carried, {:?}", doc.0.path);
        let l = Life::new("lost-edit", config());
        let s = l.open(&doc);
        let c = person(&s, "ann").conn;
        let had = append(&s, c, "a line of ann's").version;
        let len = text(&s, c).len();
        let l = l.stop();
        let s = l.open(&doc);
        let (ann, bob) = (person(&s, "ann").conn, person(&s, "bob").conn);
        // bob, at the top, and over "line"
        let edits = vec![Edit::Text {
            root: ROOT.into(),
            hunks: vec![hunk(0, 0, "bob\n").remove(0), hunk(8, 12, "row").remove(0)],
        }];
        s.edit(bob, edits, None).unwrap();
        let at = s.set_cursor_at(ann, ROOT, had, len, len).unwrap();
        let end = text(&s, ann).len();
        assert!(
            matches!(&at, CursorAtVersion::Set(c) if c.anchor == end),
            "row {row}: the caret at the end of the text stays there ({end}): {at:?}"
        );
        let r = s.edit_at_base(
            ann,
            ROOT,
            had,
            hunk(len, len, "more\n"),
            &EditOptions::new(),
        );
        assert!(
            r.is_ok() && text(&s, ann) == "bob\nstart\na row of ann's\nmore\n",
            "row {row}: the edit made before the stop lands: {r:?}, {:?}",
            text(&s, ann)
        );
        let e = s
            .edit_at_base(ann, ROOT, had, hunk(8, 12, "word"), &EditOptions::new())
            .unwrap_err();
        assert_eq!(e.id(), "MPC-E111", "control {row}: {e:?}");
        let said = e.to_json();
        assert!(
            said.contains(&format!("\"at_version\":{had},")),
            "row {row}: the conflict is placed at version {had}, the one before bob's: {said}"
        );
    }
}

/// What stays refused: a version that was lost itself, and one whose change is gone from a store
/// that says nothing of it.
#[test]
fn a_lost_base_and_a_missing_change_are_still_refused() {
    for doc in docs() {
        let row = format!("refused, {:?}", doc.0.path);
        let l = Life::new("lost-refused", config());
        let s = l.open(&doc);
        let c = person(&s, "ann").conn;
        let first = append(&s, c, "one").version;
        append(&s, c, "two");
        let l = l.stop();
        let s = l.open(&doc);
        let c = person(&s, "ann").conn;
        let next = append(&s, c, "three").version;
        for lost in [first + 2, next - 1] {
            let e = s.events_since(c, lost);
            assert!(
                e.as_ref().is_err_and(|e| e.id() == "MPC-E112"),
                "row {row}: lost version {lost} is no base: {e:?}"
            );
        }
        // the change after `first` gone from its records
        let w = l.store.begin_write(crate::store::KIT).unwrap();
        w.open_table(redb::TableDefinition::<(u64, u64), &[u8]>::new("changes"))
            .unwrap()
            .remove((l.id(&doc.0), first + 1))
            .unwrap();
        w.commit().unwrap();
        let e = s.events_since(c, first);
        assert!(
            e.as_ref().is_err_and(|e| e.id() == "MPC-E112"),
            "row {row}: a change that isn't there and wasn't lost is never passed over: {e:?}"
        );
        let l = l.stop();
        let s = l.open(&doc);
        let e = s.events_since(person(&s, "ann").conn, first);
        assert!(
            e.as_ref().is_err_and(|e| e.id() == "MPC-E112"),
            "row {row}: nor once the doc is loaded again: {e:?}"
        );
    }
}

/// The live window is so many changes, not so many numbers, at both sides of its limit; and the
/// empty ones one answer may hold are as many, no more.
#[test]
fn the_window_counts_changes() {
    for doc in docs() {
        let row = format!("limit, {:?}", doc.0.path);
        let mut c = config();
        c.live_window_events = 3;
        let l = Life::new("lost-limit", c);
        let s = l.open(&doc);
        let ann = person(&s, "ann").conn;
        let had = append(&s, ann, "one").version;
        append(&s, ann, "two");
        let l = l.stop();
        let s = l.open(&doc);
        let ann = person(&s, "ann").conn;
        append(&s, ann, "three");
        append(&s, ann, "four");
        let edit = |text: &str| {
            s.edit_at_base(ann, ROOT, had, hunk(0, 0, text), &EditOptions::new())
                .map(|_| ())
        };
        let third = edit("fourth since\n");
        assert!(
            third.is_ok(),
            "row {row}: three changes since {had} are in a window of three: {third:?}"
        );
        let fourth = edit("fifth since\n");
        assert!(
            fourth.as_ref().is_err_and(|e| e.id() == "MPC-E112"),
            "row {row}: four aren't: {fourth:?}"
        );
        let many = s.events_since(ann, had + 1);
        assert!(
            many.as_ref().is_err_and(|e| e.id() == "MPC-E112"),
            "row {row}: an answer with some thirty empty ones is over a limit of three: {many:?}"
        );
    }
}

/// Who made a change is known for as many changes as the window holds, the lost numbers among them
/// not counted: after a compaction, the oldest change of the window is still its connection's.
#[test]
fn the_oldest_change_of_the_window_is_still_its_connections() {
    for doc in docs() {
        let row = format!("whose, {:?}", doc.0.path);
        let mut c = config();
        c.live_window_events = 40;
        c.unload_compact_entries = 1;
        c.reuse_person_writers = true;
        let l = Life::new("lost-whose", c);
        let s = l.open(&doc);
        let join = |s: &Session, pid: &str| {
            let p = Participant::new(pid, pid, "#123456", ParticipantKind::Person, "tab");
            s.join_with(p, Stay::Held, &JoinOptions::new().device("d"))
                .unwrap()
        };
        let day = || l.h.now.fetch_add(25 * 3_600_000, Ordering::SeqCst);
        // three tabs of ann's, one after the other, on one writer: the second's and the third's
        // changes each have a mark
        let first = join(&s, "ann");
        append(&s, first.conn, "her first tab");
        s.leave(first.conn).unwrap();
        day();
        let second = join(&s, "ann");
        let (had, before) = (s.read(second.conn).unwrap().version, text(&s, second.conn));
        for i in 0..5 {
            append(&s, second.conn, &format!("a{i}"));
        }
        s.leave(second.conn).unwrap();
        day();
        let third = join(&s, "ann");
        for i in 5..10 {
            append(&s, third.conn, &format!("a{i}"));
        }
        assert_eq!(
            [first.client, second.client],
            [third.client; 2],
            "control {row}: one writer"
        );
        let l = l.stop();
        let s = l.open(&doc);
        let bob = join(&s, "bob");
        for i in 0..28 {
            append(&s, bob.conn, &format!("b{i}"));
        }
        // a mark of the newest connection's drops those the window is past
        let eve = join(&s, "eve");
        append(&s, eve.conn, "e");
        s.leave(eve.conn).unwrap();
        l.h.now.fetch_add(25 * 3_600_000, Ordering::SeqCst);
        let eve = join(&s, "eve");
        append(&s, eve.conn, "e again");
        for c in [bob.conn, eve.conn] {
            s.leave(c).unwrap();
        }
        drop(s);
        l.h.now.fetch_add(l.c.idle_unload_ms, Ordering::SeqCst);
        assert_eq!(l.m.unload_idle().unwrap(), 1, "control {row}: unloaded");
        let s = l.open(&doc);
        let back = join(&s, "ann");
        let real = caught_up(&row, &s, back.conn, had, &before);
        assert_eq!(real.len(), 40, "control {row}: the window is full");
        for (i, e) in real[..10].iter().enumerate() {
            let tab = if i < 5 { second } else { third };
            assert_eq!(
                (e.pid.as_str(), e.client),
                ("ann", tab.wire_id),
                "row {row}: change {} (a{i}) is its own tab's",
                e.version
            );
        }
    }
}

/// An outside save that takes someone's text out, the first change after a stop: their note names
/// the version that holds the text.
#[test]
fn an_outside_saves_note_after_a_stop_names_the_version_that_holds_the_text() {
    let l = Life::new("lost-note", config());
    let (root, k) = (l.d.join("ws"), key("y.md"));
    let file = root.join("y.md");
    std::fs::write(&file, "start\nend\n").unwrap();
    let open = |l: &Life| l.m.open_file(Arc::new(MD), &k, &file, &root).unwrap();
    let s = open(&l);
    let ann = person(&s, "ann").conn;
    append(&s, ann, "ann wrote this line");
    s.flush(ann).unwrap();
    let l = l.stop();
    let s = open(&l);
    let ann = person(&s, "ann").conn;
    l.h.now.fetch_add(10_000, Ordering::SeqCst);
    std::fs::write(&file, "start\nend\nsaved outside\n").unwrap();
    s.file_changed().unwrap();
    let now = s.read(ann).unwrap().version;
    assert!(
        now > 30,
        "control: the save is the first change after ({now})"
    );
    let notes = s.take_notes(ann).unwrap();
    let o = notes.notes[0].overwrite.as_ref().expect("control: a note");
    assert_eq!(o.change, now, "row note: the save's own number");
    let held = o.version.map(|v| s.show(ann, v).unwrap()[0].1.clone());
    assert!(
        held.as_ref()
            .is_some_and(|t| t.contains("ann wrote this line")),
        "row note: the version before the save is named, and holds the line: {held:?}"
    );
}

const GRID: &str = "v0x0,v0x1\nv1x0,v1x1\nv2x0,v2x1\n";

fn key_of(s: &str) -> crate::elem::Key {
    crate::elem::Key::new(s).unwrap()
}

/// One table op by `c`.
fn op(
    s: &Session,
    c: ConnId,
    f: impl FnOnce(&mut Table) -> std::result::Result<Vec<Edit>, table::TableError>,
) {
    s.edit_ops_with(c, &EditOptions::new(), |v| {
        let mut t = v.table().map_err(|e| e.to_string())?;
        f(&mut t).map_err(|e| e.to_string())
    })
    .map(drop)
    .unwrap_or_else(|e| panic!("a table op: {e:?}"));
}

/// A table: a revert over a stop puts the whole row back; and the note about a value a change
/// overrode names that change by its own number, when it is the first one after a stop.
#[test]
fn a_tables_revert_and_its_notes_step_over_a_stop() {
    let k = key("t.csv");
    let open = |l: &Life| {
        l.m.open(Arc::new(grid_pack::GridLite), &k, Some(GRID.as_bytes()))
            .unwrap()
    };
    for what in ["a revert", "a write", "a restore", "a drop"] {
        let mut l = Life::new("lost-grid", config());
        let mut s = open(&l);
        let (mut p, b) = (person(&s, "p1").conn, bot(&s).0);
        let was = s.name_version(b, "before", None).unwrap();
        let base = s.read(b).unwrap().version;
        let opts = GridWriteOptions::default();
        // (the first line is the header, r1 and r2 the two after it)
        let rewritten = "v0x0,v0x1\nv1x0,n1\nv2x0,n2\n";
        let wrote = base + 1;
        if what == "a revert" {
            s.write_base_grid(b, base, rewritten.as_bytes(), &opts)
                .unwrap();
            // lost numbers between the change reverted and the next one to its row
            l = l.stop();
            s = open(&l);
            p = person(&s, "p1").conn;
        }
        op(&s, p, |t| t.set_cell(&key_of("r2"), &key_of("c1"), "E"));
        if what == "a drop" {
            op(&s, p, |t| t.delete_row(&key_of("r2")));
        }
        l = l.stop();
        s = open(&l);
        let (p, b) = (person(&s, "p1").conn, bot(&s).0);
        let before = s.read(b).unwrap().version;
        match what {
            "a revert" => {
                let r = s.revert(b, wrote, false).unwrap();
                assert!(
                    matches!(r, UndoOutcome::Applied { .. }),
                    "row {what}: the whole row is put back over the lost numbers: {r:?}"
                );
                assert_eq!(
                    String::from_utf8(s.read(b).unwrap().bytes).unwrap(),
                    GRID,
                    "row {what}: as it was"
                );
            }
            "a write" => {
                let r = s.write_live_grid(b, base, GRID.replace("v2x0", "W").as_bytes(), &opts);
                r.unwrap();
            }
            "a restore" => drop(s.restore(b, was).unwrap()),
            _ => drop(s.drop_deleted(b).unwrap()),
        }
        let now = s.read(b).unwrap().version;
        assert!(
            now > before + 30,
            "control {what}: the first change after the stop ({before}, then {now})"
        );
        let notes = s.take_notes(p).unwrap();
        let o = notes.notes.first().and_then(|n| n.overwrite.as_ref());
        assert_eq!(
            o.map(|o| o.change),
            Some(now),
            "row {what}: the note to p1 names the change by its number: {notes:?}"
        );
    }
}

/// Where everybody shares (cap 1), an id a tab may still be told a change under stays taken at a
/// load after a stop that lost numbers: the live window is counted as `since` counts it, in
/// numbers, so the connection of a change a tab can still ask for is never given its id again.
/// Plant `logged-ids-by-changes` (the window counted in changes, as if no number was lost) caught
/// at "still gone by".
#[test]
fn an_id_a_tab_may_still_be_told_stays_taken_after_lost_numbers() {
    const WINDOW: u64 = 40;
    for doc in docs() {
        let row = format!("cap 1, {:?}", doc.0.path);
        let mut c = config_at(1);
        c.live_window_events = WINDOW;
        let l = Life::new("lost-ids", c);
        let s = l.open(&doc);
        let ann = person(&s, "ann");
        assert!(ann.shared_writer, "control {row}: ann shares");
        let had = s.read(ann.conn).unwrap().version;
        let hers = append(&s, ann.conn, "ann's").version;
        let l = l.stop();
        let s = l.open(&doc);
        let bob = person(&s, "bob");
        let mut last = 0;
        for i in 0..10 {
            last = append(&s, bob.conn, &format!("bob {i}")).version;
        }
        assert!(
            last - hers >= WINDOW,
            "control {row}: past the window in changes ({hers}, then {last})"
        );
        // loaded again, at the version bob left it
        assert!(
            l.m.close(&doc.0, "a test's reload").unwrap(),
            "control {row}"
        );
        let s = l.open(&doc);
        assert_eq!(s.status().unwrap().version, last, "control {row}: reloaded");
        let cy = person(&s, "cy");
        assert!(
            s.id_gone_by_for_tests(ann.wire_id).unwrap(),
            "row {row}: her id is still gone by, so no connection is given it"
        );
        // and it has to be: a tab that saw `had` is still told her change, under that id
        let told = s.events_since(cy.conn, had);
        let told = told.unwrap_or_else(|e| panic!("control {row}: since {had}: {e:?}"));
        assert!(
            told.iter()
                .any(|e| e.version == hers && e.client == ann.wire_id),
            "control {row}: her change, under her id: {told:?}"
        );
    }
}
