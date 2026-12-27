//! What an admin agent did, in the server's own plain words:
//! `GET /cli/admin-agent/history` for the Owner's page, and the same words
//! for the daily summary, the notices, a rule and an undo.
//!
//! The words never contain the agent's own text: its reason is a field of
//! its own (`why`), cut and stripped of control characters. Looking back
//! works while the server's switch is off, and for an agent that is no
//! admin agent any more.

use k2_core::admin_agent::{self as core, codes, kind, Action, Rule, Scope};
use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
use serde_json::{json, Value};

use super::act::code;
use super::routes::{Request, Who};
use super::questions::record;
use super::{undo, Refusal};
use crate::cli_response::CliResponse;

/// Where people find [`HISTORY`](super::routes::HISTORY).
pub(crate) fn place() -> String {
    format!("{} → \u{201c}What it did\u{201d}", settings_place())
}

/// The Admin Agent's own page.
pub(crate) fn settings_place() -> String {
    format!("Settings → Access → Permission Cards → \u{201c}{PRODUCT_NAME} Admin Agent\u{201d}")
}

/// How a person undoes a switch's change.
pub(crate) fn undo_line(id: i64) -> String {
    format!("Undo it: `{CLI_NAME} admin-agent undo {id}` from a terminal of your own, or set it back in the agent's own settings.")
}

/// How a person sets back a step that has no undo of its own: by hand, where
/// it is set.
pub(crate) fn by_hand_line(where_: &str) -> String {
    format!("This can't be undone with one command: a person sets it back in {where_}.")
}

pub(crate) fn clean(name: &str) -> String {
    let n: String = crate::overlay_routes::strip_untrusted_controls(name).chars().filter(|c| !c.is_control()).take(80).collect();
    n.trim().to_string()
}

/// An agent's name: now, else as a step wrote it down, else the last one
/// known here.
pub(crate) fn agent_name(id: &str, written: Option<&str>) -> String {
    let id = id.trim();
    if id.is_empty() {
        return "a new agent".into();
    }
    // A hire that was refused names the folder it wanted.
    if id.contains(['/', '\\']) {
        let last = clean(id.rsplit(['/', '\\']).next().unwrap_or(""));
        return if last.is_empty() { "a new agent".into() } else { last };
    }
    let known = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let now = conn.query_row("SELECT name FROM projects WHERE id = ?1", [id], |r| r.get::<_, String>(0)).ok();
        now.filter(|n| !n.trim().is_empty()).or_else(|| written.map(str::to_string)).or_else(|| core::last_known_name(&conn, id))
    };
    known.map(|n| clean(&n)).filter(|n| !n.is_empty()).unwrap_or_else(|| "a removed agent".into())
}

/// A switch as Settings names it, without "Let this agent".
pub(crate) fn switch_words(switch: &str, core_name: Option<&str>) -> String {
    let label = crate::agent_access::label(switch, core_name).unwrap_or_else(|| {
        match switch {
            "permission_cards" => "Ask for permission",
            "general_cards" => "Ask its own person",
            "sim" => "Allow mobile devices",
            "desktop" => "Allow a virtual desktop",
            "chat_refresh" => "Refresh its Primary",
            "gardens_manage" => "Manage Gardens and data sources",
            "chat_manage" => "Manage chat and voice rooms",
            "compute_manage" => "Manage compute nodes",
            "org_chart_manage" => "Manage the org chart",
            "voice_transcripts" => "Read call transcripts",
            "app_review" => "Its Apps wait for a review",
            "app_core" => "What its Apps may use",
            "db_upgrade" => "Manage Postgres versions",
            "apps_manage" => "Build and run Apps (Beta)",
            "apps_open" => "Publish open Apps",
            "fence" => "Folder fence (Beta)",
            other => other,
        }
        .to_string()
    });
    let short = label.strip_prefix("Let this agent ").unwrap_or(&label);
    let mut c = short.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// The switch a step's writer changes, as `set` names it.
pub(crate) fn switch_of(writer: &str) -> Option<&str> {
    core::SET_SWITCHES.iter().find(|(_, w)| *w == writer).map(|(s, _)| *s).or_else(|| writer.strip_prefix("access:"))
}

pub(crate) fn target_name(s: &Action) -> String {
    agent_name(&s.target, s.facts.target_name.as_deref())
}

fn other_name(s: &Action) -> String {
    match s.detail.as_deref() {
        Some(id) => agent_name(id, s.facts.other_name.as_deref()),
        None => "another agent".into(),
    }
}

/// What a step is, said twice: done ("Retired bee"), and as something asked
/// for ("retire bee").
fn phrases(s: &Action) -> (String, String) {
    if let Some(said) = record::phrases(s) {
        return said;
    }
    let who = target_name(s);
    let on = s.value.unwrap_or(s.kind != kind::TIGHTEN);
    let both = |done: &str, ask: &str| (done.to_string(), ask.to_string());
    if s.kind == "burst" {
        return both(
            &format!("Made too many changes too fast, so {PRODUCT_NAME} turned Admin Agents off for this server"),
            &format!("make too many changes too fast, so {PRODUCT_NAME} turned Admin Agents off for this server"),
        );
    }
    if let Some(switch) = switch_of(&s.writer) {
        let label = switch_words(switch, s.detail.as_deref());
        let way = if on { "on" } else { "off" };
        return (format!("Turned {way} \u{201c}{label}\u{201d} for {who}"), format!("turn {way} \u{201c}{label}\u{201d} for {who}"));
    }
    match s.writer.as_str() {
        // A pause turns its heartbeats off and stops its chat.
        core::PAUSE => (format!("Paused {who}'s heartbeats and its chat"), format!("pause {who}'s heartbeats and its chat")),
        core::RESUME => (format!("Turned {who}'s heartbeats on again"), format!("turn {who}'s heartbeats on again")),
        "chat.refresh-other" => (format!("Started {who}'s chat again"), format!("start {who}'s chat again")),
        "agent.hire" => (format!("Hired {who}, with no permissions"), format!("hire {who}")),
        "agent.retire" => match s.detail.as_deref() {
            Some(undo::REMOVED) => (format!("Took {who} off this server; its folder is in the archive"), format!("take {who} off this server")),
            Some(undo::BROUGHT_BACK) => (format!("Brought {who} back"), format!("bring {who} back")),
            _ => (format!("Retired {who}"), format!("retire {who}")),
        },
        core::CONNECTION => {
            let other = other_name(s);
            if on {
                (format!("Connected {who} and {other}"), format!("connect {who} and {other}"))
            } else {
                (format!("Disconnected {who} and {other}"), format!("disconnect {who} and {other}"))
            }
        }
        route if s.kind == kind::TRY => {
            let verb = route.trim_start_matches("/cli/").replace('/', " ");
            both(&format!("Used \u{201c}{CLI_NAME} {verb}\u{201d}"), &format!("use \u{201c}{CLI_NAME} {verb}\u{201d}"))
        }
        "card.allow" => (format!("Recommended Allow on a card from {who}"), format!("recommend Allow on a card from {who}")),
        "card.deny" => (format!("Recommended Deny on a card from {who}"), format!("recommend Deny on a card from {who}")),
        _ => (format!("Made a change to {who} that this version can't name"), format!("make a change to {who} that this version can't name")),
    }
}

/// Why a step was refused, in plain words.
fn refused_for(why: &str) -> String {
    if let Some(said) = record::refused_for(why) {
        return said.into();
    }
    let said = match why {
        codes::PERSON_ONLY => "a person does this",
        codes::TARGET_IS_ADMIN => "an Admin Agent never changes itself or another one",
        codes::NO_READ => "that agent is a Member's",
        code::REMOTE_TARGET => "that agent is on another server",
        "workspace_not_found" => "there is no such agent here",
        "bad_request" | "usage" | codes::UNKNOWN_KEY => "the request wasn't complete or right",
        code::SOURCE_REQUIRED => "it didn't say whose instruction it was",
        code::SOURCE_NOT_PERSON => "the last thing it read wasn't its person's own words",
        code::POLICY_UNKNOWN => "the rule it named doesn't allow it",
        code::CAP => "it had reached its limit for now",
        code::RECOMMEND_CAP => "too many of its cards are waiting for an answer",
        code::NO_CARD => "there is no card to ask with, so a person does it",
        code::NOTHING_TO_RESUME => "there was nothing left for it to turn on again",
        "retired" => "one of the two is retired",
        "nested" => "that folder is inside or around another agent's",
        "name_held" => "that name is held for an agent it retired",
        // The step itself failed (a writer's status or name).
        _ => "it didn't work",
    };
    said.to_string()
}

/// `outcome` as people's clients take it, and what a refusal was for.
fn outcome_of(s: &Action) -> (&'static str, Option<&str>) {
    match s.outcome.split_once(':') {
        Some(("refused", why)) => ("refused", Some(why)),
        _ => match s.outcome.as_str() {
            "applied" => ("applied", None),
            "card" => ("card", None),
            "note" => ("note", None),
            "sent" => ("sent", None),
            core::ALREADY | core::ASKED_ALREADY => ("already", None),
            // Not a word this version writes: never shown as done.
            _ => ("refused", Some("")),
        },
    }
}

/// One step in the server's own words, with how often it came.
pub(crate) fn words(s: &Action) -> String {
    // The same without a change again and again is one row.
    match s.facts.again.count {
        0 => once(s),
        n => format!("{} ({} times)", once(s), u64::from(n) + 1),
    }
}

/// [`words`] without how often it came.
fn once(s: &Action) -> String {
    let (done, ask) = phrases(s);
    match outcome_of(s) {
        _ if s.kind == "burst" => done,
        ("card", _) => format!("Filed a card for a person: {ask}"),
        ("already", _) if s.outcome == core::ASKED_ALREADY => format!("Asked again to {ask}: a card for it was open already"),
        ("already", _) => format!("Asked to {ask}: it was so already"),
        ("refused", why) => format!("Asked to {ask}, but may not: {}", refused_for(why.unwrap_or(""))),
        _ => done,
    }
}

/// A step's named source, in plain words (`None`: not one it may name).
pub(crate) fn source_words(source: &str) -> Option<String> {
    if source.starts_with("person") {
        return Some("your message on its Thread".into());
    }
    source.strip_prefix("policy:").map(|id| format!("its rule {}", clean(id)))
}

/// What a step was done on, in plain words.
pub(crate) fn from(s: &Action) -> String {
    match s.source.as_deref().and_then(source_words) {
        Some(w) => w,
        _ if matches!(s.kind.as_str(), kind::LOOSEN | kind::HIRE) => "nothing it named".into(),
        _ => "its own judgement".into(),
    }
}

/// What a rule lets it do, in the server's own words.
pub(crate) fn rule_words(r: &Rule) -> String {
    r.scope.as_ref().map_or_else(|| "This rule can't be read, so it allows nothing".into(), scope_words)
}

/// [`rule_words`] of a scope that isn't a rule yet.
pub(crate) fn scope_words(scope: &Scope) -> String {
    let every = scope.agents.iter().any(|a| a == "*");
    let agents = if every { "any agent it manages".to_string() } else { scope.agents.iter().map(|a| agent_name(a, None)).collect::<Vec<_>>().join(", ") };
    let any = scope.switches.iter().any(|s| s == "*");
    // A verb is asked for as "on": a rule for "off" covers none.
    let verbs_count = scope.direction != "off";
    let mut may = Vec::new();
    let way = match scope.direction.as_str() {
        "on" => "turn on",
        "off" => "turn off",
        _ => "turn on or off",
    };
    if any {
        may.push(format!("{way} any permission for {agents}"));
        if verbs_count {
            may.push(format!("pause, resume, connect, refresh and retire {agents}"));
            if every {
                may.push("hire agents".into());
            }
        }
    } else {
        let labels: Vec<String> = scope.switches.iter().filter(|s| !core::RULE_VERBS.contains(&s.as_str())).map(|s| format!("\u{201c}{}\u{201d}", switch_words(s, None))).collect();
        if !labels.is_empty() {
            may.push(format!("{way} {} for {agents}", labels.join(", ")));
        }
        for v in scope.switches.iter().filter(|_| verbs_count) {
            match v.as_str() {
                "pause" => may.push(format!("pause {agents}")),
                "resume" => may.push(format!("resume {agents}")),
                "connect" => may.push(format!("connect {agents}, with each other")),
                "refresh" => may.push(format!("start the chat of {agents} again")),
                "retire" => may.push(format!("take {agents} off this server")),
                // A hire has no agent yet, so only a rule for any covers it.
                "hire" if every => may.push("hire agents".into()),
                _ => {}
            }
        }
    }
    if may.is_empty() {
        return "Allows nothing as it is written".into();
    }
    if scope.effect == "allow" {
        format!("May {} without asking", may.join("; "))
    } else {
        format!("Asks you before it {}", may.iter().map(|m| does(m)).collect::<Vec<_>>().join("; "))
    }
}

/// "hire agents" as what it does: "hires agents". Only for the phrases of
/// [`scope_words`].
fn does(may: &str) -> String {
    let many = "pause, resume, connect, refresh and retire ";
    if let Some(rest) = may.strip_prefix(many) {
        return format!("pauses, resumes, connects, refreshes and retires {rest}");
    }
    match may.split_once(' ') {
        Some((verb, rest)) => format!("{verb}s {rest}"),
        None => format!("{may}s"),
    }
}

/// How the card a step filed stands, in the server's own words (`None`: not
/// known here any more). Never the login of an Owner.
fn card_words(id: &str, who: &Who) -> Option<String> {
    use k2_core::connect_users::{role_for_user, Role};
    use k2_core::permission::request::RequestState as S;
    let card = crate::permission::store::get_by_display_id(id).ok().flatten()?;
    let by = card.answered_by.as_deref().map(|by| match who {
        Who::Owner if by == "owner" => "you".to_string(),
        Who::OwnerLogin(me) | Who::Admin(me) if by == me => "you".to_string(),
        _ if by == "owner" || role_for_user(by) == Some(Role::Owner) => "an Owner".to_string(),
        _ => clean(&k2_core::person_name::load_effective(by).display_name),
    });
    let done = |what: &str| by.as_ref().map_or_else(|| what.to_string(), |by| format!("{what} by {by}"));
    Some(match card.state {
        S::Pending | S::AlreadyDone => "Waits for an answer".into(),
        S::Applying => "Answered, being carried out".into(),
        S::Approved => done("Allowed"),
        S::Denied => done("Denied"),
        S::Dismissed => format!("{}, without an answer", done("Closed")),
        S::Expired => "Nobody answered it in time".into(),
        S::Cancelled => "Withdrawn".into(),
        S::Closed => "Closed when permission cards were turned off".into(),
        S::Stale | S::Failed => "It couldn't be carried out, so nothing was changed".into(),
    })
}

/// Who undid a step, as `who` reads it: never a login of an Owner.
pub(crate) fn undone_by(stamp: &str, who: &Who) -> String {
    if stamp == who.audit_user() {
        return "you".into();
    }
    match stamp.strip_prefix("admin:") {
        Some(u) => format!("an Admin ({})", clean(&k2_core::person_name::load_effective(u).display_name)),
        None => "an Owner".into(),
    }
}

/// One step, as the contract has it.
fn row(s: &Action, who: &Who) -> Value {
    let undone = match (s.undone_by.as_deref(), s.undone_at) {
        (Some(by), at) => json!({ "by": undone_by(by, who), "at": at }),
        _ => Value::Null,
    };
    let id = |v: &str| if v.contains(['/', '\\']) { String::new() } else { v.to_string() };
    let mut row = json!({
        "id": s.id,
        "at": s.at,
        "admin": { "id": s.admin, "name": agent_name(&s.admin, None) },
        "agent": { "id": id(&s.target), "name": target_name(s) },
        "kind": s.kind,
        "outcome": outcome_of(s).0,
        "words": once(s),
        // A line break is a space, not two words in one.
        "why": crate::overlay_routes::strip_untrusted_controls(&s.why).chars().map(|c| if matches!(c, '\n' | '\r' | '\t') { ' ' } else { c }).filter(|c| !c.is_control()).take(200).collect::<String>(),
        "from": from(s),
        "selfReported": s.self_reported,
        "undone": undone,
    });
    // How often it asked for the same, and the last time.
    if let Some(last) = s.facts.again.at.last() {
        row["lastAt"] = json!(last);
        row["times"] = json!(u64::from(s.facts.again.count) + 1);
    }
    if let Some(card) = s.card.as_deref().filter(|_| s.outcome == "card").and_then(|id| card_words(id, who)) {
        row["card"] = json!(card);
    }
    // The command a question was about: the agent's text, redacted and cut.
    if let Some(command) = record::about(s) {
        row["command"] = json!(command);
    }
    row
}

/// `GET /cli/admin-agent/history?workspace=&agent=&before=&limit=`.
pub(crate) fn get(who: &Who, req: &Request<'_>) -> Result<CliResponse, CliResponse> {
    let mut q = crate::routes::http::parse_params("/", req.query);
    let mut take = |k: &str| q.remove(k).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    let number = |k: &str, v: Option<String>| match v {
        None => Ok(None),
        Some(v) => v.parse::<i64>().map(Some).map_err(|_| Refusal::new(400, "bad_request", format!("{k} is a number")).response()),
    };
    // An agent that is gone from here is still named by its id.
    let id_of = |t: String| crate::comms::resolve_target_project(&t).map_or(t, |(_, id)| id);
    let admin = take("workspace").map(id_of);
    let agent = take("agent").map(id_of);
    let before = number("before", take("before"))?;
    let limit = number("limit", take("limit"))?.unwrap_or(50).clamp(1, 100) as u32;
    let mut steps = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        core::history(&conn, admin.as_deref(), agent.as_deref(), before, limit + 1).map_err(|e| CliResponse::internal_error(format!("the steps can't be read: {e}")))?
    };
    let more = steps.len() > limit as usize;
    steps.truncate(limit as usize);
    Ok(super::routes::ok(json!({ "ok": true, "more": more, "steps": steps.iter().map(|s| row(s, who)).collect::<Vec<_>>() })))
}

#[cfg(test)]
#[path = "history_tests.rs"]
mod tests;
