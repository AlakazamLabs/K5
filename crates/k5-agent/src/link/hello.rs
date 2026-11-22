//! Saying hello, and what to do with each answer:
//!
//! | Answer | The pane |
//! |---|---|
//! | 200 | carries on |
//! | 503 `not_ready` (or a store hiccup) | retries after `retry_after_ms`, within the same bound as below |
//! | no answer (daemon down, socket gone) | retries with backoff capped at 30 s; at start-up gives up after 5 minutes |
//! | 500 | final: a daemon fault waiting won't fix |
//! | 403 `claim_spent` / `peer_refused` | final |
//! | 409 `stale_pane` | another run took over: exit at once |
//!
//! A later hello (after the daemon came back) presents the same secret and
//! no claim, and has no time bound: the pane keeps buffering and retrying
//! while the agent works. **It never says hello with a new secret** (that
//! fails the session) and **never execs itself** (a new process would
//! present a new secret): `restart_requested` means finish the turn and
//! exit, and the next wake starts a new pane with a fresh claim.

use std::time::{Duration, Instant};

use k5_agent_link::HelloResponse;

use super::client::{Answer, LinkClient};

/// How hello retries.
#[derive(Debug, Clone, Copy)]
pub struct Retry {
    /// The first backoff after no answer.
    pub first: Duration,
    /// The longest backoff.
    pub cap: Duration,
    /// Give up after this long (`None`: never).
    pub give_up_after: Option<Duration>,
}

impl Retry {
    /// At start-up: 5 minutes, backoff capped at 30 s.
    pub const STARTUP: Retry =
        Retry { first: Duration::from_millis(250), cap: Duration::from_secs(30), give_up_after: Some(Duration::from_secs(300)) };
    /// After the daemon went away mid-session: no bound.
    pub const RECOVER: Retry = Retry { first: Duration::from_millis(250), cap: Duration::from_secs(30), give_up_after: None };
}

/// Why hello did not get through.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HelloFailed {
    /// 403: the claim is spent or the caller is not the pane. Final.
    Refused(String),
    /// 403 `ended`: the session was ended on purpose. Final.
    Ended(String),
    /// 500: a daemon fault. Final.
    Fault(String),
    /// 409: another pane run took over.
    Stale,
    /// No answer within the bound.
    Unreachable(String),
    /// The daemon called the request wrong (400 ...): the pane's own fault.
    Rejected(String),
    /// Asked to stop while retrying.
    Stopped,
}

impl HelloFailed {
    /// Plain words for a person.
    pub fn words(&self) -> String {
        match self {
            HelloFailed::Refused(m) => format!("the daemon refused this pane: {m}"),
            HelloFailed::Ended(_) => format!("This session was ended in {}.", crate::names::PRODUCT_NAME),
            HelloFailed::Fault(m) => format!("the daemon cannot start this pane: {m}"),
            HelloFailed::Stale => "another pane took over this session".to_owned(),
            HelloFailed::Unreachable(m) => format!("could not reach the daemon after trying for 5 minutes ({m})"),
            HelloFailed::Rejected(m) => format!("the daemon did not accept the pane's hello: {m}"),
            HelloFailed::Stopped => "stopped".to_owned(),
        }
    }
}

/// Say hello until it is answered for good. `stop` is checked between
/// tries.
pub fn hello(
    client: &LinkClient,
    claim: Option<&str>,
    last_event_seq: impl Fn() -> Option<u64>,
    retry: Retry,
    stop: impl Fn() -> bool,
) -> Result<HelloResponse, HelloFailed> {
    let started = Instant::now();
    let mut backoff = retry.first;
    let mut last_why: String;
    loop {
        if stop() {
            return Err(HelloFailed::Stopped);
        }
        let wait = match client.hello(claim, last_event_seq()) {
            Answer::Ok(r) => return Ok(r),
            Answer::Refused(m) => return Err(HelloFailed::Refused(m)),
            Answer::Ended(m) => return Err(HelloFailed::Ended(m)),
            Answer::Fault(m) => return Err(HelloFailed::Fault(m)),
            Answer::Stale => return Err(HelloFailed::Stale),
            Answer::Rejected { message, .. } => return Err(HelloFailed::Rejected(message)),
            Answer::Retry(after) => {
                last_why = "the daemon was not ready".into();
                after
            }
            Answer::Down(why) => {
                last_why = why;
                let w = backoff;
                backoff = (backoff * 2).min(retry.cap);
                w
            }
        };
        if let Some(bound) = retry.give_up_after {
            if started.elapsed() + wait > bound {
                return Err(HelloFailed::Unreachable(last_why));
            }
        }
        sleep_unless(wait, &stop);
    }
}

/// Sleep `d`, waking early to check `stop` every 100 ms.
pub fn sleep_unless(d: Duration, stop: &impl Fn() -> bool) {
    let until = Instant::now() + d;
    while Instant::now() < until {
        if stop() {
            return;
        }
        std::thread::sleep((until - Instant::now()).min(Duration::from_millis(100)));
    }
}
