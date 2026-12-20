//! Attributes a pack leaves out of its index (`docs/SESSIONS.md`, "Attributes left out"):
//! `BlobPack::attr_defaults` fills them in where a node is read and where an edit's result shows
//! a changed one, says which it filled in, and stores nothing. On the index test pack
//! ([`index_pack`]). Public API only.
//!
//! Each row names the plant (`MPC_INDEX_MUTANT`) it catches; the plants part runs each alone.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

mod index_pack;
use index_pack::{IxPack, BATCH_SET};

use k2_mpc_base::blob::{BlobConfig, BlobStore};
use k2_mpc_base::differential::under_env_index_mutant;
use k2_mpc_base::errors::Value;
use k2_mpc_base::index::{AttrDefault, AttrValue, IndexView};
use k2_mpc_base::session::{
    AuditEvent, BlobSession, Config, ConnId, Host, Participant, ParticipantKind, Rights,
    SessionManager, Stay,
};
use k2_mpc_base::store::{DocKey, DocStore, VersionId};
use k2_mpc_base::tools::{ToolOptions, ToolOutput};

/// A line's `note` is `plain` and its `label` its name, unless the file says otherwise; only a
/// line with a `tag` has a `grade`.
const DEFAULTS: &[AttrDefault] = &[
    AttrDefault::new("note", AttrValue::Is("plain")),
    AttrDefault::new("label", AttrValue::NodeName),
    AttrDefault::new("grade", AttrValue::Is("1")).when_has("tag"),
];

struct AnyHost;

impl Host for AnyHost {
    fn rights(&self, _who: &Participant, _key: &DocKey) -> Rights {
        Rights::full()
    }
    fn now_ms(&self) -> u64 {
        1_000_000
    }
    fn on_event(&self, _ev: &AuditEvent) {}
}

struct Fx {
    dir: PathBuf,
    mgr: SessionManager,
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn fx(tag: &str) -> Fx {
    static N: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "k2mb-ixdef-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let store = Arc::new(DocStore::open(dir.join("docs.redb")).unwrap());
    let blobs = BlobStore::open(
        store.clone(),
        dir.join("blobs"),
        BlobConfig::default(),
        Arc::new(|| 1_000_000),
    )
    .unwrap();
    let mgr = SessionManager::new(store, Arc::new(AnyHost), Config::default())
        .with_blob_store(Arc::new(blobs));
    Fx { dir, mgr }
}

/// `Door` has no note, `Wall` one that says what the default would, `Gate` one of its own and a
/// tag.
const DOC: &str = "IDX\n@n:1|line|Door|-|1|-|door|-\n@n:2|line|Wall|-|1|-|wall|plain\n\
                   @n:3|line|Gate|-|1|-|gate|red|T\n";

fn open(f: &Fx, name: &str, defaults: &'static [AttrDefault]) -> (Arc<BlobSession>, ConnId) {
    let pack = IxPack {
        verbs: BATCH_SET,
        merge: true,
        line_merge: true,
        defaults,
        ..IxPack::default()
    };
    let key = DocKey {
        space: "ws".into(),
        path: name.into(),
    };
    let s = f
        .mgr
        .open_blob(Arc::new(pack), &key, Some(&mut DOC.as_bytes()))
        .unwrap();
    // none is due for bytes another doc here had indexed: the two share the row
    if let Some(j) = s.index_job(None).unwrap() {
        j.run().unwrap();
    }
    let bot = Participant::new("bot", "bot", "#123456", ParticipantKind::Agent, "cli");
    let c = s.join(bot, Stay::Held).unwrap().conn;
    (s, c)
}

fn argv(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| (*s).to_owned()).collect()
}

fn call(s: &BlobSession, c: ConnId, a: &[&str]) -> ToolOutput {
    s.run_tool(c, &argv(a), &ToolOptions::new().result_json(true))
        .unwrap()
}

/// The show verb's nodes: each one's `attrs` and `attrs_default`, as JSON.
fn shown(s: &BlobSession, c: ConnId, keys: &[&str]) -> Vec<(String, Option<String>)> {
    let r = s.index_nodes(c, &argv(keys), None, 0).unwrap();
    r.nodes
        .iter()
        .flatten()
        .map(|n| {
            let one = argv(&[n.node.key.as_str()]);
            let whole = s.index_nodes(c, &one, None, 0).unwrap().to_json(&one);
            let attrs = format!("{:?}", n.node.attrs);
            let named = whole
                .split_once("\"attrs_default\":")
                .map(|(_, t)| t[..=t.find(']').unwrap()].to_owned());
            (attrs, named)
        })
        .collect()
}

/// defaults_fill_a_node_read: a node reads with what its pack left out, and says which those
/// are; a value the file itself gives that equals the default isn't among them, so the two can
/// still be told apart. A pack that declares none reads as before, with no such field.
/// Plants: `defaults-not-filled`, `defaults-not-named`.
#[test]
fn defaults_fill_a_node_read() {
    under_env_index_mutant(|| {
        let f = fx("show");
        let keys = ["@n:1", "@n:2", "@n:3"];
        let (s, c) = open(&f, "a.idx", DEFAULTS);
        let with = shown(&s, c, &keys);
        let (s, c) = open(&f, "b.idx", &[]);
        let without = shown(&s, c, &keys);
        let row = |a: &str, d: Option<&str>| (a.to_owned(), d.map(str::to_owned));
        assert_eq!(
            with,
            [
                row(
                    r#"{"label": "Door", "note": "plain"}"#,
                    Some(r#"["label","note"]"#)
                ),
                row(
                    r#"{"label": "Wall", "note": "plain"}"#,
                    Some(r#"["label"]"#)
                ),
                row(
                    r#"{"grade": "1", "label": "Gate", "note": "red", "tag": "T"}"#,
                    Some(r#"["grade","label"]"#)
                ),
            ],
            "defaults_fill_a_node_read: what was left out is shown, and named"
        );
        assert_eq!(
            without,
            [
                row("{}", None),
                row(r#"{"note": "plain"}"#, None),
                row(r#"{"note": "red", "tag": "T"}"#, None),
            ],
            "defaults_fill_a_node_read: a pack with none reads as before"
        );
    });
}

/// The changed unit's `before` and `after` of `field`.
fn unit(o: &ToolOutput, field: &str) -> Option<(String, String)> {
    let json = |v: Option<&Value>| v.map(Value::to_json).unwrap_or_default();
    let Some(Value::List(units)) = o.result()?.get("changed")?.get("units") else {
        return None;
    };
    units
        .iter()
        .find(|u| u.get("field").and_then(Value::as_str) == Some(field))
        .map(|u| (json(u.get("before")), json(u.get("after"))))
}

/// defaults_show_in_an_edit: an edit's result shows a side that has none stored as the default,
/// except where the edit sets the very value the default is: then the empty side stays empty,
/// since the change is that it was set. Undo shows the same the other way round.
#[test]
fn defaults_show_in_an_edit() {
    let f = fx("edit");
    let (s, c) = open(&f, "a.idx", DEFAULTS);
    let red = call(&s, c, &["part", "set", "@n:1", "note", "red"]);
    let undo = s
        .run_revert(
            c,
            k2_mpc_base::session::RevertWhat::Undo,
            &[],
            &ToolOptions::new().result_json(true),
        )
        .unwrap();
    let same = call(&s, c, &["part", "set", "@n:1", "note", "plain"]);
    let name = call(&s, c, &["part", "set", "@n:1", "tag", "T"]);
    let pair = |b: &str, a: &str| Some((b.to_owned(), a.to_owned()));
    assert_eq!(
        [
            unit(&red, "attrs.note"),
            unit(&undo, "attrs.note"),
            unit(&same, "attrs.note"),
            unit(&name, "attrs.tag"),
        ],
        [
            pair("\"plain\"", "\"red\""),
            pair("\"red\"", "\"plain\""),
            pair("null", "\"plain\""),
            pair("null", "\"T\""),
        ],
        "defaults_show_in_an_edit: each side as the node reads"
    );
}

/// defaults_are_never_stored: the row a pack with defaults had stored is the one a pack with none
/// reads: the index itself, its hashes and a diff are the same with and without the declaration.
#[test]
fn defaults_are_never_stored() {
    let f = fx("stored");
    let run = |name: &str, d: &'static [AttrDefault]| -> (IndexView, IndexView, String) {
        let (s, c) = open(&f, name, d);
        let v1 = s.index_view(None).unwrap();
        call(&s, c, &["part", "set", "@n:1", "note", "plain"]);
        call(&s, c, &["part", "set", "@n:2", "note", "-"]);
        let v3: VersionId = s.status().unwrap().version;
        assert_eq!(v3, 3, "setup: two edits");
        let v = s.index_view(None).unwrap();
        (v1, v, s.index_diff(c, 1, v3).unwrap().to_json())
    };
    let (with, without) = (run("a.idx", DEFAULTS), run("b.idx", &[]));
    assert_eq!(
        with, without,
        "defaults_are_never_stored: the same index, hashes and diff"
    );
    assert!(
        with.0.nodes[0].attrs.is_empty() && with.2.matches("attrs.note").count() == 2,
        "defaults_are_never_stored: nothing filled in, both changes in the diff: {}",
        with.2
    );
}
