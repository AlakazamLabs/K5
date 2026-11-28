//! The agent pane's stores (§3.3, §6, §9; S1, migration 0340). The routes
//! that use them are in k2-daemon (`pane_link`); they live here because the
//! spawn choke point, in this crate, mints the claim and records the PTY
//! child.
//!
//! - [`sessions`]: one row per pane session (`pane_sessions`): the claim and
//!   secret hashes, the PTY child's pid and start time, the LaunchSpec, the
//!   state (`starting`, `live`, `raw`, `dead`) and what the link has
//!   handled (the reaper's stored state).
//! - [`commands`]: the durable command queue (`pane_commands`) behind
//!   `GET /pane/commands`; [`commands::enqueue`] wakes the long poll, and
//!   [`commands::settle_in`] is the one writer of a delivery's state (S4a).
//! - [`origin`]: where a delivery came from, carried in its id, so a late
//!   failure reaches the place its sender looks (S4a).
//! - [`notify`]: the per-session wake-up the long poll waits on.
//! - [`binary`]: where the pane binary is (S2a): its name, the debug-only
//!   test path, the placement root and the stub-build check.
//! - [`toggle`]: "Use the agent pane" (S8a): the providers, the server
//!   setting's switch, the workspace override, and [`decide`], the one
//!   place a launch's answer is computed.
//! - [`launch`]: the rewrite's pure half (S8b): a launch's facts, its
//!   profile, the gates and the box in; typed keys with a named reason, or
//!   the bare pane line and its LaunchSpec out. The spawn choke point
//!   (`DaemonPtySession::spawn`) calls it.
//! - [`bridge`]: what the choke point needs from the daemon's link (is it
//!   up, report a failed spawn), installed at boot; nothing installed
//!   fails closed.
//! - [`announce`]: the upgrade audit: one audit line per stored `on` that
//!   takes effect when a provider becomes supported.
//!
//! **Nothing here logs a claim, a secret, a hash or a command body.** Log
//! lines carry session ids, sequence numbers, kinds and sizes.

pub mod announce;
pub mod binary;
pub mod bridge;
pub mod commands;
pub mod launch;
pub mod launch_env;
pub mod notify;
pub mod origin;
pub mod sessions;
pub mod settings;
pub mod toggle;
pub mod write_back;

pub use binary::{binary_path, is_test_build, PANE_BINARY_NAME};
pub use toggle::decide;

#[cfg(test)]
mod settle_tests;
#[cfg(test)]
mod v_cases_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod write_back_tests;

/// Wall-clock now, in Unix milliseconds.
pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// Lower-case hex of `bytes`.
pub(crate) fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}
