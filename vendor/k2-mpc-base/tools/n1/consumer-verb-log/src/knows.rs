//! A release that knows the verb log's table: this build's logs read, kept and erased by it, and
//! logs of its own for this build to read (`main.rs`).
use std::fs;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use k2_mpc_base::index::{
    Digest, DraftNode, IndexDraft, IndexLimits, IndexRefused, IndexSpec, IndexVerbs,
};
use k2_mpc_base::parity::PersonAction;
use k2_mpc_base::session::{
    BlobPack, BlobPlan, BlobSession, BlobVerb, BlobVerbCtx, BlobVerbOut, BlobVerbRefused, ConnId,
    ParticipantKind, VerbInput, VerbMerge,
};
use k2_mpc_base::store::{DocStore, LoggedCall, VerbLog, VerbLogEntry};
use k2_mpc_base::tools::ToolOptions;

use crate::{bytes_at, join, key, num, open};

/// A log as both builds write it down to compare: its version and agent, what its calls were made
/// on, then a line per call (its words, what it read, what it wrote).
fn plain(e: &VerbLogEntry) -> String {
    let mut out = format!("{} {} {:?} {}", e.version, e.agent, e.log.base, e.log.ran_on);
    for c in &e.log.calls {
        out.push_str(&format!("\n{:?} {:?} {:?}", c.argv, c.read, c.wrote));
    }
    out
}

/// This build's three logs on this release: read, kept by a rewrite, and gone with what a purge
/// and an erasure take.
pub fn keeps_and_erases(dir: &Path, store: &DocStore, s: &BlobSession, own: ConnId) {
    let file = |f: String| fs::read_to_string(dir.join(&f)).unwrap_or_else(|e| panic!("{f}: {e}"));
    // the previous release is v0.29.0 or later (N1_PREV_029, set by tools/n1/n1.sh)
    let prev_029 = match std::env::var("N1_PREV_029").as_deref() {
        Ok("1") => true,
        Ok("0") => false,
        v => panic!("N1_PREV_029: 0 or 1, not {v:?} (set by tools/n1/n1.sh)"),
    };
    // after its purge of v, a v0.29.0 or later release's logs read as this build's do
    // (v0.29.0: store/verb_logs.rs:227-259, :344-357, index/mod.rs:297)
    let purged_v = std::cell::Cell::new(false);
    // version `name`'s log reads as recorded, or (`there` false) isn't there, nor in the file
    let log = |name: &str, there: bool, when: &str| {
        let v = num(dir, &format!("{name}.txt"));
        let got = s.verb_log(own, v).unwrap().map(|e| plain(&e));
        let mut want = there.then(|| file(format!("{name}.log")));
        if prev_029 && purged_v.get() {
            want = want.map(|w| w.replace("\"@n:2\"", "\"@purged\""));
        }
        assert_eq!(got, want, "row: {when}, v{v}'s log");
        let arg = file(format!("{name}.arg"));
        let held = fs::read(dir.join("docs.redb")).unwrap();
        let held = held.windows(arg.len()).any(|w| w == arg.as_bytes());
        assert_eq!(held, there, "row: {when}, v{v}'s log in the store file");
    };
    let all = |there: [bool; 3], when: &str| {
        for (name, there) in ["v", "e", "k"].into_iter().zip(there) {
            log(name, there, when);
        }
        println!("N-1 VERB LOG {when}: the logs there {there:?}");
    };
    all([true, true, true], "as this build wrote them");
    store
        .rewrite_file()
        .unwrap_or_else(|e| panic!("row: the previous release rewrites the store: {e:?}"));
    all([true, true, true], "after its rewrite");
    s.purge(own, Some(num(dir, "v.txt")))
        .unwrap_or_else(|e| panic!("row: the previous release purges v: {e:?}"));
    purged_v.set(true);
    all([false, true, true], "after its purge of v");
    s.erase_participant(own, "eve", "erased-n1")
        .unwrap_or_else(|e| panic!("row: the previous release erases eve: {e:?}"));
    all([false, false, true], "after its erasure of eve");
}

/// A file type with one verb that keeps a verb log: `IDX` files, one line per node
/// (`key|kind|name|parent|visible|text|content|note`), `#` lines none.
struct Parts;

const PARTS: IndexVerbs = IndexVerbs::new("part list", "part show", "part diff", "part blame", None);

static VERBS: &[BlobVerb] = &[BlobVerb::edit(
    "part note",
    "KEY TEXT",
    &[PersonAction::Rewrite],
    VerbMerge::Pack,
    VerbInput::Whole,
    part_note,
)
.with_word("noted")];

/// `KEY TEXT`: the line's last field set.
fn part_note(
    _: &BlobVerbCtx<'_>,
    src: &mut dyn Read,
    args: &[String],
) -> Result<BlobVerbOut, BlobVerbRefused> {
    let [key, text] = args else {
        return Err(BlobVerbRefused::usage("KEY TEXT"));
    };
    let mut b = String::new();
    src.read_to_string(&mut b)
        .map_err(|e| BlobVerbRefused::usage(format!("reading: {e}")))?;
    let mut at = 0;
    for l in b.split_inclusive('\n') {
        let line = l.trim_end_matches('\n');
        if line.split('|').next() == Some(key) {
            let old = line.rfind('|').expect("a node's line has fields") + 1;
            let plan = BlobPlan::new().span(
                (at + old) as u64,
                (line.len() - old) as u64,
                text.as_bytes().to_vec(),
            );
            return Ok(BlobVerbOut::edit(plan, format!("noted {key}\n")).touching(key.as_str()));
        }
        at += l.len();
    }
    Err(BlobVerbRefused::usage(format!("{key}: no such part")))
}

impl BlobPack for Parts {
    fn index_spec(&self) -> Option<IndexSpec> {
        Some(IndexSpec::new("idx", 1, &PARTS))
    }
    fn index(
        &self,
        src: &mut dyn Read,
        _size: u64,
        _limits: &IndexLimits,
    ) -> Result<IndexDraft, IndexRefused> {
        let mut b = String::new();
        src.read_to_string(&mut b).map_err(IndexRefused::Read)?;
        let mut lines = b.lines();
        if lines.next() != Some("IDX") {
            return Err(IndexRefused::Unsupported);
        }
        let mut d = IndexDraft::new("fmt-1");
        for l in lines.filter(|l| !l.starts_with('#')) {
            let f: Vec<&str> = l.split('|').collect();
            let mut n = DraftNode::new(f[1], f[2], Digest::of(l.as_bytes()));
            n.key = Some(f[0].to_owned());
            n.parent = (f[3] != "-").then(|| f[3].parse().unwrap());
            n.visible = f[4] == "1";
            d.nodes.push(n);
        }
        Ok(d)
    }
    fn can_merge(&self) -> bool {
        true
    }
    fn verbs(&self) -> &'static [BlobVerb] {
        VERBS
    }
    fn keeps_verb_log(&self) -> bool {
        true
    }
}

const DOC: &str = "IDX\n#attr a=0123456789\n@n:1|layer|Walls|-|1|-|-|-\n#attr b=0123456789\n\
                   @n:2|line|L2|0|1|-|-|-\n#attr c=0123456789\n@n:3|line|L3|0|1|-|-|-\n";

/// A store of this release's own in `dir`, new: three agents' verbs on `a.idx`, each with its log,
/// and a person's version on top, with the files `main.rs` names beside it.
pub fn produce(dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    let (_store, m) = open(dir, 1_930_000_000_000);
    let s = m
        .open_blob(Arc::new(Parts), &key("a.idx"), Some(&mut DOC.as_bytes()))
        .unwrap();
    if let Some(j) = s.index_job(None).unwrap() {
        j.run().unwrap();
    }
    let own = join(&s, "own", ParticipantKind::Person);
    let call = |argv: &[&str], read: &[&str], wrote: &[&str]| {
        let own = |a: &[&str]| a.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        LoggedCall::new(own(argv), own(read), own(wrote))
    };
    for (name, agent, arg) in [
        ("v", "bot", "zq82PURGEDk4"),
        ("e", "eve", "zq82ERASEDk2"),
        ("k", "kim", "zq82KEPTk7"),
    ] {
        let c = join(&s, agent, ParticipantKind::Agent);
        let on = s.status().unwrap().version;
        let argv = ["part", "note", "@n:2", agent].map(str::to_owned);
        let o = s
            .run_tool(c, &argv, &ToolOptions::new().result_json(true))
            .unwrap_or_else(|e| panic!("{agent}'s verb runs: {e:?}"));
        assert_eq!(o.exit, 0, "{agent}'s verb lands: {o:?}");
        let v = s.status().unwrap().version;
        assert_ne!(v, on, "{agent}'s verb made a version");
        // one call on a given base; one on none; and a batch's, with what it read and an
        // argument that isn't plain ASCII
        let log = match name {
            "v" => VerbLog::new(Some(on), on, vec![call(&["part", "note", "@n:2", arg], &["@n:2"], &["@n:2"])]),
            "e" => VerbLog::new(None, on, vec![call(&["part", "note", "@n:2", arg], &[], &["@n:2"])]),
            _ => VerbLog::new(
                Some(on),
                on,
                vec![
                    call(&["part", "note", "@n:2", arg], &["@n:1", "@n:2"], &["@n:2"]),
                    call(&["part", "note", "@n:3", "a \"quoted\" ni\u{f1}o\n"], &["@n:3"], &["@n:3"]),
                ],
            ),
        };
        s.record_verb_log(c, v, &log)
            .unwrap_or_else(|e| panic!("{agent}'s log is recorded: {e:?}"));
        let entry = s.verb_log(own, v).unwrap().expect("the log reads back");
        fs::write(dir.join(format!("{name}.txt")), v.to_string()).unwrap();
        fs::write(dir.join(format!("{name}.arg")), arg).unwrap();
        fs::write(dir.join(format!("{name}.log")), plain(&entry)).unwrap();
        println!("N-1 VERB LOG the previous release wrote a.idx v{v}: {agent}'s verb, its log recorded");
    }
    let last = s.status().unwrap().version;
    let w = s.write_bytes(own, DOC.as_bytes(), last).unwrap();
    assert!(w.changed, "a version on top of them");
    fs::write(dir.join("head.txt"), w.version.to_string()).unwrap();
    fs::write(dir.join("head.bytes"), bytes_at(&s, own, w.version)).unwrap();
    drop(s);
    m.release().unwrap();
    println!("N-1 VERB LOG PREVIOUS RELEASE PRODUCED");
}
