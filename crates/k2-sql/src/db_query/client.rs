//! Whoever waits for a `k2 db query`: whether they are still there, and what
//! the run tells the door beside its answer.
//!
//! The door ([`with`]) runs the handler on a blocking thread and watches the
//! connection meanwhile. When it closes, the door sets [`Client::leave`]: the
//! run asks the server to stop, and saves nothing.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

#[derive(Debug, Default, Clone)]
pub struct Client {
    gone: Arc<AtomicBool>,
    saved: Arc<AtomicBool>,
    maybe: Arc<AtomicBool>,
}

impl Client {
    /// It went away.
    pub fn leave(&self) {
        self.gone.store(true, Ordering::SeqCst);
    }

    /// Its SQL ran with `--write` and was saved: the only run that is a
    /// change of the agent's.
    pub fn saved(&self) -> bool {
        self.saved.load(Ordering::SeqCst)
    }

    /// Its SQL ran with `--write` and may be saved or not: the session ended,
    /// or the time ran out, while it was being saved. A change of the
    /// agent's too, said as one nobody knows the end of.
    pub fn maybe_saved(&self) -> bool {
        self.maybe.load(Ordering::SeqCst)
    }
}

thread_local! {
    static CLIENT: RefCell<Option<Client>> = const { RefCell::new(None) };
}

/// Run `f` for this client, on this thread.
pub fn with<T>(client: &Client, f: impl FnOnce() -> T) -> T {
    struct Back(Option<Client>);
    impl Drop for Back {
        fn drop(&mut self) {
            CLIENT.with(|c| *c.borrow_mut() = self.0.take());
        }
    }
    let _back = Back(CLIENT.with(|c| c.borrow_mut().replace(client.clone())));
    f()
}

/// Set once this thread's client went away; never without a [`with`].
pub fn gone() -> Arc<AtomicBool> {
    CLIENT.with(|c| c.borrow().as_ref().map(|c| c.gone.clone())).unwrap_or_default()
}

/// This run changed something, and it is saved.
pub fn note_saved() {
    CLIENT.with(|c| {
        if let Some(c) = c.borrow().as_ref() {
            c.saved.store(true, Ordering::SeqCst);
        }
    });
}

/// This run's change may be saved or not.
pub fn note_maybe_saved() {
    CLIENT.with(|c| {
        if let Some(c) = c.borrow().as_ref() {
            c.maybe.store(true, Ordering::SeqCst);
        }
    });
}
