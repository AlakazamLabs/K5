//! `holds_mode_rules` (the agents-working contract r1, 6.3): a row's mode is `editing` (an edit
//! or a caret move within the editor window, or a tier-0 doc's lease: the roster's editor), else
//! `claiming` (a live claim), else `viewing`; editing comes before claiming. Time alone moves it
//! (the window, a claim or a lease running out), found from the index's expiry set at the next
//! flush. Every step agrees with the doc's roster.
//!
//! Plant: `holds-claim-over-edit` (a claim comes before an edit).

use super::holds_test_kit::*;
use super::*;

/// a's row's mode, and that the roster agrees (`eye` reads it).
fn mode(f: &Fx, d: &Doc, eye: ConnId) -> HoldMode {
    let rows = f.rows_of("a");
    assert_eq!(rows.len(), 1, "one row for a: {rows:?}");
    let e = d
        .roster(eye)
        .into_iter()
        .find(|e| e.participant.pid == "a")
        .expect("a on the roster");
    assert_eq!(
        rows[0].mode == HoldMode::Editing,
        e.role == Role::Editor,
        "the row ({:?}) and the roster ({:?}) disagree",
        rows[0].mode,
        e.role
    );
    rows[0].mode
}

#[test]
fn holds_mode_rules() {
    // a window shorter than a claim's default life, so the two run out apart
    let f = fx_with("mode", |c| c.editor_window_ms = 10_000);
    let window = f.mgr.config().editor_window_ms;
    let d = f.text("ws", "plan.md");
    let Doc::Text(s) = &d else {
        unreachable!("a text doc")
    };
    let eye = d.join(person("obs"), Stay::Held);
    let a = d.join(agent("a"), Stay::Held);
    assert_eq!(mode(&f, &d, eye), HoldMode::Viewing, "a join views");

    // a caret move edits, until the window runs out
    s.set_cursor(a, TextFilePack::ROOT, At::Byte(0), At::Byte(0))
        .unwrap();
    assert_eq!(mode(&f, &d, eye), HoldMode::Editing, "a caret move edits");
    f.advance(window);
    assert_eq!(mode(&f, &d, eye), HoldMode::Viewing, "the window ran out");

    // a claim claims
    assert!(d.claim(a), "the claim");
    assert_eq!(mode(&f, &d, eye), HoldMode::Claiming, "a claim, no edit");

    // an edit while claiming edits: editing comes first
    assert!(d.edit(a, 1), "the edit");
    assert_eq!(
        mode(&f, &d, eye),
        HoldMode::Editing,
        "editing comes before claiming"
    );
    let rows = f.rows_of("a");
    assert_eq!(rows[0].claims, 1, "the claim is counted");
    f.advance(window);
    assert_eq!(
        mode(&f, &d, eye),
        HoldMode::Claiming,
        "the window ran out; the claim stays"
    );
    // the claim runs out too (its default TTL is past the window)
    f.advance(f.mgr.config().claim_default_ms);
    assert_eq!(mode(&f, &d, eye), HoldMode::Viewing, "the claim ran out");
    assert_eq!(f.rows_of("a")[0].claims, 0, "no live claim");

    // a tier-0 doc: the lease holder edits until it lets go
    let b = f.blob("ws", "deck.pdf");
    let Doc::Blob(bs) = &b else {
        unreachable!("a tier-0 doc")
    };
    let beye = b.join(person("obs"), Stay::Held);
    let ba = b.join(agent("a"), Stay::Held);
    let row = |f: &Fx| {
        f.rows()
            .into_iter()
            .find(|r| r.pid == "a" && r.tier == HoldTier::Blob)
            .expect("a's tier-0 row")
    };
    assert_eq!(row(&f).mode, HoldMode::Viewing, "a tier-0 join views");
    bs.acquire_lease(ba, None).unwrap();
    assert_eq!(row(&f).mode, HoldMode::Editing, "the lease holder edits");
    let e = b
        .roster(beye)
        .into_iter()
        .find(|e| e.participant.pid == "a")
        .expect("a on the tier-0 roster");
    assert_eq!(e.role, Role::Editor, "the roster agrees");
    bs.release_lease(ba).unwrap();
    // taking the lease counts as a caret move: the contract's editor rule (an edit or a caret
    // move within the editor window, 30 s by default, as the roster says), so the row edits
    // until its window runs out
    assert_eq!(
        row(&f).mode,
        HoldMode::Editing,
        "the lease let go, its window still open"
    );
    let e = b
        .roster(beye)
        .into_iter()
        .find(|e| e.participant.pid == "a")
        .expect("a on the tier-0 roster");
    assert_eq!(e.role, Role::Editor, "the roster agrees");
    f.advance(window);
    assert_eq!(
        row(&f).mode,
        HoldMode::Viewing,
        "the lease let go and its window ran out"
    );
    println!("HOLDS-MODE steps=9 window_ms={window}");
}
