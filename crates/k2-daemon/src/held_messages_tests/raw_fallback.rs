//! A raw refusal's typed fallback and K2's message hold. Who hands the row
//! back, and when: never left at the pane's raw refusal; and a caller that
//! refuses holds keeps its text off the disk.

use super::*;

/// The pane's side for the rig's session `sid`: once a command is queued,
/// it is sent, the raw CLI opens, and the pane refuses it for that (its
/// text kept for the typed fallback).
fn refuse_raw_when_queued(sid: &str, db: std::sync::Arc<k2_core::db::DbLock>) -> std::thread::JoinHandle<()> {
    use k2_core::pane::{commands, sessions};
    let sid = sid.to_owned();
    std::thread::spawn(move || {
        k2_core::db::with_scoped_handle(db, || {
            let deadline = Instant::now() + Duration::from_secs(20);
            loop {
                {
                    let db = k2_core::db::shared();
                    let conn = db.lock();
                    let n: i64 = conn.query_row("SELECT COUNT(*) FROM pane_commands WHERE session_id = ?1", [&sid], |r| r.get(0)).expect("count");
                    if n == 1 {
                        let now = chrono::Utc::now().timestamp_millis();
                        commands::take_unsent(&conn, &sid, 1, "r1", now).expect("sent");
                        assert!(sessions::set_raw(&conn, &sid, Some(sessions::RawFor::RawCli), now).expect("raw"), "the raw CLI has the PTY");
                        let refused = k5_agent_link::AckResult::Refused { reason: k5_agent_link::RAW_OPEN_REASON.to_owned(), error_kind: None };
                        commands::record_ack(&conn, &sid, 1, &refused, now + 1).expect("refused");
                        break;
                    }
                }
                assert!(Instant::now() < deadline, "nothing was queued for the pane");
                std::thread::sleep(Duration::from_millis(20));
            }
            crate::pane_deliveries::waiter::bump_session(&sid);
        })
    })
}

/// The kept text of the session's first command is gone (no restart can
/// find its typing mark).
fn kept_text_gone(sid: &str) -> bool {
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::pane::commands::kept_text(&conn, sid, 1).expect("kept").is_none()
}

/// A held message's release reaches a pane session, the pane refuses it
/// because the raw CLI opened, and the raw CLI shows the prompt still
/// (nothing typed). The row comes back to the hold, held at the prompt,
/// never stuck at the pane's raw refusal; its kept text goes; once the
/// prompt is answered it is typed in once and its row says so.
#[test]
fn a_held_message_the_raw_cli_takes_back_on_release_stays_held_then_types_once() {
    let g = k2_core::db::scoped_for_test();
    let (mut rig, _dir) = workspace_rig("claude");
    rig.scene("rm");
    let (answer, id) = send_recorded(&rig, "please rebase");
    assert_held(&answer);
    let sid = rig.id();
    claim_pane(&sid);
    let pane = refuse_raw_when_queued(&sid, g.handle());
    let _gone = testing::orphan(&sid);
    pane.join().expect("the pane's side");
    wait_for("the release's try to end with the row back in the hold", || {
        let r = row(&id);
        kept_text_gone(&sid) && r.state.as_deref() == Some("held_at_prompt") && testing::count(&sid) == 1
    });
    assert_untouched(&rig, "a prompt is open in the raw CLI");
    rig.scene("idle");
    assert_eq!(rig.wait_received(1).len(), 1, "typed in once, after the answer");
    wait_for("the release's outcome", || row(&id).delivered);
    assert_eq!(row(&id).state.as_deref(), Some("typed_in"));
}

/// A recorded send under a caller that refuses holds reaches a pane
/// session, the pane refuses it because the raw CLI opened, and the raw CLI
/// shows a prompt: nothing typed, nothing held, and the row is settled
/// `failed`, never left at the pane's raw refusal; its kept text goes.
#[test]
fn a_refused_send_the_raw_cli_stops_at_a_prompt_settles_failed() {
    let g = k2_core::db::scoped_for_test();
    let (mut rig, _dir) = workspace_rig("claude");
    rig.scene("rm");
    let sid = rig.id();
    claim_pane(&sid);
    let pane = refuse_raw_when_queued(&sid, g.handle());
    let (answer, id) = held_messages::refusing(|| send_recorded(&rig, "please rebase"));
    pane.join().expect("the pane's side");
    assert_eq!(answer["success"].as_bool(), Some(false), "{answer}");
    // Settled by the hand-back on the first try: never tried again into a
    // row already `failed`.
    assert_eq!(answer["attempts"].as_u64(), Some(1), "{answer}");
    assert_untouched(&rig, "a prompt is open in the raw CLI");
    assert_eq!(testing::count(&sid), 0, "nothing waits");
    let r = row(&id);
    assert_eq!((r.state.as_deref(), r.delivered), (Some("failed"), false), "{:?}", r.reason);
    assert!(kept_text_gone(&sid), "its kept text is gone");
}

/// Space chat's text never goes on disk. Typed at a prompt under a caller
/// that refuses holds, with no delivery row, it is held in memory only: no
/// journal row; its Enter still follows the answer.
#[test]
fn a_refusing_callers_typed_text_with_no_row_is_never_journaled() {
    let _db = k2_core::db::scoped_for_test();
    let mut rig = Rig::start("claude");
    rig.scene("trap");
    let r = held_messages::refusing(|| deliver_live(&rig.id(), "space chat", "chat", "", false, DEFAULT_WAKE_TIMEOUT));
    assert!(r.success && r.held(), "{r:?}");
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let lane = format!("{}{}", journal::HELD_LANE, rig.id());
        let held: Vec<_> = journal::pending(&conn).expect("pending").into_iter().filter(|r| journal::is_held(r) && r.lane == lane).collect();
        assert!(held.is_empty(), "never journaled: {held:?}");
    }
    assert_eq!(testing::count(&rig.id()), 1, "held in memory");
    rig.scene("idle");
    assert_eq!(rig.wait_received(1).len(), 1, "its Enter, once");
}
