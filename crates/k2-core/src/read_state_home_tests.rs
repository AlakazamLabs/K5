//! home-badge-chats-v1 (0.47.7): the phone's badge counts chats with
//! something new, and `homeChats` only the agents on the person's Home on
//! this server. `total` / `waitingTotal` keep counting messages (the
//! desktop's sums and shipped phones read them).

use super::*;
use crate::test_env::TempHome;

/// A fresh migrated DB in a temp home with this server's identity key, so
/// rows can name this server by its id.
fn setup() -> (TempHome, crate::db::TestDbGuard, String) {
    let home = TempHome::new();
    let db = crate::db::scoped_for_test();
    let sid = crate::federation::identity::server_id().expect("this server's id");
    (home, db, sid)
}

fn agent(conn: &Connection, handle: &str) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    conn.execute(
        "INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)",
        params![id, handle, format!("/tmp/hb-{id}")],
    )
    .expect("seed agent");
    id
}

/// `n` agent posts on a new Thread of `project`; the Thread's id.
fn busy(conn: &Connection, project: &str, n: usize) -> String {
    let conv = format!("hb-conv-{}", uuid::Uuid::new_v4());
    for i in 0..n {
        overlay::post_thread(conn, &conv, project, "hb-agent", "hb-agent", &format!("line {i}"), "thread").expect("post");
    }
    conv
}

fn put_home(conn: &Connection, person: &str, home_id: &str, deleted: bool) {
    conn.execute(
        "INSERT INTO homes_items (person, kind, home_id, address, name, ord, updated_at, device_id, deleted, seq) \
         VALUES (?1, 'home', ?2, '', 'Main', 'V', 1, 'dev-a', ?3, 1)",
        params![person, home_id, deleted as i64],
    )
    .expect("home");
}

fn put_row(conn: &Connection, person: &str, home_id: &str, address: &str, workspace_id: Option<&str>, deleted: bool) {
    conn.execute(
        "INSERT INTO homes_items (person, kind, home_id, address, label, workspace_id, ord, updated_at, device_id, deleted, seq) \
         VALUES (?1, 'row', ?2, ?3, 'x', ?4, 'V', 1, 'dev-a', ?5, 1)",
        params![person, home_id, address, workspace_id, deleted as i64],
    )
    .expect("row");
}

fn owner() -> Person {
    Person::of_login(&People::default(), "owner")
}

#[test]
fn forty_five_busy_agents_nobody_has_on_home_give_a_home_badge_of_zero() {
    let (_home, g, sid) = setup();
    let h = g.handle();
    let conn = h.lock();
    let mine = agent(&conn, "hb-mine");
    put_home(&conn, "owner", "h1", false);
    put_row(&conn, "owner", "h1", &format!("hb-mine::{sid}"), Some(&mine), false);
    for i in 0..45 {
        let a = agent(&conn, &format!("hb-busy-{i}"));
        busy(&conn, &a, 3);
    }
    let s = summary(&conn, &owner(), now_secs()).expect("summary");
    assert_eq!(s.totals.total, 135, "messages still counted in total (the desktop's sums)");
    assert_eq!(
        s.totals.chats,
        ChatCounts { chats: 45, home_chats: 0, home_known: true },
        "45 chats with something new, none of them on Home"
    );
}

#[test]
fn two_home_chats_with_many_unread_give_two_and_reading_one_gives_one() {
    let (_home, g, sid) = setup();
    let h = g.handle();
    let conn = h.lock();
    let a = agent(&conn, "hb-ada");
    let b = agent(&conn, "hb-ben");
    put_home(&conn, "owner", "h1", false);
    // One row by its workspace id, one by its handle on this server only.
    put_row(&conn, "owner", "h1", &format!("hb-ada::{sid}"), Some(&a), false);
    put_row(&conn, "owner", "h1", &format!("hb-ben::{sid}"), None, false);
    let ca = busy(&conn, &a, UNREAD_CAP as usize + 20);
    // Two Threads of one agent are one chat.
    busy(&conn, &b, 30);
    busy(&conn, &b, 2);
    let other = agent(&conn, "hb-elsewhere");
    busy(&conn, &other, 5);
    let now = now_secs();
    let s = summary(&conn, &owner(), now).expect("summary");
    assert_eq!(s.totals.chats, ChatCounts { chats: 3, home_chats: 2, home_known: true });
    assert!(ack(&conn, "owner", KIND_THREAD, &ca, None).expect("read ada"));
    let s = summary(&conn, &owner(), now).expect("summary");
    assert_eq!(s.totals.chats, ChatCounts { chats: 2, home_chats: 1, home_known: true }, "reading a chat clears it at once");
    // Muted unread leaves the count; a waiting card brings it back.
    let cb: Vec<String> = s.items.iter().filter(|i| i.project_id.as_deref() == Some(b.as_str())).map(|i| i.id.clone()).collect();
    for c in &cb {
        set_mute(&conn, "owner", KIND_THREAD, c, true, None).expect("mute");
    }
    assert_eq!(totals(&conn, &owner(), now).expect("t").chats.home_chats, 0);
    overlay::post_choice(&conn, &cb[0], &b, "hb-agent", "hb-agent", "Ship?", vec!["Go".into()], false, None).expect("ask");
    assert_eq!(totals(&conn, &owner(), now).expect("t").chats.home_chats, 1, "a waiting card is something new");
}

#[test]
fn a_server_without_the_persons_home_counts_every_chat() {
    let (_home, g, _sid) = setup();
    let h = g.handle();
    let conn = h.lock();
    for i in 0..3 {
        let a = agent(&conn, &format!("hb-nohome-{i}"));
        busy(&conn, &a, 7);
    }
    // Someone else's Home here changes nothing for the owner.
    put_home(&conn, "ada", "h1", false);
    let s = summary(&conn, &owner(), now_secs()).expect("summary");
    assert_eq!(s.totals.chats, ChatCounts { chats: 3, home_chats: 3, home_known: false });
    assert_eq!(s.totals.chats.home_scope(), "all");
    // A deleted Home is no Home either.
    put_home(&conn, "owner", "gone", true);
    assert!(!totals(&conn, &owner(), now_secs()).expect("t").chats.home_known);
}

#[test]
fn home_workspaces_match_this_server_only() {
    let (_home, g, sid) = setup();
    let h = g.handle();
    let conn = h.lock();
    let by_ws = agent(&conn, "hb-byws");
    let by_handle = agent(&conn, "hb-byhandle");
    let clone = agent(&conn, "hb-clone");
    let host_key = agent(&conn, "hb-hostkey");
    let removed = agent(&conn, "hb-removed");
    let in_gone_home = agent(&conn, "hb-gonehome");
    let other_server = "0123456789abcdef";
    assert_ne!(sid, other_server);
    assert_eq!(crate::homes_sync::home_workspaces(&conn, "owner", Some(&sid)).expect("none"), None, "no Home here");
    put_home(&conn, "owner", "h1", false);
    put_home(&conn, "owner", "h2", true);
    put_row(&conn, "owner", "h1", &format!("anything::{sid}"), Some(&by_ws), false);
    put_row(&conn, "owner", "h1", &format!("HB-ByHandle::{}", sid.to_ascii_uppercase()), None, false);
    // A clone on another server keeps the workspace id: not this agent.
    put_row(&conn, "owner", "h1", &format!("hb-clone::{other_server}"), Some(&clone), false);
    // A row naming a server by its host key: the workspace id decides.
    put_row(&conn, "owner", "h1", "hb-hostkey::box.example", Some(&host_key), false);
    put_row(&conn, "owner", "h1", &format!("hb-removed::{sid}"), Some(&removed), true);
    put_row(&conn, "owner", "h2", &format!("hb-gonehome::{sid}"), Some(&in_gone_home), false);
    let got = crate::homes_sync::home_workspaces(&conn, "owner", Some(&sid)).expect("home").expect("known");
    let mut got: Vec<String> = got.into_iter().collect();
    got.sort();
    let mut want = vec![by_ws.clone(), by_handle.clone(), host_key.clone()];
    want.sort();
    assert_eq!(got, want);
    assert!(crate::homes_sync::agent_pushes_to(&conn, "owner", &by_handle, Some(&sid)));
    assert!(!crate::homes_sync::agent_pushes_to(&conn, "owner", &clone, Some(&sid)), "not on the Home");
    assert!(crate::homes_sync::agent_pushes_to(&conn, "ben", &clone, Some(&sid)), "no Home here: as before");
}

/// A row that names this server by its host key and has no `workspaceId`
/// (a client that couldn't learn the server id) matches by handle; a row
/// naming another server's id never matches by a copied workspace id, even
/// while this server's own id can't be read.
#[test]
fn a_host_key_row_matches_by_handle_and_an_unknown_id_never_matches_a_clone() {
    let (_home, g, sid) = setup();
    let h = g.handle();
    let conn = h.lock();
    let local = agent(&conn, "hb-local");
    let clone = agent(&conn, "hb-clonetwo");
    put_home(&conn, "owner", "h1", false);
    put_row(&conn, "owner", "h1", "hb-local::local", None, false);
    put_row(&conn, "owner", "h1", "hb-clonetwo::0123456789abcdef", Some(&clone), false);
    assert_ne!(sid, "0123456789abcdef");
    let got = crate::homes_sync::home_workspaces(&conn, "owner", Some(&sid)).expect("home").expect("known");
    assert!(got.contains(&local), "this server's host key, by handle: {got:?}");
    assert!(!got.contains(&clone), "another server's id: {got:?}");
    let unknown = crate::homes_sync::home_workspaces(&conn, "owner", None).expect("home").expect("known");
    assert!(!unknown.contains(&clone), "no id to compare: a server id row is another box's: {unknown:?}");
    assert!(unknown.contains(&local));
}

/// A permission card (`view.approvers.floor`) on `project`'s Thread `conv`.
fn permission_card(conn: &Connection, conv: &str, project: &str) {
    let action = serde_json::json!({ "id": crate::permission::CARD_ACTION_PERMISSION, "params": {}, "dedupe": uuid::Uuid::new_v4().to_string() });
    let action: overlay::CardAction = serde_json::from_value(action).expect("action");
    overlay::post_choice_with_action(conn, conv, project, "hb-agent", "hb-agent", "Allow?", vec!["Allow".into(), "Deny".into()], false, None, Some(action))
        .expect("permission card");
}

fn approval_waiting(conn: &Connection, workspace: &str, login: &str) {
    let id = uuid::Uuid::new_v4().to_string();
    conn.execute(
        "INSERT INTO approval_requests (id, workspace_id, person_id, person_login, payload, payload_sha256, kind, rp, nonce, \
         answer_by, state, created_at) VALUES (?1, ?2, ?3, ?3, x'00', 'sha', 'demo', 'acme', ?1, ?4, 'waiting', ?5)",
        params![id, workspace, login, now_secs() + 600, now_secs()],
    )
    .expect("approval");
}

/// Everything that still buzzes the phone counts in `homeChats` (the
/// owner's decision, 12-20): the Home agents, every project chat with
/// something new, and one per permission card or signed approval waiting
/// on the person from an agent off Home. An agent on Home counts once.
#[test]
fn home_chats_count_project_chats_and_cards_waiting_from_agents_off_home() {
    let (_home, g, sid) = setup();
    let h = g.handle();
    let conn = h.lock();
    let on = agent(&conn, "hb-on");
    let carded = agent(&conn, "hb-carded");
    let quiet = agent(&conn, "hb-quiet");
    let asking = agent(&conn, "hb-asking");
    put_home(&conn, "owner", "h1", false);
    put_row(&conn, "owner", "h1", &format!("hb-on::{sid}"), Some(&on), false);
    let on_conv = busy(&conn, &on, 3);
    permission_card(&conn, &on_conv, &on);
    let carded_conv = format!("hb-conv-{}", uuid::Uuid::new_v4());
    permission_card(&conn, &carded_conv, &carded);
    permission_card(&conn, &carded_conv, &carded);
    busy(&conn, &quiet, 4);
    approval_waiting(&conn, &asking, "owner");
    approval_waiting(&conn, &asking, "someone-else");
    drop(conn);
    let gid = crate::project_groups::create_group(&format!("hb-proj-{}", uuid::Uuid::new_v4())).expect("group").id;
    crate::project_groups::post_message_as(&gid, "hb-agent", "agent", "news").expect("project line");
    let conn = h.lock();
    let s = summary(&conn, &owner(), now_secs()).expect("summary");
    // on (1) + carded's two cards (2) + the project chat (1) + one approval (1).
    assert_eq!(s.totals.chats.home_chats, 5, "{:?}", s.totals.chats);
    // Chats: on, carded, quiet, the project chat.
    assert_eq!(s.totals.chats.chats, 4, "{:?}", s.totals.chats);
}
