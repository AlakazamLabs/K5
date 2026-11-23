//! Ids the driver mints: turns, items the vendor gave no id, and requests.
//! Unique within a session even across a reopen of the same vendor session
//! (a stopped turn resumes in a new process): each driver run gets its own
//! prefix from the clock and a process-wide count.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static RUNS: AtomicU64 = AtomicU64::new(0);

#[derive(Debug)]
pub(crate) struct Ids {
    prefix: String,
    turns: u64,
    requests: u64,
}

impl Ids {
    pub(crate) fn new() -> Ids {
        let ms = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
        let run = RUNS.fetch_add(1, Ordering::Relaxed);
        Ids { prefix: format!("k{ms:x}{run:x}"), turns: 0, requests: 0 }
    }

    pub(crate) fn turn(&mut self) -> String {
        self.turns += 1;
        format!("{}-t{}", self.prefix, self.turns)
    }

    pub(crate) fn request(&mut self) -> String {
        self.requests += 1;
        format!("{}-r{}", self.prefix, self.requests)
    }

    /// The prefix for items that arrive with no turn in flight.
    pub(crate) fn session_scope(&self) -> String {
        format!("{}-s", self.prefix)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_runs_never_mint_the_same_turn_id() {
        let (mut a, mut b) = (Ids::new(), Ids::new());
        assert_ne!(a.turn(), b.turn());
    }
}
