//! The tier-0 verb path (`docs/SESSIONS.md`, "Verbs on a blob doc"): a file type's own verb,
//! run by the kit on a blob doc, through `BlobSession::run_tool`. The pack is the index test
//! pack ([`index_pack`]) with its verbs: the kit applies their plans, checks the output with the
//! pack's own index, records the verb, and keeps the dry-run contract. Public API only.
//!
//! Each row names the plant (`MPC_T0V_MUTANT`, `k2_mpc_base::differential::Tier0VerbMutant`)
//! it catches; the plants part runs each one alone over this file.

use std::cell::Cell;
use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::io::Read;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

mod index_pack;
use index_pack::{plans, run_hook, set_hook, take_checks, IxPack, VERB_SET};

use k2_mpc_base::annot::{Attachment, NewAnchor, NewComment, ThreadQuery};
use k2_mpc_base::blob::{BlobConfig, BlobStore};
use k2_mpc_base::errors::{capabilities, ErrorReport, Value};
use k2_mpc_base::index::{Digest, IndexSpec, NodeChangeKind, NodeKey, PURGED_ADDRESS};
use k2_mpc_base::parity::{PersonAction, Registry, Source, VerbKind};
use k2_mpc_base::session::{
    AgentWrites, AuditEvent, BatchCall, BlobPack, BlobPlan, BlobSession, BlobVerb, BlobVerbCtx,
    BlobVerbOut, BlobVerbRefused, ClaimPolicy, Config, ConnId, DiskCheck, FoundIn, Host,
    NotReached, OpenedAt, Participant, ParticipantKind, PurgeRequest, PurgeScope, PurgeText,
    RevertWhat, Rights, SavePairing, SessionError, SessionManager, Stay, TextFilePack, TextSearch,
    VerbInput, VerbMerge, EXPECT_TIME_MAX_MS,
};
use k2_mpc_base::store::{
    DocKey, DocStore, LoggedCall, StoreError, VerbLog, VerbLogEntry, VersionId, VERB_LOG_MAX_BYTES,
};
use k2_mpc_base::tools::{ToolOptions, ToolOutput};

// ---------- the fixture ----------

struct TestHost {
    now: AtomicU64,
    rights: Mutex<HashMap<String, Rights>>,
    events: Mutex<Vec<AuditEvent>>,
}

impl Host for TestHost {
    fn rights(&self, who: &Participant, _key: &DocKey) -> Rights {
        self.rights
            .lock()
            .unwrap()
            .get(&who.pid)
            .copied()
            .unwrap_or(Rights::none())
    }
    fn now_ms(&self) -> u64 {
        self.now.load(Ordering::SeqCst)
    }
    fn on_event(&self, ev: &AuditEvent) {
        self.events.lock().unwrap().push(ev.clone());
    }
}

struct Fx {
    dir: PathBuf,
    ws: PathBuf,
    host: Arc<TestHost>,
    store: Arc<DocStore>,
    blobs: Arc<BlobStore>,
    config: Config,
    mgr: SessionManager,
    /// Kept after the row (an N-1 row's store, read by another build): not removed on drop.
    keep: bool,
}

impl Drop for Fx {
    fn drop(&mut self) {
        if !self.keep {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }
}

fn fx(tag: &str, tweak: impl FnOnce(&mut Config)) -> Fx {
    static N: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "k2mb-t0v-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = fs::remove_dir_all(&dir);
    fx_in(dir, tweak, false)
}

/// The fixture in `dir` (made if missing); `keep` leaves it in place after the row.
fn fx_in(dir: PathBuf, tweak: impl FnOnce(&mut Config), keep: bool) -> Fx {
    fs::create_dir_all(dir.join("ws")).unwrap();
    let dir = fs::canonicalize(dir).unwrap();
    let ws = dir.join("ws");
    let host = Arc::new(TestHost {
        now: AtomicU64::new(1_000_000),
        rights: Mutex::new(HashMap::new()),
        events: Mutex::new(Vec::new()),
    });
    let store = Arc::new(DocStore::open(dir.join("docs.redb")).unwrap());
    let h = host.clone();
    let blobs = Arc::new(
        BlobStore::open(
            store.clone(),
            dir.join("blobs"),
            BlobConfig::default(),
            Arc::new(move || h.now_ms()),
        )
        .unwrap(),
    );
    let mut c = Config::default();
    c.edit_rate_per_s = 1_000_000;
    c.edit_burst = 1_000_000;
    c.blob_verb_max_spans = 4;
    tweak(&mut c);
    let mgr =
        SessionManager::new(store.clone(), host.clone(), c.clone()).with_blob_store(blobs.clone());
    Fx {
        dir,
        ws,
        host,
        store,
        blobs,
        config: c,
        mgr,
        keep,
    }
}

fn key(p: &str) -> DocKey {
    DocKey {
        space: "ws".into(),
        path: p.into(),
    }
}

/// The test pack with its verbs, and a merge.
fn pack() -> IxPack {
    IxPack {
        verbs: VERB_SET,
        merge: true,
        ..IxPack::default()
    }
}

/// Three nodes; each node's line follows a doc attribute's line, and one ends the file.
const DOC: &str = "IDX\n#attr a=0123456789\n@n:1|layer|Walls|-|1|-|-|-\n#attr b=0123456789\n\
                   @n:2|line|L2|0|1|-|-|-\n#attr c=0123456789\n@n:3|line|L3|0|1|-|-|-\n\
                   #attr d=0123456789\n";
const LINE2: &str = "@n:2|line|L2|0|1|-|-|-";

/// Index the current version.
fn index(s: &BlobSession) {
    if let Some(j) = s.index_job(None).unwrap() {
        j.run().unwrap();
    }
}

impl Fx {
    /// A doc with no file, indexed.
    fn open(&self, name: &str, bytes: &str, pack: IxPack) -> Arc<BlobSession> {
        let s = self
            .mgr
            .open_blob(Arc::new(pack), &key(name), Some(&mut bytes.as_bytes()))
            .unwrap();
        index(&s);
        s
    }
    /// A doc of a file on disk, indexed.
    fn open_file(&self, name: &str, bytes: &str, pack: IxPack) -> Arc<BlobSession> {
        fs::write(self.ws.join(name), bytes).unwrap();
        let s = self
            .mgr
            .open_blob_file(Arc::new(pack), &key(name), &self.ws.join(name), &self.ws)
            .unwrap();
        index(&s);
        s
    }
    fn join(&self, s: &BlobSession, pid: &str, kind: ParticipantKind) -> ConnId {
        self.host
            .rights
            .lock()
            .unwrap()
            .insert(pid.into(), Rights::full().with_owner(true));
        s.join(
            Participant::new(pid, pid, "#123456", kind, "cli"),
            Stay::Held,
        )
        .unwrap()
        .conn
    }
    fn events(&self) -> usize {
        self.host.events.lock().unwrap().len()
    }
}

fn argv(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| (*s).to_owned()).collect()
}

/// A call with its result as data (every outcome is one object).
fn call_with(s: &BlobSession, c: ConnId, a: &[&str], opts: ToolOptions) -> ToolOutput {
    s.run_tool(c, &argv(a), &opts.result_json(true))
        .expect("with the result asked for, every outcome is a result")
}

fn call(s: &BlobSession, c: ConnId, a: &[&str]) -> ToolOutput {
    call_with(s, c, a, ToolOptions::new())
}

fn res(o: &ToolOutput) -> &Value {
    o.result().expect("a result")
}

fn at<'a>(v: &'a Value, path: &[&str]) -> &'a Value {
    path.iter().fold(v, |v, k| {
        v.get(k)
            .unwrap_or_else(|| panic!("no {k} in {}", v.to_json()))
    })
}

fn err_id(o: &ToolOutput) -> Option<String> {
    res(o)
        .get("error")
        .and_then(|e| e.get("id"))
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn after_of(o: &ToolOutput) -> Option<VersionId> {
    at(res(o), &["version", "after"]).as_u64()
}

fn bytes_at(s: &BlobSession, c: ConnId, v: VersionId) -> Vec<u8> {
    let mut r = s.read_version(c, v).unwrap();
    let mut out = Vec::new();
    r.reader.read_to_end(&mut out).unwrap();
    out
}

fn sha(b: &[u8]) -> String {
    let d = Digest::of(b);
    let mut s = "sha256:".to_owned();
    for x in d.as_bytes() {
        s.push_str(&format!("{x:02x}"));
    }
    s
}

/// Where `a` and `b` differ: the length of their common prefix, and of their common suffix
/// after it.
fn differing(a: &[u8], b: &[u8]) -> (usize, usize) {
    let p = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let q = a[p..]
        .iter()
        .rev()
        .zip(b[p..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    (p, q)
}

/// Assert the bytes `input` and `stored` differ only inside `input[line_at..line_end]`.
fn only_inside(input: &[u8], stored: &[u8], line_at: usize, line_end: usize, row: &str) {
    let (p, q) = differing(input, stored);
    assert!(
        p >= line_at && input.len() - q <= line_end,
        "{row}: the bytes outside the spans are the input's (they differ at {p}..{}, the span \
         is {line_at}..{line_end})",
        input.len() - q
    );
}

/// The changed units of a result, as (address, field).
fn units(v: &Value) -> BTreeSet<(String, Option<String>)> {
    let Some(Value::List(us)) = v.get("changed").and_then(|c| c.get("units")) else {
        return BTreeSet::new();
    };
    us.iter()
        .map(|u| {
            (
                u.get("address")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
                u.get("field").and_then(Value::as_str).map(str::to_owned),
            )
        })
        .collect()
}

/// The units an index diff of two stored versions gives, as (address, field): computed here,
/// apart from the kit's own result code.
fn diff_units(
    s: &BlobSession,
    c: ConnId,
    from: VersionId,
    to: VersionId,
) -> BTreeSet<(String, Option<String>)> {
    let d = s.index_diff(c, from, to).unwrap();
    let mut out = BTreeSet::new();
    for ch in &d.changes {
        let k = ch.key.as_str().to_owned();
        let whole = [
            NodeChangeKind::Added,
            NodeChangeKind::Removed,
            NodeChangeKind::Moved,
            NodeChangeKind::Renamed,
            NodeChangeKind::Content,
            NodeChangeKind::Text,
        ];
        if ch.changes.iter().any(|x| whole.contains(x)) {
            out.insert((k.clone(), None));
        }
        for p in &ch.props {
            out.insert((k.clone(), Some(p.clone())));
        }
    }
    out
}

// ---------- the kit rows ----------

/// copy_exact: the bytes outside the plan's ranges are the input's, by an independent diff of
/// the input and the stored output. Plant: `applier-off-by-one`.
#[test]
fn copy_exact() {
    let f = fx("copy", |_| {});
    let s = f.open("a.idx", DOC, pack());
    let c = f.join(&s, "ann", ParticipantKind::Person);
    let h = s.status().unwrap().version;
    let o = call(&s, c, &["part", "set", "@n:2", "name", "Wall two"]);
    assert_eq!(
        o.exit,
        0,
        "copy_exact: the verb lands: {}",
        res(&o).to_json()
    );
    let after = after_of(&o).expect("copy_exact: a version");
    let input = bytes_at(&s, c, h);
    let stored = bytes_at(&s, c, after);
    // the independent diff: the input with the one line replaced, byte for byte
    let want = String::from_utf8_lossy(&input).replace(LINE2, "@n:2|line|Wall two|0|1|-|-|-");
    assert_eq!(
        String::from_utf8_lossy(&stored),
        want,
        "copy_exact: the bytes outside the spans are the input's"
    );
    println!("copy_exact: {} bytes compared, one span", stored.len());
}

/// plan_checked: unsorted, overlapping, out-of-file and over-cap plans each refuse E725, and
/// the version stays. Plant: `plan-unchecked`.
#[test]
fn plan_checked() {
    let f = fx("plan", |_| {});
    let s = f.open("a.idx", DOC, pack());
    let c = f.join(&s, "ann", ParticipantKind::Person);
    let h = s.status().unwrap().version;
    let mut got = Vec::new();
    for a in [
        &["part", "bad", "unsorted", "@n:2", "@n:3"][..],
        &["part", "bad", "overlap", "@n:2"],
        &["part", "bad", "outside"],
        &["part", "bad", "many"],
    ] {
        let o = call(&s, c, a);
        got.push((err_id(&o), o.exit, s.status().unwrap().version == h));
    }
    let want = vec![(Some("MPC-E725".to_owned()), 2, true); 4];
    assert_eq!(
        got, want,
        "plan_checked: each bad plan is refused as a bad plan (E725), exit 2, nothing written"
    );
    println!("plan_checked: {} bad plans refused", got.len());
}

/// strayed_refused: a verb changing a node it didn't declare refuses E726, naming it, and
/// nothing is written. Plant: `stray-unchecked`.
#[test]
fn strayed_refused() {
    let f = fx("stray", |_| {});
    let s = f.open("a.idx", DOC, pack());
    let c = f.join(&s, "ann", ParticipantKind::Person);
    let h = s.status().unwrap().version;
    let o = call(&s, c, &["part", "bad", "stray", "@n:2", "@n:3"]);
    let keys = res(&o)
        .get("error")
        .and_then(|e| e.get("details"))
        .and_then(|d| d.get("keys"))
        .map(Value::to_json);
    let got = (err_id(&o), keys, s.status().unwrap().version == h);
    let want = (
        Some("MPC-E726".to_owned()),
        Some(r#"["@n:3"]"#.to_owned()),
        true,
    );
    assert_eq!(
        got, want,
        "strayed_refused: a neighbour's change refuses E726, naming it; nothing written"
    );
    println!("strayed_refused: 1 strayed node");
}

/// output_checked: an output the pack's own index refuses gives E727; nothing is written.
/// Plant: `output-index-skipped`.
#[test]
fn output_checked() {
    let f = fx("output", |_| {});
    let s = f.open("a.idx", DOC, pack());
    let c = f.join(&s, "ann", ParticipantKind::Person);
    let h = s.status().unwrap().version;
    let o = call(&s, c, &["part", "bad", "garble"]);
    let got = (err_id(&o), s.status().unwrap().version == h);
    assert_eq!(
        got,
        (Some("MPC-E727".to_owned()), true),
        "output_checked: an output the index refuses gives E727; nothing written"
    );
    println!("output_checked: 1 output refused");
}

/// units_from_index: the result's changed units are the index diff of the two stored
/// versions, not the pack's `touched`. Plant: `units-from-plan`.
#[test]
fn units_from_index() {
    let f = fx("units", |_| {});
    let s = f.open("a.idx", DOC, pack());
    let c = f.join(&s, "ann", ParticipantKind::Person);
    let h = s.status().unwrap().version;
    let o = call(&s, c, &["part", "set", "@n:2", "note", "hello"]);
    assert_eq!(o.exit, 0, "units_from_index: lands: {}", res(&o).to_json());
    let after = after_of(&o).unwrap();
    index(&s);
    let want = diff_units(&s, c, h, after);
    let n = want.len();
    assert!(n > 0, "units_from_index: the diff has units");
    let u = at(res(&o), &["changed", "units"]).to_json();
    let values = u.contains(r#""before":null,"after":"hello""#);
    assert_eq!(
        (units(res(&o)), values),
        (want, true),
        "units_from_index: the changed units are the index diff's (by address and field, and \
         the attribute's values)"
    );
    println!("units_from_index: {n} units");
}

/// lease_only: a `merge: Lease` verb without the caller's own lease refuses E718; with it, it
/// lands and says so; under another's lease, E701 exit 5. Plant: `lease-only-ignored`.
#[test]
fn lease_only() {
    let f = fx("lease", |_| {});
    let s = f.open("a.idx", DOC, pack());
    let ann = f.join(&s, "ann", ParticipantKind::Person);
    let bob = f.join(&s, "bob", ParticipantKind::Person);
    let h = s.status().unwrap().version;
    let a = ["part", "guard", "@n:2", "note", "x"];
    let mut got = Vec::new();
    let o = call(&s, ann, &a);
    got.push((err_id(&o), o.exit, s.status().unwrap().version == h));
    s.acquire_lease(ann, None).unwrap();
    let o = call(&s, ann, &a);
    let noted = at(res(&o), &["notes"]).to_json().contains("lease_only");
    got.push((err_id(&o), o.exit, noted));
    s.release_lease(ann).unwrap();
    s.acquire_lease(bob, None).unwrap();
    let o = call(&s, ann, &a);
    got.push((err_id(&o), o.exit, true));
    let e = |id: &str| Some(id.to_owned());
    let want = vec![
        (e("MPC-E718"), 2, true),
        (None, 0, true),
        (e("MPC-E701"), 5, true),
    ];
    assert_eq!(
        got, want,
        "lease_only: without the caller's own lease, E718; under it, it lands and says \
         lease_only; under another's, E701 exit 5"
    );
    println!("lease_only: 3 cases");
}

/// A pack with no structure index and the given verbs.
struct NoIndex(&'static [BlobVerb]);
impl BlobPack for NoIndex {
    fn verbs(&self) -> &'static [BlobVerb] {
        self.0
    }
}

/// A pack with an index, the given verbs and refusals.
struct Verbs(
    &'static [BlobVerb],
    bool,
    &'static [k2_mpc_base::errors::ErrorEntry],
);
impl BlobPack for Verbs {
    fn index_spec(&self) -> Option<IndexSpec> {
        Some(IndexSpec::new("idx", 1, &index_pack::VERBS))
    }
    fn can_merge(&self) -> bool {
        self.1
    }
    fn verbs(&self) -> &'static [BlobVerb] {
        self.0
    }
    fn errors(&self) -> &'static [k2_mpc_base::errors::ErrorEntry] {
        self.2
    }
}

fn noop(
    _: &BlobVerbCtx<'_>,
    _: &mut dyn Read,
    _: &[String],
) -> Result<BlobVerbOut, BlobVerbRefused> {
    Ok(BlobVerbOut::edit(BlobPlan::new(), ""))
}

const E: &[PersonAction] = &[PersonAction::Rewrite];

macro_rules! verbs {
    ($($v:expr),* $(,)?) => {{
        static V: &[BlobVerb] = &[$($v),*];
        V
    }};
}

const fn ed(name: &'static str) -> BlobVerb {
    BlobVerb::edit(name, "", E, VerbMerge::Pack, VerbInput::Stream, noop).with_word("set")
}

/// verbs_only_admits_verbs: a pack whose agents change it only through its verbs
/// (`AgentWrites::VerbsOnly`): an agent's whole-file write is refused (`MPC-E715`) and nothing
/// is written; its verb lands, and a dry run of the verb answers as the real run. Plant:
/// `verbs-only-check-in-verb-path`.
#[test]
fn verbs_only_admits_verbs() {
    let f = fx("verbs-only", |_| {});
    let s = f.open(
        "a.idx",
        DOC,
        IxPack {
            agent_writes: Some(AgentWrites::VerbsOnly),
            ..pack()
        },
    );
    let bot = f.join(&s, "bot", ParticipantKind::Agent);
    let v = s.status().unwrap().version;
    let write = s
        .write_bytes(bot, format!("{DOC}#attr w=1\n").as_bytes(), v)
        .err()
        .map(|e| e.report().id().to_owned());
    let unwritten = s.status().unwrap().version == v;
    let a = ["part", "set", "@n:2", "note", "x"];
    let dry: Vec<&str> = a.iter().copied().chain(["--dry-run"]).collect();
    let p = call(&s, bot, &dry);
    let r = call(&s, bot, &a);
    let alike = ["exit", "changed"]
        .iter()
        .all(|k| res(&p).get(k) == res(&r).get(k));
    assert_eq!(
        (write, unwritten, err_id(&p), err_id(&r), alike),
        (Some("MPC-E715".to_owned()), true, None, None, true),
        "verbs_only_admits_verbs: an agent's whole-file write refuses E715, nothing written; its \
         verb lands, the dry run alike (a dry run commits nothing)"
    );
}

/// refused_and_allowed_unchanged: `AgentWrites::Refused` refuses an agent's write and its verb
/// (`MPC-E715`); `AgentWrites::Allowed` admits both.
#[test]
fn refused_and_allowed_unchanged() {
    let run = |w: AgentWrites| {
        let f = fx("agent-writes", |_| {});
        let s = f.open(
            "a.idx",
            DOC,
            IxPack {
                agent_writes: Some(w),
                ..pack()
            },
        );
        let bot = f.join(&s, "bot", ParticipantKind::Agent);
        let v = s.status().unwrap().version;
        let write = s
            .write_bytes(bot, format!("{DOC}#attr w=1\n").as_bytes(), v)
            .err()
            .map(|e| e.report().id().to_owned());
        // the written version's index, as the host's job records it
        index(&s);
        let verb = err_id(&call(&s, bot, &["part", "set", "@n:2", "note", "x"]));
        (write, verb)
    };
    let e715 = Some("MPC-E715".to_owned());
    assert_eq!(
        (run(AgentWrites::Refused), run(AgentWrites::Allowed)),
        ((e715.clone(), e715), (None, None)),
        "refused_and_allowed_unchanged: Refused refuses an agent's write and verb (E715); \
         Allowed admits both"
    );
}

/// verb_word: an edit verb's past-tense word is in `capabilities` and in its result
/// (`changed.word`), on a dry run and a real run alike; the registry refuses an edit verb with
/// no word, or one not lowercase. Plant: `word-dropped`.
#[test]
fn verb_word() {
    let r = Registry::for_blob_pack(&pack()).expect("verb_word: the test pack's verbs");
    let caps = capabilities(&[&r], &Config::default()).to_json();
    let listed = caps.contains(r#""input":"stream","word":"set""#);
    let f = fx("word", |_| {});
    let s = f.open("a.idx", DOC, pack());
    let c = f.join(&s, "ann", ParticipantKind::Person);
    let word = |o: &ToolOutput| {
        res(o)
            .get("changed")
            .and_then(|ch| ch.get("word"))
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    let dry = word(&call(
        &s,
        c,
        &["part", "set", "@n:2", "note", "x", "--dry-run"],
    ));
    let real = word(&call(&s, c, &["part", "set", "@n:2", "note", "x"]));
    let none = Registry::for_blob_pack(&Verbs(
        verbs![BlobVerb::edit(
            "part x",
            "",
            E,
            VerbMerge::Pack,
            VerbInput::Stream,
            noop
        )],
        true,
        &[],
    ))
    .is_err();
    let upper = Registry::for_blob_pack(&Verbs(verbs![ed("part x").with_word("Moved")], true, &[]))
        .is_err();
    assert_eq!(
        (listed, dry, real, none, upper),
        (
            true,
            Some("set".to_owned()),
            Some("set".to_owned()),
            true,
            true
        ),
        "verb_word: the word is in capabilities and in the result, a dry run's and the same \
         call's real run (a dry run commits nothing); the registry refuses each bad pack: an \
         edit verb with no word or one not lowercase"
    );
}

/// registry_rules: the registry lists a blob pack's verbs (kind, merge, input; in
/// `capabilities` too) and refuses: `merge: Pack` on a pack that can't merge, an edit verb
/// with no index, a name clash, twice, serving nothing, an exit outside the table, and a
/// refusal whose id isn't the pack's. A pack it refuses runs nothing. Plant:
/// `registry-unchecked`.
#[test]
fn registry_rules() {
    let r = Registry::for_blob_pack(&pack()).expect("registry_rules: the test pack's verbs");
    let set = r
        .get("part set")
        .expect("registry_rules: part set is listed");
    assert_eq!(set.kind, VerbKind::Edit);
    assert_eq!(set.source, Source::Pack);
    assert!(set.runs_through_run_tool());
    let b = set.blob.expect("blob facts");
    assert_eq!((b.merge, b.input), (Some("pack"), "stream"));
    assert_eq!(
        r.get("part guard").unwrap().blob.unwrap().merge,
        Some("lease")
    );
    assert_eq!(r.get("part add").unwrap().blob.unwrap().input, "whole");
    let peek = r.get("part peek").unwrap();
    assert_eq!(
        (peek.kind, peek.blob.unwrap().merge),
        (VerbKind::Read, None)
    );
    assert_eq!(r.errors().len(), 1, "registry_rules: the pack's refusal");
    let caps = capabilities(&[&r], &Config::default()).to_json();
    assert!(
        caps.contains(r#""name":"part set","kind":"edit""#)
            && caps.contains(r#""merge":"pack","input":"stream""#),
        "registry_rules: capabilities lists merge and input"
    );
    let mut refused = 0;
    let bad: Vec<(&str, Box<dyn BlobPack>)> = vec![
        (
            "merge: Pack, no merge",
            Box::new(Verbs(VERB_SET, false, &[])),
        ),
        (
            "an edit verb with no index",
            Box::new(NoIndex(verbs![ed("part set")])),
        ),
        (
            "a kit verb's word",
            Box::new(Verbs(verbs![ed("cat it")], true, &[])),
        ),
        (
            "an index verb's name",
            Box::new(Verbs(verbs![ed("part list")], true, &[])),
        ),
        ("batch", Box::new(Verbs(verbs![ed("batch it")], true, &[]))),
        (
            "an annotation verb's word",
            Box::new(Verbs(verbs![ed("comment it")], true, &[])),
        ),
        (
            "outline",
            Box::new(Verbs(verbs![ed("outline it")], true, &[])),
        ),
        (
            "twice",
            Box::new(Verbs(verbs![ed("part x"), ed("part x")], true, &[])),
        ),
        (
            "three words",
            Box::new(Verbs(verbs![ed("part x y")], true, &[])),
        ),
        (
            "serves nothing",
            Box::new(Verbs(
                verbs![BlobVerb::edit(
                    "part x",
                    "",
                    &[],
                    VerbMerge::Pack,
                    VerbInput::Stream,
                    noop
                )],
                true,
                &[],
            )),
        ),
        (
            "an exit outside the table",
            Box::new(Verbs(verbs![ed("part x").with_exits(&[0, 9])], true, &[])),
        ),
        (
            "another pack's id",
            Box::new(Verbs(verbs![ed("part x")], true, {
                static X: &[k2_mpc_base::errors::ErrorEntry] =
                    &[k2_mpc_base::errors::ErrorEntry::pack(
                        "XYZ-E001", "x", 2, "x", "x",
                    )];
                X
            })),
        ),
    ];
    let mut missed: Vec<String> = Vec::new();
    for (why, p) in &bad {
        if Registry::for_blob_pack(p.as_ref()).is_ok() {
            missed.push((*why).to_owned());
        }
        refused += 1;
    }
    // a pack the registry refuses runs nothing
    let f = fx("registry", |_| {});
    let s = f.open(
        "a.idx",
        DOC,
        IxPack {
            verbs: VERB_SET,
            merge: false,
            ..IxPack::default()
        },
    );
    let c = f.join(&s, "ann", ParticipantKind::Person);
    let h = s.status().unwrap().version;
    let o = call(&s, c, &["part", "set", "@n:2", "note", "x"]);
    if o.exit != 2 || s.status().unwrap().version != h {
        missed.push("a refused pack's verb ran".to_owned());
    }
    assert_eq!(
        missed,
        Vec::<String>::new(),
        "registry_rules: the registry refuses each bad pack, and a refused pack runs nothing"
    );
    println!("registry_rules: {refused} packs refused");
}

/// verb_recorded: the log, the versions and node blame show the verb; it is in the store
/// (another manager reads it); a content purge keeps it; erasure clears it. Plants:
/// `verb-not-recorded-blob`, `verb-kept-on-erase`.
#[test]
fn verb_recorded() {
    let f = fx("record", |_| {});
    let s = f.open("a.idx", DOC, pack());
    let own = f.join(&s, "own", ParticipantKind::Person);
    let bot = f.join(&s, "bot", ParticipantKind::Agent);
    let o = call(&s, bot, &["part", "set", "@n:2", "name", "Two"]);
    assert_eq!(o.exit, 0, "verb_recorded: lands: {}", res(&o).to_json());
    let v = after_of(&o).unwrap();
    let set = Some("part set");
    let mut checks: Vec<(&str, bool)> = Vec::new();
    let log = s.log(own).unwrap();
    let e = log.iter().find(|e| e.id == v).unwrap();
    checks.push(("the log shows the verb", e.verb.as_deref() == set));
    checks.push(("no calls but a batch's", e.calls.is_empty()));
    let vs = s.versions(own).unwrap();
    checks.push((
        "the version shows it",
        vs.last().unwrap().1.verb.as_deref() == set,
    ));
    checks.push(("the import has none", vs[0].1.verb.is_none()));
    index(&s);
    let bl = s.index_blame(own, None).unwrap();
    let row = |k: &str| bl.rows.iter().find(|r| r.key.as_str() == k).unwrap();
    let two = row("@n:2");
    checks.push((
        "node blame shows the verb",
        (two.version, two.verb.as_deref()) == (v, set),
    ));
    checks.push(("a node it didn't make has none", row("@n:1").verb.is_none()));
    // another manager over the same store reads it back
    drop(s);
    f.mgr.release().unwrap();
    let mgr = SessionManager::new(f.store.clone(), f.host.clone(), f.config.clone())
        .with_blob_store(f.blobs.clone());
    let s = mgr
        .open_blob(Arc::new(pack()), &key("a.idx"), None)
        .unwrap();
    let own = s
        .join(
            Participant::new("own", "own", "#1", ParticipantKind::Person, "cli"),
            Stay::Held,
        )
        .unwrap()
        .conn;
    let entry = |s: &BlobSession| s.log(own).unwrap().into_iter().find(|e| e.id == v).unwrap();
    checks.push(("after a restart", entry(&s).verb.as_deref() == set));
    // a content purge keeps it
    let head = s.status().unwrap().version;
    s.write_bytes(own, DOC.as_bytes(), head).unwrap();
    s.purge(own, Some(v)).unwrap();
    let e = entry(&s);
    checks.push((
        "a content purge keeps it",
        e.redacted && e.verb.as_deref() == set,
    ));
    // erasure clears it
    s.erase_participant(own, "bot", "erased-1").unwrap();
    checks.push(("erasure clears it", entry(&s).verb.is_none()));
    let failed: Vec<&str> = checks
        .iter()
        .filter(|(_, ok)| !ok)
        .map(|(n, _)| *n)
        .collect();
    assert_eq!(
        failed,
        Vec::<&str>::new(),
        "verb_recorded: the verb's record holds (log, versions, blame, restart, purge, erasure)"
    );
    println!("verb_recorded: {} checks", checks.len());
}

/// head_moved_mid_plan: head moves between the plan and the commit (an app saves the file
/// while the verb plans): one more plan on the new head, then E110; the change applies at
/// most once. Plant: `commit-without-recheck`.
#[test]
fn head_moved_mid_plan() {
    let f = fx("moved", |_| {});
    let s = f.open_file("m.idx", DOC, pack());
    let c = f.join(&s, "ann", ParticipantKind::Person);
    let path = f.ws.join("m.idx");
    // the app saves on every plan (a longer name each time), and the save is indexed
    let saves = Rc::new(Cell::new(0usize));
    let hook = |limit: usize| {
        let (s2, p, n) = (s.clone(), path.clone(), saves.clone());
        Box::new(move || {
            if n.get() >= limit {
                return;
            }
            n.set(n.get() + 1);
            let text = DOC.replace("|L3|", &format!("|L3{}|", "x".repeat(n.get())));
            fs::write(&p, text).unwrap();
            s2.file_changed().unwrap();
            index(&s2);
        }) as Box<dyn FnMut()>
    };
    set_hook(Some(hook(usize::MAX)));
    let plans_before = plans();
    let o = call(&s, c, &["part", "set", "@n:2", "name", "Two"]);
    set_hook(None);
    let planned = plans() - plans_before;
    let now = bytes_at(&s, c, s.status().unwrap().version);
    let every = (
        err_id(&o),
        planned,
        String::from_utf8_lossy(&now).contains("|Two|"),
    );
    // head moves once: the second plan lands on the new head, once
    saves.set(0);
    set_hook(Some(hook(1)));
    let o = call(&s, c, &["part", "set", "@n:2", "name", "Two"]);
    set_hook(None);
    let now = after_of(&o)
        .map(|v| String::from_utf8_lossy(&bytes_at(&s, c, v)).into_owned())
        .unwrap_or_default();
    let once = (o.exit, now.matches("|Two|").count(), now.contains("|L3x|"));
    assert_eq!(
        (every, once),
        ((Some("MPC-E110".to_owned()), 2, false), (0, 1, true)),
        "head_moved_mid_plan: head moved on every plan: one more plan, then stale (E110), \
         nothing applied; moved once: it lands on the new head, applied once, the app's save kept"
    );
    println!("head_moved_mid_plan: 2 cases, {} saves", saves.get());
}

/// claims_respected: under `ClaimPolicy::Respect`, an agent's verb touching a node another
/// participant claims refuses E301 (exit 5); a node nobody claims lands; under `Ignore`, it
/// lands. Plant: `claim-unchecked`.
#[test]
fn claims_respected() {
    let f = fx("claims", |_| {});
    let s = f.open("a.idx", DOC, pack());
    let ann = f.join(&s, "ann", ParticipantKind::Person);
    let bot = f.join(&s, "bot", ParticipantKind::Agent);
    s.claim_nodes(ann, &[NodeKey::parse("@n:2").unwrap()], None, None)
        .unwrap();
    let respect = ToolOptions::new().policy(ClaimPolicy::Respect);
    let h = s.status().unwrap().version;
    let o = call_with(&s, bot, &["part", "set", "@n:2", "note", "x"], respect);
    let claimed = (err_id(&o), o.exit, s.status().unwrap().version == h);
    let o = call_with(&s, bot, &["part", "set", "@n:3", "note", "x"], respect);
    let unclaimed = o.exit;
    // a verb reads head's index (the verb's own version is seeded: this runs nothing)
    index(&s);
    let o = call(&s, bot, &["part", "set", "@n:2", "note", "x"]);
    assert_eq!(
        (claimed, unclaimed, o.exit),
        ((Some("MPC-E301".to_owned()), 5, true), 0, 0),
        "claims_respected: under Respect, another's claim on a touched node refuses E301 (exit \
         5, nothing written); an unclaimed node lands; under Ignore it lands"
    );
    println!("claims_respected: 3 cases");
}

/// merge_bound_shown: `status.merge` gives the bound; every verb result (a read, an edit) on a
/// doc over it carries `merge_over_bound`; under it, none; a pack that can't merge has none.
/// Plant: `merge-note-missing`.
#[test]
fn merge_bound_shown() {
    let f = fx("bound", |c| c.blob_merge_max_bytes = 64);
    let s = f.open("a.idx", DOC, pack());
    let c = f.join(&s, "ann", ParticipantKind::Person);
    let mut checks: Vec<(&str, bool)> = Vec::new();
    let m = s.status().unwrap().merge;
    checks.push((
        "status.merge",
        m.map(|m| (m.max_bytes, m.size, m.fits)) == Some((64, DOC.len() as u64, false)),
    ));
    let read = call(&s, c, &["part", "peek", "@n:2"]);
    let data = at(res(&read), &["data"]).to_json();
    checks.push((
        "the info read carries the bound",
        data.contains(r#""fits":false"#),
    ));
    let edit = call(&s, c, &["part", "set", "@n:2", "note", "x"]);
    for (what, o) in [("a read's note", &read), ("an edit's note", &edit)] {
        let notes = at(res(o), &["notes"]).to_json();
        checks.push((what, notes.contains("merge_over_bound")));
    }
    let o = call(&s, c, &["part", "peek", "@n:2", "--if-version", "1"]);
    checks.push(("a read refuses a guard", o.exit == 2));
    // under the bound: no note
    let g = fx("bound-under", |_| {});
    let s = g.open("a.idx", DOC, pack());
    let c = g.join(&s, "ann", ParticipantKind::Person);
    checks.push((
        "fits under it",
        s.status().unwrap().merge.is_some_and(|m| m.fits),
    ));
    let o = call(&s, c, &["part", "peek", "@n:2"]);
    let notes = at(res(&o), &["notes"]).to_json();
    checks.push(("no note under it", !notes.contains("merge_over_bound")));
    // a pack that can't merge: none
    let plain = IxPack {
        merge: false,
        ..IxPack::default()
    };
    let s = g.open("b.idx", DOC, plain);
    checks.push(("none without a merge", s.status().unwrap().merge.is_none()));
    let failed: Vec<&str> = checks
        .iter()
        .filter(|(_, ok)| !ok)
        .map(|(n, _)| *n)
        .collect();
    assert_eq!(
        failed,
        Vec::<&str>::new(),
        "merge_bound_shown: the bound in status and the info read, merge_over_bound on a verb \
         over the bound, none under it"
    );
    println!("merge_bound_shown: {} checks", checks.len());
}

// ---------- the dry-run contract on tier 0 ----------

/// dry_run_matches_real: a dry run's result is the real run's (with `--if-version H`) but for
/// `dry_run` and `version.after`; its change matches the real run's effect computed apart: the
/// bytes outside the ranges, the index diff of the stored versions, the stored digest. Plants:
/// `commits`, `units-from-plan`, `applier-off-by-one`.
#[test]
fn dry_run_matches_real() {
    let f = fx("dry-real", |_| {});
    let s = f.open("a.idx", DOC, pack());
    let c = f.join(&s, "ann", ParticipantKind::Person);
    let h = s.status().unwrap().version;
    let p = call(
        &s,
        c,
        &["part", "set", "@n:2", "note", "hello", "--dry-run"],
    );
    assert_eq!(
        p.exit,
        0,
        "dry_run_matches_real: the dry run runs: {}",
        res(&p).to_json()
    );
    let hs = h.to_string();
    let r = call(
        &s,
        c,
        &["part", "set", "@n:2", "note", "hello", "--if-version", &hs],
    );
    assert_eq!(
        r.exit,
        0,
        "dry_run_matches_real: the real run with --if-version H lands (a dry run commits \
         nothing): {}",
        res(&r).to_json()
    );
    let (pv, rv) = (res(&p), res(&r));
    assert_eq!(pv.get("dry_run"), Some(&Value::Bool(true)));
    assert_eq!(rv.get("dry_run"), Some(&Value::Bool(false)));
    assert_eq!(
        at(pv, &["version", "after"]),
        &Value::Null,
        "dry_run_matches_real: no version"
    );
    for k in [
        "exit",
        "data",
        "error",
        "conflicts",
        "notes",
        "warnings",
        "changed",
    ] {
        assert_eq!(
            pv.get(k),
            rv.get(k),
            "dry_run_matches_real: {k} is the real run's"
        );
    }
    let after = after_of(&r).unwrap();
    let input = bytes_at(&s, c, h);
    let stored = bytes_at(&s, c, after);
    let line_at = DOC.find(LINE2).unwrap();
    only_inside(
        &input,
        &stored,
        line_at,
        line_at + LINE2.len(),
        "dry_run_matches_real",
    );
    let b = at(pv, &["changed", "bytes"]);
    assert_eq!(
        b.get("after_digest").and_then(Value::as_str),
        Some(sha(&stored).as_str()),
        "dry_run_matches_real: the digest is the stored bytes'"
    );
    assert_eq!(
        b.get("size_after").and_then(Value::as_u64),
        Some(stored.len() as u64)
    );
    assert_eq!(
        b.get("size_before").and_then(Value::as_u64),
        Some(input.len() as u64)
    );
    index(&s);
    assert_eq!(
        units(pv),
        diff_units(&s, c, h, after),
        "dry_run_matches_real: the changed units are the index diff's"
    );
    println!(
        "dry_run_matches_real: {} units, {} bytes",
        units(pv).len(),
        stored.len()
    );
}

/// dry_run_leaves_no_trace: after a dry run the version, the log, the blob versions, the file
/// (bytes and stat), the lease, the rate bucket, presence, claims, events, the index and the
/// blob store's open puts are as they were. Plants: `commits`, `takes-lease`,
/// A file's size, inode and mtime (seconds, nanoseconds) as a stat shows them: any write moves
/// one. Off Unix the stable library has no file index, so the identity is 0 there and the size
/// and the mtime (from `modified`) show the write.
fn file_stat(m: &fs::Metadata) -> (u64, u64, i64, i64) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        (m.len(), m.ino(), m.mtime(), m.mtime_nsec())
    }
    #[cfg(not(unix))]
    {
        let t = m
            .modified()
            .unwrap()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap();
        (m.len(), 0, t.as_secs() as i64, i64::from(t.subsec_nanos()))
    }
}

/// `charges-rate`, `moves-presence`, `stores-index`, `leaves-put`, `writes-back`.
#[test]
fn dry_run_leaves_no_trace() {
    // one edit token, never refilled within the test's millisecond
    let f = fx("dry-trace", |c| {
        c.edit_burst = 1;
        c.edit_rate_per_s = 1;
    });
    let s = f.open_file("t.idx", DOC, pack());
    let c = f.join(&s, "ann", ParticipantKind::Agent);
    let path = f.ws.join("t.idx");
    let stat = |p: &PathBuf| file_stat(&fs::metadata(p).unwrap());
    let me = |s: &BlobSession| {
        s.roster(c)
            .unwrap()
            .into_iter()
            .find(|e| e.participant.pid == "ann")
            .map(|e| (e.last_edit_ms, e.holds_lease))
            .unwrap()
    };
    let version = s.status().unwrap().version;
    let (log, vers) = (s.log(c).unwrap().len(), s.versions(c).unwrap().len());
    let (bytes, st) = (fs::read(&path).unwrap(), stat(&path));
    let (lease, presence, claims) = (s.lease().unwrap(), me(&s), s.claims(c).unwrap().len());
    let (events, index_now, puts) = (
        f.events(),
        s.index_status(None).unwrap(),
        f.blobs.waiting_puts(),
    );
    let p = call(
        &s,
        c,
        &["part", "set", "@n:2", "note", "hello", "--dry-run"],
    );
    let seen: Vec<AuditEvent> = f.host.events.lock().unwrap()[events..].to_vec();
    assert_eq!(
        p.exit,
        0,
        "dry_run_leaves_no_trace: the dry run runs: {}",
        res(&p).to_json()
    );
    assert_eq!(
        s.status().unwrap().version,
        version,
        "dry_run_leaves_no_trace: the version is unchanged (a dry run commits nothing)"
    );
    assert_eq!(
        p.version_made(),
        None,
        "dry_run_leaves_no_trace: it tells no version (a dry run commits nothing)"
    );
    assert_eq!(
        s.log(c).unwrap().len(),
        log,
        "dry_run_leaves_no_trace: the log (a dry run commits nothing)"
    );
    assert_eq!(
        s.versions(c).unwrap().len(),
        vers,
        "dry_run_leaves_no_trace: the versions (a dry run commits nothing)"
    );
    assert_eq!(
        s.lease().unwrap(),
        lease,
        "dry_run_leaves_no_trace: a dry run takes no lease"
    );
    assert_eq!(
        me(&s),
        presence,
        "dry_run_leaves_no_trace: a dry run moves no presence"
    );
    assert_eq!(
        s.claims(c).unwrap().len(),
        claims,
        "dry_run_leaves_no_trace: claims"
    );
    assert!(
        seen.is_empty(),
        "dry_run_leaves_no_trace: a dry run emits no event: {seen:?}"
    );
    assert_eq!(
        s.index_status(None).unwrap(),
        index_now,
        "dry_run_leaves_no_trace: the index"
    );
    assert_eq!(
        f.blobs.waiting_puts(),
        puts,
        "dry_run_leaves_no_trace: a dry run leaves no open put"
    );
    assert_eq!(
        (fs::read(&path).unwrap(), stat(&path)),
        (bytes, st),
        "dry_run_leaves_no_trace: a dry run leaves the file as it was"
    );
    // charged as a read: the one edit token is still there for the real run
    let r = call(&s, c, &["part", "set", "@n:2", "note", "hello"]);
    assert_eq!(
        r.exit,
        0,
        "dry_run_leaves_no_trace: a dry run is charged as a read (the real run lands): {}",
        res(&r).to_json()
    );
    println!(
        "dry_run_leaves_no_trace: 11 checks, {} events before",
        events
    );
}

/// What a refusal fixture does before its calls.
type Setup = Box<dyn Fn(&Fx, &BlobSession, ConnId)>;

/// A refusal fixture: its name, the pack, the config, the setup, the call and its options.
type Fixture = (
    &'static str,
    IxPack,
    fn(&mut Config),
    Setup,
    Vec<&'static str>,
    ToolOptions,
);

/// dry_run_refuses_alike: for each refusal fixture, the dry run's error is the real run's
/// (id, exit, `next_step`, `conflicts`). Plant: `skips-guards`.
#[test]
fn dry_run_refuses_alike() {
    let none = || -> Setup { Box::new(|_, _, _| {}) };
    let fixtures: Vec<Fixture> = vec![
        (
            "E701 another's lease",
            pack(),
            |_| {},
            Box::new(|f, s, _| {
                let b = f.join(s, "bob", ParticipantKind::Person);
                s.acquire_lease(b, None).unwrap();
            }),
            vec!["part", "set", "@n:2", "note", "x"],
            ToolOptions::new(),
        ),
        (
            "E110",
            pack(),
            |_| {},
            none(),
            vec!["part", "set", "@n:2", "note", "x", "--if-version", "99"],
            ToolOptions::new(),
        ),
        (
            "E718",
            pack(),
            |_| {},
            none(),
            vec!["part", "guard", "@n:2", "note", "x"],
            ToolOptions::new(),
        ),
        (
            "E301 under Respect",
            pack(),
            |_| {},
            Box::new(|f, s, _| {
                let b = f.join(s, "bob", ParticipantKind::Person);
                s.claim_nodes(b, &[NodeKey::parse("@n:2").unwrap()], None, None)
                    .unwrap();
            }),
            vec!["part", "set", "@n:2", "note", "x"],
            ToolOptions::new().policy(ClaimPolicy::Respect),
        ),
        (
            "E725",
            pack(),
            |_| {},
            none(),
            vec!["part", "bad", "outside"],
            ToolOptions::new(),
        ),
        (
            "E726",
            pack(),
            |_| {},
            none(),
            vec!["part", "bad", "stray", "@n:2", "@n:3"],
            ToolOptions::new(),
        ),
        (
            "E727",
            pack(),
            |_| {},
            none(),
            vec!["part", "bad", "garble"],
            ToolOptions::new(),
        ),
        (
            "E728",
            pack(),
            |c| c.blob_verb_max_bytes = 16,
            none(),
            vec!["part", "add", "@n:9", "line", "L9"],
            ToolOptions::new(),
        ),
        (
            "E729",
            pack(),
            |_| {},
            none(),
            vec!["part", "set", "@n:2", "note", "x", "--expect", "sha256:00"],
            ToolOptions::new(),
        ),
        (
            "E715",
            IxPack {
                refuse_agents: true,
                ..pack()
            },
            |_| {},
            none(),
            vec!["part", "set", "@n:2", "note", "x"],
            ToolOptions::new(),
        ),
        (
            "the pack's refusal",
            pack(),
            |_| {},
            none(),
            vec!["part", "bad", "refuse", "@n:2"],
            ToolOptions::new(),
        ),
    ];
    let mut refused = 0;
    let mut differ = Vec::new();
    for (name, pk, tweak, setup, a, opts) in fixtures {
        let f = fx("dry-alike", tweak);
        let s = f.open("a.idx", DOC, pk);
        let c = f.join(&s, "bot", ParticipantKind::Agent);
        setup(&f, &s, c);
        let mut dry = a.clone();
        dry.push("--dry-run");
        let p = call_with(&s, c, &dry, opts);
        let r = call_with(&s, c, &a, opts);
        for k in ["error", "exit", "conflicts"] {
            if res(&p).get(k) != res(&r).get(k) {
                differ.push(format!("{name} ({k})"));
            }
        }
        if err_id(&r).is_some() {
            refused += 1;
        }
    }
    assert!(
        refused >= 1,
        "dry_run_refuses_alike: no fixture refused: the row is vacuous"
    );
    assert_eq!(
        differ,
        Vec::<String>::new(),
        "dry_run_refuses_alike: the dry run refuses as the real run does"
    );
    println!("dry_run_refuses_alike: {refused} fixtures refused alike");
}

/// dry_run_pack_is_pure: two identical dry runs, then the real run, agree. Plants:
/// `pack-impure`, `commits`.
#[test]
fn dry_run_pack_is_pure() {
    let f = fx("dry-pure", |_| {});
    let s = f.open("a.idx", DOC, pack());
    let c = f.join(&s, "ann", ParticipantKind::Person);
    let h = s.status().unwrap().version.to_string();
    let a = ["part", "set", "@n:2", "text", "hello"];
    let dry: Vec<&str> = a.iter().copied().chain(["--dry-run"]).collect();
    let p1 = call(&s, c, &dry);
    let p2 = call(&s, c, &dry);
    assert_eq!(
        p1.exit,
        0,
        "dry_run_pack_is_pure: the dry run runs: {}",
        res(&p1).to_json()
    );
    let real: Vec<&str> = a.iter().copied().chain(["--if-version", &h]).collect();
    let r = call(&s, c, &real);
    let agree: Vec<bool> = ["exit", "data", "changed"]
        .iter()
        .map(|k| res(&p1).get(k) == res(&r).get(k))
        .collect();
    assert_eq!(
        (res(&p1) == res(&p2), agree),
        (true, vec![true; 3]),
        "dry_run_pack_is_pure: two identical dry runs, then the real run, agree (the pack is \
         pure; a dry run commits nothing)"
    );
    println!("dry_run_pack_is_pure: 3 runs agree");
}

/// `--expect DIGEST`: the real run with the digest its dry run showed lands, and stores those
/// bytes (the refusal on other bytes is a fixture of `dry_run_refuses_alike`). Plant:
/// `commits`.
#[test]
fn expect_takes_the_previewed_digest() {
    let f = fx("expect", |_| {});
    let s = f.open("a.idx", DOC, pack());
    let c = f.join(&s, "ann", ParticipantKind::Person);
    let p = call(&s, c, &["part", "add", "@n:4", "line", "L4", "--dry-run"]);
    let d = at(res(&p), &["changed", "bytes", "after_digest"])
        .as_str()
        .unwrap()
        .to_owned();
    let r = call(
        &s,
        c,
        &["part", "add", "@n:4", "line", "L4", "--expect", &d],
    );
    let stored = after_of(&r).map(|v| sha(&bytes_at(&s, c, v)));
    let added = units(res(&r)).contains(&("@n:4".to_owned(), None));
    assert_eq!(
        (r.exit, stored, added),
        (0, Some(d), true),
        "expect: the real run with the previewed digest lands, stores those bytes and adds the \
         node (a dry run commits nothing): {}",
        res(&r).to_json()
    );
    println!("expect: 1 digest");
}

/// The kinds of the events the host heard since `from` (each event's variant name).
fn kinds_since(f: &Fx, from: usize) -> Vec<String> {
    f.host.events.lock().unwrap()[from..]
        .iter()
        .map(|e| {
            format!("{e:?}")
                .split(|c: char| !c.is_ascii_alphanumeric())
                .next()
                .unwrap_or("")
                .to_owned()
        })
        .collect()
}

/// verb_version_event: a verb that makes a version tells it as a whole-file write does. A
/// tier-0 doc has no kit event of its own for a new version: a host tells its clients from the
/// call's answer (`BlobWriteResult::{changed, version}` for a write, `ToolOutput::version_made`
/// for a verb). Here a verb's `version_made` is the version a write of the same bytes reports
/// on a twin doc, and the kit's events for the two calls (the index's aside: a verb's version is
/// indexed from its output) are the same kinds, in order (a dry run tells none:
/// `dry_run_leaves_no_trace`). Plant: `version-made-hidden`.
#[test]
fn verb_version_event() {
    let f = fx("version", |_| {});
    let s = f.open("a.idx", DOC, pack());
    let twin = f.open("b.idx", DOC, pack());
    let c = f.join(&s, "ann", ParticipantKind::Person);
    let d = f.join(&twin, "ann", ParticipantKind::Person);
    let a = ["part", "set", "@n:2", "name", "Two"];
    let from = f.events();
    let o = s.run_tool(c, &argv(&a), &ToolOptions::new()).unwrap();
    // the index events differ by design: the verb's version is indexed from its output
    // (IndexReady), and a write of the same bytes then finds that row (no IndexWanted)
    let not_index = |mut k: Vec<String>| {
        k.retain(|k| !k.starts_with("Index"));
        k
    };
    let verb = (o.version_made(), not_index(kinds_since(&f, from)));
    let bytes = bytes_at(&s, c, s.status().unwrap().version);
    let from = f.events();
    let w = twin
        .write_bytes(d, &bytes, twin.status().unwrap().version)
        .unwrap();
    let write = (
        w.changed.then_some(w.version),
        not_index(kinds_since(&f, from)),
    );
    assert!(
        write.0.is_some(),
        "verb_version_event: the write made a version"
    );
    assert_eq!(
        verb, write,
        "verb_version_event: a verb's version is told as a write's (the same version, the same \
         events)"
    );
    println!("verb_version_event: {:?}", write.1);
}

/// Two layers, each with a line under it.
const DOC_VIEW: &str = "IDX\n#attr a=0123456789\n@n:1|layer|L1|-|1|-|-|-\n#attr b=0123456789\n\
                        @n:2|line|A|0|1|-|-|-\n#attr c=0123456789\n@n:4|layer|L2|-|1|-|-|-\n\
                        #attr d=0123456789\n@n:5|line|B|2|1|-|-|-\n#attr e=0123456789\n";

/// view_on_blob_doc: a verb's result says where its change is (typed reads' one shape): the
/// changed index nodes in the diff's order as units, their containers (here `layer` nodes) with
/// the last touched last, and the primary address, the container of the **last** changed node;
/// cells, lines and time null. A dry run's view is the real run's; a read has none. Plants:
/// `view-first-node`, `commits`.
#[test]
fn view_on_blob_doc() {
    let f = fx("view", |_| {});
    let s = f.open(
        "a.idx",
        DOC_VIEW,
        IxPack {
            view: true,
            ..pack()
        },
    );
    let c = f.join(&s, "bot", ParticipantKind::Agent);
    let h = s.status().unwrap().version.to_string();
    let view = |o: &ToolOutput| at(res(o), &["view"]).to_json();
    let read = call(&s, c, &["part", "peek", "@n:2"]);
    let a = ["part", "both", "@n:2", "@n:5", "x"];
    let dry: Vec<&str> = a.iter().copied().chain(["--dry-run"]).collect();
    let p = call(&s, c, &dry);
    let real: Vec<&str> = a.iter().copied().chain(["--if-version", &h]).collect();
    let r = call(&s, c, &real);
    let want = r#"{"address":"@n:4","containers":["@n:1","@n:4"],"units":[{"address":"@n:2","live":true},{"address":"@n:5","live":true}],"units_more":0,"cells":null,"lines":null,"time":null}"#;
    assert_eq!(
        (r.exit, view(&r), view(&p), view(&read)),
        (0, want.to_owned(), want.to_owned(), "null".to_owned()),
        "view_on_blob_doc: the view is the last changed node's place, with every changed node; \
         a dry run's is the real run's (a dry run commits nothing); a read has none"
    );
    println!("view_on_blob_doc: 2 units, 2 containers");
}

/// Three nodes and one with no key of its own (the kit mints one).
const DOC_MINTED: &str = "IDX\n#attr a=0123456789\n@n:1|layer|Walls|-|1|-|-|-\n\
                          #attr b=0123456789\n@n:2|line|L2|0|1|-|-|-\n-|line|Anon|0|1|-|-|-\n\
                          #attr c=0123456789\n";

/// seeded_index_is_the_jobs: the version a verb made is indexed at once, from the output its
/// check read, and the stored row and minted keys are byte for byte what the host's index job
/// records for that version (the job's reader on the stored bytes, its own row, keys and
/// limits). Plants: `seed-without-carry`, `seed-skipped`.
#[test]
fn seeded_index_is_the_jobs() {
    let f = fx("seed", |_| {});
    let s = f.open("a.idx", DOC_MINTED, pack());
    let c = f.join(&s, "ann", ParticipantKind::Person);
    let o = call(&s, c, &["part", "set", "@n:2", "name", "Two"]);
    assert_eq!(
        o.exit,
        0,
        "seeded_index_is_the_jobs: lands: {}",
        res(&o).to_json()
    );
    let v = after_of(&o).unwrap();
    let ((row, keys), (job_row, job_keys)) = s.index_rows_for_tests(v).unwrap();
    assert!(
        job_keys.is_some(),
        "seeded_index_is_the_jobs: the job mints keys here (the check isn't vacuous)"
    );
    assert_eq!(
        (row, keys),
        (Some(job_row), job_keys),
        "seeded_index_is_the_jobs: the seeded index is the job's (its row and minted keys)"
    );
    println!("seeded_index_is_the_jobs: version {v}");
}

/// next_verb_needs_no_job: an agent's second verb runs on the version its first made with no
/// index job run between them (its index was seeded), and the host's job finds nothing to do.
/// Plant: `seed-skipped`.
#[test]
fn next_verb_needs_no_job() {
    let f = fx("seed-next", |_| {});
    let s = f.open("a.idx", DOC, pack());
    let c = f.join(&s, "bot", ParticipantKind::Agent);
    let first = call(&s, c, &["part", "set", "@n:2", "note", "one"]);
    let second = call(&s, c, &["part", "set", "@n:3", "note", "two"]);
    let no_job = s.index_job(None).unwrap().is_none();
    assert_eq!(
        (first.exit, err_id(&second), second.exit, no_job),
        (0, None, 0, true),
        "next_verb_needs_no_job: the seeded index lets the next verb run at once: {}",
        res(&second).to_json()
    );
    println!("next_verb_needs_no_job: 2 verbs, no job");
}

/// The `blob_verbs` rows of the store at `path`, read raw: those of deleted docs, then those of
/// live ones.
/// Row keys of a per-doc table: `(doc, version)`.
type RowKeys = Vec<(u64, u64)>;

fn raw_blob_verbs(path: &std::path::Path) -> (RowKeys, RowKeys) {
    use redb::{Database, TableDefinition};
    const DOCS: TableDefinition<u64, &[u8]> = TableDefinition::new("docs");
    const VERBS: TableDefinition<(u64, u64), &[u8]> = TableDefinition::new("blob_verbs");
    let d = Database::open(path).unwrap();
    let r = d.begin_read().unwrap();
    let docs = r.open_table(DOCS).unwrap();
    let verbs = match r.open_table(VERBS) {
        Ok(t) => t,
        Err(redb::TableError::TableDoesNotExist(_)) => return (Vec::new(), Vec::new()),
        Err(e) => panic!("{e}"),
    };
    let (mut gone, mut live) = (Vec::new(), Vec::new());
    for kv in redb::ReadableTable::iter(&verbs).unwrap() {
        let (k, _) = kv.unwrap();
        if docs.get(k.value().0).unwrap().is_some() {
            live.push(k.value());
        } else {
            gone.push(k.value());
        }
    }
    (gone, live)
}

/// Every `blob_verbs` row of the store at `path`, its key and its bytes, with whether its doc is
/// still in the store (the store closed: the library's own read).
fn raw_blob_verb_rows(path: &std::path::Path) -> Vec<((u64, u64), Vec<u8>, bool)> {
    use redb::{Database, TableDefinition};
    const DOCS: TableDefinition<u64, &[u8]> = TableDefinition::new("docs");
    const VERBS: TableDefinition<(u64, u64), &[u8]> = TableDefinition::new("blob_verbs");
    let d = Database::open(path).unwrap();
    let r = d.begin_read().unwrap();
    let docs = r.open_table(DOCS).unwrap();
    let verbs = match r.open_table(VERBS) {
        Ok(t) => t,
        Err(redb::TableError::TableDoesNotExist(_)) => return Vec::new(),
        Err(e) => panic!("{e}"),
    };
    redb::ReadableTable::iter(&verbs)
        .unwrap()
        .map(|kv| {
            let (k, v) = kv.unwrap();
            let live = docs.get(k.value().0).unwrap().is_some();
            (k.value(), v.value().to_vec(), live)
        })
        .collect()
}

/// The rows the producer wrote, as `n1_verbs_producer` saved them beside the store.
const N1_VERBS_ROWS: &str = "n1-blob-verbs.rows";

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// This build's store in `K2MB_N1_OUT` (docs.redb, blobs/), as the N−1 halves use it.
fn n1_store() -> (PathBuf, Arc<DocStore>, SessionManager) {
    let dir = PathBuf::from(std::env::var("K2MB_N1_OUT").expect("K2MB_N1_OUT"));
    fs::create_dir_all(&dir).unwrap();
    let host = Arc::new(TestHost {
        now: AtomicU64::new(1_793_000_000_000),
        rights: Mutex::new(HashMap::new()),
        events: Mutex::new(Vec::new()),
    });
    host.rights
        .lock()
        .unwrap()
        .insert("ann".into(), Rights::full().with_owner(true));
    let store = Arc::new(DocStore::open(dir.join("docs.redb")).unwrap());
    let h = host.clone();
    let blobs = Arc::new(
        BlobStore::open(
            store.clone(),
            dir.join("blobs"),
            BlobConfig::default(),
            Arc::new(move || h.now_ms()),
        )
        .unwrap(),
    );
    let mgr = SessionManager::new(store.clone(), host, Config::default()).with_blob_store(blobs);
    (dir, store, mgr)
}

/// tools/n1 `node-verbs`: writes the store the previous release's consumer reads: two blob docs
/// (`keep.idx`, `gone.idx`), each with a version a verb made (a `blob_verbs` row).
#[test]
#[ignore = "tools/n1/n1.sh: writes the store for the previous release's consumer"]
fn n1_verbs_producer() {
    let (_, _, mgr) = n1_store();
    for name in ["keep.idx", "gone.idx"] {
        let s = mgr
            .open_blob(
                Arc::new(pack()),
                &key(name),
                Some(&mut &b"IDX\n@n:1|k|a|-|1|-|-\n"[..]),
            )
            .unwrap();
        index(&s);
        let c = s
            .join(
                Participant::new("ann", "ann", "#123456", ParticipantKind::Person, "cli"),
                Stay::Held,
            )
            .unwrap()
            .conn;
        let o = call(&s, c, &["part", "set", "@n:1", "note", "x"]);
        assert_eq!(o.exit, 0, "{name}: the verb lands: {}", res(&o).to_json());
    }
    mgr.release().unwrap();
    drop(mgr);
    // the rows as written, key and bytes, for the newer build's check after the older one ran
    let dir = PathBuf::from(std::env::var("K2MB_N1_OUT").expect("K2MB_N1_OUT"));
    let rows = raw_blob_verb_rows(&dir.join("docs.redb"));
    assert_eq!(rows.len(), 2, "n1_verbs_producer: one verb row a doc");
    let text: String = rows
        .iter()
        .map(|((d, v), b, _)| format!("{d} {v} {}\n", hex(b)))
        .collect();
    fs::write(dir.join(N1_VERBS_ROWS), text).unwrap();
    println!("N-1 VERBS (producer) OK");
}

/// tools/n1 `node-verbs`, after the previous release read, wrote, was refused a rewrite and
/// deleted `gone.idx`: this build's open sweeps the deleted doc's verb rows, `keep.idx`'s verb
/// reads back (the previous release's version beside it, with none), and the store rewrites.
#[test]
#[ignore = "tools/n1/n1.sh: reads the store the previous release's consumer left"]
fn n1_verbs_after() {
    let dir = PathBuf::from(std::env::var("K2MB_N1_OUT").expect("K2MB_N1_OUT"));
    let path = dir.join("docs.redb");
    // what the previous release did with its rewrite, and the rows the producer wrote
    let outcome = fs::read_to_string(dir.join("n1-rewrite.txt")).expect("the consumer's outcome");
    let written: Vec<String> = fs::read_to_string(dir.join(N1_VERBS_ROWS))
        .expect("the producer's rows")
        .lines()
        .map(str::to_owned)
        .collect();
    // every row of a doc still in the store, byte for byte as the producer wrote it
    let live_rows = |path: &std::path::Path| -> Vec<String> {
        raw_blob_verb_rows(path)
            .into_iter()
            .filter(|(_, _, live)| *live)
            .map(|((d, v), b, _)| format!("{d} {v} {}", hex(&b)))
            .collect()
    };
    let kept_before = live_rows(&path);
    let (gone_before, live_before) = raw_blob_verbs(&path);
    // this build's open sweeps what a delete by the previous release left
    let (_, store, mgr) = n1_store();
    mgr.release().unwrap();
    drop((store, mgr));
    let (gone_after, live_after) = raw_blob_verbs(&path);
    let (_, store, mgr) = n1_store();
    let s = mgr
        .open_blob(Arc::new(pack()), &key("keep.idx"), None)
        .unwrap();
    let c = s
        .join(
            Participant::new("ann", "ann", "#123456", ParticipantKind::Person, "cli"),
            Stay::Held,
        )
        .unwrap()
        .conn;
    let verbs: Vec<Option<String>> = s
        .versions(c)
        .unwrap()
        .into_iter()
        .map(|(_, v)| v.verb)
        .collect();
    mgr.release().unwrap();
    drop((s, mgr));
    let rewrote = store.check_rewritable().is_ok() && store.rewrite_file().is_ok();
    drop(store);
    let kept_after = live_rows(&path);
    // the live doc's row as the producer wrote it: the previous release's read, write, rewrite
    // (when it knows the table) and delete, and this build's open and rewrite, change no byte
    let written_live: Vec<String> = written
        .iter()
        .filter(|l| kept_before.contains(l) || kept_after.contains(l))
        .cloned()
        .collect();
    assert_eq!(
        (kept_before.len(), &kept_before, &kept_after),
        (1, &written_live, &written_live),
        "n1_verbs_after: keep.idx's blob_verbs row byte for byte as written, after the previous \
         release ({outcome}) and after this build's rewrite"
    );
    // a release without the table leaves the deleted doc's row to this build's open; one that
    // knows it erases the row with the doc
    let gone_left = match outcome.as_str() {
        "refused" => 1,
        "rewritten" => 0,
        other => panic!("n1_verbs_after: the consumer's outcome {other:?}"),
    };
    assert_eq!(
        (
            gone_before.len(),
            live_before.len(),
            gone_after.len(),
            live_after.len(),
            verbs,
            rewrote
        ),
        (
            gone_left,
            1,
            0,
            1,
            vec![None, Some("part set".to_owned()), None],
            true
        ),
        "n1_verbs_after: the deleted doc's verb row gone (swept at this build's open, or erased \
         by the delete of a release that knows the table), keep.idx's verb read back, the store \
         rewritten"
    );
    println!(
        "N-1 VERBS (this build) OK (the previous release: {outcome}; rows byte for byte: {})",
        kept_before.len()
    );
}

// ---------- a paged read's next call ----------

/// `[--limit N] [--after KEY]`: the doc's node keys (`@n:N`), one a line, at most N (default 1)
/// past KEY; with more left, the next page's call ([`BlobVerbOut::next_page`]): the same
/// arguments, `--after` the last key shown. No paging line of its own: that is the host's.
fn part_page(
    _: &BlobVerbCtx<'_>,
    src: &mut dyn Read,
    args: &[String],
) -> Result<BlobVerbOut, BlobVerbRefused> {
    let mut limit = 1usize;
    let mut after: Option<String> = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match (a.as_str(), it.next()) {
            ("--limit", Some(n)) => {
                limit = n.parse().map_err(|_| BlobVerbRefused::usage("--limit N"))?
            }
            ("--after", Some(k)) => after = Some(k.clone()),
            _ => return Err(BlobVerbRefused::usage("[--limit N] [--after KEY]")),
        }
    }
    let mut text = String::new();
    src.read_to_string(&mut text)
        .map_err(|_| BlobVerbRefused::usage("the version can't be read"))?;
    let keys: Vec<&str> = text
        .lines()
        .filter(|l| l.starts_with("@n:"))
        .filter_map(|l| l.split('|').next())
        .collect();
    let start = match &after {
        Some(k) => keys.iter().position(|x| x == k).map_or(0, |i| i + 1),
        None => 0,
    };
    let page: Vec<&str> = keys.iter().skip(start).take(limit).copied().collect();
    let out: String = page.iter().map(|k| format!("{k}\n")).collect();
    let o = BlobVerbOut::read(out);
    Ok(match page.last() {
        Some(last) if start + page.len() < keys.len() => o.next_page(vec![
            "--limit".into(),
            limit.to_string(),
            "--after".into(),
            (*last).to_owned(),
        ]),
        _ => o,
    })
}

/// A read that doesn't page: how many node lines the doc has.
fn part_count(
    _: &BlobVerbCtx<'_>,
    src: &mut dyn Read,
    _: &[String],
) -> Result<BlobVerbOut, BlobVerbRefused> {
    let mut text = String::new();
    src.read_to_string(&mut text)
        .map_err(|_| BlobVerbRefused::usage("the version can't be read"))?;
    let n = text.lines().filter(|l| l.starts_with("@n:")).count();
    Ok(BlobVerbOut::read(format!("{n}\n")))
}

const R: &[PersonAction] = &[PersonAction::ReadAll];

/// next_page_on_blob_doc: a paged read on a blob doc hands the host its next call
/// (`ToolOutput::next_call`), in text and as data (the result's `page.next`, the same call):
/// the verb and the arguments that read the next page, its stdout the verb's own. No next call
/// on the last page, nor for a read that doesn't page. Plant: `next-page-dropped`.
#[test]
fn next_page_on_blob_doc() {
    let f = fx("next-page", |_| {});
    let page_verbs = verbs![
        BlobVerb::read(
            "part page",
            "[--limit N] [--after KEY]",
            R,
            VerbInput::Whole,
            part_page
        ),
        BlobVerb::read("part count", "", R, VerbInput::Whole, part_count),
    ];
    let s = f.open(
        "p.idx",
        DOC,
        IxPack {
            verbs: page_verbs,
            ..pack()
        },
    );
    let c = f.join(&s, "bot", ParticipantKind::Agent);
    // each call in text and with the result asked for
    let both = |a: &[&str]| {
        let t = s.run_tool(c, &argv(a), &ToolOptions::new()).unwrap();
        (t, call(&s, c, a))
    };
    let next = |o: &ToolOutput| o.next_call().map(|n| n.argv());
    let page = |o: &ToolOutput| at(res(o), &["page"]).to_json();
    let out = |o: &ToolOutput| String::from_utf8_lossy(&o.stdout).into_owned();
    let (t, j) = both(&["part", "page", "--limit", "2"]);
    assert_eq!(
        (t.exit, out(&t), t.result().is_none()),
        (0, "@n:1\n@n:2\n".to_owned(), true),
        "next_page_on_blob_doc: the read's own lines, in text"
    );
    let want = Some(argv(&["part", "page", "--limit", "2", "--after", "@n:2"]));
    let data = r#"{"next":{"verb":"part page","args":["--limit","2","--after","@n:2"]}}"#;
    assert_eq!(
        (next(&t), next(&j), page(&j)),
        (want.clone(), want, data.to_owned()),
        "next_page_on_blob_doc: the next call, in text and as data"
    );
    // the last page, and a read that doesn't page
    let (tl, jl) = both(&["part", "page", "--limit", "2", "--after", "@n:2"]);
    let (tc, jc) = both(&["part", "count"]);
    let none: (Option<Vec<String>>, Option<Vec<String>>, String) = (None, None, "null".to_owned());
    assert_eq!(
        (
            (out(&tl), out(&tc)),
            (next(&tl), next(&jl), page(&jl)),
            (next(&tc), next(&jc), page(&jc))
        ),
        (("@n:3\n".to_owned(), "3\n".to_owned()), none.clone(), none),
        "next_page_on_blob_doc: no next call without a next page"
    );
    println!("next_page_on_blob_doc: 3 calls, each in text and as data");
}

// ---------- who runs a verb, and when ----------

/// The plan that sets line `key`'s note (its eighth field) to `note`.
fn note_plan(src: &mut dyn Read, key: &str, note: &str) -> Result<BlobPlan, BlobVerbRefused> {
    let mut text = String::new();
    src.read_to_string(&mut text)
        .map_err(|_| BlobVerbRefused::usage("the version can't be read"))?;
    let mut at = 0u64;
    for line in text.split_inclusive('\n') {
        let l = line.trim_end_matches('\n');
        if l.split('|').next() == Some(key) {
            let mut f: Vec<&str> = l.split('|').take(7).collect();
            f.push(note);
            return Ok(BlobPlan::new().span(at, l.len() as u64, f.join("|").into_bytes()));
        }
        at += line.len() as u64;
    }
    Err(BlobVerbRefused::usage(format!("{key}: no such part")))
}

/// The key a test verb's first argument names.
fn key_arg(args: &[String]) -> Result<&str, BlobVerbRefused> {
    args.first()
        .map(String::as_str)
        .ok_or_else(|| BlobVerbRefused::usage("missing KEY"))
}

/// Who the context says runs the verb, and when: `pid/name/kind/via/on-behalf-of@ms`.
fn signature(ctx: &BlobVerbCtx<'_>) -> String {
    let p = ctx.participant();
    format!(
        "{}/{}/{:?}/{}/{}@{}",
        p.pid,
        p.name,
        p.kind,
        p.via,
        p.on_behalf_of.as_deref().unwrap_or("-"),
        ctx.now_ms()
    )
}

/// `KEY`: the line's note set to the caller and the time, as an annotation's author and date
/// would be. Nothing in its arguments says either.
fn part_sign(
    ctx: &BlobVerbCtx<'_>,
    src: &mut dyn Read,
    args: &[String],
) -> Result<BlobVerbOut, BlobVerbRefused> {
    run_hook();
    let key = key_arg(args)?;
    let plan = note_plan(src, key, &signature(ctx))?;
    Ok(BlobVerbOut::edit(plan, format!("signed {key}\n")).touching(key))
}

/// The caller and the time (a read).
fn part_who(
    ctx: &BlobVerbCtx<'_>,
    _: &mut dyn Read,
    _: &[String],
) -> Result<BlobVerbOut, BlobVerbRefused> {
    Ok(BlobVerbOut::read(format!("{}\n", signature(ctx))))
}

/// verb_knows_its_caller: a verb's context says who runs it, the participant the host stamped on
/// the connection (kind, surface and the person an agent acts for included), and the time of the
/// call by the host's clock: in a read, an edit, a batch's every call, and, with the same time, a
/// second plan on a moved head. Two callers of one verb with the same arguments write their own
/// names. Plant: `caller-not-given`.
#[test]
fn verb_knows_its_caller() {
    let f = fx("caller", |_| {});
    let verbs = verbs![
        BlobVerb::edit(
            "part sign",
            "KEY",
            E,
            VerbMerge::Pack,
            VerbInput::Whole,
            part_sign
        )
        .with_word("signed"),
        BlobVerb::read("part who", "", R, VerbInput::Stream, part_who),
    ];
    let s = f.open_file("who.idx", DOC, IxPack { verbs, ..pack() });
    let ann = f.join(&s, "ann", ParticipantKind::Person);
    f.host
        .rights
        .lock()
        .unwrap()
        .insert("bot".into(), Rights::full().with_owner(true));
    let bot = s
        .join(
            Participant::new("bot", "Robo", "#123456", ParticipantKind::Agent, "app")
                .on_behalf_of("ann"),
            Stay::Held,
        )
        .unwrap()
        .conn;
    let head = |c: ConnId| String::from_utf8(bytes_at(&s, c, s.status().unwrap().version)).unwrap();
    let note = |text: &str, key: &str| {
        text.lines()
            .find(|l| l.split('|').next() == Some(key))
            .and_then(|l| l.split('|').nth(7))
            .unwrap_or("no such line")
            .to_owned()
    };
    let set_now = |ms: u64| f.host.now.store(ms, Ordering::SeqCst);
    // a read, in text
    set_now(2_000_000);
    let read = match s.run_tool(bot, &argv(&["part", "who"]), &ToolOptions::new()) {
        Ok(o) => String::from_utf8_lossy(&o.stdout).into_owned(),
        Err(e) => format!("refused {}", e.report().id()),
    };
    // the same call by two callers
    // (each version's index recorded before the next verb, as a host's index job does: the rows
    // of the verb's own seeding are `seeded_index_is_the_jobs` and `next_verb_needs_no_job`)
    set_now(3_000_000);
    let a = call(&s, ann, &["part", "sign", "@n:1"]);
    index(&s);
    set_now(4_000_000);
    let b = call(&s, bot, &["part", "sign", "@n:2"]);
    index(&s);
    let text = head(ann);
    let two = (a.exit, b.exit, note(&text, "@n:1"), note(&text, "@n:2"));
    // a batch: every call at the batch's time
    set_now(5_000_000);
    let calls = [
        BatchCall::new(argv(&["part", "sign", "@n:1"])),
        BatchCall::new(argv(&["part", "sign", "@n:3"])),
    ];
    let o = s
        .run_batch(bot, &[], &calls, &ToolOptions::new())
        .map_or_else(|e| e.exit(), |o| o.exit);
    index(&s);
    let text = head(ann);
    let batch = (o, note(&text, "@n:1"), note(&text, "@n:3"));
    // head moves while the verb plans, and the clock with it: the second plan has the call's time
    set_now(6_000_000);
    let moved = Rc::new(Cell::new(0usize));
    let (s2, n, host, path) = (
        s.clone(),
        moved.clone(),
        f.host.clone(),
        f.ws.join("who.idx"),
    );
    set_hook(Some(Box::new(move || {
        n.set(n.get() + 1);
        host.now.fetch_add(1_000, Ordering::SeqCst);
        if n.get() > 1 {
            return;
        }
        let text = fs::read_to_string(&path).unwrap();
        fs::write(&path, text.replace("|L3|", "|L3 saved|")).unwrap();
        s2.file_changed().unwrap();
        index(&s2);
    })));
    let o = call(&s, bot, &["part", "sign", "@n:2"]);
    set_hook(None);
    let text = head(ann);
    let replanned = (
        o.exit,
        moved.get(),
        text.contains("|L3 saved|"),
        note(&text, "@n:2"),
    );
    let robo = |ms: u64| format!("bot/Robo/Agent/app/ann@{ms}");
    assert_eq!(
        (read, two, batch, replanned),
        (
            format!("{}\n", robo(2_000_000)),
            (
                0,
                0,
                "ann/ann/Person/cli/-@3000000".to_owned(),
                robo(4_000_000)
            ),
            (0, robo(5_000_000), robo(5_000_000)),
            (0, 2, true, robo(6_000_000)),
        ),
        "verb_knows_its_caller: the verb is told who runs it and when (the session's participant, \
         the host's clock at the call)"
    );
    let last = s.versions(ann).unwrap().pop().unwrap().1;
    assert_eq!(
        (last.author.as_str(), last.on_behalf_of.as_deref()),
        ("bot", Some("ann")),
        "verb_knows_its_caller: the version is the same participant's"
    );
    println!("verb_knows_its_caller: a read, 3 edits and a batch of 2");
}

/// expect_keeps_the_previewed_time: a verb that writes the time can still be previewed. Its dry
/// run's digest carries the time it was given (`sha256:<hex>@<ms>`), and the real run with
/// `--expect` and that value gets that time: 5 minutes later, and at the limit
/// (`EXPECT_TIME_MAX_MS`), it stores exactly the previewed bytes, its result's `changed` the dry
/// run's, while the version's own time is the commit's. Past the limit, or with a time still to
/// come, it is refused (`MPC-E729`) and writes nothing; the dry run made again then lands. The
/// author is always the caller: another participant's call with the same value is refused. A
/// batch is the same; head moving while the verb plans is refused, its bytes being others; a verb
/// that never asks for the time has the digest alone, and one given a time has only its digest
/// compared; a value that isn't a digest and a time is a usage error. Plant:
/// `expect-time-ignored`.
#[test]
fn expect_keeps_the_previewed_time() {
    const T: u64 = 10_000_000;
    const MIN: u64 = 60_000;
    let f = fx("expect-time", |_| {});
    let verbs = verbs![
        BlobVerb::edit(
            "part sign",
            "KEY",
            E,
            VerbMerge::Pack,
            VerbInput::Whole,
            part_sign
        )
        .with_word("signed"),
        BlobVerb::edit(
            "part warn",
            "KEY NOTE [WARNING...]",
            E,
            VerbMerge::Pack,
            VerbInput::Whole,
            part_warn
        )
        .with_word("noted"),
    ];
    let set_now = |ms: u64| f.host.now.store(ms, Ordering::SeqCst);
    let open = |name: &str| {
        set_now(T);
        let s = f.open_file(name, DOC, IxPack { verbs, ..pack() });
        let ann = f.join(&s, "ann", ParticipantKind::Person);
        let bot = f.join(&s, "bot", ParticipantKind::Agent);
        (s, ann, bot)
    };
    let sign = ["part", "sign", "@n:2"];
    let shown = |o: &ToolOutput| {
        res(o)
            .get("changed")
            .and_then(|c| c.get("bytes"))
            .and_then(|b| b.get("after_digest"))
            .and_then(Value::as_str)
            .unwrap_or("none")
            .to_owned()
    };
    let dry = |s: &BlobSession, c: ConnId, a: &[&str]| {
        let a: Vec<&str> = a.iter().copied().chain(["--dry-run"]).collect();
        call(s, c, &a)
    };
    let real = |s: &BlobSession, c: ConnId, a: &[&str], token: &str| {
        let a: Vec<&str> = a.iter().copied().chain(["--expect", token]).collect();
        call(s, c, &a)
    };
    // what a call came to: the version made, its digest, the lines signed and its own time; or
    // the refusal's id and exit, with the doc as it was
    let told = |s: &BlobSession, c: ConnId, o: &ToolOutput| {
        let (v, ver) = s.versions(c).unwrap().pop().unwrap();
        let bytes = bytes_at(s, c, v);
        let notes: Vec<String> = String::from_utf8_lossy(&bytes)
            .lines()
            .filter(|l| l.contains("/cli/"))
            .filter_map(|l| l.split('|').nth(7).map(str::to_owned))
            .collect();
        match err_id(o) {
            Some(id) => format!("{id} exit {}, v{v} {notes:?}", o.exit),
            None => format!("v{v} at {} {notes:?} {}", ver.at_ms, sha(&bytes)),
        }
    };
    let signed = |who: &str, ms: u64| format!("{who}@{ms}");
    let (ann_is, bot_is) = ("ann/ann/Person/cli/-", "bot/bot/Agent/cli/-");
    let mut got = Vec::new();
    let mut want = Vec::new();
    let mut row = |what: &str, g: String, w: String| {
        got.push(format!("{what}: {g}"));
        want.push(format!("{what}: {w}"));
    };
    // in time: 5 minutes later, and at the limit to the millisecond
    for (what, later) in [("5 minutes", 5 * MIN), ("the limit", EXPECT_TIME_MAX_MS)] {
        let (s, _, bot) = open(&format!("{}.idx", later));
        let p = dry(&s, bot, &sign);
        let token = shown(&p);
        let digest = token.split('@').next().unwrap_or("").to_owned();
        set_now(T + later);
        let r = real(&s, bot, &sign, &token);
        let w = format!("v2 at {} [{:?}] {digest}", T + later, signed(bot_is, T));
        row(what, told(&s, bot, &r), w);
        row("its token", token, format!("{digest}@{T}"));
        let same = res(&p).get("changed") == res(&r).get("changed");
        row("its change", same.to_string(), "true".into());
    }
    // out of it: refused, nothing written, and the dry run made again lands
    let (s, _, bot) = open("late.idx");
    let token = shown(&dry(&s, bot, &sign));
    let puts = f.blobs.waiting_puts();
    let late = T + EXPECT_TIME_MAX_MS + 1;
    set_now(late);
    let r = real(&s, bot, &sign, &token);
    row(
        "too old",
        told(&s, bot, &r),
        "MPC-E729 exit 1, v1 []".into(),
    );
    set_now(T - 1);
    let r = real(&s, bot, &sign, &token);
    row(
        "to come",
        told(&s, bot, &r),
        "MPC-E729 exit 1, v1 []".into(),
    );
    let left = (f.blobs.waiting_puts() == puts, s.lease().unwrap().is_none());
    row("left", format!("{left:?}"), "(true, true)".into());
    set_now(late);
    let token = shown(&dry(&s, bot, &sign));
    let digest = token.split('@').next().unwrap_or("").to_owned();
    set_now(late + MIN);
    let r = real(&s, bot, &sign, &token);
    let w = format!("v2 at {} [{:?}] {digest}", late + MIN, signed(bot_is, late));
    row("previewed again", told(&s, bot, &r), w);
    // another participant's call is theirs, so it isn't what was previewed
    let (s, ann, bot) = open("other.idx");
    let token = shown(&dry(&s, bot, &sign));
    let r = real(&s, ann, &sign, &token);
    row(
        "another's",
        told(&s, ann, &r),
        "MPC-E729 exit 1, v1 []".into(),
    );
    let mine = shown(&dry(&s, ann, &sign));
    let r = real(&s, ann, &sign, &mine);
    let digest = mine.split('@').next().unwrap_or("").to_owned();
    let w = format!("v2 at {T} [{:?}] {digest}", signed(ann_is, T));
    row("their own", told(&s, ann, &r), w);
    // a batch: the time asked for by one of its calls
    let (s, _, bot) = open("batch.idx");
    let calls = [
        BatchCall::new(argv(&["part", "warn", "@n:1", "x"])),
        BatchCall::new(argv(&["part", "sign", "@n:3"])),
    ];
    let data = ToolOptions::new().result_json(true);
    let batch = |a: &[&str]| s.run_batch(bot, &argv(a), &calls, &data).unwrap();
    let token = shown(&batch(&["--dry-run"]));
    let digest = token.split('@').next().unwrap_or("").to_owned();
    set_now(T + EXPECT_TIME_MAX_MS + 1);
    let r = batch(&["--expect", &token]);
    row(
        "a late batch",
        told(&s, bot, &r),
        "MPC-E729 exit 1, v1 []".into(),
    );
    set_now(T + 5 * MIN);
    let r = batch(&["--expect", &token]);
    let w = format!("v2 at {} [{:?}] {digest}", T + 5 * MIN, signed(bot_is, T));
    row("a batch", told(&s, bot, &r), w);
    // an app saves while the verb plans: the same time on the new head, and other bytes
    let (s, _, bot) = open("moved.idx");
    let token = shown(&dry(&s, bot, &sign));
    let plans = Rc::new(Cell::new(0usize));
    let (s2, n, path) = (s.clone(), plans.clone(), f.ws.join("moved.idx"));
    set_hook(Some(Box::new(move || {
        n.set(n.get() + 1);
        if n.get() == 1 {
            fs::write(&path, DOC.replace("|L3|", "|L3 saved|")).unwrap();
            s2.file_changed().unwrap();
            index(&s2);
        }
    })));
    let r = real(&s, bot, &sign, &token);
    set_hook(None);
    let g = format!("{}, {} plans", told(&s, bot, &r), plans.get());
    row("head moved", g, "MPC-E729 exit 1, v2 [], 2 plans".into());
    // a verb that never asks for the time: the digest alone, and a time given is no matter
    let (s, _, bot) = open("plain.idx");
    let warn = ["part", "warn", "@n:2", "y"];
    let token = shown(&dry(&s, bot, &warn));
    let stored = sha(DOC.replace(LINE2, "@n:2|line|L2|0|1|-|-|y").as_bytes());
    row("no time asked", token.clone(), stored.clone());
    for bad in ["@", "@-1", "@12x", "@1@2", "@99999999999999999999"] {
        let r = real(&s, bot, &warn, &format!("{token}{bad}"));
        let g = format!("exit {}, v{}", r.exit, s.status().unwrap().version);
        row(bad, g, "exit 2, v1".into());
    }
    let r = real(&s, bot, &warn, &format!("{token}@5"));
    row(
        "a time given",
        told(&s, bot, &r),
        format!("v2 at {T} [] {stored}"),
    );
    let rows = got.len();
    assert_eq!(
        (got, rows),
        (want, 22),
        "expect_keeps_the_previewed_time: the real run with its dry run's digest stores the \
         previewed bytes at the previewed time"
    );
    println!("expect_keeps_the_previewed_time: {rows} checks");
}

// ---------- a refusal's typed details ----------

/// `PAGE`: refuses by the pack's id, with typed details: the page asked, the pages there are, and
/// three under keys the kit keeps for itself. `part turn plain`: the same refusal with none.
fn part_turn(
    _: &BlobVerbCtx<'_>,
    _: &mut dyn Read,
    args: &[String],
) -> Result<BlobVerbOut, BlobVerbRefused> {
    let page = key_arg(args)?;
    let refused = BlobVerbRefused::pack(
        &index_pack::IDX_ERRORS[0],
        format!("page {page} is locked"),
        "Pick another page.",
    );
    if page == "plain" {
        return Err(refused);
    }
    Err(refused
        .with_detail("page", 0u64)
        .with_detail("page", 7u64)
        .with_detail("pages", Value::list(["1", "2"]))
        .with_detail("at", Value::obj([("x", Value::from(3u64))]))
        .with_detail("code", "mine")
        .with_detail("verb", "mine")
        .with_detail("next", "mine")
        .with_detail("conflicts", Value::list(["mine"])))
}

/// refusal_carries_details: a verb's refusal by the pack's id carries the pack's typed details to
/// the host's report, in text (`ToolOutput::refusal`) and as data (the result's
/// `error.details`), after the kit's own; a detail under a key of the kit's never replaces it,
/// and a key is there once; a batch's refused call and a dry run carry the same; stdout, the exit
/// and the message are the same refusal's without them. Plant: `refusal-details-dropped`.
#[test]
fn refusal_carries_details() {
    let f = fx("details", |_| {});
    let verbs = verbs![
        BlobVerb::edit(
            "part turn",
            "PAGE",
            E,
            VerbMerge::Pack,
            VerbInput::Stream,
            part_turn
        )
        .with_word("turned"),
        BlobVerb::read("part look", "PAGE", R, VerbInput::Stream, part_turn),
    ];
    let s = f.open("d.idx", DOC, IxPack { verbs, ..pack() });
    let c = f.join(&s, "bot", ParticipantKind::Agent);
    let details = |r: &k2_mpc_base::errors::ErrorReport| {
        Value::obj(r.details().iter().map(|(k, v)| (*k, v.clone()))).to_json()
    };
    let run = |a: &[&str]| s.run_tool(c, &argv(a), &ToolOptions::new()).unwrap();
    let text = run(&["part", "turn", "7"]);
    let in_text = text.refusal.as_ref().map(&details).unwrap_or_default();
    let data = call(&s, c, &["part", "turn", "7"]);
    let as_data = at(res(&data), &["error", "details"]).to_json();
    let dry = call(&s, c, &["part", "turn", "7", "--dry-run"]);
    let in_dry = at(res(&dry), &["error", "details"]).to_json();
    let read = run(&["part", "look", "7"]);
    let in_read = read.refusal.as_ref().map(&details).unwrap_or_default();
    let calls = [BatchCall::new(argv(&["part", "turn", "7"]))];
    let batch = s.run_batch(c, &[], &calls, &ToolOptions::new()).unwrap();
    let in_batch = batch.refusal.as_ref().map(&details).unwrap_or_default();
    let want = |verb: &str| {
        format!(
            r#"{{"code":"part_locked","next":"Pick another page.","verb":"{verb}","page":7,"pages":["1","2"],"at":{{"x":3}}}}"#
        )
    };
    let edit = want("part turn");
    assert_eq!(
        [in_text, as_data, in_dry, in_read, in_batch],
        [
            edit.clone(),
            edit.clone(),
            edit.clone(),
            want("part look"),
            edit
        ],
        "refusal_carries_details: the pack's typed details reach the report, after the kit's \
         own and never over them"
    );
    // the rest of the refusal is as without details
    let plain = run(&["part", "turn", "plain"]);
    let swap = |o: &ToolOutput| String::from_utf8_lossy(&o.stdout).replace("plain", "7");
    assert_eq!(
        (text.exit, swap(&text), text.stderr_summary.clone()),
        (plain.exit, swap(&plain), plain.stderr_summary.clone()),
        "refusal_carries_details: stdout, the exit and the summary are the plain refusal's"
    );
    assert_eq!(
        (text.exit, err_id(&data), s.status().unwrap().version),
        (2, Some("IDX-E001".to_owned()), 1),
        "refusal_carries_details: the pack's id and exit, nothing written"
    );
    println!("refusal_carries_details: 5 refusals with details, one without");
}

// ---------- what a verb warns of ----------

/// `KEY NOTE [WARNING...]`: the line's note set (`=`: no change at all), with a warning for each
/// argument after it.
fn part_warn(
    _: &BlobVerbCtx<'_>,
    src: &mut dyn Read,
    args: &[String],
) -> Result<BlobVerbOut, BlobVerbRefused> {
    let key = key_arg(args)?;
    let note = args.get(1).map_or("-", String::as_str);
    let out = if note == "=" {
        BlobVerbOut::edit(BlobPlan::new(), "same\n")
    } else {
        BlobVerbOut::edit(note_plan(src, key, note)?, format!("noted {key}\n")).touching(key)
    };
    Ok(args.iter().skip(2).fold(out, |o, w| o.warning(w.as_str())))
}

/// `KEY [WARNING...]`: a read that warns.
fn part_peer(
    _: &BlobVerbCtx<'_>,
    _: &mut dyn Read,
    args: &[String],
) -> Result<BlobVerbOut, BlobVerbRefused> {
    let out = BlobVerbOut::read(format!("{}\n", key_arg(args)?));
    Ok(args.iter().skip(1).fold(out, |o, w| o.warning(w.as_str())))
}

/// verb_warnings_reach_the_host: what a verb warns of reaches the host in
/// `ToolOutput::warnings` (a `note: ` line each, for stderr) and, with the result asked for, in
/// the result's `warnings`, the same lines: on an edit, its dry run, an edit that changes nothing,
/// a read, and a batch (naming the call). The exit, stdout and the version made are those of the
/// same call without a warning; a warning is one line whatever it holds, and an empty one is none.
/// Plant: `verb-warnings-dropped`.
#[test]
fn verb_warnings_reach_the_host() {
    let f = fx("warnings", |_| {});
    let verbs = verbs![
        BlobVerb::edit(
            "part warn",
            "KEY NOTE [WARNING...]",
            E,
            VerbMerge::Pack,
            VerbInput::Whole,
            part_warn
        )
        .with_word("noted"),
        BlobVerb::read(
            "part peer",
            "KEY [WARNING...]",
            R,
            VerbInput::Stream,
            part_peer
        ),
    ];
    let s = f.open("w.idx", DOC, IxPack { verbs, ..pack() });
    let twin = f.open("t.idx", DOC, IxPack { verbs, ..pack() });
    let c = f.join(&s, "bot", ParticipantKind::Agent);
    let d = f.join(&twin, "bot", ParticipantKind::Agent);
    let two = ["the font isn't embedded", "two\nlines\u{1b}[31m", " \n "];
    let want = ["note: the font isn't embedded", "note: two lines [31m"];
    // each call in text, and again with the result asked for
    // (each version's index recorded before the next verb, as a host's index job does)
    let text = |s: &BlobSession, c: ConnId, a: &[&str]| {
        let o = s.run_tool(c, &argv(a), &ToolOptions::new());
        index(s);
        o.map_err(|e| format!("refused {}", e.report().id()))
    };
    let lines = |o: &ToolOutput| o.warnings.lines().to_vec();
    let in_result = |o: &ToolOutput| at(res(o), &["warnings"]).to_json();
    let as_list = |w: &[&str]| Value::list(w.iter().copied()).to_json();
    let mut wrong = Vec::new();
    let mut checked = 0;
    for (what, base) in [
        ("an edit", vec!["part", "warn", "@n:2", "one"]),
        (
            "a dry run",
            vec!["part", "warn", "@n:2", "dry", "--dry-run"],
        ),
        ("no change", vec!["part", "warn", "@n:2", "="]),
        ("a read", vec!["part", "peer", "@n:2"]),
    ] {
        let a: Vec<&str> = base.iter().copied().chain(two).collect();
        // the same call without a warning, on a twin doc
        let (t, plain) = match (text(&s, c, &a), text(&twin, d, &base)) {
            (Ok(t), Ok(p)) => (t, p),
            (t, p) => {
                let r = |x: &Result<ToolOutput, String>| x.as_ref().err().cloned();
                wrong.push(format!("{what}: {:?} {:?}", r(&t), r(&p)));
                continue;
            }
        };
        if lines(&t) != want || !plain.warnings.is_empty() {
            wrong.push(format!("{what}, in text: {:?}", lines(&t)));
        }
        // the exit, stdout and version are the call's without a warning
        let (g, w) = (
            (t.exit, &t.stdout, t.version_made()),
            (0, &plain.stdout, plain.version_made()),
        );
        if g != w {
            wrong.push(format!("{what}, not as without a warning: {g:?}, {w:?}"));
        }
        // as data, on another note (the edit's one is there now)
        let a: Vec<&str> = a
            .iter()
            .map(|x| if *x == "one" { "two" } else { *x })
            .collect();
        let j = call(&s, c, &a);
        index(&s);
        if in_result(&j) != as_list(&want) || j.exit != 0 {
            wrong.push(format!("{what}, as data: {} ({})", in_result(&j), j.exit));
        }
        checked += 2;
    }
    let calls = [
        BatchCall::new(argv(&["part", "warn", "@n:1", "a"])),
        BatchCall::new(argv(&["part", "warn", "@n:3", "b", "low ink"])),
    ];
    match s.run_batch(c, &[], &calls, &ToolOptions::new()) {
        Ok(b) if (b.exit, lines(&b)) == (0, vec!["note: batch call 2: low ink".to_owned()]) => {}
        Ok(b) => wrong.push(format!("a batch: {} {:?}", b.exit, lines(&b))),
        Err(e) => wrong.push(format!("a batch: refused {}", e.report().id())),
    }
    assert_eq!(
        (wrong, checked),
        (Vec::<String>::new(), 8),
        "verb_warnings_reach_the_host: what the verb warned of, in text and as data"
    );
    println!("verb_warnings_reach_the_host: {checked} calls and a batch");
}

// ---------- a pack's check of every new version ----------

/// The test pack with its check on ([`index_pack::HALVES`]), and a merge by line.
fn checking_pack() -> IxPack {
    IxPack {
        checks: true,
        line_merge: true,
        pairing: Some(SavePairing::Proven),
        ..pack()
    }
}

/// [`DOC`] with the notes of `@n:2` and `@n:3` set.
fn noted(two: &str, three: &str) -> String {
    let with = |text: &str, line: &str, note: &str| {
        let set = format!("{}{note}", line.strip_suffix('-').unwrap());
        text.replace(line, &set)
    };
    let text = with(DOC, LINE2, two);
    with(&text, "@n:3|line|L3|0|1|-|-|-", three)
}

/// A refusal as a row compares it: its id, its exit and the pack's own code.
fn refusal_of(r: &ErrorReport) -> String {
    let code = r.detail("code").and_then(Value::as_str).unwrap_or("-");
    format!("{} exit {} {code}", r.id(), r.exit())
}

/// pack_check_refuses_every_writer: a pack that checks every new version
/// (`BlobPack::check_change`) is asked before each commit, with the current version's bytes and
/// the new one's, whoever writes and however: a verb, its dry run, a batch as a whole, a
/// whole-file write, a host's own save before the host writes the file, a
/// restore, a revert and an undo. Its refusal is `MPC-E823` with its own code, and leaves
/// nothing: the version, the file, the open puts and the lease are as they were. An accepted
/// version lands; the import, an outside save and the current version's own bytes are never
/// asked; a pack that doesn't opt in never is. Plant: `change-check-dropped`.
#[test]
fn pack_check_refuses_every_writer() {
    let f = fx("check", |_| {});
    take_checks();
    let s = f.open_file("c.idx", DOC, checking_pack());
    let path = f.ws.join("c.idx");
    let c = f.join(&s, "ann", ParticipantKind::Person);
    let version = || s.status().unwrap().version;
    // another program saves what the pack would refuse: it is the file, so it is taken in
    let both = noted("HALFA", "HALFB");
    fs::write(&path, &both).unwrap();
    let saved = s.file_changed().unwrap();
    index(&s);
    assert_eq!(
        (saved, take_checks()),
        (DiskCheck::Ingested { version: 2 }, Vec::<String>::new()),
        "pack_check_refuses_every_writer: the import and an outside save aren't asked"
    );
    // ann's verb takes one half out: accepted
    let o = call(&s, c, &["part", "set", "@n:3", "note", "fine"]);
    // its index recorded before the next verb, as a host's index job does (the verb's own
    // seeding has rows of its own)
    index(&s);
    let head = fs::read(&path).unwrap();
    let took = (o.exit, version(), take_checks());
    let mut got = Vec::new();
    let mut asked = Vec::new();
    let state = || {
        (
            version(),
            fs::read(&path).unwrap(),
            f.blobs.waiting_puts(),
            s.lease().unwrap(),
        )
    };
    let before = state();
    let mut row = |what: &str, refused: Option<ErrorReport>| {
        let kept = if state() == before { "kept" } else { "CHANGED" };
        let r = refused.as_ref().map_or("landed".to_owned(), refusal_of);
        got.push(format!("{what}: {r}, {kept}"));
        asked.extend(take_checks());
    };
    let text = ToolOptions::new();
    let run = |a: &[&str]| s.run_tool(c, &argv(a), &text).err().map(|e| e.report());
    let set = ["part", "set", "@n:3", "note", "HALFB"];
    let dry = ["part", "set", "@n:3", "note", "HALFB", "--dry-run"];
    row("a dry run", run(&dry));
    row("a verb", run(&set));
    let calls = [
        BatchCall::new(argv(&["part", "set", "@n:1", "note", "x"])),
        BatchCall::new(argv(&set)),
    ];
    let e = s.run_batch(c, &[], &calls, &text).err();
    row("a batch", e.map(|e| e.report()));
    let e = s.write_bytes(c, both.as_bytes(), 3).err();
    row("a write", e.map(|e| e.report()));
    let e = s.expect_save(c, 3, both.as_bytes()).err();
    row("a save", e.map(|e| e.report()));
    let e = s.restore(c, 2).err();
    row("a restore", e.map(|e| e.report()));
    let revert = |w: RevertWhat| s.run_revert(c, w, &[], &text).err().map(|e| e.report());
    row("a revert", revert(RevertWhat::Version(3)));
    row("an undo", revert(RevertWhat::Undo));
    let want: Vec<String> = [
        "a dry run",
        "a verb",
        "a batch",
        "a write",
        "a save",
        "a restore",
        "a revert",
        "an undo",
    ]
    .iter()
    .map(|w| format!("{w}: MPC-E823 exit 2 both_halves, kept"))
    .collect();
    let want_asked: Vec<String> = [
        r#"Verb("part set")"#,
        r#"Verb("part set")"#,
        "Batch",
        "Write",
        "Save",
        "Restore(2)",
        "Revert(3)",
        "Revert(3)",
    ]
    .iter()
    .map(|h| format!("{h} on v3 by ann"))
    .collect();
    assert_eq!(
        (took, got, asked),
        (
            (0, 3, vec![r#"Verb("part set") on v2 by ann"#.to_owned()]),
            want,
            want_asked
        ),
        "pack_check_refuses_every_writer: the file type's check is asked of every writer's \
         version, and a refusal leaves nothing written"
    );
    // the current version's own bytes make no version and aren't asked; an accepted write and a
    // host's own save land
    let same = s.write_bytes(c, &head, 3).unwrap();
    let unasked = take_checks();
    let fine = noted("HALFA", "ok");
    let w = s.write_bytes(c, fine.as_bytes(), 3).unwrap();
    let last = noted("ok", "HALFB");
    let ticket = s.expect_save(c, w.version, last.as_bytes()).unwrap();
    fs::write(&path, &last).unwrap();
    let r = s.record_saved(c, ticket).unwrap();
    assert_eq!(
        (same.changed, unasked, w.version, r.version, take_checks()),
        (
            false,
            Vec::<String>::new(),
            4,
            5,
            vec![
                "Write on v3 by ann".to_owned(),
                "Save on v4 by ann".to_owned()
            ]
        ),
        "pack_check_refuses_every_writer: an accepted version lands"
    );
    // the same pack, not opted in
    let s = f.open(
        "off.idx",
        DOC,
        IxPack {
            checks: false,
            ..checking_pack()
        },
    );
    let c = f.join(&s, "ann", ParticipantKind::Person);
    let w = s.write_bytes(c, both.as_bytes(), 1).unwrap();
    assert_eq!(
        (w.changed, take_checks()),
        (true, Vec::<String>::new()),
        "pack_check_refuses_every_writer: a pack that doesn't opt in is never asked"
    );
    println!("pack_check_refuses_every_writer: 8 refusals, 3 accepted");
}

/// pack_check_of_outside_saves: an outside save is on disk already, so the pack's check can't
/// refuse it and isn't asked of it; it is asked of the merge the pack makes of one. A merge it
/// refuses keeps both, as a conflict does: the save is current, what it replaced is a version and
/// a conflict copy. A merge it accepts lands as before. Plant: `change-check-dropped`.
#[test]
fn pack_check_of_outside_saves() {
    let f = fx("check-merge", |_| {});
    // an app opened version 1; an agent's verb sets one note; the app saves the other from
    // version 1, so the two merge by line
    let case = |name: &str, note: &str| {
        let s = f.open_file(name, DOC, checking_pack());
        let path = f.ws.join(name);
        let ann = f.join(&s, "ann", ParticipantKind::Person);
        let bot = f.join(&s, "bot", ParticipantKind::Agent);
        s.note_opened(ann, OpenedAt::Version(1)).unwrap();
        let o = call(&s, bot, &["part", "set", "@n:2", "note", "HALFA"]);
        assert_eq!(
            (o.exit, after_of(&o)),
            (0, Some(2)),
            "pack_check_of_outside_saves: the agent's verb lands: {}",
            res(&o).to_json()
        );
        take_checks();
        fs::write(&path, noted("-", note)).unwrap();
        let out = s.file_changed().unwrap();
        let now = String::from_utf8(bytes_at(&s, ann, s.status().unwrap().version)).unwrap();
        let kept = match &out {
            DiskCheck::Conflict {
                kept,
                copy: Some(p),
                ..
            } => (
                String::from_utf8(bytes_at(&s, ann, *kept)).unwrap(),
                fs::read_to_string(p).unwrap(),
            ),
            other => (format!("{other:?}"), String::new()),
        };
        (now, kept, take_checks())
    };
    let refused = case("r.idx", "HALFB");
    let merged = case("m.idx", "fine");
    let asked = vec!["Merge on v2 by the kit".to_owned()];
    assert_eq!(
        (refused, merged),
        (
            (
                noted("-", "HALFB"),
                (noted("HALFA", "-"), noted("HALFA", "-")),
                asked.clone()
            ),
            (
                noted("HALFA", "fine"),
                ("Merged { version: 4 }".to_owned(), String::new()),
                asked
            )
        ),
        "pack_check_of_outside_saves: a merge the file type's check refuses keeps both; one it \
         accepts lands"
    );
    println!("pack_check_of_outside_saves: 2 saves");
}

// ---------- the verb log of a version ----------

/// A string no doc here holds: what the stored logs' arguments carry, looked for in the store
/// file's bytes.
const LOG_SECRET: &str = "zq81LOGSECRETk4";
const LOG_OTHER: &str = "zq81OTHERLOGk7";

/// A log of one `part set` call made on `base`, its value `value`.
fn log_of(base: VersionId, value: &str) -> VerbLog {
    VerbLog::new(
        Some(base),
        base,
        vec![LoggedCall::new(
            argv(&["part", "set", "@n:2", "note", value]),
            vec!["@n:2".into()],
            vec!["@n:2".into()],
        )],
    )
}

/// How many times `needle` is in the store file's bytes.
fn store_hits(f: &Fx, needle: &str) -> usize {
    let b = f.store.file_bytes_for_tests().unwrap();
    b.windows(needle.len())
        .filter(|w| *w == needle.as_bytes())
        .count()
}

/// The test pack, keeping a verb log.
fn log_pack() -> IxPack {
    IxPack {
        verb_log: true,
        ..pack()
    }
}

/// An entry as `(version, agent, log)`.
fn entry_of(e: Option<VerbLogEntry>) -> Option<(VersionId, String, VerbLog)> {
    e.map(|e| (e.version, e.agent, e.log))
}

/// verb_log_stored_and_read_back: a pack that keeps a verb log records one for the version its
/// verb made (the caller's own), and it reads back with the version and its author, after a
/// restart too. Refused, nothing written: a second log, another's version, a version no verb
/// made, a log over the size limit, a version the doc doesn't have, and a pack that keeps
/// none. Plant: `verb-log-not-stored`.
#[test]
fn verb_log_stored_and_read_back() {
    let f = fx("vlog", |_| {});
    let s = f.open("a.idx", DOC, log_pack());
    let own = f.join(&s, "own", ParticipantKind::Person);
    let bot = f.join(&s, "bot", ParticipantKind::Agent);
    let head = s.status().unwrap().version;
    let o = call(&s, bot, &["part", "set", "@n:2", "note", "x"]);
    assert_eq!(o.exit, 0, "verb_log_stored: lands: {}", res(&o).to_json());
    let v = after_of(&o).unwrap();
    let log = log_of(head, LOG_SECRET);
    let mut checks: Vec<(&str, bool)> = Vec::new();
    checks.push(("recorded", s.record_verb_log(bot, v, &log).is_ok()));
    let want = Some((v, "bot".to_owned(), log.clone()));
    checks.push((
        "the log reads back",
        entry_of(s.verb_log(own, v).unwrap()) == want,
    ));
    let bad_edit = |r: Result<(), SessionError>, why: &str| matches!(r, Err(SessionError::BadEdit(ref m)) if m.contains(why));
    checks.push((
        "a second log is refused",
        bad_edit(s.record_verb_log(bot, v, &log), "written once"),
    ));
    checks.push((
        "another's version is refused",
        bad_edit(s.record_verb_log(own, v, &log), "only the version's author"),
    ));
    let big = VerbLog::new(
        None,
        head,
        vec![LoggedCall::new(
            vec!["x".repeat(VERB_LOG_MAX_BYTES)],
            vec![],
            vec![],
        )],
    );
    checks.push((
        "a log over the limit is refused",
        matches!(
            s.record_verb_log(bot, v, &big),
            Err(SessionError::VerbTooLarge {
                what: "verb log",
                ..
            })
        ),
    ));
    checks.push((
        "a version the doc doesn't have is refused",
        matches!(
            s.record_verb_log(bot, 999, &log),
            Err(SessionError::Store(StoreError::NoVersion(_, 999)))
        ),
    ));
    // a version no verb made: the agent's own whole-file write
    let h = s.status().unwrap().version;
    let w = s.write_bytes(bot, DOC.as_bytes(), h).unwrap().version;
    checks.push((
        "a version no verb made is refused",
        bad_edit(s.record_verb_log(bot, w, &log), "wasn't made by a verb"),
    ));
    checks.push((
        "refusals wrote nothing",
        entry_of(s.verb_log(own, v).unwrap()) == want && s.verb_log(own, w).unwrap().is_none(),
    ));
    // another manager over the same store reads it back
    drop(s);
    f.mgr.release().unwrap();
    let mgr = SessionManager::new(f.store.clone(), f.host.clone(), f.config.clone())
        .with_blob_store(f.blobs.clone());
    let s = mgr
        .open_blob(Arc::new(log_pack()), &key("a.idx"), None)
        .unwrap();
    let own = f.join(&s, "own", ParticipantKind::Person);
    checks.push((
        "after a restart",
        entry_of(s.verb_log(own, v).unwrap()) == want,
    ));
    // a pack that keeps none
    let p = mgr
        .open_blob(Arc::new(pack()), &key("b.idx"), Some(&mut DOC.as_bytes()))
        .unwrap();
    index(&p);
    let pbot = f.join(&p, "bot", ParticipantKind::Agent);
    let ph = p.status().unwrap().version;
    let po = call(&p, pbot, &["part", "set", "@n:2", "note", "x"]);
    let pv = after_of(&po).unwrap();
    checks.push((
        "a pack that keeps none refuses it",
        bad_edit(
            p.record_verb_log(pbot, pv, &log_of(ph, "y")),
            "keeps no verb log",
        ),
    ));
    let failed: Vec<&str> = checks
        .iter()
        .filter(|(_, ok)| !ok)
        .map(|(n, _)| *n)
        .collect();
    assert_eq!(
        failed,
        Vec::<&str>::new(),
        "verb_log_stored_and_read_back: the log is stored and reads back; refusals write nothing"
    );
    println!("verb_log_stored_and_read_back: {} checks", checks.len());
}

/// One place of a doc that can hold a text: its name, and what puts it there (nothing to do with
/// the doc's content, which never holds it).
type Place = (&'static str, fn(&Fx, &Arc<BlobSession>, ConnId, ConnId));
/// What puts the text in one or several of them.
type Put<'a> = &'a dyn Fn(&Fx, &Arc<BlobSession>, ConnId, ConnId);

/// The places of an any-file doc, `LOG_SECRET` put in each alone.
const PLACES: [Place; 7] = [
    ("a comment's body", |_, s, own, _| {
        let c = NewComment::new(NewAnchor::Doc, format!("see {LOG_SECRET}"));
        s.comment(own, c).unwrap();
    }),
    ("a comment's suggestion", |_, s, own, _| {
        let c = NewComment::new(NewAnchor::Doc, "this one");
        let path = format!("out/{LOG_SECRET}.idx");
        s.comment(own, c.with_attachment(Attachment::proposal(path)))
            .unwrap();
    }),
    ("a comment's hint", |_, s, own, _| {
        let at = NewAnchor::node("@n:2", None).with_hint(LOG_SECRET);
        s.comment(own, NewComment::new(at, "here")).unwrap();
    }),
    ("a version's name", |_, s, own, _| {
        // (a version of its own each time)
        let h = s.status().unwrap().version;
        let bytes = format!("{DOC}#attr v={h}\n");
        let v = s.write_bytes(own, bytes.as_bytes(), h).unwrap().version;
        s.name_version(own, v, LOG_SECRET).unwrap();
    }),
    ("the log of an earlier version", |_, s, own, bot| {
        logged(s, bot);
        let h = s.status().unwrap().version;
        s.write_bytes(own, DOC.as_bytes(), h).unwrap();
    }),
    ("the current version's log", |_, s, _, bot| logged(s, bot)),
    ("a claim's note", |_, s, _, bot| {
        index(s);
        let k = [NodeKey::parse("@n:2").unwrap()];
        s.claim_nodes(bot, &k, None, Some(LOG_SECRET.to_owned()))
            .unwrap();
    }),
];

/// A verb's version of `s` with `LOG_SECRET` in its log's arguments.
fn logged(s: &Arc<BlobSession>, bot: ConnId) {
    index(s);
    let head = s.status().unwrap().version;
    let note = format!("x{head}");
    let o = call(s, bot, &["part", "set", "@n:2", "note", &note]);
    let v = after_of(&o).unwrap();
    s.record_verb_log(bot, v, &log_of(head, LOG_SECRET))
        .expect("control: the log is recorded");
}

/// How many comments, comments' places, verb logs and version names hold `LOG_SECRET`, read one by
/// one as anybody reads them: what the answer of a purge is held to.
fn holding(s: &BlobSession, own: ConnId) -> [u64; 4] {
    let has = |x: &str| x.contains(LOG_SECRET);
    let mut n = [0; 4];
    for t in s.comments(own, &ThreadQuery::new()).unwrap().threads {
        for c in &t.comments {
            let body = c.body.as_deref().is_some_and(has);
            n[0] += u64::from(body || c.attachments.iter().any(|a| has(&a.target)));
        }
        n[1] += u64::from(t.anchor.hint.as_deref().is_some_and(has));
    }
    for (v, info) in s.versions(own).unwrap() {
        let log = s.verb_log(own, v).unwrap().map(|e| e.log.calls);
        let argued = log.iter().flatten().any(|c| c.argv.iter().any(|a| has(a)));
        n[2] += u64::from(argued);
        n[3] += u64::from(info.name.as_deref().is_some_and(has));
    }
    n
}

/// a_purge_by_text_reaches_every_place: the text an owner names is gone from every place of an
/// any-file doc but its content, by the store's bytes, and each number in the answer is the number
/// of things that held it, counted apart. Each place alone, once and twice, in a store of its own,
/// so one left is named; then all of them together. A claim's note was never stored.
#[test]
fn a_purge_by_text_reaches_every_place() {
    let reading = || IxPack {
        reads_text: true,
        ..log_pack()
    };
    let purged = |what: &str, put: Put<'_>| {
        let f = fx("text-places", |_| {});
        let s = f.open("a.idx", DOC, reading());
        let own = f.join(&s, "own", ParticipantKind::Person);
        let bot = f.join(&s, "bot", ParticipantKind::Agent);
        put(&f, &s, own, bot);
        let (held, before) = (holding(&s, own), store_hits(&f, LOG_SECRET));
        let out = s.purge_text(own, &PurgeText::new(LOG_SECRET)).unwrap();
        assert!(out.purge.rewrite.is_some(), "control: {what}: rewritten");
        let after = store_hits(&f, LOG_SECRET);
        let c = &out.purge.counts;
        let said = [c.comments, out.places, c.verb_logs, c.version_names];
        println!(
            "PURGE-TEXT {what}: in the store {before} then {after}; held {held:?}, said {said:?}"
        );
        assert_eq!(said, held, "row: {what}: the answer's numbers");
        assert_eq!(holding(&s, own), [0; 4], "row: {what}: none is left");
        assert_eq!(before > 0, held != [0; 4], "control: {what}: in the bytes");
        (after, held, out.describe())
    };
    let mut left = Vec::new();
    for (what, put) in PLACES {
        for times in [1, 2] {
            let (after, held, told) = purged(what, &|f, s, own, bot| {
                for _ in 0..times {
                    put(f, s, own, bot);
                }
            });
            if what == "a claim's note" {
                assert_eq!(held, [0; 4], "control: never stored");
                assert_eq!(told, ["Nothing held this text."], "row: said so");
            } else {
                assert_eq!(held.iter().sum::<u64>(), times, "control: {what}");
                assert!(!told.join(" ").contains('0'), "row: {what}: no zeros");
            }
            if after > 0 {
                left.push(what);
            }
        }
    }
    assert!(left.is_empty(), "row: the text is still in {left:?}");
    let (after, held, told) = purged("all of them", &|f, s, own, bot| {
        for (_, put) in PLACES {
            put(f, s, own, bot);
        }
    });
    assert_eq!((after, held), (0, [2, 1, 2, 1]), "row: all of them");
    assert_eq!(
        told[0], "Removed from 2 comments, 2 logs and 1 version name.",
        "row: in the answer"
    );
    let place = "1 comment points at something named with this text: that name was removed.";
    assert_eq!(told[1], place, "row: and the comment's place");
}

/// a_purge_by_text_says_which_versions_hold_it: the kept versions whose content holds the text are
/// listed, with where it was found, and stay; one nothing could search is told as that, never as
/// "not there", unless the file type read it all. Asked to, the same call purges them whole. The
/// current version is never changed, and the answer says when it holds the text.
#[test]
fn a_purge_by_text_says_which_versions_hold_it() {
    let by_name = DOC.replace("|L2|", &format!("|{LOG_SECRET}|"));
    let in_bytes = format!("{DOC}#attr e={LOG_SECRET}\n");
    for reads_text in [false, true] {
        let f = fx("text-versions", |_| {});
        let p = IxPack {
            reads_text,
            ..log_pack()
        };
        let s = f.open("a.idx", &by_name, p);
        let own = f.join(&s, "own", ParticipantKind::Person);
        let mut v = vec![s.status().unwrap().version];
        for bytes in [in_bytes.as_str(), DOC] {
            let h = s.status().unwrap().version;
            v.push(s.write_bytes(own, bytes.as_bytes(), h).unwrap().version);
            index(&s);
        }
        s.name_version(own, v[0], LOG_SECRET).unwrap();
        let clean = match reads_text {
            true => TextSearch::Absent,
            false => TextSearch::NotSearched,
        };
        let want = [
            (v[0], TextSearch::Found(FoundIn::Index)),
            (v[1], TextSearch::Found(FoundIn::Bytes)),
            (v[2], clean),
        ];
        let out = s.purge_text(own, &PurgeText::new(LOG_SECRET)).unwrap();
        let said: Vec<_> = out.versions.iter().map(|v| (v.version, v.text)).collect();
        assert_eq!(said, want, "row: what each version's search says");
        assert_eq!(out.holding(), v[..2], "row: listed");
        assert_eq!(out.not_searched().is_empty(), reads_text, "row: told apart");
        let said = |n: NotReached| out.purge.not_reached.contains(&n);
        assert!(said(NotReached::VersionsHoldingText(2)), "row: counted");
        assert_eq!(said(NotReached::VersionsNotSearched(1)), !reads_text);
        assert_eq!(out.purge.counts.version_names, 1, "row: a name removed");
        let told = out.describe().join("\n");
        for part in [
            "1 version name.",
            "without its name",
            "2 older versions hold it",
        ] {
            assert!(told.contains(part), "row: {part}: {told}");
        }
        assert_eq!(out.purge.live_matches, 0, "row: not in the current one");
        let old = s.read_version(own, v[0]).unwrap();
        drop(old);

        let whole = PurgeText::new(LOG_SECRET).whole_versions(true);
        let out = s.purge_text(own, &whole).unwrap();
        assert_eq!(out.purged, v[..2], "row: purged whole when asked");
        assert!(out.holding().is_empty(), "row: none holds it");
        assert_eq!(out.purge.counts.blob_versions, 2, "row: counted");
        for old in &v[..2] {
            assert!(s.read_version(own, *old).is_err(), "row: v{old} is gone");
        }
        assert_eq!(store_hits(&f, LOG_SECRET), 0, "row: no byte has it");

        // the current version holds it: told, and left as it is
        let h = s.status().unwrap().version;
        let now = s.write_bytes(own, by_name.as_bytes(), h).unwrap().version;
        index(&s);
        let out = s.purge_text(own, &whole).unwrap();
        assert_eq!(out.purge.live_matches, 1, "row: the current one has it");
        let told = out.describe().join("\n");
        assert!(told.contains("The current version holds it"), "row: {told}");
        assert_eq!(
            (out.holding(), out.purged),
            (vec![now], vec![]),
            "row: kept"
        );
        assert_eq!(s.status().unwrap().version, now, "row: no new version");
    }
    // a version with a picture counts as searched, and the answer says what wasn't read
    let f = fx("text-pictures", |_| {});
    let p = IxPack {
        reads_text: true,
        ..log_pack()
    };
    let s = f.open("a.idx", &DOC.replace("|line|L2|", "|picture|L2|"), p);
    let own = f.join(&s, "own", ParticipantKind::Person);
    let out = s.purge_text(own, &PurgeText::new(LOG_SECRET)).unwrap();
    assert_eq!(out.versions[0].text, TextSearch::Absent, "row: searched");
    let told = out.describe();
    let said = "Text inside pictures isn't searched.";
    assert!(told.iter().any(|l| l == said), "row: {told:?}");
    // numbers that are shown another way than they are kept: a text that can be how one looks isn't
    // said to be absent, with the reason; any other text is searched, and one that is there is found
    let line = "Dates and formatted numbers in cells can't be found by how they look.";
    let look = "2 January 2024";
    let cells = DOC.replace("|line|L2|", "|number|L2|");
    let typed = cells.replace("|L2|", &format!("|{look}|"));
    for (what, doc, text, want, says) in [
        ("may be", &cells, look, TextSearch::NotSearched, true),
        ("a name", &cells, "Ann Lee", TextSearch::Absent, false),
        (
            "typed",
            &typed,
            look,
            TextSearch::Found(FoundIn::Index),
            false,
        ),
    ] {
        let f = fx("text-numbers", |_| {});
        let p = IxPack {
            reads_text: true,
            ..log_pack()
        };
        let s = f.open("a.idx", doc, p);
        let own = f.join(&s, "own", ParticipantKind::Person);
        index(&s);
        let out = s.purge_text(own, &PurgeText::new(text)).unwrap();
        let told = out.describe();
        println!("PURGE-TEXT numbers, {what}: {told:?}");
        assert_eq!(out.versions[0].text, want, "row: numbers, {what}");
        assert_eq!(out.versions[0].numbers, says, "row: numbers, {what}");
        let why = told.iter().any(|l| l == line);
        assert_eq!(why, says, "row: numbers, {what}: {told:?}");
    }
    let e = format!("{:?}", PurgeText::new(LOG_SECRET));
    assert!(
        !e.contains(LOG_SECRET),
        "row: a request's debug has no text"
    );
}

/// a_purge_by_text_of_a_name: what goes and what stays where a person would look. A comment goes
/// when it holds the whole text, never for a part of it; a short text has to be a word of its own.
/// Copies in other case stay, are counted, and go when asked. One too short to mean one thing is
/// refused, with nothing changed and the way out in the message. The answer names no text.
#[test]
fn a_purge_by_text_of_a_name() {
    const SAID: [&str; 10] = [
        "ask Ann",
        "Ann's plan",
        "Ann-Marie has it",
        "the Annex is closed",
        "ask Ann Example",
        "for Example this",
        "ANN decides",
        "by ann example",
        "\u{738b}\u{82b3}\u{540c}\u{610f}",
        "an example",
    ];
    // what is left of `SAID` after a purge of `text`, and its answer
    let after = |tag: &str, text: &str, any: bool| {
        let f = fx(tag, |_| {});
        let s = f.open("a.idx", &DOC.replace("|L2|", "|for Example|"), log_pack());
        let own = f.join(&s, "own", ParticipantKind::Person);
        let h = s.status().unwrap().version;
        s.name_version(own, h, "before Ann left").unwrap();
        s.write_bytes(own, DOC.as_bytes(), h).unwrap();
        index(&s);
        let on = SAID.map(|body| {
            let c = NewComment::new(NewAnchor::Doc, body);
            s.comment(own, c).unwrap().id
        });
        let out = s.purge_text(own, &PurgeText::new(text).any_case(any));
        let left: Vec<&str> = SAID
            .iter()
            .zip(on)
            .filter(|(_, t)| s.thread(own, *t, None).unwrap().comments[0].body.is_some())
            .map(|(b, _)| *b)
            .collect();
        (left, out)
    };
    let all_but = |gone: &[&str]| -> Vec<&str> {
        let kept = SAID.iter().filter(|b| !gone.contains(b));
        kept.copied().collect()
    };

    let (left, out) = after("name-short", "Ann", false);
    let out = out.unwrap();
    let gone = [
        "ask Ann",
        "Ann's plan",
        "Ann-Marie has it",
        "ask Ann Example",
    ];
    assert_eq!(left, all_but(&gone), "row: the word, not the longer one");
    assert_eq!(out.purge.counts.version_names, 1, "row: a name with it");
    assert_eq!(out.other.comments, 2, "row: the other spellings, counted");
    let told = out.describe();
    println!("PURGE-NAME the answer:\n{}", told.join("\n"));
    assert_eq!(told[0], "Removed from 4 comments and 1 version name.");
    let other = "Written differently, and not removed: 2 comments.";
    assert!(told.iter().any(|l| l == other), "row: {told:?}");
    assert!(!told.join(" ").contains("Ann"), "row: not the text itself");

    let (left, out) = after("name-any", "Ann", true);
    let gone = [&gone[..], &["ANN decides", "by ann example"]].concat();
    assert_eq!(left, all_but(&gone), "row: every spelling, when asked");
    assert_eq!(out.unwrap().other.comments, 0, "row: none is left");

    let (left, out) = after("name-whole", "Ann Example", false);
    let out = out.unwrap();
    assert_eq!(
        left,
        all_but(&["ask Ann Example"]),
        "row: not for a part of it"
    );
    assert_eq!(out.other.comments, 1, "row: \"by ann example\"");
    assert!(
        out.holding().is_empty(),
        "row: a version with \"for Example\""
    );
    let unread = "2 versions couldn't be searched, and may hold it. To be sure, delete those \
                  versions or the whole history for good.";
    assert!(
        out.describe().iter().any(|l| l == unread),
        "row: told apart"
    );

    let (left, out) = after("name-han", "\u{738b}\u{82b3}", false);
    assert_eq!(left, all_but(&[SAID[8]]), "row: two characters, anywhere");
    assert_eq!(
        out.unwrap().note,
        None,
        "row: nothing to say of its letters"
    );
    let (_, out) = after("name-accent", "Zoë", false);
    let told = out.unwrap().describe();
    assert!(
        told.last().unwrap().starts_with("Letters with accents"),
        "row: {told:?}"
    );

    for (tag, text) in [("name-one", "A"), ("name-han-one", "\u{738b}")] {
        let (left, out) = after(tag, text, false);
        let e = out.unwrap_err();
        println!("PURGE-NAME {text:?}: {e}");
        assert_eq!(e.report().id(), "MPC-E178", "row: refused: {e:?}");
        assert!(
            e.to_string().starts_with("A "),
            "row: a sentence alone: {e}"
        );
        assert!(
            e.to_string().contains("delete the comment"),
            "row: what to do"
        );
        assert_eq!(left, SAID, "row: nothing went");
    }
}

/// a_place_that_went_with_its_version_is_not_told_as_the_texts: a comment on another node of a
/// version that is deleted whole loses its copy of that node with it. The purge counts that; the
/// answer doesn't say that the comment points at something named with the text.
#[test]
fn a_place_that_went_with_its_version_is_not_told_as_the_texts() {
    let f = fx("text-places-gone", |_| {});
    let held = DOC.replace("|L2|", &format!("|{LOG_SECRET}|"));
    let s = f.open("a.idx", &held, log_pack());
    let own = f.join(&s, "own", ParticipantKind::Person);
    let at = NewAnchor::node("@n:3", None);
    let t = s.comment(own, NewComment::new(at, "this line")).unwrap().id;
    let v = s.status().unwrap().version;
    s.write_bytes(own, DOC.as_bytes(), v).unwrap();
    index(&s);
    let whole = PurgeText::new(LOG_SECRET).whole_versions(true);
    let out = s.purge_text(own, &whole).unwrap();
    let (gone, told) = (out.purge.counts.anchors, out.describe());
    println!(
        "PURGE-TEXT a place that went with its version: {gone} gone, {} told; {told:?}",
        out.places
    );
    assert_eq!(out.purged, [v], "control: the version went");
    assert_eq!(gone, 1, "control: and the comment's copy with it");
    assert_eq!(out.places, 0, "row: not counted as the text's");
    let line = |l: &String| l.contains("points at");
    assert!(!told.iter().any(line), "row: nor told: {told:?}");
    let t = s.thread(own, t, None).unwrap();
    assert_eq!(
        t.comments[0].body.as_deref(),
        Some("this line"),
        "row: it stays"
    );
}

/// a_purge_by_text_never_takes_a_version_for_a_chance_match: the few bytes of a short name turn up by
/// chance in a compressed file. Such a version isn't purged for them, also when the owner asks for
/// versions whole: it is named as not searched, with what to do to be sure.
#[test]
fn a_purge_by_text_never_takes_a_version_for_a_chance_match() {
    let packed = b"PK\x03\x04\x14\x00\x08\x9c\xff Ann \x00\xd3\x81\xfe";
    let f = fx("text-chance", |_| {});
    let s = f.open("a.idx", DOC, log_pack());
    let own = f.join(&s, "own", ParticipantKind::Person);
    let h = s.status().unwrap().version;
    let v = s.write_bytes(own, packed, h).unwrap().version;
    s.write_bytes(own, DOC.as_bytes(), v).unwrap();
    index(&s);
    assert!(
        packed.windows(3).any(|w| w == b"Ann"),
        "control: they are there"
    );
    let ask = PurgeText::new("Ann").whole_versions(true);
    let out = s.purge_text(own, &ask).unwrap();
    assert!(
        out.purged.is_empty(),
        "row: no version goes: {:?}",
        out.purged
    );
    assert!(out.holding().is_empty(), "row: nor is one said to hold it");
    assert!(
        out.not_searched().contains(&v),
        "row: named as not searched"
    );
    let mut kept = Vec::new();
    let mut read = s.read_version(own, v).unwrap().reader;
    std::io::Read::read_to_end(&mut read, &mut kept).unwrap();
    assert_eq!(kept, packed, "row: its content is whole");
    let told = out.describe().join("\n");
    assert!(told.contains("couldn't be searched"), "row: {told}");
    assert!(
        told.contains("or the whole history"),
        "row: what to do: {told}"
    );
}

/// The same for a live doc's version names: `PurgeScope::Text`.
#[test]
fn a_purge_by_text_reaches_a_live_docs_version_names() {
    let f = fx("text-live", |_| {});
    let md = Arc::new(TextFilePack::new("markdown", 1 << 20));
    let s = f.mgr.open(md, &key("a.md"), Some(b"one\n")).unwrap();
    f.host
        .rights
        .lock()
        .unwrap()
        .insert("own".into(), Rights::full().with_owner(true));
    let who = Participant::new("own", "Own", "#123456", ParticipantKind::Person, "tab");
    let own = s.join(who, Stay::Held).unwrap().conn;
    s.name_version(own, LOG_SECRET, None).unwrap();
    let before = store_hits(&f, LOG_SECRET);
    s.purge(
        own,
        PurgeRequest::new(PurgeScope::Text(LOG_SECRET.to_owned())),
    )
    .unwrap();
    let after = store_hits(&f, LOG_SECRET);
    println!("PURGE-TEXT a live doc's version name: in the store before {before}, after {after}");
    assert!(before > 0, "control: the name is stored");
    assert_eq!(after, 0, "row: the text is still in the version's name");
}

/// verb_log_purge_takes_old_addresses: where a node's address is its name, the log of the version
/// that renamed it names the old address. Once every version that had the node is purged, no byte of
/// the store holds that name, and the current version's log still reads.
#[test]
fn verb_log_purge_takes_old_addresses() {
    let f = fx("vlog-address", |_| {});
    let p = IxPack {
        verbs: index_pack::NAMED_SET,
        ..log_pack()
    };
    let old = format!("@ob:{LOG_SECRET}");
    let doc = format!("IDX\n{old}|raster|a|-|1|-|-\n@n:2|raster|b|-|1|-|-\n");
    let s = f.open("a.idx", &doc, p);
    let own = f.join(&s, "own", ParticipantKind::Person);
    let bot = f.join(&s, "bot", ParticipantKind::Agent);
    let head = s.status().unwrap().version;
    let o = call(&s, bot, &["part", "rename", &old, "@ob:Crate"]);
    assert_eq!(o.exit, 0, "control: renamed: {}", res(&o).to_json());
    let v = after_of(&o).unwrap();
    let renamed = LoggedCall::new(
        argv(&["part", "rename", &old, "@ob:Crate"]),
        vec![old.clone()],
        vec![old.clone(), "@ob:Crate".into()],
    );
    s.record_verb_log(bot, v, &VerbLog::new(Some(head), head, vec![renamed]))
        .expect("control: the log is recorded");
    s.purge(own, None).unwrap();
    let log = s.verb_log(own, v).unwrap().expect("row: its log reads").log;
    let gone = PURGED_ADDRESS;
    let want = LoggedCall::new(
        argv(&["part", "rename", gone, "@ob:Crate"]),
        vec![gone.into()],
        vec![gone.into(), "@ob:Crate".into()],
    );
    assert_eq!(log.calls, [want], "row: the call, without the old address");
    let hits = store_hits(&f, LOG_SECRET);
    println!("PURGED-ADDRESS verb log: {hits} in the store's bytes");
    assert_eq!(hits, 0, "row: the old address is gone with its versions");
}

/// verb_log_purge_removes: a purge of the version leaves no verb-log argument behind: its log
/// reads as none, and the store file holds none of its bytes. Plant: `verb-log-kept-on-purge`.
#[test]
fn verb_log_purge_removes() {
    let f = fx("vlog-purge", |_| {});
    let s = f.open("a.idx", DOC, log_pack());
    let own = f.join(&s, "own", ParticipantKind::Person);
    let bot = f.join(&s, "bot", ParticipantKind::Agent);
    let head = s.status().unwrap().version;
    let o = call(&s, bot, &["part", "set", "@n:2", "note", "x"]);
    let v = after_of(&o).unwrap();
    let log = log_of(head, LOG_SECRET);
    let recorded = s.record_verb_log(bot, v, &log).is_ok();
    let before = (
        recorded,
        s.verb_log(own, v).unwrap().is_some(),
        store_hits(&f, LOG_SECRET) > 0,
    );
    // a version on top, so v isn't the current one
    let h = s.status().unwrap().version;
    s.write_bytes(own, DOC.as_bytes(), h).unwrap();
    s.purge(own, Some(v)).unwrap();
    let after = (
        s.verb_log(own, v).unwrap().is_none(),
        store_hits(&f, LOG_SECRET),
    );
    assert_eq!(
        (before, after),
        ((true, true, true), (true, 0)),
        "verb_log_purge_removes: a purge leaves no verb-log argument behind"
    );
    println!("verb_log_purge_removes: v{v} purged, its log gone from the store file");
}

/// verb_log_erasure_removes: an erasure leaves no verb-log argument of the erased participant's
/// versions behind (its log reads as none, the store file holds none of its bytes), and keeps
/// another participant's. Plant: `verb-log-kept-on-erase`.
#[test]
fn verb_log_erasure_removes() {
    let f = fx("vlog-erase", |_| {});
    let s = f.open("a.idx", DOC, log_pack());
    let own = f.join(&s, "own", ParticipantKind::Person);
    let bot = f.join(&s, "bot", ParticipantKind::Agent);
    let other = f.join(&s, "other", ParticipantKind::Agent);
    let h1 = s.status().unwrap().version;
    let v = after_of(&call(&s, bot, &["part", "set", "@n:2", "note", "x"])).unwrap();
    let log = log_of(h1, LOG_SECRET);
    let mine = s.record_verb_log(bot, v, &log).is_ok();
    // the next verb runs on an indexed head whether or not the version's index was seeded
    index(&s);
    let h2 = s.status().unwrap().version;
    let v2 = after_of(&call(&s, other, &["part", "set", "@n:3", "note", "y"])).unwrap();
    let log2 = log_of(h2, LOG_OTHER);
    let theirs = s.record_verb_log(other, v2, &log2).is_ok();
    let before = (
        mine && theirs,
        store_hits(&f, LOG_SECRET) > 0,
        store_hits(&f, LOG_OTHER) > 0,
    );
    s.erase_participant(own, "bot", "erased-1").unwrap();
    let after = (
        s.verb_log(own, v).unwrap().is_none(),
        store_hits(&f, LOG_SECRET),
        s.verb_log(own, v2).unwrap().map(|e| e.agent),
        store_hits(&f, LOG_OTHER) > 0,
    );
    assert_eq!(
        (before, after),
        (
            (true, true, true),
            (true, 0, Some("other".to_owned()), true)
        ),
        "verb_log_erasure_removes: an erasure leaves no verb-log argument of their versions behind"
    );
    println!("verb_log_erasure_removes: v{v} erased, v{v2} kept");
}

// ---------- N-1: the verb log's table on the previous release (tools/n1/n1.sh) ----------

/// The N-1 rows' folder (`K2MB_N1_OUT`, set by tools/n1/n1.sh).
fn n1_out() -> PathBuf {
    PathBuf::from(std::env::var("K2MB_N1_OUT").expect("K2MB_N1_OUT: run by tools/n1/n1.sh"))
}

/// The N-1 store's logged versions, each made and logged by an agent of its own: the version's
/// name in the folder's files, the agent, and the argument only its log holds. A release that
/// knows the table purges the first and erases the second's agent, and keeps the third.
const N1_LOGGED: [(&str, &str, &str); 3] = [
    ("v", "bot", LOG_SECRET),
    ("e", "eve", "zq81ERASEDLOGk2"),
    ("k", "kim", LOG_OTHER),
];

/// A log as both builds write it down to compare (`tools/n1/consumer-verb-log`'s `plain`): its
/// version and agent, what its calls were made on, then a line per call.
fn n1_plain(e: &VerbLogEntry) -> String {
    let mut out = format!(
        "{} {} {:?} {}",
        e.version, e.agent, e.log.base, e.log.ran_on
    );
    for c in &e.log.calls {
        out.push_str(&format!("\n{:?} {:?} {:?}", c.argv, c.read, c.wrote));
    }
    out
}

/// n1_verb_log_producer: writes the store the previous release opens (tools/n1/n1.sh
/// `node-verb-log`): `a.idx`, a blob doc with no file, where each agent of [`N1_LOGGED`] made a
/// version with a verb and recorded its verb log, and the person `own` wrote a version on top, so
/// none of them is the head. Writes, beside the store, each version's number (`v.txt`), its log's
/// argument (`v.arg`), the version its call read (`v.base`) and its entry as it reads back
/// (`v.log`); and `head.txt` and `head.bytes`.
#[test]
#[ignore = "N-1: tools/n1/n1.sh node-verb-log"]
fn n1_verb_log_producer() {
    let out = n1_out();
    let f = fx_in(out.clone(), |_| {}, true);
    let s = f.open("a.idx", DOC, log_pack());
    let own = f.join(&s, "own", ParticipantKind::Person);
    for (name, agent, arg) in N1_LOGGED {
        let conn = f.join(&s, agent, ParticipantKind::Agent);
        let base = s.status().unwrap().version;
        let o = call(&s, conn, &["part", "set", "@n:2", "note", agent]);
        assert_eq!(
            o.exit,
            0,
            "n1_verb_log_producer: {agent}'s verb lands: {}",
            res(&o).to_json()
        );
        let v = after_of(&o).unwrap();
        s.record_verb_log(conn, v, &log_of(base, arg)).unwrap();
        assert!(
            store_hits(&f, arg) > 0,
            "{agent}'s log is in the store file"
        );
        let entry = s.verb_log(own, v).unwrap().expect("the log reads back");
        fs::write(out.join(format!("{name}.txt")), v.to_string()).unwrap();
        fs::write(out.join(format!("{name}.arg")), arg).unwrap();
        fs::write(out.join(format!("{name}.base")), base.to_string()).unwrap();
        fs::write(out.join(format!("{name}.log")), n1_plain(&entry)).unwrap();
        println!("N-1 VERB LOG this build wrote a.idx v{v}: {agent}'s verb, its log recorded");
    }
    let last = s.status().unwrap().version;
    let w = s.write_bytes(own, DOC.as_bytes(), last).unwrap();
    assert!(w.changed && w.version != last, "a version on top of them");
    let head_bytes = bytes_at(&s, own, w.version);
    fs::write(out.join("head.txt"), w.version.to_string()).unwrap();
    fs::write(out.join("head.bytes"), &head_bytes).unwrap();
    drop(s);
    f.mgr.release().unwrap();
    println!("N-1 VERB LOG this build wrote a.idx: head v{}", w.version);
}

/// n1_verb_log_after: this build on the store the previous release left (tools/n1/n1.sh
/// `node-verb-log`): the previous release's version is the head with its bytes. From a release
/// that doesn't know the table (`N1_PREV_KNOWS_VERB_LOG` 0) every log reads back as recorded; from
/// one that does (1), the version it purged and the one whose agent it erased have none, nothing
/// of either is in the store file, and the third's reads back as recorded, by its agent. Each log
/// still there then goes with its version's purge here. From v0.29.0 (`N1_PREV_029` 1) the third's
/// reads back as this build's purge of the first leaves it (v0.29.0: store/verb_logs.rs:227-259,
/// :344-357).
#[test]
#[ignore = "N-1: tools/n1/n1.sh node-verb-log"]
fn n1_verb_log_after() {
    let out = n1_out();
    let knows = match std::env::var("N1_PREV_KNOWS_VERB_LOG").as_deref() {
        Ok("1") => true,
        Ok("0") => false,
        v => panic!("N1_PREV_KNOWS_VERB_LOG: 0 or 1, not {v:?} (set by tools/n1/n1.sh)"),
    };
    let prev_029 = match std::env::var("N1_PREV_029").as_deref() {
        Ok("1") => true,
        Ok("0") => false,
        v => panic!("N1_PREV_029: 0 or 1, not {v:?} (set by tools/n1/n1.sh)"),
    };
    let num = |f: &str| -> u64 {
        fs::read_to_string(out.join(f))
            .unwrap()
            .trim()
            .parse()
            .unwrap()
    };
    let prev = num("prev.txt");
    let f = fx_in(out.clone(), |_| {}, true);
    let s = f
        .mgr
        .open_blob(Arc::new(log_pack()), &key("a.idx"), None)
        .unwrap();
    let own = f.join(&s, "own", ParticipantKind::Person);
    assert_eq!(
        s.status().unwrap().version,
        prev,
        "the previous release's version is the head"
    );
    assert_eq!(
        bytes_at(&s, own, prev),
        fs::read(out.join("prev.bytes")).unwrap(),
        "the previous release's bytes"
    );
    let mut kept = 0;
    for (name, agent, arg) in N1_LOGGED {
        let (v, base) = (num(&format!("{name}.txt")), num(&format!("{name}.base")));
        let log = entry_of(s.verb_log(own, v).unwrap());
        if knows && name != "k" {
            assert_eq!(
                (log, store_hits(&f, arg)),
                (None, 0),
                "row: v{v}'s log went with what the previous release erased"
            );
            continue;
        }
        let mut want = log_of(base, arg);
        if prev_029 {
            // as v0.29.0's purge of the first version left it, as this build's does
            for c in &mut want.calls {
                for a in c.argv.iter_mut().chain(&mut c.read).chain(&mut c.wrote) {
                    if a.as_str() == "@n:2" {
                        PURGED_ADDRESS.clone_into(a);
                    }
                }
            }
        }
        assert_eq!(
            log,
            Some((v, agent.to_owned(), want)),
            "row: v{v}'s log reads back as recorded"
        );
        s.purge(own, Some(v)).unwrap();
        assert_eq!(
            (s.verb_log(own, v).unwrap().is_none(), store_hits(&f, arg)),
            (true, 0),
            "row: v{v}'s log goes with its purge here, from the store file too"
        );
        kept += 1;
        println!("N-1 VERB LOG this build read v{v}'s log, then purged it");
    }
    assert_eq!(kept, if knows { 1 } else { 3 }, "the logs still there");
    drop(s);
    f.mgr.release().unwrap();
    println!("N-1 VERB LOG this build read the previous release's v{prev} and {kept} log(s)");
}

/// n1_verb_log_prev_store: a store the previous release made, its verb logs recorded by that
/// release, opened by this build (tools/n1/n1.sh `node-verb-log`), as a host's update does: three
/// agents' logs (one call on a given base, one on none, and a batch's) read back as they were
/// recorded and stay through a rewrite of the store; a purge of one's version and an erasure of
/// another's agent take those two, nothing of either left in the store file; and the third is whole
/// after both and after the store is opened again. So are the versions and their bytes.
#[test]
#[ignore = "N-1: tools/n1/n1.sh node-verb-log"]
fn n1_verb_log_prev_store() {
    let out = n1_out();
    let file = |f: String| fs::read_to_string(out.join(&f)).unwrap_or_else(|e| panic!("{f}: {e}"));
    let num = |name: &str| -> u64 { file(format!("{name}.txt")).trim().parse().unwrap() };
    let head = num("head");
    let check = |f: &Fx, s: &BlobSession, own: ConnId, there: [bool; 3], when: &str| {
        for (name, there) in ["v", "e", "k"].into_iter().zip(there) {
            let v = num(name);
            assert_eq!(
                s.verb_log(own, v).unwrap().map(|e| n1_plain(&e)),
                there.then(|| file(format!("{name}.log"))),
                "row: {when}, the log the previous release recorded for v{v}"
            );
            assert_eq!(
                store_hits(f, &file(format!("{name}.arg"))) > 0,
                there,
                "row: {when}, v{v}'s log in the store file"
            );
        }
        assert_eq!(s.status().unwrap().version, head, "row: {when}, the head");
        assert_eq!(
            bytes_at(s, own, head),
            fs::read(out.join("head.bytes")).unwrap(),
            "row: {when}, the head's bytes"
        );
        println!("N-1 VERB LOG this build, {when}: the previous release's logs there {there:?}");
    };
    let open = |f: &Fx| {
        let s = f
            .mgr
            .open_blob(Arc::new(log_pack()), &key("a.idx"), None)
            .expect("row: this build opens the previous release's doc");
        let own = f.join(&s, "own", ParticipantKind::Person);
        (s, own)
    };
    let f = fx_in(out.clone(), |_| {}, true);
    let (s, own) = open(&f);
    check(&f, &s, own, [true, true, true], "as the update finds them");
    f.store.rewrite_file().expect("row: the rewrite");
    check(&f, &s, own, [true, true, true], "after a rewrite");
    s.purge(own, Some(num("v"))).expect("row: the purge of v");
    check(&f, &s, own, [false, true, true], "after a purge of v");
    s.erase_participant(own, "eve", "erased-n1")
        .expect("row: the erasure of eve");
    check(&f, &s, own, [false, false, true], "after an erasure of eve");
    drop(s);
    f.mgr.release().unwrap();
    drop(f);
    let f = fx_in(out.clone(), |_| {}, true);
    let (s, own) = open(&f);
    check(&f, &s, own, [false, false, true], "opened again");
    drop(s);
    f.mgr.release().unwrap();
}
