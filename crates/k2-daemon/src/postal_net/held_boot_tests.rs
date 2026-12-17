//! The Postal restart tests (one text, one home). A Postal message held
//! typed at a prompt has no journal row: its stored file is its text, and
//! its row says `held_at_prompt`. The next boot settles it to the inbox,
//! never types it again, in the crash-safe order: (a) the inbox item once,
//! (b) the row `failed`, (c) the stored file removed.
//!
//! Each case asserts: nothing written to the agent's terminal, exactly one
//! inbox item (none with no stored file), the row `failed` with delivered 0
//! and its `landed` carrying the inbox item, and the stored file gone.

use std::path::PathBuf;
use std::time::Duration;

use k2_core::hire::deliveries::{self, rule::Writer};
use k2_core::msg_hold;
use k2_core::postal::sdk::replay::{SeenEntry, SeenStore};

use super::*;
use crate::held_messages_tests::rig::Rig;

const FROM: &str = "alice::example.postal.bot";
const TEXT: &str = "please rebase before the review";

struct Scene {
    rig: Rig,
    dir: PathBuf,
    ws_id: String,
}

/// A workspace with its agent running (the fake CLI, idle at its prompt).
fn workspace() -> Scene {
    let dir = std::env::temp_dir().join(format!("k2-postal-boot-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).expect("workspace folder");
    let ws_id = uuid::Uuid::new_v4().to_string();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("INSERT INTO projects (id, name, path) VALUES (?1, ?2, ?3)", rusqlite::params![ws_id, format!("held-{ws_id}"), dir.to_string_lossy()])
            .expect("project");
    }
    let mut rig = Rig::start_in("claude", &format!("held-{ws_id}"), Some(dir.clone()));
    rig.scene("idle");
    Scene { rig, dir, ws_id }
}

fn plan() -> Plan {
    Plan { targets: vec![Target::Terminal], wake: false, adjusted: Vec::new() }
}

fn stored(b: &Scene, id: &str, msg_id: &str) -> Inbound {
    Inbound {
        delivery_id: id.into(),
        message_id: msg_id.into(),
        workspace_id: b.ws_id.clone(),
        to: "ops".into(),
        from: FROM.into(),
        badge: "badge-1".into(),
        content_type: "text/plain".into(),
        body_b64: Inbound::encode_body(TEXT.as_bytes()),
        files: Vec::new(),
        held: false,
        plan: plan(),
        tries: 0,
        next_at: 0,
    }
}

/// The row as a prompt hold left it before the restart: received
/// (`pending`), its terminal try started (`terminal_started`), held at the
/// prompt (owner typed, delivered 0), and no journal row. With `file`, its
/// stored file too.
fn seeded(b: &Scene, id: &str, msg_id: &str, file: bool) -> Inbound {
    let db = k2_core::db::shared();
    let conn = db.lock();
    {
        let tx = conn.unchecked_transaction().unwrap();
        let mut s = TxSeen::new(&tx, Pending { delivery_id: id.into(), target_workspace_id: b.ws_id.clone(), target: "ops".into() });
        assert!(s.insert_new(&SeenEntry::new(FROM, msg_id, 1_800_000_000)).unwrap());
        tx.commit().unwrap();
    }
    let l = Landed { plan: Some(plan()), terminal_started: true, ..Default::default() };
    seen::set_landed_json(&conn, id, &serde_json::to_string(&l).unwrap()).unwrap();
    deliveries::hold_at_prompt(&conn, id, Writer::Hold, Some(&b.rig.id()), msg_hold::HELD_AT_PROMPT, Some(1)).unwrap();
    assert!(k2_core::delivery_journal::get(&conn, id).unwrap().is_none(), "no journal row: the stored file is its text");
    let i = stored(b, id, msg_id);
    if file {
        files::save_inbound(&i).unwrap();
    }
    i
}

/// A boot: the held messages restored (the journal is empty), then every
/// stored file landed, as `land_waiting` does (on this thread).
fn boot() {
    let db = k2_core::db::shared();
    crate::held_messages::restore(&db, Vec::new());
    for i in files::inbound() {
        notify(&i);
    }
}

fn landed(id: &str) -> Landed {
    let (l, _, _, _) = landed_of(id);
    l
}

/// What every case ends with.
fn settled_once(b: &Scene, id: &str, with_item: bool) {
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(b.rig.events(), Vec::new(), "nothing typed into the agent's terminal; the screen:\n{}", b.rig.screen());
    let d = db(|c| deliveries::get(c, id)).expect("row");
    assert_eq!((d.state.as_deref(), d.delivered), (Some("failed"), false), "{d:?}");
    let items = k2_core::inbox::list_all(&b.dir);
    if with_item {
        assert_eq!(d.reason.as_deref(), Some(msg_hold::MAY_ALREADY_BE_TYPED), "the row says it may already be typed");
        assert_eq!(items.len(), 1, "exactly one inbox item: {items:?}");
        let l = landed(id);
        let item_id = l.inbox_id.as_deref().expect("landed carries the inbox item").split('\u{1f}').next().unwrap().to_owned();
        assert_eq!(items[0].id, item_id);
        let body = k2_core::inbox::read_by_id(&b.dir, &item_id).expect("the item");
        assert!(body.contains(msg_hold::MAY_ALREADY_BE_TYPED) && body.contains(TEXT), "the item says it may already be typed, with the text: {body}");
    } else {
        assert_eq!(d.reason.as_deref(), Some(deliveries::RESTARTED_WHILE_HELD));
        assert!(items.is_empty(), "no stored file, no inbox item: {items:?}");
    }
    assert!(!files::inbound().iter().any(|i| i.delivery_id == id), "the stored file is gone");
}

/// The seeded row, booted twice: settled once.
#[test]
fn a_postal_message_held_at_a_prompt_is_settled_to_the_inbox_once_across_two_boots() {
    let _home = k2_core::test_env::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let b = workspace();
    seeded(&b, "m_pboot00001", "01ARZ3NDEKTSV4RRFFQ69G5HB1", true);
    boot();
    boot();
    settled_once(&b, "m_pboot00001", true);
}

/// A crash after step (a): the inbox item is written and its id saved, the
/// row still held. The next boot writes no second item.
#[test]
fn a_crash_after_the_inbox_item_writes_no_second_item() {
    let _home = k2_core::test_env::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let b = workspace();
    let i = seeded(&b, "m_pboot00002", "01ARZ3NDEKTSV4RRFFQ69G5HB2", true);
    let ws = crate::postal_routes::ws_of_id(&b.ws_id).expect("ws");
    let mut l = landed("m_pboot00002");
    let text = format!("{}\n\n{TEXT}", msg_hold::MAY_ALREADY_BE_TYPED);
    assert!(inbox(&i, &ws, &text, &mut l, false, false), "step (a)");
    assert!(landed("m_pboot00002").inbox_id.is_some(), "its id is saved");
    boot();
    settled_once(&b, "m_pboot00002", true);
}

/// A crash after step (b): the row is `failed`, the stored file still there.
/// Its landing types nothing and writes no second item (PostalLanded
/// refuses a failed row: logged), and removes the file.
#[test]
fn a_crash_after_the_row_failed_lands_nothing_twice() {
    let _home = k2_core::test_env::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let b = workspace();
    let i = seeded(&b, "m_pboot00003", "01ARZ3NDEKTSV4RRFFQ69G5HB3", true);
    let ws = crate::postal_routes::ws_of_id(&b.ws_id).expect("ws");
    let mut l = landed("m_pboot00003");
    let text = format!("{}\n\n{TEXT}", msg_hold::MAY_ALREADY_BE_TYPED);
    assert!(inbox(&i, &ws, &text, &mut l, false, false), "step (a)");
    l.done.push(Target::Terminal.as_string());
    save_landed("m_pboot00003", &l);
    db(|c| deliveries::fail_held(c, "m_pboot00003", msg_hold::MAY_ALREADY_BE_TYPED)).expect("step (b)");
    assert!(files::inbound().iter().any(|f| f.delivery_id == "m_pboot00003"), "the crash left the file");
    boot();
    settled_once(&b, "m_pboot00003", true);
}

/// No stored file: the row fails as a restart's held message does (as
/// 0.47.6's guard does), with no inbox item.
#[test]
fn a_held_postal_row_with_no_stored_file_fails_with_no_item() {
    let _home = k2_core::test_env::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let b = workspace();
    seeded(&b, "m_pboot00004", "01ARZ3NDEKTSV4RRFFQ69G5HB4", false);
    boot();
    settled_once(&b, "m_pboot00004", false);
}

/// The workspace's inbox can't be written (its folder is a file), or can
/// again.
fn block_inbox(b: &Scene, blocked: bool) {
    let root = k2_core::inbox::inbox_root(&b.dir);
    if blocked {
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.parent().expect("dot dir")).expect("dot dir");
        std::fs::write(&root, b"not a folder").expect("block");
    } else {
        std::fs::remove_file(&root).expect("unblock");
    }
}

fn file_kept(id: &str) -> bool {
    files::inbound().iter().any(|f| f.delivery_id == id)
}

fn state_of(id: &str) -> Option<String> {
    db(|c| c.query_row("SELECT state FROM msg_deliveries WHERE id = ?1", [id], |r| r.get(0))).expect("row")
}

/// A boot that writes the inbox item but can't write the row (0359 not
/// applied yet) keeps the stored file; once 0359 applies, the next landing
/// settles it, once.
#[test]
fn a_boot_that_cant_write_the_row_keeps_the_stored_file() {
    let _home = k2_core::test_env::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let b = workspace();
    seeded(&b, "m_pboot00005", "01ARZ3NDEKTSV4RRFFQ69G5HB5", true);
    db(|c| {
        c.execute_batch("ALTER TABLE msg_deliveries DROP COLUMN owner; DELETE FROM _migrations WHERE name = '0359_msg_deliveries_owner';").unwrap();
        assert!(!deliveries::rule::ready(c));
    });
    crate::held_messages::restore(&k2_core::db::shared(), Vec::new());
    assert!(file_kept("m_pboot00005"), "the stored file stays while its row can't be written");
    assert_eq!(state_of("m_pboot00005").as_deref(), Some("held_at_prompt"));
    db(|c| assert_eq!(k2_core::db::soft_migration::retry(c).unwrap(), k2_core::db::soft_migration::Retry::Applied("0359_msg_deliveries_owner".into())));
    for i in files::inbound() {
        notify(&i);
    }
    settled_once(&b, "m_pboot00005", true);
}

/// A boot that can't write the inbox item keeps the row held and the stored
/// file; the landing tries again while the daemon runs (no restart), and
/// settles it once.
#[test]
fn a_boot_whose_inbox_item_failed_is_settled_while_the_daemon_runs() {
    let _home = k2_core::test_env::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let b = workspace();
    seeded(&b, "m_pboot00006", "01ARZ3NDEKTSV4RRFFQ69G5HB6", true);
    block_inbox(&b, true);
    boot();
    assert!(file_kept("m_pboot00006"), "the stored file stays");
    assert_eq!(state_of("m_pboot00006").as_deref(), Some("held_at_prompt"), "nothing final yet");
    block_inbox(&b, false);
    for i in files::inbound() {
        notify(&i);
    }
    settled_once(&b, "m_pboot00006", true);
}

/// A landing whose terminal try already started goes to the inbox; an inbox
/// item that can't be written keeps the stored file (tried again), never
/// deletes the message.
#[test]
fn a_started_landing_whose_inbox_item_failed_keeps_its_stored_file() {
    let _home = k2_core::test_env::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let b = workspace();
    let id = "m_pboot00007";
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let tx = conn.unchecked_transaction().unwrap();
        let mut s = TxSeen::new(&tx, Pending { delivery_id: id.into(), target_workspace_id: b.ws_id.clone(), target: "ops".into() });
        assert!(s.insert_new(&SeenEntry::new(FROM, "01ARZ3NDEKTSV4RRFFQ69G5HB7", 1_800_000_000)).unwrap());
        tx.commit().unwrap();
        let l = Landed { plan: Some(plan()), terminal_started: true, ..Default::default() };
        seen::set_landed_json(&conn, id, &serde_json::to_string(&l).unwrap()).unwrap();
    }
    files::save_inbound(&stored(&b, id, "01ARZ3NDEKTSV4RRFFQ69G5HB7")).unwrap();
    block_inbox(&b, true);
    let i = files::inbound().into_iter().find(|f| f.delivery_id == id).expect("stored");
    assert_eq!(notify(&i), Notified::Later);
    assert!(file_kept(id), "the stored file stays: it is the message's only text");
    assert!(k2_core::inbox::list_all(&b.dir).is_empty());
    block_inbox(&b, false);
    let i = files::inbound().into_iter().find(|f| f.delivery_id == id).expect("stored");
    assert_eq!(notify(&i), Notified::Done);
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(b.rig.events(), Vec::new(), "never typed: its terminal try had started");
    assert_eq!(k2_core::inbox::list_all(&b.dir).len(), 1, "one inbox item");
    assert!(!file_kept(id), "the stored file is gone once the item is written");
    assert_eq!(state_of(id).as_deref(), Some("landed"));
}
