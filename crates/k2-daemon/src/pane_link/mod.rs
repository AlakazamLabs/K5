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
pub mod pane_items;
#[cfg(unix)]
pub mod routes;
pub mod sink;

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

/// A door's word on an agent launch's environment (S8b), set on its
/// [`k2_core::pane::launch::PaneLaunch`] just before the spawn: the names
/// of `before` (the launch's own env, as the door got it: a preset's, a
/// role file's, a person's) that `after` (the env it hands the spawn) still
/// holds unchanged, and whether that environment holds a secret. A secret
/// is a name the vault delivered (`vault_delivered`), or a launch name or
/// value the vault's own checks flag: the doctor's name rule
/// ([`crate::vault_routes::doctor_flags_name`]) or a known provider's key
/// by its prefix ([`k2_vault::inject::detect`]). Such a launch keeps typed
/// keys (`vault_env`). No value leaves here.
pub fn door_launch_env(
    before: &std::collections::HashMap<String, String>,
    after: &std::collections::HashMap<String, String>,
    vault_delivered: &[String],
) -> (Vec<String>, bool) {
    let names = k2_core::pane::launch::launch_env_names(before, after);
    let flagged = |k: &String| {
        let v = after.get(k).map(|v| v.trim()).unwrap_or_default();
        !v.is_empty()
            && !k2_vault::refs::VaultRef::is_ref(v)
            && (crate::vault_routes::doctor_flags_name(k) || k2_vault::inject::detect(v.as_bytes()).is_some())
    };
    let secret = !vault_delivered.is_empty() || names.iter().any(flagged);
    (names, secret)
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
