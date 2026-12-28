//! Calls for help: a message between the admin agent and an agent it looks
//! after, without a connection of theirs.
//!
//! An agent that sees another one in trouble tells the admin agent, and hears
//! from it what it was. That is all this opens:
//!
//! - messages, both ways, on this server; a command in front of one
//!   (`/clear`) needs a connection as before, and nothing else a connection
//!   gives comes with it;
//! - only while its second switch is on, asked again right before the text is
//!   typed: a message that waits doesn't go in once it is off;
//! - the admin agent's main chat, never its sidecars; of the others the main
//!   chat and the sidecars, as they are read and typed into;
//! - only the agents it looks after ([`super::may_be_answered_by`]).
//!
//! What it says is information to the admin agent, as every agent's message
//! is. One agent sends at most [`CALLS`] in [`WITHIN`].

use std::collections::HashMap;
use std::time::{Duration, Instant};

use k2_core::admin_agent as core;
use parking_lot::Mutex;

use crate::admin_agent::Refusal;
use crate::cli_response::CliResponse;
use crate::workspace_msg::MsgTarget;

/// Messages one agent may send the admin agent this way.
pub(crate) const CALLS: usize = 6;
pub(crate) const WITHIN: Duration = Duration::from_secs(10 * 60);

/// Is the way open between agents `a` and `b`?
pub(crate) fn open(a: &str, b: &str) -> bool {
    let (a, b) = (a.trim(), b.trim());
    core::questions::ready() && (core::answers_questions(a) && super::may_be_answered_by(a, b) || core::answers_questions(b) && super::may_be_answered_by(b, a))
}

static LATELY: Mutex<Option<HashMap<String, Vec<Instant>>>> = Mutex::new(None);

/// May agent `from` send this message to `to`, its target `address`, although
/// they aren't connected? `None`: this way isn't theirs.
pub(crate) fn may_send(from: &str, to: &str, address: &str, command: &str) -> Option<Result<(), CliResponse>> {
    if !command.trim().is_empty() || !open(from, to) {
        return None;
    }
    if core::answers_questions(from) {
        return Some(Ok(()));
    }
    // Its main chat has its name; anything else there is its own affair.
    if !matches!(crate::workspace_msg::resolve_msg_target(address), Some(MsgTarget::WorkspaceCanonical { .. })) {
        return None;
    }
    let mut lately = LATELY.lock();
    let lately = lately.get_or_insert_with(HashMap::new);
    lately.retain(|_, at| {
        at.retain(|t| t.elapsed() < WITHIN);
        !at.is_empty()
    });
    let mine = lately.entry(from.trim().to_string()).or_default();
    if mine.len() >= CALLS {
        let hint = format!("you sent the Admin Agent {CALLS} messages in the last {} minutes: it has them, so wait for its answer", WITHIN.as_secs() / 60);
        return Some(Err(Refusal::new(429, "calls_limit", hint).response()));
    }
    mine.push(Instant::now());
    Some(Ok(()))
}

/// Tests: nobody called lately.
#[cfg(test)]
pub(crate) fn forget_for_tests() {
    *LATELY.lock() = None;
}
