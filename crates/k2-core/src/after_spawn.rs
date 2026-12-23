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

/// The one read straight after the spawn, inline: `None` sends the caller
/// to its late path ([`read`] off its locks).
pub fn now<T>(read: impl FnOnce() -> Option<T>) -> Option<T> {
    if missed() {
        return None;
    }
    read()
}

/// `read()` until it answers, every [`EVERY`] for at most [`FOR`].
/// Blocks: call it off any lock a status or a stop waits for.
pub fn read<T>(read: impl FnMut() -> Option<T>) -> Option<T> {
    read_within(FOR, EVERY, read)
}

/// [`read`] with its own limit and gap.
pub fn read_within<T>(limit: Duration, every: Duration, mut read: impl FnMut() -> Option<T>) -> Option<T> {
    let t0 = Instant::now();
    loop {
        if !missed() {
            if let Some(v) = read() {
                return Some(v);
            }
        }
        if t0.elapsed() >= limit {
            return None;
        }
        std::thread::sleep(every);
    }
}

/// Tests: the next `n` reads after a spawn ([`now`] and each try of
/// [`read`]) find nothing, as the gap does. For an integration test
/// (`test-util`) whoever makes them, the daemon's own threads included;
/// in this crate's unit tests only on the test's own thread, so tests that
/// run side by side don't take each other's misses.
#[cfg(all(feature = "test-util", not(test)))]
static MISSES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[cfg(test)]
thread_local! {
    static MISSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Tests: make the next `n` reads after a spawn miss.
#[cfg(all(feature = "test-util", not(test)))]
pub fn miss_next_for_tests(n: usize) {
    MISSES.store(n, std::sync::atomic::Ordering::SeqCst);
}

/// Tests: make the next `n` reads after a spawn on this thread miss.
#[cfg(test)]
pub fn miss_next_for_tests(n: usize) {
    MISSES.with(|m| m.set(n));
}

fn missed() -> bool {
    #[cfg(all(feature = "test-util", not(test)))]
    {
        use std::sync::atomic::Ordering;
        let mut n = MISSES.load(Ordering::SeqCst);
        loop {
            if n == 0 {
                return false;
            }
            match MISSES.compare_exchange_weak(n, n - 1, Ordering::SeqCst, Ordering::SeqCst) {
                Ok(_) => return true,
                Err(now) => n = now,
            }
        }
    }
    #[cfg(test)]
    {
        MISSES.with(|m| {
            let n = m.get();
            m.set(n.saturating_sub(1));
            n > 0
        })
    }
    #[cfg(not(any(test, feature = "test-util")))]
    {
        false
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
    fn a_read_after_two_missed_tries_still_gets_the_answer_and_the_inline_one_misses() {
        miss_next_for_tests(3);
        assert_eq!(now(|| Some(7)), None, "the inline read misses");
        let calls = Cell::new(0);
        let got = read_within(Duration::from_millis(200), Duration::from_millis(1), || {
            calls.set(calls.get() + 1);
            Some(7)
        });
        assert_eq!(got, Some(7));
        assert_eq!(calls.get(), 1, "the two missed tries never reached the reader");
        assert_eq!(now(|| Some(8)), Some(8), "the misses are used up");
    }

    #[test]
    fn a_read_that_never_answers_gives_up_within_its_limit() {
        let t0 = Instant::now();
        let got: Option<u8> = read_within(Duration::from_millis(30), Duration::from_millis(5), || None);
        assert_eq!(got, None);
        assert!(t0.elapsed() < Duration::from_millis(500), "it gives up: {:?}", t0.elapsed());
    }
}
