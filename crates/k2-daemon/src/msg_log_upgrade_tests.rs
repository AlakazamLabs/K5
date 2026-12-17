//! A failed 0359: the daemon's database at the old schema with 0359 failing
//! still serves, refuses a send with the plain words, reads the log, tells
//! the owner once, and applies on the retry without a restart; the next
//! send is recorded and the notice closes itself.

use std::cell::RefCell;
use std::collections::HashMap;

use super::*;
use crate::caller_who::Who;
use crate::hire_routes::{deliver_recorded, Sender};

#[derive(Default)]
struct Rec(RefCell<Vec<String>>);

impl Notices for Rec {
    fn file(&self, title: &str, body: &str) -> Option<String> {
        self.0.borrow_mut().push(format!("file: {title}\n{body}"));
        Some("n-1".into())
    }
    fn close(&self, id: &str) {
        self.0.borrow_mut().push(format!("close: {id}"));
    }
}

const TARGET: &str = "/tmp/msg-log-upgrade-nowhere";

fn rows_for_target() -> i64 {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row("SELECT COUNT(*) FROM msg_deliveries WHERE target = ?1", [TARGET], |r| r.get(0)).unwrap()
}

fn send() -> (crate::workspace_msg::MsgResponse, Option<String>) {
    let sender = Sender { workspace_id: None, via: "owner", actor: "owner-token".into(), on_behalf_of: None };
    deliver_recorded(TARGET, "hello", "you", "", false, std::time::Duration::from_millis(200), "msg", &sender)
}

#[test]
fn a_failed_0359_refuses_sends_reads_the_log_tells_the_owner_and_applies_on_the_retry() {
    // Its own database: the schema change below never reaches another
    // test's.
    let _db = k2_core::db::scoped_for_test();
    {
        // The database as a box where 0359 failed: the old table (no
        // owner), 0359 not recorded, and something that makes it fail (a
        // view by its work table's name: the stand-in for a full disk).
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute_batch(
            "ALTER TABLE msg_deliveries DROP COLUMN owner;
             DELETE FROM _migrations WHERE name = '0359_msg_deliveries_owner';
             CREATE VIEW msg_deliveries_0359 AS SELECT 1 AS x;",
        )
        .unwrap();
        // The boot's run: it fails softly and the daemon goes on.
        let first = soft_migration::retry(&conn).expect("boot comes up");
        assert!(matches!(first, soft_migration::Retry::StillFailing(_)), "{first:?}");
        assert!(!k2_core::hire::deliveries::rule::ready(&conn));
    }
    let failure = soft_migration::soft_failure().expect("kept for the daemon");
    assert_eq!(failure.name, "0359_msg_deliveries_owner");

    // A send exits non-zero, what's wrong first; nothing typed, no row.
    let (r, id) = send();
    assert!(!r.success);
    assert_eq!(r.reason.as_deref(), Some("msg_log_upgrading"));
    let hint = r.hint.clone().unwrap_or_default();
    assert!(hint.starts_with("Messages can't be sent or received right now"), "{hint}");
    assert!(hint.contains("tries again every minute") && hint.contains("free disk space"), "{hint}");
    assert_eq!(id, None);
    assert_eq!(rows_for_target(), 0);

    // Reading keeps working at the old schema (the log names its
    // workspace).
    let ws = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let id = uuid::Uuid::new_v4().to_string();
        let handle = format!("upgrade-{}", &id[..8]);
        let path = format!("/tmp/msg-log-{handle}");
        conn.execute("INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)", [&id, &handle, &path]).expect("seed project");
        handle
    };
    let log = crate::msg_log::handle(crate::msg_log::LOG_PATH, &Who::Owner, false, &HashMap::from([("workspace".to_string(), ws)]));
    assert_eq!(log.status, "200 OK", "{}", log.body);

    // The owner is told once; the retry still fails.
    let rec = Rec::default();
    let mut state = Upgrade::default();
    assert!(!tick(&mut state, &rec));
    assert!(!tick(&mut state, &rec));
    {
        let seen = rec.0.borrow();
        assert_eq!(seen.len(), 1, "{seen:?}");
        assert!(seen[0].starts_with(&format!("file: {NOTICE_TITLE}\nMessages can't be sent or received right now")), "{}", seen[0]);
        assert!(seen[0].contains("Why it failed: ") && seen[0].contains("DROP VIEW"), "{}", seen[0]);
    }

    // The cause goes: the next tick applies it, with no restart.
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute_batch("DROP VIEW msg_deliveries_0359;").unwrap();
    }
    assert!(tick(&mut state, &rec), "applied");
    assert_eq!(rec.0.borrow().last().map(String::as_str), Some("close: n-1"), "the notice closes itself");
    assert_eq!(soft_migration::soft_failure(), None);
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        assert!(k2_core::hire::deliveries::rule::ready(&conn));
    }

    // The next send is recorded (the target isn't running: its row says so).
    let (r, id) = send();
    assert_ne!(r.reason.as_deref(), Some("msg_log_upgrading"));
    assert!(id.is_some(), "{:?}", r.reason);
    assert_eq!(rows_for_target(), 1);
}
