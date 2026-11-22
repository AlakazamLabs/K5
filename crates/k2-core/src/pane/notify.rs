//! The per-session wake-up the commands long poll waits on.
//!
//! The poll takes [`waiter`], enables a `notified()` future **before** it
//! reads the queue, then waits on it; [`wake`] (from
//! [`super::commands::enqueue`], or the daemon when a session dies) wakes
//! every enabled waiter, so a command queued between the read and the wait
//! is never missed. In memory only: after a daemon restart the pane polls
//! again and reads the durable queue.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use tokio::sync::Notify;

fn map() -> &'static Mutex<HashMap<String, Arc<Notify>>> {
    static MAP: OnceLock<Mutex<HashMap<String, Arc<Notify>>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The session's notifier (made on first use).
pub fn waiter(session_id: &str) -> Arc<Notify> {
    let mut g = map().lock().unwrap_or_else(|e| e.into_inner());
    g.entry(session_id.to_owned()).or_insert_with(|| Arc::new(Notify::new())).clone()
}

/// Wake every poll waiting on the session. A no-op when nobody waits.
pub fn wake(session_id: &str) {
    let n = map().lock().unwrap_or_else(|e| e.into_inner()).get(session_id).cloned();
    if let Some(n) = n {
        n.notify_waiters();
    }
}

/// Wake the session's polls one last time and drop its notifier (the
/// session died).
pub fn forget(session_id: &str) {
    let n = map().lock().unwrap_or_else(|e| e.into_inner()).remove(session_id);
    if let Some(n) = n {
        n.notify_waiters();
    }
}
