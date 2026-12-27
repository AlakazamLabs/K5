//! What a refusal says about its message: was anything typed, and can the
//! same one get through later? One table over every reason.

use super::{pane_deliveries, MsgReason};

/// What a reason says about the message it stopped: was anything typed, and
/// can the same message get through later? A sender on another server goes by
/// it ([`crate::federation_routes`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stopped {
    /// Nothing was typed and nothing will be: a later try may get through.
    ForNow,
    /// Nothing was typed, and no later try can change that.
    ForGood,
    /// Some of it may have been typed, or it goes in later by itself: the same
    /// message must not come again.
    MayHaveIt,
}

impl MsgReason {
    const ALL: [MsgReason; 17] = [
        Self::WorkspaceNotFound,
        Self::NoAgentMode,
        Self::SpawnFailed,
        Self::MainChatMissing,
        Self::PtyDied,
        Self::PtyStalled,
        Self::DormantNoWake,
        Self::HitlGateOpen,
        Self::FolderTrustPending,
        Self::FolderTrustDenied,
        Self::ShellTabNeedsAdmin,
        Self::AgentRetired,
        Self::ShellTab,
        Self::CommandNotAllowed,
        Self::CommandTarget,
        Self::AgentStateUnreadable,
        Self::NoAiProgram,
    ];

    /// No `_` here: a new reason has to answer it.
    fn stopped(self) -> Stopped {
        match self {
            Self::SpawnFailed | Self::PtyStalled | Self::DormantNoWake | Self::HitlGateOpen | Self::AgentStateUnreadable | Self::NoAiProgram => Stopped::ForNow,
            Self::WorkspaceNotFound
            | Self::NoAgentMode
            | Self::MainChatMissing
            | Self::FolderTrustDenied
            | Self::ShellTabNeedsAdmin
            | Self::AgentRetired
            | Self::ShellTab
            | Self::CommandNotAllowed
            | Self::CommandTarget => Stopped::ForGood,
            // Part of it can be in; a trusted folder's wake runs once.
            Self::PtyDied | Self::FolderTrustPending => Stopped::MayHaveIt,
        }
    }
}

/// Reasons that are text only: no [`MsgReason`] has them.
const TEXT_REASONS: &[(&str, Stopped)] = &[
    ("not_recorded", Stopped::ForNow),
    (k2_core::hire::deliveries::rule::MSG_LOG_UPGRADING, Stopped::ForNow),
    (pane_deliveries::SLASH_REFUSED, Stopped::ForGood),
    // What the pane did with it before is the pane's to say.
    ("pane_refused", Stopped::MayHaveIt),
    ("pane_failed", Stopped::MayHaveIt),
];

/// [`Stopped`] of a failed answer's `reason`. One nobody listed: it may have
/// been typed.
pub(crate) fn stopped_by(code: &str) -> Stopped {
    let known = MsgReason::ALL.into_iter().find(|r| r.code() == code).map(MsgReason::stopped);
    known.or_else(|| TEXT_REASONS.iter().find(|(c, _)| *c == code).map(|(_, s)| *s)).unwrap_or(Stopped::MayHaveIt)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    /// The variants as the enum's own source has them, so none is left out of
    /// [`MsgReason::ALL`].
    #[test]
    fn every_reason_is_in_the_table() {
        let src = include_str!("../workspace_msg.rs");
        let body = src.split_once("pub enum MsgReason {").expect("the enum").1.split_once("\n}").expect("its end").0;
        let named: BTreeSet<String> = body.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with("//")).map(|l| l.trim_end_matches(',').to_string()).collect();
        let listed: BTreeSet<String> = MsgReason::ALL.iter().map(|r| format!("{r:?}")).collect();
        assert_eq!(named, listed);
        let codes: BTreeSet<&str> = MsgReason::ALL.iter().map(|r| r.code()).chain(TEXT_REASONS.iter().map(|(c, _)| *c)).collect();
        assert_eq!(codes.len(), MsgReason::ALL.len() + TEXT_REASONS.len(), "no code twice");
        for r in MsgReason::ALL {
            assert_eq!(stopped_by(r.code()), r.stopped(), "{}", r.code());
        }
    }

    /// A reason written as text, wherever an answer gets one, is in
    /// [`TEXT_REASONS`] too.
    #[test]
    fn every_reason_that_is_text_is_in_the_table() {
        let files = [include_str!("../workspace_msg.rs"), include_str!("pane.rs"), include_str!("../hire_routes.rs")];
        let set: BTreeSet<&str> = files
            .iter()
            .flat_map(|f| f.lines())
            .filter_map(|l| l.trim().split_once(".reason = Some(").map(|(_, r)| r.trim_end_matches(");")))
            .map(|r| r.trim_end_matches(".into()").trim_end_matches(".to_owned()").trim_end_matches(".to_string()"))
            .collect();
        // `code` is `pane_refused` or `pane_failed`.
        let known = ["\"not_recorded\"", "code", "pane_deliveries::SLASH_REFUSED", "rule::MSG_LOG_UPGRADING"];
        assert_eq!(set, BTreeSet::from(known), "a new one goes into TEXT_REASONS, and here");
    }

    #[test]
    fn a_reason_nobody_listed_may_have_been_typed() {
        assert_eq!(stopped_by("something_new"), Stopped::MayHaveIt);
    }
}
