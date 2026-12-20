//! One doc's damaged rows never keep another doc, or the store, shut: a table over every kind of
//! row a doc has (`store/damage.rs`: every table a doc has rows in, and its rows in `meta`).
//!
//! One store with two live text docs and two stored file-type docs, each in a file, that have
//! lived: a person on many connections, an agent for that person, a compaction and changes after
//! it, an undo, a revert, a comment, a save from outside. Each case takes a copy of the store's
//! file, damages one doc's rows of one kind in it, and opens it: a copy taken while it was open
//! with grouped commits (a killed process: the open is a recovery), and one taken after a clean
//! close, opened as any host opens it. Then:
//! - the store opens, that time and the next;
//! - every other doc loads and takes a change, each with a version past the one before it, and
//!   after a stop at or past the floor the store held: one no killed process can have given out;
//! - the damaged one answers for itself: it works, and its file holds what it held and the change,
//!   or it refuses with an error id of the kit's and its file isn't touched.
//!
//! Two kinds of damage: bytes no kit wrote, and a row with more after it, as a later kit may write
//! it. A table these docs have no rows in gets one no kit wrote. And keys in `meta` this kit
//! doesn't know are left as they are, after which the doc they name still takes a change.
//!
//! What follows from the doc's other rows, or from its file, is made again, and the host hears of it
//! once (`AuditEvent::Rebuilt`): the counts of its revert records, and what its file held when the
//! two were last in step, where the file holds exactly what the doc holds. Where it doesn't, the
//! doc refuses and the file stays as it is: somebody may have saved it.
//!
//! **Both writer caps** (`Config::writers_max`, set in [`open`]). Each row runs at cap 0 (each
//! person and agent has a writer of their own) and at cap 1, where everybody but the import writes
//! under the doc's one shared writer (`live/shared.rs`): the text doc then has no person or agent
//! writer of its own, and the writer a row damages is the shared one, whose only row of its own is
//! the store's `life/{doc}/shared/{place}` in `meta`. At cap 1 the rows about one writer's keys
//! also put a later kit's keys beside that row and a number no writer can be in it; the doc works.
//! The rows the folder move brought (rows made again, an unreadable saved version, set-aside:
//! `damaged_rows/set_aside.rs`) run at both caps too: at 1 the doc moved, mended or set aside is
//! one where everybody shares.
//!
//! Plants (`MPC_BETA_PLANT`), one for each place an open reads such a row, each caught at "the store
//! opens": `damaged-doc-shuts-the-store`, `damaged-snapshot-shuts-the-store`,
//! `damaged-version-shuts-the-store`, `damaged-removal-shuts-the-store`,
//! `unread-floor-shuts-the-store`, `unread-mark-shuts-the-store`; and at "the doc it names":
//! `unread-mark-shuts-the-doc`. And `skipped-doc-loads` at "given out twice",
//! `newest-not-from-changes`, `unread-clock-refuses-the-catch-up`,
//! `unread-run-refuses-the-catch-up` (a load reads the runs too: at "the doc opens" and "the doc
//! it names"), `unread-run-refuses-only-the-catch-up` (at "the tab is told") and
//! `unread-run-stops-the-compaction` at their own rows. And
//! for the rows made again: `counts-not-rebuilt`, `sync-not-rebuilt`, `sync-rebuilt-over-a-save`
//! and `damaged-provenance-refuses`, each caught by the row of its kind. And one unreadable saved
//! version, and lost provenance: `unread-version-shuts-the-doc`,
//! `unread-version-not-told-in-a-purge`, `lost-provenance-forgotten`.

use super::*;
use crate::annot::{NewAnchor, NewComment};
use crate::store::damage::{clear, damage, doc_tables, meta_row, meta_rows, put_meta, How};
use crate::store::{DocId, LoggedCall, VerbLog};

const BAD: &str = "bad";
const GOOD: &str = "good";
const DAY: u64 = 25 * 3_600_000;

/// Tables left out, and why.
const LEFT_OUT: &[(&str, &str)] = &[
    (
        "native_records",
        "a native doc's: a store with any is refused whole unless it says it has native docs",
    ),
    ("native_gens", "as `native_records`"),
    (
        "engine_switch",
        "a switch's whole other copy of a doc, which the switch's own rows damage",
    ),
];

/// Tables a doc may refuse over, and why. Over any other it takes a change.
const MAY_REFUSE: &[(&str, &str)] = &[
    ("docs", "what the doc is"),
    ("snapshots", "its content"),
    ("updates", "its content"),
    ("blob_versions", "its content"),
    (
        "doc_keys",
        "the key its tags were made with: a new one would match none of them",
    ),
];

type Said<T> = std::result::Result<T, String>;

/// A refusal as this table shows it: where, the kit's id, the words.
fn say(at: &str) -> impl Fn(SessionError) -> String + '_ {
    move |e| format!("{at}: {} {e}", e.report().id())
}

struct Made {
    d: PathBuf,
    h: Arc<H>,
    /// The store as a killed process left it, and as a clean close did.
    killed: PathBuf,
    closed: PathBuf,
    /// The damaged ones: the text doc, the stored one, and a writer of the text doc (at cap 1 its
    /// shared writer, and `shared` its row in `meta`).
    text: DocId,
    stored: DocId,
    writer: crate::ClientId,
    shared: Option<String>,
    /// The writers cap of every manager on the store.
    cap: usize,
    /// Each doc's last version before the stop, and the floor the store held then: the killed
    /// process may have given out any version before it (`seq_floor.rs`).
    given: Vec<(&'static str, bool, u64, u64)>,
}

impl Made {
    /// A version made after the stop that the killed process may have given out.
    fn twice(&self, name: &str, stored: bool, made: u64) -> Option<String> {
        let mut of = self.given.iter();
        let (_, _, _, floor) = of.find(|g| g.0 == name && g.1 == stored).unwrap();
        (made < *floor).then(|| {
            format!(
                "{name}, stored {stored}: version {made} given out twice, the floor was {floor}"
            )
        })
    }

    fn file(&self, name: &str) -> PathBuf {
        self.d.join("ws").join(name)
    }
}

const FILES: [&str; 4] = ["bad.md", "good.md", "bad.idx", "good.idx"];
/// Each doc, whether it is a stored one, and the space its versions are in (`seq_floor.rs`).
const DOCS: [(&str, bool, &str); 4] = [
    (GOOD, false, "seq"),
    (GOOD, true, "blob"),
    (BAD, true, "blob"),
    (BAD, false, "seq"),
];

fn ix() -> Arc<index_pack::IxPack> {
    Arc::new(index_pack::IxPack {
        verbs: index_pack::BASE_SET,
        line_merge: true,
        merge: true,
        verb_log: true,
        ..index_pack::IxPack::default()
    })
}

struct Opened {
    ws: PathBuf,
    store: Arc<DocStore>,
    mgr: SessionManager,
}

/// A manager over the store at `path`, opened with `settings`.
fn open(m: &Made, path: &Path, settings: StoreSettings) -> Said<Opened> {
    use crate::blob::{BlobConfig, BlobStore};
    let store = DocStore::open_with(path, settings).map_err(|e| e.to_string())?;
    let store = Arc::new(store);
    let mut c = config();
    c.writers_max = m.cap;
    c.compact_entries = 5;
    c.record_author_kinds = true;
    let hc = m.h.clone();
    let blobs = BlobStore::open(
        store.clone(),
        m.d.join("blobs"),
        BlobConfig::default(),
        Arc::new(move || hc.now.load(Ordering::SeqCst)),
    );
    let blobs = Arc::new(blobs.map_err(|e| format!("its blobs: {e}"))?);
    let mgr = manager_with(&store, &m.h, c).with_blob_store(blobs);
    Ok(Opened {
        ws: m.d.join("ws"),
        store,
        mgr,
    })
}

fn ada() -> Participant {
    Participant::new("ada", "Ada", "#123456", ParticipantKind::Person, "tab")
}

fn bot_for_ada() -> Participant {
    Participant::new("bot", "Bot", "#654321", ParticipantKind::Agent, "cli").on_behalf_of("ada")
}

fn at_end(text: &str, more: &str) -> Vec<Edit> {
    let (start, end) = (text.len(), text.len());
    let insert = more.into();
    vec![Edit::Text {
        root: ROOT.into(),
        hunks: vec![Hunk { start, end, insert }],
    }]
}

impl Opened {
    /// Doc `name`, loaded, with one change more, in its file too: the change's version.
    fn change(&self, name: &str, stored: bool) -> Said<u64> {
        match stored {
            false => self.change_text(name),
            true => self.change_stored(name),
        }
    }

    fn text(&self, name: &str) -> Said<Arc<Session>> {
        let (k, file) = (
            key(&format!("{name}.md")),
            self.ws.join(format!("{name}.md")),
        );
        let s = self.mgr.open_file(Arc::new(MD), &k, &file, &self.ws);
        s.map_err(say("open"))
    }

    fn stored(&self, name: &str) -> Said<Arc<BlobSession>> {
        let (k, file) = (
            key(&format!("{name}.idx")),
            self.ws.join(format!("{name}.idx")),
        );
        let s = self.mgr.open_blob_file(ix(), &k, &file, &self.ws);
        s.map_err(say("open"))
    }

    fn change_text(&self, name: &str) -> Said<u64> {
        let s = self.text(name)?;
        let o = JoinOptions::new().device("ada");
        let j = s.join_with(ada(), Stay::Held, &o).map_err(say("join"))?;
        let now = s.read(j.conn).map_err(say("read"))?;
        let more = at_end(&now.text_by_root[0].1, "more\n");
        let r = s.edit(j.conn, more, None).map_err(say("edit"))?;
        if r.version <= now.version {
            return Err(format!("version {} after {}", r.version, now.version));
        }
        s.flush(j.conn).map_err(say("write"))?;
        s.leave(j.conn).map_err(say("leave"))?;
        Ok(r.version)
    }

    fn change_stored(&self, name: &str) -> Said<u64> {
        let s = self.stored(name)?;
        let bot = Participant::new("bot", "Bot", "#654321", ParticipantKind::Agent, "cli");
        let c = s.join(bot, Stay::Held).map_err(say("join"))?.conn;
        let v = s.status().map_err(say("status"))?.version;
        if let Some(j) = s.index_job(None).map_err(say("index"))? {
            j.run().map_err(|e| format!("index: {e:?}"))?;
        }
        let note = format!("n{v}");
        let argv = ["part", "set", "@n:3", "note", &note].map(str::to_owned);
        let opts = crate::tools::ToolOptions::new();
        let out = s.run_tool(c, &argv, &opts);
        let out = out.map_err(|e| format!("verb: {e:?}"))?;
        let Some(made) = out.version_made().filter(|_| out.exit == 0) else {
            return Err(format!("verb: exit {}: {}", out.exit, out.stderr_summary));
        };
        if made <= v {
            return Err(format!("version {made} after {v}"));
        }
        // its verb log, as a host records it
        let nodes = || vec!["@n:3".to_owned()];
        let call = LoggedCall::new(argv.to_vec(), nodes(), nodes());
        let log = VerbLog::new(None, v, vec![call]);
        s.record_verb_log(c, made, &log).map_err(say("log"))?;
        s.flush(c).map_err(say("write"))?;
        s.leave(c).map_err(say("leave"))?;
        Ok(made)
    }

    /// What a doc that has lived holds besides its changes.
    fn live_a_little(&self, name: &str) {
        let s = self.text(name).unwrap();
        let o = JoinOptions::new().device("ada");
        let j = s.join_with(ada(), Stay::Held, &o).unwrap().conn;
        let bot = s.join(bot_for_ada(), Stay::Held).unwrap().conn;
        let text = |c| s.read(c).unwrap().text_by_root[0].1.clone();
        s.edit(bot, at_end(&text(bot), "the agent's\n"), None)
            .unwrap();
        let cut = Hunk {
            start: 0,
            end: 6,
            insert: String::new(),
        };
        let root = ROOT.into();
        let hunks = vec![cut];
        let cut = s.edit(j, vec![Edit::Text { root, hunks }], None).unwrap();
        s.undo(j, 1).unwrap();
        let more = s.edit(j, at_end(&text(j), "reverted\n"), None).unwrap();
        assert!(more.version > cut.version);
        s.revert(j, more.version, false).unwrap();
        s.flush(j).unwrap();
        let file = self.ws.join(format!("{name}.md"));
        let now = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, format!("{now}from outside\n")).unwrap();
        s.file_changed().unwrap();
        s.leave(j).unwrap();
        s.leave(bot).unwrap();

        let s = self.stored(name).unwrap();
        indexed(&s);
        let bot = s.join(bot_for_ada(), Stay::Held).unwrap().conn;
        let (err, _, _) = blob_call(&s, bot, &["part", "set", "@n:2", "note", "for-ada"]);
        assert_eq!(err, None, "control: {name}");
        indexed(&s);
        let why = NewComment::new(NewAnchor::node("@n:3", None), "why?");
        s.comment(bot, why).unwrap();
        s.flush(bot).unwrap();
        let file = self.ws.join(format!("{name}.idx"));
        let now = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, now.replace("|wall|", "|wall2|")).unwrap();
        s.file_changed().unwrap();
        s.leave(bot).unwrap();
    }

    fn close(self) -> Said<()> {
        self.mgr.tick().map_err(say("the tick"))?;
        let closed = self.mgr.release();
        closed.map_err(say("the store closes"))
    }
}

/// The store, its docs lived in at writers cap `cap`, a copy as a killed process left it and one
/// after a clean close.
fn make(cap: usize) -> Made {
    let d = dir("damaged");
    let mut m = Made {
        killed: d.join("killed.redb"),
        closed: d.join("closed.redb"),
        h: host(1_000_000),
        d,
        text: 0,
        stored: 0,
        writer: 0,
        shared: None,
        cap,
        given: Vec::new(),
    };
    let path = m.d.join("docs.redb");
    for n in FILES {
        let start = if n.ends_with(".md") { "start\n" } else { IDX };
        std::fs::write(m.file(n), start).unwrap();
    }
    let o = open(&m, &path, grouped()).unwrap();
    for n in [BAD, GOOD] {
        for i in 0..6 {
            if i == 3 {
                o.live_a_little(n);
            }
            // a day apart, so the person's next connection is given the writer again
            // (`store/lives.rs`)
            m.h.now.fetch_add(DAY, Ordering::SeqCst);
            o.change(n, false).unwrap();
            o.change(n, true).unwrap();
        }
    }
    m.text = o.store.find(&key("bad.md")).unwrap().unwrap();
    m.stored = o.store.find(&key("bad.idx")).unwrap().unwrap();
    if cap == 0 {
        m.writer = o.store.person_writers(m.text).unwrap()[0].0;
    } else {
        // nobody has a writer of their own but the import and the outside participant: the
        // writer to damage is the doc's shared one (its row in `meta` is read after the close)
        let shared = o.store.shared_writers_for_tests(m.text).unwrap();
        let owners = o.store.clients_of(m.text).unwrap();
        assert!(
            o.store.person_writers(m.text).unwrap().is_empty()
                && shared.len() == 1
                && !owners.iter().any(|(c, _)| *c == shared[0]),
            "control: cap 1: one shared writer, nobody's, and no person writer: {shared:?}, \
             {owners:?}"
        );
        m.writer = shared[0];
    }
    // some changes after the last compaction
    while !(2..4).contains(&o.store.log_size(m.text).unwrap().0) {
        o.change(BAD, false).unwrap();
    }
    for (n, stored, space) in DOCS {
        let last = o.change(n, stored).unwrap();
        let id = if stored {
            format!("{n}.idx")
        } else {
            format!("{n}.md")
        };
        let id = o.store.find(&key(&id)).unwrap().unwrap();
        m.given.push((n, stored, last, 0));
        o.store.flush().unwrap();
        std::fs::write(&m.killed, o.store.file_bytes_for_tests().unwrap()).unwrap();
        let floor = meta_row(&m.killed, &format!("{space}_floor/{id:020}"));
        let floor = floor.expect("control: a floor");
        assert!(
            floor > last + 1,
            "control: {n}, stored {stored}: {floor}, {last}"
        );
        m.given.last_mut().unwrap().3 = floor;
    }
    o.close().unwrap();
    crate::store::closed_file::copy_closed(&path, &m.closed).unwrap();
    for n in FILES {
        std::fs::copy(m.file(n), m.d.join(n)).unwrap();
    }
    if cap == 1 {
        let p = format!("life/{:020}/shared/", m.text);
        let rows = meta_rows(&m.closed, &p);
        assert!(
            rows.len() == 1 && rows[0].1 == m.writer,
            "control: cap 1: the store's row of the shared writer {}: {rows:?}",
            m.writer
        );
        m.shared = Some(format!("{p}{}", rows[0].0));
    }
    m
}

/// What the damaged doc's file may hold now: what it held when the doc refused, and that with the
/// change when it took it.
fn file_wrong(before: &str, now: &str, stored: bool, works: bool) -> Option<String> {
    let ok = match (works, stored) {
        (false, _) => now == before,
        (true, false) => now == format!("{before}more\n"),
        // one node's note
        (true, true) => {
            let others = |t: &str| -> Vec<String> {
                let l = t.lines().filter(|l| !l.starts_with("@n:3|"));
                l.map(str::to_owned).collect()
            };
            others(now) == others(before) && now.lines().count() == before.lines().count()
        }
    };
    (!ok).then(|| format!("its file: {now:?}, from {before:?}"))
}

/// One case: the damage done to a copy of the store, the copy opened, and each doc asked. What the
/// damaged doc said; what isn't as it should be.
fn case(
    m: &Made,
    how_opened: &str,
    hurt: &dyn Fn(&Path),
    bad_stored: bool,
    must_work: bool,
) -> (String, Vec<String>) {
    let (from, settings) = match how_opened {
        "after a stop" => (&m.killed, grouped()),
        _ => (&m.closed, StoreSettings::DEFAULT),
    };
    let copy = m.d.join("case.redb");
    std::fs::copy(from, &copy).unwrap();
    for n in FILES {
        std::fs::copy(m.d.join(n), m.file(n)).unwrap();
    }
    let file = m.file(if bad_stored { "bad.idx" } else { "bad.md" });
    let held = || std::fs::read_to_string(&file).unwrap();
    hurt(&copy);
    let o = match open(m, &copy, settings) {
        Ok(o) => o,
        Err(e) => return (String::new(), vec![format!("the store opens: {e}")]),
    };
    let mut wrong = Vec::new();
    let twice = |name: &str, stored: bool, made: &Said<u64>| {
        let made = made
            .as_ref()
            .ok()
            .filter(|_| how_opened == "after a stop")?;
        m.twice(name, stored, *made)
    };
    for (name, stored) in [(GOOD, false), (GOOD, true), (BAD, !bad_stored)] {
        let made = o.change(name, stored);
        wrong.extend(twice(name, stored, &made));
        if let Err(e) = made {
            wrong.push(format!("another doc ({name}, stored {stored}): {e}"));
        }
    }
    let before = held();
    let own = o.change(BAD, bad_stored);
    wrong.extend(twice(BAD, bad_stored, &own));
    match &own {
        Err(e) if must_work => wrong.push(format!("the doc it names: {e}")),
        Err(e) if !e.contains(": MPC-E") => wrong.push(format!("no id of the kit's: {e}")),
        _ => {}
    }
    if let Err(e) = o.close() {
        wrong.push(e);
    }
    wrong.extend(file_wrong(&before, &held(), bad_stored, own.is_ok()));
    // and once more, as the next start does
    match open(m, &copy, settings) {
        Ok(o) => {
            if let Err(e) = o.change(GOOD, false) {
                wrong.push(format!("another doc, at the next open: {e}"));
            }
            let before = held();
            let again = o.change(BAD, bad_stored);
            wrong.extend(twice(BAD, bad_stored, &again).map(|w| format!("the next time: {w}")));
            if let Err(e) = o.close() {
                wrong.push(format!("the next time: {e}"));
            }
            wrong.extend(file_wrong(&before, &held(), bad_stored, again.is_ok()));
        }
        Err(e) => wrong.push(format!("the store opens, the next time: {e}")),
    }
    (own.err().unwrap_or_else(|| "works".into()), wrong)
}

const HOW_OPENED: [&str; 2] = ["after a stop", "after a close"];

/// The table, at both writer caps (module docs).
#[test]
fn one_docs_damaged_rows_keep_no_other_doc_shut() {
    for cap in [0, 1] {
        damaged_rows_table(cap);
    }
}

/// [`one_docs_damaged_rows_keep_no_other_doc_shut`] at writers cap `cap`.
fn damaged_rows_table(cap: usize) {
    let m = make(cap);
    let (mut wrong, mut put) = (Vec::new(), Vec::new());
    let mut cases = 0;
    for table in doc_tables() {
        if let Some((t, why)) = LEFT_OUT.iter().find(|(t, _)| *t == table) {
            println!("DAMAGED | cap {cap}: {t} | left out: {why} | []");
            continue;
        }
        for (id, stored) in [(m.text, false), (m.stored, true)] {
            // whether the doc has rows there
            let probe = m.d.join("probe.redb");
            std::fs::copy(&m.killed, &probe).unwrap();
            let own_rows = damage(&probe, &table, id, How::Garbage);
            if own_rows == 0 {
                put.push(format!(
                    "{table} ({})",
                    if stored { "stored" } else { "text" }
                ));
            }
            let hows: &[How] = match own_rows {
                0 => &[How::Garbage],
                _ => &[How::Garbage, How::Longer],
            };
            for how in hows {
                for opened in HOW_OPENED {
                    cases += 1;
                    let hurt = |p: &Path| {
                        damage(p, &table, id, *how);
                    };
                    let must_work = own_rows == 0 || !MAY_REFUSE.iter().any(|(t, _)| *t == table);
                    let (own, bad) = case(&m, opened, &hurt, stored, must_work);
                    let rows = if own_rows == 0 {
                        "put there"
                    } else {
                        "its own"
                    };
                    let what = format!("{table} ({rows}), {how:?}, stored {stored}, {opened}");
                    println!("DAMAGED | cap {cap}: {what} | the doc itself: {own} | {bad:?}");
                    wrong.extend(bad.into_iter().map(|b| format!("{what}: {b}")));
                }
            }
        }
    }
    println!(
        "DAMAGED | cap {cap}: {cases} cases | no rows of its own, one put there: {put:?} | []"
    );
    let lived = [
        "docs (text)",
        "docs (stored)",
        "snapshots (text)",
        "updates (text)",
        "sync (text)",
        "clients (text)",
        "client_kinds (text)",
        "versions (text)",
        "approvals (text)",
        "changes (text)",
        "reverts (text)",
        "provenance (text)",
        "change_clocks (text)",
        "doc_keys (text)",
        "blob_versions (stored)",
        "blob_sync (stored)",
        "blob_approvals (stored)",
        "blob_verb_logs (stored)",
        "annot_threads (stored)",
    ];
    for kind in lived {
        // kind rows are those of the writers people and agents have of their own: at cap 1 the
        // text doc's writers are the import's, the outside participant's and the shared one
        if cap == 1 && kind == "client_kinds (text)" {
            continue;
        }
        assert!(
            !put.iter().any(|p| p == kind),
            "control: cap {cap}: {kind}: its own"
        );
    }
    // one line: the plants are told apart by it
    assert!(wrong.is_empty(), "row: cap {cap}: {wrong:?}");
    let _ = std::fs::remove_dir_all(&m.d);
}

/// Keys in `meta` this kit doesn't know, about one doc or none: left as they are, and the doc they
/// name works.
#[test]
fn keys_of_a_later_kit_keep_nothing_shut() {
    for cap in [0, 1] {
        later_keys(cap);
    }
}

/// [`keys_of_a_later_kit_keep_nothing_shut`] at writers cap `cap`: at 1 the writer the keys name is
/// the doc's shared one, and a later kit's keys go beside its row too.
fn later_keys(cap: usize) {
    let m = make(cap);
    let (id, stored, w) = (m.text, m.stored, m.writer);
    let mut keys = vec![
        "a/later/kit".to_owned(),
        "seq_floor/later".to_owned(),
        format!("seq_floor/{id:020}/more"),
        "blob_floor/later".to_owned(),
        format!("blob_floor/{stored:020}/more"),
        format!("seq_lost/{id:020}/later"),
        format!("seq_lost/{id:020}/{:020}/more", 2),
        format!("blob_lost/{stored:020}/later"),
        "life/later".to_owned(),
        "life/later/x".to_owned(),
        format!("life/{id:020}"),
        format!("life/{id:020}x/{w:020}/{:020}", 2),
        format!("life/{id:020}/later"),
        format!("life/{id:020}/7/8"),
        format!("life/{id:020}/{w:020}"),
        format!("life/{id:020}/{w:020}/later"),
        format!("life/{id:020}/{w:020}/{:020}/more", 2),
        format!("life/{id:020}/run/later"),
        format!("life/{id:020}/run/{:020}/more", 2),
        format!("life/{:020}/{w:020}/later", u64::MAX),
    ];
    if let Some(sh) = &m.shared {
        // a later kit's keys beside the shared writer's row and under its prefix
        let more = [
            format!("{sh}/more"),
            format!("life/{id:020}/shared/later"),
            format!("life/{id:020}/shared"),
        ];
        keys.extend(more);
    }
    let mut wrong = Vec::new();
    for k in &keys {
        for opened in HOW_OPENED {
            for value in [9, u64::MAX] {
                let put = |p: &Path| put_meta(p, k, value);
                let (own, mut bad) = case(&m, opened, &put, k.starts_with("blob_"), true);
                // a doc there isn't takes its rows along (`lives::sweep_in`)
                let gone = k.contains(&u64::MAX.to_string());
                let there = meta_row(&m.d.join("case.redb"), k) == Some(value);
                if there == gone {
                    bad.push(format!("the key is left as it was: {there}"));
                }
                let what = format!("{k} = {value}, {opened}");
                println!("LATER | cap {cap}: {what} | the doc it names: {own} | {bad:?}");
                wrong.extend(bad.into_iter().map(|b| format!("{what}: {b}")));
            }
        }
    }
    // one line: the plants are told apart by it
    assert!(wrong.is_empty(), "row: cap {cap}: {wrong:?}");
    let _ = std::fs::remove_dir_all(&m.d);
}

/// The numbers one doc has in `meta`, damaged: its floor, a lost range's end, a mark, a run, past
/// any a doc can have. A doc that can't tell which versions it gave out refuses, and no number is
/// ever worked out from one of these: the last there is, plus one, would be a small one again, and
/// old versions would be given out twice. A mark or a run says nothing then, and the doc works. At
/// cap 1 the mark is the shared writer's, and its row in `meta` gets such a number too: no writer
/// can be it, so the doc draws another shared writer and works.
#[test]
fn a_number_no_doc_can_have_never_starts_its_versions_again() {
    for cap in [0, 1] {
        numbers(cap);
    }
}

/// [`a_number_no_doc_can_have_never_starts_its_versions_again`] at writers cap `cap`.
fn numbers(cap: usize) {
    let m = make(cap);
    let (id, stored, w) = (m.text, m.stored, m.writer);
    let floors = [
        (format!("seq_floor/{id:020}"), false),
        (format!("seq_lost/{id:020}/{:020}", 2), false),
        (format!("blob_floor/{stored:020}"), true),
        (format!("blob_lost/{stored:020}/{:020}", 2), true),
    ];
    let mut marks = vec![
        (format!("life/{id:020}/{w:020}/{:020}", 2), false),
        (format!("life/{id:020}/run/{:020}/{:020}", 2, 9), false),
    ];
    marks.extend(m.shared.iter().map(|sh| (sh.clone(), false)));
    let mut wrong = Vec::new();
    for (i, (k, stored)) in floors.iter().chain(&marks).enumerate() {
        for opened in HOW_OPENED {
            for value in [u64::MAX, u64::MAX - 1, (1 << 53) + 1] {
                let put = |p: &Path| put_meta(p, k, value);
                let (own, bad) = case(&m, opened, &put, *stored, i >= floors.len());
                let what = format!("{k} = {value}, {opened}");
                println!("NUMBER | cap {cap}: {what} | the doc itself: {own} | {bad:?}");
                wrong.extend(bad.into_iter().map(|b| format!("{what}: {b}")));
                let refuses = ["a version floor", "a lost range's end"];
                if i < floors.len() && !refuses.iter().any(|r| own.contains(r)) {
                    wrong.push(format!("{what}: the doc refuses: {own}"));
                }
            }
        }
    }
    // one line: the plants are told apart by it
    assert!(wrong.is_empty(), "row: cap {cap}: {wrong:?}");
    let _ = std::fs::remove_dir_all(&m.d);
}

/// A recovery that can't read a doc's snapshot asks its log and its changes for its newest version:
/// one it still has a change of is never called lost, so a kit that can read the row again finds
/// every version it had. With no log and no change either, each one before the floor is lost.
/// Plant `newest-not-from-changes`. At both writer caps: at 1 the doc's changes are under its
/// shared writer.
#[test]
fn a_version_with_its_change_kept_is_never_called_lost() {
    for cap in [0, 1] {
        lost_versions(cap);
    }
}

/// [`a_version_with_its_change_kept_is_never_called_lost`] at writers cap `cap`.
fn lost_versions(cap: usize) {
    let m = make(cap);
    let copy = m.d.join("case.redb");
    let of = |g: &&(&str, bool, u64, u64)| g.0 == BAD && !g.1;
    let (_, _, last, floor) = *m.given.iter().find(of).unwrap();
    let lost_in = |cleared: &[&str]| {
        std::fs::copy(&m.killed, &copy).unwrap();
        for t in cleared {
            assert!(clear(&copy, t, m.text) > 0, "control: cap {cap}: {t}");
        }
        assert!(
            damage(&copy, "snapshots", m.text, How::Longer) > 0,
            "control: cap {cap}"
        );
        let s = DocStore::open_with(&copy, grouped());
        let s = s.unwrap_or_else(|e| panic!("row: cap {cap}: the store opens: {e:?}"));
        assert!(s.recovered().is_some(), "control: cap {cap}: a recovery");
        drop(s);
        meta_rows(&copy, &format!("seq_lost/{:020}/", m.text))
    };
    let range = |from: u64| vec![(format!("{from:020}"), floor - 1)];
    // a compaction folded its whole log
    assert_eq!(
        lost_in(&["updates"]),
        range(last + 1),
        "row: cap {cap}: after its last change"
    );
    assert_eq!(
        lost_in(&["updates", "changes"]),
        range(1),
        "row: cap {cap}: all of them"
    );
    let _ = std::fs::remove_dir_all(&m.d);
}

/// Who made a compacted change is read when a tab that was away asks what it missed, and at each
/// compaction, not at a load. A record of it this kit can't read makes the change nobody's, at
/// most: the tab is told every change, and the doc's log is still folded. At cap 1, where the
/// changes are under the doc's shared writer and each names the connection that made it, the same:
/// each change its own connection's or nobody's.
#[test]
fn a_tab_catches_up_whatever_became_of_who_made_a_change() {
    for cap in [0, 1] {
        catch_up(cap);
    }
}

/// [`a_tab_catches_up_whatever_became_of_who_made_a_change`] at writers cap `cap`.
fn catch_up(cap: usize) {
    let m = make(cap);
    let (copy, id) = (m.d.join("case.redb"), m.text);
    let run = |rest: String| move |p: &Path| put_meta(p, &format!("life/{id:020}/run/{rest}"), 9);
    let clocks = |how: How| {
        move |p: &Path| assert!(damage(p, "change_clocks", id, how) > 0, "control: clocks")
    };
    let nobody = format!("life/{id:020}/run/{:020}/{:020}", 2, 9);
    type Hurt<'a> = Box<dyn Fn(&Path) + 'a>;
    let cases: [(&str, Hurt); 6] = [
        ("nothing", Box::new(|_| {})),
        ("clocks, garbage", Box::new(clocks(How::Garbage))),
        ("clocks, longer", Box::new(clocks(How::Longer))),
        ("a later kit's run", Box::new(run("later".into()))),
        (
            "a later kit's longer run",
            Box::new(run(format!("{:020}/{:020}/more", 2, 9))),
        ),
        (
            "a run of nobody",
            Box::new(|p| put_meta(p, &nobody, u64::MAX)),
        ),
    ];
    let mut plain = None;
    for (what, hurt) in &cases {
        let what = format!("cap {cap}: {what}");
        std::fs::copy(&m.closed, &copy).unwrap();
        for n in FILES {
            std::fs::copy(m.d.join(n), m.file(n)).unwrap();
        }
        hurt(&copy);
        let o = open(&m, &copy, StoreSettings::DEFAULT);
        let o = o.unwrap_or_else(|e| panic!("row: {what}: the store opens: {e}"));
        let s = o.text(BAD);
        let s = s.unwrap_or_else(|e| panic!("row: {what}: the doc opens: {e}"));
        let j = s.join(bot_for_ada(), Stay::Held).unwrap().conn;
        let told = s.events_since(j, 1);
        let told = told.unwrap_or_else(|e| panic!("row: {what}: the tab is told: {e}"));
        let told: Vec<_> = told.iter().map(|e| (e.version, e.client)).collect();
        s.leave(j).unwrap();
        drop(s);
        for _ in 0..6 {
            o.change(BAD, false)
                .unwrap_or_else(|e| panic!("row: {what}: {e}"));
        }
        let log = o.store.log_size(id).unwrap().0;
        o.close().unwrap();
        let (was_told, was_log) = plain.get_or_insert_with(|| (told.clone(), log));
        if what.ends_with(": nothing") {
            assert!(told.iter().any(|t| t.1 != 0), "control: {what}: {told:?}");
            assert!(log < 6, "control: {what}: a compaction: {log}");
        }
        assert_eq!(told.len(), was_told.len(), "row: {what}: every change");
        let same = |(a, b): (&(u64, u64), &(u64, u64))| a.0 == b.0 && (a.1 == b.1 || a.1 == 0);
        let right = told.iter().zip(was_told.iter()).all(same);
        let whose = if cap == 0 { "writer" } else { "connection" };
        assert!(
            right,
            "row: {what}: its own {whose} or nobody: {told:?}, {was_told:?}"
        );
        assert_eq!(log, *was_log, "row: {what}: the log is folded");
    }
    let _ = std::fs::remove_dir_all(&m.d);
}

/// What the host was told of `key`'s rows made again, in order, and forgets it.
fn rebuilt(h: &H, of: &str) -> Vec<&'static str> {
    let mut evs = h.events.lock().unwrap();
    let all = std::mem::take(&mut *evs);
    all.iter()
        .filter_map(|e| match e {
            AuditEvent::Rebuilt { key, what, .. } if key.path == of => Some(*what),
            _ => None,
        })
        .collect()
}

/// A count that follows from other rows is counted again, and is right: how many revert records the
/// text doc has, their bytes, and those still waiting for an answer. The person whose agent made a
/// change then answers it, as they could not with the index of the records damaged. The host hears of
/// it once, and the next load has nothing to make again. Plant `counts-not-rebuilt`.
#[test]
fn a_damaged_count_is_counted_again() {
    for cap in [0, 1] {
        counted_again(cap);
    }
}

/// [`a_damaged_count_is_counted_again`] at writers cap `cap`.
fn counted_again(cap: usize) {
    let m = make(cap);
    for table in ["revert_stats", "revert_index"] {
        for how in [How::Garbage, How::Longer] {
            let row = format!("cap {cap}: {table} {how:?}");
            let copy = m.d.join("case.redb");
            std::fs::copy(&m.closed, &copy).unwrap();
            for n in FILES {
                std::fs::copy(m.d.join(n), m.file(n)).unwrap();
            }
            let right = {
                let s = DocStore::open(&copy).unwrap();
                (s.revert_stats(m.text), s.revert_index(m.text))
            };
            let (right, index) = (right.0.unwrap(), right.1.unwrap());
            assert!(
                right.count > 5 && right.pending_count > 0 && index.len() as u64 == right.count,
                "control: {row}: {right:?}"
            );
            assert!(damage(&copy, table, m.text, how) > 0, "control: {row}");
            m.h.events.lock().unwrap().clear();
            let o = open(&m, &copy, StoreSettings::DEFAULT).unwrap();
            let s = o.text(BAD);
            let s = s.unwrap_or_else(|e| panic!("row {row}: the doc opens: {e}"));
            let ann = s.join(ada(), Stay::Held).unwrap().conn;
            let waits = o.store.approvals(m.text).unwrap();
            let (seq, _) = waits
                .iter()
                .find(|(_, a)| a.state == crate::store::ApprovalState::Pending)
                .unwrap_or_else(|| panic!("control: {row}: a change waits"));
            let said = s.set_approval(ann, *seq, crate::store::ApprovalState::Approved);
            assert!(said.is_ok(), "row {row}: it is answered: {said:?}");
            let now = o.store.revert_stats(m.text);
            let now = now.unwrap_or_else(|e| panic!("row {row}: counted again: {e}"));
            assert_eq!(
                (now.count, now.bytes, now.pending_count),
                (right.count, right.bytes, right.pending_count - 1),
                "row {row}: the count is right, one change answered"
            );
            assert_eq!(
                o.store.revert_index(m.text).ok(),
                Some(index),
                "row {row}: and so is the index"
            );
            assert_eq!(
                rebuilt(&m.h, "bad.md"),
                ["revert counts"],
                "row {row}: the host is told once"
            );
            s.leave(ann).unwrap();
            drop(s);
            o.close().unwrap();
            let o = open(&m, &copy, StoreSettings::DEFAULT).unwrap();
            o.change(BAD, false).unwrap();
            assert_eq!(
                rebuilt(&m.h, "bad.md"),
                [""; 0],
                "row {row}: nothing to make again at the next load"
            );
            o.close().unwrap();
        }
    }
    let _ = std::fs::remove_dir_all(&m.d);
}

/// The row of what its file held, damaged. With the file as the doc has it, the two are in step: the
/// row is made again and the next save from outside is taken in as one. With a save made while
/// nobody looked, nothing says whose it is: the doc refuses, and the save stays in the file. Plants
/// `sync-not-rebuilt` and `sync-rebuilt-over-a-save`.
#[test]
fn a_damaged_sync_row_is_made_again_only_where_the_file_is_the_docs() {
    for cap in [0, 1] {
        sync_made_again(cap);
    }
}

/// [`a_damaged_sync_row_is_made_again_only_where_the_file_is_the_docs`] at writers cap `cap`.
fn sync_made_again(cap: usize) {
    let m = make(cap);
    for (table, stored, name) in [("sync", false, "bad.md"), ("blob_sync", true, "bad.idx")] {
        for saved in [false, true] {
            let row = format!("cap {cap}: {table}, saved meanwhile {saved}");
            let copy = m.d.join("case.redb");
            std::fs::copy(&m.closed, &copy).unwrap();
            for n in FILES {
                std::fs::copy(m.d.join(n), m.file(n)).unwrap();
            }
            let id = if stored { m.stored } else { m.text };
            assert!(damage(&copy, table, id, How::Garbage) > 0, "control: {row}");
            let held = std::fs::read_to_string(m.file(name)).unwrap();
            let outside = match stored {
                false => format!("{held}saved by somebody\n"),
                true => held.replace("|wall2|", "|wall3|"),
            };
            assert_ne!(outside, held, "control: {row}");
            if saved {
                std::fs::write(m.file(name), &outside).unwrap();
            }
            m.h.events.lock().unwrap().clear();
            let o = open(&m, &copy, StoreSettings::DEFAULT).unwrap();
            let took = o.change(BAD, stored);
            if saved {
                assert!(
                    took.as_ref().is_err_and(|e| e.contains("MPC-E503")),
                    "row {row}: the doc refuses: {took:?}"
                );
                o.close().unwrap();
                assert_eq!(
                    std::fs::read_to_string(m.file(name)).unwrap(),
                    outside,
                    "row {row}: the save is still in the file"
                );
                continue;
            }
            assert!(took.is_ok(), "row {row}: it goes on: {took:?}");
            assert_eq!(rebuilt(&m.h, name), ["sync"], "row {row}: told once");
            let now = std::fs::read_to_string(m.file(name)).unwrap();
            m.h.now.fetch_add(10_000, Ordering::SeqCst);
            match stored {
                false => std::fs::write(m.file(name), format!("{now}and outside\n")),
                true => std::fs::write(m.file(name), now.replace("|wall2|", "|wall3|")),
            }
            .unwrap();
            // what the doc holds once it has looked, and its file after it
            let save = std::fs::read(m.file(name)).unwrap();
            let holds = match stored {
                false => {
                    let s = o.text(BAD).unwrap();
                    let c = s.join(ada(), Stay::Held).unwrap().conn;
                    s.read(c).unwrap().text_by_root[0].1.clone().into_bytes()
                }
                true => {
                    let s = o.stored(BAD).unwrap();
                    let c = s.join(ada(), Stay::Held).unwrap().conn;
                    let mut out = Vec::new();
                    s.file_now_to(c, &mut out).unwrap();
                    out
                }
            };
            assert!(
                holds == save,
                "row {row}: the next save from outside is taken in"
            );
            o.close().unwrap();
            assert!(
                std::fs::read(m.file(name)).unwrap() == save,
                "row {row}: and stays in the file"
            );
        }
    }
    let _ = std::fs::remove_dir_all(&m.d);
}

/// A damaged row of which earlier text a restored one was: the doc goes on, that text counted as
/// written by whoever put it back, and the host is told once.
#[test]
fn a_damaged_provenance_row_is_passed_over() {
    for cap in [0, 1] {
        provenance_passed_over(cap);
    }
}

/// [`a_damaged_provenance_row_is_passed_over`] at writers cap `cap`.
fn provenance_passed_over(cap: usize) {
    let m = make(cap);
    let copy = m.d.join("case.redb");
    std::fs::copy(&m.closed, &copy).unwrap();
    for n in FILES {
        std::fs::copy(m.d.join(n), m.file(n)).unwrap();
    }
    assert!(
        damage(&copy, "provenance", m.text, How::Garbage) > 0,
        "control: cap {cap}"
    );
    m.h.events.lock().unwrap().clear();
    let o = open(&m, &copy, StoreSettings::DEFAULT).unwrap();
    for _ in 0..2 {
        let took = o.change(BAD, false);
        assert!(took.is_ok(), "row: cap {cap}: it takes a change: {took:?}");
    }
    assert_eq!(
        rebuilt(&m.h, "bad.md"),
        ["provenance"],
        "row: cap {cap}: the host is told once a load"
    );
    o.close().unwrap();
    let _ = std::fs::remove_dir_all(&m.d);
}

/// The doc's files as they were, and a copy of its store as a clean close left it.
fn fresh_copy(m: &Made) -> PathBuf {
    let copy = m.d.join("case.redb");
    std::fs::copy(&m.closed, &copy).unwrap();
    for n in FILES {
        std::fs::copy(m.d.join(n), m.file(n)).unwrap();
    }
    copy
}

const SECRET: &str = "a secret in one old version";

/// One saved version that can't be read, its head or its content: the doc opens and works, every
/// other version reads, and that one is listed and says so. Showing it, restoring it and
/// comparing with it refuse, for it alone, by its number. A purge of a text it may hold says it
/// couldn't search it, and which one it is; a purge of that version takes it out whole, unread, and
/// nothing is left of it. The original is no different, and says it is the original. Retention
/// drops one as it drops any other. Plants `unread-version-shuts-the-doc`,
/// `unread-version-not-told-in-a-purge`.
#[test]
fn one_unreadable_version_is_that_versions_alone() {
    for cap in [0, 1] {
        unreadable_version(cap);
    }
}

/// [`one_unreadable_version_is_that_versions_alone`] at writers cap `cap`.
fn unreadable_version(cap: usize) {
    let m = make(cap);
    for how in [How::Garbage, How::Longer] {
        for which in ["the original", "one in the middle", "the newest"] {
            let row = format!("cap {cap}: {which}, {how:?}");
            let copy = fresh_copy(&m);
            // the secret, in a version of its own, and gone from the text
            let vid = {
                let o = open(&m, &copy, StoreSettings::DEFAULT).unwrap();
                let s = o.text(BAD).unwrap();
                let c = s.join(ada(), Stay::Held).unwrap().conn;
                let len = s.read(c).unwrap().text_by_root[0].1.len();
                let add = at_end(&s.read(c).unwrap().text_by_root[0].1, SECRET);
                s.edit(c, add, None).unwrap();
                let named = s.name_version(c, "with it", None).unwrap();
                let cut = Hunk {
                    start: len,
                    end: len + SECRET.len(),
                    insert: String::new(),
                };
                let (root, hunks) = (ROOT.into(), vec![cut]);
                s.edit(c, vec![Edit::Text { root, hunks }], None).unwrap();
                s.flush(c).unwrap();
                let newest = s.name_version(c, "after it", None).unwrap();
                s.leave(c).unwrap();
                o.close().unwrap();
                match which {
                    "the original" => 1,
                    "the newest" => newest,
                    _ => named,
                }
            };
            crate::store::damage::damage_version(&copy, m.text, vid, how);
            let o = open(&m, &copy, StoreSettings::DEFAULT).unwrap();
            let took = o.change(BAD, false);
            assert!(took.is_ok(), "row {row}: the doc works: {took:?}");
            let s = o.text(BAD).unwrap();
            let c = s.join(ada(), Stay::Held).unwrap().conn;
            let mut readable = 0;
            for v in s.versions(c).unwrap() {
                let shown = s.show(c, v.id);
                if v.id != vid {
                    assert!(shown.is_ok(), "row {row}: version {}: {shown:?}", v.id);
                    readable += 1;
                    continue;
                }
                let e = shown.unwrap_err().report();
                assert_eq!(
                    (
                        e.id(),
                        e.exit(),
                        e.detail("version").and_then(|v| v.as_u64())
                    ),
                    ("MPC-E503", 6, Some(vid)),
                    "row {row}: it refuses, by its number: {e:?}"
                );
                for (what, out) in [
                    ("restore", s.restore(c, vid).map(drop)),
                    ("diff", s.diff_version(c, ROOT, vid, None, 3).map(drop)),
                ] {
                    assert!(
                        out.as_ref().is_err_and(|e| e.report().id() == "MPC-E503"),
                        "row {row}: {what} refuses: {out:?}"
                    );
                }
            }
            assert!(readable > 2, "control {row}: the others are there");
            let listed = s.versions(c).unwrap();
            let it = listed.iter().find(|v| v.id == vid);
            let it = it.unwrap_or_else(|| panic!("row {row}: it stays in the list"));
            assert!(it.unreadable, "row {row}: the list says so: {it:?}");
            assert_eq!(it.original, which == "the original", "row {row}: {it:?}");
            assert_eq!(
                listed.iter().filter(|v| v.unreadable).count(),
                1,
                "row {row}: that one alone"
            );
            let text = s.read(c).unwrap().text_by_root[0].1.clone();

            // a purge by text says what it couldn't look into
            let by_text = PurgeRequest::new(PurgeScope::Text(SECRET.into()));
            let out = s.purge(c, by_text).unwrap();
            assert!(
                out.not_reached.contains(&NotReached::UnreadableVersions(1))
                    && out.unreadable == [vid],
                "row {row}: the purge says it couldn't search version {vid}: {out:?}"
            );
            // and taking it out whole needs no reading
            let whole = PurgeScope::Versions { from: vid, to: vid };
            let out = s.purge(c, PurgeRequest::new(whole)).unwrap();
            assert!(
                out.counts.versions == 1 && out.unreadable.is_empty(),
                "row {row}: it is taken out whole: {out:?}"
            );
            let left = s.versions(c).unwrap();
            assert!(
                left.iter().all(|v| v.id != vid) && left.len() == listed.len() - 1,
                "row {row}: it is gone, the others stay: {left:?}"
            );
            assert_eq!(
                s.read(c).unwrap().text_by_root[0].1,
                text,
                "row {row}: the text is as it was"
            );
            s.leave(c).unwrap();
            drop(s);
            o.close().unwrap();
            let hits = DocStore::open(&copy)
                .unwrap()
                .scan_for(&[SECRET.as_bytes()]);
            assert!(hits.unwrap().is_empty(), "row {row}: nothing of it is left");
        }
    }
    let _ = std::fs::remove_dir_all(&m.d);
}

/// A person's removal from a doc with a version that can't be read goes through and says so, and
/// what it does after the store's part (the copies, the carriers, the file rewritten) is done: the
/// names nobody is known to have given are counted over the versions that can be read. A purge that
/// takes that version out whole takes who wrote and named it with it, so retention counts no bytes
/// of it for the version that gets its number next.
#[test]
fn a_removal_and_a_purge_over_an_unreadable_version_finish() {
    for cap in [0, 1] {
        removal_over_unreadable(cap);
    }
}

/// [`a_removal_and_a_purge_over_an_unreadable_version_finish`] at writers cap `cap`.
fn removal_over_unreadable(cap: usize) {
    let m = make(cap);
    let copy = fresh_copy(&m);
    let vid = {
        // who named it is kept only with the history details on
        let on = StoreSettings::DEFAULT.with_history_details(true);
        let o = open(&m, &copy, on).unwrap();
        let s = o.text(BAD).unwrap();
        let c = s.join(ada(), Stay::Held).unwrap().conn;
        let add = at_end(&s.read(c).unwrap().text_by_root[0].1, "ada's words\n");
        s.edit(c, add, None).unwrap();
        let vid = s.name_version(c, "named by ada", None).unwrap();
        s.leave(c).unwrap();
        o.close().unwrap();
        vid
    };
    let has_row = || {
        DocStore::open(&copy)
            .unwrap()
            .has_version_author_row_for_tests(m.text, vid)
    };
    assert!(
        has_row(),
        "control: cap {cap}: version {vid} has who named it"
    );
    crate::store::damage::damage_version(&copy, m.text, vid, How::Garbage);
    let o = open(&m, &copy, StoreSettings::DEFAULT).unwrap();
    let s = o.text(BAD).unwrap();
    let c = s.join(ada(), Stay::Held).unwrap().conn;
    let scope = PurgeScope::Participant {
        pid: "bot".into(),
        pseudonym: "erased-1".into(),
    };
    let out = s.purge(c, PurgeRequest::new(scope));
    let out = out.unwrap_or_else(|e| panic!("row: cap {cap}: the removal goes through: {e:?}"));
    assert!(
        out.not_reached.contains(&NotReached::UnreadableVersions(1)) && out.unreadable == [vid],
        "row: cap {cap}: the removal says it couldn't search version {vid}: {out:?}"
    );
    let whole = PurgeScope::Versions { from: vid, to: vid };
    let out = s.purge(c, PurgeRequest::new(whole)).unwrap();
    assert_eq!(
        out.counts.versions, 1,
        "control: cap {cap}: it is taken out whole: {out:?}"
    );
    s.leave(c).unwrap();
    drop(s);
    o.close().unwrap();
    assert!(
        !has_row(),
        "row: cap {cap}: who wrote and named version {vid} went with it"
    );
    let _ = std::fs::remove_dir_all(&m.d);
}

/// Retention drops an unreadable version like any other, without reading it; a range of versions
/// that ends at one whose place isn't known is refused, sooner than purge changes by a guess. The
/// control first: the same pass on the doc undamaged drops versions (what it sees is printed), and
/// one of those, with a version on each side, is the one damaged.
#[test]
fn retention_drops_an_unreadable_version_and_a_range_to_one_is_refused() {
    for cap in [0, 1] {
        retention_over_unreadable(cap);
    }
}

/// [`retention_drops_an_unreadable_version_and_a_range_to_one_is_refused`] at writers cap `cap`.
fn retention_over_unreadable(cap: usize) {
    let m = make(cap);
    // two years on, every version retention doesn't keep may go (those it keeps count towards no
    // limit)
    let later = m.h.now.load(Ordering::SeqCst) + 730 * DAY;
    let r = crate::store::Retention {
        keep_all_ms: 0,
        hourly_until_ms: 0,
        max_count: 0,
        max_bytes: u64::MAX,
        order: crate::store::Order::OldestFirst,
    };
    let vid = {
        let copy = fresh_copy(&m);
        let o = open(&m, &copy, StoreSettings::DEFAULT).unwrap();
        drop(o.text(BAD).unwrap());
        let heads = o.store.version_infos(m.text).unwrap();
        for v in &heads {
            println!(
                "RETENTION | cap {cap}: version {} (seq {}): {} days old, {:?}, name {:?}, original {}",
                v.id,
                v.seq,
                later.saturating_sub(v.at_ms) / DAY,
                v.reason,
                v.name,
                v.original
            );
        }
        let gone = o
            .store
            .thin_versions(m.text, later, &r, &Default::default(), crate::store::KIT)
            .unwrap();
        println!("RETENTION | cap {cap}: undamaged, it drops {gone:?}");
        let has = |id: u64| heads.iter().any(|v| v.id == id);
        let vid = gone.iter().copied().find(|&v| has(v - 1) && has(v + 1));
        o.close().unwrap();
        vid.unwrap_or_else(|| {
            panic!("control: cap {cap}: undamaged, it drops one between two: {gone:?}")
        })
    };
    let copy = fresh_copy(&m);
    crate::store::damage::damage_version(&copy, m.text, vid, How::Garbage);
    let o = open(&m, &copy, StoreSettings::DEFAULT).unwrap();
    let s = o.text(BAD).unwrap();
    let c = s.join(ada(), Stay::Held).unwrap().conn;
    let before = s.versions(c).unwrap();
    for (from, to) in [(vid, vid + 1), (vid - 1, vid)] {
        let out = s.purge(c, PurgeRequest::new(PurgeScope::Versions { from, to }));
        assert!(
            out.as_ref().is_err_and(|e| e.report().id() == "MPC-E503"),
            "row: cap {cap}: versions {from} to {to}: where {vid} stands isn't known: {out:?}"
        );
    }
    assert_eq!(
        s.versions(c).unwrap(),
        before,
        "row: cap {cap}: and nothing went"
    );
    s.leave(c).unwrap();
    drop(s);
    let gone = o
        .store
        .thin_versions(m.text, later, &r, &Default::default(), crate::store::KIT)
        .unwrap();
    assert!(
        gone.contains(&vid),
        "row: cap {cap}: it goes with the others: {gone:?}"
    );
    let left = o.store.version_infos(m.text).unwrap();
    assert!(
        left.iter().all(|v| v.id != vid && !v.unreadable),
        "row: cap {cap}: {left:?}"
    );
    o.close().unwrap();
    let _ = std::fs::remove_dir_all(&m.d);
}

/// Once a doc has lost which earlier text a restored one was, it can't name that text's writer
/// any more. It remembers that, in this load and the next ones, and when a person is removed it says
/// that text of theirs may still be there. A doc that lost nothing says no such thing. Plant
/// `lost-provenance-forgotten`.
#[test]
fn a_persons_removal_says_what_lost_provenance_leaves_open() {
    for cap in [0, 1] {
        lost_provenance(cap);
    }
}

/// [`a_persons_removal_says_what_lost_provenance_leaves_open`] at writers cap `cap`.
fn lost_provenance(cap: usize) {
    let m = make(cap);
    let words =
        "Text of theirs that somebody else put back may still be there; this document can't \
                 tell any more.";
    let removal = |o: &Opened| {
        let s = o.text(BAD).unwrap();
        let c = s.join(ada(), Stay::Held).unwrap().conn;
        let scope = PurgeScope::Participant {
            pid: "bot".into(),
            pseudonym: "erased-1".into(),
        };
        let out = s.purge(c, PurgeRequest::new(scope)).unwrap();
        s.leave(c).unwrap();
        out.not_reached
    };
    for lost in [false, true] {
        let copy = fresh_copy(&m);
        if lost {
            assert!(
                damage(&copy, "provenance", m.text, How::Garbage) > 0,
                "control: cap {cap}"
            );
            // met, and passed over
            let o = open(&m, &copy, StoreSettings::DEFAULT).unwrap();
            o.change(BAD, false).unwrap();
            o.close().unwrap();
            // the rows gone for good: what is left is what the doc remembers
            clear(&copy, "provenance", m.text);
        }
        let o = open(&m, &copy, StoreSettings::DEFAULT).unwrap();
        for time in 1..=2 {
            let said = removal(&o);
            assert_eq!(
                said.contains(&NotReached::LostProvenance),
                lost,
                "row: cap {cap}: lost {lost}, removal {time}: {said:?}"
            );
        }
        o.close().unwrap();
        // and once the rows are damaged and nobody has met them yet
        if lost {
            let copy = fresh_copy(&m);
            assert!(
                damage(&copy, "provenance", m.text, How::Garbage) > 0,
                "control: cap {cap}"
            );
            let o = open(&m, &copy, StoreSettings::DEFAULT).unwrap();
            assert!(
                removal(&o).contains(&NotReached::LostProvenance),
                "row: cap {cap}: the removal looks for itself"
            );
            o.close().unwrap();
        }
    }
    assert_eq!(
        NotReached::LostProvenance.describe(),
        words,
        "row: cap {cap}: what it says"
    );
    let _ = std::fs::remove_dir_all(&m.d);
}

/// A doc that can't be mended leaves its key.
mod set_aside;
