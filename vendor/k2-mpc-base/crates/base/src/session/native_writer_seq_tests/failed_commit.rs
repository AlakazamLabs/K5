//! A commit that failed at the disk on a native doc (v0.29.1), at `Immediate` (an edit's own
//! commit) and grouped (the commit of a group the edit is in). No client may write the same
//! `(writer, seq)` twice with different content, and an id must keep naming the same content,
//! so after the store's reopen and the doc's reload:
//! - nothing of the failed change was told or kept: at `Immediate` no subscriber was told of
//!   it (every event, caret, claim, undo step and result of a change comes after its commit),
//!   and the reloaded doc's text, its roster's carets, edited spans and claims, and the store's
//!   change clocks hold nothing of it;
//! - the next edit goes in under a new writer: the reopen takes the store's writer incarnation
//!   again, which rotates (the open mark is still set) and retires every reusable writer of every
//!   native doc (`store/seq_floor.rs`'s `retire_reusable_writers`, through
//!   `store/incarnation.rs`'s `take`), so neither the person (the store as device, or the
//!   host's), nor the agent, nor at writers cap 1 the doc's shared writer, writes again under
//!   the writer the failed change had.
//!
//! The kit keeps every native doc in the engine's single-writer mode (one replica, the host's:
//! `engine/native.rs`'s `stored_mode`), with an engine agent id per writer, so the id can and
//! does change.
//!
//! Plants (`MPC_BETA_PLANT`), one per run: `reopen-keeps-writers` (the reopen takes the
//! incarnation as a clean open would, so nothing rotates) caught at "a new writer";
//! `told-before-commit` (the change's events sent before its commit) caught at "no subscriber
//! was told".

use super::*;

fn settings(arm: &str) -> StoreSettings {
    match arm {
        "immediate" => StoreSettings::DEFAULT,
        _ => StoreSettings::DEFAULT
            .with_commit_durability(CommitDurability::grouped(1024, 10_000).unwrap()),
    }
}

fn viewer(s: &Session) -> ConnId {
    let p = Participant::new("viv", "Viv", "#445566", ParticipantKind::Person, "tab");
    s.join(p, Stay::Held).unwrap().conn
}

/// One cell: writers cap `cap`, the commit that fails at `arm`, `who` writing.
fn cell(cap: usize, arm: &str, who: Who) {
    let at = format!("cap {cap}, {arm}, {who:?}");
    let h = host(cap);
    let d = dir("failed-commit");
    let layer = PowerLoss::default();
    let path = d.join("docs.redb");
    let store = DocStore::open_on_backend_for_tests(layer.clone(), path, settings(arm));
    let o = on(Arc::new(store.unwrap()), &h);
    let s = o.doc();
    // a subscriber, and carets where the failed change goes in
    let v = viewer(&s);
    let events = s.subscribe(v).unwrap();
    let before = ledger(&o.store);
    let j = join(&s, who);
    append(&s, j.conn, "kept 0").unwrap();
    append(&s, j.conn, "kept 1").unwrap();
    let w0 = o.writer_of(&s, &j, &before, &at);
    o.store.flush().unwrap();
    let end = s.read(v).unwrap().text_by_root[0].1.len();
    s.set_cursor(v, ROOT, At::Byte(end), At::Byte(end)).unwrap();
    s.set_cursor(j.conn, ROOT, At::Byte(end), At::Byte(end))
        .unwrap();
    while events.try_recv().is_ok() {}
    let known = ledger(&o.store);
    if arm == "immediate" {
        layer.fail_next_sync();
        let r = append(&s, j.conn, "failed");
        assert!(
            r.is_err(),
            "control {at}: the edit's commit failed at the disk"
        );
        let told: Vec<Arc<ChangeEvent>> = events.try_iter().collect();
        let of_it = told
            .iter()
            .filter(|e| e.hunks.iter().any(|hk| hk.insert.contains("failed")))
            .count();
        assert_eq!(
            of_it,
            0,
            "row {at}: no subscriber was told of the change the disk refused ({} events)",
            told.len()
        );
    } else {
        append(&s, j.conn, "failed").unwrap();
        layer.fail_next_sync();
        assert!(
            o.mgr.flush().is_err(),
            "control {at}: the group's commit failed"
        );
    }
    let place = crate::store::disk_failed_at_for_tests();
    o.mgr.tick().unwrap();
    let rotation = o.rotation();
    println!("FAILED-COMMIT {at}: failed at {place:?}; rotation {rotation:?}");
    assert!(
        s.read(j.conn).is_err() && s.read(v).is_err(),
        "row {at}: the tick reopened the store and reloaded the doc; every connection left"
    );
    let v = viewer(&s);
    let j = join(&s, who);
    let text = s.read(v).unwrap().text_by_root[0].1.clone();
    assert!(
        text.ends_with("kept 1\n") && !text.contains("failed"),
        "row {at}: the reloaded doc holds nothing of the failed change: {text:?}"
    );
    for e in s.roster(v).unwrap() {
        let pid = &e.participant.pid;
        assert!(
            e.cursor.is_none() && e.last_edit.is_none() && e.claims.is_empty(),
            "row {at}: {pid}'s caret, edited span and claims are gone with the reload: {:?}",
            (&e.cursor, &e.last_edit, &e.claims)
        );
    }
    let before = ledger(&o.store);
    append(&s, j.conn, "after").unwrap();
    let w1 = o.writer_of(&s, &j, &before, &at);
    assert_ne!(
        w1, w0,
        "row {at}: the next edit is under a new writer, never the failed change's"
    );
    let stray: Vec<Span> = ledger(&o.store)
        .into_iter()
        .filter(|sp| sp.0 == w0 && !known.contains(sp))
        .collect();
    assert!(
        stray.is_empty(),
        "row {at}: the store holds nothing under the failed change's writer past its durable \
         changes: {stray:?}"
    );
    drop(s);
    drop(o);
    let _ = std::fs::remove_dir_all(&d);
}

/// Every cell (module docs): writers cap 0 and 1, `Immediate` and grouped, the person with the
/// store as device, the agent, and the person with the host's device key.
#[test]
fn a_failed_commit_leaves_nothing_and_the_next_edit_takes_a_new_writer() {
    let mut ran = 0;
    for cap in [0, 1] {
        for arm in ["immediate", "grouped"] {
            for who in [Who::Person, Who::Agent, Who::Device] {
                cell(cap, arm, who);
                ran += 1;
            }
        }
    }
    assert_eq!(ran, 12, "control: every cell ran");
}
