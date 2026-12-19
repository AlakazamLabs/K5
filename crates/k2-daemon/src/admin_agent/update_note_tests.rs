use super::*;
use crate::admin_agent::fixture_tests::*;
use k2_core::admin_agent as core;
use k2_core::db::schema::WorkspaceSession;
use serde_json::Value;

/// 12 October 2026, noon UTC, and the update on 20 December.
const ON: i64 = 1_791_806_400;
const UPDATE: i64 = 1_797_768_000;

/// An agent with a Thread, its switch turned on at `on`.
fn admin(e: &Env, name: &str, on: Option<i64>) -> String {
    let (ws, _) = seed(e, "adm");
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute("UPDATE projects SET name = ?1 WHERE id = ?2", [name, ws.as_str()]).expect("name");
    let conv = uuid::Uuid::new_v4().to_string();
    WorkspaceSession::upsert(&conn, &format!("ws-{conv}"), &ws, None, Some(&conv), "claude", "system", "running").expect("its Thread");
    if let Some(at) = on {
        core::set_agent(&conn, &ws, true, "owner", at, &[]).expect("its switch");
    }
    ws
}

fn server_on(at: i64) {
    let db = k2_core::db::shared();
    core::set_server(&db.lock(), true, "owner", at).expect("the server's switch");
}

fn lines(ws: &str) -> Vec<Value> {
    let params = std::collections::HashMap::from([("addr".to_string(), crate::permission::present::workspace_handle(ws))]);
    let r = crate::overlay_routes::dispatch("/cli/thread", &params).expect("the Thread's route");
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let v: Value = serde_json::from_str(&r.body).expect("json");
    v["items"].as_array().expect("items").iter().map(|i| i["doc"].clone()).filter(|d| d["systemNotice"]["code"] == CODE).collect()
}

/// Bite: drop the per-agent mark and the second boot says it again.
#[test]
fn an_admin_agent_that_was_on_before_the_update_is_named_once() {
    let e = env();
    k2_core::app_settings::update(serde_json::json!({ "ownerTimezone": "America/Denver" })).expect("the owner's clock");
    let ws = admin(&e, "Harbor", Some(ON));
    server_on(ON);
    assert!(tell_once(UPDATE, UPDATE + 60));
    let said = lines(&ws);
    assert_eq!(said.len(), 1, "{said:?}");
    assert_eq!(said[0]["body"], "Harbor is this server's Admin Agent (turned on 12 Oct). Settings → Access → Permission Cards.");
    assert_eq!(said[0]["author"]["kind"], "system", "K2's own line: {}", said[0]);
    assert_eq!(said[0]["systemNotice"]["kind"], "info", "nothing to confirm: {}", said[0]);
    assert!(said[0]["systemNotice"].get("actions").is_none_or(|a| a.as_array().is_some_and(Vec::is_empty)), "{}", said[0]);
    for boot in [UPDATE + 3_600, UPDATE + 86_400] {
        assert!(tell_once(boot, boot + 60));
    }
    assert_eq!(lines(&ws).len(), 1, "never again");
}

/// Bite: take every stored admin agent and each of these gets a line.
#[test]
fn nobody_is_told_of_a_switch_that_is_off_or_was_turned_on_since() {
    let e = env();
    let off = admin(&e, "Harbor", Some(ON));
    assert!(tell_once(UPDATE, UPDATE + 60), "the server's switch is off: nothing starts");
    assert!(lines(&off).is_empty());
    // A first boot with no admin agent settles it: one turned on later is the owner's own step.
    server_on(UPDATE + 100);
    assert!(tell_once(UPDATE + 3_600, UPDATE + 3_700));
    assert!(lines(&off).is_empty());
}

/// Only the one that was on before the update is named.
#[test]
fn an_agent_turned_on_after_the_update_is_not_named() {
    let e = env();
    let since = admin(&e, "Harbor", Some(UPDATE + 5));
    let before = admin(&e, "Quay", Some(ON));
    let never = admin(&e, "Pier", None);
    server_on(ON);
    assert!(tell_once(UPDATE, UPDATE + 60));
    assert_eq!((lines(&since).len(), lines(&before).len(), lines(&never).len()), (0, 1, 0));
}

/// An agent whose Thread can't be written is told at a later try; the
/// others aren't told twice.
#[test]
fn a_thread_that_cant_be_written_yet_is_tried_again() {
    let e = env();
    let a = admin(&e, "Harbor", Some(ON));
    let (b, _) = seed(&e, "late");
    {
        let db = k2_core::db::shared();
        core::set_agent(&db.lock(), &b, true, "owner", ON, &[]).expect("its switch");
    }
    server_on(ON);
    assert!(!tell_once(UPDATE, UPDATE + 60), "one has no Thread yet");
    assert_eq!(lines(&a).len(), 1);
    assert!(lines(&a)[0]["body"].as_str().expect("body").contains("one of this server's Admin Agents"));
    {
        let db = k2_core::db::shared();
        let conv = uuid::Uuid::new_v4().to_string();
        WorkspaceSession::upsert(&db.lock(), &format!("ws-{conv}"), &b, None, Some(&conv), "claude", "system", "running").expect("its Thread");
    }
    assert!(tell_once(UPDATE, UPDATE + 90));
    assert_eq!((lines(&a).len(), lines(&b).len()), (1, 1));
}

#[test]
fn the_day_is_the_owners_and_names_the_year_only_when_it_isnt_this_one() {
    assert_eq!(day(ON, UPDATE, Some("UTC")), "12 Oct");
    // 03:00 UTC on the 13th is still the 12th in Denver.
    assert_eq!(day(ON + 15 * 3_600, UPDATE, Some("America/Denver")), "12 Oct");
    assert_eq!(day(ON + 15 * 3_600, UPDATE, Some("UTC")), "13 Oct");
    assert_eq!(day(ON, ON + 366 * 86_400, Some("UTC")), "12 Oct 2026");
}

/// The server's data moved to a computer that can't fence an agent: a
/// fenced admin agent stays on, and its owner hears once that it runs
/// without its fence here, whether or not the update's line was said
/// before. Each line leaves an audit row. Bite: ask `DONE` first and the
/// moved one is never named.
#[test]
fn a_fenced_admin_agent_moved_to_a_computer_without_fences_stays_on_and_is_named() {
    const HERE: &str = " On this computer it runs without a fence.";
    for moved_later in [true, false] {
        let e = env();
        let _on = core::prereqs::forced::set(true);
        k2_core::app_settings::update(serde_json::json!({ "ownerTimezone": "America/Denver" })).expect("the owner's clock");
        let ws = admin(&e, "Harbor", Some(ON));
        set_fence(&ws, true);
        server_on(ON);
        if moved_later {
            let _linux = crate::admin_agent::fence_box::set(true);
            assert!(tell_once(UPDATE, UPDATE + 60));
            assert_eq!(lines(&ws).len(), 1);
            assert!(!lines(&ws)[0]["body"].as_str().expect("body").contains(HERE), "it has its fence there");
        }
        let _mac = crate::admin_agent::fence_box::set(false);
        for boot in [UPDATE + 3_600, UPDATE + 86_400] {
            assert!(tell_once(boot, boot + 60));
        }
        let said = lines(&ws);
        assert_eq!(said.len(), if moved_later { 2 } else { 1 }, "once here: {said:?}");
        let bodies: Vec<&str> = said.iter().map(|l| l["body"].as_str().expect("body")).collect();
        assert!(bodies.contains(&"Harbor is this server's Admin Agent (turned on 12 Oct). On this computer it runs without a fence. Settings → Access → Permission Cards."), "{bodies:?}");
        assert!(core::actor_is_admin(&ws), "no pause: its owner turned it on");
        let audit = std::fs::read_to_string(k2_core::auth_audit::path()).expect("the audit file");
        assert_eq!(audit.matches(&format!("agent {ws} on at start")).count(), said.len(), "{audit}");
        assert_eq!(audit.matches("without its fence on this computer").count(), 1, "{audit}");
    }
}
