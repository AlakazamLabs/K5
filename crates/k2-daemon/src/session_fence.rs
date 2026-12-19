//! Whether a session started fenced (VL2-23).
//!
//! The folder fence applies to sessions started after it is on; a running
//! session keeps what it started with. So "the workspace's fence is on"
//! doesn't say the session itself is fenced. This records, per session,
//! what the spawn gave it (`SessionIsolation::fence`), when the spawn
//! decides it.
//!
//! It is kept with the session's passport too (`hook-sessions.json`), so a
//! session adopted after a daemon restart is still known for what it is.
//!
//! Fail closed: a session with no record (one an older daemon started)
//! reads as not started fenced. A K5 Admin Agent's record then reads
//! self-reported.

use std::collections::HashMap;
use std::sync::Mutex;

use k2_core::session::SessionId;

static STARTED_FENCED: Mutex<Option<HashMap<SessionId, bool>>> = Mutex::new(None);

/// Record what the spawn gave session `id`.
pub fn record(id: SessionId, fenced: bool) {
    {
        let mut g = STARTED_FENCED.lock().unwrap_or_else(|p| p.into_inner());
        g.get_or_insert_with(HashMap::new).insert(id, fenced);
    }
    crate::session_token::keep_started_fenced(&id.to_string(), fenced);
}

/// Did session `id` start fenced? `None`: nobody recorded it.
pub fn known(id: &SessionId) -> Option<bool> {
    let here = {
        let g = STARTED_FENCED.lock().unwrap_or_else(|p| p.into_inner());
        g.as_ref().and_then(|m| m.get(id).copied())
    };
    here.or_else(|| crate::session_token::kept_started_fenced(&id.to_string()))
}

/// Did session `id` start fenced? `false` when nothing was recorded.
pub fn started_fenced(id: &SessionId) -> bool {
    known(id).unwrap_or(false)
}

/// Tests: nobody recorded it, in memory or with its passport.
#[cfg(test)]
pub(crate) fn forget_for_tests(id: &SessionId) {
    forget(id);
    crate::session_token::forget_started_fenced_for_tests(&id.to_string());
}

/// The session ended (`v2_session_map::unregister`).
pub fn forget(id: &SessionId) {
    let mut g = STARTED_FENCED.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(m) = g.as_mut() {
        m.remove(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_reads_as_it_was_started_and_unknown_is_unfenced() {
        let _home = crate::test_support::TempHome::new();
        let a = SessionId::new();
        let b = SessionId::new();
        assert!(!started_fenced(&a), "no record: not fenced");
        record(a, true);
        record(b, false);
        assert!(started_fenced(&a));
        assert!(!started_fenced(&b));
        forget(&a);
        assert!(!started_fenced(&a), "gone: not fenced");
    }
}
