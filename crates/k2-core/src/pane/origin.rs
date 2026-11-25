//! Where a delivery to a pane session came from, and so where its sender
//! looks when it fails late (§6.1; S4a).
//!
//! The origin rides **inside the delivery id**, so it is as durable as the
//! command row: a daemon restart, the boot reconcile and the kept-text scan
//! all read it back with [`Origin::of`]. Nothing else is stored.
//!
//! - A recorded send (`k2 msg`, `talk`, `/v1` message, federation, both
//!   Postal paths) uses its `msg_deliveries` id as it is (`m_` + 10
//!   characters): its sender looks at that row.
//! - Every other source makes one id with [`Origin::new_id`], once, before
//!   any retry: `k5d:<kind>:<nonce>[:<field>…]`, each field
//!   percent-encoded. Ids carry addresses and names, never message text.
//!
//! The pane sees the id as an opaque string.

use std::fmt;

/// Where a delivery came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    /// A send with a `msg_deliveries` row (the id is that row's).
    Recorded,
    /// An inbox wake: the package is already in the inbox of `workspace`
    /// (its folder), where a late failure adds a line to its cover.
    InboxWake { package: String, workspace: String },
    /// A heartbeat fire.
    Heartbeat { heartbeat: String },
    /// A Thread message, for the Thread at `addr`; `turn` is the Thread
    /// turn's id.
    Thread { addr: String, turn: String },
    /// A card's answer, for the Thread at `addr`.
    CardAnswer { addr: String, card: String },
    /// A ticket's answer or comment.
    Ticket { ticket: String },
    /// A project chat line, for the project group `group`.
    ProjectChat { group: String },
    /// The compose box: the person watches their own pane.
    Compose,
    /// A wake's prompt, or a second waker finding the session live.
    Wake,
    /// A Sources wake (`source:<name>`): falls back to the inbox.
    Sources { source: String },
    /// A CI note: falls back to the inbox.
    Ci,
    /// A compute note: falls back to the inbox.
    Compute,
    /// A docs "free now" note: falls back to Chatter.
    Docs,
    /// A daemon notice about something the agent can still see through its
    /// own CLI (a card, an approval, an App, a mail draft, a clone
    /// proposal, a Sew chat): a lost notice delays the agent, loses
    /// nothing. `kind` names it for the log line.
    Notice { kind: String },
    /// A `k2 msg` with no `msg_deliveries` row (no row for its sender to
    /// look at): its text is the only copy, so it falls back to the inbox.
    Unrecorded,
    /// A daemon notice typed into a live session (`inject_notice`): its
    /// line is the only copy; it falls back to the inbox.
    DaemonNotice,
    /// Pending signals drained at a spawn or an adoption, or the
    /// awareness bus's inject. Once drained, the command is their only
    /// copy, so they fall back to the inbox like CI.
    Signals,
}

const PREFIX: &str = "k5d";

impl Origin {
    fn kind(&self) -> &'static str {
        match self {
            Origin::Recorded => "recorded",
            Origin::InboxWake { .. } => "inbox",
            Origin::Heartbeat { .. } => "heartbeat",
            Origin::Thread { .. } => "thread",
            Origin::CardAnswer { .. } => "card",
            Origin::Ticket { .. } => "ticket",
            Origin::ProjectChat { .. } => "project",
            Origin::Compose => "compose",
            Origin::Wake => "wake",
            Origin::Sources { .. } => "sources",
            Origin::Ci => "ci",
            Origin::Compute => "compute",
            Origin::Docs => "docs",
            Origin::Notice { .. } => "notice",
            Origin::Signals => "signals",
            Origin::Unrecorded => "unrecorded",
            Origin::DaemonNotice => "daemon_notice",
        }
    }

    fn fields(&self) -> Vec<&str> {
        match self {
            Origin::InboxWake { package, workspace } => vec![package, workspace],
            Origin::Heartbeat { heartbeat } => vec![heartbeat],
            Origin::Thread { addr, turn } => vec![addr, turn],
            Origin::CardAnswer { addr, card } => vec![addr, card],
            Origin::Ticket { ticket } => vec![ticket],
            Origin::ProjectChat { group } => vec![group],
            Origin::Sources { source } => vec![source],
            Origin::Notice { kind } => vec![kind],
            _ => vec![],
        }
    }

    /// A new delivery id for this origin. A [`Origin::Recorded`] send uses
    /// its row's id instead; asked here, it gets a fresh `m_` id.
    pub fn new_id(&self) -> String {
        let nonce = crate::hire::deliveries::new_id();
        if matches!(self, Origin::Recorded) {
            return nonce;
        }
        self.id_with(&nonce[2..])
    }

    /// The delivery id for this origin with a stable `nonce` the source
    /// already has (a Thread turn's id): the same line, tried again, has
    /// the same id, so it is never queued twice on one session.
    pub fn id_with(&self, nonce: &str) -> String {
        let mut out = format!("{PREFIX}:{}:{}", self.kind(), encode(nonce));
        for f in self.fields() {
            out.push(':');
            out.push_str(&encode(f));
        }
        out
    }

    /// A heartbeat fire's delivery id (S4b): the heartbeat (`<project
    /// id>/<name>`) and its lease's own start (`in_flight_started_at`).
    /// Unique per attempt and stable while the lease is held: a second
    /// press while one is held reads the same lease, so it is the same
    /// occurrence; nothing else that writes the row (enabling it, a usage
    /// pause) changes it, and every new attempt (after a failure, a pause
    /// or an acceptance) takes a new lease, so a retry on a live session is
    /// a new command.
    pub fn heartbeat_occurrence_id(project_id: &str, name: &str, lease_start: &str) -> String {
        Origin::Heartbeat { heartbeat: format!("{project_id}/{name}") }.id_with(lease_start)
    }

    /// The origin a delivery id names. An id that is neither a `k5d:` id
    /// nor readable is [`Origin::Recorded`] when it is shaped like a
    /// `msg_deliveries` id, else a [`Origin::Notice`] named `unknown` (its
    /// failure is logged, never lost silently).
    pub fn of(delivery_id: &str) -> Origin {
        let unknown = || Origin::Notice { kind: "unknown".into() };
        let Some(rest) = delivery_id.strip_prefix("k5d:") else {
            return if crate::hire::deliveries::is_delivery_id(delivery_id) { Origin::Recorded } else { unknown() };
        };
        let parts: Vec<&str> = rest.split(':').collect();
        if parts.len() < 2 {
            return unknown();
        }
        let f: Vec<String> = parts[2..].iter().map(|p| decode(p)).collect();
        let one = |i: usize| f.get(i).cloned().unwrap_or_default();
        match (parts[0], f.len()) {
            ("inbox", 2) => Origin::InboxWake { package: one(0), workspace: one(1) },
            ("heartbeat", 1) => Origin::Heartbeat { heartbeat: one(0) },
            ("thread", 2) => Origin::Thread { addr: one(0), turn: one(1) },
            ("card", 2) => Origin::CardAnswer { addr: one(0), card: one(1) },
            ("ticket", 1) => Origin::Ticket { ticket: one(0) },
            ("project", 1) => Origin::ProjectChat { group: one(0) },
            ("compose", 0) => Origin::Compose,
            ("wake", 0) => Origin::Wake,
            ("sources", 1) => Origin::Sources { source: one(0) },
            ("ci", 0) => Origin::Ci,
            ("compute", 0) => Origin::Compute,
            ("docs", 0) => Origin::Docs,
            ("notice", 1) => Origin::Notice { kind: one(0) },
            ("signals", 0) => Origin::Signals,
            ("unrecorded", 0) => Origin::Unrecorded,
            ("daemon_notice", 0) => Origin::DaemonNotice,
            _ => unknown(),
        }
    }

    /// A source with no store of its own that falls back (inbox or
    /// Chatter) when its delivery fails before the agent accepted it: its
    /// text is kept on the command row, redacted, until the fallback is
    /// written. Pending signals are kept too: drained, the
    /// command is their only copy. Native Postal keeps its own stored file
    /// and is not one of these.
    pub fn keeps_text_on_failure(&self) -> bool {
        matches!(
            self,
            Origin::Sources { .. } | Origin::Ci | Origin::Compute | Origin::Docs | Origin::Signals | Origin::Unrecorded | Origin::DaemonNotice
        )
    }
}

impl fmt::Display for Origin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.kind())
    }
}

fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'/' | b'@') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Some(v) = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_origin_survives_its_id() {
        let all = [
            Origin::InboxWake { package: "pkg-1".into(), workspace: "/w/a b".into() },
            Origin::Unrecorded,
            Origin::DaemonNotice,
            Origin::Heartbeat { heartbeat: "daily:review".into() },
            Origin::Thread { addr: "alice/scout".into(), turn: "t:1 %2".into() },
            Origin::CardAnswer { addr: "alice".into(), card: "c-9".into() },
            Origin::Ticket { ticket: "tk-3".into() },
            Origin::ProjectChat { group: "the group: x".into() },
            Origin::Compose,
            Origin::Wake,
            Origin::Sources { source: "source:rss".into() },
            Origin::Ci,
            Origin::Compute,
            Origin::Docs,
            Origin::Notice { kind: "approvals".into() },
            Origin::Signals,
        ];
        for o in all {
            let id = o.new_id();
            assert!(id.starts_with("k5d:"), "{id}");
            assert_eq!(Origin::of(&id), o, "{id}");
            assert_ne!(o.new_id(), id, "a new nonce each time");
        }
        let t = Origin::Thread { addr: "alice".into(), turn: "turn:9".into() };
        assert_eq!(t.id_with("turn:9"), t.id_with("turn:9"), "a stable nonce, a stable id");
        assert_eq!(Origin::of(&t.id_with("turn:9")), t);
        let m = Origin::Recorded.new_id();
        assert!(crate::hire::deliveries::is_delivery_id(&m));
        assert_eq!(Origin::of(&m), Origin::Recorded);
        assert_eq!(Origin::of("garbage"), Origin::Notice { kind: "unknown".into() });
        assert_eq!(Origin::of("k5d:nope:abc"), Origin::Notice { kind: "unknown".into() });
    }

    /// S4b: a heartbeat's id is the heartbeat plus its lease's start: the
    /// same lease, the same id; a new lease (a new attempt), a new one. It
    /// reads back as the heartbeat.
    #[test]
    fn a_heartbeats_id_is_the_heartbeat_and_its_lease() {
        let lease = "2026-11-25T10:00:00.123+00:00";
        let a = Origin::heartbeat_occurrence_id("p-1", "daily", lease);
        assert_eq!(a, Origin::heartbeat_occurrence_id("p-1", "daily", lease), "a second press while the same lease is held");
        assert_ne!(a, Origin::heartbeat_occurrence_id("p-1", "daily", "2026-11-25T10:05:00.456+00:00"), "a new attempt takes a new lease");
        assert_ne!(Origin::heartbeat_occurrence_id("p-1", "other", lease), a);
        assert_eq!(Origin::of(&a), Origin::Heartbeat { heartbeat: "p-1/daily".into() });
    }

    #[test]
    fn only_sources_ci_compute_docs_and_signals_keep_their_text() {
        for (o, keeps) in [
            (Origin::Sources { source: "s".into() }, true),
            (Origin::Ci, true),
            (Origin::Compute, true),
            (Origin::Docs, true),
            (Origin::Recorded, false),
            (Origin::Thread { addr: "a".into(), turn: "t".into() }, false),
            (Origin::Notice { kind: "mail".into() }, false),
            (Origin::Signals, true),
            (Origin::Unrecorded, true),
            (Origin::DaemonNotice, true),
        ] {
            assert_eq!(o.keeps_text_on_failure(), keeps, "{o}");
        }
    }
}
