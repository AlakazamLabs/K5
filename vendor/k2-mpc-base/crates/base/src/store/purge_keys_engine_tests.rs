//! What each engine's state keeps of a deleted map key (`session/purge_keys_tests.rs` for the
//! purge): the standard engine keeps the name of every key a map ever held; the native engine's
//! rows are below. A host opens no structured doc on the native engine (`MPC-E162`): these rows
//! reach one through the adapter's test-only structured constructor, as
//! `native_structured_tests.rs` does.

use crate::doc::{ClientId, Doc, Edit};
use crate::elem::{Anchor, Applied, Facet, Key, ListOp, MapOp, Value};
use crate::schema::{Kind, Schema};

const SM: Schema = Schema {
    name: "t",
    roots: &[("l", Kind::MovableList), ("m", Kind::Map)],
};

const C: ClientId = 2;
const GONE_KEY: &str = "qfieldgonemarkq";
const GONE_VALUE: &str = "qvaluegonemarkq";
const KEPT_KEY: &str = "qfieldkeptmarkq";

fn map(ops: Vec<MapOp>) -> Edit {
    Edit::Map {
        root: "m".into(),
        ops,
    }
}

fn set(key: &str, v: &str) -> MapOp {
    MapOp::Set {
        key: key.into(),
        value: Value::Str(v.into()),
    }
}

/// Both keys set, then the one that goes deleted.
fn script(d: &mut Doc) {
    d.edit_applied(
        C,
        &[map(vec![set(GONE_KEY, GONE_VALUE), set(KEPT_KEY, "v")])],
    )
    .unwrap();
    d.edit_applied(
        C,
        &[map(vec![MapOp::Delete {
            key: GONE_KEY.into(),
        }])],
    )
    .unwrap();
}

fn holds(b: &[u8], mark: &str) -> bool {
    b.windows(mark.len()).any(|w| w == mark.as_bytes())
}

/// The standard engine: its state keeps the deleted key's name (garbage collection takes the
/// value, never the name: a deleted key stays with its name), so a purge of the whole history
/// rebuilds such a doc.
#[test]
fn the_standard_engine_keeps_a_deleted_keys_name() {
    let mut d = Doc::new(SM).unwrap();
    script(&mut d);
    let s = d.encode_state().unwrap();
    assert!(
        holds(&s, GONE_KEY),
        "row: the standard engine's state keeps the name"
    );
    assert!(
        !holds(&s, GONE_VALUE),
        "row: and not the value (garbage collection)"
    );
}

/// The rebuild: the live content alone (the same entries and winners, a list's elements in their
/// order), no deleted key's name, and the state's own check finds it only before.
#[test]
fn a_rebuilt_doc_holds_its_live_content_alone() {
    let mut d = Doc::new(SM).unwrap();
    let list = |ops| Edit::List {
        root: "l".into(),
        ops,
    };
    let ins = |k: &str, at| ListOp::Insert {
        key: Key::new(k).unwrap(),
        at,
        value: Value::Str(k.into()),
    };
    d.edit_applied(
        C,
        &[list(vec![ins("a", Anchor::Start), ins("b", Anchor::End)])],
    )
    .unwrap();
    d.edit_applied(
        C,
        &[list(vec![ListOp::Move {
            key: Key::new("a").unwrap(),
            to: Anchor::End,
        }])],
    )
    .unwrap();
    script(&mut d);
    assert!(
        d.holds_key(&[GONE_KEY]).unwrap(),
        "control: the state holds it"
    );
    let r = d.rebuilt().unwrap();
    let s = r.encode_state().unwrap();
    assert!(!holds(&s, GONE_KEY), "row: no deleted key's name");
    assert!(
        !r.holds_key(&[GONE_KEY]).unwrap(),
        "row: the check finds none"
    );
    assert_eq!(r.map("m").unwrap(), d.map("m").unwrap(), "row: the map");
    assert_eq!(r.list("l").unwrap(), d.list("l").unwrap(), "row: the list");
    let w = |d: &Doc| d.winner("m", KEPT_KEY, Facet::Value).unwrap();
    assert_eq!(w(&r), w(&d), "row: the same winner");
    let r = Doc::load(SM, &s).unwrap();
    assert_eq!(r.map("m").unwrap(), d.map("m").unwrap(), "row: as loaded");
}

/// After a rebuild, a write's id is new: past every id the doc gave before (the floor).
#[test]
fn a_write_after_a_rebuild_takes_an_id_never_given() {
    let mut d = Doc::new(SM).unwrap();
    let mut given = Vec::new();
    let mut put = |d: &mut Doc, ops| {
        let e = d.edit_applied(C, &[map(ops)]).unwrap();
        for a in e.applied {
            if let Applied::Map { ops, .. } = a {
                given.extend(ops.iter().map(|o| o.write));
            }
        }
    };
    put(&mut d, vec![set(GONE_KEY, GONE_VALUE)]);
    put(
        &mut d,
        vec![MapOp::Delete {
            key: GONE_KEY.into(),
        }],
    );
    put(&mut d, vec![set(KEPT_KEY, "v")]);
    let mut r = d.rebuilt().unwrap();
    let e = r.edit_applied(C, &[map(vec![set(KEPT_KEY, "w")])]).unwrap();
    let Some(Applied::Map { ops, .. }) = e.applied.first() else {
        panic!("control: a map change");
    };
    let max = given.iter().max().copied().unwrap();
    assert!(
        ops[0].write > max,
        "row: the new write {:?} is past every write given before (last {max:?})",
        ops[0].write
    );
}

#[cfg(feature = "native")]
mod native {
    use std::sync::Arc;

    use super::super::native_tests::{native_meta, secret, TmpDir, KEY};
    use super::*;
    use crate::engine::{Engine, NativeDoc};
    use crate::store::DocStore;

    fn native(tag: &str) -> (Doc, Arc<DocStore>, TmpDir) {
        let t = TmpDir::new(tag);
        let s = Arc::new(DocStore::open(t.db()).unwrap());
        let id = s.create(&native_meta("a.json")).unwrap();
        let d = NativeDoc::new_stored_structured_for_tests(&SM, KEY, secret(), s.clone(), id, None)
            .unwrap();
        (Doc::on_engine_for_tests(SM, Engine::Native(d)), s, t)
    }

    /// The native engine's state after the key is deleted keeps its name too, so a structured doc
    /// on it would need the same rebuild. None is opened by a host (`MPC-E162`): the rebuild is
    /// the standard engine's only.
    #[test]
    fn the_native_engine_keeps_a_deleted_keys_name_too() {
        let (mut d, _s, _t) = native("keys-gone");
        script(&mut d);
        let s = d.encode_state().unwrap();
        assert!(holds(&s, KEPT_KEY), "control: the state holds the live key");
        assert!(
            holds(&s, GONE_KEY),
            "row: the native engine's state keeps the deleted key's name"
        );
        assert!(
            d.rebuilt().is_err(),
            "row: a doc on the native engine is never rebuilt"
        );
    }
}
