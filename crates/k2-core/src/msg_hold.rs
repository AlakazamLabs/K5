//! A message K2 holds for an agent: the one time limit, and the words its
//! sender and its recipient read. Neutral on purpose: a message held
//! because a prompt is open on the agent's screen (the daemon's
//! `held_messages`) and one held in an agent's pane end the same way and
//! say the same things.
//!
//! A sender who is told "held" is told success. From then on the message
//! must reach the agent or the recipient's inbox, and if it reaches
//! neither, the sender must hear of it ([`Landed::tells_sender`]).

use crate::{cli_name, product_name};

/// The one limit: a message is held at most this long, counted from its
/// send. Then it goes to the recipient's inbox.
pub const HELD_MAX_AGE_MS: i64 = 24 * 60 * 60 * 1000;

/// How long, after a held message gave up on the agent, its inbox item is
/// tried again when it can't be written (a full disk, say).
pub const INBOX_TRIES_MAX_AGE_MS: i64 = HELD_MAX_AGE_MS;

/// How long between two tries of that inbox item.
pub const INBOX_RETRY_EVERY_MS: i64 = 5 * 60 * 1000;

/// Why a message held over [`HELD_MAX_AGE_MS`] was given up.
pub const HELD_TOO_LONG: &str = "held over 24 hours and never taken by the agent";

/// The delivery row's reason between giving up on the agent and the inbox
/// item: the row still reads held, its outcome isn't known yet.
pub const MOVING_REASON: &str = "it didn't reach the agent; being moved to the recipient's inbox";

/// Why a message is held when a prompt is open in the agent's terminal.
pub const HELD_AT_PROMPT: &str = "a question is open";

/// Why a message is held when the agent is new and hasn't shown yet that it is
/// ready.
pub const HELD_WHILE_STARTING: &str = "waiting for the agent to start";

/// ... and it has taken longer than a CLI does to start.
pub const HELD_NOT_STARTED: &str = "the agent still hasn't shown that it has started";

/// Why a message waits when the agent's AI program has ended in its terminal.
pub const HELD_NO_PROGRAM: &str = "the agent's AI program isn't running";

/// ... and what its sender is told.
pub const HELD_NO_PROGRAM_HINT: &str = concat!(
    "the agent's AI program isn't running in its terminal, so the message wasn't sent yet; ",
    product_name!(),
    " delivers the message once it runs again, or puts it in the recipient's inbox after 24 hours. An owner or admin can open the terminal and start it. Don't send it again. `",
    cli_name!(),
    " msg show <id>` says where it is."
);

/// Why a message whose text was typed isn't typed again once that program
/// has ended.
pub const ENDED_AFTER_TYPING: &str = "the agent's AI program ended after it was typed in, so it may have been read already";

/// ... and what its sender is told.
pub const ENDED_AFTER_TYPING_HINT: &str = concat!(
    "the agent's AI program ended after the message was typed in, so it may have been read already; ",
    product_name!(),
    " doesn't type it again and puts it in the recipient's inbox. Don't send it again. `",
    cli_name!(),
    " msg show <id>` says where it is."
);

/// Why a message waits, and what its sender is told. `asks`: a question is open
/// there; otherwise the agent is still starting. The one place that words it:
/// everything that shows a waiting message shows this.
pub fn why_held(asks: bool) -> (&'static str, &'static str) {
    match asks {
        true => (HELD_AT_PROMPT, HELD_AT_PROMPT_HINT),
        false => (HELD_WHILE_STARTING, HELD_WHILE_STARTING_HINT),
    }
}

/// How long a new agent's message waits for it to show that it is ready, when
/// nothing is asked on its screen: a terminal CLI usually starts within about
/// three seconds; a newer version or a wrapper of a known CLI may draw its
/// start in a way K5 doesn't know, and must not wait for it longer.
pub const STARTS_WITHIN: std::time::Duration = std::time::Duration::from_secs(15);

/// What its sender is told, after [`HELD_WHILE_STARTING`].
pub const HELD_WHILE_STARTING_HINT: &str = concat!(
    "the agent is new and hasn't shown that it is ready yet, so nothing was typed; ",
    product_name!(),
    " delivers the message when it has. An agent that was opened without a first message gets it after 15 seconds at the latest, when no question is open there; any other keeps it waiting, for 24 hours at most, and then it goes to the recipient's inbox. Don't send it again. `",
    cli_name!(),
    " msg show <id>` says where it is."
);

/// Why a message is held on a screen that can't be read while the agent, or
/// a subagent of it, was last heard waiting for an answer. `agent`: the
/// address it was sent to, else "the agent".
pub fn cant_tell(agent: &str) -> String {
    format!(concat!(product_name!(), " can't tell whether a question is still open in {agent}'s terminal"), agent = agent)
}

/// What its sender is told, after [`cant_tell`].
pub fn cant_tell_hint(agent: &str) -> String {
    format!(
        concat!(
            "{why}, so nothing was typed; ",
            product_name!(),
            " delivers the message when the question is answered or the terminal shows its input box again, or puts it in the recipient's inbox after 24 hours. Don't send it again. `",
            cli_name!(),
            " msg show <id>` says where it is."
        ),
        why = cant_tell(agent)
    )
}

/// How long messages wait before the agent's row says how many do.
pub const ROW_SAYS_HELD_AFTER_MS: i64 = 30 * 60 * 1000;

/// A held Postal message a restart settled to the inbox:
/// its agent's session may have lived through the restart with the text
/// still typed at its prompt. The row's reason, the inbox item and the
/// Thread all say this.
pub const MAY_ALREADY_BE_TYPED: &str = concat!(
    "This message may already be typed into the agent's terminal: ",
    crate::product_name!(),
    " restarted while it waited there for a prompt to be answered, so it was put in the inbox too. Check the terminal before acting on it."
);

/// What its sender is told, after [`HELD_AT_PROMPT`].
pub const HELD_AT_PROMPT_HINT: &str = concat!(
    "the agent has a question open on its screen (a permission prompt or a menu), so nothing was typed; ",
    product_name!(),
    " delivers the message when that's answered, or puts it in the recipient's inbox after 24 hours. Don't send it again. `",
    cli_name!(),
    " msg show <id>` says where it is."
);

/// `msg_deliveries.landed` of a message that ended in the recipient's inbox.
pub const LANDED_IN_INBOX: &str = r#"{"inbox":true}"#;

/// Where a message that didn't reach the agent ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Landed {
    /// In the recipient's inbox.
    Inbox,
    /// It reached neither the agent nor its inbox.
    Nowhere,
}

impl Landed {
    /// Does the sender get a line pushed to it? Only when the message
    /// reached nowhere; one in the inbox is told by its delivery row alone.
    pub fn tells_sender(self) -> bool {
        matches!(self, Landed::Nowhere)
    }

    /// The outcome's reason on the delivery row: `why` it didn't reach the
    /// agent, and where it is now.
    pub fn reason(self, why: &str) -> String {
        match self {
            Landed::Inbox => format!("{why}; the message is in the recipient's inbox, so it needn't be sent again"),
            Landed::Nowhere => format!(
                concat!(
                    "{why}; the message reached neither the agent nor its inbox, and ",
                    product_name!(),
                    " won't try again: send it again if it still matters"
                ),
                why = why
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_words_say_where_the_message_is() {
        assert_eq!(
            Landed::Inbox.reason(HELD_TOO_LONG),
            "held over 24 hours and never taken by the agent; the message is in the recipient's inbox, so it needn't be sent again"
        );
        let nowhere = Landed::Nowhere.reason("the workspace is gone");
        assert!(nowhere.starts_with("the workspace is gone; the message reached neither the agent nor its inbox, and "), "{nowhere}");
        assert!(nowhere.ends_with(" won't try again: send it again if it still matters"), "{nowhere}");
        assert!(Landed::Nowhere.tells_sender() && !Landed::Inbox.tells_sender());
    }
}

#[cfg(test)]
mod starts_tests {
    /// The sender is told the wait the daemon keeps.
    #[test]
    fn the_hint_names_the_wait() {
        let said = format!("after {} seconds", super::STARTS_WITHIN.as_secs());
        assert!(super::HELD_WHILE_STARTING_HINT.contains(&said), "{}", super::HELD_WHILE_STARTING_HINT);
    }
}
