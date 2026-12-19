//! T9 (prd-retire-agent-v1 S1 §3.7): which agent a name means.
//! The case: a local "Support Desk" (handle
//! `support-desk`) and a local "Web Team" (`web-team`), both retired, beside
//! the live agents of the same names on another server.

use super::*;
use k2_core::agent_retirement as ar;

const PB: &str = "aaaaaaaa-0000-4000-8000-0000000000b1";
const KW: &str = "aaaaaaaa-0000-4000-8000-0000000000b2";
const ME: &str = "aaaaaaaa-0000-4000-8000-0000000000b3";

fn seed() {
    let db = k2_core::db::shared();
    let conn = db.lock();
    for (id, name, handle, path) in [
        (PB, "Support Desk", "support-desk", "/tmp/k2-ar-t9/support-desk"),
        (KW, "Web Team", "web-team", "/tmp/k2-ar-t9/web-team"),
        (ME, "Coordinator", "coordinator", "/tmp/k2-ar-t9/coordinator"),
    ] {
        conn.execute("INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?4)", rusqlite::params![id, name, path, handle])
            .expect("a workspace");
    }
    for (agent, display) in [("support-desk", "Support Desk"), ("web-team", "Web Team")] {
        conn.execute(
            "INSERT INTO workspace_remote_connections (id, source_project_id, remote_addr, host, agent, remote_display_name) \
             VALUES (?1, ?2, ?3, 'office.k2.dev', ?4, ?5)",
            rusqlite::params![format!("rc-{agent}"), ME, format!("{agent}::office.k2.dev"), agent, display],
        )
        .expect("a federated connection");
    }
    // The caller's workspace is connected to both local agents (an agent
    // sees only the local workspaces it may reach).
    for other in [PB, KW] {
        conn.execute(
            "INSERT INTO workspace_relations (id, source_project_id, target_project_id) VALUES (?1, ?2, ?3)",
            rusqlite::params![format!("rel-{other}"), ME, other],
        )
        .expect("a local connection");
    }
}

fn retire(id: &str) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    ar::set(
        &conn,
        &ar::Retirement {
            project_id: id.into(),
            retired_at: 1_764_115_200_000,
            retired_by: "owner-token".into(),
            door: "owner-token".into(),
            note: String::new(),
            successor: String::new(),
        },
        &[],
    )
    .expect("retire");
}

/// T9: both names, retired locally, resolve to the live agents on office,
/// from the caller's workspace and from the owner's shell; the handles
/// still reach the local retired workspaces (they answer agent_retired).
/// Bite: let retired rows match a display name (then "Support Desk" is
/// ambiguous), or prefer the local one.
#[test]
fn t9_retired_local_names_resolve_to_the_federated_agents() {
    let _db = k2_core::db::scoped_for_test();
    seed();
    retire(PB);
    retire(KW);
    for caller in [Some(ME), None] {
        assert_eq!(resolve(caller, "Support Desk"), Resolved::Remote { addr: "support-desk::office.k2.dev".into() }, "{caller:?}");
        assert_eq!(resolve(caller, "support desk"), Resolved::Remote { addr: "support-desk::office.k2.dev".into() }, "{caller:?}");
        assert_eq!(resolve(caller, "Web Team"), Resolved::Remote { addr: "web-team::office.k2.dev".into() }, "{caller:?}");
        match resolve(caller, "support-desk") {
            Resolved::Local { project_id, .. } => assert_eq!(project_id, PB, "the handle is the local retired one"),
            other => panic!("{other:?}"),
        }
        match resolve(caller, "web-team") {
            Resolved::Local { project_id, .. } => assert_eq!(project_id, KW),
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(resolve(Some(ME), "support-desk::office.k2.dev"), Resolved::Remote { addr: "support-desk::office.k2.dev".into() }, "name::host is exact");
}

/// T9: with the local agents LIVE, the display name names two agents and
/// is refused, listing both full addresses (even though both are live).
/// Bite: prefer the local one.
#[test]
fn t9_two_live_agents_with_one_name_are_ambiguous() {
    let _db = k2_core::db::scoped_for_test();
    seed();
    for caller in [Some(ME), None] {
        assert_eq!(
            resolve(caller, "Support Desk"),
            Resolved::Ambiguous { candidates: vec!["support-desk".into(), "support-desk::office.k2.dev".into()] },
            "{caller:?}"
        );
        assert_eq!(
            resolve(caller, "Web Team"),
            Resolved::Ambiguous { candidates: vec!["web-team".into(), "web-team::office.k2.dev".into()] },
            "{caller:?}"
        );
    }
    let r = ambiguous_response("Support Desk", &["support-desk".into(), "support-desk::office.k2.dev".into()]);
    assert!(r.status.starts_with("409"));
    let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
    assert_eq!(v["reason"], "ambiguous_name");
    assert_eq!(v["candidates"], serde_json::json!(["support-desk", "support-desk::office.k2.dev"]));
}

/// Another workspace's federated connections don't count for a caller in
/// a workspace (they do for the owner's shell).
#[test]
fn only_the_callers_own_connections_count() {
    let _db = k2_core::db::scoped_for_test();
    seed();
    retire(PB);
    let other = "aaaaaaaa-0000-4000-8000-0000000000b4";
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("INSERT INTO projects (id, name, path, handle) VALUES (?1, 'Other', '/tmp/k2-ar-t9/other', 'other')", [other]).expect("ws");
    }
    assert_eq!(resolve(Some(other), "Support Desk"), Resolved::Miss);
    assert_eq!(resolve(None, "Support Desk"), Resolved::Remote { addr: "support-desk::office.k2.dev".into() });
}

/// An agent's lookup never lists or names a local workspace it
/// isn't connected to: a display name it shares with one of the caller's
/// own federated connections resolves to that connection (not
/// `ambiguous_name` listing the local handle), and `/cli/address/resolve`
/// answers an exact handle with `miss`, as for an unknown name. The
/// owner's shell still sees both.
/// Bite: let `Reach::sees_local` see every workspace.
#[test]
fn s4_an_agent_never_sees_a_local_workspace_it_isnt_connected_to() {
    let _db = k2_core::db::scoped_for_test();
    seed();
    let other = "aaaaaaaa-0000-4000-8000-0000000000b5";
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("INSERT INTO projects (id, name, path, handle) VALUES (?1, 'Other', '/tmp/k2-ar-t9/other5', 'other5')", [other]).expect("ws");
        conn.execute(
            "INSERT INTO workspace_remote_connections (id, source_project_id, remote_addr, host, agent, remote_display_name) \
             VALUES ('rc-o5', ?1, 'support-desk::office.k2.dev', 'office.k2.dev', 'support-desk', 'Support Desk')",
            [other],
        )
        .expect("its own federated connection");
    }
    // PB is live and local, but `other` isn't connected to it: its display
    // name isn't a candidate (no `ambiguous_name` listing `support-desk`).
    assert_eq!(resolve(Some(other), "Support Desk"), Resolved::Remote { addr: "support-desk::office.k2.dev".into() });
    assert_eq!(resolve(Some(other), "Web Team"), Resolved::Miss, "an unconnected display name");
    // An exact handle is that workspace; the route's connection gate
    // answers for it.
    match resolve(Some(other), "support-desk") {
        Resolved::Local { project_id, .. } => assert_eq!(project_id, PB),
        r => panic!("{r:?}"),
    }
    match resolve(Some(other), "other5") {
        Resolved::Local { project_id, .. } => assert_eq!(project_id, other, "itself"),
        r => panic!("{r:?}"),
    }
    // The owner's shell sees every local workspace.
    match resolve(None, "support-desk") {
        Resolved::Local { project_id, .. } => assert_eq!(project_id, PB),
        r => panic!("{r:?}"),
    }
    // /cli/address/resolve answers the same, passport or shell tab.
    let mut p = std::collections::HashMap::new();
    p.insert("q".to_string(), "support-desk".to_string());
    let v: serde_json::Value = serde_json::from_str(&handle_resolve(&p, Some(other)).body).expect("json");
    assert_eq!(v["kind"], "miss", "{v}");
    let v: serde_json::Value = serde_json::from_str(&handle_resolve(&p, Some(ME)).body).expect("json");
    assert_eq!((v["kind"].as_str(), v["addr"].as_str()), (Some("local"), Some("support-desk")), "{v}");
}
