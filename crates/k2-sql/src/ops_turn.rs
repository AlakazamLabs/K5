//! The server-wide turn: whatever makes, changes or drops a database or a
//! workspace's own login takes it, looks, and then acts. Held until what was
//! made is on record, never while a dump is restored.
//!
//! Whoever has the turn never waits for a database's lock
//! (`switch::DbBusy::hold` answers at once then), so a change that holds a
//! database may wait for the turn and the two never block each other.

use std::cell::Cell;
use std::sync::{Mutex, MutexGuard};

static TURN: Mutex<()> = Mutex::new(());

thread_local! {
    static HELD: Cell<bool> = const { Cell::new(false) };
}

/// The turn, until this is dropped. A thread that has it already goes on
/// with that one, so a restore may hold it and create a database.
pub(crate) struct Turn(Option<MutexGuard<'static, ()>>);

/// Has this thread the turn?
pub(crate) fn held() -> bool {
    HELD.get()
}

pub(crate) fn take() -> Turn {
    if HELD.get() {
        return Turn(None);
    }
    let guard = TURN.lock().unwrap_or_else(|p| p.into_inner());
    HELD.set(true);
    Turn(Some(guard))
}

impl Drop for Turn {
    fn drop(&mut self) {
        if self.0.is_some() {
            HELD.set(false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::take;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn one_thread_at_a_time_and_again_on_the_same_one() {
        let outer = take();
        drop(take());
        let got = AtomicBool::new(false);
        std::thread::scope(|s| {
            s.spawn(|| {
                let _turn = take();
                got.store(true, Ordering::SeqCst);
            });
            // The inner one's end didn't give the turn away.
            std::thread::sleep(std::time::Duration::from_millis(100));
            assert!(!got.load(Ordering::SeqCst), "the other thread waits");
            drop(outer);
        });
        assert!(got.load(Ordering::SeqCst), "and then has its turn");
    }
}
