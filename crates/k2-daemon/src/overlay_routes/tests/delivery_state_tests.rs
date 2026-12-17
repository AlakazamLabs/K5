//! thread-delivery-state-v1 (0.47.5): a person's Thread message says while
//! it waits for the agent, to everyone, in the same frame with the same seq.

use super::*;
use crate::held_messages_tests::rig::Rig;
use std::time::{Duration, Instant};

fn doc_of(handle: &str, id: &str) -> serde_json::Value {
    let snap = json_body(&dispatch("/cli/thread", &params_of(&[("addr", handle)])).expect("GET /cli/thread"));
    let item = snap["items"].as_array().expect("items").iter().find(|i| i["id"] == id).cloned();
    item.unwrap_or_else(|| panic!("{id} not in the Thread read: {snap}"))["doc"].clone()
}

/// The frames this message sent, each as `(seq, its delivery state)`.
fn frames_of(rx: &mut tokio::sync::broadcast::Receiver<OverlayFrame>, id: &str) -> Vec<(i64, Option<String>)> {
    let mut out = Vec::new();
    loop {
        match rx.try_recv() {
            Ok(f) if f.id == id => out.push((f.seq, f.doc.and_then(|d| d.delivery).map(|d| d.state))),
            Ok(_) | Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => {}
            Err(_) => return out,
        }
    }
}

#[test]
fn a_persons_message_says_it_waits_then_says_nothing() {
    let _home = crate::test_support::TempHome::new();
    let handle = format!("ovlheld{}", &uuid::Uuid::new_v4().to_string()[..8]);
    let (project_id, _) = seed(&handle);
    pin(&project_id, &uuid::Uuid::new_v4().to_string());
    let posted = json_body(&dispatch_post_as(
        "/cli/thread/post",
        &HashMap::new(),
        serde_json::json!({ "addr": handle, "text": "are the tests green?", "via": "compose" }).to_string().as_bytes(),
        "owner",
    ));
    let (id, seq) = (posted["id"].as_str().expect("id").to_string(), posted["seq"].as_i64().expect("seq"));
    assert!(doc_of(&handle, &id).get("delivery").is_none(), "nothing to say at first");

    let mut rig = Rig::start("claude");
    rig.scene("rm");
    let mut rx = crate::overlay_ws::subscribe();
    let before = chrono::Utc::now().timestamp_millis();
    let r = crate::held_messages::for_thread(&handle, Some(&id), || {
        crate::workspace_msg::deliver_live_with_via(&rig.id(), &format!("[thread:{handle}] are the tests green?"), "owner", "", false, Duration::from_secs(1), "compose")
    });
    assert!(r.success && r.held() && !r.delivered(), "{r:?}");
    let d = doc_of(&handle, &id)["delivery"].clone();
    assert_eq!((&d["state"], &d["reason"]), (&"held_at_prompt".into(), &k2_core::msg_hold::HELD_AT_PROMPT.into()), "{d}");
    assert!(d["since"].as_i64().is_some_and(|t| t >= before && t <= before + 60_000), "milliseconds: {d}");
    assert_eq!(frames_of(&mut rx, &id), vec![(seq, Some("held_at_prompt".to_string()))], "its own frame, same seq");

    rig.scene("idle");
    assert_eq!(rig.wait_received(1).len(), 1);
    let deadline = Instant::now() + Duration::from_secs(10);
    while doc_of(&handle, &id).get("delivery").is_some() {
        assert!(Instant::now() < deadline, "the field never went: {}", doc_of(&handle, &id));
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(frames_of(&mut rx, &id), vec![(seq, None)], "gone once it is typed in");
}

fn posted_message(handle: &str, body: serde_json::Value) -> CliResponse {
    let mut b = serde_json::json!({ "addr": handle, "via": "compose" });
    for (k, v) in body.as_object().expect("object") {
        b[k] = v.clone();
    }
    dispatch_post_as("/cli/thread/post", &HashMap::new(), b.to_string().as_bytes(), "owner")
}

/// What a delta read after `seq` says changed, for `id`.
fn changed_since(handle: &str, seq: i64, id: &str) -> Option<serde_json::Value> {
    let at = seq.to_string();
    let v = json_body(&dispatch("/cli/thread", &params_of(&[("addr", handle), ("after_seq", at.as_str())])).expect("delta read"));
    v["changed"].as_array().expect("changed").iter().find(|i| i["id"] == id).map(|i| i["doc"].clone())
}

/// What it waits for can change while it waits: the message says the new
/// reason, and goes on waiting since when it did.
#[test]
fn a_new_reason_shows_and_keeps_since_when_it_waits() {
    let _home = crate::test_support::TempHome::new();
    let handle = format!("ovlwhy{}", &uuid::Uuid::new_v4().to_string()[..8]);
    let (project_id, _) = seed(&handle);
    pin(&project_id, &uuid::Uuid::new_v4().to_string());
    let posted = json_body(&posted_message(&handle, serde_json::json!({ "text": "hello" })));
    let id = posted["id"].as_str().expect("id").to_string();
    set_delivery_state(&handle, &id, Some("held_at_prompt"), Some("one")).expect("held");
    let first = doc_of(&handle, &id)["delivery"].clone();
    std::thread::sleep(std::time::Duration::from_millis(20));
    set_delivery_state(&handle, &id, Some("held_at_prompt"), Some("two")).expect("held");
    let then = doc_of(&handle, &id)["delivery"].clone();
    assert_eq!((&first["reason"], &then["reason"], &then["since"]), (&"one".into(), &"two".into(), &first["since"]), "{then}");
}

/// A client that was closed, or only reads deltas, learns each change, the
/// field's removal too: the conversation's rev rises and the delta read
/// names the message.
#[test]
fn every_change_raises_the_rev_and_is_in_the_delta_read() {
    let _home = crate::test_support::TempHome::new();
    let handle = format!("ovlrev{}", &uuid::Uuid::new_v4().to_string()[..8]);
    let (project_id, _) = seed(&handle);
    let conv = uuid::Uuid::new_v4().to_string();
    pin(&project_id, &conv);
    let posted = json_body(&posted_message(&handle, serde_json::json!({ "text": "hello" })));
    let (id, seq) = (posted["id"].as_str().expect("id").to_string(), posted["seq"].as_i64().expect("seq"));
    let mut rev = crate::overlay_ws::conv_rev(&conv);
    for (state, want) in [(Some("held_at_prompt"), Some("held_at_prompt")), (None, None), (Some("held_at_prompt"), Some("held_at_prompt")), (Some("failed"), Some("failed"))] {
        set_delivery_state(&handle, &id, state, None).expect("set");
        let now = crate::overlay_ws::conv_rev(&conv);
        assert!(now > rev, "{state:?}: the rev rises ({rev} -> {now})");
        rev = now;
        let doc = changed_since(&handle, seq, &id).unwrap_or_else(|| panic!("{state:?}: not in the delta read"));
        assert_eq!(doc.get("delivery").and_then(|d| d["state"].as_str()), want, "{doc}");
    }
}

/// One way to send it again: a message that ended `failed` (or in the
/// inbox) gets no "didn't take it" notice with its own Send again.
#[test]
fn a_held_message_that_ends_posts_no_notice() {
    let _home = crate::test_support::TempHome::new();
    let handle = format!("ovlone{}", &uuid::Uuid::new_v4().to_string()[..8]);
    let (project_id, _) = seed(&handle);
    pin(&project_id, &uuid::Uuid::new_v4().to_string());
    let id = json_body(&posted_message(&handle, serde_json::json!({ "text": "hello" })))["id"].as_str().expect("id").to_string();
    let mut rig = Rig::start("claude");
    rig.scene("rm");
    let r = crate::held_messages::for_thread(&handle, Some(&id), || {
        crate::workspace_msg::deliver_live_with_via(&rig.id(), &format!("[thread:{handle}] hello"), "owner", "", false, Duration::from_secs(1), "compose")
    });
    assert!(r.held(), "{r:?}");
    crate::held_messages::testing::age(&rig.id(), k2_core::msg_hold::HELD_MAX_AGE_MS + 1);
    let deadline = Instant::now() + Duration::from_secs(20);
    // The rig's folder is no workspace: it reaches nowhere.
    while doc_of(&handle, &id)["delivery"]["state"] != "failed" {
        assert!(Instant::now() < deadline, "never failed: {}", doc_of(&handle, &id));
        std::thread::sleep(Duration::from_millis(50));
    }
    // Why, in sentences, with none of the message's own words.
    assert_eq!(doc_of(&handle, &id)["delivery"]["reason"], "The agent didn't take it within 24 hours. Its workspace isn't on this server any more.");
    let snap = json_body(&dispatch("/cli/thread", &params_of(&[("addr", &handle)])).expect("GET /cli/thread"));
    let items = snap["items"].as_array().expect("items");
    assert_eq!(items.len(), 1, "the message itself is the only sign: {snap}");
}

/// Sending it again is a new post, and a file that has gone refuses the
/// whole post by name: nothing is dropped.
#[test]
fn sending_again_with_a_missing_file_is_refused_by_name() {
    let _home = crate::test_support::TempHome::new();
    let handle = format!("ovlfile{}", &uuid::Uuid::new_v4().to_string()[..8]);
    let (project_id, _) = seed(&handle);
    pin(&project_id, &uuid::Uuid::new_v4().to_string());
    let root = std::path::PathBuf::from(crate::thread_attachments::project_root(&project_id).expect("root"));
    std::fs::create_dir_all(&root).expect("workspace");
    std::fs::write(root.join("plan.md"), "the plan").expect("file");
    let again = serde_json::json!({ "text": "with its files", "attachments": [{ "path": "plan.md" }, { "path": "numbers.csv" }] });
    let r = posted_message(&handle, again);
    assert!(!r.status.starts_with("200"), "{}", r.body);
    let v = json_body(&r);
    assert!(v.to_string().contains("numbers.csv is not a file in this workspace (missing, or a folder)"), "{v}");
    let snap = json_body(&dispatch("/cli/thread", &params_of(&[("addr", &handle)])).expect("GET /cli/thread"));
    assert_eq!(snap["items"].as_array().map(Vec::len), Some(0), "nothing was posted: {snap}");
}

/// `in_inbox` and `failed` never change afterwards, a deleted message says
/// nothing, and a state said twice sends one frame.
#[test]
fn a_final_state_stays_and_a_repeat_sends_nothing() {
    let _home = crate::test_support::TempHome::new();
    let handle = format!("ovlfinal{}", &uuid::Uuid::new_v4().to_string()[..8]);
    let (project_id, _) = seed(&handle);
    pin(&project_id, &uuid::Uuid::new_v4().to_string());
    for last in ["in_inbox", "failed"] {
        let posted = json_body(&dispatch_post_as(
            "/cli/thread/post",
            &HashMap::new(),
            serde_json::json!({ "addr": handle, "text": format!("one {last}"), "via": "compose" }).to_string().as_bytes(),
            "owner",
        ));
        let id = posted["id"].as_str().expect("id").to_string();
        let mut rx = crate::overlay_ws::subscribe();
        for state in [Some("held_at_prompt"), Some("held_at_prompt"), Some(last), None, Some("held_at_prompt")] {
            set_delivery_state(&handle, &id, state, None).expect("set");
        }
        assert_eq!(doc_of(&handle, &id)["delivery"]["state"], last);
        let states: Vec<_> = frames_of(&mut rx, &id).into_iter().map(|(_, s)| s).collect();
        assert_eq!(states, vec![Some("held_at_prompt".to_string()), Some(last.to_string())]);
    }
    assert!(crate::boot_status::features().contains(&"thread-delivery-state-v1"), "clients can tell the server says it");
}

/// `reason` rides a final state, and a held one (what it waits for), on one
/// line, at most 200 characters; never the turn's wait.
#[test]
fn a_reason_is_for_a_final_or_held_state_and_is_cut() {
    use k2_core::overlay::doc::{DocDelivery, DELIVERY_REASON_MAX_CHARS};
    let wire = |d: &DocDelivery| serde_json::to_value(d).expect("json");
    let plain = wire(&DocDelivery::now("failed", None));
    assert!(plain.get("reason").is_none(), "nothing to add, no field: {plain}");
    assert!(wire(&DocDelivery::now("failed", Some("  "))).get("reason").is_none());
    assert!(wire(&DocDelivery::now("held_in_turn", Some("why"))).get("reason").is_none());
    assert_eq!(wire(&DocDelivery::now("held_at_prompt", Some("a question\n is open")))["reason"], "a question is open");
    assert_eq!(wire(&DocDelivery::now("in_inbox", Some("Its folder\n can't be\twritten.")))["reason"], "Its folder can't be written.");
    let fits = "é".repeat(DELIVERY_REASON_MAX_CHARS);
    assert_eq!(DocDelivery::now("failed", Some(&fits)).reason.as_deref(), Some(fits.as_str()));
    let cut = DocDelivery::now("failed", Some(&"é".repeat(DELIVERY_REASON_MAX_CHARS + 1))).reason.expect("reason");
    assert_eq!(cut.chars().count(), DELIVERY_REASON_MAX_CHARS);
    assert!(cut.ends_with('…'));
}

/// A kept message that can't be read after a restart: its Thread message
/// says it failed instead of waiting for ever.
#[test]
fn a_kept_message_that_cant_be_read_back_is_failed_on_the_thread() {
    let _home = crate::test_support::TempHome::new();
    let handle = format!("ovlbad{}", &uuid::Uuid::new_v4().to_string()[..8]);
    let (project_id, _) = seed(&handle);
    pin(&project_id, &uuid::Uuid::new_v4().to_string());
    let id = json_body(&posted_message(&handle, serde_json::json!({ "text": "hello" })))["id"].as_str().expect("id").to_string();
    set_delivery_state(&handle, &id, Some("held_at_prompt"), None).expect("held");
    let db = k2_core::db::shared();
    let key = uuid::Uuid::new_v4().to_string();
    let body = serde_json::json!({ "session": "s", "thread": { "addr": handle, "doc_id": id } }).to_string();
    let rows = {
        let conn = db.lock();
        k2_core::delivery_journal::record_held(&conn, &key, "s", &body, 1).expect("keep");
        vec![k2_core::delivery_journal::get(&conn, &key).expect("get").expect("row")]
    };
    assert_eq!(crate::held_messages::restore(&db, rows), 0, "nothing to wait for");
    let d = doc_of(&handle, &id)["delivery"].clone();
    assert_eq!(d["state"], "failed", "{d}");
    assert!(d["reason"].as_str().is_some_and(|r| r.ends_with("restarted and couldn't read it back.")), "{d}");
    assert_eq!(k2_core::delivery_journal::get(&db.lock(), &key).expect("get"), None, "dropped");
}

// ── a message the agent's pane holds ──────────────────────

/// The rig's session as a live agent pane with no link: what it is sent
/// waits in its queue.
fn claim_pane(sid: &str) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let now = chrono::Utc::now().timestamp_millis();
    k2_core::pane::sessions::mint_claim_in(&conn, sid, now).expect("claim");
    conn.execute("UPDATE pane_sessions SET state = 'live', contract_version = 3, agent_ready_at = ?2 WHERE session_id = ?1", rusqlite::params![sid, now])
        .expect("live");
    k2_core::pane::sessions::pty_cache::sync(&conn, sid);
}

/// A Thread message, posted: `(handle, its id)`.
fn thread_message(text: &str) -> (String, String) {
    let handle = format!("ovlpane{}", &uuid::Uuid::new_v4().to_string()[..8]);
    let (project_id, _) = seed(&handle);
    pin(&project_id, &uuid::Uuid::new_v4().to_string());
    let posted = json_body(&dispatch_post_as(
        "/cli/thread/post",
        &HashMap::new(),
        serde_json::json!({ "addr": handle, "text": text, "via": "compose" }).to_string().as_bytes(),
        "owner",
    ));
    (handle, posted["id"].as_str().expect("id").to_string())
}

/// The pane's newest command for the session: its number.
fn newest_seq(sid: &str) -> u64 {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row("SELECT MAX(seq) FROM pane_commands WHERE session_id = ?1", [sid], |r| r.get::<_, i64>(0)).expect("a command") as u64
}

/// The pane answers command `seq` (sent first), then the sinks run as
/// they do for a settle (`sink.rs` `moved`): a call still waiting on it is
/// woken (it tells its sender), then the worker runs.
fn pane_says(sid: &str, seq: u64, result: k5_agent_link::AckResult) {
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let now = chrono::Utc::now().timestamp_millis();
        k2_core::pane::commands::take_unsent(&conn, sid, 1, "r1", now).expect("sent");
        k2_core::pane::commands::record_ack(&conn, sid, seq, &result, now).expect("ack");
    }
    crate::pane_deliveries::waiter::bump_session(sid);
    crate::pane_deliveries::worker::handle(sid, seq);
}

fn wait_delivery(handle: &str, id: &str, want: Option<&str>) -> serde_json::Value {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let d = doc_of(handle, id).get("delivery").cloned();
        if d.as_ref().and_then(|d| d["state"].as_str()) == want {
            return d.unwrap_or(serde_json::Value::Null);
        }
        assert!(Instant::now() < deadline, "never {want:?}: {d:?}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// A person's message the pane holds says so, with the agent's name, and
/// names the pane's delivery; the line goes when the agent takes it.
#[test]
fn a_message_the_pane_holds_says_the_agent_is_working_until_it_takes_it() {
    let _home = crate::test_support::TempHome::new();
    let (handle, id) = thread_message("are the tests green?");
    let mut rig = Rig::start("claude");
    rig.scene("idle");
    let sid = rig.id();
    claim_pane(&sid);
    let r = crate::held_messages::for_thread(&handle, Some(&id), || {
        crate::workspace_msg::deliver_live_with_via(&sid, &format!("[thread:{handle}] are the tests green?"), "owner", "", false, Duration::from_millis(300), "compose")
    });
    assert!(r.success && !r.delivered() && r.pane.is_some(), "the pane holds it: {r:?}");
    let d = doc_of(&handle, &id)["delivery"].clone();
    assert_eq!(d["state"], "held_in_turn", "{d}");
    assert_eq!(d["label"], format!("Waiting: {handle} is still working"), "the finished words, with the agent's name");
    let seq = newest_seq(&sid);
    let pane_id: String = k2_core::db::shared().lock().query_row("SELECT delivery_id FROM pane_commands WHERE session_id = ?1 AND seq = ?2", rusqlite::params![sid, seq as i64], |r| r.get(0)).unwrap();
    assert_eq!(d["deliveryId"], pane_id.as_str(), "the pane's delivery, for its settle");
    pane_says(&sid, seq, k5_agent_link::AckResult::Accepted { turn_id: None });
    wait_delivery(&handle, &id, None);
}

/// The label names the agent as the rest of K5 does
/// (`agent_display_name`): its persona's `display_name`, not its `name`
/// nor the workspace's `projects.name`.
#[test]
fn a_held_message_names_the_agent_by_its_display_name() {
    let home = crate::test_support::TempHome::new();
    let (handle, id) = thread_message("are the tests green?");
    let path = home.path().join(format!("ws-{handle}"));
    let path = path.to_str().expect("utf-8 path").to_string();
    let persona = k2_core::workspace::agent_identity::workspace_agent_md_path(&path);
    std::fs::create_dir_all(persona.parent().expect("agent dir")).expect("agent dir");
    std::fs::write(&persona, "---\nname: scout\ndisplay_name: Test Scout\n---\nYou run the tests.\n").expect("persona");
    k2_core::db::shared().lock().execute("UPDATE projects SET path = ?1 WHERE name = ?2", rusqlite::params![path, handle]).expect("path");
    let mut rig = Rig::start("claude");
    rig.scene("idle");
    let sid = rig.id();
    claim_pane(&sid);
    let r = crate::held_messages::for_thread(&handle, Some(&id), || {
        crate::workspace_msg::deliver_live_with_via(&sid, &format!("[thread:{handle}] are the tests green?"), "owner", "", false, Duration::from_millis(300), "compose")
    });
    assert!(r.success && !r.delivered() && r.pane.is_some(), "the pane holds it: {r:?}");
    let d = doc_of(&handle, &id)["delivery"].clone();
    assert_eq!((d["state"].as_str(), d["label"].as_str()), (Some("held_in_turn"), Some("Waiting: Test Scout is still working")), "{d}");
}

/// A sidecar's Thread names it by its full address, as its header does
/// (`ws/reviewer`, not the bare `reviewer`).
#[test]
fn a_sidecars_message_names_it_by_its_full_address() {
    let _home = crate::test_support::TempHome::new();
    let handle = format!("ovlside{}", &uuid::Uuid::new_v4().to_string()[..8]);
    let (project_id, _) = seed(&handle);
    pin(&project_id, &uuid::Uuid::new_v4().to_string());
    sidecar(&project_id, &uuid::Uuid::new_v4().to_string(), "reviewer");
    let addr = format!("{handle}/reviewer");
    let id = json_body(&posted_message(&addr, serde_json::json!({ "text": "hello" })))["id"].as_str().expect("id").to_string();
    set_delivery_state(&addr, &id, Some("held_in_turn"), None).expect("set");
    let d = doc_of(&addr, &id)["delivery"].clone();
    assert_eq!((d["state"].as_str(), d["label"].as_str()), (Some("held_in_turn"), Some(format!("Waiting: {addr} is still working").as_str())), "{d}");
}

/// Refused (or failed) by the pane: the line says so for good, with the
/// sender's words.
#[test]
fn a_message_the_pane_refuses_says_not_delivered_with_why() {
    let _home = crate::test_support::TempHome::new();
    let (handle, id) = thread_message("deploy it");
    let mut rig = Rig::start("claude");
    rig.scene("idle");
    let sid = rig.id();
    claim_pane(&sid);
    crate::held_messages::for_thread(&handle, Some(&id), || {
        crate::workspace_msg::deliver_live_with_via(&sid, &format!("[thread:{handle}] deploy it"), "owner", "", false, Duration::from_millis(300), "compose")
    });
    assert_eq!(doc_of(&handle, &id)["delivery"]["state"], "held_in_turn");
    pane_says(&sid, newest_seq(&sid), k5_agent_link::AckResult::Refused { reason: "the agent is busy".into(), error_kind: None });
    let d = wait_delivery(&handle, &id, Some("failed"));
    assert_eq!(d["label"], "Not delivered");
    assert!(d["reason"].as_str().is_some_and(|r| r.contains("the agent is busy")), "{d}");
}

/// Held at a prompt, then released to a pane that holds it. The line moves
/// from "has a question open" to "is still working", and goes when the
/// agent takes it (never stuck at the prompt).
#[test]
fn a_held_message_released_to_a_pane_that_holds_it_is_not_stuck_at_the_prompt() {
    let _home = crate::test_support::TempHome::new();
    let (handle, id) = thread_message("are the tests green?");
    let mut rig = Rig::start("claude");
    rig.scene("rm");
    let sid = rig.id();
    let r = crate::held_messages::for_thread(&handle, Some(&id), || {
        crate::workspace_msg::deliver_live_with_via(&sid, &format!("[thread:{handle}] are the tests green?"), "owner", "", false, Duration::from_secs(1), "compose")
    });
    assert!(r.held(), "{r:?}");
    let d = doc_of(&handle, &id)["delivery"].clone();
    assert_eq!((d["state"].as_str(), d["label"].as_str()), (Some("held_at_prompt"), Some(format!("Waiting: {handle} has a question open").as_str())));
    claim_pane(&sid);
    rig.scene("idle");
    let d = wait_delivery(&handle, &id, Some("held_in_turn"));
    assert_eq!(d["label"], format!("Waiting: {handle} is still working"));
    pane_says(&sid, newest_seq(&sid), k5_agent_link::AckResult::Accepted { turn_id: None });
    wait_delivery(&handle, &id, None);
    assert_eq!(rig.received(), Vec::<String>::new(), "never typed into the pane's screen");
}

/// Released to a pane that holds it (the line says "is still working"),
/// then the raw CLI opens with the prompt up again and the pane refuses it
/// for that: nothing goes in, and it waits at the prompt again. Its line
/// says so again ("has a question open"), never "is still working" for a
/// message back in the hold; once the prompt is answered it goes in and
/// the line goes.
#[test]
fn a_released_message_the_raw_cli_takes_back_at_a_prompt_says_so_again() {
    use k2_core::pane::{commands, sessions};
    let _home = crate::test_support::TempHome::new();
    let (handle, id) = thread_message("are the tests green?");
    let mut rig = Rig::start("claude");
    rig.scene("rm");
    let sid = rig.id();
    let r = crate::held_messages::for_thread(&handle, Some(&id), || {
        crate::workspace_msg::deliver_live_with_via(&sid, &format!("[thread:{handle}] are the tests green?"), "owner", "", false, Duration::from_secs(1), "compose")
    });
    assert!(r.held(), "{r:?}");
    claim_pane(&sid);
    rig.scene("idle");
    wait_delivery(&handle, &id, Some("held_in_turn"));
    // The raw CLI opens with the prompt up again; the pane refuses it for that.
    rig.scene("rm");
    let seq = newest_seq(&sid);
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let now = chrono::Utc::now().timestamp_millis();
        commands::take_unsent(&conn, &sid, 1, "r1", now).expect("sent");
        assert!(sessions::set_raw(&conn, &sid, Some(sessions::RawFor::RawCli), now).expect("raw"), "the raw CLI has the PTY");
        let refused = k5_agent_link::AckResult::Refused { reason: k5_agent_link::RAW_OPEN_REASON.to_owned(), error_kind: None };
        commands::record_ack(&conn, &sid, seq, &refused, now + 1).expect("refused");
    }
    crate::pane_deliveries::waiter::bump_session(&sid);
    let d = wait_delivery(&handle, &id, Some("held_at_prompt"));
    assert_eq!(d["label"], format!("Waiting: {handle} has a question open"));
    rig.scene("idle");
    assert_eq!(rig.wait_received(1).len(), 1, "in once, after the answer");
    wait_delivery(&handle, &id, None);
}

/// The raw CLI opens, the pane refuses the message for that, and the sinks'
/// worker types it there and settles it before the call's answer reaches
/// its Thread line. The late answer finds it over: its line goes, never "is
/// still working" for good.
#[test]
fn a_raw_refusal_settled_before_the_answer_leaves_no_line_working() {
    use k2_core::pane::{commands, sessions};
    let _home = crate::test_support::TempHome::new();
    let (handle, id) = thread_message("are the tests green?");
    let mut rig = Rig::start("claude");
    rig.scene("idle");
    let sid = rig.id();
    claim_pane(&sid);
    // The call queues it and is answered held (its answer, kept for later).
    let tag = crate::pane_deliveries::Tag::new(k2_core::pane::origin::Origin::Compose, k5_agent_link::DeliverySource::Compose);
    let queued = crate::pane_deliveries::queue(&sid, &tag, "[from owner] are the tests green?", false, &tag.facts(&rig.live.cwd(), false)).expect("queued");
    let answer = crate::pane_deliveries::wait(queued, Duration::ZERO);
    assert!(answer.held(), "{answer:?}");
    let seq = answer.seq.expect("seq");
    // The worker runs first: refused for the raw CLI, typed there, settled.
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let now = chrono::Utc::now().timestamp_millis();
        commands::take_unsent(&conn, &sid, 1, "r1", now).expect("sent");
        assert!(sessions::set_raw(&conn, &sid, Some(sessions::RawFor::RawCli), now).expect("raw"));
        let refused = k5_agent_link::AckResult::Refused { reason: k5_agent_link::RAW_OPEN_REASON.to_owned(), error_kind: None };
        commands::record_ack(&conn, &sid, seq, &refused, now + 1).expect("refused");
    }
    crate::pane_deliveries::worker::handle(&sid, seq);
    assert_eq!(rig.wait_received(1).len(), 1, "typed through the raw CLI");
    // The call's answer arrives now.
    crate::held_messages::for_thread(&handle, Some(&id), || crate::pane_deliveries::thread_state::on_answer(&answer));
    wait_delivery(&handle, &id, None);
}

/// A held message's release, queued for the pane (its line says "is still
/// working" from the queueing). The raw CLI opens, the pane refuses it for
/// that, and the sinks' worker types it there and settles the line before
/// the call's answer (held) reaches it. The late answer writes nothing: the
/// line stays gone, never "is still working" again, and no second frame.
#[test]
fn a_released_raw_refusal_settled_before_the_answer_leaves_no_line_working() {
    use k2_core::pane::{commands, sessions};
    let _home = crate::test_support::TempHome::new();
    let (handle, id) = thread_message("are the tests green?");
    let mut rig = Rig::start("claude");
    rig.scene("idle");
    let sid = rig.id();
    claim_pane(&sid);
    // The release queues it, and its line says the pane holds it.
    let tag = crate::pane_deliveries::Tag::new(k2_core::pane::origin::Origin::Compose, k5_agent_link::DeliverySource::Compose);
    let queued = crate::pane_deliveries::queue(&sid, &tag, "[from owner] are the tests green?", false, &tag.facts(&rig.live.cwd(), false)).expect("queued");
    let seq = queued.seq();
    crate::held_messages::testing::releasing_for(&handle, &id, || crate::pane_deliveries::thread_state::on_queued(&sid, seq));
    assert_eq!(doc_of(&handle, &id)["delivery"]["state"], "held_in_turn", "the pane holds it from the queueing");
    // The call is answered held (its answer, kept for later).
    let answer = crate::pane_deliveries::wait(queued, Duration::ZERO);
    assert!(answer.held(), "{answer:?}");
    // The worker runs first: refused for the raw CLI, typed there, settled.
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let now = chrono::Utc::now().timestamp_millis();
        commands::take_unsent(&conn, &sid, 1, "r1", now).expect("sent");
        assert!(sessions::set_raw(&conn, &sid, Some(sessions::RawFor::RawCli), now).expect("raw"));
        let refused = k5_agent_link::AckResult::Refused { reason: k5_agent_link::RAW_OPEN_REASON.to_owned(), error_kind: None };
        commands::record_ack(&conn, &sid, seq, &refused, now + 1).expect("refused");
    }
    crate::pane_deliveries::worker::handle(&sid, seq);
    assert_eq!(rig.wait_received(1).len(), 1, "typed through the raw CLI");
    wait_delivery(&handle, &id, None);
    // The call's answer arrives now, on the release's thread.
    let mut rx = crate::overlay_ws::subscribe();
    crate::held_messages::testing::releasing_for(&handle, &id, || crate::pane_deliveries::thread_state::on_answer(&answer));
    let d = doc_of(&handle, &id).get("delivery").cloned();
    assert!(d.is_none(), "the line stays gone, never \"is still working\" again: {d:?}");
    assert_eq!(frames_of(&mut rx, &id), Vec::<(i64, Option<String>)>::new(), "no second frame");
}
