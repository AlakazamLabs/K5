//! Markups on a blob doc (`docs/SESSIONS.md`, "Markups"): a file type's verb that serves
//! `PersonAction::Annotate` alone makes a markup, and the parity check runs it, the log, blame
//! and undo name it so. On the index test pack ([`index_pack`]) with its line merge. Public API
//! only.
//!
//! Each row names the plant (`MPC_T0V_MUTANT`) it catches; the plants part runs each alone.

use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

mod index_pack;
use index_pack::{IxPack, BATCH_SET, VERBS};

use k2_mpc_base::blob::{BlobConfig, BlobStore};
use k2_mpc_base::errors::Value;
use k2_mpc_base::parity::{
    self, BlobAgent, BlobCase, BlobPerson, BlobStage, Failure, Output, ParityRow, PersonAction,
    Registry, Step, Tier, VerbValue,
};
use k2_mpc_base::session::{
    AuditEvent, BatchCall, BlobLogKind, BlobPack, BlobSession, BlobVerb, BlobVerbCtx, BlobVerbOut,
    BlobVerbRefused, Config, ConnId, Host, Participant, ParticipantKind, RevertWhat, Rights,
    SessionManager, Stay, VerbInput, VerbMerge,
};
use k2_mpc_base::store::{DocKey, DocStore, VersionId};
use k2_mpc_base::tools::{ToolOptions, ToolOutput};

// ----- the pack's verbs -----

const MARKUP: &[PersonAction] = &[PersonAction::Annotate];
const REWRITE: &[PersonAction] = &[PersonAction::Rewrite];
const BOTH: &[PersonAction] = &[PersonAction::Rewrite, PersonAction::Annotate];

/// The batch set's verb `name`, run on the same arguments.
fn as_batch_set(
    name: &str,
    ctx: &BlobVerbCtx<'_>,
    src: &mut dyn Read,
    args: &[String],
) -> Result<BlobVerbOut, BlobVerbRefused> {
    let v = BATCH_SET.iter().find(|v| v.name == name).unwrap();
    (v.run)(ctx, src, args)
}

fn add(
    c: &BlobVerbCtx<'_>,
    s: &mut dyn Read,
    a: &[String],
) -> Result<BlobVerbOut, BlobVerbRefused> {
    as_batch_set("part add", c, s, a)
}

fn set(
    c: &BlobVerbCtx<'_>,
    s: &mut dyn Read,
    a: &[String],
) -> Result<BlobVerbOut, BlobVerbRefused> {
    as_batch_set("part set", c, s, a)
}

const fn adds(serves: &'static [PersonAction]) -> BlobVerb {
    let usage = "KEY KIND NAME";
    BlobVerb::edit(
        "mark add",
        usage,
        serves,
        VerbMerge::Pack,
        VerbInput::Whole,
        add,
    )
    .with_word("added")
}

const fn sets(name: &'static str, serves: &'static [PersonAction]) -> BlobVerb {
    let usage = "KEY FIELD VALUE";
    BlobVerb::edit(name, usage, serves, VerbMerge::Pack, VerbInput::Whole, set).with_word("set")
}

/// `mark add` and `mark set` are markups; `part set` is not; `part tint` serves both actions, so
/// it is not one either.
static MARKS: &[BlobVerb] = &[
    adds(MARKUP),
    sets("mark set", MARKUP),
    sets("part set", REWRITE),
    sets("part tint", BOTH),
];

/// [`MARKS`] as a pack declared them before it had markups: all rewrites.
static PLAIN: &[BlobVerb] = &[
    adds(REWRITE),
    sets("mark set", REWRITE),
    sets("part set", REWRITE),
    sets("part tint", REWRITE),
];

fn pack(verbs: &'static [BlobVerb]) -> IxPack {
    IxPack {
        verbs,
        merge: true,
        line_merge: true,
        ..IxPack::default()
    }
}

// ----- the world -----

struct TestHost {
    now: AtomicU64,
    rights: Mutex<HashMap<String, Rights>>,
}

impl Host for TestHost {
    fn rights(&self, who: &Participant, _key: &DocKey) -> Rights {
        let r = self.rights.lock().unwrap();
        r.get(&who.pid).copied().unwrap_or(Rights::none())
    }
    fn now_ms(&self) -> u64 {
        self.now.load(Ordering::SeqCst)
    }
    fn on_event(&self, _ev: &AuditEvent) {}
}

struct Fx {
    dir: PathBuf,
    host: Arc<TestHost>,
    mgr: Option<SessionManager>,
}

impl Drop for Fx {
    fn drop(&mut self) {
        self.mgr = None;
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn manager(dir: &Path, host: &Arc<TestHost>) -> SessionManager {
    let store = Arc::new(DocStore::open(dir.join("docs.redb")).unwrap());
    let h = host.clone();
    let blobs = BlobStore::open(
        store.clone(),
        dir.join("blobs"),
        BlobConfig::default(),
        Arc::new(move || h.now_ms()),
    )
    .unwrap();
    let mut c = Config::default();
    c.edit_rate_per_s = 1_000_000;
    c.edit_burst = 1_000_000;
    SessionManager::new(store, host.clone(), c).with_blob_store(Arc::new(blobs))
}

fn fx(tag: &str) -> Fx {
    static N: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "k2mb-t0mark-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("ws")).unwrap();
    let dir = fs::canonicalize(dir).unwrap();
    let host = Arc::new(TestHost {
        now: AtomicU64::new(1_000_000),
        rights: Mutex::new(HashMap::new()),
    });
    let mgr = Some(manager(&dir, &host));
    Fx { dir, host, mgr }
}

const DOC: &str = "IDX\n@n:1|layer|Walls|-|1|-|-|-\n@n:2|line|Door|-|1|-|door|-\n";

impl Fx {
    /// The doc `a.idx` under a pack with `verbs`, and the agent `bot` in it.
    fn open(&self, verbs: &'static [BlobVerb]) -> (Arc<BlobSession>, ConnId) {
        let ws = self.dir.join("ws");
        let file = ws.join("a.idx");
        if !file.exists() {
            fs::write(&file, DOC).unwrap();
        }
        let key = DocKey {
            space: "ws".into(),
            path: "a.idx".into(),
        };
        let mgr = self.mgr.as_ref().unwrap();
        let s = mgr
            .open_blob_file(Arc::new(pack(verbs)), &key, &file, &ws)
            .unwrap();
        index(&s);
        self.host
            .rights
            .lock()
            .unwrap()
            .insert("bot".into(), Rights::full());
        let bot = Participant::new("bot", "bot", "#123456", ParticipantKind::Agent, "cli");
        let c = s.join(bot, Stay::Held).unwrap().conn;
        (s, c)
    }

    /// The store closed and opened again.
    fn restart(&mut self) {
        self.mgr = None;
        self.mgr = Some(manager(&self.dir, &self.host));
    }
}

fn index(s: &BlobSession) {
    if let Some(j) = s.index_job(None).unwrap() {
        j.run().unwrap();
    }
}

fn argv(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| (*s).to_owned()).collect()
}

/// A verb that makes a version; returns that version.
fn run(s: &BlobSession, c: ConnId, a: &[&str]) -> VersionId {
    let o = s.run_tool(c, &argv(a), &ToolOptions::new()).unwrap();
    o.version_made().expect("the verb makes a version")
}

/// Each entry of the log: its version, its verb, and whether it is a markup.
fn log(s: &BlobSession, c: ConnId) -> Vec<(VersionId, Option<String>, bool)> {
    let l = s.log(c).unwrap();
    l.into_iter().map(|e| (e.id, e.verb, e.markup)).collect()
}

fn row(v: VersionId, verb: &str, markup: bool) -> (VersionId, Option<String>, bool) {
    (v, Some(verb.to_owned()), markup)
}

// ----- the rows -----

/// markup_named_in_the_log_and_blame: the log names a markup verb's version a markup, and no
/// other: not the import, a verb that rewrites, one that serves both actions, or a whole-file
/// write. Its kind stays a write's. Blame by node says it of the node the markup made, in the
/// JSON too, and nothing of the others.
/// Plant: `markup-not-named`.
#[test]
fn markup_named_in_the_log_and_blame() {
    let f = fx("log");
    let (s, c) = f.open(MARKS);
    let v2 = run(&s, c, &["part", "set", "@n:2", "name", "Gate"]);
    let v3 = run(&s, c, &["mark", "add", "@n:9", "note", "Look"]);
    let v4 = run(&s, c, &["part", "tint", "@n:2", "note", "red"]);
    let mut bytes = Vec::new();
    s.read(c).unwrap().reader.read_to_end(&mut bytes).unwrap();
    bytes.extend_from_slice(b"@n:10|line|Wall|-|1|-|-|-\n");
    let v5 = s.write_bytes(c, &bytes, v4).unwrap().version;
    index(&s);
    assert_eq!(
        log(&s, c),
        vec![
            (1, None, false),
            row(v2, "part set", false),
            row(v3, "mark add", true),
            row(v4, "part tint", false),
            (v5, None, false),
        ],
        "markup_named_in_the_log_and_blame: the log names the markup, and only it"
    );
    let l = s.log(c).unwrap();
    assert!(
        l.iter().skip(1).all(|e| e.kind == BlobLogKind::Write),
        "markup_named_in_the_log_and_blame: a markup's kind is a write's"
    );
    let b = s.index_blame(c, None).unwrap();
    let marked: Vec<&str> = b
        .rows
        .iter()
        .filter(|r| r.markup)
        .map(|r| r.key.as_str())
        .collect();
    let json = b.to_json();
    assert_eq!(
        (
            marked,
            b.rows.len(),
            json.matches("\"markup\":true").count(),
            json.matches("\"markup\"").count()
        ),
        (vec!["@n:9"], 4, 1, 1),
        "markup_named_in_the_log_and_blame: blame names the node a markup made ({json})"
    );
}

/// The undo result's text, and its data as JSON.
fn undone(s: &BlobSession, c: ConnId, what: RevertWhat) -> (String, String, VersionId) {
    let dry = |o: &ToolOptions, args: &[&str]| s.run_revert(c, what, &argv(args), o).unwrap();
    let json = dry(&ToolOptions::new().result_json(true), &["--dry-run"]);
    let data = json
        .result()
        .and_then(|r| r.get("data"))
        .map(Value::to_json);
    let o: ToolOutput = dry(&ToolOptions::new(), &[]);
    let text = String::from_utf8(o.stdout.clone()).unwrap();
    let v = o.version_made().expect("the step makes a version");
    (text, data.unwrap_or_default(), v)
}

/// markup_named_by_undo: undo and redo of a markup name it one, in their text, in their data
/// and in the log; undo of a change that isn't one says what it always said.
/// Plant: `markup-not-named`.
#[test]
fn markup_named_by_undo() {
    let f = fx("undo");
    let (s, c) = f.open(MARKS);
    let set = run(&s, c, &["part", "set", "@n:2", "name", "Gate"]);
    let mark = run(&s, c, &["mark", "add", "@n:9", "note", "Look"]);
    let (undo_text, undo_data, undo) = undone(&s, c, RevertWhat::Undo);
    let (redo_text, redo_data, redo) = undone(&s, c, RevertWhat::Redo);
    assert_eq!(
        [undo_text, undo_data, redo_text, redo_data],
        [
            format!("undone markup version {mark}\n"),
            format!("{{\"reverts\":{mark},\"markup\":true}}"),
            format!("redone markup version {undo}\n"),
            format!("{{\"reverts\":{undo},\"markup\":true}}"),
        ],
        "markup_named_by_undo: undo and redo name the markup they took away"
    );
    let (text, data, plain) = undone(&s, c, RevertWhat::Version(set));
    assert_eq!(
        (text, data),
        (
            format!("reverted version {set}\n"),
            format!("{{\"reverts\":{set}}}")
        ),
        "markup_named_by_undo: a revert of another change says what it always said"
    );
    assert_eq!(
        log(&s, c)[1..],
        [
            row(set, "part set", false),
            row(mark, "mark add", true),
            row(undo, "undo", true),
            row(redo, "redo", true),
            row(plain, "revert", false),
        ],
        "markup_named_by_undo: the log names them so"
    );
}

/// markup_batch_is_all_or_none: a batch of markup calls is a markup; one with another edit in
/// it is not.
/// Plant: `markup-any-call`.
#[test]
fn markup_batch_is_all_or_none() {
    let f = fx("batch");
    let (s, c) = f.open(MARKS);
    let batch = |calls: [&[&str]; 2]| {
        let calls: Vec<BatchCall> = calls.iter().map(|a| BatchCall::new(argv(a))).collect();
        let o = s.run_batch(c, &[], &calls, &ToolOptions::new()).unwrap();
        o.version_made().expect("the batch makes a version")
    };
    let marks = batch([
        &["mark", "add", "@n:9", "note", "Look"],
        &["mark", "set", "@n:9", "note", "here"],
    ]);
    let mixed = batch([
        &["mark", "set", "@n:9", "note", "there"],
        &["part", "set", "@n:2", "name", "Gate"],
    ]);
    assert_eq!(
        log(&s, c)[1..],
        [row(marks, "batch", true), row(mixed, "batch", false)],
        "markup_batch_is_all_or_none: a batch is a markup when every call is one"
    );
}

/// markup_of_versions_recorded_before: nothing is stored for a markup, so a version recorded
/// while the pack declared its verb a rewrite (an older pack, an older kit) is named one once
/// the pack declares it, and a store written by this pack says the same to the older one as
/// ever.
/// Plant: `markup-not-named`.
#[test]
fn markup_of_versions_recorded_before() {
    let mut f = fx("before");
    let (s, c) = f.open(PLAIN);
    let mark = run(&s, c, &["mark", "add", "@n:9", "note", "Look"]);
    let before = log(&s, c);
    drop(s);
    f.restart();
    let (s, c) = f.open(MARKS);
    let after = log(&s, c);
    let more = run(&s, c, &["mark", "set", "@n:9", "note", "here"]);
    drop(s);
    f.restart();
    let (s, c) = f.open(PLAIN);
    assert_eq!(
        (before, after, log(&s, c)),
        (
            vec![(1, None, false), row(mark, "mark add", false)],
            vec![(1, None, false), row(mark, "mark add", true)],
            vec![
                (1, None, false),
                row(mark, "mark add", false),
                row(more, "mark set", false)
            ],
        ),
        "markup_of_versions_recorded_before: the pack's verbs say what a recorded version is"
    );
}

// ----- the parity check -----

/// The blob rows of a pack with the index, the comment threads and [`MARKS`]' first three verbs.
fn rows() -> Vec<ParityRow> {
    use PersonAction as P;
    let claims: &[&str] = &["claim", "claim --renew", "claim --release"];
    let mut rows = vec![
        ParityRow::live(P::Caret, claims),
        ParityRow::live(
            P::Annotate,
            &[
                "comment",
                "reply",
                "resolve",
                "resolve --reopen",
                "comment --delete",
                "comments",
                "comments --log",
                "reanchor",
                "mark add",
                "mark set",
            ],
        ),
        ParityRow::live(P::Mention, &["comment", "reply"]),
    ];
    rows.extend(P::for_tier(Tier::Blob).map(|a| match a {
        P::Open => ParityRow::live(a, &["open"]),
        P::Close => ParityRow::live(a, &["leave"]),
        P::ReadAll => ParityRow::live(a, &["cat", "part list", "part show", "outline", "node"]),
        P::ViewRange => ParityRow::deferred(a, &["view"], "later", "a view-region verb"),
        P::Who => ParityRow::live(a, &["who"]),
        P::Rewrite => ParityRow::live(a, &["write", "part set"]),
        P::Undo => ParityRow::live(a, &["undo", "redo"]),
        P::Saved => ParityRow::live(a, &["status", "flush"]),
        P::Watch => ParityRow::deferred(a, &["watch"], "later", "no blob subscription"),
        P::History => ParityRow::live(a, &["log", "show --version", "part diff"]),
        P::Restore => ParityRow::live(a, &["restore", "version --name"]),
        P::Rename => ParityRow::live(a, &["mv"]),
        P::Blame => ParityRow::live(a, &["blame", "part blame"]),
        P::Export => ParityRow::live(a, &["export", "export --version"]),
        P::WhyOff => ParityRow::live(a, &["status"]),
        P::Purge => ParityRow::deferred(a, &["purge"], "later", "no purge verb yet"),
        P::Approve => ParityRow::live(a, &["approve", "decline"]),
        P::Pending => ParityRow::live(a, &["log --pending", "approvals"]),
        P::Revert => ParityRow::live(a, &["revert"]),
        P::Lease => ParityRow::live(a, &["lease", "lease --renew"]),
        P::ReleaseLease => ParityRow::live(a, &["lease --release"]),
        P::BreakLease => ParityRow::live(a, &["lease --break"]),
        other => panic!("{other:?}: no row"),
    }));
    rows
}

fn indexed(st: &mut BlobStage) -> Result<(), String> {
    st.index_all()
}

/// The person path: the tab runs the verb on its own connection.
fn tab(p: &mut BlobPerson<'_>, a: &[&str]) -> Result<Step, String> {
    let c = p.conn()?;
    let o = p
        .session()
        .run_tool(c, &argv(a), &ToolOptions::new())
        .map_err(|e| format!("{e:?}"))?;
    let text = String::from_utf8_lossy(&o.stdout).into_owned();
    Ok(Step::exit(o.exit, Output::Text(text)))
}

/// The agent path: the registered verb.
fn cli(a: &mut BlobAgent<'_>, v: &[&str]) -> Result<Step, String> {
    let o = a.verb(v, b"")?;
    let VerbValue::Tool(t) = &o.value else {
        return Err(format!("{}: refused: {:?}", o.verb, o.refused));
    };
    let text = String::from_utf8_lossy(&t.stdout).into_owned();
    Ok(Step::exit(o.exit, Output::Text(text)))
}

const ADD: &[&str] = &["mark", "add", "@n:9", "note", "Look"];
const SET: &[&str] = &["mark", "set", "@n:2", "note", "here"];
const PART: &[&str] = &["part", "set", "@n:2", "name", "Gate"];

fn case(
    action: PersonAction,
    verb: &'static str,
    person: parity::BlobPersonFn,
    agent: parity::BlobAgentFn,
) -> BlobCase {
    BlobCase::new(action, verb, "the pack's own verb", person, agent)
        .initial(DOC.as_bytes())
        .setup(indexed)
}

/// markup_verb_passes_the_parity_check: a pack's verb declared `Annotate` is listed under that
/// row and run both ways by `check_blob`, with the pack's other verbs. The check still fails for
/// a markup verb the list leaves out, one with no case, and a case whose agent does something
/// else.
#[test]
fn markup_verb_passes_the_parity_check() {
    use PersonAction as P;
    let pack: Arc<dyn BlobPack> = Arc::new(pack(&MARKS[..3]));
    let reg = Registry::for_blob_pack(pack.as_ref()).unwrap();
    let second: &'static [u8] = b"IDX\n@n:1|layer|Roof|-|1|-|-|-\n@n:2|line|Door|-|1|-|door2|-\n";
    let mut extra = parity::kit_index_cases(&VERBS, DOC.as_bytes(), second);
    let own = [
        case(P::Annotate, "mark add", |p| tab(p, ADD), |a| cli(a, ADD)),
        case(P::Annotate, "mark set", |p| tab(p, SET), |a| cli(a, SET)),
        case(P::Rewrite, "part set", |p| tab(p, PART), |a| cli(a, PART)),
    ];
    extra.extend(own);
    let report = parity::check_blob(pack.clone(), &rows(), &reg, &extra)
        .unwrap_or_else(|f| panic!("{}", parity::render(&f)));
    let ran = |a: P, v: &str| report.matched.iter().any(|m| m.0 == a && m.1 == v);
    assert!(
        ran(P::Annotate, "mark add") && ran(P::Annotate, "mark set") && ran(P::Rewrite, "part set"),
        "markup_verb_passes_the_parity_check: the pack's verbs ran both ways ({:?})",
        report.matched
    );
    let short: Vec<ParityRow> = rows()
        .into_iter()
        .map(|r| match r.action {
            P::Annotate => ParityRow::live(P::Annotate, &r.verbs[..r.verbs.len() - 1]),
            _ => r,
        })
        .collect();
    let unlisted = parity::check_blob_list(&short, &reg, &extra);
    let no_case = parity::check_blob_list(&rows(), &reg, &extra[..extra.len() - 2]);
    let other = case(P::Annotate, "mark set", |p| tab(p, SET), |a| cli(a, PART));
    let differs = parity::run_blob_case(&pack, &reg, &other);
    assert!(
        matches!(&unlisted[..], [Failure::VerbNotListed { action: P::Annotate, verb }] if verb == "mark set")
            && no_case.iter().any(
                |f| matches!(f, Failure::NoCase { action: P::Annotate, verb } if verb == "mark set")
            )
            && matches!(&differs[..], [Failure::Mismatch { .. }]),
        "markup_verb_passes_the_parity_check: a gap is a failure ({unlisted:?} {no_case:?} \
         {differs:?})"
    );
}
