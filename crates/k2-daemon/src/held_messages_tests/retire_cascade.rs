//! Retire meets the agent pane and the held-message cascade. The retire
//! rules are the reference: no door delivers to a retired agent, and what
//! waited for it is answered once, in words that say where it is. Each test
//! names the check whose removal turns it red.

use super::*;

/// The rig's session as an agent pane session, live.
fn pane_live(sid: &str) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let now = chrono::Utc::now().timestamp_millis();
    k2_core::pane::sessions::mint_claim_in(&conn, sid, now).expect("claim");
    conn.execute("UPDATE pane_sessions SET state = 'live', contract_version = 3, agent_ready_at = ?2 WHERE session_id = ?1", rusqlite::params![sid, now])
        .expect("live");
    k2_core::pane::sessions::pty_cache::sync(&conn, sid);
}

fn pane_commands(sid: &str) -> i64 {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row("SELECT COUNT(*) FROM pane_commands WHERE session_id = ?1", [sid], |r| r.get(0)).expect("count")
}

/// A recorded send (`k2 msg`) to the rig's pane, waiting a second at most
/// for a pane that never answers: its row's id.
fn send_to_pane(rig: &Rig, text: &str) -> String {
    let sender = crate::hire_routes::Sender { workspace_id: None, via: "owner", actor: "owner-token".into(), on_behalf_of: None };
    let (_, id) = crate::hire_routes::deliver_recorded(&rig.id(), text, "sales", "", false, Duration::from_secs(1), "msg", &sender);
    id.expect("recorded")
}

fn live_of(rig: &Rig) -> crate::session_lookup::LiveSession {
    let sid = k2_core::session::SessionId::parse(&rig.id()).expect("an id");
    crate::session_lookup::lookup_by_session_id(&sid).expect("the rig's session")
}

/// `k5 talk --session` (`as=message`) to a retired agent's pane
/// is refused with the retire's answer; nothing is queued for the pane or
/// typed. Bite: drop the `retired_stop` in `message_to_pane`.
#[test]
fn talk_as_a_message_to_a_retired_agents_pane_is_refused() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let (mut rig, dir) = workspace_rig("claude");
    rig.scene("idle");
    pane_live(&rig.id());
    retire_row(&dir);
    let r = workspace_msg::message_to_pane(&live_of(&rig), "please rebase your branch").expect("the pane route answered");
    assert!(!r.success, "refused: {r:?}");
    assert_eq!(r.reason.as_deref(), Some("agent_retired"), "{r:?}");
    assert_eq!(pane_commands(&rig.id()), 0, "nothing queued for the retired agent's pane");
    assert_untouched(&rig, "a retired agent is never typed into");
}

/// Signals that bypass the chokepoint (the bus's inject, a spawn's
/// or an adoption's drained signals) reach no retired agent: the provider
/// answers `agent_retired`, a live pane gets no command, and an ended pane's
/// workspace inbox gets nothing. Bite: drop the check in
/// `DaemonInjectProvider::inject` or in `deliver_bypassing`.
#[test]
fn signals_reach_no_retired_agents_pane() {
    use k2_core::awareness::InjectProvider;
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let (mut rig, dir) = workspace_rig("claude");
    rig.scene("idle");
    let sid = rig.id();
    pane_live(&sid);
    let ws = retire_row(&dir);
    let err = crate::providers::DaemonInjectProvider.inject(&format!("held-{ws}"), b"[signal] SIGNAL-7c1e wake up").expect_err("the provider refuses");
    assert_eq!(err.to_string(), "agent_retired");
    assert!(crate::pane_deliveries::deliver_bypassing(&sid, "[signal] SIGNAL-7c1e drained"), "handled: nothing for the caller to type");
    assert_eq!(pane_commands(&sid), 0, "no command for the retired agent's pane");
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::pane::sessions::mark_dead(&conn, &sid, k2_core::pane::sessions::reason::STOPPED, chrono::Utc::now().timestamp_millis()).expect("dead");
    }
    assert!(crate::pane_deliveries::deliver_bypassing(&sid, "[signal] SIGNAL-7c1e after"), "handled");
    assert!(k2_core::inbox::search(&dir, "SIGNAL-7c1e").is_empty(), "nothing in the retired agent's inbox");
    assert_untouched(&rig, "a retired agent is never typed into");
}

/// A kept text whose raw CLI closed before it was typed is never
/// queued again for a retired agent's pane: it fails, in the retire's words.
/// Bite: drop the check in the worker's `requeue`.
#[test]
fn a_kept_text_is_not_queued_again_for_a_retired_agents_pane() {
    use k2_core::pane::commands;
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let (mut rig, dir) = workspace_rig("claude");
    rig.scene("idle");
    let sid = rig.id();
    pane_live(&sid);
    let id = send_to_pane(&rig, "please rebase your branch");
    let (c, k) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let seq = commands::state_on(&conn, &sid, &id).expect("read").expect("its command").seq;
        commands::take_unsent(&conn, &sid, 1, "r1", k2_core::pane::now_ms()).expect("sent");
        let refused = k5_agent_link::AckResult::Refused { reason: k5_agent_link::RAW_OPEN_REASON.into(), error_kind: None };
        commands::record_ack(&conn, &sid, seq, &refused, k2_core::pane::now_ms()).expect("refused");
        (commands::get(&conn, &sid, seq).expect("read").expect("it"), commands::kept_text(&conn, &sid, seq).expect("read").expect("kept"))
    };
    retire_row(&dir);
    crate::pane_deliveries::worker::requeue_for_tests(&c, &k);
    assert_eq!(pane_commands(&sid), 1, "not queued again");
    let r = row(&id);
    assert!(!r.delivered, "{r:?}");
    assert_untouched(&rig, "a retired agent is never typed into");
}

/// A message the retire ends stays in this run's hold until its
/// row has left `held_at_prompt`, so a Postal landing never takes it for one
/// a restart left. Bite: remove the entry before the row is settled.
#[test]
fn a_retired_message_stays_held_until_its_row_is_settled() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let (from_id, _from_dir) = agent("sales");
    let (mut rig, dir) = workspace_rig("claude");
    rig.scene("rm");
    let id = send_from(&rig, &from_id, "please rebase");
    let ws = retire_row(&dir);
    let ended = held_messages::end_for_retired(&ws);
    assert_eq!(ended.len(), 1, "{ended:?}");
    assert_eq!(testing::held_at_retire_settle(&id), Some(true), "still in the hold when its row was settled");
    assert!(!held_messages::waits(&id), "gone once settled");
}

/// A retire waits for a give-up of the same message (it runs
/// under the message's own id): never both. Bite: wait on the session only.
#[test]
fn a_retire_never_ends_a_message_a_give_up_is_ending() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let (from_id, _from_dir) = agent("sales");
    let (mut rig, dir) = workspace_rig("claude");
    rig.scene("rm");
    let id = send_from(&rig, &from_id, "please rebase");
    let ws = retire_row(&dir);
    {
        let _give_up = testing::busy(&id);
        let ended = held_messages::end_for_retired(&ws);
        assert!(ended.is_empty(), "left to the give-up running now: {ended:?}");
        assert!(held_messages::waits(&id), "still the give-up's");
    }
    let ended = held_messages::end_for_retired(&ws);
    assert_eq!(ended.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), vec![id.as_str()]);
}

/// The retire ends its agent's pane sessions on purpose and
/// answers what their panes held: the session is `dead` (`agent_retired`),
/// its open command failed `agent_retired` with the retire's answer, and the
/// retire lists it. Bite: drop `pane_deliveries::end_for_retired` from the
/// retire.
#[test]
fn the_retire_ends_its_agents_pane_and_answers_what_it_held() {
    use k2_core::pane::commands;
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let (mut rig, dir) = workspace_rig("claude");
    rig.scene("idle");
    let sid = rig.id();
    pane_live(&sid);
    let id = send_to_pane(&rig, "please rebase your branch");
    assert_eq!(pane_commands(&sid), 1, "queued for the pane");
    let ws: String = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.query_row("SELECT id FROM projects WHERE path = ?1", [dir.to_string_lossy()], |r| r.get(0)).expect("its id")
    };
    let body = serde_json::json!({ "q": ws, "note": "ask ops", "successor": "" }).to_string();
    let r = crate::agent_retirement_routes::handle_set(crate::sidecar_routes::Caller::Owner, true, body.as_bytes(), "test");
    assert!(r.status.starts_with("200"), "{}", r.body);
    let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
    let db = k2_core::db::shared();
    let conn = db.lock();
    let s = k2_core::pane::sessions::get(&conn, &sid).expect("read").expect("its row");
    assert_eq!(s.state_reason.as_deref(), Some("agent_retired"), "ended by the retire: {s:?}");
    let c = commands::state_on(&conn, &sid, &id).expect("read").expect("its command");
    assert_eq!(c.error_kind.as_deref(), Some("agent_retired"), "{c:?}");
    assert!(c.state_reason.as_deref().is_some_and(|h| h.contains("ask ops")), "the retire's answer: {c:?}");
    let answered = v["steps"].as_array().expect("steps").iter().find(|s| s["step"] == "answer-queued").map(|s| s.to_string()).unwrap_or_default();
    assert!(answered.contains(&id) && answered.contains("\"pane\""), "the retire lists it: {answered}");
}

/// A CLI command to a retired agent's pane is answered
/// `agent_retired` (counted), not the pane's slash refusal. Bite: drop the
/// `retired_stop` ahead of the pane check in `inject_cli_command`.
#[test]
fn a_cli_command_to_a_retired_agents_pane_says_it_is_retired() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let (mut rig, dir) = workspace_rig("claude");
    rig.scene("idle");
    pane_live(&rig.id());
    let ws = retire_row(&dir);
    let sid = k2_core::session::SessionId::parse(&rig.id()).expect("an id");
    assert_eq!(workspace_msg::inject_cli_command(&sid, "/model opus"), Err("agent_retired"));
    let db = k2_core::db::shared();
    let rows = k2_core::agent_retirement::refusals(&db.lock(), &ws);
    assert!(rows.iter().any(|r| r.path == "inject"), "counted: {rows:?}");
}
