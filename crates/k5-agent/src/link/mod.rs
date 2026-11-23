//! The pane's link to the daemon (§3.3, §6, §9): hello, then two
//! threads.
//!
//! - **The sender** delivers acks, then batches of numbered events, one
//!   request at a time. A batch leaves the buffer only once the daemon
//!   answered for it; the `rejected` ones count as handled and are never
//!   sent again.
//! - **The poller** holds the commands long poll (`wait=20`, a 30 s client
//!   deadline), and hands each command it has not received before to the
//!   app. It keeps polling in raw mode too.
//!
//! **When the daemon doesn't answer** (no connection, or 503 `not_ready`),
//! the link backs off (capped at 30 s) and says hello again with the
//! **same** secret and no claim, while the app keeps buffering. The
//! answer's `last_stored_seq` drops what the daemon already has; the rest
//! is sent. **The pane keeps its own command cursor** (never the daemon's
//! `next_command_seq` from a later hello) and drops any command number it
//! has already received. Any successful request resets the clock below.
//!
//! **Detached** (a working agent is never reaped). After
//! [`DETACH_AFTER`] of nothing but 503s or no answer, or on any 403 after
//! hello that is not `ended`, the link **detaches**: it stops sending,
//! keeps a bounded buffer (dropping the oldest behind one gap), tells the
//! app (which shows a band and keeps driving the agent locally), and tries
//! a hello with the same secret every [`REATTACH_EVERY`]. When one goes
//! through, it sends everything after the daemon's `last_stored_seq` and
//! tells the app it is back.
//!
//! **Final answers**: 403 `ended` (the session was ended on purpose: the
//! one case where the link makes the pane end its agent) and 409
//! `stale_pane` (another pane run took over). It never says hello with a
//! new secret.
//!
//! Nothing here logs or prints the secret, the claim or an event or
//! command body: log lines carry numbers, kinds and statuses.

pub mod client;
pub mod hello;
pub mod http;
pub mod outbox;
pub mod shape;

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use k5_agent_link::{AckRequest, AckResult, Command, HelloResponse, LinkItem, Numbered, POLL_WAIT_SECS};
use k5_agent_proto::Event;

use client::{Answer, LinkClient};
use hello::{sleep_unless, HelloFailed, Retry};
use outbox::{Outbox, Pushed};

/// Wall-clock now, in Unix milliseconds.
pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// How long the link may get nothing but 503s or no answer, mid-session,
/// before it detaches: the same 5 minutes as at start-up.
pub const DETACH_AFTER: Duration = Duration::from_secs(300);

/// How often a detached link tries a hello.
pub const REATTACH_EVERY: Duration = Duration::from_secs(60);

/// The longest wait between retries.
pub const RETRY_CAP: Duration = Duration::from_secs(30);

/// Why the link ended the pane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Final {
    /// 409 `stale_pane`: another pane run took over.
    Stale,
    /// 403 `ended`: the session was ended on purpose. The pane acks what it
    /// holds `refused`, ends its agent and exits cleanly.
    Ended(String),
}

impl Final {
    pub fn words(&self) -> String {
        match self {
            Final::Stale => "another pane took over this session".to_owned(),
            Final::Ended(_) => format!("This session was ended in {}.", crate::names::PRODUCT_NAME),
        }
    }
}

/// A command element the pane could not read: acked `refused` /
/// `unsupported`, never dropped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unreadable {
    pub seq: u64,
    pub reason: String,
}

/// What the link tells the app.
#[derive(Debug, Clone, PartialEq)]
pub enum Note {
    /// A command not received before, in number order within a reply.
    Command(Result<Numbered<Command>, Unreadable>),
    /// A later hello went through (after an outage, or reattaching): the
    /// link is up. Re-send the session as it stands (`snapshot`).
    /// `restart_requested`: finish the turn, then exit.
    Rehello { restart_requested: bool },
    /// The link detached: the agent keeps running here, unseen by the
    /// daemon, until a [`Note::Rehello`].
    Detached,
    /// The link is over; the pane exits.
    Final(Final),
}

type Notify = Box<dyn Fn(Note) + Send + Sync>;
type Log = Box<dyn Fn(&str) + Send + Sync>;

struct Cursor {
    next: u64,
    seen: HashSet<u64>,
}

/// The link's health: when a request last succeeded, and the next backoff.
struct Health {
    last_ok: Instant,
    backoff: Duration,
}

/// The link's timing, shortened by the tests.
#[derive(Debug, Clone, Copy)]
pub struct Timing {
    pub detach_after: Duration,
    pub reattach_every: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Timing { detach_after: DETACH_AFTER, reattach_every: REATTACH_EVERY }
    }
}

pub struct Link {
    client: LinkClient,
    out: Mutex<Outbox>,
    changed: Condvar,
    generation: Mutex<u64>,
    recovering: Mutex<()>,
    cursor: Mutex<Cursor>,
    stop: AtomicBool,
    ended: AtomicBool,
    detached: AtomicBool,
    health: Mutex<Health>,
    timing: Timing,
    notify: Notify,
    log: Log,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Link {
    /// The link after a successful hello. Numbers events on from
    /// `last_stored_seq` and polls from `next_command_seq`. Threads start
    /// with [`Link::start`]. (The pane itself uses [`Link::with_timing`].)
    #[cfg(test)]
    pub fn new(client: LinkClient, hello: &HelloResponse, notify: Notify, log: Log) -> Arc<Link> {
        Link::with_timing(client, hello, notify, log, Timing::default())
    }

    pub fn with_timing(client: LinkClient, hello: &HelloResponse, notify: Notify, log: Log, timing: Timing) -> Arc<Link> {
        Link::build(client, Outbox::new(hello.last_stored_seq), hello, notify, log, timing)
    }

    /// A link whose buffer has small caps (tests: overflow it quickly).
    #[cfg(test)]
    pub fn with_buffer_caps(client: LinkClient, hello: &HelloResponse, max_events: usize, max_bytes: usize) -> Arc<Link> {
        let out = Outbox::with_limits(hello.last_stored_seq, max_events, max_bytes);
        Link::build(client, out, hello, Box::new(|_| {}), Box::new(|_| {}), Timing::default())
    }

    fn build(client: LinkClient, out: Outbox, hello: &HelloResponse, notify: Notify, log: Log, timing: Timing) -> Arc<Link> {
        Arc::new(Link {
            client,
            out: Mutex::new(out),
            changed: Condvar::new(),
            generation: Mutex::new(0),
            recovering: Mutex::new(()),
            cursor: Mutex::new(Cursor { next: hello.next_command_seq.max(1), seen: HashSet::new() }),
            stop: AtomicBool::new(false),
            ended: AtomicBool::new(false),
            detached: AtomicBool::new(false),
            health: Mutex::new(Health { last_ok: Instant::now(), backoff: Duration::from_millis(250) }),
            timing,
            notify,
            log,
        })
    }

    /// Start the sender and the poller.
    pub fn start(self: &Arc<Self>) {
        let s = Arc::clone(self);
        std::thread::Builder::new().name("pane-link-send".into()).spawn(move || s.sender()).expect("spawn the link sender");
        let p = Arc::clone(self);
        std::thread::Builder::new().name("pane-link-poll".into()).spawn(move || p.poller()).expect("spawn the link poller");
    }

    /// Queue one event (already shaped). Overflowed: re-read the session.
    pub fn push(&self, event: Event) -> Pushed {
        let r = lock(&self.out).push(event, now_ms());
        self.changed.notify_all();
        r
    }

    /// Queue a log line or an audit record of the pane's own.
    pub fn push_item(&self, item: LinkItem) -> Pushed {
        let r = lock(&self.out).push_item(item, now_ms());
        self.changed.notify_all();
        r
    }

    /// Queue an ack for command `seq`.
    pub fn ack(&self, seq: u64, delivery_id: Option<String>, result: AckResult) {
        lock(&self.out).push_ack(AckRequest {
            pane_run_id: self.client.run().clone(),
            command_seq: seq,
            delivery_id,
            result,
        });
        self.changed.notify_all();
    }

    /// One extra poll right now, with no wait (after `raw_closed`), beside
    /// the long poll. Its commands go through the same received-once rule.
    pub fn poll_now(self: &Arc<Self>) {
        if self.is_detached() {
            return;
        }
        let me = Arc::clone(self);
        let _ = std::thread::Builder::new().name("pane-link-poll-now".into()).spawn(move || {
            let from = lock(&me.cursor).next;
            if let Answer::Ok(elements) = me.client.commands(from, 0) {
                me.ok();
                me.take_commands(elements);
            }
        });
    }

    /// Wait until every queued event and ack is delivered, at most
    /// `within`. True when all went.
    pub fn flush(&self, within: Duration) -> bool {
        let until = Instant::now() + within;
        let mut out = lock(&self.out);
        while !out.is_empty() {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() || self.stopped() || self.is_detached() {
                return false;
            }
            out = self.changed.wait_timeout(out, left.min(Duration::from_millis(100))).unwrap_or_else(|e| e.into_inner()).0;
        }
        true
    }

    /// Stop both threads (they finish their current request).
    pub fn shutdown(&self) {
        self.stop.store(true, Ordering::SeqCst);
        self.changed.notify_all();
    }

    pub fn is_detached(&self) -> bool {
        self.detached.load(Ordering::SeqCst)
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    /// A final answer. `Ended` leaves the sender running so the app's
    /// `refused` acks can still go; the app shuts the link down as it
    /// exits. `Stale` stops it at once.
    fn end(&self, f: Final) {
        if matches!(f, Final::Ended(_)) {
            // The daemon keeps nothing more for an ended session: only acks
            // still go.
            lock(&self.out).drop_events();
            self.changed.notify_all();
        }
        if !self.ended.swap(true, Ordering::SeqCst) {
            (self.log)(&format!("link: final: {}", f.words()));
            let stale = f == Final::Stale;
            (self.notify)(Note::Final(f));
            if stale {
                self.shutdown();
            }
        }
    }

    fn generation(&self) -> u64 {
        *lock(&self.generation)
    }

    /// A request succeeded: the clock and the backoff start over.
    fn ok(&self) {
        let mut h = lock(&self.health);
        h.last_ok = Instant::now();
        h.backoff = Duration::from_millis(250);
    }

    /// Detach (once): stop sending, tell the app.
    fn detach(&self, why: &str) {
        if !self.detached.swap(true, Ordering::SeqCst) {
            (self.log)(&format!("link: detached ({why}); the agent keeps running here"));
            (self.notify)(Note::Detached);
            self.changed.notify_all();
        }
    }

    /// A 503, a fault or no answer: wait (at least `hint`, backing off to
    /// [`RETRY_CAP`]), unless the link has had nothing else for the whole
    /// detach bound: then detach. False when detached.
    fn failing(&self, hint: Duration) -> bool {
        let wait = {
            let mut h = lock(&self.health);
            if h.last_ok.elapsed() >= self.timing.detach_after {
                drop(h);
                self.detach("no answer but 503 or none");
                return false;
            }
            let w = hint.max(h.backoff).min(RETRY_CAP);
            h.backoff = (h.backoff * 2).min(RETRY_CAP);
            let left = self.timing.detach_after.saturating_sub(h.last_ok.elapsed());
            w.min(left).max(Duration::from_millis(10))
        };
        sleep_unless(wait, &|| self.stopped());
        true
    }

    /// The daemon came back (a later hello went through): drop what it
    /// stored, resend the rest, and tell the app.
    fn back(&self, resp: &HelloResponse) {
        self.ok();
        lock(&self.out).stored_through(resp.last_stored_seq);
        *lock(&self.generation) += 1;
        let was = self.detached.swap(false, Ordering::SeqCst);
        self.changed.notify_all();
        (self.log)(&format!(
            "link: hello again{}: the daemon has stored through {}",
            if was { " (reattached)" } else { "" },
            resp.last_stored_seq
        ));
        (self.notify)(Note::Rehello { restart_requested: resp.restart_requested });
    }

    /// No answer from the daemon on generation `seen`: say hello again
    /// (once, whichever thread gets here first) until it answers, within
    /// what is left of the detach bound.
    fn recover(&self, seen: u64) {
        let _one = lock(&self.recovering);
        if self.generation() != seen || self.stopped() || self.is_detached() {
            return;
        }
        (self.log)("link: no answer from the daemon; saying hello again with the same secret");
        let left = self.timing.detach_after.saturating_sub(lock(&self.health).last_ok.elapsed());
        let retry = Retry { give_up_after: Some(left), ..Retry::RECOVER };
        match hello::hello(&self.client, None, || lock(&self.out).last_seq(), retry, || self.stopped()) {
            Ok(resp) => self.back(&resp),
            Err(HelloFailed::Stale) => self.end(Final::Stale),
            Err(HelloFailed::Ended(m)) => self.end(Final::Ended(m)),
            Err(HelloFailed::Unreachable(_)) => self.detach("no hello answered within the bound"),
            Err(HelloFailed::Refused(m) | HelloFailed::Fault(m) | HelloFailed::Rejected(m)) => self.detach(&m),
            Err(HelloFailed::Stopped) => {}
        }
    }

    /// While detached: a hello with the same secret every
    /// `reattach_every`, until one goes through or the pane stops.
    fn reattach(&self) {
        while self.is_detached() && !self.stopped() {
            sleep_unless(self.timing.reattach_every, &|| self.stopped());
            if self.stopped() {
                return;
            }
            // Read before the match: a guard in the scrutinee would live
            // through `back()`, which takes the same lock.
            let last = lock(&self.out).last_seq();
            match self.client.hello(None, last) {
                Answer::Ok(resp) => {
                    self.back(&resp);
                    return;
                }
                Answer::Ended(m) => {
                    self.end(Final::Ended(m));
                    return;
                }
                Answer::Stale => {
                    self.end(Final::Stale);
                    return;
                }
                _ => {}
            }
        }
    }

    fn sender(self: Arc<Self>) {
        let envelope = self.client.batch_body_len(&[]);
        enum Job {
            Ack(AckRequest),
            Batch(Vec<Numbered<LinkItem>>),
        }
        while !self.stopped() {
            let job = {
                let mut out = lock(&self.out);
                loop {
                    if self.stopped() {
                        return;
                    }
                    // Detached: nothing goes out; the buffer keeps (bounded).
                    if !self.is_detached() {
                        if let Some(a) = out.front_ack() {
                            break Job::Ack(a.clone());
                        }
                        if let Some(b) = out.take_batch(envelope) {
                            break Job::Batch(b);
                        }
                    }
                    out = self.changed.wait_timeout(out, Duration::from_millis(500)).unwrap_or_else(|e| e.into_inner()).0;
                }
            };
            let generation = self.generation();
            match job {
                Job::Ack(a) => match self.client.ack(&a) {
                    Answer::Ok(()) => {
                        self.ok();
                        lock(&self.out).pop_ack();
                    }
                    Answer::Rejected { status, message } => {
                        // 404 (no such command), 409 (never sent), or a 2xx
                        // whose body did not parse: answered, ids only.
                        self.ok();
                        (self.log)(&format!("link: ack for command {} answered {status} ({message}); dropped", a.command_seq));
                        lock(&self.out).pop_ack();
                    }
                    Answer::Retry(d) => {
                        self.failing(d);
                    }
                    Answer::Stale => self.end(Final::Stale),
                    Answer::Ended(m) => self.end(Final::Ended(m)),
                    Answer::Refused(m) => self.detach(&m),
                    Answer::Fault(m) => {
                        (self.log)(&format!("link: ack for command {} hit a daemon fault ({m}); retrying", a.command_seq));
                        self.failing(Duration::from_secs(1));
                    }
                    Answer::Down(_) => {
                        if self.failing(Duration::ZERO) {
                            self.recover(generation);
                        }
                    }
                },
                Job::Batch(b) => {
                    let (first, last, n) = (b.first().map(|x| x.seq), b.last().map(|x| x.seq), b.len());
                    match self.client.events(b) {
                        Answer::Ok(resp) => {
                            self.ok();
                            lock(&self.out).batch_handled();
                            for r in &resp.rejected {
                                (self.log)(&format!("link: event {} rejected by the daemon ({}); not resent", r.seq, r.reason));
                            }
                        }
                        Answer::Rejected { status, .. } if (200..300).contains(&status) => {
                            // Stored, though the reply did not parse: handled,
                            // never split and resent.
                            self.ok();
                            (self.log)(&format!("link: batch {first:?}..{last:?} answered {status} with an unreadable body; counted as handled"));
                            lock(&self.out).batch_handled();
                        }
                        Answer::Rejected { status, message } => {
                            self.ok();
                            (self.log)(&format!(
                                "link: batch {first:?}..{last:?} ({n} events) answered {status} ({message}); split or dropped with a gap"
                            ));
                            lock(&self.out).batch_refused(now_ms());
                            // Never a no-wait retry after a refusal.
                            sleep_unless(Duration::from_secs(1), &|| self.stopped());
                        }
                        Answer::Retry(d) => {
                            lock(&self.out).batch_unsent();
                            self.failing(d);
                        }
                        Answer::Stale => self.end(Final::Stale),
                        Answer::Ended(m) => self.end(Final::Ended(m)),
                        Answer::Refused(m) => {
                            lock(&self.out).batch_unsent();
                            self.detach(&m);
                        }
                        Answer::Fault(m) => {
                            (self.log)(&format!("link: batch hit a daemon fault ({m}); retrying"));
                            lock(&self.out).batch_unsent();
                            self.failing(Duration::from_secs(1));
                        }
                        Answer::Down(_) => {
                            lock(&self.out).batch_unsent();
                            if self.failing(Duration::ZERO) {
                                self.recover(generation);
                            }
                        }
                    }
                }
            }
            self.changed.notify_all();
        }
    }

    fn poller(self: Arc<Self>) {
        while !self.stopped() {
            if self.is_detached() {
                self.reattach();
                continue;
            }
            let generation = self.generation();
            let from = lock(&self.cursor).next;
            match self.client.commands(from, POLL_WAIT_SECS) {
                Answer::Ok(elements) => {
                    self.ok();
                    if !self.take_commands(elements) {
                        // An element with no number can't be acked and comes
                        // back on the next poll: never a no-wait retry.
                        sleep_unless(Duration::from_secs(1), &|| self.stopped());
                    }
                }
                Answer::Retry(d) => {
                    self.failing(d);
                }
                Answer::Stale => self.end(Final::Stale),
                Answer::Ended(m) => self.end(Final::Ended(m)),
                Answer::Refused(m) => self.detach(&m),
                Answer::Fault(m) => {
                    (self.log)(&format!("link: the poll hit a daemon fault ({m}); polling again shortly"));
                    self.failing(Duration::from_secs(1));
                }
                Answer::Rejected { message: m, .. } => {
                    (self.log)(&format!("link: the poll was refused ({m}); polling again shortly"));
                    sleep_unless(Duration::from_secs(1), &|| self.stopped());
                }
                Answer::Down(_) => {
                    if self.failing(Duration::ZERO) {
                        self.recover(generation);
                    }
                }
            }
            if lock(&self.cursor).seen.len() > 100_000 {
                // Received numbers far below the cursor can't come again.
                let mut c = lock(&self.cursor);
                let floor = c.next.saturating_sub(10_000);
                c.seen.retain(|&s| s >= floor);
            }
        }
    }

    /// Hand on each command not received before; drop the rest. False when
    /// an element had no readable number.
    fn take_commands(&self, elements: Vec<serde_json::Value>) -> bool {
        let mut all_numbered = true;
        for r in k5_agent_link::decode_batch::<Numbered<Command>>(elements) {
            let seq = match &r {
                Ok(n) => Some(n.seq),
                Err(e) => e.seq,
            };
            let Some(seq) = seq else {
                (self.log)("link: a command with no readable number; it cannot be acked");
                all_numbered = false;
                continue;
            };
            {
                let mut c = lock(&self.cursor);
                if !c.seen.insert(seq) {
                    (self.log)(&format!("link: command {seq} was already received; dropped"));
                    continue;
                }
                c.next = c.next.max(seq + 1);
            }
            let note = match r {
                Ok(n) => Note::Command(Ok(n)),
                Err(e) => Note::Command(Err(Unreadable { seq, reason: e.reason })),
            };
            (self.notify)(note);
        }
        all_numbered
    }

    #[cfg(test)]
    pub fn next_command_seq(&self) -> u64 {
        lock(&self.cursor).next
    }

    #[cfg(test)]
    pub fn queued_acks(&self) -> Vec<AckRequest> {
        lock(&self.out).acks_for_tests()
    }

    /// Everything still queued for the daemon.
    #[cfg(all(test, not(feature = "stub-driver")))]
    pub fn queued_items(&self) -> Vec<LinkItem> {
        lock(&self.out).items_for_tests()
    }

    /// The events still queued for the daemon (newest whole object per item).
    #[cfg(all(test, not(feature = "stub-driver")))]
    pub fn queued_events(&self) -> Vec<Event> {
        lock(&self.out).events_for_tests()
    }
}

#[cfg(test)]
pub mod fake;

#[cfg(test)]
mod tests;
