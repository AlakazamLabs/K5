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
//! **When the daemon goes away** (no answer), whichever thread noticed
//! says hello again with the **same** secret and no claim, retrying with
//! backoff capped at 30 s and no time bound, while the app keeps
//! buffering. The answer's `last_stored_seq` drops what the daemon already
//! has; the rest is sent. **The pane keeps its own command cursor**
//! (never the daemon's `next_command_seq` from a later hello) and drops
//! any command number it has already received.
//!
//! **Final answers**: 409 `stale_pane` (another run took over) and any 403
//! after hello end the pane; it never says hello with a new secret.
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

/// Why the link ended the pane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Final {
    /// 409 `stale_pane`: another pane run took over.
    Stale,
    /// 403 after hello, or a refused later hello.
    Refused(String),
    /// A daemon fault on a later hello.
    Fault(String),
}

impl Final {
    pub fn words(&self) -> String {
        match self {
            Final::Stale => "another pane took over this session".to_owned(),
            Final::Refused(m) => format!("the daemon refused this pane: {m}"),
            Final::Fault(m) => format!("the daemon cannot serve this pane: {m}"),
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
    /// The daemon came back and a later hello went through: re-send the
    /// session as it stands (`snapshot`). `restart_requested`: finish the
    /// turn, then exit.
    Rehello { restart_requested: bool },
    /// The link is over; the pane exits.
    Final(Final),
}

type Notify = Box<dyn Fn(Note) + Send + Sync>;
type Log = Box<dyn Fn(&str) + Send + Sync>;

struct Cursor {
    next: u64,
    seen: HashSet<u64>,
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
    notify: Notify,
    log: Log,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Link {
    /// The link after a successful hello. Numbers events on from
    /// `last_stored_seq` and polls from `next_command_seq`. Threads start
    /// with [`Link::start`].
    pub fn new(client: LinkClient, hello: &HelloResponse, notify: Notify, log: Log) -> Arc<Link> {
        Arc::new(Link {
            client,
            out: Mutex::new(Outbox::new(hello.last_stored_seq)),
            changed: Condvar::new(),
            generation: Mutex::new(0),
            recovering: Mutex::new(()),
            cursor: Mutex::new(Cursor { next: hello.next_command_seq.max(1), seen: HashSet::new() }),
            stop: AtomicBool::new(false),
            ended: AtomicBool::new(false),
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
        let me = Arc::clone(self);
        let _ = std::thread::Builder::new().name("pane-link-poll-now".into()).spawn(move || {
            let from = lock(&me.cursor).next;
            if let Answer::Ok(elements) = me.client.commands(from, 0) {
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
            if left.is_zero() || self.stop.load(Ordering::SeqCst) {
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

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    fn end(&self, f: Final) {
        if !self.ended.swap(true, Ordering::SeqCst) {
            (self.log)(&format!("link: final: {}", f.words()));
            (self.notify)(Note::Final(f));
        }
        self.shutdown();
    }

    fn generation(&self) -> u64 {
        *lock(&self.generation)
    }

    /// No answer from the daemon on generation `seen`: say hello again
    /// (once, whichever thread gets here first) until it answers.
    fn recover(&self, seen: u64) {
        let _one = lock(&self.recovering);
        if self.generation() != seen || self.stopped() {
            return;
        }
        (self.log)("link: no answer from the daemon; saying hello again with the same secret");
        let r = hello::hello(&self.client, None, || lock(&self.out).last_seq(), Retry::RECOVER, || self.stopped());
        match r {
            Ok(resp) => {
                lock(&self.out).stored_through(resp.last_stored_seq);
                *lock(&self.generation) += 1;
                self.changed.notify_all();
                (self.log)(&format!("link: hello again: the daemon has stored through {}", resp.last_stored_seq));
                (self.notify)(Note::Rehello { restart_requested: resp.restart_requested });
            }
            Err(HelloFailed::Stale) => self.end(Final::Stale),
            Err(HelloFailed::Refused(m)) => self.end(Final::Refused(m)),
            Err(HelloFailed::Fault(m) | HelloFailed::Rejected(m) | HelloFailed::Unreachable(m)) => self.end(Final::Fault(m)),
            Err(HelloFailed::Stopped) => {}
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
                    if let Some(a) = out.front_ack() {
                        break Job::Ack(a.clone());
                    }
                    if let Some(b) = out.take_batch(envelope) {
                        break Job::Batch(b);
                    }
                    out = self.changed.wait_timeout(out, Duration::from_millis(500)).unwrap_or_else(|e| e.into_inner()).0;
                }
            };
            let generation = self.generation();
            match job {
                Job::Ack(a) => match self.client.ack(&a) {
                    Answer::Ok(()) => lock(&self.out).pop_ack(),
                    Answer::Rejected { status, message } => {
                        // 404 (no such command) or 409 (never sent): ids only.
                        (self.log)(&format!("link: ack for command {} answered {status} ({message}); dropped", a.command_seq));
                        lock(&self.out).pop_ack();
                    }
                    Answer::Retry(d) => sleep_unless(d, &|| self.stopped()),
                    Answer::Stale => self.end(Final::Stale),
                    Answer::Refused(m) => self.end(Final::Refused(m)),
                    Answer::Fault(m) => {
                        (self.log)(&format!("link: ack for command {} hit a daemon fault ({m}); retrying", a.command_seq));
                        sleep_unless(Duration::from_secs(1), &|| self.stopped());
                    }
                    Answer::Down(_) => self.recover(generation),
                },
                Job::Batch(b) => {
                    let (first, last, n) = (b.first().map(|x| x.seq), b.last().map(|x| x.seq), b.len());
                    match self.client.events(b) {
                        Answer::Ok(resp) => {
                            lock(&self.out).batch_handled();
                            for r in &resp.rejected {
                                (self.log)(&format!("link: event {} rejected by the daemon ({}); not resent", r.seq, r.reason));
                            }
                        }
                        Answer::Rejected { status, message } => {
                            (self.log)(&format!(
                                "link: batch {first:?}..{last:?} ({n} events) answered {status} ({message}); split or dropped with a gap"
                            ));
                            lock(&self.out).batch_refused(now_ms());
                        }
                        Answer::Retry(d) => {
                            lock(&self.out).batch_unsent();
                            sleep_unless(d, &|| self.stopped());
                        }
                        Answer::Stale => self.end(Final::Stale),
                        Answer::Refused(m) => self.end(Final::Refused(m)),
                        Answer::Fault(m) => {
                            (self.log)(&format!("link: batch hit a daemon fault ({m}); retrying"));
                            lock(&self.out).batch_unsent();
                            sleep_unless(Duration::from_secs(1), &|| self.stopped());
                        }
                        Answer::Down(_) => {
                            lock(&self.out).batch_unsent();
                            self.recover(generation);
                        }
                    }
                }
            }
            self.changed.notify_all();
        }
    }

    fn poller(self: Arc<Self>) {
        while !self.stopped() {
            let generation = self.generation();
            let from = lock(&self.cursor).next;
            match self.client.commands(from, POLL_WAIT_SECS) {
                Answer::Ok(elements) => self.take_commands(elements),
                Answer::Retry(d) => sleep_unless(d, &|| self.stopped()),
                Answer::Stale => self.end(Final::Stale),
                Answer::Refused(m) => self.end(Final::Refused(m)),
                Answer::Fault(m) | Answer::Rejected { message: m, .. } => {
                    (self.log)(&format!("link: the poll was refused ({m}); polling again shortly"));
                    sleep_unless(Duration::from_secs(1), &|| self.stopped());
                }
                Answer::Down(_) => self.recover(generation),
            }
        }
    }

    /// Hand on each command not received before; drop the rest.
    fn take_commands(&self, elements: Vec<serde_json::Value>) {
        for r in k5_agent_link::decode_batch::<Numbered<Command>>(elements) {
            let seq = match &r {
                Ok(n) => Some(n.seq),
                Err(e) => e.seq,
            };
            let Some(seq) = seq else {
                (self.log)("link: a command with no readable number; it cannot be acked");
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
    }

    #[cfg(test)]
    pub fn next_command_seq(&self) -> u64 {
        lock(&self.cursor).next
    }
}

#[cfg(test)]
pub mod fake;

#[cfg(test)]
mod tests;
