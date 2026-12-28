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
    /// What it asks for, if only a person gives it.
    pub persons: Option<&'static str>,
    /// The admin agent was told of this question before.
    pub again: bool,
}

pub(crate) fn who(workspace: &str, session: &str) -> Who {
    let address = crate::cell_identity::sidecar_thread_addr(workspace, session).unwrap_or_else(|| crate::caller_who::ws_handle(workspace));
    Who { name: clean(&crate::admin_agent::name_of(workspace)), address, persons: None, again: false }
}

/// The one message about the agents that need somebody now.
pub(crate) fn message(who: &[Who]) -> String {
    let mut out = "[Admin Agent] ".to_string();
    out.push_str(if who.len() == 1 { "An agent needs you: its terminal waits on a question.\n" } else { "Agents need you: their terminals wait on a question.\n" });
    for w in who {
        let still = if w.again { "still needs you" } else { "needs you" };
        let theirs = w.persons.map(|p| format!(" It asks for {p}: this one is your person's. Tell them, and don't answer it.")).unwrap_or_default();
        out.push_str(&format!("- {} {still} ({}). Read it: `{CLI_NAME} terminal read {}`{theirs}\n", w.address, w.name, w.address));
    }
    if who.iter().any(|w| w.persons.is_none()) {
        out.push_str(&format!("Answer in it as its person would: `{CLI_NAME} terminal write <address> \"…\" --why \"…\"` (keys: `--keys 1`, `--keys down,enter`). Then read it again, until the agent works on."));
    }
    out.trim_end().to_string()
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

    fn bee(address: &str) -> Who {
        Who { name: "Bee".into(), address: address.into(), persons: None, again: false }
    }

    /// Bite: tell of a sign-in as of any other question.
    #[test]
    fn a_persons_own_question_is_marked_and_a_reminder_says_so() {
        let one = message(&[Who { persons: Some("a sign-in"), ..bee("bee") }]);
        assert!(one.contains("It asks for a sign-in: this one is your person's.") && !one.contains("terminal write"), "{one}");
        let two = message(&[Who { persons: Some("a sign-in"), ..bee("bee") }, Who { again: true, ..bee("bee/1") }]);
        assert!(two.contains("- bee/1 still needs you") && two.contains("terminal write"), "{two}");
    }

    /// Bite: name an address without how to read it.
    #[test]
    fn the_message_names_each_address_and_how_to_read_and_answer() {
        let one = message(&[bee("bee")]);
        assert!(one.contains("- bee needs you (Bee).") && one.contains(&format!("`{CLI_NAME} terminal read bee`")), "{one}");
        assert!(one.contains(&format!("`{CLI_NAME} terminal write <address>")), "{one}");
        let two = message(&[bee("bee/1"), bee("bee/2")]);
        assert!(two.starts_with("[Admin Agent] Agents need you"), "{two}");
        assert!(two.contains(&format!("`{CLI_NAME} terminal read bee/1`")) && two.contains(&format!("`{CLI_NAME} terminal read bee/2`")), "{two}");
    }
}
