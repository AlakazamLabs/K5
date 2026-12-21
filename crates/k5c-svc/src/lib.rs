//! `k5c-svc`: the compute service on one host. An agent with a token
//! asks for a size and a command over HTTP; the service runs it in a fresh
//! microVM and streams the output back.
//!
//! It takes the place k2-node's own process has on an ordinary machine: it
//! runs as the node user and talks to root's executor socket. **Root stays
//! the only judge**: every VM needs a one-use grant this service signs
//! ([`grant`]), and root checks the grant, the image and the limits itself.
//! Nothing here runs as root.
//!
//! - [`config`]: the settings and the two key files.
//! - [`store`]: accounts, tokens, runs and the usage ledger (SQLite).
//! - [`grant`]: the grant signer.
//! - [`sched`]: what may start now (memory, CPU, fair between accounts).
//! - [`service`]: admission, each run from start to release, recovery.
//! - [`vmend`]: whose end a VM's end was, from root's word.
//! - [`runlog`]: a run's output on disk; [`logdisk`]: what all of them may
//!   hold there.
//! - [`kill`]: the service-wide kill switch.
//! - [`http`]: the API; [`admin`]: the commands on the box.
//!
//! A run's env is held in memory only. It is never written to the database,
//! a file or a log, so a restart ends every open run.
#![cfg(unix)]

pub mod admin;
pub mod config;
pub mod grant;
pub mod http;
pub mod kill;
pub mod logdisk;
pub mod runlog;
pub mod sched;
pub mod service;
pub mod store;
pub mod vmend;

/// One line to stderr (journald keeps it). Never a token, an env value, a
/// command or source bytes; control characters are dropped.
pub fn log(msg: &str) {
    eprintln!("[k5c-svc {}] {}", k2_node::util::now(), k2_node::node::vmexec::clean(msg, 1000));
}
