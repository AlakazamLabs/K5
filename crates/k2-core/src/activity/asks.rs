//! When a prompt is over (0.47.7).
//!
//! Claude Code says when it asks (`PermissionRequest`), never when a person
//! answers: the next word is the tool's `PostToolUse`, after the approved
//! command has run. A `waiting` that ended only there stayed up for the
//! whole command, and a subagent's stood for the whole agent, at work or
//! not. So the daemon watches the terminal, where every prompt of the pane
//! (the lead's and its subagents') is drawn, and says what it sees
//! ([`Evidence::Prompt`](super::Evidence::Prompt)):
//!
//! - **no prompt any more** (the input box is back): everything the row
//!   waited on was answered or dismissed, and runs again;
//! - **a prompt is open**: what waits goes on waiting, and is confirmed.
//!
//! Time alone ends nothing. A wait nobody has confirmed for
//! [`STALE_AFTER_MS`] (its screen can't be read) says it is unconfirmed.
//!
//! An [`Ask`] is a request whose end isn't certain yet. It outlives its
//! `waiting` in two cases, so that the prompt, found open after all, is
//! waited on again:
//! - the input box was there but the prompt had never been seen (Claude
//!   holds a prompt back while somebody types);
//! - the call it is thought to be about ended. A request may name no call:
//!   then it is the latest of the same tool, which one of several parallel
//!   calls can make wrong.

use std::collections::BTreeMap;

use super::claude::lead_working;
use super::row::{ChildState, Display, EvidenceSource, LeadState, Reason, Row, Waiting, STALE_AFTER_MS};

/// The lead's key in [`Asks`] (a subagent's is its id, never empty).
const LEAD: &str = "";

pub(crate) type Asks = BTreeMap<String, Ask>;

/// A request for a person, until its end is certain.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Ask {
    pub since: i64,
    /// What is waited on.
    waiting: Waiting,
    /// Its prompt was on the screen.
    seen: bool,
    /// Not waited on any more, for now.
    let_go: bool,
    /// Let go because its call ended.
    tool_ended: bool,
}

/// A subagent's tool call that hasn't ended.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct ChildCall {
    agent: String,
    id: String,
    tool: String,
}

/// Subagents' calls remembered ([`ChildCall`]).
const CHILD_CALLS_CAP: usize = 256;

/// Who waits on a person ([`Row::waits_on_person`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WaitsOnPerson {
    /// A subagent asks; the lead itself may be at work.
    pub subagent: bool,
    /// A question, not a permission prompt.
    pub question: bool,
    /// When it asked.
    pub since: i64,
    /// The request is recent, or its prompt was on the screen lately.
    pub confirmed: bool,
}

impl WaitsOnPerson {
    /// `lead` | `subagent`.
    pub fn by(self) -> &'static str {
        if self.subagent { "subagent" } else { "lead" }
    }

    /// `permission` | `question`.
    pub fn on(self) -> &'static str {
        if self.question { "question" } else { "permission" }
    }
}

fn ask(row: &mut Row, who: &str, waiting: Waiting, now: i64) {
    row.asks.insert(who.to_string(), Ask { since: now, waiting, seen: false, let_go: false, tool_ended: false });
}

/// The lead asks.
pub(crate) fn lead_asks(row: &mut Row, now: i64) {
    if let Some(waiting) = row.lead.waiting.clone() {
        ask(row, LEAD, waiting, now);
    }
}

/// A late `PreToolUse` named the lead's call.
pub(crate) fn lead_call_named(row: &mut Row) {
    if let (Some(a), Some(w)) = (row.asks.get_mut(LEAD), row.lead.waiting.as_ref()) {
        a.waiting = w.clone();
    }
}

/// Subagent `agent` asks about `call` (when the request names it) of `tool`.
pub(crate) fn child_asks(row: &mut Row, agent: &str, call: Option<&str>, tool: &str, now: i64) {
    let latest = || row.child_calls.iter().rev().find(|c| c.agent == agent && c.tool == tool).map(|c| c.id.clone());
    let waiting_for = call.map(str::to_string).or_else(latest);
    ask(row, agent, Waiting { question: false, waiting_for, tool_name: Some(tool.to_string()) }, now);
}

/// Subagent `agent` started a call. One of the tool it just asked about
/// is the very call (`PreToolUse` runs async and can come late).
pub(crate) fn child_call_started(row: &mut Row, agent: &str, id: Option<&str>, tool: &str) {
    let Some(id) = id else { return };
    if row.child_calls.len() >= CHILD_CALLS_CAP {
        row.child_calls.remove(0);
    }
    row.child_calls.push(ChildCall { agent: agent.to_string(), id: id.to_string(), tool: tool.to_string() });
    if let Some(w) = row.asks.get_mut(agent).map(|a| &mut a.waiting) {
        if w.waiting_for.is_none() && w.tool_name.as_deref() == Some(tool) {
            w.waiting_for = Some(id.to_string());
        }
    }
}

/// A call of subagent `agent` ended. False: it waits on another one.
pub(crate) fn child_call_ended(row: &mut Row, agent: &str, id: Option<&str>) -> bool {
    row.child_calls.retain(|c| c.agent != agent || Some(c.id.as_str()) != id);
    let asked = row.asks.get(agent).and_then(|a| a.waiting.waiting_for.as_deref());
    if asked.is_some() && id.is_some() && asked != id {
        return false;
    }
    tool_ended(row, Some(agent));
    true
}

/// The call that the lead (`None`) or a subagent asked about ended.
pub(crate) fn tool_ended(row: &mut Row, who: Option<&str>) {
    let who = who.unwrap_or(LEAD);
    let Some(a) = row.asks.get_mut(who) else { return };
    if a.let_go {
        row.asks.remove(who);
    } else {
        (a.let_go, a.tool_ended) = (true, true);
    }
}

/// The screen: is a prompt open? The caller has looked more than once.
pub(crate) fn on_screen(row: &mut Row, open: bool, now: i64) {
    if open {
        if !row.is_asked() {
            // Nothing else explains the prompt: what was let go waits.
            for (who, a) in row.asks.iter_mut() {
                a.let_go = false;
                a.tool_ended = false;
                if who == LEAD {
                    row.lead.state = LeadState::Waiting;
                    row.lead.since = a.since;
                    row.lead.waiting = Some(a.waiting.clone());
                } else if let Some(c) = row.children.get_mut(who) {
                    c.state = ChildState::Waiting;
                }
            }
        }
        row.asks.values_mut().for_each(|a| a.seen = true);
        if row.is_asked() {
            row.prompt_seen_at = Some(now);
        }
        return;
    }
    if row.is_asked() {
        // The CLI left its prompt: a sign of life, after a silence as long
        // as the wait (a row that only now works again isn't stale).
        row.note_evidence(EvidenceSource::Screen, now);
    }
    row.asks.retain(|_, a| !a.seen && !a.tool_ended);
    row.asks.values_mut().for_each(|a| a.let_go = true);
    for c in row.children.values_mut().filter(|c| c.state == ChildState::Waiting) {
        c.state = ChildState::Running;
    }
    if row.lead.state == LeadState::Waiting {
        lead_working(row, now);
    }
}

/// The lead (`None`) or a subagent did something its own prompt would have
/// kept it from, and the screen can't tell. Nobody else's prompt ends.
pub(crate) fn moved_on(row: &mut Row, who: Option<&str>, now: i64) {
    if !row.is_waiting(who) {
        return;
    }
    row.note_evidence(EvidenceSource::Screen, now);
    if let Some(a) = row.asks.get_mut(who.unwrap_or(LEAD)) {
        a.let_go = true;
    }
    match who {
        None => lead_working(row, now),
        Some(agent) => {
            if let Some(c) = row.children.get_mut(agent) {
                c.state = ChildState::Running;
            }
        }
    }
}

/// The lead's ask is over, whatever it was.
pub(crate) fn forget_lead(row: &mut Row) {
    row.asks.remove(LEAD);
}

/// After every input: forget the asks whose end is certain.
pub(crate) fn settle(row: &mut Row, now: i64) {
    let (lead, children) = (row.lead.state, &row.children);
    row.asks.retain(|who, a| {
        if who == LEAD {
            return match lead {
                LeadState::Waiting => true,
                LeadState::Working => a.let_go,
                LeadState::Idle => false,
            };
        }
        match children.get(who).map(|c| c.state) {
            Some(ChildState::Waiting) => true,
            Some(ChildState::Running) => a.let_go,
            Some(ChildState::Owed) | None => false,
        }
    });
    row.child_calls.retain(|c| children.contains_key(&c.agent));
    if !row.is_asked() {
        row.prompt_seen_at = None;
    }
    row.wait_confirmed = row.wait_vouched_at().is_none_or(|at| now - at < STALE_AFTER_MS);
}

/// After the fold: `staleSince` on a `waiting` row is when its wait became
/// unconfirmed.
pub(crate) fn date_doubt(row: &mut Row) {
    if row.waits_on_person().is_some_and(|w| !w.confirmed) {
        row.stale_since = row.wait_vouched_at().map(|at| at + STALE_AFTER_MS);
    }
}

impl Row {
    /// Who waits on a person right now, if anyone: the one answer behind
    /// `waiting`, for every reader of the row. `Some` exactly when
    /// [`Row::display`] is `waiting`: it is read from the fold's own
    /// verdict, so neither can say it without the other.
    pub fn waits_on_person(&self) -> Option<WaitsOnPerson> {
        if self.display != Display::Waiting {
            return None;
        }
        let lead = self.lead.state == LeadState::Waiting;
        let since = if lead { Some(self.lead.since) } else { self.asked_at().or_else(|| self.waiting_since()) };
        Some(WaitsOnPerson {
            subagent: !lead && self.is_asked(),
            question: self.reason != Reason::WaitingPermission,
            since: since.unwrap_or(self.lead.since),
            confirmed: self.wait_confirmed,
        })
    }

    /// A request is open in the row's own books, before the fold has its
    /// say (in the middle of a change).
    pub(crate) fn is_asked(&self) -> bool {
        self.asked_at().is_some()
    }

    /// Does the lead (`None`) or subagent `who` wait on a person?
    pub fn is_waiting(&self, who: Option<&str>) -> bool {
        match who {
            None => self.lead.state == LeadState::Waiting,
            Some(agent) => self.children.get(agent).is_some_and(|c| c.state == ChildState::Waiting),
        }
    }

    /// When `who` asked, and the call it is about, if known.
    pub fn asked(&self, who: Option<&str>) -> Option<(i64, Option<&str>)> {
        let a = self.is_waiting(who).then(|| self.asks.get(who.unwrap_or(LEAD))).flatten()?;
        Some((a.since, a.waiting.waiting_for.as_deref()))
    }

    /// When the latest request that is waited on was made. A prompt on the
    /// screen may be an earlier one, and this one's not drawn yet.
    pub fn asked_at(&self) -> Option<i64> {
        let lead = (self.lead.state == LeadState::Waiting)
            .then(|| self.asks.get(LEAD).map_or(self.lead.since, |a| a.since));
        let children = self.children.iter().filter(|(_, c)| c.state == ChildState::Waiting);
        children.map(|(id, c)| self.asks.get(id).map_or(c.since, |a| a.since)).max().max(lead)
    }

    /// The daemon should look at this session's screen: something waits, or
    /// was let go without its end being certain.
    pub fn watch_screen(&self) -> bool {
        !self.asks.is_empty() || self.is_asked()
    }

    /// The last sign that the wait is real: the request, or its prompt on
    /// the screen. Other work going on says nothing about it.
    pub(crate) fn wait_vouched_at(&self) -> Option<i64> {
        self.asked_at().max(self.prompt_seen_at)
    }
}

#[cfg(test)]
#[path = "asks_tests.rs"]
mod tests;
