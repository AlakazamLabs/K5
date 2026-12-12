//! The agent pane's link to the daemon (§3.3, §6, §9; S1). The stores are
//! in k2-core (`k2_core::pane`); this is the daemon side.
//!
//! - [`routes`]: `POST /pane/hello`, `POST /pane/events`,
//!   `GET /pane/commands` (an async long poll) and `POST /pane/ack`, on
//!   the session socket only. `cell_server::handle_conn` branches `/pane/*`
//!   off **before** the hook-token checks (`require_hook`,
//!   `cell_verb_authorized`), the permission gate and `note_cell`, so the
//!   link header never reaches them, and never through
//!   `dispatch_cell_verb` (its `spawn_blocking` would hold a thread for
//!   each 20 s poll). On TCP there is no `/pane/*` at all.
//! - [`auth`]: who may call. The peer must be the session's direct PTY
//!   child, by pid **and** start time ([`auth::peer_is_pane`], the one
//!   function that decides). Hello redeems the claim and binds the pane's
//!   secret; every later request presents the secret in `X-K2-Pane-Link`.
//!   The session's hook token is refused on every `/pane/*` route.
//! - [`sink`]: the dispatch point. Each consumer (deliveries, activity,
//!   reaper, usage) registers a [`sink::PaneEventSink`] in
//!   [`sink::register_all`].
//! - [`death`]: a live pane with no poll for `PANE_DEAD_AFTER_SECS` while
//!   its PTY child lives is **stalled**, not dead; a session is dead only
//!   when its PTY child exits or it is ended on purpose ([`end_session`]).
//!   After a daemon start the clock waits for the pane's first poll or 5
//!   minutes. A raw session has no poll clock. A new pane run spawned while
//!   the current one lives **takes over** only once its agent is ready.
//!
//! **No event or command body is logged or put on the events bus.** Log
//! lines carry session ids, sequence numbers, kinds, counts and sizes.

pub mod auth;
pub mod death;
pub mod dismiss;
pub mod door_env;
pub mod pane_items;
#[cfg(unix)]
pub mod routes;
pub mod sink;
pub mod stuck;

pub use door_env::{door_launch_env, DoorEnv};
pub use death::{after_ready, end_session, is_pane_session, register_at_boot, AfterReady, EndFailed, on_pty_exit, report_spawn_failed};

/// The crate bridge (§3.4; S8b): what k2-core's spawn choke point needs
/// from the link, which it can't call itself.
#[derive(Debug, Clone, Copy, Default)]
pub struct Bridge;

impl k2_core::pane::bridge::PaneBridge for Bridge {
    fn link_available(&self) -> bool {
        available()
    }

    fn report_spawn_failed(&self, session_id: &str) -> bool {
        report_spawn_failed(session_id)
    }

    fn cancel_takeover(&self, session_id: &str, claim: &k2_core::pane::sessions::Claim) -> bool {
        death::cancel_takeover_if(session_id, k2_core::pane::sessions::CancelIf::Claim(claim), "its spawn failed")
    }
}

/// Install [`Bridge`] for the choke point (daemon boot, before any spawn).
pub fn install_bridge() {
    k2_core::pane::bridge::install(std::sync::Arc::new(Bridge));
}

/// Can a pane link on this box at all? The link rides the session socket,
/// which exists only on macOS and Linux with scoped hooks on (the default;
/// `K2_HOOK_SCOPED=0` turns it off). The launch plan asks this before
/// it starts a pane that could never say hello.
pub fn available() -> bool {
    cfg!(unix) && crate::session_token::scoped_hooks_enabled()
}

#[cfg(all(test, unix))]
mod tests;

/// The daemon's boot, before any spawn (daemon_main): the pane the build
/// embedded is registered (S2b-2: Linux, the standalone macOS daemon;
/// k2-core places it), and the crate bridge installed (S8b: the spawn choke
/// point in k2-core asks it whether the link is up and reports a pane that
/// didn't start; nothing installed would fail closed).
pub fn at_boot_before_spawns() {
    crate::pane_embed::register_embedded();
    install_bridge();
}

/// The boot sweep beside the stale heartbeat leases (S4b): an
/// occurrence marker whose lease is gone (a heartbeat deleted or archived, a
/// release that kept it) goes; a digest's notices stay pending for the next
/// fire.
pub fn sweep_orphan_occurrences(conn: &rusqlite::Connection) {
    match k2_core::db::schema::AgentHeartbeat::sweep_orphan_occurrences(conn) {
        Ok(0) => {}
        Ok(n) => k2_core::log_debug!("[daemon] swept {n} heartbeat occurrence marker(s) whose lease is gone"),
        Err(e) => k2_core::log_debug!("[daemon] WARN: sweep_orphan_occurrences: {e}"),
    }
}
