//! Reads every source once and keeps the counts that belong to one person and
//! their agents, from that person's own beginning on. The database is read on
//! a read-only connection, in pieces ([`crate::db::read`]), never under the
//! main lock.
//!
//! A source that can't be read never passes for an empty one: without the
//! ones that say who wrote what there is no answer, and any other one takes
//! its own scene along.

use std::collections::{BTreeMap, HashMap, HashSet};

use rusqlite::{params, Connection};

use super::who::Person;
use super::{unread, Span};
use crate::overlay::doc::{Stamped, StampedCard, AUTHOR_OWNER, AUTHOR_USER};
use crate::overlay::{project::PROJECT_PREFIX, ticket, PostAuthor};

/// Delivery rows one read looks at.
const DELIVERY_PIECE: i64 = 50_000;
/// Five minutes, in ms: the grain of the usage file's counts here. Every zone
/// offset in use is a whole number of quarter hours, so hours stay exact.
const SLOT_MS: i64 = 5 * 60 * 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Decision {
    Approved,
    Declined,
    Answered,
}

/// A question this person answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Answer {
    pub project: Option<String>,
    pub asked_at: i64,
    pub at: i64,
    pub decision: Decision,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Agent {
    pub name: String,
    pub path: String,
    pub retired: bool,
}

/// Messages between two of their agents.
#[derive(Debug, Default)]
pub(super) struct Talk {
    /// `a < b` → count, both directions.
    pub pairs: HashMap<(String, String), i64>,
    pub since: Option<i64>,
}

#[derive(Debug, Default)]
pub(super) struct Shipped {
    pub apps: i64,
    pub releases: i64,
    /// What they published with `publish`, beside the Apps.
    pub pages: i64,
    pub since: Option<i64>,
}

/// When their agents worked: agent → slot start (unix ms) → requests.
#[derive(Debug, Default)]
pub(super) struct Work {
    pub slots: HashMap<String, BTreeMap<i64, i64>>,
    pub since: Option<i64>,
}

#[derive(Debug, Default)]
pub(super) struct Found {
    /// Lines from before the person's beginning name their writer too, so
    /// nothing of theirs is missing for lack of a name.
    pub named_from_start: bool,
    /// Messages this person wrote to agents, ever: when, and to whom (None: an
    /// agent that isn't on this server any more).
    pub messages: Vec<(i64, Option<String>)>,
    pub answers: Vec<Answer>,
    /// Some of this year's messages came over the owner's connection.
    pub computer: bool,
    /// The agents on this server, by id.
    pub agents: HashMap<String, Agent>,
    /// Their agents this year.
    pub cast: HashSet<String>,
    /// None in these: this login may not have it, or (`failed`) it couldn't
    /// be read.
    pub talk: Option<Talk>,
    pub work: Option<Work>,
    pub shipped: Option<Shipped>,
    /// May this person see the message log and usage on this server?
    pub admin: bool,
    /// Some answers this year were given over the owner's connection while it was
    /// this login. They aren't counted.
    pub answers_left_out: bool,
    /// The card record couldn't be read, so nobody knows what was approved.
    pub decisions_unread: bool,
}

/// What one count came to.
pub(super) enum Outcome {
    Found(Box<Found>),
    /// The rows name others, so the owner token names no person after all.
    NotLinked,
}

/// The delivery record, counted.
#[derive(Default)]
struct Deliveries {
    /// (sender, target) → count and the first one.
    between: HashMap<(String, String), (i64, i64)>,
    /// `k5 msg` under a login: (login, target, at, delivered).
    from_logins: Vec<(String, Option<String>, i64, bool)>,
}

struct Conversation {
    project: String,
    ticket: Option<String>,
}

struct Ticket {
    project: String,
    asked_at: i64,
    answered_at: i64,
}

pub(super) fn gather(person: &Person, span: &Span, admin: bool) -> Result<Outcome, String> {
    let sql = |what: &'static str| move |e: rusqlite::Error| format!("{what}: {e}");
    let (agents, oldest) = crate::db::read(agents).map_err(sql("the agents"))?;
    let conversations = crate::db::read(conversations).map_err(sql("the conversations"))?;
    let tickets = crate::db::read(tickets).map_err(sql("the tickets"))?;
    let mut lines: Vec<(String, Stamped)> = Vec::new();
    let unreadable = crate::overlay::store::walk_stamped(|conv, line| lines.push((conv.to_string(), line)))?;
    if unreadable > 0 {
        return Err(format!("Thread lines that can't be read: {unreadable}"));
    }
    // The person's own beginning: the login's day, or this server's oldest
    // agent's for the only person it ever had.
    let start = if person.only { oldest.unwrap_or(0) } else { person.since };
    let begin = span.from.max(start);
    let sent = deliveries(begin, span.until, admin)?;
    let cards = crate::db::read(card_decisions);

    if person.only {
        // The only person this server ever had? Not if any row names somebody.
        let named = |a: &PostAuthor| a.kind == AUTHOR_USER;
        let cards = cards.as_ref().map_err(|e| format!("the card record: {e}"))?;
        let somebody = lines.iter().any(|(_, l)| {
            let cards = l.choice.iter().chain(&l.secret).chain(&l.handoff).filter_map(|c| c.answered_by.as_ref());
            l.approval.is_some() || l.author.iter().chain(cards).any(named)
        });
        if somebody || !sent.from_logins.is_empty() || cards.iter().any(|c| c.login_id.is_some()) {
            return Ok(Outcome::NotLinked);
        }
    }

    let mut found = Found { agents, admin, decisions_unread: cards.is_err(), ..Found::default() };
    let cards = cards.unwrap_or_else(|e| {
        unread("the card record", e);
        Vec::new()
    });
    let mut decided: HashMap<&str, bool> = HashMap::new();
    for c in cards.iter().filter(|c| c.login_id.as_deref().map_or(person.only, |id| id == person.key)) {
        if let (Some(card), Some(yes)) = (&c.card_id, c.yes) {
            *decided.entry(card).or_insert(false) |= yes;
        }
    }

    // Given under the login itself. Over the owner's connection nobody can
    // tell a person's click from a script's answer.
    let theirs = |a: &PostAuthor, at: i64| match a.kind.as_str() {
        AUTHOR_USER => person.wrote(&a.login, at),
        AUTHOR_OWNER => person.only,
        _ => false,
    };
    let left_out = |a: &PostAuthor, name: &str, at: i64| {
        a.kind == AUTHOR_OWNER && !person.only && span.has(at) && person.at_computer(name, at)
    };
    let mut tickets_done: HashSet<&str> = HashSet::new();
    // Lines another product or server wrote carry no stamp of ours, nor do an
    // older record's names.
    for (conv, line) in lines.iter().filter(|(_, l)| l.external.is_none() && l.imported.is_none() && !l.deleted) {
        let project = || conversations.get(conv).map(|c| c.project.clone());
        if let Some(a) = line.author.as_ref().filter(|a| matches!(a.kind.as_str(), AUTHOR_USER | AUTHOR_OWNER)) {
            found.named_from_start |= line.created_at <= start;
            if line.kind != "text" {
                // A card or a notice: no message of theirs.
            } else if let Some(id) = ticket::ticket_of(conv) {
                // The message that was the ticket's answer.
                let answer = tickets.get(id).filter(|t| (t.answered_at - line.created_at).abs() <= 1);
                found.answers_left_out |= answer.is_some() && left_out(a, owner_name(line), line.created_at);
                if let Some(t) = answer.filter(|t| theirs(a, line.created_at) && theirs(a, t.answered_at)) {
                    if tickets_done.insert(id) {
                        found.answers.push(Answer {
                            project: Some(t.project.clone()),
                            asked_at: t.asked_at,
                            at: t.answered_at,
                            decision: Decision::Answered,
                        });
                    }
                }
            } else if !conv.starts_with(PROJECT_PREFIX) {
                let computer = a.kind == AUTHOR_OWNER && by_hand(line) && person.at_computer(owner_name(line), line.created_at);
                if computer || (a.kind == AUTHOR_USER && theirs(a, line.created_at)) {
                    let to = conversations.get(conv).filter(|c| c.ticket.is_none()).map(|c| c.project.clone());
                    found.messages.push((line.created_at, to));
                    found.computer |= computer && span.has(line.created_at);
                }
            }
        }
        if let Some((by, at)) = answered_by(line) {
            found.answers_left_out |= left_out(by, by.name.as_deref().unwrap_or(super::who::OWNER_KEY), at);
            if theirs(by, at) {
                let decision = match decided.get(line.id.as_str()) {
                    Some(true) => Decision::Approved,
                    Some(false) => Decision::Declined,
                    None => Decision::Answered,
                };
                found.answers.push(Answer { project: project(), asked_at: line.created_at, at, decision });
            }
        }
        if let Some(a) = &line.approval {
            let decision = match a.status.as_str() {
                "approved" => Decision::Approved,
                "declined" => Decision::Declined,
                _ => continue,
            };
            if let Some(at) = a.answered_at.filter(|at| person.wrote(&a.person, *at)) {
                found.answers.push(Answer { project: project(), asked_at: line.created_at, at, decision });
            }
        }
    }
    for (login, to, at, delivered) in sent.from_logins {
        if delivered && person.wrote(&login, at) {
            found.messages.push((at, to));
        }
    }

    // An agent that was removed: the message counts, the agent isn't there.
    let there = |id: &mut Option<String>| *id = id.take().filter(|id| found.agents.contains_key(id));
    found.messages.iter_mut().for_each(|(_, to)| there(to));
    found.answers.iter_mut().for_each(|a| there(&mut a.project));
    found.cast = found
        .messages
        .iter()
        .filter(|(at, _)| span.has(*at))
        .filter_map(|(_, to)| to.clone())
        .chain(found.answers.iter().filter(|a| span.has(a.at)).filter_map(|a| a.project.clone()))
        .collect();

    found.shipped = kept("the Apps", crate::db::read(|c| apps(c, begin, span.until, &found.cast)));
    if admin {
        found.talk = Some(talk(sent.between, &found.cast));
        found.work = kept("the usage file", work(&found, begin, span.until));
    }
    Ok(Outcome::Found(Box::new(found)))
}

fn kept<T>(source: &str, read: Result<T, impl std::fmt::Display>) -> Option<T> {
    read.map_err(|e| unread(source, e)).ok()
}

/// Written in the app's message box: the command line posts as `thread`, and
/// widgets and browser notes say that it was them.
fn by_hand(line: &Stamped) -> bool {
    line.via.as_deref() == Some("compose") && line.widget.is_none() && line.design.is_none()
}

/// The owner's name on a line of the owner's connection: the login linked when
/// it was written, `owner` while none was.
fn owner_name(line: &Stamped) -> &str {
    line.author.as_ref().and_then(|a| a.name.as_deref()).unwrap_or(&line.from)
}

/// Who answered a card and when. A card dismissed or withdrawn has no answer.
fn answered_by(line: &Stamped) -> Option<(&PostAuthor, i64)> {
    let card: &StampedCard = line.choice.as_ref().or(line.secret.as_ref())?;
    if !matches!(card.status.as_str(), "answered" | "set") {
        return None;
    }
    Some((card.answered_by.as_ref()?, card.answered_at?))
}

fn talk(between: HashMap<(String, String), (i64, i64)>, cast: &HashSet<String>) -> Talk {
    let mut out = Talk::default();
    for ((a, b), (n, first)) in between {
        if a != b && cast.contains(&a) && cast.contains(&b) {
            let pair = if a < b { (a, b) } else { (b, a) };
            *out.pairs.entry(pair).or_default() += n;
            out.since = Some(out.since.map_or(first, |s| s.min(first)));
        }
    }
    out
}

/// The agents on this server, and when the oldest was made. Every login from
/// Member up sees them all today (`GET /cli/projects/list`); if that ever
/// differs by login, the ones this person can't see have to go here, before
/// anything is counted over them.
fn agents(conn: &Connection) -> rusqlite::Result<(HashMap<String, Agent>, Option<i64>)> {
    let mut st = conn.prepare(
        "SELECT p.id, p.name, p.path, p.created_at, r.project_id IS NOT NULL \
         FROM projects p LEFT JOIN agent_retirements r ON r.project_id = p.id",
    )?;
    let rows = st.query_map([], |r| {
        Ok((r.get::<_, String>(0)?, Agent { name: r.get(1)?, path: r.get(2)?, retired: r.get(4)? }, r.get::<_, i64>(3)?))
    })?;
    let (mut out, mut oldest) = (HashMap::new(), None);
    for row in rows {
        let (id, agent, made) = row?;
        if crate::db::AUDIT_SENTINEL_IDS.contains(&id.as_str()) {
            continue;
        }
        oldest = Some(oldest.map_or(made, |o: i64| o.min(made)));
        out.insert(id, agent);
    }
    Ok((out, oldest))
}

fn conversations(conn: &Connection) -> rusqlite::Result<HashMap<String, Conversation>> {
    let mut st = conn.prepare("SELECT conversation_id, project_id, ticket_id FROM overlay_conversations WHERE kind != 'project'")?;
    let rows = st.query_map([], |r| Ok((r.get(0)?, Conversation { project: r.get(1)?, ticket: r.get(2)? })))?;
    rows.collect()
}

/// The tickets that have an answer, by id.
fn tickets(conn: &Connection) -> rusqlite::Result<HashMap<String, Ticket>> {
    let mut st = conn.prepare("SELECT id, project_id, created_at, answered_at FROM feedback WHERE answered_at IS NOT NULL")?;
    let rows = st.query_map([], |r| Ok((r.get(0)?, Ticket { project: r.get(1)?, asked_at: r.get(2)?, answered_at: r.get(3)? })))?;
    rows.collect()
}

struct CardRow {
    card_id: Option<String>,
    /// The login's id; None: the owner token.
    login_id: Option<String>,
    /// Allowed or refused; None: an answer that is neither.
    yes: Option<bool>,
}

/// What people did with cards, as the card record says it: every row, so that
/// whoever only dismissed one is seen too.
fn card_decisions(conn: &Connection) -> rusqlite::Result<Vec<CardRow>> {
    let mut st = conn.prepare(
        "SELECT card_id, approver_kind, approver_id, CASE event WHEN 'answered' THEN decision ELSE '' END \
         FROM card_answers WHERE approver_kind IN ('login', 'owner_token')",
    )?;
    let rows = st.query_map([], |r| {
        let login = r.get::<_, String>(1)? == "login";
        let decision: String = r.get(3)?;
        Ok(CardRow {
            card_id: r.get(0)?,
            login_id: if login { Some(r.get(2)?) } else { None },
            yes: match decision.as_str() {
                "approved" | "approved_standing" | "accepted" | "signed" => Some(true),
                "denied" | "declined" => Some(false),
                _ => None,
            },
        })
    })?;
    rows.collect()
}

/// The delivery record, [`DELIVERY_PIECE`] rows a read: between agents from
/// `begin` to `until` (only for who may read the message log), and what people
/// sent under their own login, ever.
fn deliveries(begin: i64, until: i64, admin: bool) -> Result<Deliveries, String> {
    let mut out = Deliveries::default();
    let last: i64 = crate::db::read(|c| c.query_row("SELECT COALESCE(MAX(rowid), 0) FROM msg_deliveries", [], |r| r.get(0)))
        .map_err(|e| format!("the messages: {e}"))?;
    let mut after = 0;
    while after < last {
        crate::db::read(|c| delivery_piece(c, (begin, until), admin, after, &mut out)).map_err(|e| format!("the messages: {e}"))?;
        after += DELIVERY_PIECE;
    }
    Ok(out)
}

fn delivery_piece(conn: &Connection, when: (i64, i64), admin: bool, after: i64, out: &mut Deliveries) -> rusqlite::Result<()> {
    let to = after + DELIVERY_PIECE;
    if admin {
        let mut st = conn.prepare_cached(
            "SELECT sender_workspace_id, target_workspace_id, COUNT(*), MIN(at) FROM msg_deliveries \
             WHERE rowid > ?1 AND rowid <= ?2 AND via = 'passport' AND delivered = 1 AND at >= ?3 AND at < ?4 \
             AND sender_workspace_id IS NOT NULL AND target_workspace_id IS NOT NULL GROUP BY 1, 2",
        )?;
        let mut rows = st.query(params![after, to, when.0, when.1])?;
        while let Some(r) = rows.next()? {
            let (n, first): (i64, i64) = (r.get(2)?, r.get(3)?);
            let pair = out.between.entry((r.get(0)?, r.get(1)?)).or_insert((0, first));
            *pair = (pair.0 + n, pair.1.min(first));
        }
    }
    let mut st = conn.prepare_cached(
        "SELECT substr(actor, 6), target_workspace_id, at, delivered = 1 FROM msg_deliveries \
         WHERE rowid > ?1 AND rowid <= ?2 AND via = 'owner' AND actor LIKE 'user:%'",
    )?;
    let mut rows = st.query(params![after, to])?;
    while let Some(r) = rows.next()? {
        out.from_logins.push((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?));
    }
    Ok(())
}

/// One read of the delivery record, for the measurement.
#[cfg(test)]
pub(super) fn one_piece_for_test(span: &Span, after: i64) {
    crate::db::read(|c| delivery_piece(c, (span.from, span.until), true, after, &mut Deliveries::default())).expect("piece");
}

/// Apps their agents made from `begin` on that are online now, the releases
/// that went live since, what they published themselves and is online now, and
/// the first of any.
fn apps(conn: &Connection, begin: i64, until: i64, cast: &HashSet<String>) -> rusqlite::Result<Shipped> {
    use crate::deploy::store::{KIND_DEPLOY, STATE_PARKED, STATE_RUNNING};
    use crate::published_services::{CMD_APP_SENTINEL, DESIRED_RUNNING, EXPOSE_TUNNEL};
    let mut made = conn.prepare(
        "SELECT COUNT(*), MIN(created_at) FROM apps WHERE owner_workspace = ?1 AND created_at >= ?2 AND created_at < ?3 \
         AND state IN (?4, ?5) AND suspended_at IS NULL",
    )?;
    let mut live = conn.prepare(
        "SELECT COUNT(*), MIN(d.live_at) FROM deployments d JOIN apps a ON a.app_id = d.app_id \
         WHERE a.owner_workspace = ?1 AND d.kind = ?4 AND d.live_at >= ?2 AND d.live_at < ?3",
    )?;
    // Running, and open to the web: not an App's own service (its row there says
    // so, or the App does), nor a dev server.
    let mut published = conn.prepare(
        "SELECT COUNT(*), MIN(created_at) FROM published_services WHERE project_id = ?1 AND created_at >= ?2 AND created_at < ?3 \
         AND desired = ?4 AND pid IS NOT NULL AND expose = ?5 AND hostname_pending = 0 AND dev_mem_mb IS NULL \
         AND cmd != ?6 AND id NOT IN (SELECT service_id FROM apps)",
    )?;
    let mut out = Shipped::default();
    let two = |r: &rusqlite::Row<'_>| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<i64>>(1)?));
    for id in cast {
        let (apps, first_app) = made.query_row(params![id, begin, until, STATE_RUNNING, STATE_PARKED], two)?;
        let (releases, first_live) = live.query_row(params![id, begin, until, KIND_DEPLOY], two)?;
        let (pages, first_page) =
            published.query_row(params![id, begin, until, DESIRED_RUNNING, EXPOSE_TUNNEL, CMD_APP_SENTINEL], two)?;
        out.apps += apps;
        out.releases += releases;
        out.pages += pages;
        out.since = [out.since, first_app, first_live, first_page].into_iter().flatten().min();
    }
    Ok(out)
}

/// When their agents worked from `begin` on, from the usage file.
fn work(found: &Found, begin: i64, until: i64) -> Result<Work, String> {
    use crate::token_usage::{canonical_workspace, ledger_path, query};
    let path = ledger_path();
    let mut out = Work::default();
    if found.cast.is_empty() || !path.is_file() {
        return Ok(out);
    }
    // Every agent's folder is known, so a folder inside another agent's counts
    // for the right one.
    let folders: Vec<String> = found.agents.values().map(|a| a.path.clone()).collect();
    let known = query::known_sorted(&folders);
    let by_folder: HashMap<String, &String> = found.agents.iter().map(|(id, a)| (canonical_workspace(&a.path), id)).collect();
    let conn = crate::token_usage::open_reader(&path)?;
    let mut st = conn
        .prepare(
            "SELECT workspace_path, recorded_ms / ?3, COUNT(*), MIN(recorded_ms) FROM turns \
             WHERE recorded_ms >= ?1 AND recorded_ms < ?2 GROUP BY 1, 2",
        )
        .map_err(|e| e.to_string())?;
    let mut whose: HashMap<String, Option<&String>> = HashMap::new();
    let rows = st
        .query_map(params![begin * 1000, until * 1000, SLOT_MS], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?))
        })
        .map_err(|e| e.to_string())?;
    for row in rows {
        let (folder, slot, n, first) = row.map_err(|e| e.to_string())?;
        let id = *whose
            .entry(folder)
            .or_insert_with_key(|f| query::attribute(f, &known).and_then(|k| by_folder.get(&k).copied()));
        if let Some(id) = id.filter(|id| found.cast.contains(*id)) {
            *out.slots.entry(id.clone()).or_default().entry(slot * SLOT_MS).or_default() += n;
            out.since = Some(out.since.map_or(first / 1000, |s| s.min(first / 1000)));
        }
    }
    Ok(out)
}
