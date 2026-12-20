//! The store's rows of the one-way switch (v0.29.0): the refusals that were a revert's
//! (`MPC-E194`, `MPC-E195`) are gone, and their internal cases are the store's damage
//! (`MPC-E503`, that doc alone) and a doc on the native engine on a build without it
//! (`MPC-E169`, that doc alone).

use super::*;

/// The report of a store refusal as a host gets it, through the session's error.
fn report(e: StoreError) -> crate::errors::ErrorReport {
    crate::errors::Refusal::report(&crate::session::SessionError::from(e))
}

/// A step of the kit's own that needs a switch's marker, on a doc whose marker is gone (a
/// restore, a revert, a mark verified) is the store's damage to that doc: `MPC-E503`, naming
/// the doc, `details.what` the switch marker; a revert's settle or undo with no revert waiting
/// is damage too. Nothing is written by any of them.
#[test]
fn a_switch_step_without_its_marker_is_e503() {
    let t = Tmp::new("marker-gone");
    let s = DocStore::open(t.0.join("docs.redb")).unwrap();
    let (id, _) = yrs_doc(&s, "y.md");
    // a switch, then its confirm: the marker and the old copy gone, as they should be
    s.switch_commit(id, &yrs_plan(&s, id, HEAD, 901), crate::store::KIT)
        .unwrap();
    s.switch_confirm(id, crate::store::KIT).unwrap();
    let before = dump(&s, id);
    let carry = SwitchPlan::carry_from("ada", 9, &[]);
    let mut steps = 0;
    for (what, r) in [
        (
            "a restore",
            s.switch_restore_raw(id, crate::store::KIT).err(),
        ),
        (
            "a revert kept",
            s.switch_revert_kept(id, None, crate::store::KIT).err(),
        ),
        (
            "a mark verified",
            s.switch_mark_verified(id, crate::store::KIT).err(),
        ),
        (
            "a settle",
            s.switch_revert_settle(id, crate::store::KIT).err(),
        ),
        ("an undo", s.switch_revert_undo(id, crate::store::KIT).err()),
    ] {
        let e = r.unwrap_or_else(|| panic!("row: {what}: refused"));
        let r = report(e.clone());
        assert_eq!(r.id(), "MPC-E503", "row: {what}: E503, not {e:?}");
        assert_eq!(
            r.detail("doc").and_then(|d| d.as_u64()),
            Some(id),
            "row: {what}: it names the doc"
        );
        assert_eq!(
            r.detail("what").and_then(|w| w.as_str()),
            Some("engine switch marker"),
            "row: {what}: the damaged record"
        );
        steps += 1;
    }
    if let Ok(c) = carry {
        let e = s
            .switch_revert(id, &c, crate::store::KIT)
            .expect_err("row: a revert: refused");
        assert_eq!(report(e).id(), "MPC-E503", "row: a revert: E503");
        steps += 1;
    }
    assert_eq!(dump(&s, id), before, "row: nothing written");
    // a marker there, no revert waiting: a settle or an undo is damage too
    s.switch_commit(id, &yrs_plan(&s, id, HEAD, 902), crate::store::KIT)
        .unwrap();
    for (what, r) in [
        (
            "a settle",
            s.switch_revert_settle(id, crate::store::KIT).err(),
        ),
        ("an undo", s.switch_revert_undo(id, crate::store::KIT).err()),
    ] {
        let e = r.unwrap_or_else(|| panic!("row: {what} with none waiting: refused"));
        assert_eq!(
            report(e.clone()).id(),
            "MPC-E503",
            "row: {what} with none waiting: E503, not {e:?}"
        );
        steps += 1;
    }
    assert!(steps >= 7, "row: every step ran: {steps}");
    println!("SWITCH-ROWS marker gone: {steps} steps refused E503, nothing written");
}

/// A doc whose switch marker is gone while its old copy is still parked (damage to that doc's
/// own record): its open is refused `MPC-E503`, naming the doc, `details.what` the switch
/// marker, exit 6, at every open, with nothing of it changed; the store's other doc opens and
/// an edit lands on it. Nothing on the open's path closes the store or fails another doc.
#[test]
fn a_lost_switch_marker_refuses_that_doc_alone() {
    let t = Tmp::new("marker-lost");
    let s = Arc::new(DocStore::open(t.0.join("docs.redb")).unwrap());
    let (ka, kb) = (key("a.md"), key("b.md"));
    {
        let m = mgr(&s, 1_000);
        m.open(Arc::new(MD), &ka, Some(b"# A\nfirst\n")).unwrap();
        m.open(Arc::new(MD), &kb, Some(b"# B\nfirst\n")).unwrap();
        m.release().unwrap();
    }
    let a = s.find(&ka).unwrap().expect("doc a");
    // an old copy parked for doc a, its marker gone
    let w = s.begin_write(crate::store::KIT).unwrap();
    {
        let mut tb = w
            .open_table(crate::store::engine_switch::ENGINE_SWITCH)
            .unwrap();
        let row = SwitchRow {
            table: "docs",
            key: RowKey::One,
            value: b"an old copy".to_vec(),
        };
        tb.insert((a, 1), enc_parked(&row).as_slice()).unwrap();
    }
    w.commit().unwrap();
    let before = dump(&s, a);
    let m = mgr(&s, 2_000);
    for n in 0..2 {
        let e = m
            .open(Arc::new(MD), &ka, None)
            .map(|_| ())
            .expect_err("row: doc a's open is refused");
        let r = crate::errors::Refusal::report(&e);
        assert_eq!(r.id(), "MPC-E503", "row: open {n}: E503, not {e:?}");
        assert_eq!(
            r.detail("doc").and_then(|d| d.as_u64()),
            Some(a),
            "row: open {n}: it names the doc"
        );
        assert_eq!(
            r.detail("what").and_then(|w| w.as_str()),
            Some("engine switch marker"),
            "row: open {n}: the damaged record"
        );
        assert_eq!(crate::tools::session_exit(&e), 6, "row: open {n}: exit 6");
    }
    assert_eq!(dump(&s, a), before, "row: nothing of doc a changed");
    let sb = m
        .open(Arc::new(MD), &kb, None)
        .expect("row: the other doc opens");
    let p = sb.join(person(), Stay::Held).unwrap().conn;
    sb.replace_text(p, ROOT, "# B\nedited\n")
        .expect("row: an edit lands on the other doc");
    assert_eq!(
        sb.read(p).unwrap().text_by_root[0].1,
        "# B\nedited\n",
        "row: the other doc's text"
    );
    assert_eq!(
        m.engine_info(&kb).unwrap().pending,
        None,
        "row: the store's other calls work"
    );
    drop(sb);
    m.release().unwrap();
    println!("SWITCH-ROWS marker lost: doc a refused E503 twice; doc b opened and edited");
}

/// Without the native engine, a pending switch whose old copy is on it (as an earlier kit with
/// the engine could leave one) can't be restored or reverted here: that doc alone is refused as
/// a doc on the native engine (`MPC-E169`, exit 6, its next step an open with a build that has
/// the engine), nothing written, and it can be confirmed.
#[cfg(not(feature = "native"))]
#[test]
fn a_native_old_copy_without_the_engine_is_e169() {
    let t = Tmp::new("needs-engine");
    let s = DocStore::open(t.0.join("docs.redb")).unwrap();
    let (id, _) = yrs_doc(&s, "y.md");
    put_native_marker(&s, id, HEAD);
    let before = dump(&s, id);
    let want = StoreError::NativeEngineMissing {
        stored: crate::engine::NATIVE_ENGINE_NAME.into(),
        stored_format: 1,
    };
    assert_eq!(
        s.switch_restore_raw(id, crate::store::KIT).err(),
        Some(want.clone()),
        "row: a restore is E169"
    );
    let carry = SwitchPlan::carry_from("ada", 9, &s.parked_rows(id).unwrap()).unwrap();
    assert_eq!(
        s.switch_revert(id, &carry, crate::store::KIT).err(),
        Some(want.clone()),
        "row: a revert is E169"
    );
    assert_eq!(dump(&s, id), before, "row: nothing written");
    let e = crate::session::SessionError::from(want);
    let r = crate::errors::Refusal::report(&e);
    assert_eq!(r.id(), "MPC-E169", "row: the session's id");
    assert_eq!(crate::tools::session_exit(&e), 6, "row: exit 6");
    let step = r.next_step().expect("row: E169 has a next step");
    assert_eq!(step.verb, "open", "row: the step is an open");
    assert!(
        step.why.contains("a build that has the native engine"),
        "row: the step says with what: {:?}",
        step.why
    );
    assert!(
        !s.switch_confirm(id, crate::store::KIT).unwrap().already,
        "row: the confirm works here"
    );
    assert!(!has_switch_table(&s), "row: nothing pending, no table");
    println!(
        "SWITCH-ROWS E169: restore and revert of a native old copy refused; the confirm works"
    );
}
