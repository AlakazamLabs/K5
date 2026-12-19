//! `GET /cli/agent-activity` — `k5 activity --agent <name>`: what one agent
//! did, or every agent on this server, newest first, in one list.
//!
//! Merged when it is read, from records that each stay where they are: the
//! changes the agent made ([`crate::agent_activity`]), the messages it sent
//! (to whom, never the text), its compute jobs and hand-started job runs,
//! the permission cards it asked for, the vault secrets it used (the name,
//! never the value), and its workspace's activity feed. A change that made
//! one of those (a message, a job, a card) is one item with both halves.
//!
//! Whose: a session's passport reads its own workspace's only, whatever the
//! request names. The owner token and Admin logins read any agent's, or all
//! (`all=1`). A login below Admin is refused.

use std::collections::HashMap;

use k2_core::agent_activity::{self as store, Row, KEEP_DAYS, RIGHTS_OWN, RIGHTS_OWNER};
use k2_core::hire::deliveries;
use k2_core::{cli_name, compute};
use rusqlite::{params, Connection};
use serde_json::{json, Value};

use crate::caller_who::Who;
use crate::cli_response::CliResponse;
use crate::msg_log::{err, param, parse_since, resolve_ws};

pub const PATH: &str = "/cli/agent-activity";
pub const DEFAULT_LIMIT: usize = 50;
pub const MAX_LIMIT: usize = 500;

/// One line of the list, from any source.
#[derive(Debug, Clone, Default, PartialEq)]
struct Item {
    at: i64,
    workspace_id: String,
    session_id: String,
    session: Option<(String, String)>,
    kind: &'static str,
    what: String,
    target: String,
    acted_for: String,
    reference: String,
    state: String,
    rights: Option<String>,
    proof: Option<String>,
    server: String,
}

pub fn handle(who: &Who, is_post: bool, params: &HashMap<String, String>) -> CliResponse {
    if is_post {
        return CliResponse::method_not_allowed();
    }
    let all = matches!(param(params, "all"), Some("1" | "true"));
    let agent = match whose(who, all, param(params, "agent"), param(params, "project")) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let limit = match param(params, "limit").map(str::parse::<usize>) {
        None => DEFAULT_LIMIT,
        Some(Ok(n)) if (1..=MAX_LIMIT).contains(&n) => n,
        Some(_) => return err("400 Bad Request", "usage", format!("--limit is a number from 1 to {MAX_LIMIT}")),
    };
    let since = match param(params, "since") {
        None => None,
        Some("today") => Some(midnight_ms()),
        Some(raw) => match parse_since(raw, chrono::Utc::now().timestamp()) {
            Some(secs) => Some(secs.saturating_mul(1000)),
            None => {
                return err(
                    "400 Bad Request",
                    "usage",
                    format!("--since takes an age (30m, 2h, 1d), a UTC time (2026-12-11 16:00, 2026-12-11) or today, not '{raw}'"),
                )
            }
        },
    };
    // What was just done is in the list. A database that can't take it now
    // still answers with what it has.
    if let Err(e) = crate::agent_activity::flush() {
        k2_core::log_debug!("[agent-activity] a read without the newest rows: {e}");
    }
    match answer(agent.as_deref(), since, limit) {
        Ok(v) => CliResponse::ok_json(v.to_string()),
        Err(e) => err("500 Internal Server Error", "internal", e),
    }
}

/// Whose activity this caller reads: `Some(workspace id)`, or `None` for
/// every agent's.
fn whose(who: &Who, all: bool, named: Option<&str>, folder: Option<&str>) -> Result<Option<String>, CliResponse> {
    if let Some((own, session)) = who.passport() {
        // Its workspace by any name, or the name its own records carry.
        let own_name = || crate::session_token::principal_for_session(session).map(|p| p.agent_address);
        let other = named.is_some_and(|t| t != own && resolve_ws(t).as_deref() != Some(own) && own_name().as_deref() != Some(t));
        if all || other {
            return Err(err(
                "403 Forbidden",
                "forbidden",
                format!("an agent reads its own activity only: {} activity --agent <its own name>", cli_name!()),
            ));
        }
        return Ok(Some(own.to_string()));
    }
    if matches!(who, Who::Invalid | Who::Wrong) {
        return Err(CliResponse::forbidden());
    }
    if !who.is_admin() {
        return Err(err("403 Forbidden", "forbidden", "what an agent did is read by the agent itself, the owner or an Admin"));
    }
    if all {
        return Ok(None);
    }
    match named {
        Some(t) => resolve_ws(t).map(Some).ok_or_else(|| {
            err(
                "404 Not Found",
                "not_found",
                format!("no agent '{t}' on this server ({} connections list names them)", cli_name!()),
            )
        }),
        None => folder.and_then(resolve_ws).map(Some).ok_or_else(|| {
            err("400 Bad Request", "usage", format!("name the agent: {0} activity --agent <name>, or {0} activity --all", cli_name!()))
        }),
    }
}

/// Today's start by this server's clock.
fn midnight_ms() -> i64 {
    use chrono::{Local, NaiveTime, TimeZone};
    let day = Local::now().date_naive().and_time(NaiveTime::MIN);
    // A day whose midnight a clock change skips starts at the next hour.
    Local.from_local_datetime(&day).earliest().or_else(|| Local.from_local_datetime(&(day + chrono::Duration::hours(1))).earliest()).map_or(0, |t| t.timestamp_millis())
}

fn local_time(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|t| t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_default()
}

fn answer(agent: Option<&str>, since: Option<i64>, limit: usize) -> Result<Value, String> {
    let ask = limit + 1;
    let (changes, mut others) = k2_core::db::read(|conn| -> rusqlite::Result<_> {
        let changes: Vec<Item> = store::list(conn, agent, since, ask)?.into_iter().map(change).collect();
        let mut others = messages(conn, agent, since, ask)?;
        others.extend(compute_jobs(conn, agent, since, ask)?);
        others.extend(job_runs(conn, agent, since, ask)?);
        others.extend(cards(conn, agent, since, ask)?);
        others.extend(events(conn, agent, since, ask)?);
        Ok((changes, others))
    })
    .map_err(|e| format!("the activity records can't be read: {e}"))?;
    let mut unavailable: Vec<&str> = Vec::new();
    match vault_uses(agent, since, ask) {
        Some(v) => others.extend(v),
        None => unavailable.push("vault"),
    }
    let mut items = merge(changes, others);
    let more = items.len() > limit;
    items.truncate(limit);

    let mut handles: HashMap<String, String> = HashMap::new();
    let mut who = |id: &str| {
        let handle = handles.entry(id.to_string()).or_insert_with(|| crate::caller_who::ws_handle(id)).clone();
        json!({ "id": id, "handle": handle })
    };
    let here = crate::agent_activity::server_address();
    let shown: Vec<Value> = items
        .iter()
        .map(|i| {
            let session = session_of(i, &items);
            json!({
                "at": i.at,
                "time": local_time(i.at),
                "kind": i.kind,
                "agent": who(&i.workspace_id),
                "session": session,
                "what": i.what,
                "target": i.target,
                "for": i.acted_for,
                "ref": i.reference,
                "state": i.state,
                "rights": i.rights,
                "proof": i.proof,
                "server": if i.server.is_empty() { &here } else { &i.server },
            })
        })
        .collect();
    Ok(json!({
        "ok": true,
        "server": here,
        "agent": agent.map(&mut who),
        "since": since,
        "sinceTime": since.map(local_time),
        "keptDays": KEEP_DAYS,
        "limit": limit,
        "more": more,
        "unavailable": unavailable,
        "items": shown,
    }))
}

/// The session on an item: its kind and name as its change row has them,
/// else as another item of the same session does, else as it runs now.
fn session_of(i: &Item, items: &[Item]) -> Value {
    if i.session_id.is_empty() {
        return Value::Null;
    }
    let known = i.session.clone().or_else(|| items.iter().find(|o| o.session_id == i.session_id).and_then(|o| o.session.clone()));
    let (kind, name) = known.unwrap_or_else(|| crate::agent_activity::live_session_name(&i.workspace_id, &i.session_id));
    json!({ "id": i.session_id, "kind": kind, "name": name })
}

// ── merging ──────────────────────────────────────────────────────────

/// A feed event a change row already tells: the verbs that write it.
fn written_by(event: &str) -> &'static [&'static str] {
    match event {
        "task.done" | "task.blocked" => &["done"],
        "status" => &["status"],
        "reserve" => &["reserve"],
        "release" => &["release"],
        "review.approved" => &["review approve"],
        "review.rejected" => &["review reject"],
        "review.changes-requested" => &["review feedback"],
        "connection.created" | "connection.removed" => &["connections", "relations create", "relations delete"],
        "heartbeat.restarted" => &["heartbeat restart"],
        _ => &[],
    }
}

/// How far apart a feed event (whole seconds, before the answer) and its
/// change row can be.
const SAME_MOMENT_MS: i64 = 4_000;

/// One list, newest first. A change whose id names a message, a job or a
/// card takes that item's kind and state, and the item itself goes; a feed
/// event written by a change that is in the list goes too.
fn merge(mut changes: Vec<Item>, others: Vec<Item>) -> Vec<Item> {
    let by_ref: HashMap<String, usize> =
        changes.iter().enumerate().filter(|(_, c)| !c.reference.is_empty()).map(|(n, c)| (c.reference.clone(), n)).collect();
    let mut kept: Vec<Item> = Vec::new();
    for o in others {
        if o.kind == "event" {
            let verbs = written_by(&o.what);
            let told = changes.iter().any(|c| {
                c.workspace_id == o.workspace_id
                    && verbs.iter().any(|v| c.what == *v || c.what.strip_prefix(v).is_some_and(|r| r.starts_with(' ')))
                    && (c.at - o.at).abs() <= SAME_MOMENT_MS
            });
            if !told {
                kept.push(o);
            }
            continue;
        }
        match by_ref.get(&o.reference).map(|n| &mut changes[*n]) {
            Some(c) => {
                c.kind = o.kind;
                c.state = o.state;
                if !o.target.is_empty() {
                    c.target = o.target;
                }
            }
            None => kept.push(o),
        }
    }
    changes.append(&mut kept);
    changes.sort_by_key(|i| std::cmp::Reverse(i.at));
    changes
}

// ── the sources ──────────────────────────────────────────────────────

/// The changes that are a message: their target is who it went to.
const MESSAGES: &[&str] = &["msg", "project msg", "thread post", "thread ask"];

fn change(r: Row) -> Item {
    Item {
        at: r.at,
        workspace_id: r.workspace_id,
        session_id: r.session_id,
        session: (!r.session_kind.is_empty()).then_some((r.session_kind, r.session_name)),
        kind: if MESSAGES.contains(&r.what.as_str()) { "message" } else { "change" },
        what: r.what,
        target: r.target,
        acted_for: r.acted_for,
        reference: r.reference,
        state: String::new(),
        rights: Some(if r.rights == RIGHTS_OWNER { RIGHTS_OWNER } else { RIGHTS_OWN }.to_string()),
        proof: Some(r.proof),
        server: r.server,
    }
}

/// `--since` for a table that keeps whole seconds.
fn secs(since: Option<i64>) -> i64 {
    since.map_or(i64::MIN, |ms| ms.div_euclid(1000))
}

fn messages(conn: &Connection, agent: Option<&str>, since: Option<i64>, n: usize) -> rusqlite::Result<Vec<Item>> {
    Ok(deliveries::sent(conn, agent, secs(since), n)?
        .into_iter()
        .map(|d| {
            let path = d.target.is_empty() || d.target.starts_with('/') || d.target_workspace_id.as_deref() == Some(d.target.as_str());
            let to = match &d.target_workspace_id {
                Some(ws) if path => k2_core::workspace_session_handles::workspace_address_name(conn, ws).unwrap_or_else(|_| ws.clone()),
                _ => d.target.clone(),
            };
            Item {
                at: d.at * 1000,
                state: deliveries::state_of(&d),
                workspace_id: d.sender_workspace_id.unwrap_or_default(),
                kind: "message",
                what: "msg".into(),
                target: to,
                reference: d.id,
                ..Item::default()
            }
        })
        .collect())
}

fn compute_jobs(conn: &Connection, agent: Option<&str>, since: Option<i64>, n: usize) -> rusqlite::Result<Vec<Item>> {
    let filter = compute::store::JobFilter { node_id: None, workspace_id: agent, state: None, session_id: None, limit: n as i64, tier: None, tag: None };
    let from = secs(since);
    Ok(compute::store::list_jobs(conn, &filter)
        .into_iter()
        .filter(|j| j.created_at >= from)
        .map(|j| Item {
            at: j.created_at * 1000,
            session_id: j.session_id.clone().unwrap_or_default(),
            kind: "job",
            what: "compute run".into(),
            target: compute::store::node_by_id(conn, &j.node_id).map(|n| n.name).unwrap_or_default(),
            state: compute::result::shown_state(&j).to_string(),
            workspace_id: j.workspace_id,
            reference: j.id,
            ..Item::default()
        })
        .collect())
}

/// Runs somebody started by hand; a job's own schedule is not something the
/// agent did.
fn job_runs(conn: &Connection, agent: Option<&str>, since: Option<i64>, n: usize) -> rusqlite::Result<Vec<Item>> {
    let mut st = conn.prepare(
        "SELECT r.id, j.name, j.workspace_id, r.started_at, r.outcome FROM job_runs r JOIN jobs j ON j.id = r.job_id \
         WHERE r.trigger != 'schedule' AND (?1 IS NULL OR j.workspace_id = ?1) AND r.started_at >= ?2 ORDER BY r.started_at DESC LIMIT ?3",
    )?;
    let from = since.map(rfc3339).unwrap_or_default();
    let rows = st.query_map(params![agent, from, n as i64], |r| {
        let started: String = r.get(3)?;
        Ok(Item {
            at: ms_of(&started),
            reference: r.get(0)?,
            target: r.get(1)?,
            workspace_id: r.get(2)?,
            state: r.get(4)?,
            kind: "job",
            what: "jobs run".into(),
            ..Item::default()
        })
    })?;
    rows.collect()
}

fn cards(conn: &Connection, agent: Option<&str>, since: Option<i64>, n: usize) -> rusqlite::Result<Vec<Item>> {
    let mut st = conn.prepare(
        "SELECT COALESCE(held_ref, id), workspace_id, session_id, action, state, created_at FROM permission_requests \
         WHERE (?1 IS NULL OR workspace_id = ?1) AND created_at >= ?2 ORDER BY created_at DESC LIMIT ?3",
    )?;
    let rows = st.query_map(params![agent, secs(since), n as i64], |r| {
        Ok(Item {
            reference: r.get(0)?,
            workspace_id: r.get(1)?,
            session_id: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
            target: r.get(3)?,
            state: r.get(4)?,
            at: r.get::<_, i64>(5)? * 1000,
            kind: "card",
            what: "permission request".into(),
            ..Item::default()
        })
    })?;
    rows.collect()
}

/// The workspace's activity feed. Messages are in the list from their own
/// record; a status line is the agent's own words, so only that it set one.
fn events(conn: &Connection, agent: Option<&str>, since: Option<i64>, n: usize) -> rusqlite::Result<Vec<Item>> {
    let mut st = conn.prepare(
        "SELECT project_id, event_type, CASE event_type WHEN 'status' THEN '' ELSE COALESCE(summary, '') END, created_at FROM activity_feed \
         WHERE (?1 IS NULL OR project_id = ?1) AND event_type NOT LIKE 'message.%' AND event_type != 'checkin' AND created_at >= ?2 \
         ORDER BY created_at DESC LIMIT ?3",
    )?;
    let rows = st.query_map(params![agent, secs(since), n as i64], |r| {
        let summary: String = r.get(2)?;
        Ok(Item {
            workspace_id: r.get(0)?,
            what: r.get(1)?,
            target: summary.lines().next().unwrap_or("").chars().take(200).collect(),
            at: r.get::<_, i64>(3)? * 1000,
            kind: "event",
            ..Item::default()
        })
    })?;
    rows.collect()
}

/// What the agent's sessions, jobs and compute runs did with the vault;
/// `None` when the vault isn't open.
fn vault_uses(agent: Option<&str>, since: Option<i64>, n: usize) -> Option<Vec<Item>> {
    let vault = crate::vault::get().ok()?;
    vault.flush_rollups();
    let rows = vault.audit_by_agent(agent, since.map(rfc3339).as_deref(), n).ok()?;
    Some(
        rows.into_iter()
            .filter_map(|(r, name)| {
                let (by, from) = r.actor.split_once(':')?;
                let (ws, rest) = from.split_once('/').unwrap_or((from, ""));
                let session = if matches!(by, "agent" | "session") { rest } else { "" };
                Some(Item {
                    at: ms_of(&r.ts),
                    workspace_id: ws.to_string(),
                    session_id: session.to_string(),
                    kind: "vault",
                    what: format!("vault {}", r.action.replace('_', "-")),
                    target: name.unwrap_or_default(),
                    state: if r.count > 1 { format!("{} x{}", r.outcome, r.count) } else { r.outcome },
                    ..Item::default()
                })
            })
            .collect(),
    )
}

fn rfc3339(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms).map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)).unwrap_or_default()
}

fn ms_of(ts: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(ts).map_or(0, |t| t.timestamp_millis())
}

#[cfg(test)]
#[path = "agent_activity_read_tests.rs"]
mod tests;
