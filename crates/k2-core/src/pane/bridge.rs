//! The crate bridge (§3.4; S8b): what the spawn choke point, in this crate,
//! needs from the daemon's side of the pane link (`k2_daemon::pane_link`),
//! which this crate can't call.
//!
//! The daemon installs one [`PaneBridge`] at boot (beside
//! `pane_link::register_at_boot`), as it hands over the embedded pane
//! (`binary::set_embedded`). **Nothing
//! installed fails closed:** [`installed`] then answers with [`NoBridge`],
//! whose link is never available, so every launch keeps typed keys
//! (`link_unavailable`) and nothing is minted.

use std::sync::{Arc, RwLock};

/// The daemon's half of the pane link, as the choke point sees it.
pub trait PaneBridge: Send + Sync {
    /// Can a pane link on this box at all (`pane_link::available()`: Unix,
    /// with the session socket on)? False: a pane could never say hello.
    fn link_available(&self) -> bool;

    /// A pane whose claim was minted didn't start (`pane_link::
    /// report_spawn_failed`): end the session `spawn_failed` and tell the
    /// sinks. Returns whether a session was ended.
    fn report_spawn_failed(&self, session_id: &str) -> bool;

    /// A takeover's spawn didn't start: cancel that takeover
    /// (only while `claim` is still the pending one), never the session:
    /// the current run goes on. The daemon's link also tells the sinks
    /// (`pane_link::death::cancel_takeover_if`). Returns whether it was
    /// cancelled.
    fn cancel_takeover(&self, session_id: &str, claim: &super::sessions::Claim) -> bool {
        super::sessions::cancel_takeover_of(session_id, claim).is_ok_and(|c| c.cancelled)
    }
}

/// The default: no link, and a failed spawn only marks the row (no sink
/// exists without the daemon).
#[derive(Debug, Clone, Copy, Default)]
pub struct NoBridge;

impl PaneBridge for NoBridge {
    fn link_available(&self) -> bool {
        false
    }

    fn report_spawn_failed(&self, session_id: &str) -> bool {
        super::sessions::mark_spawn_failed(session_id).unwrap_or(false)
    }
}

static BRIDGE: RwLock<Option<Arc<dyn PaneBridge>>> = RwLock::new(None);

/// Install the daemon's bridge (once at boot; a later call replaces it).
pub fn install(bridge: Arc<dyn PaneBridge>) {
    *BRIDGE.write().unwrap_or_else(|e| e.into_inner()) = Some(bridge);
}

/// Remove the installed bridge: test builds only.
#[cfg(any(test, feature = "test-util"))]
pub fn uninstall_for_tests() {
    *BRIDGE.write().unwrap_or_else(|e| e.into_inner()) = None;
}

/// The installed bridge, else [`NoBridge`].
pub fn installed() -> Arc<dyn PaneBridge> {
    match BRIDGE.read().unwrap_or_else(|e| e.into_inner()).as_ref() {
        Some(b) => Arc::clone(b),
        None => Arc::new(NoBridge),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Up;
    impl PaneBridge for Up {
        fn link_available(&self) -> bool {
            true
        }
        fn report_spawn_failed(&self, _: &str) -> bool {
            true
        }
    }

    /// Nothing installed: no link, so no launch can become a pane launch.
    #[test]
    fn with_nothing_installed_the_link_is_never_available() {
        let _env = crate::test_env::lock();
        uninstall_for_tests();
        assert!(!installed().link_available());
        assert!(!NoBridge.link_available());
        install(Arc::new(Up));
        assert!(installed().link_available());
        uninstall_for_tests();
        assert!(!installed().link_available());
    }
}
