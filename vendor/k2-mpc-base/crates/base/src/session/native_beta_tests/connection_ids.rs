//! A connection's id ([`Joined::wire_id`]): never another connection's, though a person's writer
//! goes from one of their connections to the next (`live/lives.rs`, `store/lives.rs`).
//!
//! What it is for: a tab falls asleep with an edit nobody answered. While it sleeps another
//! connection of the same person is given its writer and types. When the tab comes back it asks
//! what changed, and looks for its own edit by the id it was told. Told the writer, it took the
//! other's changes for its edit, and the person's words were gone. Each row asks what such a tab
//! would take for its own ([`Tab::own`]).
//!
//! Plants (`MPC_BETA_PLANT`), each run alone: `wire-id-is-the-writers` (every connection told the
//! writer, as it was), `life-marks-not-stored` (which connection made a change forgotten at a
//! restart), `life-marks-never-dropped` (a mark for every visit, for good).

use super::*;
use crate::store::Seq;

const HOUR: u64 = 3_600_000;

/// How a host asks for the person's writer again.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Ask {
    /// With a device key.
    Key,
    /// With none, on a native doc: the store is the device there.
    Store,
}

impl Ask {
    fn opts(self) -> JoinOptions {
        match self {
            Ask::Key => JoinOptions::new().device("ada"),
            Ask::Store => JoinOptions::new(),
        }
    }
}

/// Every way a writer goes to the person's next connection, on each engine.
fn ways() -> Vec<(Col, Ask)> {
    let store = cols().into_iter().filter(|c| c.native());
    let key = cols().into_iter().map(|c| (c, Ask::Key));
    key.chain(store.map(|c| (c, Ask::Store))).collect()
}

/// A tab: what it was told when it joined, and the version it had when its edit went out.
struct Tab {
    j: Joined,
    had: Seq,
}

impl Tab {
    /// The changes in `evs` it takes for its own, as a client does: an edit under its id, after the
    /// version it had.
    fn own(&self, evs: &[ChangeEvent]) -> Vec<Seq> {
        evs.iter()
            .filter(|e| e.kind == ChangeKind::Edit && e.client == self.j.wire_id)
            .filter(|e| e.version > self.had)
            .map(|e| e.version)
            .collect()
    }
}

fn opened(f: &Fx) -> Arc<Session> {
    f.mgr.open(Arc::new(MD), &key("a.md"), None).unwrap()
}

fn tab(s: &Session, ask: Ask) -> Tab {
    let j = s.join_with(person("ada"), Stay::Held, &ask.opts()).unwrap();
    let had = j.version;
    Tab { j, had }
}

fn typed(s: &Session, c: ConnId, t: &str) -> Seq {
    edit(s, c, vec![ins(0, t)]).version
}

fn since(s: &Session, v: Seq) -> Vec<ChangeEvent> {
    let bob = s.join(person("bob"), Stay::Held).unwrap().conn;
    let evs = s.events_since(bob, v).unwrap();
    s.leave(bob).unwrap();
    evs
}

fn doc(tag: &str, col: Col) -> (Fx, Arc<Session>) {
    let f = fx(tag, config(true));
    let s = f.make(&key("a.md"), b"# T\n", col);
    (f, s)
}

/// The rows' config at writers cap `cap`, set here and never read from the environment (0: no cap;
/// 1: everybody but the import writes under the doc's shared writer, `live/shared.rs`).
fn at_cap(cap: usize) -> Config {
    Config {
        writers_max: cap,
        ..config(true)
    }
}

/// [`doc`] at writers cap `cap`.
fn doc_at(tag: &str, col: Col, cap: usize) -> (Fx, Arc<Session>) {
    let f = fx(tag, at_cap(cap));
    let s = f.make(&key("a.md"), b"# T\n", col);
    (f, s)
}

/// The doc's shared writer as the session has it: none until a change needs one.
fn shared_of(s: &Session) -> Option<u64> {
    s.shared_writer_for_tests().unwrap()
}

/// How many of the doc's writers have an owner (the shared writer has none).
fn owned(f: &Fx) -> usize {
    f.store.clients_of(f.id(&key("a.md"))).unwrap().len()
}

/// A sleeping tab, its writer handed on past the park, and back: nothing the next holder types is
/// its own, and an edit of its own that landed is. Live, in what `since` answers, and after a
/// restart; for a writer's first connection and for a later one. Plants `wire-id-is-the-writers`
/// (caught at "another's change") and `life-marks-not-stored` (caught at "after a restart"). At
/// cap 1 every tab edits under the doc's shared writer, the same one throughout, and the same
/// holds: each finds its own changes alone, and nobody's visits add an owned writer.
#[test]
fn a_sleeping_tab_never_takes_the_next_holders_changes_for_its_own() {
    for cap in [0, 1] {
        for (col, ask) in ways() {
            for first in [true, false] {
                sleeper(cap, col, ask, first);
            }
        }
    }
}

fn sleeper(cap: usize, col: Col, ask: Ask, first: bool) {
    let what = format!("cap {cap}: {col:?} {ask:?}, the writer's first connection {first}");
    let (mut f, s) = doc_at("sleeper", col, cap);
    let owners = owned(&f);
    if !first {
        let before = tab(&s, ask);
        typed(&s, before.j.conn, "before ");
        s.leave(before.j.conn).unwrap();
        f.advance(25 * HOUR);
    }
    let a = tab(&s, ask);
    match cap {
        0 => assert_eq!(a.j.wire_id == a.j.client, first, "control: {what}"),
        _ => assert!(a.j.shared_writer, "control: {what}: it shares"),
    }
    let landed = typed(&s, a.j.conn, "landed ");
    let under = shared_of(&s);
    s.leave(a.j.conn).unwrap();
    f.advance(25 * HOUR);
    let bob = s.join(person("bob"), Stay::Held).unwrap().conn;
    let live = s.subscribe(bob).unwrap();
    let b = tab(&s, ask);
    if cap == 0 {
        assert_eq!(
            b.j.client, a.j.client,
            "control: {what}: its writer went on"
        );
    }
    let next = typed(&s, b.j.conn, "next ");
    if cap == 1 {
        let now = shared_of(&s);
        assert!(
            under.is_some() && now == under,
            "control: {what}: its writer went on: {under:?}, {now:?}"
        );
    }
    let told: Vec<_> = live.try_iter().map(|e| (e.version, e.client)).collect();
    assert_eq!(
        told,
        [(next, b.j.wire_id)],
        "row: {what}: live, the connection's id"
    );
    let evs = since(&s, a.had);
    assert_eq!(
        a.own(&evs),
        [landed],
        "row: {what}: another's change is not its own"
    );
    assert_eq!(b.own(&evs), [next], "row: {what}: the next holder's is");
    drop(s);
    let c = f.config.clone();
    f.restart(c);
    let s = opened(&f);
    let evs = since(&s, a.had);
    assert_eq!(
        a.own(&evs),
        [landed],
        "row: {what}: after a restart, its own"
    );
    assert_eq!(
        b.own(&evs),
        [next],
        "row: {what}: after a restart, the next's"
    );
    // a third connection on the same writer, after the restart
    f.advance(25 * HOUR);
    let t = tab(&s, ask);
    if cap == 0 {
        assert_eq!(t.j.client, a.j.client, "control: {what}: and on again");
    }
    let third = typed(&s, t.j.conn, "third ");
    if cap == 1 {
        let now = shared_of(&s);
        assert_eq!(now, under, "control: {what}: and on again");
    }
    let evs = since(&s, a.had);
    assert_eq!(a.own(&evs), [landed], "row: {what}: nor a third's");
    assert_eq!(b.own(&evs), [next], "row: {what}: nor for the second");
    assert_eq!(t.own(&evs), [third], "row: {what}: the third's own");
    let mut ids = vec![a.j.wire_id, b.j.wire_id, t.j.wire_id];
    ids.dedup();
    assert_eq!(ids.len(), 3, "row: {what}: an id for each connection");
    if cap == 1 {
        assert_eq!(owned(&f), owners, "row: {what}: no writer added");
        let sh = under.unwrap();
        assert!(
            !ids.contains(&sh),
            "row: {what}: no id is the shared writer's"
        );
    }
}

/// A kill between an edit that landed and its answer: the store as it was while the tab was there,
/// opened again. On the standard engine the tab's writer goes to the person's next tab once its
/// park (from that open on) is over; a native doc's is retired. Either way the tab finds its edit
/// and nothing else. At cap 1 the tabs have no writer of their own: the doc's shared writer is the
/// one that goes on (the standard engine) or is drawn afresh (native: the copy is another
/// incarnation), no tab goes by its id, and the tab finds its edit and nothing else.
#[test]
fn after_a_kill_a_tab_finds_its_own_edit_and_nothing_else() {
    for cap in [0, 1] {
        for (col, ask) in ways() {
            for first in [true, false] {
                after_a_kill(cap, col, ask, first);
            }
        }
    }
}

fn after_a_kill(cap: usize, col: Col, ask: Ask, first: bool) {
    let what = format!("cap {cap}: {col:?} {ask:?}, the writer's first connection {first}");
    let (f, s) = doc_at("kill", col, cap);
    let owners = owned(&f);
    if !first {
        let before = tab(&s, ask);
        typed(&s, before.j.conn, "before ");
        s.leave(before.j.conn).unwrap();
        f.advance(25 * HOUR);
    }
    let a = tab(&s, ask);
    if cap == 0 {
        assert_eq!(a.j.wire_id == a.j.client, first, "row: {what}: its own id");
    }
    let landed = typed(&s, a.j.conn, "landed ");
    let under = shared_of(&s);
    if cap == 1 {
        assert!(a.j.shared_writer, "control: {what}: it shares");
        assert!(
            under.is_some() && under != Some(a.j.wire_id),
            "row: {what}: its own id, never the shared writer's: {}, {under:?}",
            a.j.wire_id
        );
    }
    let left = f.dir.join("left.redb");
    fs::write(&left, f.store.file_bytes_for_tests().unwrap()).unwrap();
    let store = Arc::new(DocStore::open(&left).unwrap());
    let m = manager(&store, &f.host, f.config.clone());
    let s = m.open(Arc::new(MD), &key("a.md"), None).unwrap();
    f.advance(25 * HOUR);
    let b = tab(&s, ask);
    if cap == 0 {
        let went_on = b.j.client == a.j.client;
        assert_eq!(went_on, !col.native(), "row: {what}: the writer");
    }
    let next = typed(&s, b.j.conn, "next ");
    if cap == 1 {
        let now = shared_of(&s);
        let went_on = now == under;
        assert_eq!(
            went_on,
            !col.native(),
            "row: {what}: the shared writer: {under:?}, then {now:?}"
        );
        assert!(
            now.is_some() && ![a.j.wire_id, b.j.wire_id].contains(&now.unwrap()),
            "row: {what}: no tab goes by the shared writer's id"
        );
        let held = store.clients_of(f.id(&key("a.md"))).unwrap().len();
        assert_eq!(held, owners, "row: {what}: no writer added");
    }
    let evs = since(&s, a.had);
    assert_eq!(a.own(&evs), [landed], "row: {what}: its own edit alone");
    assert_eq!(b.own(&evs), [next], "row: {what}: the next tab's");
    drop(s);
    m.release().unwrap();
}

/// A person's command line draws from the same writers as their tabs (`device_stateless` with the
/// tab's key): what it writes on a sleeping tab's writer isn't the tab's. Plant
/// `wire-id-is-the-writers` caught at "the command line's".
#[test]
fn the_command_lines_changes_are_not_a_sleeping_tabs() {
    for col in cols() {
        let (f, s) = doc("cli", col);
        let a = tab(&s, Ask::Key);
        let landed = typed(&s, a.j.conn, "landed ");
        s.leave(a.j.conn).unwrap();
        f.advance(25 * HOUR);
        let cli = JoinOptions::new().shared(true).device_stateless("ada");
        let mut p = person("ada");
        p.via = "cli".into();
        let mut writes = Vec::new();
        for _ in 0..3 {
            let j = s.join_with(p.clone(), Stay::UntilIdle, &cli).unwrap();
            assert_eq!(j.client, a.j.client, "control: {col:?}: the tab's writer");
            // the next verb of the same stay shares the connection, and its id
            let again = s.join_with(p.clone(), Stay::UntilIdle, &cli).unwrap();
            assert_eq!(
                (again.conn, again.wire_id),
                (j.conn, j.wire_id),
                "row: {col:?}"
            );
            writes.push(typed(&s, j.conn, "cli "));
            s.leave(j.conn).unwrap();
        }
        let evs = since(&s, a.had);
        assert_eq!(evs.len(), 1 + writes.len(), "control: {col:?}");
        assert_eq!(
            a.own(&evs),
            [landed],
            "row: {col:?}: not the command line's"
        );
    }
}

/// The roster and the carets name the connection too: a client hides its own by it, so a tab on a
/// writer another had sees every other's caret and not its own twice. Plant
/// `wire-id-is-the-writers` caught at "its own id".
#[test]
fn carets_and_the_roster_name_the_connection() {
    for (col, ask) in ways() {
        let (f, s) = doc("roster", col);
        let a = tab(&s, ask);
        typed(&s, a.j.conn, "a ");
        s.leave(a.j.conn).unwrap();
        f.advance(25 * HOUR);
        let bob = s.join(person("bob"), Stay::Held).unwrap().conn;
        let seen = s.subscribe_roster(bob).unwrap();
        let b = tab(&s, ask);
        assert_eq!(b.j.client, a.j.client, "control: {col:?}");
        assert_ne!(b.j.wire_id, a.j.wire_id, "row: {col:?}: its own id");
        s.set_cursor(b.j.conn, ROOT, At::Byte(0), At::Byte(1))
            .unwrap();
        f.advance(1_000);
        f.mgr.flush_rosters();
        let of = |e: &RosterEntry| e.devices.iter().map(|d| d.client).collect::<Vec<_>>();
        let rows = s.roster(bob).unwrap();
        let ada = rows.iter().find(|e| e.participant.pid == "ada").unwrap();
        assert_eq!(of(ada), [b.j.wire_id], "row: {col:?}: the roster");
        let carets: Vec<_> = seen
            .try_iter()
            .filter_map(|e| match e {
                RosterEvent::Cursor { client, .. } => Some(client),
                _ => None,
            })
            .collect();
        assert_eq!(
            carets,
            [Some(b.j.wire_id)],
            "row: {col:?}: the caret's event"
        );
    }
}

/// A tab whose own lease is still its own comes back as itself (`JoinOptions::reclaim`): the same
/// writer, and the same id, in this load and after a restart. One that typed nothing before a
/// restart gets a new id: nothing is told by the old one. At cap 1 the lease is the tab's handle's
/// (it shares the doc's writer): in this load the reclaim keeps it and the id; after a restart the
/// handle is nobody's writer to keep, so the reclaim is told its lease ended and goes by a new id,
/// never one another connection went by, and each id still finds its own changes alone.
#[test]
fn a_reclaim_that_keeps_its_writer_keeps_its_id() {
    for cap in [0, 1] {
        for col in cols() {
            for typed_first in [true, false] {
                reclaim(cap, col, typed_first);
            }
        }
    }
}

fn reclaim(cap: usize, col: Col, typed_first: bool) {
    let what = format!("cap {cap}: {col:?}, it had typed {typed_first}");
    let (mut f, s) = doc_at("reclaim", col, cap);
    let old = tab(&s, Ask::Key);
    typed(&s, old.j.conn, "old ");
    s.leave(old.j.conn).unwrap();
    f.advance(25 * HOUR);
    let a = tab(&s, Ask::Key);
    let mut mine = Vec::new();
    if typed_first {
        mine.push(typed(&s, a.j.conn, "a "));
    }
    s.leave(a.j.conn).unwrap();
    let back = |s: &Session, l: WriterLease| {
        let o = Ask::Key.opts().reclaim(l).replacing(a.j.wire_id);
        s.join_with(person("ada"), Stay::Held, &o).unwrap()
    };
    let b = back(&s, a.j.lease.unwrap());
    assert!(b.kept && b.client == a.j.client, "control: {what}");
    assert_eq!(b.wire_id, a.j.wire_id, "row: {what}: in this load");
    if cap == 1 {
        assert!(
            a.j.shared_writer && b.shared_writer,
            "control: {what}: they share"
        );
    }
    s.leave(b.conn).unwrap();
    drop(s);
    let c = f.config.clone();
    f.restart(c);
    let s = opened(&f);
    let c = back(&s, b.lease.unwrap());
    assert_ne!(
        c.wire_id, old.j.wire_id,
        "row: {what}: never the first one's"
    );
    if cap == 0 {
        assert!(c.kept, "control: {what}: after a restart");
        assert_eq!(
            c.wire_id == a.j.wire_id,
            typed_first,
            "row: {what}: after a restart"
        );
        return;
    }
    assert!(
        !c.kept && c.prev_ended.is_some() && c.shared_writer,
        "row: {what}: after a restart, told its lease ended: {:?}",
        c.prev_ended
    );
    assert_ne!(
        c.wire_id, a.j.wire_id,
        "row: {what}: after a restart, a new id"
    );
    let c = Tab { j: c, had: a.had };
    let last = typed(&s, c.j.conn, "c ");
    let evs = since(&s, a.had);
    assert_eq!(a.own(&evs), mine, "row: {what}: the old id's, its own");
    assert_eq!(c.own(&evs), [last], "row: {what}: the new id's, its own");
}

/// A year of visits leaves no pile of marks: at most two a writer, and one for each visit that
/// typed within the live window. Plant `life-marks-never-dropped` caught at "the marks after a year".
/// At cap 1 every visit edits under the doc's shared writer, whose changes name their connection:
/// no mark at all, no writer added, what a compaction keeps of who made what stays within the
/// window, the last visit finds its own change alone, and a tab from the first day is told to take
/// the whole text (`MPC-E112`).
#[test]
fn the_marks_level_off_over_a_year() {
    for cap in [0, 1] {
        for col in cols() {
            year(cap, col);
        }
    }
}

fn year(cap: usize, col: Col) {
    let what = format!("cap {cap}: {col:?}");
    let mut c = at_cap(cap);
    c.live_window_events = 40;
    let mut f = fx("year", c);
    let mut s = f.make(&key("a.md"), b"# T\n", col);
    let id = f.id(&key("a.md"));
    let owners = owned(&f);
    let mut at = Vec::new();
    let mut shared = Vec::new();
    let mut last = None;
    for day in 1..=365u64 {
        for _ in 0..4 {
            let t = tab(&s, Ask::Key);
            let v = typed(&s, t.j.conn, "x");
            s.leave(t.j.conn).unwrap();
            f.advance(6 * HOUR);
            last = Some((t, v));
        }
        if [1, 30, 365].contains(&day) {
            let writers = s.person_writers_for_tests().unwrap().len();
            at.push((day, s.life_marks_for_tests().unwrap().len(), writers));
            let runs = f.store.compacted_runs(id, 0).unwrap().len();
            let rows = f.store.person_writers(id).unwrap().len();
            shared.push((day, owned(&f), rows, runs));
        }
        if day % 30 == 0 {
            drop(s);
            let c = f.config.clone();
            f.restart(c);
            s = opened(&f);
        }
    }
    println!("MARKS {what} (day, marks, writers): {at:?}");
    if cap == 0 {
        let (_, marks, writers) = at[2];
        assert!(
            writers <= 6,
            "control: {what}: the writers level off: {at:?}"
        );
        assert!(
            marks <= 2 * writers + 41,
            "row: {what}: the marks after a year: {at:?}"
        );
        assert!(
            marks <= at[1].1 + 2,
            "row: {what}: level since day 30: {at:?}"
        );
        // what went is nobody's: the oldest changes still read as no connection anybody knows
        let marks = s.life_marks_for_tests().unwrap();
        assert!(marks.iter().any(|m| m.2 == 0), "row: {what}: {marks:?}");
        return;
    }
    println!("SHARED {what} (day, owned, person rows, runs): {shared:?}");
    assert!(
        at.iter().all(|a| a.1 == 0),
        "row: {what}: no mark at all: {at:?}"
    );
    assert!(
        shared.iter().all(|x| x.1 == owners && x.2 == 0),
        "row: {what}: no writer added: {shared:?} (owned at the start {owners})"
    );
    assert!(
        shared.iter().all(|x| x.3 <= 41),
        "row: {what}: what a compaction keeps stays within the window: {shared:?}"
    );
    let (t, v) = last.unwrap();
    assert_eq!(
        t.own(&since(&s, t.had)),
        [v],
        "row: {what}: the last visit's own"
    );
    let bob = s.join(person("bob"), Stay::Held).unwrap().conn;
    let first = s.events_since(bob, 1).map(|e| e.len());
    assert!(
        first.as_ref().is_err_and(|e| e.id() == "MPC-E112"),
        "row: {what}: from the first day, the whole text: {first:?}"
    );
}

/// Deleting the doc takes its marks, and so does the next open when a kit that doesn't know them
/// deleted it. At cap 1 the visits leave no mark (each change under the doc's shared writer names
/// its connection), and deleting the doc takes the store's row of its shared writer.
#[test]
fn a_deleted_docs_marks_go() {
    for cap in [0, 1] {
        for col in cols() {
            let what = format!("cap {cap}: {col:?}");
            let (f, s) = doc_at("deleted", col, cap);
            for _ in 0..2 {
                let t = tab(&s, Ask::Key);
                typed(&s, t.j.conn, "x");
                s.leave(t.j.conn).unwrap();
                f.advance(25 * HOUR);
            }
            let id = f.id(&key("a.md"));
            let marks = f.store.life_marks(id).unwrap().len();
            assert_eq!(marks, 1 - cap, "row: {what}: one, or at cap 1 none");
            let shared = || f.store.shared_writers_for_tests(id).unwrap().len();
            if cap == 1 {
                assert_eq!(shared(), 1, "control: {what}: the shared writer's row");
            }
            drop(s);
            f.mgr.delete_doc(&key("a.md")).unwrap();
            assert_eq!(f.store.life_marks(id).unwrap(), [], "row: {what}");
            if cap == 1 {
                assert_eq!(shared(), 0, "row: {what}: the shared writer's row goes");
            }
        }
    }
}

/// The same once the doc left memory and its log was compacted, as after any quiet ten minutes:
/// the compaction keeps who made each change still in the window, one that only deleted too. Two
/// tabs of one person, each on a writer of its own, so one of the two has the lowest. And for a log
/// a kit before this one compacted: the writer is read from the text the change holds, or is its
/// author's only one; else the change is nobody's (0), never guessed. Plants
/// `compacted-writer-guessed` (caught at "only its own") and `compacted-writers-not-kept` (caught
/// at "what it deleted too"). At cap 1 everybody edits under the doc's shared writer: the
/// compaction keeps each change's connection all the same; after an older kit's compaction which
/// tab made a change is nobody's (0), never another tab's, the documented price of sharing.
#[test]
fn a_compacted_change_is_never_another_tabs() {
    for cap in [0, 1] {
        for (col, ask) in ways() {
            compacted(cap, col, ask);
        }
    }
}

fn compacted(cap: usize, col: Col, ask: Ask) {
    let what = format!("cap {cap}: {col:?} {ask:?}");
    let mut c = at_cap(cap);
    c.unload_compact_entries = 1;
    let mut f = fx("compacted", c);
    let s = f.make(&key("a.md"), b"# Title\n", col);
    let bob = s.join(person("bob"), Stay::Held).unwrap().conn;
    let (a, b) = (tab(&s, ask), tab(&s, ask));
    match cap {
        0 => assert_ne!(a.j.client, b.j.client, "control: {what}"),
        _ => assert!(a.j.shared_writer && b.j.shared_writer, "control: {what}"),
    }
    let mine = typed(&s, a.j.conn, "a ");
    let others = typed(&s, b.j.conn, "b ");
    let cut = |c: ConnId| {
        let insert = String::new();
        let (start, end) = (0, 1);
        edit(&s, c, vec![Hunk { start, end, insert }]).version
    };
    let (cut_b, cut_bob) = (cut(b.j.conn), cut(bob));
    for c in [a.j.conn, b.j.conn, bob] {
        s.leave(c).unwrap();
    }
    // and on a writer that went on: the second connection's, after the first's
    f.advance(25 * HOUR);
    let (x, y) = (tab(&s, ask), tab(&s, ask));
    let later = typed(&s, x.j.conn, "x ");
    s.leave(x.j.conn).unwrap();
    s.leave(y.j.conn).unwrap();
    drop(s);
    f.advance(f.config.idle_unload_ms);
    assert_eq!(f.mgr.unload_idle().unwrap(), 1, "control: {what}: unloaded");
    let s = opened(&f);
    // a native doc keeps its newest 1,024 log rows
    let left = s.status().unwrap().log_entries;
    assert_eq!(left == 0, !col.native(), "control: {what}: {left} log rows");
    let evs = since(&s, a.had);
    assert_eq!(evs.len(), 5, "control: {what}");
    assert_eq!(
        a.own(&evs),
        [mine],
        "row: {what}: the first tab: only its own"
    );
    assert_eq!(
        b.own(&evs),
        [others, cut_b],
        "row: {what}: the second: only its own, what it deleted too"
    );
    assert_eq!(
        x.own(&evs),
        [later],
        "row: {what}: the later one: only its own"
    );
    if col.native() {
        return;
    }
    drop(s);
    f.store.forget_runs_for_tests(f.id(&key("a.md")));
    let c = f.config.clone();
    f.restart(c);
    let evs = since(&opened(&f), a.had);
    if cap == 1 {
        // a kit up to v0.28.1 compacted it: whose connection made a change under the shared
        // writer is nobody's to say
        assert_eq!(evs.len(), 5, "control: {what}: an older kit's");
        let whose: Vec<_> = evs.iter().map(|e| (e.version, e.client)).collect();
        assert!(
            whose.iter().all(|w| w.1 == 0),
            "row: {what}: an older kit's: each change nobody's: {whose:?}"
        );
        for (t, which) in [(&a, "first"), (&b, "second"), (&x, "later")] {
            let own = t.own(&evs);
            assert!(
                own.is_empty(),
                "row: {what}: an older kit's: the {which} tab takes none for its own: {own:?}"
            );
        }
        return;
    }
    assert_eq!(
        a.own(&evs),
        [mine],
        "row: {what}: an older kit's: only its own"
    );
    assert_eq!(
        b.own(&evs),
        [others],
        "row: {what}: an older kit's: the second"
    );
    assert_eq!(
        x.own(&evs),
        [later],
        "row: {what}: an older kit's: the later one"
    );
    let who = |v: Seq| evs.iter().find(|e| e.version == v).unwrap().client;
    assert_eq!(
        who(cut_b),
        0,
        "row: {what}: a deletion by one of two is nobody's"
    );
    assert_ne!(
        who(cut_bob),
        0,
        "row: {what}: by an author with one writer, theirs"
    );
}

/// What a compaction keeps doesn't pile up: a run for each change of writer in the window, and
/// those past it go. The most a doc can hold is one a change in the window, and it stays so however
/// often the doc is opened and left with nothing typed; deleted, none is left.
#[test]
fn what_a_compaction_keeps_levels_off() {
    let mut c = config(true);
    c.unload_compact_entries = 1;
    c.live_window_events = 10;
    let f = fx("runs", c);
    drop(f.make(&key("a.md"), b"# T\n", Col::Yrs));
    let id = f.id(&key("a.md"));
    let mut kept = Vec::new();
    for _ in 0..8 {
        let s = opened(&f);
        let a = s.join(person("ada"), Stay::Held).unwrap().conn;
        let b = s.join(person("bob"), Stay::Held).unwrap().conn;
        for c in [a, a, a, b, b, a] {
            typed(&s, c, "x");
        }
        s.leave(a).unwrap();
        s.leave(b).unwrap();
        drop(s);
        f.advance(f.config.idle_unload_ms);
        assert_eq!(f.mgr.unload_idle().unwrap(), 1, "control: unloaded");
        kept.push(f.store.compacted_runs(id, 0).unwrap().len());
    }
    // the import's entry, then ada, bob, ada
    assert_eq!(kept[0], 4, "row: one for each change of writer: {kept:?}");
    let last = kept[7];
    assert!(
        last <= 7 && kept[3..].iter().all(|k| *k == last),
        "row: {kept:?}"
    );
    // the worst: every change by another writer than the one before
    for _ in 0..4 {
        let s = opened(&f);
        let a = s.join(person("ada"), Stay::Held).unwrap().conn;
        let b = s.join(person("bob"), Stay::Held).unwrap().conn;
        for c in [a, b, a, b, a, b] {
            typed(&s, c, "x");
        }
        s.leave(a).unwrap();
        s.leave(b).unwrap();
        drop(s);
        f.advance(f.config.idle_unload_ms);
        assert_eq!(f.mgr.unload_idle().unwrap(), 1, "control: unloaded");
    }
    let runs = || f.store.compacted_runs(id, 0).unwrap().len();
    assert_eq!(runs(), 10, "row: the window, no more");
    for _ in 0..3 {
        let s = opened(&f);
        s.join(person("ada"), Stay::UntilIdle).unwrap();
        drop(s);
        f.advance(f.config.idle_unload_ms);
        f.mgr.unload_idle().unwrap();
    }
    assert_eq!(runs(), 10, "row: what `since` still answers for stays");
    f.mgr.delete_doc(&key("a.md")).unwrap();
    assert_eq!(runs(), 0, "row: deleted, none is left");
}

/// No id is drawn twice: a new writer is never an id a connection goes by, nor a connection's id a
/// writer. The draws are forced to the taken ones first. A mark keeps an id taken after a restart.
/// At cap 1 everybody shares the doc's writer: the shared writer, drawn at the first edit, is never
/// a connection's id; a later connection's id is none of the ids taken, the shared writer's
/// neither; and after a restart the log, which names the connection of each change under the
/// shared writer, keeps that id taken.
#[test]
fn a_writer_and_a_connections_id_are_never_the_same_number() {
    for cap in [0, 1] {
        for (col, ask) in ways() {
            draws(cap, col, ask);
        }
    }
}

fn draws(cap: usize, col: Col, ask: Ask) {
    use crate::differential::with_client_draws;
    let what = format!("cap {cap}: {col:?} {ask:?}");
    let (mut f, s) = doc_at("draws", col, cap);
    let a = tab(&s, ask);
    // at cap 1 the shared writer is drawn now: past the id of the connection that edits
    let shared = match cap {
        0 => {
            typed(&s, a.j.conn, "a ");
            0
        }
        _ => {
            with_client_draws([a.j.wire_id, 6_666], || typed(&s, a.j.conn, "a "));
            let sh = shared_of(&s);
            assert_eq!(
                sh,
                Some(6_666),
                "row: {what}: the shared writer, not its id"
            );
            6_666
        }
    };
    s.leave(a.j.conn).unwrap();
    f.advance(25 * HOUR);
    // a later connection's id: not the writer's, nor another's
    let bob = s.join(person("bob"), Stay::Held).unwrap();
    let b = match cap {
        0 => {
            let b = with_client_draws([a.j.client, bob.client, 7_777], || tab(&s, ask));
            assert_eq!(
                (b.j.client, b.j.wire_id),
                (a.j.client, 7_777),
                "row: {what}"
            );
            b
        }
        _ => {
            let (ac, aw, bc, bw) = (a.j.client, a.j.wire_id, bob.client, bob.wire_id);
            let taken = [ac, aw, bc, bw, shared, 7_777];
            let b = with_client_draws(taken, || tab(&s, ask));
            assert_eq!(b.j.wire_id, 7_777, "row: {what}: past every id taken");
            b
        }
    };
    // a new writer: not the id of a connection that only came (at cap 1 nor the shared writer)
    let next = |last: u64| match cap {
        0 => vec![7_777, last],
        _ => vec![7_777, shared, last],
    };
    let cas = with_client_draws(next(8_888), || s.join(person("cas"), Stay::Held));
    let cas = cas.unwrap();
    let id = if cap == 0 { cas.client } else { cas.wire_id };
    assert_eq!(id, 8_888, "row: {what}: while it is here");
    typed(&s, b.j.conn, "b ");
    drop(s);
    let c = f.config.clone();
    f.restart(c);
    let s = opened(&f);
    let dan = with_client_draws(next(9_999), || s.join(person("dan"), Stay::Held));
    let dan = dan.unwrap();
    let (id, by) = match cap {
        0 => (dan.client, "its mark"),
        _ => (dan.wire_id, "the log"),
    };
    assert_eq!(id, 9_999, "row: {what}: after a restart, {by}");
}

/// A person's purge, and (with the native engine) a rewrite of a doc on the standard engine for
/// the native engine (the switch goes one way): what a
/// sleeping tab asks from before is refused or names nobody else's change as its own, and what the
/// person's next tab types after it isn't its own either. The sleeping tab's writer is the lowest
/// number its person ever has, so the plant `compacted-writer-guessed` (the lowest) would name it
/// wherever a compacted writer is read; no arm reads one since the switch back was retired (the
/// plant is caught by `a_compacted_change_is_never_another_tabs`).
#[test]
fn after_a_purge_or_a_rewrite_no_change_is_another_tabs() {
    use crate::differential::with_client_draws;
    for (col, ask) in ways() {
        let mut did = vec!["a purge"];
        if cfg!(feature = "native") && !col.native() {
            did.push("a rewrite");
        }
        for what in &did {
            let (f, s) = doc("rewritten", col);
            let a = with_client_draws([1_000], || tab(&s, ask));
            assert_eq!(a.j.client, 1_000, "control: {col:?} {ask:?}");
            let landed = typed(&s, a.j.conn, "landed ");
            s.leave(a.j.conn).unwrap();
            f.advance(25 * HOUR);
            let b = tab(&s, ask);
            let next = typed(&s, b.j.conn, "next ");
            let s = match *what {
                "a purge" => {
                    let own = s.join(person("own"), Stay::Held).unwrap().conn;
                    let r = PurgeRequest::new(PurgeScope::History);
                    s.purge(own, r).unwrap();
                    s
                }
                _ => {
                    s.leave(b.j.conn).unwrap();
                    drop(s);
                    rewrite(&f, col);
                    opened(&f)
                }
            };
            let bob = s.join(person("bob"), Stay::Held).unwrap();
            f.advance(25 * HOUR);
            let c = tab(&s, ask);
            let last = typed(&s, c.j.conn, "last ");
            let evs = s.events_since(bob.conn, a.had);
            let told = evs.as_ref().map(|e| {
                let own = |t: &Tab| t.own(e);
                (own(&a), own(&b), own(&c))
            });
            println!("AFTER {what} {col:?} {ask:?}: from before it: {told:?}");
            match &told {
                Ok((a, b, _)) => {
                    let only = |of: &[Seq], v: Seq| of.iter().all(|x| *x == v);
                    assert!(
                        only(a, landed) && only(b, next),
                        "row: {col:?} {what}: {told:?}"
                    );
                }
                Err(e) => assert_eq!(e.id(), "MPC-E112", "row: {col:?} {what}"),
            }
            let evs = s.events_since(bob.conn, c.had).unwrap();
            assert!(
                a.own(&evs).is_empty() && b.own(&evs).is_empty(),
                "row: {col:?} {what}"
            );
            assert_eq!(c.own(&evs), [last], "row: {col:?} {what}: its own is");
        }
    }
}

#[cfg(feature = "native")]
fn rewrite(f: &Fx, col: Col) {
    assert!(
        !col.native(),
        "control: {col:?}: the switch goes one way, from the standard engine"
    );
    let r = f
        .mgr
        .switch_to_native(Arc::new(MD), &key("a.md"), "own", &SwitchOptions::new());
    assert!(!r.unwrap().already, "control: {col:?}: rewritten");
}

#[cfg(not(feature = "native"))]
fn rewrite(_: &Fx, _: Col) {}

/// Asked from further back than the live window, `since` is refused as ever (`MPC-E112`): the tab
/// takes the whole text and tells its person of an edit nobody answered. Within it, it is answered,
/// and every mark it needs is there.
#[test]
fn from_before_the_window_a_tab_gets_the_whole_text() {
    for col in cols() {
        let mut c = config(true);
        c.live_window_events = 6;
        let f = fx("window", c);
        let s = f.make(&key("a.md"), b"# T\n", col);
        let mut tabs = Vec::new();
        for _ in 0..8 {
            let t = tab(&s, Ask::Key);
            let v = typed(&s, t.j.conn, "x");
            s.leave(t.j.conn).unwrap();
            f.advance(25 * HOUR);
            tabs.push((t, v));
        }
        let bob = s.join(person("bob"), Stay::Held).unwrap().conn;
        let (mut answered, mut refused) = (0, 0);
        for (i, (t, v)) in tabs.iter().enumerate() {
            match s.events_since(bob, t.had) {
                Ok(evs) => {
                    assert_eq!(t.own(&evs), [*v], "row: {col:?}: visit {i}");
                    answered += 1;
                }
                Err(e) => {
                    assert_eq!(e.id(), "MPC-E112", "row: {col:?}: visit {i}");
                    refused += 1;
                }
            }
        }
        assert_eq!((answered, refused), (6, 2), "control: {col:?}");
    }
}

/// A host that sends no device key hears of it (`AuditEvent::WriterPerVisit`): once a load, when a
/// person's writers have grown with their visits, with the cause and what to do. Never for a host
/// that sends a key, for people who only read, or for an agent. At cap 1 the visits leak nothing
/// (everybody shares the doc's writer), so the notice never comes, in this load or the next, and
/// the person's visits add no writer.
#[test]
fn a_host_with_no_device_key_is_told_once() {
    for cap in [0, 1] {
        told_once(cap);
    }
}

fn told_once(cap: usize) {
    let told = |f: &Fx| {
        let evs = f.host.events.lock().unwrap();
        let of = evs.iter().filter_map(|e| match e {
            AuditEvent::WriterPerVisit {
                pid, writers, why, ..
            } => Some((pid.clone(), *writers, *why)),
            _ => None,
        });
        of.collect::<Vec<_>>()
    };
    let visits = |f: &Fx, s: &Session, p: &Participant, o: &JoinOptions, types: bool| {
        for _ in 0..12 {
            let j = s.join_with(p.clone(), Stay::Held, o).unwrap();
            if types {
                typed(s, j.conn, "x");
            }
            s.leave(j.conn).unwrap();
            f.advance(HOUR);
        }
    };
    let none = JoinOptions::new();
    // a store that is the person's device (native) needs no key: the standard engine only
    let (mut f, s) = doc_at("notice", Col::Yrs, cap);
    let owners = owned(&f);
    visits(&f, &s, &person("bea"), &none, false);
    visits(&f, &s, &agent("bot"), &none, true);
    visits(
        &f,
        &s,
        &person("ada"),
        &JoinOptions::new().device("ada"),
        true,
    );
    assert_eq!(
        told(&f),
        [],
        "row: cap {cap}: a key, a reader, an agent: nothing to say"
    );
    visits(&f, &s, &person("cas"), &none, true);
    let t = told(&f);
    if cap == 1 {
        assert!(t.is_empty(), "row: cap 1: nothing to say: {t:?}");
        assert_eq!(owned(&f), owners, "row: cap 1: the visits add no writer");
        drop(s);
        let c = f.config.clone();
        f.restart(c);
        let s = opened(&f);
        visits(&f, &s, &person("cas"), &none, true);
        let t = told(&f);
        assert!(t.is_empty(), "row: cap 1: nor in the next load: {t:?}");
        assert_eq!(owned(&f), owners, "row: cap 1: nor do the next");
        return;
    }
    assert_eq!(t.len(), 1, "row: once a load: {t:?}");
    let (pid, writers, why) = &t[0];
    assert_eq!((pid.as_str(), *writers), ("cas", 8), "row: {t:?}");
    assert!(
        why.contains("no device key") && why.contains("pass JoinOptions::device"),
        "row: {why}"
    );
    drop(s);
    let c = f.config.clone();
    f.restart(c);
    let s = opened(&f);
    visits(&f, &s, &person("cas"), &none, true);
    assert_eq!(told(&f).len(), 2, "row: and once in the next load");
}
