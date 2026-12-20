//! The index: a sidecar in the kit's structure index (through a blob session), a folder of
//! sidecars as photo nodes, and pairing images with sidecars.

mod support;

use std::collections::HashMap;
use std::io::Read;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use k2_mpc_base::blob::{BlobConfig, BlobStore};
use k2_mpc_base::index::{IndexLimits, IndexRefused, IndexStatus, IndexView, KeyClass};
use k2_mpc_base::session::{
    AgentWrites, AuditEvent, BlobPack, BlobSession, Config, Host, Participant, ParticipantKind,
    Rights, SessionManager, Stay,
};
use k2_mpc_base::store::{DocKey, DocStore};
use k2_mpc_xmp::index::{index_file, index_folder, pair, Naming};
use k2_mpc_xmp::model::Model;
use k2_mpc_xmp::pack::XmpPack;
use k2_mpc_xmp::verbs::{edit, Op};
use k2_mpc_xmp::xmp::{Limits, Packet};
use support::{plain, rich, P};

struct TestHost {
    rights: Mutex<HashMap<String, Rights>>,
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
        1_000_000
    }
    fn on_event(&self, _ev: &AuditEvent) {}
}

struct Fx {
    dir: PathBuf,
    host: Arc<TestHost>,
    mgr: SessionManager,
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn fx(tag: &str) -> Fx {
    static N: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "k2xmp-index-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let host = Arc::new(TestHost {
        rights: Mutex::new(HashMap::new()),
    });
    let store = Arc::new(DocStore::open(dir.join("docs.redb")).unwrap());
    let blobs = Arc::new(
        BlobStore::open(
            store.clone(),
            dir.join("blobs"),
            BlobConfig::default(),
            Arc::new(|| 1_000_000),
        )
        .unwrap(),
    );
    let mgr = SessionManager::new(store, host.clone(), Config::default()).with_blob_store(blobs);
    Fx { dir, host, mgr }
}

fn open(f: &Fx, bytes: &[u8]) -> Arc<BlobSession> {
    let key = DocKey {
        space: "ws".into(),
        path: "IMG_0001.xmp".into(),
    };
    f.mgr
        .open_blob(Arc::new(XmpPack::default()), &key, Some(&mut &bytes[..]))
        .unwrap()
}

fn indexed(s: &BlobSession) -> IndexView {
    let st = s
        .index_job(None)
        .unwrap()
        .expect("a job is due")
        .run()
        .expect("the job records");
    assert!(matches!(st, IndexStatus::Ready { .. }), "{st:?}");
    s.index_view(None).unwrap()
}

#[test]
fn a_sidecar_indexes_through_the_kit() {
    let f = fx("one");
    let s = open(&f, &plain(&rich()));
    let v = indexed(&s);
    let photo = &v.nodes[0];
    assert_eq!(photo.kind, "photo");
    assert_eq!(photo.name, "IMG_0001.CR3");
    let a = |k: &str| photo.attrs.get(k).map(String::as_str);
    assert_eq!(a("rating"), Some("3"));
    assert_eq!(a("label"), Some("Red"));
    assert_eq!(a("keyword_count"), Some("3"));
    assert_eq!(a("keywords"), Some("a & b, alpha, beta"));
    assert_eq!(a("title"), Some("A title"));
    assert_eq!(a("caption"), Some("A caption"));
    assert_eq!(a("process_version"), Some("11.0"));
    assert_eq!(
        a("develop"),
        Some("exposure=+0.30 contrast=-12 temperature=5200 tint=+4")
    );
    assert_eq!(a("crop"), Some("no"));
    assert_eq!(a("raw_file"), Some("IMG_0001.CR3"));
    assert_eq!(
        photo
            .fingerprint
            .weak
            .get("document_id")
            .map(String::as_str),
        Some("xmp.did:0001")
    );
    let kinds = |k: &str| v.nodes.iter().filter(|n| n.kind == k).count();
    assert_eq!(kinds("keyword"), 3);
    assert_eq!(kinds("keyword_path"), 2);
    assert_eq!(
        kinds("namespace"),
        2,
        "the unknown one and media management"
    );
    let dev: Vec<&str> = v
        .nodes
        .iter()
        .filter(|n| n.kind == "develop")
        .map(|n| n.name.as_str())
        .collect();
    for d in [
        "exposure",
        "contrast",
        "white_balance",
        "crop",
        "tone_curve",
        "process",
    ] {
        assert!(dev.contains(&d), "{d} in {dev:?}");
    }
    let wb = v.nodes.iter().find(|n| n.name == "white_balance").unwrap();
    assert_eq!(wb.key.as_str(), "@dv:white_balance");
    assert_eq!(wb.key_class, KeyClass::Native);
    assert_eq!(
        wb.attrs.get("temperature").map(String::as_str),
        Some("5200")
    );
    assert_eq!(
        wb.attrs.get("white_balance").map(String::as_str),
        Some("As Shot")
    );
    // a carried namespace shows its URI and count, never its values
    let ns = v
        .nodes
        .iter()
        .find(|n| n.name == "http://example.com/ns/unknown/1.0/")
        .unwrap();
    assert_eq!(ns.attrs.get("properties").map(String::as_str), Some("6"));
    assert!(ns.text.is_none());
    for n in &v.nodes {
        for val in n.attrs.values() {
            assert!(!val.contains("fish & chips"), "a carried value leaked");
        }
    }
}

#[test]
fn keyword_keys_follow_the_keyword() {
    let f = fx("kw");
    let one = plain(&[P::Bag("dc", "subject", vec!["sea".into(), "sky".into()])]);
    let s = open(&f, &one);
    let v1 = indexed(&s);
    let key = |v: &IndexView, n: &str| {
        v.nodes
            .iter()
            .find(|x| x.name == n)
            .map(|x| x.key.as_str().to_owned())
    };
    let sea = key(&v1, "sea").unwrap();
    assert!(sea.starts_with("@kw:"));
    let r = k2_mpc_xmp::index::index_file(
        &plain(&[P::Bag("dc", "subject", vec!["sea".into()])]),
        &Limits::default(),
        &IndexLimits::new(1000, 64, 1 << 20, 4096),
    )
    .unwrap();
    assert!(r
        .nodes
        .iter()
        .any(|n| n.key.as_deref() == Some(sea.as_str())));
}

/// A default build writes: the pack lets agents write and merges an
/// app's save, and an agent's verb edit goes through the kit's blob session as a new version,
/// which the index then reads.
#[test]
fn an_agent_writes_through_the_kit_in_a_default_build() {
    let p = XmpPack::default();
    assert_eq!(p.agent_writes(), AgentWrites::Allowed);
    assert!(p.can_merge());
    assert!(p.index_spec().is_some());

    let f = fx("agent");
    let before = plain(&rich());
    let s = open(&f, &before);
    f.host
        .rights
        .lock()
        .unwrap()
        .insert("bot".into(), Rights::editor());
    let agent = s
        .join(
            Participant::new("bot", "bot", "#000000", ParticipantKind::Agent, "cli"),
            Stay::Held,
        )
        .unwrap()
        .conn;
    let v = s.status().unwrap().version;
    let edited = edit(&before, &[Op::Rating(5)], &[], &Limits::default()).expect("edits");
    let w = s
        .write_bytes(agent, &edited, v)
        .expect("an agent's write is taken");
    assert!(w.changed);
    let mut now = Vec::new();
    s.read(agent).unwrap().reader.read_to_end(&mut now).unwrap();
    assert_eq!(now, edited);
    let m = Model::of(&Packet::parse(&now, &Limits::default()).unwrap());
    assert_eq!(m.rating(), Some(5));
    let view = indexed(&s);
    assert_eq!(
        view.nodes[0].attrs.get("rating").map(String::as_str),
        Some("5")
    );
}

#[test]
fn unreadable_and_oversized_sidecars_are_refused_with_fixed_text() {
    let l = IndexLimits::new(1000, 64, 1 << 20, 4096);
    let bad = b"<x:xmpmeta xmlns:x='adobe:ns:meta/'><secret-word></x:xmpmeta>";
    match index_file(bad, &Limits::default(), &l) {
        Err(IndexRefused::Unreadable { why }) => assert!(!why.contains("secret"), "{why}"),
        r => panic!("{r:?}"),
    }
    assert!(matches!(
        index_file(b"<a/>", &Limits::default(), &l),
        Err(IndexRefused::Unsupported)
    ));
    let few = IndexLimits::new(3, 64, 1 << 20, 4096);
    assert!(matches!(
        index_file(&plain(&rich()), &Limits::default(), &few),
        Err(IndexRefused::TooManyNodes { .. })
    ));
    let pack = XmpPack {
        limits: Limits {
            max_bytes: 64,
            ..Limits::default()
        },
    };
    let big = plain(&rich());
    assert!(matches!(
        pack.index(&mut &big[..], big.len() as u64, &l),
        Err(IndexRefused::Unreadable { .. })
    ));
}

#[test]
fn a_folder_indexes_as_photos_keyed_by_path() {
    let l = IndexLimits::new(1000, 64, 1 << 20, 4096);
    let a = plain(&rich());
    let b = plain(&[P::S("xmp", "Rating", "5".into())]);
    let bad = b"not xml".to_vec();
    let d = index_folder(
        &[
            ("b/IMG_2.xmp".into(), b),
            ("IMG_1.xmp".into(), a),
            ("IMG_3.xmp".into(), bad),
        ],
        &Limits::default(),
        &l,
    )
    .unwrap();
    assert_eq!(d.nodes.len(), 4);
    assert_eq!(d.nodes[0].kind, "folder");
    let names: Vec<&str> = d.nodes[1..].iter().map(|n| n.name.as_str()).collect();
    assert_eq!(names, vec!["IMG_1.xmp", "IMG_3.xmp", "b/IMG_2.xmp"]);
    assert_eq!(d.nodes[1].attrs.get("rating"), Some("3"));
    assert_eq!(d.nodes[3].attrs.get("rating"), Some("5"));
    assert!(d.nodes[2].flags.contains("unreadable"));
    for n in &d.nodes[1..] {
        assert_eq!(n.parent, Some(0));
        assert!(n.key.as_deref().unwrap().starts_with("@ph:"));
    }
    // the same path, the same key
    let again = index_folder(&[("IMG_1.xmp".into(), plain(&[]))], &Limits::default(), &l).unwrap();
    assert_eq!(again.nodes[1].key, d.nodes[1].key);
}

#[test]
fn pairing_under_both_naming_styles() {
    let p = pair(&[
        "IMG_0001.CR3",
        "IMG_0001.JPG",
        "IMG_0001.xmp",
        "IMG_0001.JPG.xmp",
        "IMG_0002.NEF",
        "IMG_0002.NEF.xmp",
        "IMG_0003.jpg",
        "IMG_0003.XMP",
        "IMG_0004.ARW",
        "lonely.xmp",
        "notes.txt",
    ]);
    let get = |img: &str| {
        p.photos
            .iter()
            .find(|x| x.image == img)
            .unwrap()
            .sidecar
            .clone()
    };
    assert_eq!(
        get("IMG_0001.CR3"),
        Some(("IMG_0001.xmp".into(), Naming::Stem))
    );
    assert_eq!(
        get("IMG_0001.JPG"),
        Some(("IMG_0001.JPG.xmp".into(), Naming::Full))
    );
    assert_eq!(
        get("IMG_0002.NEF"),
        Some(("IMG_0002.NEF.xmp".into(), Naming::Full))
    );
    assert_eq!(
        get("IMG_0003.jpg"),
        Some(("IMG_0003.XMP".into(), Naming::Stem))
    );
    assert_eq!(get("IMG_0004.ARW"), None);
    assert_eq!(p.orphans, vec!["lonely.xmp".to_owned()]);
    assert_eq!(p.photos.len(), 5, "notes.txt is not an image");
    // a stem shared by a JPEG and a raw: the raw owns the stem sidecar, the JPEG has none
    let q = pair(&["A.jpg", "A.dng", "A.xmp"]);
    let s = |img: &str| {
        q.photos
            .iter()
            .find(|x| x.image == img)
            .unwrap()
            .sidecar
            .clone()
    };
    assert_eq!(s("A.dng"), Some(("A.xmp".into(), Naming::Stem)));
    assert_eq!(s("A.jpg"), None);
}
