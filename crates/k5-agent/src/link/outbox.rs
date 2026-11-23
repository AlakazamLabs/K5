//! The pane's outgoing buffer: numbered events not yet stored by the
//! daemon, and acks not yet delivered (§6.2, §9).
//!
//! - Events are numbered here, from after the daemon's `last_stored_seq`,
//!   each with its `at_ms`.
//! - **Only the newest whole object per item id is kept**: a newer `item`
//!   event for an id replaces an older one not yet on its way. The number
//!   it had is simply skipped (gaps are legal).
//! - **Bounded** by `PANE_BUFFER_MAX_EVENTS` and `PANE_BUFFER_MAX_BYTES`.
//!   Past either, everything waiting is dropped and **one** `Gap` stands
//!   for it (a later overflow widens that gap rather than adding another);
//!   the caller then re-reads the session with the driver's `snapshot()`.
//! - Batches stay within `MAX_BATCH_LEN` and `MAX_BATCH_BYTES`. One batch
//!   is in flight at a time; it leaves the buffer only once the daemon
//!   answered for it.

use std::collections::VecDeque;

use k5_agent_link::{AckRequest, Gap, LinkItem, Numbered, BATCH_ENVELOPE_BYTES, MAX_BATCH_BYTES, MAX_BATCH_LEN};
use k5_agent_proto::Event;

struct Entry {
    item: Numbered<LinkItem>,
    bytes: usize,
    in_flight: bool,
    /// The item id, for an `item` or `session_item` event.
    key: Option<String>,
}

/// What a push did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pushed {
    Kept,
    /// The buffer overflowed: everything waiting became one gap. Re-read
    /// the session from the vendor.
    Overflowed,
    /// A log line or audit record was not queued: the pane's own items are
    /// past their share of the buffer ([`OWN_SHARE`]), so they never crowd
    /// out events.
    Dropped,
}

/// The pane's own items (log lines, audit records) may fill at most one
/// part in this many of the buffer's caps.
pub const OWN_SHARE: usize = 8;

pub struct Outbox {
    next_seq: u64,
    pending: VecDeque<Entry>,
    bytes: usize,
    acks: VecDeque<AckRequest>,
    max_events: usize,
    max_bytes: usize,
    /// A batch over a cap was refused: send at most this many next time.
    batch_limit: usize,
}

impl Outbox {
    /// A buffer that numbers on after `last_stored_seq`.
    pub fn new(last_stored_seq: u64) -> Outbox {
        Outbox::with_limits(last_stored_seq, k5_agent_link::PANE_BUFFER_MAX_EVENTS, k5_agent_link::PANE_BUFFER_MAX_BYTES)
    }

    pub fn with_limits(last_stored_seq: u64, max_events: usize, max_bytes: usize) -> Outbox {
        Outbox {
            next_seq: last_stored_seq + 1,
            pending: VecDeque::new(),
            bytes: 0,
            acks: VecDeque::new(),
            max_events,
            max_bytes,
            batch_limit: MAX_BATCH_LEN,
        }
    }

    /// The last number given out, if any.
    pub fn last_seq(&self) -> Option<u64> {
        (self.next_seq > 1).then(|| self.next_seq - 1)
    }

    pub fn is_empty(&self) -> bool {
        self.pending.is_empty() && self.acks.is_empty()
    }

    /// Queue one event, numbered now.
    pub fn push(&mut self, event: Event, at_ms: u64) -> Pushed {
        let key = match &event {
            Event::Item(t) => Some(t.item.id.clone()),
            Event::SessionItem(s) => Some(s.item.id.clone()),
            _ => None,
        };
        if let Some(k) = &key {
            // The newest whole object wins: drop an older one still waiting.
            if let Some(pos) = self.pending.iter().position(|e| !e.in_flight && e.key.as_deref() == Some(k.as_str())) {
                let old = self.pending.remove(pos).expect("position is in range");
                self.bytes -= old.bytes;
            }
        }
        let seq = self.take_seq();
        let item = Numbered { seq, at_ms, body: LinkItem::Event(event) };
        let bytes = k5_agent_link::encoded_len(&item).unwrap_or(0);
        self.bytes += bytes;
        self.pending.push_back(Entry { item, bytes, in_flight: false, key });
        if self.pending.len() > self.max_events || self.bytes > self.max_bytes {
            self.overflow(at_ms);
            return Pushed::Overflowed;
        }
        Pushed::Kept
    }

    /// Queue a link item of the pane's own (a log line, an audit record),
    /// numbered now.
    pub fn push_item(&mut self, body: LinkItem, at_ms: u64) -> Pushed {
        let own = |e: &&Entry| matches!(e.item.body, LinkItem::Log(_) | LinkItem::Audit(_));
        let (n, b) = self.pending.iter().filter(own).fold((0usize, 0usize), |(n, b), e| (n + 1, b + e.bytes));
        let size = k5_agent_link::encoded_len(&Numbered { seq: self.next_seq, at_ms, body: body.clone() }).unwrap_or(usize::MAX);
        if n + 1 > self.max_events / OWN_SHARE || b + size > self.max_bytes / OWN_SHARE {
            return Pushed::Dropped;
        }
        let seq = self.take_seq();
        let item = Numbered { seq, at_ms, body };
        let bytes = k5_agent_link::encoded_len(&item).unwrap_or(0);
        self.bytes += bytes;
        self.pending.push_back(Entry { item, bytes, in_flight: false, key: None });
        if self.pending.len() > self.max_events || self.bytes > self.max_bytes {
            self.overflow(at_ms);
            return Pushed::Overflowed;
        }
        Pushed::Kept
    }

    fn take_seq(&mut self) -> u64 {
        let s = self.next_seq;
        self.next_seq += 1;
        s
    }

    /// The oldest waiting events (not in flight) are dropped until the
    /// buffer is back to three quarters of its caps, and one gap stands for
    /// them, merged with any gap already waiting (so there is only ever
    /// one).
    fn overflow(&mut self, at_ms: u64) {
        let mut from = u64::MAX;
        let mut to = 0u64;
        let mut note = |e: &Entry| match &e.item.body {
            // A gap's own number marks nothing lost: only its range counts.
            LinkItem::Gap(g) => {
                from = from.min(g.from_seq);
                to = to.max(g.to_seq);
            }
            LinkItem::Event(_) | LinkItem::Log(_) | LinkItem::Audit(_) => {
                from = from.min(e.item.seq);
                to = to.max(e.item.seq);
            }
        };
        // Any waiting gap folds into the new one.
        let mut kept = VecDeque::with_capacity(self.pending.len());
        for e in self.pending.drain(..) {
            if !e.in_flight && matches!(e.item.body, LinkItem::Gap(_)) {
                note(&e);
            } else {
                kept.push_back(e);
            }
        }
        self.pending = kept;
        self.bytes = self.pending.iter().map(|e| e.bytes).sum();
        let (max_n, max_b) = (self.max_events * 3 / 4, self.max_bytes / 4 * 3);
        let mut i = 0;
        while (self.pending.len() > max_n || self.bytes > max_b) && i < self.pending.len() {
            if self.pending[i].in_flight {
                i += 1;
                continue;
            }
            let e = self.pending.remove(i).expect("index in range");
            self.bytes -= e.bytes;
            note(&e);
        }
        if to >= from {
            self.push_gap(from, to, "the pane's buffer overflowed: the daemon was away or slow", at_ms);
        }
    }

    fn push_gap(&mut self, from_seq: u64, to_seq: u64, reason: &str, at_ms: u64) {
        let seq = self.take_seq();
        let item = Numbered {
            seq,
            at_ms,
            body: LinkItem::Gap(Gap { from_seq, to_seq, reason: reason.to_owned() }),
        };
        let bytes = k5_agent_link::encoded_len(&item).unwrap_or(0);
        self.bytes += bytes;
        self.pending.push_back(Entry { item, bytes, in_flight: false, key: None });
    }

    /// Queue an ack (acks go before events).
    pub fn push_ack(&mut self, ack: AckRequest) {
        self.acks.push_back(ack);
    }

    pub fn front_ack(&self) -> Option<&AckRequest> {
        self.acks.front()
    }

    pub fn pop_ack(&mut self) {
        self.acks.pop_front();
    }

    /// The next batch, marked in flight: oldest first, within the length
    /// and byte caps (`envelope` is the request's size around its elements).
    /// None when a batch is already in flight or nothing waits.
    pub fn take_batch(&mut self, envelope: usize) -> Option<Vec<Numbered<LinkItem>>> {
        if self.pending.iter().any(|e| e.in_flight) || self.pending.is_empty() {
            return None;
        }
        let budget = MAX_BATCH_BYTES.saturating_sub(envelope.max(BATCH_ENVELOPE_BYTES));
        let mut used = 0usize;
        let mut out = Vec::new();
        for e in self.pending.iter_mut() {
            if out.len() >= self.batch_limit {
                break;
            }
            if !out.is_empty() && used + e.bytes + 1 > budget {
                break;
            }
            used += e.bytes + 1;
            e.in_flight = true;
            out.push(e.item.clone());
        }
        Some(out)
    }

    /// The daemon answered for the batch in flight (stored, replayed or
    /// rejected: each counts as handled and is never sent again).
    pub fn batch_handled(&mut self) {
        self.remove_in_flight();
        self.batch_limit = MAX_BATCH_LEN;
    }

    /// No answer for the batch in flight: it goes again as it is.
    pub fn batch_unsent(&mut self) {
        for e in self.pending.iter_mut() {
            e.in_flight = false;
        }
    }

    /// The batch in flight was refused as malformed (400) or too large
    /// (413). Never resent as it is: a batch of several is split (half next
    /// time); a single element is dropped, and a gap stands for it.
    pub fn batch_refused(&mut self, at_ms: u64) {
        let n = self.pending.iter().filter(|e| e.in_flight).count();
        if n > 1 {
            self.batch_unsent();
            self.batch_limit = (n / 2).max(1);
            return;
        }
        // A refused gap is dropped with no gap for it: a gap of a gap would
        // only be refused the same way, for ever.
        let lone_gap = self.pending.iter().any(|e| e.in_flight && matches!(e.item.body, LinkItem::Gap(_)));
        let dropped = self.remove_in_flight();
        self.batch_limit = MAX_BATCH_LEN;
        if lone_gap {
            return;
        }
        if let (Some(&from), Some(&to)) = (dropped.iter().min(), dropped.iter().max()) {
            self.push_gap(from, to, "the daemon refused this event", at_ms);
        }
    }

    /// Drop every event, in flight or not (the session was ended).
    pub fn drop_events(&mut self) {
        self.pending.clear();
        self.bytes = 0;
        self.batch_limit = MAX_BATCH_LEN;
    }

    #[cfg(test)]
    pub fn acks_for_tests(&self) -> Vec<AckRequest> {
        self.acks.iter().cloned().collect()
    }

    #[cfg(test)]
    pub fn items_for_tests(&self) -> Vec<LinkItem> {
        self.pending.iter().map(|e| e.item.body.clone()).collect()
    }

    #[cfg(all(test, not(feature = "stub-driver")))]
    pub fn events_for_tests(&self) -> Vec<Event> {
        self.pending
            .iter()
            .filter_map(|e| match &e.item.body {
                LinkItem::Event(ev) => Some(ev.clone()),
                _ => None,
            })
            .collect()
    }

    fn remove_in_flight(&mut self) -> Vec<u64> {
        let mut gone = Vec::new();
        let mut bytes = self.bytes;
        self.pending.retain(|e| {
            if e.in_flight {
                bytes -= e.bytes;
                gone.push(e.item.seq);
                false
            } else {
                true
            }
        });
        self.bytes = bytes;
        gone
    }

    /// After a later hello: the daemon has stored everything up to
    /// `last_stored_seq`. Drop those, and send the rest (in flight or not)
    /// again.
    pub fn stored_through(&mut self, last_stored_seq: u64) {
        self.batch_unsent();
        let mut bytes = self.bytes;
        self.pending.retain(|e| {
            let keep = e.item.seq > last_stored_seq;
            if !keep {
                bytes -= e.bytes;
            }
            keep
        });
        self.bytes = bytes;
        if self.next_seq <= last_stored_seq {
            self.next_seq = last_stored_seq + 1;
        }
    }

    #[cfg(test)]
    fn seqs(&self) -> Vec<u64> {
        self.pending.iter().map(|e| e.item.seq).collect()
    }

    #[cfg(test)]
    fn gaps(&self) -> Vec<Gap> {
        self.pending
            .iter()
            .filter_map(|e| match &e.item.body {
                LinkItem::Gap(g) => Some(g.clone()),
                _ => None,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use k5_agent_proto::{Item, ItemBody, ItemStatus, TextBody, TurnItem, TurnStarted};

    fn started(n: u32) -> Event {
        Event::TurnStarted(TurnStarted { turn_id: format!("t{n}"), delivery_id: None })
    }

    fn item(id: &str, text: &str) -> Event {
        Event::Item(TurnItem {
            turn_id: "t".into(),
            item: Item {
                id: id.into(),
                status: ItemStatus::InProgress,
                body: ItemBody::AgentMessage(TextBody { text: text.into(), streamed: false, size: None }),
            },
        })
    }

    #[test]
    fn events_number_on_from_the_daemons_count_and_carry_their_time() {
        let mut o = Outbox::new(41);
        o.push(started(1), 7);
        o.push(started(2), 8);
        assert_eq!(o.seqs(), vec![42, 43]);
        let b = o.take_batch(64).unwrap();
        assert_eq!(b.iter().map(|n| (n.seq, n.at_ms)).collect::<Vec<_>>(), vec![(42, 7), (43, 8)]);
        assert!(o.take_batch(64).is_none(), "one batch in flight at a time");
        o.batch_handled();
        assert!(o.is_empty());
        assert_eq!(o.last_seq(), Some(43));
    }

    #[test]
    fn only_the_newest_object_per_item_id_waits() {
        let mut o = Outbox::new(0);
        o.push(item("a", "1"), 1);
        o.push(item("b", "1"), 1);
        o.push(item("a", "12"), 1);
        assert_eq!(o.seqs(), vec![2, 3], "a's older object (1) is gone; its number is a legal gap");
        // One in flight is not replaced: it has already gone.
        let _ = o.take_batch(64).unwrap();
        o.push(item("a", "123"), 1);
        assert_eq!(o.seqs(), vec![2, 3, 4]);
    }

    #[test]
    fn an_overflow_drops_the_oldest_behind_one_gap_however_often_it_happens() {
        let mut o = Outbox::with_limits(10, 8, usize::MAX);
        for i in 0..8 {
            assert_eq!(o.push(started(i), 1), Pushed::Kept);
        }
        assert_eq!(o.push(started(8), 1), Pushed::Overflowed);
        // 9 waiting (11..=19): the oldest go until 6 are left, behind a gap.
        let gaps = o.gaps();
        assert_eq!(gaps.len(), 1);
        assert_eq!((gaps[0].from_seq, gaps[0].to_seq), (11, 13));
        assert_eq!(o.seqs(), vec![14, 15, 16, 17, 18, 19, 20], "the newest kept, the gap numbered last");
        o.push(started(9), 1);
        assert_eq!(o.push(started(10), 1), Pushed::Overflowed);
        let gaps = o.gaps();
        assert_eq!(gaps.len(), 1, "one gap: {gaps:?}");
        assert_eq!((gaps[0].from_seq, gaps[0].to_seq), (11, 15), "the new gap covers the old one and the next oldest");
        assert_eq!(o.seqs(), vec![16, 17, 18, 19, 21, 22, 23], "nothing kept is inside the gap; the gap is numbered last");
        // Byte cap too.
        let mut o = Outbox::with_limits(0, 1000, 300);
        let mut over = false;
        for i in 0..20 {
            over |= o.push(item(&format!("i{i}"), "xxxxxxxxxxxxxxxxxxxxxxxxxxxxxx"), 1) == Pushed::Overflowed;
        }
        assert!(over);
        assert_eq!(o.gaps().len(), 1);
    }

    #[test]
    fn a_refused_gap_never_becomes_a_gap_of_a_gap() {
        let mut o = Outbox::with_limits(0, 2, usize::MAX);
        for i in 0..3 {
            o.push(started(i), 1);
        }
        assert_eq!(o.gaps().len(), 1);
        // Send the events first, then the gap alone, refused.
        let mut refused_gap = false;
        while let Some(b) = o.take_batch(64) {
            if b.len() > 1 {
                o.batch_refused(1); // split
            } else if matches!(b[0].body, LinkItem::Gap(_)) {
                o.batch_refused(1);
                refused_gap = true;
            } else {
                o.batch_handled();
            }
        }
        assert!(refused_gap);
        assert!(o.gaps().is_empty(), "the refused gap is dropped, not replaced");
        assert!(o.is_empty());
    }

    #[test]
    fn batches_keep_to_the_length_cap() {
        let mut o = Outbox::new(0);
        for i in 0..(MAX_BATCH_LEN as u32 + 10) {
            o.push(started(i), 1);
        }
        let b = o.take_batch(64).unwrap();
        assert_eq!(b.len(), MAX_BATCH_LEN);
        o.batch_handled();
        assert_eq!(o.take_batch(64).unwrap().len(), 10);
    }

    #[test]
    fn a_refused_batch_is_split_then_a_lone_refused_event_becomes_a_gap() {
        let mut o = Outbox::new(0);
        for i in 0..4 {
            o.push(started(i), 1);
        }
        assert_eq!(o.take_batch(64).unwrap().len(), 4);
        o.batch_refused(1);
        assert_eq!(o.take_batch(64).unwrap().len(), 2, "split in half");
        o.batch_refused(1);
        let one = o.take_batch(64).unwrap();
        assert_eq!(one.len(), 1);
        o.batch_refused(1);
        assert_eq!(o.gaps().len(), 1);
        assert_eq!((o.gaps()[0].from_seq, o.gaps()[0].to_seq), (1, 1));
        assert_eq!(o.seqs(), vec![2, 3, 4, 5], "the gap goes last, numbered above what it covers");
    }

    #[test]
    fn a_later_hello_drops_what_the_daemon_stored() {
        let mut o = Outbox::new(0);
        for i in 0..5 {
            o.push(started(i), 1);
        }
        let _ = o.take_batch(64).unwrap();
        o.stored_through(3);
        assert_eq!(o.seqs(), vec![4, 5]);
        assert_eq!(o.take_batch(64).unwrap().len(), 2, "nothing left in flight");
    }
}
