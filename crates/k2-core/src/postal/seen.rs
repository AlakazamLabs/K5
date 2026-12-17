//! K2's `SeenStore` for postal-sdk (K2's review rule 1): the seen list
//! **is** the insert of the message's delivery row on `msg_deliveries`'
//! unique `postal_msg_id` index, made in the same SQLite transaction that
//! stores the message. So:
//! - a message is "seen" exactly when it is stored: a crash or a failed
//!   store rolls both back, and the plane still holds it;
//! - a replay (a re-pulled hold item, its live copy, a restart after the
//!   store) finds the row and the SDK answers `Disposition::Ack`, with no
//!   second copy, even after someone deleted the inbox item;
//! - there is no second table to keep in step.
//!
//! An id already held by **another** sender is not a replay of this
//! message: it is refused as a storage error (retried, never delivered
//! under someone else's record).

use postal_sdk::replay::{SeenEntry, SeenStore};
use rusqlite::{params, Connection, ErrorCode};

use crate::hire::deliveries;

/// The row a seen insert makes, before the message is verified.
#[derive(Debug, Clone)]
pub struct Pending {
    pub delivery_id: String,
    pub target_workspace_id: String,
    pub target: String,
}

/// The seen list inside one storing transaction.
pub struct TxSeen<'a> {
    conn: &'a Connection,
    row: Pending,
    /// Set once `insert_new` made the row.
    pub inserted: bool,
}

impl<'a> TxSeen<'a> {
    /// `conn` must be inside the transaction that also stores the message.
    pub fn new(conn: &'a Connection, row: Pending) -> Self {
        Self { conn, row, inserted: false }
    }
}

impl SeenStore for TxSeen<'_> {
    fn insert_new(&mut self, e: &SeenEntry) -> Result<bool, String> {
        // 0359 not applied yet: a storage error, so the message stays with
        // its sender's plane and is tried again (never acked, never lost).
        if !deliveries::rule::ready(self.conn) {
            return Err(deliveries::rule::MSG_LOG_UPGRADING_WORDS.into());
        }
        let r = self.conn.execute(
            "INSERT INTO msg_deliveries (id, sender_label, via, actor, target_workspace_id, target, delivered, at, \
             postal_msg_id, sender_address, state, owner) VALUES (?1, ?2, 'postal', ?3, ?4, ?5, 0, unixepoch(), ?6, ?2, 'pending', 'typed')",
            params![self.row.delivery_id, e.from, format!("postal:{}", e.from), self.row.target_workspace_id, self.row.target, e.id],
        );
        match r {
            Ok(_) => {
                self.inserted = true;
                Ok(true)
            }
            Err(rusqlite::Error::SqliteFailure(f, _)) if f.code == ErrorCode::ConstraintViolation => {
                match deliveries::by_postal_msg_id(self.conn, &e.id) {
                    Some(d) if d.sender_address.as_deref() == Some(e.from.as_str()) => Ok(false),
                    Some(_) => Err("postal_id_collision: another sender's message holds this id".into()),
                    None => Err("postal seen insert refused".into()),
                }
            }
            Err(e) => Err(format!("postal seen insert: {e}")),
        }
    }
}

/// Fill in what the SDK verified (same transaction): the badge, the body
/// hash, the sender's key fingerprint and where it is to land.
pub fn complete(conn: &Connection, delivery_id: &str, badge: &str, body_sha256: &str, fingerprint: &str, landed: &str) -> Result<(), String> {
    conn.execute(
        "UPDATE msg_deliveries SET badge = ?2, body_sha256 = ?3, sender_fingerprint = ?4, landed = ?5 WHERE id = ?1",
        params![delivery_id, badge, body_sha256, fingerprint, landed],
    )
    .map(|_| ())
    .map_err(|e| format!("postal delivery record: {e}"))
}

/// Where a stored message landed so far (`landed` JSON), for `notify`'s
/// checkpoints (the terminal try started, the inbox item, each target
/// done) and the outbox's progress: metadata only, outside the settle rule.
/// Never touches `state`, `owner` or `delivered`.
pub fn set_landed_json(conn: &Connection, delivery_id: &str, landed: &str) -> Result<(), String> {
    conn.execute("UPDATE msg_deliveries SET landed = ?2 WHERE id = ?1", params![delivery_id, landed])
        .map(|_| ())
        .map_err(|e| format!("postal delivery record: {e}"))
}

/// A received message's final landing ([`deliveries::rule::Writer::PostalLanded`]),
/// once: `typed_in` (typed into its agent's terminal), `failed`, or
/// `landed` (its plan put it in the inbox or on a Thread; never
/// `delivered`), with its `landed` JSON, in one statement.
pub fn postal_landed(conn: &Connection, delivery_id: &str, landed: &str, to: deliveries::State) -> Result<(), deliveries::rule::WriteError> {
    deliveries::rule::update(
        conn,
        delivery_id,
        deliveries::rule::Writer::PostalLanded,
        to,
        None,
        "landed = ?4, finished_at_ms = ?5",
        &[&landed, &deliveries::now_ms()],
    )
}

/// The outbox's progress on a message sent from here: its `landed` JSON
/// always; at its end, the row's state through
/// [`deliveries::rule::Writer::PostalSent`] (`sent_remote` or `failed`).
pub fn postal_sent(conn: &Connection, delivery_id: &str, landed: &str, end: Option<deliveries::State>) -> Result<(), String> {
    set_landed_json(conn, delivery_id, landed)?;
    if let Some(to) = end {
        deliveries::rule::update(conn, delivery_id, deliveries::rule::Writer::PostalSent, to, None, "finished_at_ms = ?4", &[&deliveries::now_ms()])
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conn() -> Connection {
        let c = Connection::open_in_memory().expect("memory");
        crate::db::run_migrations(&c).expect("migrate");
        c
    }

    fn pending(id: &str) -> Pending {
        Pending { delivery_id: id.into(), target_workspace_id: "ws-1".into(), target: "/w/scout".into() }
    }

    fn row(c: &Connection, id: &str) -> (Option<String>, bool, Option<String>) {
        let d = deliveries::get(c, id).unwrap();
        (d.state, d.delivered, d.landed)
    }

    /// The landing's checkpoints are metadata (state, owner and
    /// delivered untouched, on any row, a pane's too); the final landing
    /// settles a pending row once, and the inbox is never `delivered`.
    #[test]
    fn landing_checkpoints_are_metadata_and_the_final_landing_settles_once() {
        let c = conn();
        // The seen insert writes a real state, owner typed.
        let mut s = TxSeen::new(&c, pending("m_landrecv01"));
        assert!(s.insert_new(&SeenEntry::new("alice::initech.postal.bot", "01ARZ3NDEKTSV4RRFFQ69G5FAW", 1_800_000_000)).unwrap());
        assert_eq!(row(&c, "m_landrecv01").0.as_deref(), Some("pending"));
        assert!(!pane_owned_or_null(&c, "m_landrecv01"));
        set_landed_json(&c, "m_landrecv01", r#"{"terminal_started":true}"#).unwrap();
        assert_eq!(row(&c, "m_landrecv01"), (Some("pending".into()), false, Some(r#"{"terminal_started":true}"#.into())));
        postal_landed(&c, "m_landrecv01", r#"{"inbox_id":"i1"}"#, deliveries::State::Landed).unwrap();
        assert_eq!(row(&c, "m_landrecv01"), (Some("landed".into()), false, Some(r#"{"inbox_id":"i1"}"#.into())));
        // Once: a second final landing is refused, unchanged.
        assert!(postal_landed(&c, "m_landrecv01", "{}", deliveries::State::TypedIn).is_err());
        assert_eq!(row(&c, "m_landrecv01").0.as_deref(), Some("landed"));
        // A pane's row: the checkpoint writes only the JSON; the landing is refused.
        c.execute("INSERT INTO msg_deliveries (id, via, target, delivered, state, owner) VALUES ('m_landpane1', 'postal', 'b', 0, 'held_in_pane', 'pane')", []).unwrap();
        set_landed_json(&c, "m_landpane1", "{}").unwrap();
        assert_eq!(row(&c, "m_landpane1"), (Some("held_in_pane".into()), false, Some("{}".into())));
        assert!(postal_landed(&c, "m_landpane1", "{}", deliveries::State::TypedIn).is_err());
        c.execute("UPDATE msg_deliveries SET state = 'accepted', delivered = 1 WHERE id = 'm_landpane1'", []).unwrap();
        set_landed_json(&c, "m_landpane1", r#"{"x":1}"#).unwrap();
        assert!(row(&c, "m_landpane1").1, "accepted: never back to 0");
        // Typed into the terminal: delivered.
        let mut s = TxSeen::new(&c, pending("m_landrecv02"));
        assert!(s.insert_new(&SeenEntry::new("alice::initech.postal.bot", "01ARZ3NDEKTSV4RRFFQ69G5FAX", 1_800_000_000)).unwrap());
        postal_landed(&c, "m_landrecv02", "{}", deliveries::State::TypedIn).unwrap();
        assert_eq!(row(&c, "m_landrecv02").0.as_deref(), Some("typed_in"));
        assert!(row(&c, "m_landrecv02").1);
    }

    /// The outbox: progress is JSON only; its end settles the row once.
    #[test]
    fn the_outbox_writes_progress_as_json_and_its_end_once() {
        let c = conn();
        deliveries::record(&c, &deliveries::Delivery { id: "m_sent000001".into(), via: "postal".into(), target: "p@x".into(), state: Some("queued_remote".into()), ..Default::default() }).unwrap();
        postal_sent(&c, "m_sent000001", r#"{"state":"held"}"#, None).unwrap();
        assert_eq!(row(&c, "m_sent000001"), (Some("queued_remote".into()), false, Some(r#"{"state":"held"}"#.into())));
        postal_sent(&c, "m_sent000001", r#"{"state":"delivered"}"#, Some(deliveries::State::SentRemote)).unwrap();
        assert_eq!(row(&c, "m_sent000001"), (Some("sent_remote".into()), true, Some(r#"{"state":"delivered"}"#.into())));
        assert!(postal_sent(&c, "m_sent000001", "{}", Some(deliveries::State::Failed)).is_err(), "never after its end");
        assert!(row(&c, "m_sent000001").1);
    }

    fn pane_owned_or_null(c: &Connection, id: &str) -> bool {
        deliveries::pane_owned(c, id)
    }

    #[test]
    fn the_seen_list_is_the_delivery_row_in_the_storing_transaction() {
        let mut c = conn();
        let e = SeenEntry::new("alice::initech.postal.bot", "01ARZ3NDEKTSV4RRFFQ69G5FAV", 1_800_000_000);
        // A store that fails rolls the seen insert back: still deliverable.
        {
            let tx = c.transaction().unwrap();
            let mut s = TxSeen::new(&tx, pending("m_aaaaaaaaaa"));
            assert!(s.insert_new(&e).unwrap());
            drop(tx);
        }
        let tx = c.transaction().unwrap();
        let mut s = TxSeen::new(&tx, pending("m_bbbbbbbbbb"));
        assert!(s.insert_new(&e).unwrap(), "rolled back: new again");
        complete(&tx, "m_bbbbbbbbbb", "p_0123456789abcdef0123", &"ab".repeat(32), &"cd".repeat(32), "{}").unwrap();
        tx.commit().unwrap();
        // A replay: seen, no second row.
        let tx = c.transaction().unwrap();
        let mut s = TxSeen::new(&tx, pending("m_cccccccccc"));
        assert!(!s.insert_new(&e).unwrap());
        tx.commit().unwrap();
        let n: i64 = c.query_row("SELECT COUNT(*) FROM msg_deliveries WHERE postal_msg_id = ?1", [&e.id], |r| r.get(0)).unwrap();
        assert_eq!(n, 1);
        // The same id from someone else is not a replay of this message.
        let other = SeenEntry::new("mallory::evil.postal.bot", &e.id, 1_800_000_000);
        let tx = c.transaction().unwrap();
        let mut s = TxSeen::new(&tx, pending("m_dddddddddd"));
        assert!(s.insert_new(&other).unwrap_err().starts_with("postal_id_collision"));
        let d = deliveries::get(&tx, "m_bbbbbbbbbb").unwrap();
        assert_eq!((d.via.as_str(), d.badge.as_deref(), d.delivered), ("postal", Some("p_0123456789abcdef0123"), false));
    }
}
