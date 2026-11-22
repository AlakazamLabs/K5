//! SIGTERM, SIGHUP and SIGINT to the pane: the handler only records the
//! signal (all it may safely do); the app's loop sees it within 100 ms and
//! takes the one orderly exit, which ends the vendor CLI and its process
//! group and restores the terminal.
//!
//! A hard kill (SIGKILL) runs no code at all: then the vendor CLI is left
//! to notice its input closing, which every protocol-mode CLI does.

use std::sync::atomic::{AtomicI32, Ordering};

static PENDING: AtomicI32 = AtomicI32::new(0);

extern "C" fn record(sig: libc::c_int) {
    PENDING.store(sig, Ordering::SeqCst);
}

/// Install the handlers (once, at start-up).
pub fn install() {
    for sig in [libc::SIGTERM, libc::SIGHUP, libc::SIGINT] {
        // SAFETY: a plain sigaction with a handler that only stores to an
        // atomic, which is async-signal-safe.
        unsafe {
            let mut sa: libc::sigaction = std::mem::zeroed();
            sa.sa_sigaction = record as extern "C" fn(libc::c_int) as usize;
            sa.sa_flags = libc::SA_RESTART;
            libc::sigemptyset(&mut sa.sa_mask);
            libc::sigaction(sig, &sa, std::ptr::null_mut());
        }
    }
}

/// Whether a signal is waiting (without taking it).
pub fn pending() -> bool {
    PENDING.load(Ordering::SeqCst) != 0
}

/// The signal received since the last look, if any.
pub fn take() -> Option<i32> {
    match PENDING.swap(0, Ordering::SeqCst) {
        0 => None,
        s => Some(s),
    }
}
