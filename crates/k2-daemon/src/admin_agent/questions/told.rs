//! The one message the server sends the admin agent when an agent's terminal needs
//! somebody: who, by its address, and how to read and answer it. Nothing
//! that stands on a screen is in it.

use k2_core::brand::CLI_NAME;

use crate::admin_agent::history::clean;

/// An agent as people and the admin agent name it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Who {
    pub name: String,
    /// What the commands take: `agent-handle`, or `agent-handle/sidecar-handle`.
    pub address: String,
}

pub(crate) fn who(workspace: &str, session: &str) -> Who {
    let address = crate::cell_identity::sidecar_thread_addr(workspace, session).unwrap_or_else(|| crate::caller_who::ws_handle(workspace));
    Who { name: clean(&crate::admin_agent::name_of(workspace)), address }
}

/// The one message about the agents that need somebody now.
pub(crate) fn message(who: &[Who]) -> String {
    let mut out = "[Admin Agent] ".to_string();
    out.push_str(if who.len() == 1 { "An agent needs you: its terminal waits on a question.\n" } else { "Agents need you: their terminals wait on a question.\n" });
    for w in who {
        out.push_str(&format!("- {} needs you ({}). Read it: `{CLI_NAME} terminal read {}`\n", w.address, w.name, w.address));
    }
    out.push_str(&format!("Answer in it as its person would: `{CLI_NAME} terminal write <address> \"…\" --why \"…\"` (keys: `--keys 1`, `--keys down,enter`). Then read it again, until the agent works on."));
    out
}

/// Send `text` to admin agent `admin`'s chat as the server's own line, off the
/// caller's thread, waking it when it sleeps. `then`: did it reach the chat?
/// One that waits behind a question of the admin agent's own did not.
#[cfg(not(test))]
pub(crate) fn send(admin: &str, text: String, then: Box<dyn FnOnce(bool) + Send>) {
    // Shared, so that a thread that never starts still says no.
    let then = std::sync::Arc::new(parking_lot::Mutex::new(Some(then)));
    let (ws, later) = (admin.to_string(), then.clone());
    let spawned = crate::rt::spawn("admin-agent-tell", move || {
        let r = crate::workspace_msg::deliver_live_with_via(&ws, &text, "k2", "", true, crate::workspace_msg::DEFAULT_WAKE_TIMEOUT, "thread");
        let reached = r.success && !r.held();
        if !reached {
            k2_core::log_debug!("[admin-agent] {ws} wasn't told that an agent needs it: {:?} {:?}", r.reason, r.state);
        }
        if let Some(then) = later.lock().take() {
            then(reached);
        }
    });
    if let Err(e) = spawned {
        k2_core::log_debug!("[admin-agent] {admin} can't be told that an agent needs it: {e}");
        if let Some(then) = then.lock().take() {
            then(false);
        }
    }
}

/// Tests: what was sent, and to whom.
#[cfg(test)]
pub(crate) static SENT: parking_lot::Mutex<Vec<(String, String)>> = parking_lot::Mutex::new(Vec::new());

/// Tests: whether the next messages reach the admin agent.
#[cfg(test)]
pub(crate) static REACHES: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

#[cfg(test)]
pub(crate) fn send(admin: &str, text: String, then: Box<dyn FnOnce(bool) + Send>) {
    SENT.lock().push((admin.to_string(), text));
    then(REACHES.load(std::sync::atomic::Ordering::SeqCst));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_message_names_each_address_and_how_to_read_and_answer() {
        let one = message(&[Who { name: "Bee".into(), address: "bee".into() }]);
        assert!(one.contains("- bee needs you (Bee).") && one.contains(&format!("`{CLI_NAME} terminal read bee`")), "{one}");
        assert!(one.contains(&format!("`{CLI_NAME} terminal write <address>")), "{one}");
        let two = message(&[Who { name: "Bee".into(), address: "bee/1".into() }, Who { name: "Bee".into(), address: "bee/2".into() }]);
        assert!(two.starts_with("[Admin Agent] Agents need you"), "{two}");
        assert!(two.contains(&format!("`{CLI_NAME} terminal read bee/1`")) && two.contains(&format!("`{CLI_NAME} terminal read bee/2`")), "{two}");
    }
}
