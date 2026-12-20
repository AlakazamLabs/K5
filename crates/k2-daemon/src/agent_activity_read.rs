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
/// The kinds of item, as `kind=` takes them.
pub const KINDS: &[&str] = &["change", "message", "job", "card", "vault", "event"];
/// The most rows read from one source for one answer, while a `kind=`
/// filter leaves too few.
const MAX_ASK: usize = 2_000;

/// Which part of the list an answer is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Window {
    /// From this time on (Unix ms).
    since: Option<i64>,
    /// Before this time, not at it (Unix ms): `before=` and `until=`, the
    /// earlier of the two.
    upto: Option<i64>,
    /// One kind of item only.
    kind: Option<&'static str>,
    /// `before=<at>:<id>`: only items after that one in the list's order
    /// (newest first, by `at` and then `id`).
    after: Option<(i64, String)>,
}

impl Window {
    fn has(&self, i: &Item) -> bool {
        self.in_time(i) && self.kind.is_none_or(|k| i.kind == k)
    }

    /// The item is inside the window's time and after its cursor, whatever
    /// its kind.
    fn in_time(&self, i: &Item) -> bool {
        self.upto.is_none_or(|u| i.at < u)
            && self.since.is_none_or(|s| i.at >= s)
            && self.after.as_ref().is_none_or(|(at, id)| i.at < *at || (i.at == *at && i.id.as_str() < id.as_str()))
    }

    /// Is the source of `kind` (before merging) read for a list of this kind?
    /// A change row turns into a message, a job or a card when that source has
    /// the thing it made, so a list of changes reads those too; and it tells
    /// which feed events it wrote.
    fn reads(&self, kind: &str) -> bool {
        match (self.kind, kind) {
            (None, _) => true,
            (Some(k), "change") => k != "vault",
            (Some(k), "message" | "job" | "card") => k == kind || k == "change",
            (Some(k), _) => k == kind,
        }
    }

    /// `since` for a table that keeps whole seconds.
    fn since_secs(&self) -> i64 {
        self.since.map_or(i64::MIN, |ms| ms.div_euclid(1000))
    }

    /// `upto` for a table that keeps whole seconds: a second whose start is
    /// before it.
    fn before_secs(&self) -> i64 {
        self.upto.map_or(i64::MAX, |ms| ms.div_euclid(1000) + i64::from(ms.rem_euclid(1000) != 0))
    }
}

/// One line of the list, from any source.
#[derive(Debug, Clone, Default, PartialEq)]
struct Item {
    at: i64,
    /// Which record it is, the source first (`c:` a change, `m:` a message,
    /// `j:` a compute job, `r:` a job run, `p:` a card, `e:` a feed event, `v:`
    /// a vault use): the order of items at the same millisecond.
    id: String,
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
    /// A switch's new value: `true` | `false`, else empty.
    value: String,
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
    // `before=<at>:<id>` (the answer's nextBefore): the item a page ended with,
    // its `at` in Unix milliseconds. Only digits before the first `:` make it
    // one; any other `before` is a time (`2026-12-11 16:00` has colons too).
    let after = match param(params, "before").and_then(|b| b.split_once(':')).filter(|(at, _)| !at.is_empty() && at.bytes().all(|b| b.is_ascii_digit())) {
        None => None,
        Some((at, id)) => match (at.parse::<i64>().ok().filter(|a| (0..=LAST_MS).contains(a)), !id.is_empty() && id.len() <= 200 && id.bytes().all(|b| b.is_ascii_graphic())) {
            (Some(at), true) => Some((at, id.to_string())),
            _ => return err("400 Bad Request", "usage", "before takes a time, or <at>:<id> as nextBefore gives it"),
        },
    };
    let mut times = [None, None, None];
    for (n, name) in ["since", "before", "until"].iter().enumerate() {
        if n == 1 {
            if let Some((at, _)) = &after {
                times[1] = Some(*at);
                continue;
            }
        }
        // `since` as v1 reads it; `before` and `until` take an item's `at` too.
        let read = |raw: &str| if n == 0 { since_of(raw) } else { time_of(raw) };
        times[n] = match param(params, name).map(read) {
            None => None,
            Some(Some(ms)) if (0..=LAST_MS).contains(&ms) => Some(ms),
            Some(_) => {
                return err(
                    "400 Bad Request",
                    "usage",
                    format!(
                        "{name} takes {}an age (30m, 2h, 1d), a UTC time (2026-12-11 16:00, 2026-12-11) or today, not '{}'",
                        if n == 0 { "" } else { "an item's at (Unix milliseconds), " },
                        param(params, name).unwrap_or_default()
                    ),
                )
            }
        };
    }
    let [since, before, until] = times;
    let kind = match param(params, "kind") {
        None => None,
        Some(k) => match KINDS.iter().find(|x| **x == k) {
            Some(k) => Some(*k),
            None => return err("400 Bad Request", "usage", format!("kind is one of {}, not '{k}'", KINDS.join(", "))),
        },
    };
    // With an item's id, `before` is that item, not a time to stop short of.
    let bound = if after.is_some() { None } else { before };
    let upto = match (bound, until) {
        (Some(b), Some(u)) => Some(b.min(u)),
        (b, u) => b.or(u),
    };
    // With an item's id the items at its very millisecond are read too, and
    // the id says which of them come after it.
    let upto = match &after {
        Some((at, _)) => Some(upto.map_or(*at + 1, |u| u.min(*at + 1))),
        None => upto,
    };
    let window = Window { since, upto, kind, after: after.clone() };
    // What was just done is in the list. A database that can't take it now
    // still answers with what it has.
    if let Err(e) = crate::agent_activity::flush() {
        k2_core::log_debug!("[agent-activity] a read without the newest rows: {e}");
    }
    match answer(agent.as_deref(), &window, limit).map(|mut v| {
        v["before"] = json!(before);
        v["beforeId"] = json!(after.as_ref().map(|(_, id)| id));
        v["until"] = json!(until);
        v["kind"] = json!(kind);
        v
    }) {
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

/// `since=` (Unix ms): today, Unix milliseconds (13 digits and up), or what
/// the message log's `--since` takes (whole seconds among them).
fn since_of(raw: &str) -> Option<i64> {
    if raw == "today" {
        return Some(midnight_ms());
    }
    if (13..=16).contains(&raw.len()) && raw.bytes().all(|b| b.is_ascii_digit()) {
        return raw.parse().ok();
    }
    parse_since(raw, chrono::Utc::now().timestamp()).map(|secs| secs.saturating_mul(1000))
}

/// `before=` and `until=` (Unix ms): an item's `at`, or what `since=` takes
/// (whole seconds among them).
fn time_of(raw: &str) -> Option<i64> {
    since_of(raw)
}

/// The latest time a list can be asked about: 9999-12-31, as RFC 3339 has it.
const LAST_MS: i64 = 253_402_300_799_999;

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

/// The items of `window`, newest first, at most `limit` and whether there
/// are more; and whether the vault couldn't be read. With a `kind=` that
/// leaves too few, every source is read again further back.
fn gather(agent: Option<&str>, window: &Window, limit: usize) -> Result<(Vec<Item>, bool, bool), String> {
    let mut ask = limit + 1;
    loop {
        let (changes, mut others, mut full, elsewhere) = k2_core::db::read(|conn| -> rusqlite::Result<_> {
            let mut full = false;
            let mut take = |v: Vec<Item>| {
                full |= v.len() >= ask;
                v
            };
            let changes: Vec<Item> = if window.reads("change") {
                take(store::list(conn, agent, window.since, window.upto, ask)?.into_iter().map(change).collect())
            } else {
                Vec::new()
            };
            let mut others = Vec::new();
            if window.reads("message") {
                others.extend(take(messages(conn, agent, window, ask)?));
            }
            if window.reads("job") {
                others.extend(take(compute_jobs(conn, agent, window, ask)?));
                others.extend(take(job_runs(conn, agent, window, ask)?));
            }
            if window.reads("card") {
                others.extend(take(cards(conn, agent, window, ask)?));
            }
            if window.reads("event") {
                others.extend(take(events(conn, agent, window, ask)?));
            }
            let mut elsewhere = elsewhere(conn, window, &changes, &others)?;
            let mut changes = changes;
            let known: std::collections::HashSet<String> = changes.iter().map(|c| c.id.clone()).collect();
            changes.extend(std::mem::take(&mut elsewhere.join).into_iter().filter(|c| !known.contains(&c.id)));
            Ok((changes, others, full, elsewhere))
        })
        .map_err(|e| format!("the activity records can't be read: {e}"))?;
        let mut vault_down = false;
        if window.reads("vault") {
            match vault_uses(agent, window, ask) {
                Some(v) => {
                    full |= v.len() >= ask;
                    others.extend(v);
                }
                None => vault_down = true,
            }
        }
        let mut items = merge(changes, others, &elsewhere);
        items.retain(|i| window.has(i));
        if items.len() > limit || !full || ask >= MAX_ASK {
            // More, where a page can go on from: never with no item to start at.
            let more = items.len() > limit || (full && ask >= MAX_ASK && !items.is_empty());
            items.truncate(limit);
            return Ok((items, more, vault_down));
        }
        ask = (ask * 4).min(MAX_ASK);
    }
}

fn answer(agent: Option<&str>, window: &Window, limit: usize) -> Result<Value, String> {
    let (items, more, vault_down) = gather(agent, window, limit)?;
    let unavailable: Vec<&str> = if vault_down { vec!["vault"] } else { Vec::new() };
    let started = k2_core::db::read(store::started_at).ok().flatten();
    let since = window.since;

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
                "id": i.id,
                "time": local_time(i.at),
                "kind": i.kind,
                "agent": who(&i.workspace_id),
                "session": session,
                "what": i.what,
                "target": i.target,
                "targetName": target_name(&i.what, &i.target, &i.value),
                "value": match i.value.as_str() { "true" => json!(true), "false" => json!(false), _ => Value::Null },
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
        "startedAt": started,
        "keptDays": KEEP_DAYS,
        "limit": limit,
        "more": more,
        "nextBefore": if more { items.last().map(|i| format!("{}:{}", i.at, i.id)) } else { None },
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
    // A terminal is a person's: its name is the login that opened it.
    let login = (kind == "terminal" && !name.is_empty()).then(|| name.clone());
    json!({ "id": i.session_id, "kind": kind, "name": name, "login": login })
}

/// The routes' verbs that set settings: their target is the settings' keys.
const SETTING_VERBS: &[&str] = &["workspace set", "settings update"];

/// What a person reads for a setting change's keys ("default model"), or, for
/// a switch turned on or off (`value`), the thing it turns ("the agent"); ""
/// for any other row.
fn target_name(what: &str, target: &str, value: &str) -> String {
    if !SETTING_VERBS.contains(&what) || target.is_empty() {
        return String::new();
    }
    if !value.is_empty() {
        return switch_name(target);
    }
    target.split(", ").map(setting_name).collect::<Vec<_>>().join(", ")
}

/// The thing a switch turns on or off, as "Turned off …" reads it.
fn switch_name(key: &str) -> String {
    const NAMED: &[(&str, &str)] = &[
        ("agent_enabled", "the agent"),
        ("pinned", "the pin"),
        ("heartbeat_enabled", "heartbeats"),
        ("worktree_mode", "worktrees"),
        ("use_session_stream", "the session stream"),
        ("allow_remote_instruct", "messages from agents on other servers"),
        ("dns_manage_enabled", "DNS changes by agents"),
        ("agents_can_create_connections", "connections made by agents"),
        ("api_skip_permissions", "skipping permission prompts in API sessions"),
        ("mobile_tab_enabled", "the mobile tab"),
    ];
    if let Some((_, n)) = NAMED.iter().find(|(k, _)| *k == key) {
        return (*n).to_string();
    }
    let words = setting_name(key);
    words.strip_suffix(" enabled").unwrap_or(&words).to_string()
}

/// A setting's name in words: the ones a person knows by another name, else
/// its key's words (`agent_mode`, `agentMode`: "agent mode").
fn setting_name(key: &str) -> String {
    const NAMED: &[(&str, &str)] = &[
        ("default_model", "default model"),
        ("defaultModel", "default model"),
        ("default_agent", "default agent"),
        ("defaultAgent", "default agent"),
        ("heartbeat_enabled", "heartbeats"),
        ("agent_enabled", "agent"),
        ("pinned", "pin"),
        ("use_session_stream", "session stream"),
        ("allow_remote_instruct", "messages from agents on other servers"),
        ("dns_manage_enabled", "DNS changes by agents"),
        ("agents_can_create_connections", "connections made by agents"),
        ("sandbox_fs_mode", "sandbox file mode"),
        ("api_skip_permissions", "API sessions' permission prompts"),
        ("mobile_tab_enabled", "mobile tab"),
    ];
    if let Some((_, n)) = NAMED.iter().find(|(k, _)| *k == key) {
        return (*n).to_string();
    }
    let mut out = String::new();
    for c in key.chars() {
        match c {
            '_' | '-' | '.' => out.push(' '),
            c if c.is_ascii_uppercase() => {
                if !out.is_empty() && !out.ends_with(' ') {
                    out.push(' ');
                }
                out.push(c.to_ascii_lowercase());
            }
            c => out.push(c),
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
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

/// [`Elsewhere`] for these items: which of the others' refs a change made
/// that isn't among `changes`, and the changes within a few seconds of the
/// feed events that aren't either.
fn elsewhere(conn: &Connection, window: &Window, changes: &[Item], others: &[Item]) -> rusqlite::Result<Elsewhere> {
    let here: std::collections::HashSet<(&str, &str)> = changes.iter().map(|c| (c.workspace_id.as_str(), c.reference.as_str())).collect();
    let refs: Vec<(String, String)> = others
        .iter()
        .filter(|o| o.kind != "event" && !o.reference.is_empty() && !here.contains(&(o.workspace_id.as_str(), o.reference.as_str())))
        .map(|o| (o.workspace_id.clone(), o.reference.clone()))
        .collect();
    // The change that made each: inside the window it is this page's (read
    // too, so the two are one item); outside it, the item was shown with it.
    let (mut made, mut join) = (std::collections::HashSet::new(), Vec::new());
    for row in store::changes_by_ref(conn, &refs)? {
        let c = change(row);
        if window.in_time(&c) {
            join.push(c);
        } else {
            made.insert((c.workspace_id.clone(), c.reference.clone()));
        }
    }
    // The changes within a few seconds of each feed event a change writes,
    // the events' times put together where they overlap.
    let mut spans: HashMap<&str, Vec<(i64, i64)>> = HashMap::new();
    for o in others.iter().filter(|o| o.kind == "event" && !written_by(&o.what).is_empty()) {
        spans.entry(o.workspace_id.as_str()).or_default().push((o.at - SAME_MOMENT_MS, o.at + SAME_MOMENT_MS));
    }
    let mut near = Vec::new();
    for (ws, mut v) in spans {
        v.sort();
        let mut merged: Vec<(i64, i64)> = Vec::new();
        for (lo, hi) in v {
            match merged.last_mut() {
                Some(last) if lo <= last.1 => last.1 = last.1.max(hi),
                _ => merged.push((lo, hi)),
            }
        }
        for (lo, hi) in merged {
            near.extend(store::list(conn, Some(ws), Some(lo), Some(hi + 1), NEAR_MAX)?.into_iter().map(change));
        }
    }
    Ok(Elsewhere { made, near, join })
}

/// The most changes read around one feed event's few seconds.
const NEAR_MAX: usize = 200;

/// What the changes of other pages say about this page's items: the (workspace,
/// ref) pairs a change made, and the changes near this page's feed events.
#[derive(Debug, Default)]
struct Elsewhere {
    made: std::collections::HashSet<(String, String)>,
    near: Vec<Item>,
    /// Changes in the window that made one of the page's items, read by ref.
    join: Vec<Item>,
}

/// One list, newest first, by `at` then `id`. A change whose ref names a
/// message, a job or a card takes that item's kind and state, and the item
/// itself goes; so does one whose change is on another page
/// (`elsewhere.made`), and a feed event written by a change (on this page or
/// near it). Linear in the items (a feed event looks up its workspace's
/// changes by time).
fn merge(mut changes: Vec<Item>, others: Vec<Item>, elsewhere: &Elsewhere) -> Vec<Item> {
    let by_ref: HashMap<(String, String), usize> = changes
        .iter()
        .enumerate()
        .filter(|(_, c)| !c.reference.is_empty())
        .map(|(n, c)| ((c.workspace_id.clone(), c.reference.clone()), n))
        .collect();
    // Each workspace's changes by time, for the feed events.
    let mut told_by: HashMap<String, Vec<(i64, String)>> = HashMap::new();
    for c in changes.iter().chain(&elsewhere.near) {
        told_by.entry(c.workspace_id.clone()).or_default().push((c.at, c.what.clone()));
    }
    for v in told_by.values_mut() {
        v.sort();
    }
    let mut kept: Vec<Item> = Vec::new();
    for o in others {
        if o.kind == "event" {
            let verbs = written_by(&o.what);
            let told = !verbs.is_empty()
                && told_by.get(&o.workspace_id).is_some_and(|v| {
                    let from = v.partition_point(|(at, _)| *at < o.at - SAME_MOMENT_MS);
                    v[from..].iter().take_while(|(at, _)| *at <= o.at + SAME_MOMENT_MS).any(|(_, what)| {
                        verbs.iter().any(|w| what == w || what.strip_prefix(w).is_some_and(|r| r.starts_with(' ')))
                    })
                });
            if !told {
                kept.push(o);
            }
            continue;
        }
        let key = (o.workspace_id.clone(), o.reference.clone());
        match by_ref.get(&key).map(|n| &mut changes[*n]) {
            Some(c) => {
                c.kind = o.kind;
                c.state = o.state;
                if !o.target.is_empty() {
                    c.target = o.target;
                }
            }
            None if !o.reference.is_empty() && elsewhere.made.contains(&key) => {}
            None => kept.push(o),
        }
    }
    changes.append(&mut kept);
    changes.sort_by(|a, b| (b.at, &b.id).cmp(&(a.at, &a.id)));
    changes
}

// ── the sources ──────────────────────────────────────────────────────

/// The changes that are a message: their target is who it went to.
const MESSAGES: &[&str] = &["msg", "project msg", "thread post", "thread ask"];

fn change(r: Row) -> Item {
    Item {
        at: r.at,
        id: format!("c:{:020}", r.id),
        value: r.value,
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

fn messages(conn: &Connection, agent: Option<&str>, w: &Window, n: usize) -> rusqlite::Result<Vec<Item>> {
    // Each workspace's name read once.
    let mut names: HashMap<String, String> = HashMap::new();
    Ok(deliveries::sent(conn, agent, w.since_secs(), w.before_secs(), n)?
        .into_iter()
        .map(|d| {
            let path = d.target.is_empty() || d.target.starts_with('/') || d.target_workspace_id.as_deref() == Some(d.target.as_str());
            let to = match &d.target_workspace_id {
                Some(ws) if path => names
                    .entry(ws.clone())
                    .or_insert_with(|| k2_core::workspace_session_handles::workspace_address_name(conn, ws).unwrap_or_else(|_| ws.clone()))
                    .clone(),
                _ => d.target.clone(),
            };
            Item {
                at: d.at * 1000,
                id: format!("m:{}", d.id),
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

fn compute_jobs(conn: &Connection, agent: Option<&str>, w: &Window, n: usize) -> rusqlite::Result<Vec<Item>> {
    // Each node's name read once.
    let mut nodes: HashMap<String, String> = HashMap::new();
    Ok(compute::store::jobs_between(conn, agent, w.since_secs(), w.before_secs(), n)?
        .into_iter()
        .map(|j| Item {
            at: j.created_at * 1000,
            id: format!("j:{}", j.id),
            session_id: j.session_id.clone().unwrap_or_default(),
            kind: "job",
            what: "compute run".into(),
            target: nodes.entry(j.node_id.clone()).or_insert_with(|| compute::store::node_by_id(conn, &j.node_id).map(|n| n.name).unwrap_or_default()).clone(),
            state: compute::result::shown_state(&j).to_string(),
            workspace_id: j.workspace_id,
            reference: j.id,
            ..Item::default()
        })
        .collect())
}

/// Runs somebody started by hand; a job's own schedule is not something the
/// agent did.
fn job_runs(conn: &Connection, agent: Option<&str>, w: &Window, n: usize) -> rusqlite::Result<Vec<Item>> {
    let mut st = conn.prepare(
        "SELECT r.id, j.name, j.workspace_id, r.started_at, r.outcome FROM job_runs r JOIN jobs j ON j.id = r.job_id \
         WHERE r.trigger != 'schedule' AND (?1 IS NULL OR j.workspace_id = ?1) AND r.started_at >= ?2 AND (?4 IS NULL OR r.started_at < ?4) ORDER BY r.started_at DESC, r.id DESC LIMIT ?3",
    )?;
    let from = w.since.map(rfc3339).unwrap_or_default();
    let before = w.upto.map(|_| rfc3339(w.before_secs().saturating_mul(1000)));
    let rows = st.query_map(params![agent, from, n as i64, before], |r| {
        let started: String = r.get(3)?;
        let run: String = r.get(0)?;
        Ok(Item {
            at: ms_of(&started),
            id: format!("r:{run}"),
            reference: run,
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

fn cards(conn: &Connection, agent: Option<&str>, w: &Window, n: usize) -> rusqlite::Result<Vec<Item>> {
    let mut st = conn.prepare(
        "SELECT COALESCE(held_ref, id), workspace_id, session_id, action, state, created_at, id FROM permission_requests \
         WHERE (?1 IS NULL OR workspace_id = ?1) AND created_at >= ?2 AND created_at < ?4 ORDER BY created_at DESC, id DESC LIMIT ?3",
    )?;
    let rows = st.query_map(params![agent, w.since_secs(), n as i64, w.before_secs()], |r| {
        Ok(Item {
            id: format!("p:{}", r.get::<_, String>(6)?),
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
fn events(conn: &Connection, agent: Option<&str>, w: &Window, n: usize) -> rusqlite::Result<Vec<Item>> {
    // The event's name only: a summary can be a message's or a status's own
    // words, an error's text (awareness signals, older message events,
    // heartbeat errors). The feed's placeholder workspaces are nobody's.
    let mut st = conn.prepare(
        "SELECT project_id, event_type, created_at, rowid FROM activity_feed \
         WHERE (?1 IS NULL OR project_id = ?1) AND project_id NOT IN ('_orphan', '_broadcast') \
         AND event_type NOT LIKE 'message.%' AND event_type != 'checkin' AND created_at >= ?2 AND created_at < ?4 \
         ORDER BY created_at DESC, rowid DESC LIMIT ?3",
    )?;
    let rows = st.query_map(params![agent, w.since_secs(), n as i64, w.before_secs()], |r| {
        let what: String = r.get(1)?;
        Ok(Item {
            id: format!("e:{:020}", r.get::<_, i64>(3)?),
            workspace_id: r.get(0)?,
            what: what.chars().take(64).collect(),
            at: r.get::<_, i64>(2)? * 1000,
            kind: "event",
            ..Item::default()
        })
    })?;
    rows.collect()
}

/// What the agent's sessions, jobs and compute runs did with the vault;
/// `None` when the vault isn't open.
fn vault_uses(agent: Option<&str>, w: &Window, n: usize) -> Option<Vec<Item>> {
    let vault = crate::vault::get().ok()?;
    vault.flush_rollups();
    let before = w.upto.map(|_| rfc3339(w.before_secs().saturating_mul(1000)));
    let rows = vault.audit_by_agent(agent, w.since.map(rfc3339).as_deref(), before.as_deref(), n).ok()?;
    Some(
        rows.into_iter()
            .filter_map(|(r, name)| {
                let (by, from) = r.actor.split_once(':')?;
                let (ws, rest) = from.split_once('/').unwrap_or((from, ""));
                let session = if matches!(by, "agent" | "session") { rest } else { "" };
                Some(Item {
                    at: ms_of(&r.ts),
                    id: format!("v:{:020}", r.seq),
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
