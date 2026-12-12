//! S5b: the vendor session id written back (`pane::write_back`), on the
//! shared test store with the overlay (the pinned Thread moves with its
//! pin), and the readers that trust a pane-reported pin: disk adoption
//! keeps it, and the resolver resumes it with no read of the vendor's
//! files, until a resume the agent can't do takes that trust away.

use rusqlite::params;

use super::sessions;
use super::write_back::{distrust, pin_reported_by_pane, write_back, WriteBack, NOT_SHAPED, PANE_KEYED, RESERVED_KEY};
use crate::db::schema::{WorkspaceSession, WorkspaceTabSession};

const NOW: i64 = 1_800_000_000_000;

fn db() -> std::sync::Arc<crate::db::DbLock> {
    crate::db::init_for_tests()
}

/// A workspace whose folder exists and holds no vendor files.
fn workspace(tag: &str) -> (String, String) {
    let db = db();
    let conn = db.lock();
    let id = uuid::Uuid::new_v4().to_string();
    let path = std::env::temp_dir().join(format!("k5wb-{tag}-{}", &id[..8]));
    std::fs::create_dir_all(&path).unwrap();
    let path = path.display().to_string();
    conn.execute("INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)", params![id, format!("wb-{tag}-{}", &id[..8]), path]).unwrap();
    (id, path)
}

/// A pane session of `harness`, its LaunchSpec resuming `resumes` if any.
fn pane(harness: &str, resumes: Option<&str>) -> String {
    let db = db();
    let conn = db.lock();
    let sid = uuid::Uuid::new_v4().to_string();
    sessions::mint_claim_in(&conn, &sid, NOW).unwrap();
    let spec: k5_agent_link::LaunchSpec = serde_json::from_value(serde_json::json!({
        "harness": harness, "protocol_argv": [harness, "agent", "stdio"], "raw_argv": [harness],
        "approval_mode": "never", "profile": {"no_response_timeout_secs": 60},
        "resume_vendor_session_id": resumes
    }))
    .unwrap();
    sessions::set_launch_spec_in(&conn, &sid, &spec, NOW).unwrap();
    sid
}

/// The door's pin: `id` pre-minted (never started) under `harness`.
fn premint_pin(project_id: &str, id: &str, harness: &str) {
    {
        let db = db();
        let conn = db.lock();
        WorkspaceSession::upsert(&conn, &format!("ws-{id}"), project_id, None, Some(id), harness, "user", "running").unwrap();
    }
    crate::workspace::resume_chat::note_unstarted_pin(project_id, id);
}

fn pin(project_id: &str) -> (Option<String>, String) {
    let db = db();
    let conn = db.lock();
    let r = WorkspaceSession::get(&conn, project_id).unwrap().unwrap();
    (r.session_id, r.harness)
}

fn bodies(conv: &str) -> Vec<String> {
    crate::overlay::read_thread(conv, 0).unwrap().into_iter().filter_map(|i| i.doc.body).collect()
}

/// The pinned chat: the pin moves from the door's pre-minted id
/// to the vendor's, with the pane's harness, and the pinned
/// Thread moves with it, the person's first message still there; a repeat
/// (a re-hello) changes nothing.
#[test]
fn the_pinned_chat_re_pins_and_its_thread_moves_with_it() {
    let (pid, _) = workspace("pin");
    let premint = uuid::Uuid::new_v4().to_string();
    let vendor = uuid::Uuid::new_v4().to_string();
    premint_pin(&pid, &premint, "claude");
    {
        let db = db();
        let conn = db.lock();
        crate::overlay::post_thread(&conn, &premint, &pid, "owner", "wb-pin", "the first message", "thread").unwrap();
    }
    let sid = pane("grok", None);
    let db = db();
    {
        let conn = db.lock();
        assert_eq!(write_back(&conn, &pid, &pid, &sid, &vendor).unwrap(), WriteBack::Repinned { from: Some(premint.clone()) });
        sessions::note_session_event(&conn, &sid, Some(&vendor), NOW).unwrap();
    }
    assert_eq!(pin(&pid), (Some(vendor.clone()), "grok".to_owned()), "the vendor's id, with the pane's harness");
    assert_eq!(bodies(&vendor), ["the first message"], "the Thread moved with the pin");
    assert!(bodies(&premint).is_empty(), "nothing left on the old key");
    let conn = db.lock();
    assert!(pin_reported_by_pane(&conn, &pid, &vendor, "grok"), "trusted as this workspace's pane-reported pin");
    assert!(!pin_reported_by_pane(&conn, &pid, &vendor, "claude"), "never under another harness");
    assert_eq!(write_back(&conn, &pid, &pid, &sid, &vendor).unwrap(), WriteBack::Unchanged, "idempotent");
}

/// The write-back re-pins only from the id the session launched
/// with. A person picks an older chat; the old pane then re-sends its id
/// (a re-hello): nothing moves and nothing merges. Nor does a report
/// move a pin that isn't the session's own (an older chat a person picked
/// before the agent answered).
#[test]
fn a_pin_a_person_changed_is_never_re_pinned_or_merged() {
    let (pid, _) = workspace("m3");
    let premint = uuid::Uuid::new_v4().to_string();
    let vendor = uuid::Uuid::new_v4().to_string();
    premint_pin(&pid, &premint, "grok");
    let sid = pane("grok", None);
    let db = db();
    {
        let conn = db.lock();
        assert!(matches!(write_back(&conn, &pid, &pid, &sid, &vendor).unwrap(), WriteBack::Repinned { .. }));
        sessions::note_session_event(&conn, &sid, Some(&vendor), NOW).unwrap();
        // The person picks an older chat, with its own Thread.
        WorkspaceSession::update_session_id_and_harness(&conn, &pid, "older-chat", "grok").unwrap();
        crate::overlay::post_thread(&conn, "older-chat", &pid, "owner", "wb-m3", "an older message", "thread").unwrap();
        assert!(matches!(write_back(&conn, &pid, &pid, &sid, &vendor).unwrap(), WriteBack::Left(_)), "a re-sent session event");
    }
    assert_eq!(pin(&pid).0.as_deref(), Some("older-chat"), "the person's pick stays");
    assert_eq!(bodies("older-chat"), ["an older message"], "its Thread stays where it is");
    // A session with no vendor id stored yet, while the pin is not this
    // launch's.
    let other = pane("grok", None);
    let conn = db.lock();
    assert!(matches!(write_back(&conn, &pid, &pid, &other, &uuid::Uuid::new_v4().to_string()).unwrap(), WriteBack::Left(_)));
    assert_eq!(WorkspaceSession::get(&conn, &pid).unwrap().unwrap().session_id.as_deref(), Some("older-chat"));
}

/// A tab is stamped with the vendor's id (the tab adoption S5a's mute took
/// from the transcript follower); a sidecar waiting for its own adoption,
/// a heartbeat's lane and an API host session are left alone.
#[test]
fn a_tab_is_stamped_and_the_others_are_left_alone() {
    let (pid, path) = workspace("tab");
    let pg = uuid::Uuid::new_v4().to_string();
    let agent = format!("tab-{pg}");
    let sid = pane("grok", None);
    let db = db();
    let conn = db.lock();
    conn.execute(
        "INSERT INTO workspace_tab_sessions (project_id, pane_group_id, agent_name, command, args_json, cwd, last_seen_at) VALUES (?1, ?2, ?3, 'grok', '[]', ?4, unixepoch())",
        params![pid, pg, agent, path],
    )
    .unwrap();
    let tab1 = uuid::Uuid::new_v4().to_string();
    assert_eq!(write_back(&conn, &pid, &agent, &sid, &tab1).unwrap(), WriteBack::Stamped { pane_group_id: pg.clone() });
    let tab = WorkspaceTabSession::get_by_agent_name(&conn, &pid, &agent).unwrap().unwrap();
    assert_eq!(tab.session_id.as_deref(), Some(tab1.as_str()));
    assert_eq!(write_back(&conn, &pid, &agent, &sid, &tab1).unwrap(), WriteBack::Unchanged);

    let pg2 = uuid::Uuid::new_v4().to_string();
    let side = format!("tab-{pg2}");
    conn.execute(
        "INSERT INTO workspace_tab_sessions (project_id, pane_group_id, agent_name, command, args_json, cwd, last_seen_at, adopt_since) VALUES (?1, ?2, ?3, 'grok', '[]', ?4, unixepoch(), 1)",
        params![pid, pg2, side, path],
    )
    .unwrap();
    assert!(matches!(write_back(&conn, &pid, &side, &sid, &uuid::Uuid::new_v4().to_string()).unwrap(), WriteBack::Left(_)), "the sidecar's own adoption");
    assert_eq!(WorkspaceTabSession::get_by_agent_name(&conn, &pid, &side).unwrap().unwrap().session_id, None);
    for other in [format!("{pid}:hb:daily"), format!("api-owner-{pg}")] {
        assert!(matches!(write_back(&conn, &pid, &other, &sid, &uuid::Uuid::new_v4().to_string()).unwrap(), WriteBack::Left(_)), "{other}");
    }
    assert!(WorkspaceSession::get(&conn, &pid).unwrap().is_none(), "no pin was written for any of them");
}

/// Disk adoption keeps a pin an agent pane of this workspace reported,
/// and the resolver resumes it with no read of the vendor's files, though
/// no file for it is on disk here; the trust is this workspace's own.
#[test]
fn a_pane_reported_pin_is_kept_by_adoption_and_resumed_without_the_disk() {
    let (pid, path) = workspace("resume");
    let premint = uuid::Uuid::new_v4().to_string();
    let vendor = uuid::Uuid::new_v4().to_string();
    premint_pin(&pid, &premint, "grok");
    let sid = pane("grok", None);
    {
        let db = db();
        let conn = db.lock();
        write_back(&conn, &pid, &pid, &sid, &vendor).unwrap();
        let other = uuid::Uuid::new_v4().to_string();
        assert!(!pin_reported_by_pane(&conn, &other, &vendor, "grok"), "another workspace never trusts it");
    }
    let adapter = crate::workspace::provider_resume::provider_resume_for_provider("grok").unwrap();
    assert!(!adapter.session_file_exists(&vendor, &path), "no vendor file for it on disk");
    assert_eq!(crate::workspace::provider_resume::adopt_discovered_session("grok", &path).as_deref(), Some(vendor.as_str()), "adoption keeps it");
    let args = crate::workspace::resume_chat::resolve_resume_chat_args(&path).expect("resumes, never main_chat_missing");
    assert!(args.resumed_existing && args.resume_session == vendor, "{:?}", args.to_json());
    let tail: Vec<&str> = args.args.iter().rev().take(2).map(String::as_str).collect();
    assert_eq!(tail, [vendor.as_str(), "--resume"], "K2's own Grok resume grammar: {:?}", args.args);
}

/// Once a resume of the pin fails (the agent can't resume, or has lost the
/// session), the pin isn't trusted with no disk read: the next launch takes
/// the resolver's missing-chat path, with its guidance, instead of failing
/// the same way every time.
#[test]
fn a_failed_resume_hands_the_pin_to_the_missing_chat_path() {
    let (pid, path) = workspace("m5");
    let premint = uuid::Uuid::new_v4().to_string();
    let vendor = uuid::Uuid::new_v4().to_string();
    premint_pin(&pid, &premint, "grok");
    let sid = pane("grok", None);
    {
        let db = db();
        let conn = db.lock();
        write_back(&conn, &pid, &pid, &sid, &vendor).unwrap();
        assert!(distrust(&conn, &pid, &vendor).unwrap(), "the mark is cleared");
        assert!(!distrust(&conn, &pid, &vendor).unwrap(), "once");
        assert!(!pin_reported_by_pane(&conn, &pid, &vendor, "grok"));
    }
    assert_eq!(pin(&pid).0.as_deref(), Some(vendor.as_str()), "the pin itself stays (it is the person's conversation)");
    let err = crate::workspace::resume_chat::resolve_resume_chat_args(&path).expect_err("not resumed blind");
    assert!(err.contains(&vendor), "the missing-chat path names it: {err}");
}

/// Two workspaces, each with a pinned chat (a pre-minted, never started
/// pin, as the door leaves it) and a message in its Thread; the first's
/// pane session, launched from its pin. `(a, a's pin, b, b's pin, a's
/// pane)`.
fn two_workspaces(tag: &str) -> (String, String, String, String, String) {
    let (a, _) = workspace(&format!("{tag}-a"));
    let (b, _) = workspace(&format!("{tag}-b"));
    let (pa, pb) = (uuid::Uuid::new_v4().to_string(), uuid::Uuid::new_v4().to_string());
    premint_pin(&a, &pa, "grok");
    premint_pin(&b, &pb, "grok");
    {
        let db = db();
        let conn = db.lock();
        crate::overlay::post_thread(&conn, &pa, &a, "owner", "wb-a", "a's message", "thread").unwrap();
        crate::overlay::post_thread(&conn, &pb, &b, "owner", "wb-b", "b's message", "thread").unwrap();
    }
    let sid = pane("grok", None);
    (a, pa, b, pb, sid)
}

/// Both pins and both Threads are as they were, and nothing is trusted.
fn nothing_moved(a: &str, pa: &str, b: &str, pb: &str) {
    assert_eq!(pin(a).0.as_deref(), Some(pa), "a's pin");
    assert_eq!(pin(b).0.as_deref(), Some(pb), "b's pin");
    assert_eq!(bodies(pa), ["a's message"], "a's Thread");
    assert_eq!(bodies(pb), ["b's message"], "b's Thread");
    let db = db();
    let conn = db.lock();
    let marks: i64 = conn
        .query_row("SELECT COUNT(*) FROM workspace_sessions WHERE project_id IN (?1, ?2) AND pane_session_id IS NOT NULL", params![a, b], |r| r.get(0))
        .unwrap();
    assert_eq!(marks, 0, "no trust mark");
    let owner = |c: &str| crate::overlay::catalog::get(&conn, c).unwrap().map(|(o, _, _)| o);
    assert_eq!((owner(pa).as_deref(), owner(pb).as_deref()), (Some(a), Some(b)), "each Thread still its own workspace's");
}

/// A pane reporting the id another workspace pins is refused (as
/// `resume_chat`'s `reusable_pin` would refuse it): nothing moves, nothing
/// merges, no trust mark. Nor does its tab take it.
#[test]
fn a_pane_reporting_another_workspaces_pinned_id_is_refused() {
    let (a, pa, b, pb, sid) = two_workspaces("m1-pin");
    let db = db();
    {
        let conn = db.lock();
        assert_eq!(write_back(&conn, &a, &a, &sid, &pb).unwrap(), WriteBack::Left("a pinned chat already holds the id"));
    }
    nothing_moved(&a, &pa, &b, &pb);
    // A tab of a's reporting it.
    let pg = uuid::Uuid::new_v4().to_string();
    let agent = format!("tab-{pg}");
    let tab_sid = pane("grok", None);
    {
        let conn = db.lock();
        conn.execute(
            "INSERT INTO workspace_tab_sessions (project_id, pane_group_id, agent_name, command, args_json, cwd, last_seen_at) VALUES (?1, ?2, ?3, 'grok', '[]', '/tmp', unixepoch())",
            params![a, pg, agent],
        )
        .unwrap();
        assert!(matches!(write_back(&conn, &a, &agent, &tab_sid, &pb).unwrap(), WriteBack::Left(_)));
        assert_eq!(WorkspaceTabSession::get_by_agent_name(&conn, &a, &agent).unwrap().unwrap().session_id, None, "the tab is not stamped");
    }
    nothing_moved(&a, &pa, &b, &pb);
}

/// An id whose Thread another workspace owns (a
/// conversation of b's that b doesn't pin) is refused for a's pin and
/// for a's tab: nothing moves or merges, no trust mark.
#[test]
fn a_pane_reporting_an_id_whose_thread_another_workspace_owns_is_refused() {
    let (a, pa, b, pb, sid) = two_workspaces("m1-thread");
    let owned = uuid::Uuid::new_v4().to_string();
    let db = db();
    {
        let conn = db.lock();
        crate::overlay::post_thread(&conn, &owned, &b, "owner", "wb-b2", "b's older chat", "thread").unwrap();
        assert_eq!(write_back(&conn, &a, &a, &sid, &owned).unwrap(), WriteBack::Left("its Thread is another workspace's"));
    }
    nothing_moved(&a, &pa, &b, &pb);
    assert_eq!(bodies(&owned), ["b's older chat"], "b's older Thread stays b's");
    let pg = uuid::Uuid::new_v4().to_string();
    let agent = format!("tab-{pg}");
    let tab_sid = pane("grok", None);
    let conn = db.lock();
    conn.execute(
        "INSERT INTO workspace_tab_sessions (project_id, pane_group_id, agent_name, command, args_json, cwd, last_seen_at) VALUES (?1, ?2, ?3, 'grok', '[]', '/tmp', unixepoch())",
        params![a, pg, agent],
    )
    .unwrap();
    assert_eq!(write_back(&conn, &a, &agent, &tab_sid, &owned).unwrap(), WriteBack::Left("its Thread is another workspace's"));
    assert_eq!(crate::overlay::catalog::get(&conn, &owned).unwrap().map(|(o, _, _)| o).as_deref(), Some(b.as_str()));
}

/// An id another tab holds (of another workspace, or of this one) is
/// refused for the pinned chat and for a different tab; nothing moves, the
/// holder keeps it, no trust mark.
#[test]
fn a_pane_reporting_another_tabs_id_is_refused() {
    let (a, pa, b, pb, sid) = two_workspaces("m1-tab");
    let held = uuid::Uuid::new_v4().to_string();
    let (pg_b, pg_a, pg_a2) = (uuid::Uuid::new_v4().to_string(), uuid::Uuid::new_v4().to_string(), uuid::Uuid::new_v4().to_string());
    let db = db();
    let tab_sid = pane("grok", None);
    {
        let conn = db.lock();
        conn.execute(
            "INSERT INTO workspace_tab_sessions (project_id, pane_group_id, agent_name, command, args_json, cwd, last_seen_at, session_id) VALUES (?1, ?2, ?3, 'grok', '[]', '/tmp', unixepoch(), ?4)",
            params![b, pg_b, format!("tab-{pg_b}"), held],
        )
        .unwrap();
        assert_eq!(write_back(&conn, &a, &a, &sid, &held).unwrap(), WriteBack::Left("another tab already holds the id"), "another workspace's tab");
        for pg in [&pg_a, &pg_a2] {
            conn.execute(
                "INSERT INTO workspace_tab_sessions (project_id, pane_group_id, agent_name, command, args_json, cwd, last_seen_at) VALUES (?1, ?2, ?3, 'grok', '[]', '/tmp', unixepoch())",
                params![a, pg, format!("tab-{pg}")],
            )
            .unwrap();
        }
        assert_eq!(write_back(&conn, &a, &format!("tab-{pg_a}"), &tab_sid, &held).unwrap(), WriteBack::Left("another tab already holds the id"));
        // This workspace's own tab holds one; its other tab reports it.
        let mine = uuid::Uuid::new_v4().to_string();
        WorkspaceTabSession::stamp_session_id(&conn, &a, &pg_a, &mine).unwrap();
        let other_sid = pane("grok", None);
        assert_eq!(write_back(&conn, &a, &format!("tab-{pg_a2}"), &other_sid, &mine).unwrap(), WriteBack::Left("another tab already holds the id"));
        assert_eq!(write_back(&conn, &a, &a, &sid, &mine).unwrap(), WriteBack::Left("another tab already holds the id"), "nor the pinned chat");
        assert_eq!(WorkspaceTabSession::get_by_agent_name(&conn, &a, &format!("tab-{pg_a2}")).unwrap().unwrap().session_id, None);
        assert_eq!(WorkspaceTabSession::get_by_agent_name(&conn, &b, &format!("tab-{pg_b}")).unwrap().unwrap().session_id.as_deref(), Some(held.as_str()));
        // A tab never takes the pinned chat's id either.
        assert_eq!(write_back(&conn, &a, &format!("tab-{pg_a2}"), &other_sid, &pa).unwrap(), WriteBack::Left("a pinned chat already holds the id"));
    }
    nothing_moved(&a, &pa, &b, &pb);
}

/// An id not of the vendor's shape (a leading `-`, shell or `.cmd` launcher
/// metacharacters, over-long, or not a UUID for grok) is refused by the
/// write-back (pin and tab), never stored from the `session` event, never
/// trusted, and never resumed blind.
#[test]
fn a_badly_shaped_vendor_id_is_refused_everywhere() {
    let (pid, path) = workspace("m2");
    let premint = uuid::Uuid::new_v4().to_string();
    premint_pin(&pid, &premint, "grok");
    let long = "a".repeat(257);
    let bad = ["-rf", "--resume", "x&y", "x|y", "x<y", "x>y", "x^y", "x%y", "x\"y", long.as_str(), "vendor-not-a-uuid"];
    let db = db();
    for id in bad {
        let sid = pane("grok", None);
        let conn = db.lock();
        assert_eq!(write_back(&conn, &pid, &pid, &sid, id).unwrap(), WriteBack::Left(NOT_SHAPED), "{id:?}: the pin");
        sessions::note_session_event(&conn, &sid, Some(id), NOW).unwrap();
        let row = sessions::get(&conn, &sid).unwrap().unwrap();
        assert_eq!(row.vendor_session_id, None, "{id:?}: never stored");
        assert_eq!(row.agent_ready_at, Some(NOW), "{id:?}: the readiness still is");
        drop(conn);
        assert_eq!(pin(&pid).0.as_deref(), Some(premint.as_str()), "{id:?}: the pin is as it was");
    }
    // A tab: refused too.
    let pg = uuid::Uuid::new_v4().to_string();
    let agent = format!("tab-{pg}");
    {
        let conn = db.lock();
        conn.execute(
            "INSERT INTO workspace_tab_sessions (project_id, pane_group_id, agent_name, command, args_json, cwd, last_seen_at) VALUES (?1, ?2, ?3, 'grok', '[]', ?4, unixepoch())",
            params![pid, pg, agent, path],
        )
        .unwrap();
        for id in bad {
            let sid = pane("grok", None);
            assert_eq!(write_back(&conn, &pid, &agent, &sid, id).unwrap(), WriteBack::Left(NOT_SHAPED), "{id:?}: the tab");
        }
        assert_eq!(WorkspaceTabSession::get_by_agent_name(&conn, &pid, &agent).unwrap().unwrap().session_id, None);
    }
    // A plain id is taken for a vendor whose ids aren't UUIDs; agy, like
    // grok, takes only a UUID.
    {
        let conn = db.lock();
        let plain = pane("pi", None);
        sessions::note_session_event(&conn, &plain, Some("ses_01.x:y-z"), NOW).unwrap();
        assert_eq!(sessions::get(&conn, &plain).unwrap().unwrap().vendor_session_id.as_deref(), Some("ses_01.x:y-z"));
        let agy = pane("agy", None);
        sessions::note_session_event(&conn, &agy, Some("ses_01.x:y-z"), NOW).unwrap();
        assert_eq!(sessions::get(&conn, &agy).unwrap().unwrap().vendor_session_id, None, "agy: a non-UUID is never stored");
        assert_eq!(write_back(&conn, &pid, &pid, &agy, "ses_01.x:y-z").unwrap(), WriteBack::Left(NOT_SHAPED), "agy: nor written back");
        let agy_id = uuid::Uuid::new_v4().to_string();
        sessions::note_session_event(&conn, &agy, Some(&agy_id), NOW).unwrap();
        assert_eq!(sessions::get(&conn, &agy).unwrap().unwrap().vendor_session_id.as_deref(), Some(agy_id.as_str()), "agy: a UUID is");
    }
    // A pin marked pane-reported but not of the shape (a store written with
    // no shape check) is never trusted, and never resumed blind.
    for id in ["-rf", "x&y", "vendor-not-a-uuid"] {
        {
            let conn = db.lock();
            WorkspaceSession::update_session_id_and_harness(&conn, &pid, id, "grok").unwrap();
            conn.execute("UPDATE workspace_sessions SET pane_session_id = ?2 WHERE project_id = ?1", params![pid, id]).unwrap();
            assert!(!pin_reported_by_pane(&conn, &pid, id, "grok"), "{id:?}: never trusted");
        }
        match crate::workspace::resume_chat::resolve_resume_chat_args(&path) {
            Ok(args) => assert!(!args.args.iter().any(|a| a.contains(id)), "{id:?} on the line: {:?}", args.args),
            // The missing-chat path, not any error.
            Err(e) => assert!(crate::workspace::resume_chat::is_main_chat_missing(&e), "{id:?}: {e}"),
        }
    }
}

/// At most one re-pin per pane session. Once the session has a vendor id
/// stored (its report re-pinned), a second, different id from the same
/// session (while the pin is still the stored one) moves nothing: neither
/// the pin nor the Thread.
#[test]
fn a_second_different_id_from_the_same_session_never_re_pins() {
    let (pid, _) = workspace("once");
    let premint = uuid::Uuid::new_v4().to_string();
    premint_pin(&pid, &premint, "grok");
    {
        let db = db();
        let conn = db.lock();
        crate::overlay::post_thread(&conn, &premint, &pid, "owner", "wb-once", "the first message", "thread").unwrap();
    }
    let sid = pane("grok", None);
    let (first, second) = (uuid::Uuid::new_v4().to_string(), uuid::Uuid::new_v4().to_string());
    let db = db();
    {
        let conn = db.lock();
        assert!(matches!(write_back(&conn, &pid, &pid, &sid, &first).unwrap(), WriteBack::Repinned { .. }));
        sessions::note_session_event(&conn, &sid, Some(&first), NOW).unwrap();
        assert_eq!(write_back(&conn, &pid, &pid, &sid, &second).unwrap(), WriteBack::Left("this session has already reported its vendor id"));
    }
    assert_eq!(pin(&pid).0.as_deref(), Some(first.as_str()), "the pin stays on the stored id");
    assert_eq!(bodies(&first), ["the first message"], "the Thread stays where the re-pin put it");
    assert!(bodies(&second).is_empty());
}

/// The trust mark follows its pin. Any other write that moves the pin (a
/// person's pick, a refresh's upsert, a canonical swap's) drops it, so a
/// pin that later comes back to the pane-reported id is not trusted with no
/// disk read.
#[test]
fn a_re_pin_elsewhere_and_back_is_not_trusted() {
    let (pid, _) = workspace("follow");
    let premint = uuid::Uuid::new_v4().to_string();
    premint_pin(&pid, &premint, "grok");
    let sid = pane("grok", None);
    let vendor = uuid::Uuid::new_v4().to_string();
    let db = db();
    let conn = db.lock();
    assert!(matches!(write_back(&conn, &pid, &pid, &sid, &vendor).unwrap(), WriteBack::Repinned { .. }));
    assert!(pin_reported_by_pane(&conn, &pid, &vendor, "grok"), "the write-back's own move keeps its mark: the pin moves first, then the mark");
    let older = uuid::Uuid::new_v4().to_string();
    // A person's pick, then back.
    WorkspaceSession::update_session_id_and_harness(&conn, &pid, &older, "grok").unwrap();
    WorkspaceSession::update_session_id_and_harness(&conn, &pid, &vendor, "grok").unwrap();
    assert!(!pin_reported_by_pane(&conn, &pid, &vendor, "grok"), "a pick elsewhere and back: not trusted");
    // Trusted again by a write-back, then a refresh's upsert elsewhere and back.
    conn.execute("UPDATE workspace_sessions SET pane_session_id = ?2 WHERE project_id = ?1", params![pid, vendor]).unwrap();
    assert!(pin_reported_by_pane(&conn, &pid, &vendor, "grok"));
    WorkspaceSession::upsert(&conn, &format!("ws-{older}"), &pid, None, Some(&older), "grok", "user", "running").unwrap();
    WorkspaceSession::update_session_id(&conn, &pid, &vendor).unwrap();
    assert!(!pin_reported_by_pane(&conn, &pid, &vendor, "grok"), "a refresh elsewhere and back: not trusted");
    // The same id written again keeps it.
    conn.execute("UPDATE workspace_sessions SET pane_session_id = ?2 WHERE project_id = ?1", params![pid, vendor]).unwrap();
    WorkspaceSession::update_session_id(&conn, &pid, &vendor).unwrap();
    assert!(pin_reported_by_pane(&conn, &pid, &vendor, "grok"), "the same pin rewritten stays trusted");
}

/// A ticket's (`ticket:<id>`) or a project's (`project:<group>`) Thread key
/// is never a workspace's conversation. Under a harness whose plain rule
/// would let it through, a pane reporting one is refused for the pinned chat
/// and for a tab, whether or not that Thread exists yet and whoever owns it:
/// nothing moves, merges or is marked.
#[test]
fn a_ticket_or_project_key_is_never_taken_for_the_pin_or_a_tab() {
    let (pid, path) = workspace("m3");
    let premint = uuid::Uuid::new_v4().to_string();
    premint_pin(&pid, &premint, "pi");
    let db = db();
    {
        let conn = db.lock();
        crate::overlay::post_thread(&conn, &premint, &pid, "owner", "wb-m3k", "the pinned chat", "thread").unwrap();
    }
    let group = uuid::Uuid::new_v4().to_string();
    let own_ticket = format!("ticket:{}", uuid::Uuid::new_v4());
    {
        // This workspace's own ticket, with its discussion already there.
        let conn = db.lock();
        crate::overlay::catalog::ensure_conversation(&conn, &own_ticket, &pid).unwrap();
    }
    let pg = uuid::Uuid::new_v4().to_string();
    let agent = format!("tab-{pg}");
    {
        let conn = db.lock();
        conn.execute(
            "INSERT INTO workspace_tab_sessions (project_id, pane_group_id, agent_name, command, args_json, cwd, last_seen_at) VALUES (?1, ?2, ?3, 'pi', '[]', ?4, unixepoch())",
            params![pid, pg, agent, path],
        )
        .unwrap();
    }
    for key in [format!("project:{group}"), own_ticket.clone(), format!("ticket:{}", uuid::Uuid::new_v4()), "project:".into(), "ticket:".into()] {
        assert!(k5_agent_link::vendor_session_id_ok("pi", &key), "{key}: the plain rule alone would let it through");
        let conn = db.lock();
        let sid = pane("pi", None);
        assert_eq!(write_back(&conn, &pid, &pid, &sid, &key).unwrap(), WriteBack::Left(RESERVED_KEY), "{key}: the pin");
        let tab_sid = pane("pi", None);
        assert_eq!(write_back(&conn, &pid, &agent, &tab_sid, &key).unwrap(), WriteBack::Left(RESERVED_KEY), "{key}: the tab");
        assert!(conn.is_autocommit(), "{key}: no savepoint left open");
        let owner = crate::overlay::catalog::get(&conn, &key).unwrap().map(|(o, _, _)| o);
        if key == own_ticket {
            assert_eq!(owner.as_deref(), Some(pid.as_str()), "the ticket's own row, untouched");
        } else {
            assert_eq!(owner, None, "{key}: no Thread made for it");
        }
        drop(conn);
        assert!(bodies(&key).is_empty(), "{key}: nothing merged in");
    }
    assert_eq!(pin(&pid).0.as_deref(), Some(premint.as_str()), "the pin is as it was");
    assert_eq!(bodies(&premint), ["the pinned chat"], "its Thread is where it was");
    let conn = db.lock();
    assert_eq!(WorkspaceTabSession::get_by_agent_name(&conn, &pid, &agent).unwrap().unwrap().session_id, None, "the tab is not stamped");
    let marks: i64 = conn.query_row("SELECT COUNT(*) FROM workspace_sessions WHERE project_id = ?1 AND pane_session_id IS NOT NULL", params![pid], |r| r.get(0)).unwrap();
    assert_eq!(marks, 0, "no trust mark");
}

/// Each write-back runs in one savepoint. A refusal leaves nothing behind
/// (and no savepoint open), a failure part way undoes the pin's move and
/// its mark, and a re-pin commits.
#[test]
fn a_write_back_stands_whole_or_leaves_nothing() {
    let (pid, _) = workspace("n1");
    let premint = uuid::Uuid::new_v4().to_string();
    premint_pin(&pid, &premint, "grok");
    let db = db();
    {
        let conn = db.lock();
        crate::overlay::post_thread(&conn, &premint, &pid, "owner", "wb-n1", "the first message", "thread").unwrap();
    }
    let vendor = uuid::Uuid::new_v4().to_string();
    let conn = db.lock();
    // A refusal (another workspace's pin): nothing written, nothing open.
    let (other, _) = workspace("n1-other");
    let theirs = uuid::Uuid::new_v4().to_string();
    WorkspaceSession::upsert(&conn, &format!("ws-{theirs}"), &other, None, Some(&theirs), "grok", "user", "running").unwrap();
    let sid = pane("grok", None);
    assert!(matches!(write_back(&conn, &pid, &pid, &sid, &theirs).unwrap(), WriteBack::Left(_)));
    assert!(conn.is_autocommit(), "a refusal leaves no savepoint open");
    // A failure after the pin moved: all of it undone.
    super::write_back::fail_next_move_for_tests();
    let err = write_back(&conn, &pid, &pid, &sid, &vendor).expect_err("the Thread move fails");
    assert!(err.contains("the pin is as it was"), "{err}");
    assert!(conn.is_autocommit(), "nor does a failure");
    assert_eq!(WorkspaceSession::get(&conn, &pid).unwrap().unwrap().session_id.as_deref(), Some(premint.as_str()), "the pin's move undone");
    assert!(!pin_reported_by_pane(&conn, &pid, &vendor, "grok"), "and its mark");
    // The re-pin itself commits.
    assert!(matches!(write_back(&conn, &pid, &pid, &sid, &vendor).unwrap(), WriteBack::Repinned { .. }));
    assert!(conn.is_autocommit());
    assert!(pin_reported_by_pane(&conn, &pid, &vendor, "grok"));
}

/// Every Thread key kind the overlay knows
/// (`overlay::key_kind::KeyKind`) but a workspace's own is refused, for
/// the pinned chat and for a tab, under a harness whose plain rule would
/// let it through: nothing moves, merges or is marked. Each kind's key is
/// built by the code that mints it, and reads back as that kind. A kind
/// added to `KeyKind` must be added to the match below (it won't compile
/// otherwise), and then to `KeyKind::ALL`, which this test walks.
#[test]
fn every_thread_key_that_isnt_a_workspaces_own_is_refused() {
    use crate::overlay::key_kind::{kind_of, KeyKind};
    let id = uuid::Uuid::new_v4().to_string();
    let key_of = |k: KeyKind| -> Option<String> {
        match k {
            KeyKind::Workspace => None,
            KeyKind::Ticket => Some(crate::overlay::ticket::conversation_id(&id)),
            KeyKind::Project => Some(crate::overlay::project::conversation_id(&id)),
            KeyKind::GrokBot => Some(crate::external_agents::collect::conversation_id("bot-1")),
            KeyKind::Import => Some(format!("{}{id}", crate::overlay::transfer::IMPORT_KEY_PREFIX)),
            KeyKind::GrokBotAddress => Some(crate::external_agents::collect::address("bot-1")),
            KeyKind::VoiceChat => Some(crate::overlay::voice_chat::conversation_id(&id, "alice")),
        }
    };
    let bare = |k: KeyKind| -> &'static str {
        match k {
            KeyKind::Workspace => "",
            KeyKind::Ticket => crate::overlay::ticket::TICKET_PREFIX,
            KeyKind::Project => crate::overlay::project::PROJECT_PREFIX,
            KeyKind::GrokBot => crate::external_agents::collect::GROKBOT_PREFIX,
            KeyKind::Import => crate::overlay::transfer::IMPORT_KEY_PREFIX,
            KeyKind::GrokBotAddress => crate::external_agents::collect::ADDR_PREFIX,
            KeyKind::VoiceChat => crate::overlay::voice_chat::VC_PREFIX,
        }
    };
    // A workspace's own keys: a vendor's UUID, a pane key, a hermes-shaped id.
    let hermes = "20261128_143022_a1b2c3d4";
    assert!(k5_agent_link::vendor_session_id_ok("hermes", hermes) && !hermes.contains(':'), "a hermes id is a plain token with no ':'");
    for own in [id.as_str(), hermes, "6f1c2d3e-4a5b-4c6d-8e7f-a1b2c3d4e5f6"] {
        assert_eq!(kind_of(own), KeyKind::Workspace, "{own}");
    }
    assert!(crate::overlay::transfer::is_import_key(&key_of(KeyKind::Import).unwrap()));
    // A Grok Bot's address in any case, as the routes read it.
    assert_eq!(crate::external_agents::collect::parse_addr(&key_of(KeyKind::GrokBotAddress).unwrap()), Some("bot-1"));
    assert_eq!(kind_of("GB:bot-1"), KeyKind::GrokBotAddress, "any case");

    let (pid, path) = workspace("kinds");
    let premint = uuid::Uuid::new_v4().to_string();
    premint_pin(&pid, &premint, "pi");
    let db = db();
    {
        let conn = db.lock();
        crate::overlay::post_thread(&conn, &premint, &pid, "owner", "wb-kinds", "the pinned chat", "thread").unwrap();
    }
    let pg = uuid::Uuid::new_v4().to_string();
    let agent = format!("tab-{pg}");
    {
        let conn = db.lock();
        conn.execute(
            "INSERT INTO workspace_tab_sessions (project_id, pane_group_id, agent_name, command, args_json, cwd, last_seen_at) VALUES (?1, ?2, ?3, 'pi', '[]', ?4, unixepoch())",
            params![pid, pg, agent, path],
        )
        .unwrap();
    }
    let mut checked = 0;
    for kind in KeyKind::ALL {
        let Some(key) = key_of(kind) else { continue };
        assert_eq!(kind_of(&key), kind, "{key}: reads back as its kind");
        assert_eq!(kind_of(bare(kind)), kind, "{kind:?}: a bare prefix counts");
        for k in [key.clone(), bare(kind).to_owned()] {
            assert!(k5_agent_link::vendor_session_id_ok("pi", &k), "{k}: the plain rule alone would let it through");
            let conn = db.lock();
            let sid = pane("pi", None);
            assert_eq!(write_back(&conn, &pid, &pid, &sid, &k).unwrap(), WriteBack::Left(RESERVED_KEY), "{kind:?} {k}: the pin");
            let tab_sid = pane("pi", None);
            assert_eq!(write_back(&conn, &pid, &agent, &tab_sid, &k).unwrap(), WriteBack::Left(RESERVED_KEY), "{kind:?} {k}: the tab");
            assert!(conn.is_autocommit(), "{k}: no savepoint left open");
            assert_eq!(crate::overlay::catalog::get(&conn, &k).unwrap(), None, "{k}: no Thread made for it");
            drop(conn);
            assert!(bodies(&k).is_empty(), "{k}: nothing merged in");
        }
        checked += 1;
    }
    assert_eq!(checked, KeyKind::ALL.len() - 1, "every kind but a workspace's own");
    assert_eq!(pin(&pid).0.as_deref(), Some(premint.as_str()), "the pin is as it was");
    assert_eq!(bodies(&premint), ["the pinned chat"], "its Thread is where it was");
    let conn = db.lock();
    assert_eq!(WorkspaceTabSession::get_by_agent_name(&conn, &pid, &agent).unwrap().unwrap().session_id, None, "the tab is not stamped");
    let marks: i64 = conn.query_row("SELECT COUNT(*) FROM workspace_sessions WHERE project_id = ?1 AND pane_session_id IS NOT NULL", params![pid], |r| r.get(0)).unwrap();
    assert_eq!(marks, 0, "no trust mark");
}

/// A tab or sidecar not adopted yet keys its Thread on its pane
/// key (often a UUID). A pane reporting that key, from this workspace's
/// pinned chat, another tab, or another workspace, is refused: no other
/// tab's Thread is merged or taken.
#[test]
fn a_pane_reporting_an_unadopted_tabs_pane_key_is_refused() {
    let (a, pa, b, pb, sid) = two_workspaces("p15");
    let key = uuid::Uuid::new_v4().to_string();
    let (pg_mine, pg_other) = (uuid::Uuid::new_v4().to_string(), uuid::Uuid::new_v4().to_string());
    let db = db();
    {
        let conn = db.lock();
        for (pid, pg) in [(&a, format!("tab-{key}")), (&a, pg_mine.clone()), (&b, pg_other.clone())] {
            conn.execute(
                "INSERT INTO workspace_tab_sessions (project_id, pane_group_id, agent_name, command, args_json, cwd, last_seen_at) VALUES (?1, ?2, ?3, 'grok', '[]', '/tmp', unixepoch())",
                params![pid, pg, if pg.starts_with("tab-") { pg.clone() } else { format!("tab-{pg}") }],
            )
            .unwrap();
        }
        crate::overlay::post_thread(&conn, &key, &a, "owner", "p15", "the unadopted tab's message", "thread").unwrap();
        assert_eq!(write_back(&conn, &a, &a, &sid, &key).unwrap(), WriteBack::Left(PANE_KEYED), "the pinned chat");
        let tab_sid = pane("grok", None);
        assert_eq!(write_back(&conn, &a, &format!("tab-{pg_mine}"), &tab_sid, &key).unwrap(), WriteBack::Left(PANE_KEYED), "another tab here");
        let other_sid = pane("grok", None);
        assert_eq!(write_back(&conn, &b, &format!("tab-{pg_other}"), &other_sid, &key).unwrap(), WriteBack::Left(PANE_KEYED), "a tab elsewhere");
        assert_eq!(WorkspaceTabSession::get_by_agent_name(&conn, &a, &format!("tab-{pg_mine}")).unwrap().unwrap().session_id, None);
    }
    assert_eq!(bodies(&key), ["the unadopted tab's message"], "its Thread stays its own");
    nothing_moved(&a, &pa, &b, &pb);
}

/// The store half: the Thread's rows move in the overlay's own store and then the
/// write-back fails before its SQLite commit. The pin stays, the rows are already
/// under the vendor's id; the same report again (the link re-sends a batch whose
/// write-back failed) re-pins and the Thread is whole under the new pin. A guard on
/// the order (its failing case is the link's test,
/// `a_write_back_that_fails_after_the_thread_moved_is_healed_by_the_resent_batch`).
#[test]
fn a_write_back_that_fails_after_the_thread_moved_heals_on_the_next_report() {
    let (pid, _) = workspace("p13");
    let premint = uuid::Uuid::new_v4().to_string();
    premint_pin(&pid, &premint, "grok");
    let db = db();
    {
        let conn = db.lock();
        crate::overlay::post_thread(&conn, &premint, &pid, "owner", "p13", "the first message", "thread").unwrap();
    }
    let vendor = uuid::Uuid::new_v4().to_string();
    let sid = pane("grok", None);
    let conn = db.lock();
    super::write_back::fail_after_next_move_for_tests();
    write_back(&conn, &pid, &pid, &sid, &vendor).expect_err("fails after the move");
    assert!(conn.is_autocommit());
    assert_eq!(WorkspaceSession::get(&conn, &pid).unwrap().unwrap().session_id.as_deref(), Some(premint.as_str()), "the pin stays");
    drop(conn);
    assert_eq!(bodies(&vendor), ["the first message"], "the rows already moved");
    let conn = db.lock();
    assert!(matches!(write_back(&conn, &pid, &pid, &sid, &vendor).unwrap(), WriteBack::Repinned { .. }));
    assert_eq!(WorkspaceSession::get(&conn, &pid).unwrap().unwrap().session_id.as_deref(), Some(vendor.as_str()));
    assert!(pin_reported_by_pane(&conn, &pid, &vendor, "grok"));
    assert_eq!(crate::overlay::catalog::get(&conn, &vendor).unwrap().map(|(owner, _, _)| owner).as_deref(), Some(pid.as_str()), "the catalog caught up");
    drop(conn);
    assert_eq!(bodies(&vendor), ["the first message"], "whole under the new pin");
}
