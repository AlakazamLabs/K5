//! When a prompt is over (0.47.7).
//!
//! Claude Code says when it asks (`PermissionRequest`), never when a person
//! answers: the next word is the tool's `PostToolUse`, after the approved
//! command has run. A `waiting` that ended only there stayed up for the
//! whole command, and a subagent's stood for the whole agent, at work or
//! not. So the daemon watches the terminal, where every prompt of the pane
//! (the lead's and its subagents') is drawn, and says what it sees
//! ([`Evidence::Prompt`](super::Evidence::Prompt)): which prompt is open,
//! by its key, or the agent's input box and no prompt.
//!
//! **One [`Ask`] per request.** The CLI shows one prompt at a time and keeps
//! the others back, and no hook says which one is drawn. So:
//!
//! - a prompt that comes up is the oldest request not seen yet; one that
//!   was seen before is known by its key;
//! - the input box, or the next prompt, ends the request that was on the
//!   screen, and no other: one whose prompt was never seen goes on waiting;
//! - that one ends with its call, its agent or its turn, when whoever asked
//!   goes on with something else, or once the input box has stood there for
//!   [`NOTHING_ASKED_MS`]: there is nothing to answer then (a subagent that
//!   vanished says nothing more). Any prompt that comes up brings it back.
//!
//! A finished call never asks again: a request with no open call left isn't
//! brought back by any prompt.
//!
//! Where that is a guess, it errs towards waiting: a prompt that shows a
//! little too long is better than one nobody sees. A request that was let
//! go is kept until its call ends, so its prompt, found open after all, is
//! waited on again. One let go on less than proof takes, for [`DOUBT_MS`],
//! any prompt nobody else explains.
//!
//! Time alone ends nothing. A wait nobody has confirmed for
//! [`STALE_AFTER_MS`] (its screen can't be read) says it is unconfirmed.
//!
//! A pane session's row hears none of this and is never unconfirmed: its
//! pane says when a request opens and when it closes ([`super::protocol`]).

use crate::agent_hooks::envelope::HookSource;
use crate::agent_hooks::map_event_type;

use super::claude::lead_working;
use super::row::{ChildKind, ChildState, Display, EvidenceSource, LeadState, Reason, Row, Waiting, STALE_AFTER_MS};
use super::transcript::TranscriptSignal;
use super::Evidence;

/// Claude's tool that asks the person a question. What asks names a request,
/// not which of its hooks came first: any other tool asks for a permission.
pub(crate) const ASK_TOOL: &str = "AskUserQuestion";

/// Who asks: the lead's key (a subagent's is its id, never empty).
const LEAD: &str = "";

/// Oldest first.
pub(crate) type Asks = Vec<Ask>;

/// Requests remembered, at most.
const ASKS_CAP: usize = 64;

/// A request that names no call may be about one whose `PreToolUse` (async)
/// comes this much later.
const LATE_CALL_MS: i64 = 3_000;

/// The CLI draws the next prompt as soon as it can; somebody typing holds
/// it back for a moment. With the input box there for this long, it has
/// none to draw.
const NOTHING_ASKED_MS: i64 = 2 * 60_000;

/// How long a request whose end isn't proven can be a prompt's that comes up.
const DOUBT_MS: i64 = 30_000;

/// The key of a prompt seen before this release: no screen has it.
const SEEN_BEFORE: u64 = 0;

/// A request for a person, until its call has ended.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Ask {
    who: String,
    since: i64,
    question: bool,
    tool: Option<String>,
    /// The call it is about: one, or while the request doesn't say which,
    /// each of that tool it can be about.
    calls: Vec<String>,
    /// The request named its call.
    named: bool,
    /// Its prompt, once it was on the screen.
    prompt: Option<u64>,
    /// It is on the screen now.
    shown: bool,
    /// Not waited on any more.
    let_go: bool,
    /// A call it can be about has ended, with none left: it is over, unless
    /// its own call's `PreToolUse` is still on its way.
    ended: bool,
    /// Which request a prompt belonged to was a guess.
    guessed: bool,
    /// Its end isn't proven: until then (ms) the next prompt nobody else
    /// explains is its.
    doubt_until: Option<i64>,
}

impl Ask {
    /// Its call has ended, and no other one it can be about is open.
    fn over(&self) -> bool {
        self.ended && self.calls.is_empty()
    }

    /// Not waited on any more, on less than proof.
    fn let_go_in_doubt(&mut self, now: i64) {
        (self.let_go, self.shown, self.doubt_until) = (true, false, Some(now + DOUBT_MS));
    }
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

/// What a request is about.
pub(crate) struct Request<'a> {
    pub question: bool,
    /// The call it names.
    pub call: Option<&'a str>,
    pub tool: Option<&'a str>,
}

/// The lead (`None`) or a subagent asks.
pub(crate) fn opened(row: &mut Row, who: Option<&str>, request: Request<'_>, now: i64) {
    adopt(row);
    let key = who.unwrap_or(LEAD);
    let Request { question, call, tool } = request;
    let question = question || tool == Some(ASK_TOOL);
    if let Some(id) = call {
        name_call(row, key, id, tool);
    }
    let told = |a: &Ask| match (tool, call) {
        // A bare "I'm waiting" says nothing new while something is asked.
        (None, _) => true,
        (_, Some(id)) => a.named && a.calls == [id],
        // A question comes twice: its `PreToolUse` names the call, its
        // `PermissionRequest` doesn't (Claude Code 2.1.358).
        (Some(_), None) => question && a.named && a.tool.as_deref() == tool,
    };
    if !row.asks.iter().any(|a| a.who == key && !a.let_go && told(a)) {
        let calls = match (call, tool) {
            (Some(id), _) => vec![id.to_string()],
            (None, Some(tool)) => running(row, who, tool),
            _ => Vec::new(),
        };
        // One whose call ended while its own wasn't known yet was this one,
        // or is over: the prompt it had is this one's.
        let over = |a: &Ask| a.who == key && a.ended && tool.is_some() && a.tool.as_deref() == tool;
        let before = row.asks.iter().position(over).map(|at| row.asks.remove(at)).filter(|a| a.shown);
        if row.asks.len() >= ASKS_CAP {
            let at = row.asks.iter().position(|a| a.let_go).unwrap_or(0);
            row.asks.remove(at);
        }
        row.asks.push(Ask {
            who: key.to_string(),
            since: now,
            question,
            tool: tool.map(str::to_string),
            calls,
            named: call.is_some(),
            prompt: before.as_ref().and_then(|a| a.prompt),
            shown: before.is_some(),
            let_go: false,
            guessed: false,
            doubt_until: None,
            ended: false,
        });
    }
    sync(row, now);
}

/// `id` is asked about by name. A request of before that didn't name its call
/// and can be about this one is it: one request, not two.
fn name_call(row: &mut Row, key: &str, id: &str, tool: Option<&str>) {
    let can_be = |a: &Ask| a.who == key && !a.named && a.tool.as_deref() == tool && a.calls.iter().any(|c| c == id);
    let Some(at) = row.asks.iter().position(|a| !a.let_go && can_be(a)) else { return };
    for a in row.asks.iter_mut().filter(|a| can_be(a)) {
        a.calls.retain(|c| c != id);
    }
    (row.asks[at].named, row.asks[at].calls) = (true, vec![id.to_string()]);
}

/// The lead runs something its CLI may ask about (Cursor says when a command
/// starts, never that it asks). It works; only a prompt on the screen says
/// more.
pub(crate) fn may_ask(row: &mut Row, tool: &str, now: i64) {
    row.asks.retain(|a| a.who != LEAD || !a.let_go);
    row.asks.push(Ask {
        who: LEAD.to_string(),
        since: now,
        question: false,
        tool: Some(tool.to_string()),
        calls: Vec::new(),
        named: false,
        prompt: None,
        shown: false,
        let_go: true,
        guessed: false,
        doubt_until: Some(now + DOUBT_MS),
        ended: false,
    });
}

/// Calls of `tool` the lead or a subagent has running, without the ones that
/// are another request's: it named them, or it was the only one it could be
/// about and is over (Claude never says that a call it gave up on by itself,
/// or one a person dismissed, has ended).
fn running(row: &Row, who: Option<&str>, tool: &str) -> Vec<String> {
    let of_lead = row.in_flight.iter().filter(|(_, t, _)| who.is_none() && t == tool).map(|(id, _, _)| id);
    let of_child = row.child_calls.iter().filter(|c| who == Some(c.agent.as_str()) && c.tool == tool).map(|c| &c.id);
    let its_own = |a: &Ask| a.named || (a.let_go && !a.guessed && a.calls.len() == 1);
    let taken = |id: &String| row.asks.iter().any(|a| its_own(a) && a.calls.contains(id));
    of_lead.chain(of_child).filter(|id| !taken(id)).cloned().collect()
}

/// The lead (`None`) or a subagent started a call.
pub(crate) fn call_started(row: &mut Row, who: Option<&str>, id: Option<&str>, tool: &str, now: i64) {
    let Some(id) = id else { return };
    if let Some(agent) = who {
        if row.child_calls.len() >= CHILD_CALLS_CAP {
            row.child_calls.remove(0);
        }
        row.child_calls.push(ChildCall { agent: agent.to_string(), id: id.to_string(), tool: tool.to_string() });
    }
    let key = who.unwrap_or(LEAD);
    for a in row.asks.iter_mut().filter(|a| a.who == key && !a.named && a.tool.as_deref() == Some(tool)) {
        let late = (a.calls.is_empty() && !a.ended) || now - a.since < LATE_CALL_MS;
        if late && !a.calls.iter().any(|c| c == id) {
            a.calls.push(id.to_string());
        }
    }
}

/// A call of the lead (`None`) or a subagent ended: so did the request it
/// was about. Of requests that can be about the same calls, as many go on
/// waiting as there are calls left. A request that didn't name its call is
/// first let go: it may be about one whose `PreToolUse` isn't here yet.
pub(crate) fn call_ended(row: &mut Row, who: Option<&str>, id: Option<&str>, tool: &str, now: i64) {
    adopt(row);
    let key = who.unwrap_or(LEAD);
    if who.is_some() {
        row.child_calls.retain(|c| c.agent != key || Some(c.id.as_str()) != id);
    }
    let (mine, mut others): (Asks, Asks) = row.asks.drain(..).partition(|a| a.who == key);
    let mut unseen_ended = false;
    let mut left = Asks::new();
    for mut a in mine {
        let ended = match id {
            Some(id) if a.calls.iter().any(|c| c == id) => {
                a.calls.retain(|c| c != id);
                a.calls.is_empty()
            }
            // Nothing is known about its call, or about the one that ended.
            _ => a.calls.is_empty() && (a.tool.as_deref() == Some(tool) || id.is_none()),
        };
        // A prompt taken for it on a guess may have been another's.
        unseen_ended |= ended && (a.prompt.is_none() || a.guessed);
        if ended && (a.named || now - a.since >= LATE_CALL_MS) {
            continue;
        }
        if ended {
            a.let_go_in_doubt(now);
            a.ended = true;
        }
        left.push(a);
    }
    loop {
        let shared = |a: &&Ask| !a.let_go && !a.named && !a.calls.is_empty() && a.tool.as_deref() == Some(tool);
        let requests = left.iter().filter(shared).count();
        let calls: std::collections::BTreeSet<&String> = left.iter().filter(shared).flat_map(|a| &a.calls).collect();
        if requests <= calls.len() {
            break;
        }
        // The one whose prompt was seen, else the oldest.
        let over = |a: &Ask| (a.prompt.is_none(), a.since);
        let Some(at) = (0..left.len()).filter(|&i| shared(&&left[i])).min_by_key(|&i| over(&left[i])) else { break };
        (left[at].let_go, left[at].shown) = (true, false);
    }
    others.append(&mut left);
    others.sort_by_key(|a| a.since);
    if unseen_ended {
        // Its prompt may have been the one taken for another request's.
        others.iter_mut().filter(|a| a.let_go && a.guessed).for_each(|a| a.doubt_until = Some(now + DOUBT_MS));
    }
    row.asks = others;
    sync(row, now);
}

/// The screen: the prompt that is open on it, by its key, or `None`: the
/// agent's input box and no prompt. The caller has looked more than once.
pub(crate) fn on_screen(row: &mut Row, prompt: Option<u64>, now: i64) {
    adopt(row);
    match prompt {
        None => {
            // The box is there: nothing of before is asked any more.
            let mut over = row.asked_before.take().is_some();
            let box_since = *row.box_since.get_or_insert(now);
            for a in row.asks.iter_mut() {
                a.shown = false;
                if a.prompt.is_none() && !a.let_go && now - a.since.max(box_since) >= NOTHING_ASKED_MS {
                    a.let_go_in_doubt(now);
                    // For as long as its call may be open.
                    a.doubt_until = Some(i64::MAX);
                }
                if a.prompt.is_some() && !a.let_go {
                    (a.let_go, over) = (true, true);
                    if a.guessed || a.calls.is_empty() {
                        a.let_go_in_doubt(now);
                    }
                }
            }
            if over {
                // The CLI left its prompt: a sign of life, after a silence
                // as long as the wait (a row that only now works again
                // isn't stale).
                row.note_evidence(EvidenceSource::Screen, now);
            }
        }
        Some(key) => {
            row.box_since = None;
            if row.asked_before.is_some() {
                row.prompt_seen_at = Some(now);
            }
            let Some(at) = whose(&row.asks, key, now) else { return };
            // Another one not seen yet, or the next page of the question
            // that was on the screen: it may be either's.
            let either = |(i, a): (usize, &Ask)| i != at && (a.shown || (!a.let_go && a.prompt.is_none()));
            let guessed = row.asks[at].prompt.is_none() && row.asks.iter().enumerate().any(either);
            for (i, a) in row.asks.iter_mut().enumerate() {
                if i == at {
                    a.guessed |= guessed;
                    (a.prompt, a.shown, a.let_go, a.doubt_until) = (Some(key), true, false, None);
                } else if a.shown {
                    // Another prompt took its place: it was answered.
                    a.let_go_in_doubt(now);
                }
            }
            row.prompt_seen_at = Some(now);
        }
    }
    sync(row, now);
}

/// Whose prompt is `key`? `None`: nobody's (a menu a person opened).
fn whose(asks: &[Ask], key: u64, now: i64) -> Option<usize> {
    let find = |p: &dyn Fn(&Ask) -> bool| asks.iter().position(p);
    find(&|a| a.prompt == Some(key) && a.shown)
        .or_else(|| find(&|a| a.prompt == Some(key) && !a.over()))
        .or_else(|| find(&|a| !a.let_go && a.prompt.is_none()))
        // The same prompt, changed (the next page of a question).
        .or_else(|| find(&|a| a.shown))
        .or_else(|| find(&|a| !a.let_go))
        .or_else(|| asks.iter().rposition(|a| !a.over() && a.doubt_until.is_some_and(|t| now < t)))
}

/// The lead (`None`) or a subagent did something its own prompt would have
/// kept it from, and the screen can't tell. Nobody else's prompt ends.
pub(crate) fn moved_on(row: &mut Row, who: Option<&str>, now: i64) {
    if !row.is_waiting(who) {
        return;
    }
    adopt(row);
    row.note_evidence(EvidenceSource::Screen, now);
    let key = who.unwrap_or(LEAD);
    for a in row.asks.iter_mut().filter(|a| a.who == key && !a.let_go) {
        a.let_go_in_doubt(now);
    }
    sync(row, now);
}

/// Does this show that the session went on after a question of before the
/// daemon was away ([`Row::asked_before`])? Its next turn starts or ends, it
/// starts anew, or it is gone. Nobody knows who asked, so what can happen
/// beside a subagent's open question doesn't count: a call, the end of a turn
/// that leaves a subagent at work, a turn the CLI starts by itself.
pub(crate) fn went_on(row: &Row, ev: &Evidence<'_>) -> bool {
    let subagent_runs = || row.counts().subagents > 0;
    // Claude's hooks say it exactly; its transcript doesn't.
    let transcript_tells = row.facts.harness != "claude";
    match ev {
        Evidence::Hook(env) if env.from_descendant || env.agent_id.is_some() => false,
        Evidence::Hook(env) if matches!(env.source, HookSource::Claude | HookSource::Custom) => match env.event.as_str() {
            "UserPromptSubmit" => env.task_notification_ids.is_empty(),
            "SessionStart" => matches!(env.source_field.as_deref(), Some("startup" | "resume" | "clear")),
            "SessionEnd" => true,
            "Stop" | "StopFailure" => {
                // As the roster reads them: a teammate is one too, and so is
                // one that hasn't begun.
                let subagent = |t: &crate::agent_hooks::envelope::TaskEntry| super::ends::kind_of(&t.kind) == super::row::ChildKind::Subagent;
                let listed = env.background_tasks.iter().flatten().any(|t| subagent(t) && super::ends::status_running(&t.status) != Some(false));
                !listed && !subagent_runs()
            }
            _ => false,
        },
        Evidence::Hook(env) => {
            matches!(env.event.as_str(), "UserPromptSubmit" | "userPromptSubmitted" | "beforeSubmitPrompt" | "BeforeAgent" | "sessionStart")
                || map_event_type(&env.event) == Some("stop")
        }
        Evidence::LegacyHook(bucket) => *bucket == "stop" && !subagent_runs(),
        Evidence::Transcript(TranscriptSignal::TurnStart { .. } | TranscriptSignal::TurnEnd { .. }) => transcript_tells,
        Evidence::TranscriptTurnEnd => transcript_tells,
        // The lead's own interrupt: a subagent's question may stand still.
        Evidence::TranscriptInterrupt | Evidence::Transcript(TranscriptSignal::Interrupt) => !subagent_runs(),
        Evidence::OwnerReleased | Evidence::PtyExited => true,
        _ => false,
    }
}

/// A wait with no request kept (a row saved before this release): its
/// prompt may have been seen, so the screen can end it.
fn adopt(row: &mut Row) {
    let open = |who: &str| row.asks.iter().any(|a| a.who == who && !a.let_go);
    let mut found = Vec::new();
    if row.lead.state == LeadState::Waiting && !open(LEAD) {
        let w = row.lead.waiting.clone();
        let (question, tool, call) = w.map_or((false, None, None), |w| (w.question, w.tool_name, w.waiting_for));
        found.push((LEAD.to_string(), row.lead.since, question, tool, call));
    }
    for (id, c) in row.children.iter().filter(|(id, c)| c.state == ChildState::Waiting && !open(id)) {
        found.push((id.clone(), c.since, false, None, None));
    }
    for (who, since, question, tool, call) in found {
        row.asks.push(Ask {
            who,
            since,
            question,
            tool,
            named: call.is_some(),
            calls: call.into_iter().collect(),
            prompt: Some(SEEN_BEFORE),
            shown: false,
            let_go: false,
            guessed: true,
            doubt_until: None,
            ended: false,
        });
    }
}

/// The lead and the subagents wait exactly while a request of theirs does.
fn sync(row: &mut Row, now: i64) {
    let first = |who: &str| {
        let mut open = row.asks.iter().filter(|a| a.who == who && !a.let_go);
        let first = open.clone().next();
        open.find(|a| a.shown).or(first).cloned()
    };
    let lead = first(LEAD);
    let waits: Vec<(String, bool)> = row.children.keys().map(|id| (id.clone(), first(id).is_some())).collect();
    if let Some(a) = lead {
        row.lead.state = LeadState::Waiting;
        row.lead.since = a.since;
        let only = (a.calls.len() == 1).then(|| a.calls[0].clone());
        row.lead.waiting = Some(Waiting { question: a.question, waiting_for: only, tool_name: a.tool });
        row.lead_idle_since = None;
    } else if row.lead.state == LeadState::Waiting {
        lead_working(row, now);
    }
    for (id, waits) in waits {
        let Some(c) = row.children.get_mut(&id) else { continue };
        if waits {
            c.state = ChildState::Waiting;
        } else if c.state == ChildState::Waiting {
            c.state = ChildState::Running;
        }
    }
}

/// The lead's requests are over, whatever they were.
pub(crate) fn forget_lead(row: &mut Row) {
    row.asks.retain(|a| a.who != LEAD);
}

/// After every input: forget the requests whose end is certain.
pub(crate) fn settle(row: &mut Row, now: i64) {
    let (lead, children) = (row.lead.state, &row.children);
    row.asks.retain(|a| {
        if a.over() && now - a.since >= LATE_CALL_MS {
            return false;
        }
        if a.let_go && a.calls.is_empty() && a.doubt_until.is_none_or(|t| now >= t) && a.tool.is_some() {
            return false;
        }
        if a.who == LEAD {
            return match lead {
                LeadState::Waiting => true,
                LeadState::Working => a.let_go,
                LeadState::Idle => false,
            };
        }
        match children.get(&a.who).map(|c| c.state) {
            Some(ChildState::Waiting) => true,
            Some(ChildState::Running) => a.let_go,
            Some(ChildState::Owed) | None => false,
        }
    });
    row.child_calls.retain(|c| children.contains_key(&c.agent));
    if !row.is_asked() {
        row.prompt_seen_at = None;
    }
    row.wait_confirmed = row.facts.protocol || row.wait_vouched_at().is_none_or(|at| now - at < STALE_AFTER_MS);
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
        let since = if lead { Some(self.lead.since) } else { self.shown_ask().map(|a| a.since).or_else(|| self.asked_at()).or_else(|| self.waiting_since()) };
        Some(WaitsOnPerson {
            subagent: !lead && self.children.values().any(|c| c.state == ChildState::Waiting),
            question: self.reason != Reason::WaitingPermission,
            since: since.unwrap_or(self.lead.since),
            confirmed: self.wait_confirmed,
        })
    }

    /// The tool that waits on a person ([`Row::waits_on_person`]): `Bash`,
    /// `AskUserQuestion`. `None`: nobody waits, or it isn't known.
    pub fn asking_tool(&self) -> Option<&str> {
        let w = self.waits_on_person()?;
        if w.subagent {
            self.shown_ask()?.tool.as_deref()
        } else {
            self.lead.waiting.as_ref()?.tool_name.as_deref()
        }
    }

    /// The request a person sees: the one on the screen, else the oldest.
    fn shown_ask(&self) -> Option<&Ask> {
        let mut open = self.asks.iter().filter(|a| !a.let_go);
        let oldest = open.clone().next();
        open.find(|a| a.shown).or(oldest)
    }

    /// A subagent asks a question, not for a permission.
    pub(crate) fn child_asks_question(&self) -> bool {
        self.shown_ask().is_some_and(|a| a.question)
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

    /// When `who` last asked, and the calls its requests can be about.
    pub fn asked(&self, who: Option<&str>) -> Option<(i64, Vec<&str>)> {
        if !self.is_waiting(who) {
            return None;
        }
        let key = who.unwrap_or(LEAD);
        let began = who.map_or(Some(self.lead.since), |agent| self.children.get(agent).map(|c| c.since))?;
        let open = || self.asks.iter().filter(move |a| a.who == key && !a.let_go);
        Some((open().map(|a| a.since).max().unwrap_or(began), open().flat_map(|a| &a.calls).map(String::as_str).collect()))
    }

    /// The display for whoever asks whether the agent is busy (a restart, a
    /// shutdown, the spinner): a wait that nothing confirms any more still
    /// shows, and makes nobody busy. What works beside it does: the lead's
    /// own turn, another subagent. What types into the terminal asks
    /// something else, the daemon's `prompt_gate`: any wait holds it.
    pub fn work_display(&self) -> Display {
        if self.waits_on_person().is_none_or(|w| w.confirmed) {
            return self.display;
        }
        let works = |c: &super::row::Child| c.kind == ChildKind::Subagent && c.state != ChildState::Waiting;
        if self.lead.state == LeadState::Working || self.children.values().any(works) {
            Display::Working
        } else {
            Display::Unverifiable
        }
    }

    /// What the screen is watched for: another value, another request.
    /// `None`: nothing.
    pub fn watch_mark(&self) -> Option<(usize, i64)> {
        let last = self.asks.iter().map(|a| a.since).max();
        self.watch_screen().then(|| (self.asks.len(), last.unwrap_or(0)))
    }

    /// How many requests are waited on.
    pub fn open_requests(&self) -> usize {
        self.asks.iter().filter(|a| !a.let_go).count()
    }

    /// When the latest request that is waited on was made. A prompt on the
    /// screen may be an earlier one, and this one's not drawn yet.
    pub fn asked_at(&self) -> Option<i64> {
        let children = self.children.keys().filter_map(|id| self.asked(Some(id.as_str())));
        self.asked(None).into_iter().chain(children).map(|(since, _)| since).chain(self.asked_before).max()
    }

    /// The last time the row heard of what it shows: its last evidence, or a
    /// question recalled after a restart.
    pub fn heard_at(&self) -> Option<i64> {
        self.evidence_at.or(self.asked_before)
    }

    /// Does only the screen say that this session waits on a person?
    pub fn only_screen_asks(&self) -> bool {
        self.asked_before.is_some() && self.asks.is_empty() && self.lead.state != LeadState::Waiting
    }

    /// The daemon should look at this session's screen: something waits, or
    /// was let go and its call hasn't ended. Never a pane session's: its row
    /// takes nothing from the screen.
    pub fn watch_screen(&self) -> bool {
        !self.facts.protocol && (!self.asks.is_empty() || self.is_asked())
    }

    /// The last sign that the wait is real: the request, or a prompt on the
    /// screen. Other work going on says nothing about it.
    pub(crate) fn wait_vouched_at(&self) -> Option<i64> {
        self.asked_at().max(self.prompt_seen_at)
    }
}

#[cfg(test)]
#[path = "asks_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "asks_named_tests.rs"]
mod named_tests;
