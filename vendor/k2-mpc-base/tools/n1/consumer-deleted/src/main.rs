//! The previous release deletes a doc that holds a row in every per-doc table this repo's build has
//! (tools/n1/n1.sh `layout-deleted`): built against `<dir>/old`.
//!
//! `docs.redb` is a store this repo's `n1_deleted_producer` made. This release opens it and
//! deletes `deleted.md`, which erases the tables it knows and leaves the others' rows; it leaves
//! the other docs. This repo's `n1_deleted_after` then opens the store and finds nothing under the
//! deleted doc's id.
use k2_mpc_base::store::{DocKey, DocStore};

fn main() {
    let s = DocStore::open("docs.redb").expect("the previous release opens the store");
    let key = |path: &str| DocKey {
        space: "ws-1".into(),
        path: path.into(),
    };
    let id = s.find(&key("deleted.md")).unwrap().expect("deleted.md");
    s.delete_doc(id, 2_000).expect("the delete");
    assert_eq!(s.find(&key("deleted.md")).unwrap(), None);
    for path in ["lost.md", "kept.md"] {
        assert!(s.find(&key(path)).unwrap().is_some(), "{path} is there");
    }
    println!("N-1 DELETED the previous release deleted doc {id}");
}
