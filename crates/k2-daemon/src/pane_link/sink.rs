//! The dispatch point (§13 S1): one trait that each sink
//! implements, so none of them edits the link's handlers.
//!
//! | Slice | Registers for |
//! |---|---|
//! | S4 | acks and `turn_started` → delivery states; hello → release the held first prompt; pane death → fail queued deliveries |
//! | S5 | events → the activity row, usage, the reaper's clock; hello → the reaper's restart grace; death → settle the row |
//! | S6a | events and gaps → the trace (it reassembles and scrubs `item_delta` text); audit records → the trace |
//! | S7 | `approval_asked` → a card; hello → re-match re-announced requests; death → close cards |
//!
//! Each sink has one line in [`register_all`], which daemon boot calls.
//!
//! # The rules a sink is written to
//!
//! 1. **A sink cannot fail the count.** Every method returns `()`.
//!    `stored_through` means "handed to every sink and recorded". A sink
//!    that must keep something durably does it itself, before it returns.
//! 2. **At least once, by sequence number.** S1 skips events at or below
//!    the session's `last_event_seq`, so a replay after a pane or daemon
//!    restart is not handed on again. But the number is committed after
//!    the sinks run, so a daemon that dies in between hands those events
//!    on twice: sinks are idempotent by `(session, seq)`. The same holds
//!    for two batches of one pane in flight at once.
//! 3. **Inline, in registration order**, on a blocking-pool thread. A slow
//!    sink delays the pane's reply; heavy work goes to the sink's own
//!    worker.
//! 4. **A panicking sink** is caught and logged by name; the other sinks
//!    and the handler carry on.
//! 5. `item_delta` text is passed on as it is; S6a reassembles and scrubs
//!    it. **No sink logs a body or puts one on the bus before the scrub.**

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, OnceLock, RwLock};

use k2_core::log_debug;
use k5_agent_link::{AckRequest, Gap, LinkAudit, Numbered};
use k5_agent_proto::Event;

/// The session an event belongs to.
#[derive(Debug, Clone, Copy)]
pub struct PaneSessionRef<'a> {
    /// The K2 session id.
    pub session_id: &'a str,
    /// The pane run that sent it, when one has said hello.
    pub pane_run_id: Option<&'a str>,
}

/// A hello, without its claim or secret (sinks never see either).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelloInfo {
    /// The contract version the pane speaks.
    pub contract_version: u32,
    /// The pane binary's version.
    pub pane_version: String,
    /// The pane process.
    pub pane_run_id: String,
    /// The last event number the pane assigned.
    pub last_event_seq: Option<u64>,
    /// This hello bound the secret (the pane process's first); false for
    /// a retry or a hello after a daemon restart.
    pub first: bool,
    /// This hello is from a new run taking over the session (it is not
    /// current until its agent is ready).
    pub taking_over: bool,
}

/// A hand-over between two pane runs of one session: ids only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandOverInfo {
    /// The run handed over from, and its PTY child's pid.
    pub old_run_id: Option<String>,
    pub old_pid: Option<i32>,
    /// The run now current, and its PTY child's pid.
    pub new_run_id: Option<String>,
    pub new_pid: Option<i32>,
}

/// One consumer of the link. Every method has an empty default body.
///
/// **Delivery is at least once.** The same event, gap, hello or ack
/// can reach a sink twice: after a daemon restart between the sinks and
/// the commit, when two batches of one pane are in flight, or when the
/// pane retries a request the daemon answered 503 after the sinks ran. A
/// sink dedupes by `(session_id, seq)` (by command number for acks).
pub trait PaneEventSink: Send + Sync {
    /// A short name for log lines.
    fn name(&self) -> &'static str;
    /// A pane said hello (first, retried, or after a daemon restart).
    fn on_hello(&self, _session: &PaneSessionRef<'_>, _hello: &HelloInfo) {}
    /// One event, in order, never one already handled (see rule 2).
    fn on_event(&self, _session: &PaneSessionRef<'_>, _event: &Numbered<Event>) {}
    /// The pane lost events `gap.from_seq..=gap.to_seq` (its buffer
    /// overflowed); it re-reads the turn from the vendor after this.
    fn on_gap(&self, _session: &PaneSessionRef<'_>, _seq: u64, _gap: &Gap) {}
    /// A typed audit record from the pane's driver (a never-ask answer, a
    /// refused request; no content), numbered `seq` in the session's events.
    /// Its strings are already cut and cleaned; `count` says how many
    /// repeats it stands for; `at_ms` is the pane's clock, not the daemon's.
    fn on_audit(&self, _session: &PaneSessionRef<'_>, _seq: u64, _audit: &LinkAudit) {}
    /// The pane acked a command; the `pane_commands` row is already updated.
    fn on_ack(&self, _session: &PaneSessionRef<'_>, _ack: &AckRequest) {}
    /// The pane acked command `seq` again, or acked it after the command
    /// had already moved past that state (a `turn_started` that came
    /// first): nothing changed. A sink whose work for the command's
    /// current state may never have run (the daemon died between the
    /// commit and the sinks) checks its own mark (S4a: `sinks_told`).
    fn on_ack_repeated(&self, _session: &PaneSessionRef<'_>, _seq: u64) {}
    /// The daemon settled command `seq` itself (S4a): failed by the 24 h
    /// sweep, as an unreadable row, or over the link's size limit at the
    /// poll. The row is already updated.
    fn on_settled(&self, _session: &PaneSessionRef<'_>, _seq: u64) {}
    /// The pane session died: its PTY exited (`pty_exited`), or it was
    /// ended on purpose (`end_session`: `dismissed`, `stopped`,
    /// `claim_spent`, `spawn_failed`, ...). Reported once.
    fn on_pane_dead(&self, _session: &PaneSessionRef<'_>, _reason: &str) {}
    /// No poll for the clock's limit while the PTY child is alive: the link
    /// is stalled (the agent may well be working). Nothing was failed.
    fn on_stalled(&self, _session: &PaneSessionRef<'_>) {}
    /// A stalled session's pane called again: live.
    fn on_resumed(&self, _session: &PaneSessionRef<'_>) {}
    /// A new pane run took over the session (its agent is ready); the old
    /// run is answered 409 from now on.
    fn on_hand_over(&self, _session: &PaneSessionRef<'_>, _hand: &HandOverInfo) {}
    /// A takeover was cancelled (the new run died or failed before it was
    /// ready); the current run stays.
    fn on_takeover_cancelled(&self, _session: &PaneSessionRef<'_>) {}
}

fn registry() -> &'static RwLock<Vec<Arc<dyn PaneEventSink>>> {
    static SINKS: OnceLock<RwLock<Vec<Arc<dyn PaneEventSink>>>> = OnceLock::new();
    SINKS.get_or_init(|| RwLock::new(Vec::new()))
}

/// Add a sink. It receives everything from now on, after the sinks added
/// before it.
pub fn register(sink: Arc<dyn PaneEventSink>) {
    registry().write().unwrap_or_else(|e| e.into_inner()).push(sink);
}

/// Daemon boot: every sink, one line each. There are none.
pub fn register_all() {
    // S4: register(Arc::new(crate::pane_deliveries::Sink));
    // S5: register(Arc::new(crate::pane_activity::Sink));
    // S6a: register(Arc::new(crate::pane_trace::Sink));
    // S7: register(Arc::new(crate::pane_approvals::Sink));
    REGISTERED_AT_BOOT.store(true, std::sync::atomic::Ordering::SeqCst);
}

static REGISTERED_AT_BOOT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// [`register_all`] has run: every sink is in place (the boot
/// order's test).
pub fn registered_at_boot() -> bool {
    REGISTERED_AT_BOOT.load(std::sync::atomic::Ordering::SeqCst)
}

/// Hand `f` to every sink in order, catching a panic per sink.
pub(crate) fn each(what: &'static str, session_id: &str, f: impl Fn(&dyn PaneEventSink)) {
    let sinks: Vec<Arc<dyn PaneEventSink>> = registry().read().unwrap_or_else(|e| e.into_inner()).clone();
    for sink in sinks {
        if catch_unwind(AssertUnwindSafe(|| f(sink.as_ref()))).is_err() {
            log_debug!("[pane-link] session={session_id}: sink {} panicked in {what}; the others carry on", sink.name());
        }
    }
}
