//! Reading a process's facts right after spawning it.
//!
//! A process that was just spawned can be missing from `/proc` for a few
//! milliseconds after the spawn returned. Measured on 2026-12-23 in a
//! compute job under the full `it_apps` run: `/proc/<pid>/stat` of a
//! just-spawned frpc gave `NotFound` and was readable 5.3 ms later. That
//! job ran with `ProtectProc=invisible` (the node's per-job users), where
//! `/proc` shows a process only to a reader allowed to inspect it; that
//! check is the likely cause. K5's own daemon unit doesn't set it, so
//! people's servers probably never see the gap, but a read that gives up
//! at once loses the fact for good. So a read straight after a spawn waits
//! a little for it, never long.

use std::time::{Duration, Instant};

/// How often the read is tried again.
pub const EVERY: Duration = Duration::from_millis(5);
/// How long the read is tried at most.
pub const FOR: Duration = Duration::from_millis(500);

/// `read()` until it answers, every [`EVERY`] for at most [`FOR`].
/// Blocks: call it off any lock a status or a stop waits for.
pub fn read<T>(read: impl FnMut() -> Option<T>) -> Option<T> {
    read_within(FOR, EVERY, read)
}

/// [`read`] with its own limit and gap.
pub fn read_within<T>(limit: Duration, every: Duration, mut read: impl FnMut() -> Option<T>) -> Option<T> {
    let t0 = Instant::now();
    loop {
        if let Some(v) = read() {
            return Some(v);
        }
        if t0.elapsed() >= limit {
            return None;
        }
        std::thread::sleep(every);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn a_read_that_fails_twice_then_answers_gets_its_answer() {
        let calls = Cell::new(0);
        let got = read_within(Duration::from_millis(200), Duration::from_millis(1), || {
            calls.set(calls.get() + 1);
            (calls.get() > 2).then_some("st:42")
        });
        assert_eq!(got, Some("st:42"));
        assert_eq!(calls.get(), 3, "two misses, then the answer");
    }

    #[test]
    fn a_read_that_never_answers_gives_up_within_its_limit() {
        let t0 = Instant::now();
        let got: Option<u8> = read_within(Duration::from_millis(30), Duration::from_millis(5), || None);
        assert_eq!(got, None);
        assert!(t0.elapsed() < Duration::from_millis(500), "it gives up: {:?}", t0.elapsed());
    }
}
