//! A release that doesn't know the verb log's table: what it refuses (`main.rs`).
use std::fs;
use std::path::Path;

use k2_mpc_base::errors::Refusal;
use k2_mpc_base::session::{BlobSession, ConnId, SessionError};
use k2_mpc_base::store::{DocStore, StoreError};

const TABLE: &str = "blob_verb_logs";

/// The store's refusal: the verb log's table named, `MPC-E502`.
#[track_caller]
fn newer(e: &StoreError, what: &str) {
    match e {
        StoreError::NewerData { table } => assert_eq!(table, TABLE, "{what}"),
        e => panic!("{what}: refused as a newer kit's data, not {e:?}"),
    }
    let rep = e.report();
    assert_eq!(
        (rep.id(), rep.entry().name),
        ("MPC-E502", "store_newer"),
        "{what}"
    );
    println!(
        "N-1 VERB LOG {what} refused: {} {}: {e}",
        rep.id(),
        rep.entry().name
    );
}

#[track_caller]
fn session_newer(r: Result<impl std::fmt::Debug, SessionError>, what: &str) {
    match r {
        Ok(o) => panic!("row: {what} ran on a store holding a table this release lacks: {o:?}"),
        Err(SessionError::Store(e)) => newer(&e, what),
        Err(e) => panic!("{what}: refused as a store error, not {e:?}"),
    }
}

/// A purge of version `v`, which has a log, an erasure of its agent and a rewrite, on the store
/// file `p`: each refused, the file unchanged.
pub fn refuses(p: &Path, store: &DocStore, s: &BlobSession, own: ConnId, v: u64) {
    let before = fs::read(p).unwrap();
    session_newer(s.purge(own, Some(v)), "a purge of the version with a log");
    assert!(
        fs::read(p).unwrap() == before,
        "row: the refused purge changed the store file"
    );
    session_newer(
        s.erase_participant(own, "bot", "erased-n1"),
        "an erasure of the agent who made it",
    );
    assert!(
        fs::read(p).unwrap() == before,
        "row: the refused erasure changed the store file"
    );
    match store.rewrite_file() {
        Ok(_) => panic!("row: a rewrite of a store holding a table this release doesn't know ran"),
        Err(e) => newer(&e, "a rewrite of the store"),
    }
    assert!(
        fs::read(p).unwrap() == before,
        "row: the refused rewrite changed the store file"
    );
    println!(
        "N-1 VERB LOG the store file's {} bytes unchanged by the three refusals",
        before.len()
    );
}
