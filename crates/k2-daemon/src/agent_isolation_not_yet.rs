//! A daemon that took over and isn't known as the main one yet.
//!
//! The root helper places agent sessions for the unit's main process only.
//! After a hand-off systemd names the new daemon within moments, and
//! `agent_isolation::wait_until_main_process` waits for that. If it doesn't,
//! who places a new session isn't known. Then none is started
//! (`k2_core::agent_cgroup::not_yet`: every start is refused with one line)
//! until the helper answers. This module keeps asking.
//!
//! - **Yes:** the placement is registered and everything a start does after
//!   it follows; only then the door opens. Nothing was started meanwhile, so
//!   nothing has to be moved.
//! - **A real no** (systemd names this daemon, the helper still refuses): as
//!   at any start with that answer, at once.
//! - **[`LIMIT`] is over** (the old daemon is gone by then): where the helper
//!   has placed agents here before, the door stays shut; a restart helps, and
//!   the log and the line say so. Elsewhere as at a start without an answer.
//!
//! Never entered by a plain start, with the emergency switch off, or where
//! the helper would place nothing anyway ([`would_place`]).

use std::time::Duration;

use k2_core::{agent_cgroup, log_debug};

/// The old daemon drains for ten minutes at most; a little more.
const LIMIT: Duration = Duration::from_secs(630);
const EVERY: Duration = Duration::from_secs(5);
/// After the limit it goes on asking, seldom.
const EVERY_LATER: Duration = Duration::from_secs(60);

/// How the asking ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    Yes,
    RealNo,
    /// The limit passed where nothing was ever placed.
    AsWithoutAnswer,
}

/// What it asks and does, so that tests need no root and no clock.
trait Ops {
    fn ask(&self) -> Result<(), String>;
    fn is_main(&self) -> bool;
    fn database_open(&self) -> bool;
    fn placed_before(&self) -> bool;
    /// The placement and all that follows it at a start.
    fn settle(&self);
    fn open(&self);
    fn say(&self, line: &str);
    fn wait(&self, d: Duration);
    fn since(&self) -> Duration;
}

/// Hold back every agent start, and keep asking. False where there is
/// nothing to wait for: the caller goes on as at any start.
pub fn hold() -> bool {
    if !holds(crate::handoff::under_systemd(), &crate::handoff::is_main_process, &would_place) {
        return false;
    }
    let unit = crate::root_helper::own_unit().1;
    log_debug!("ERROR [agents] no agent is started until the root helper answers this daemon; it keeps asking (a restart helps too: sudo systemctl restart {unit})");
    agent_cgroup::set_not_yet(Some(agent_cgroup::NotYet {
        since: chrono::Utc::now().timestamp(),
        why: format!("{unit} doesn't name this daemon as its main process yet, so the root helper doesn't place agents for it"),
        unit,
    }));
    let asking = std::thread::Builder::new().name("agents-not-yet".into()).spawn(|| {
        let end = ask_on(&Live(std::time::Instant::now()));
        log_debug!("[agents] agents start again: {end:?}");
    });
    if let Err(e) = asking {
        log_debug!("ERROR [agents] nobody asks the root helper any more: {e}; only a restart helps");
    }
    true
}

/// Only where a yes can still come: a daemon no systemd unit runs never gets
/// to be a unit's main process, and would wait for good.
fn holds(under_systemd: bool, is_main: &dyn Fn() -> bool, would_place: &dyn Fn() -> bool) -> bool {
    under_systemd && !is_main() && would_place()
}

fn ask_on(ops: &dyn Ops) -> End {
    let mut late = false;
    loop {
        ops.wait(if late { EVERY_LATER } else { EVERY });
        let end = match ops.ask() {
            Err(e) if e.contains("caller_not_daemon") => {
                if ops.is_main() {
                    // Asked in this order, a yes in between isn't lost.
                    if ops.ask().is_ok() { End::Yes } else { End::RealNo }
                } else if ops.since() < LIMIT || late {
                    continue;
                } else if ops.placed_before() {
                    late = true;
                    ops.say("ERROR [agents] still no answer from the root helper: agents stay held back, because it has placed them here before. Restart the server's daemon.");
                    continue;
                } else {
                    End::AsWithoutAnswer
                }
            }
            // A yes, or a refusal with another reason: an answer.
            _ => End::Yes,
        };
        // An agent's fence is read from the database: a long migration first.
        while !ops.database_open() {
            ops.wait(EVERY);
        }
        ops.settle();
        ops.open();
        return end;
    }
}

/// Would the root helper place sessions here at a plain start? Record mode
/// waits for the answer like the others, but never stays shut
/// ([`stays_shut`]): it refuses nothing.
fn would_place() -> bool {
    scopes_on() || crate::agent_walls_record::may_record_here() || agent_cgroup::availability().is_ok()
}

/// Without any answer, once [`LIMIT`] is over: has the helper placed agents
/// here, so that none may start without it? Not for a server that records.
/// Before `K2_AGENT_WALLS_RECORD` is on by default, settle this: `records` is
/// then true on every server whose owner hasn't chosen, so one whose helper
/// had placed agents in the leaf would open here without an answer.
fn stays_shut(scopes_on: bool, records: bool, folders: &dyn Fn() -> bool) -> bool {
    scopes_on || !records && folders()
}

fn scopes_on() -> bool {
    k2_core::agent_scope::owner_choice() == k2_core::agent_scope::OwnerChoice::On
}

/// Root-owned agent folders in the leaf: the helper has placed sessions here.
#[cfg(unix)]
fn root_folders(leaf: &std::path::Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    std::fs::read_dir(leaf)
        .into_iter()
        .flatten()
        .flatten()
        .any(|e| e.file_name().to_string_lossy().starts_with("a-") && std::fs::symlink_metadata(e.path()).is_ok_and(|m| m.is_dir() && m.uid() == 0))
}

#[cfg(not(unix))]
fn root_folders(_leaf: &std::path::Path) -> bool {
    false
}

struct Live(std::time::Instant);

impl Ops for Live {
    fn ask(&self) -> Result<(), String> {
        crate::root_helper::call(&["agents".to_string(), "check".to_string()], None).map(|_| ())
    }
    fn is_main(&self) -> bool {
        crate::handoff::is_main_process()
    }
    fn database_open(&self) -> bool {
        k2_core::db::try_shared().is_some() && crate::boot_status::is_ready()
    }
    fn placed_before(&self) -> bool {
        let folders = || agent_cgroup::availability().is_ok_and(|a| root_folders(&std::path::Path::new(agent_cgroup::CGROUP_FS).join(a.agents_rel.trim_start_matches('/'))));
        stays_shut(scopes_on(), crate::agent_walls_record::may_record_here(), &folders)
    }
    fn settle(&self) {
        crate::agent_isolation::register_root_placement();
        crate::agent_isolation::adopt_after_db();
        crate::agent_isolation::sweep_terminal_scopes_at_boot();
        crate::agent_isolation_kernel::boot();
        // Applied, not only refreshed: a table that is still right would
        // leave /boot-status at "waiting".
        crate::agent_isolation_nft::apply_now("agents start after a hand-off");
    }
    fn open(&self) {
        crate::vault::after_hand_off::give_it_a_moment();
        agent_cgroup::set_not_yet(None);
    }
    fn say(&self, line: &str) {
        log_debug!("{line}");
    }
    fn wait(&self, d: Duration) {
        std::thread::sleep(d);
    }
    fn since(&self) -> Duration {
        self.0.elapsed()
    }
}

#[cfg(test)]
#[path = "agent_isolation_not_yet_tests.rs"]
mod tests;
