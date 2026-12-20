//! home-badge-chats-v1 (0.47.7): on a server that keeps a person's Homes,
//! an agent's Thread posts push them only when the agent is on their Home;
//! a person whose Homes live elsewhere hears every agent. Every
//! push carries the chat counts (`chats`, `homeChats`, `homeScope`), while
//! `unreadTotal` keeps counting messages (shipped phones read it).

use super::*;

/// An agent with one real post on its pinned Chat: `(handle, conv, project id, seq)`.
fn agent_with_post(tag: &str) -> (String, String, String, i64) {
    let (ws, conv) = push_ws(tag);
    let db = k2_core::db::shared();
    let conn = db.lock();
    let pid: String = conn
        .query_row("SELECT id FROM projects WHERE handle = ?1", params![ws], |r| r.get(0))
        .expect("the agent's workspace");
    let seq = k2_core::overlay::post_thread(&conn, &conv, &pid, &ws, &ws, "Done.", "thread").expect("post").0.seq;
    (ws, conv, pid, seq)
}

fn announce(ws: &str, conv: &str, pid: &str, seq: i64) {
    crate::thread_push::on_agent_post(
        conv,
        pid,
        ws,
        ws,
        seq,
        k2_core::push::ThreadMsgKind::Text,
        "Done.",
        0,
        &uuid::Uuid::new_v4().to_string(),
        k2_core::overlay::now_secs(),
    );
}

/// The owner keeps a Home on this server with `on_home` as its one agent.
fn owner_home_with(handle: &str, project_id: &str) {
    let sid = k2_core::federation::identity::server_id().expect("this server's id");
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT INTO homes_items (person, kind, home_id, address, name, ord, updated_at, device_id, seq) \
         VALUES ('owner', 'home', 'hp-main', '', 'Main', 'V', 1, 'dev-a', 1)",
        [],
    )
    .expect("home");
    conn.execute(
        "INSERT INTO homes_items (person, kind, home_id, address, label, workspace_id, ord, updated_at, device_id, seq) \
         VALUES ('owner', 'row', 'hp-main', ?1, 'x', ?2, 'V', 1, 'dev-a', 1)",
        params![format!("{}::{sid}", handle.to_ascii_lowercase()), project_id],
    )
    .expect("row");
}

#[test]
fn an_agent_not_on_the_persons_home_sends_no_push() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    k2_core::push_devices::upsert_device("hp-dev-1", "apns", "hp-tok-1", "owner").expect("phone");
    let (off_ws, off_conv, off_pid, off_seq) = agent_with_post("hpoff");
    let (on_ws, on_conv, on_pid, on_seq) = agent_with_post("hpon");
    owner_home_with(&on_ws, &on_pid);
    let mark = crate::push_routes::test_push_capture::mark();
    announce(&off_ws, &off_conv, &off_pid, off_seq);
    announce(&on_ws, &on_conv, &on_pid, on_seq);
    assert!(thread_pushes(mark, &off_conv).is_empty(), "an agent off the owner's Home never pushes them");
    let on = thread_pushes(mark, &on_conv);
    assert_eq!(on.len(), 1, "the Home agent pushes");
    let data = k2_core::push::PushEvent::ThreadPost(on[0].clone()).data();
    assert_eq!(data.get("unreadTotal"), Some("2"), "messages, as shipped phones read it");
    assert_eq!(data.get("chats"), Some("2"));
    assert_eq!(data.get("homeChats"), Some("1"));
    assert_eq!(data.get("homeScope"), Some("home"));
}

#[test]
fn without_a_home_here_every_agent_pushes_and_counts() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    k2_core::push_devices::upsert_device("hp-dev-2", "apns", "hp-tok-2", "owner").expect("phone");
    let (a_ws, a_conv, a_pid, a_seq) = agent_with_post("hpa");
    let (b_ws, b_conv, b_pid, b_seq) = agent_with_post("hpb");
    let mark = crate::push_routes::test_push_capture::mark();
    announce(&a_ws, &a_conv, &a_pid, a_seq);
    announce(&b_ws, &b_conv, &b_pid, b_seq);
    assert_eq!(thread_pushes(mark, &a_conv).len(), 1);
    let b = thread_pushes(mark, &b_conv);
    assert_eq!(b.len(), 1);
    let data = k2_core::push::PushEvent::ThreadPost(b[0].clone()).data();
    assert_eq!(data.get("chats"), Some("2"));
    assert_eq!(data.get("homeChats"), Some("2"), "no Home here: every chat");
    assert_eq!(data.get("homeScope"), Some("all"));
}

/// `GET /cli/thread/unread` keeps `total` in messages and adds the chats.
#[test]
fn the_unread_summary_counts_home_chats_beside_the_message_total() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let (_off_ws, _off_conv, _off_pid, _) = agent_with_post("hsoff");
    let (on_ws, on_conv, on_pid, _) = agent_with_post("hson");
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        for i in 0..4 {
            k2_core::overlay::post_thread(&conn, &on_conv, &on_pid, &on_ws, &on_ws, &format!("more {i}"), "thread").expect("post");
        }
    }
    owner_home_with(&on_ws, &on_pid);
    let r = crate::read_routes::handle(false, crate::read_routes::UNREAD_PATH, &HashMap::new(), b"", "owner");
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let v = json_body(&r);
    assert_eq!(v["total"], 6, "{v}");
    assert_eq!((v["chats"].clone(), v["homeChats"].clone(), v["homeScope"].clone()), (serde_json::json!(2), serde_json::json!(1), serde_json::json!("home")), "{v}");
    let body = serde_json::json!({ "conversationId": on_conv }).to_string();
    let r = crate::read_routes::handle(true, crate::read_routes::READ_PATH, &HashMap::new(), body.as_bytes(), "owner");
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let v = json_body(&r);
    assert_eq!((v["chats"].clone(), v["homeChats"].clone()), (serde_json::json!(1), serde_json::json!(0)), "read clears it at once: {v}");
}
