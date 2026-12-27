//! What K2 writes about an admin agent's steps (prd-k5-admin-agent-v3
//! C-11, C-12): the record (`card_answers`, `approver_kind = agent`,
//! `auth_method = passport`, `proof = agent`, never a person's approval),
//! an Access Audit line, and the notices K2 authors itself (never the
//! agent): to the owners and Admins, pushed to their phones, and to the
//! Member who hired the agent where there is one (C-7.7). The agent's own
//! reason is shown as its quoted words, cut to 200 characters (G5).
//!
//! Every direct loosening's notice carries its undo (the Steward's
//! condition d): `<cli> admin-agent undo <id>`, a person's.

use serde_json::json;

use super::{history, AdminAgentCaller};
use crate::card_audit::{self, Approver};
use k2_core::brand::{CLI_NAME, PRODUCT_NAME};

/// The tightenings the owner is told of, besides every loosening (C-11.4).
pub fn tightening_is_told(switch: &str) -> bool {
    matches!(switch, "permission_cards" | "general_cards")
}

/// The agent's own words as people are shown them, on phones too: what
/// looks like a secret masked, nothing that can't be seen or that turns the
/// text round, one line, cut.
fn quoted(why: &str) -> String {
    let clean = super::questions::record::masked(why);
    let w: String = clean.chars().filter(|c| !c.is_control()).take(200).collect();
    format!("\u{201c}{w}\u{201d}")
}

fn audit(me: &AdminAgentCaller, outcome: &str) {
    k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new("admin_agent.act", &me.stamp(), outcome, "loopback", "-", "cli"));
}

/// The Member who hired `ws`, by the hire record, when that login is a
/// Member now (C-7.7).
fn members_hirer(ws: &str) -> Vec<String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    // The Member at any depth of the hires: the one who is told.
    k2_core::admin_agent::members_login_of(&conn, ws).filter(|m| !m.is_empty()).into_iter().collect()
}

/// File one K2 notice on `target`'s workspace for the owners and Admins
/// (and the Member who hired it): the Tickets board, the waiting badge
/// and a phone push, where the agent can't make it vanish unseen.
fn file(me: &AdminAgentCaller, target: &str, title: &str, body: &str) {
    let extra = members_hirer(target);
    let agent = me.display_name();
    if let Err(e) = crate::feedback_routes::file_people_notice(target, &agent, title, body, &extra) {
        k2_core::log_debug!("ERROR [admin-agent] notice for {target}: {e}");
    }
}

/// What an admin agent acted on, in plain words.
fn acted_on(source: Option<&str>) -> String {
    source.map_or_else(|| "its own judgement (a tightening)".to_string(), |s| history::source_words(s).unwrap_or_else(|| "its own judgement".into()))
}

/// Its session isn't one this computer started fenced, so who called and why
/// is what the agent says itself, as its records are marked.
fn self_reported(me: &AdminAgentCaller) -> &'static str {
    if me.started_fenced() { "" } else { " (self-reported)" }
}

/// The record of a direct switch change: `set_directly` for on, `revoked`
/// for off, by the admin agent (C-12.1).
pub(crate) fn recorded(me: &AdminAgentCaller, target: &str, switch: &str, value: bool, source: Option<&str>) {
    let event = if value { k2_core::card_answers::event::SET_DIRECTLY } else { k2_core::card_answers::event::REVOKED };
    let mut row = card_audit::base(event, "admin", "permission", &Approver::admin_agent(me.workspace_id()), None);
    let actions = k2_core::card_answers::actions_for_toggle(switch);
    row.action = Some(actions.first().map(|a| (*a).to_string()).unwrap_or_else(|| format!("access:{switch}")));
    row.asked_by_kind = "agent".into();
    row.asked_by_workspace_id = Some(me.workspace_id().to_string());
    row.asked_by_session_id = Some(me.session_id().to_string());
    row.target_workspace_id = Some(target.to_string());
    row.card_origin = Some("admin_agent".into());
    row.scope_kind = "workspace".into();
    row.scope_ref = Some(target.to_string());
    row.shown_sha256 = k2_core::card_answers::sha256_hex(json!({ "v": 1, "toggle": switch, "value": value, "source": source }).to_string().as_bytes());
    row.proof = "agent".into();
    row.surface = "cli".into();
    row.place = "none".into();
    row.outcome = "applied".into();
    if value {
        row.decision = "approved_standing".into();
        row.grant = "until_revoked".into();
    } else {
        row.decision = "revoked".into();
        row.revoke_via = Some("admin_agent".into());
    }
    card_audit::write(&row);
    audit(me, &format!("set {target} {switch}={value} source={}", source.unwrap_or("-")));
}

/// The owner's notice of a change (C-11): what changed, the agent's
/// reason in its words, where the instruction came from, and the undo.
#[allow(clippy::too_many_arguments)]
pub(crate) fn changed(me: &AdminAgentCaller, ws: &crate::sidecar_routes::Workspace, label: &str, value: bool, why: &str, source: Option<&str>, action: i64) {
    let agent = me.display_name();
    let target = super::name_of(&ws.id);
    let lineage = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::admin_agent::in_lineage_with(&conn, me.workspace_id(), &ws.id)
    };
    let target_label = if lineage { format!("{target} (an agent {agent} hired)") } else { target };
    let did = if value { "turned on" } else { "turned off" };
    let title = format!("{agent} {did} \u{201c}{label}\u{201d} for {target_label}");
    let from = format!("{}{}", acted_on(source), self_reported(me));
    let body = format!(
        "{PRODUCT_NAME} wrote this, not the agent.\n\n{agent}, your {PRODUCT_NAME} Admin Agent, {did} \u{201c}{label}\u{201d} for {target_label}.\n\nIts reason, in its own words: {}\nWhat it acted on: {from}.\n\n{}",
        quoted(why),
        history::undo_line(action),
    );
    file(me, &ws.id, &title, &body);
}

/// The owner's notice of a §3.1 action (pause, hire, retire, refresh):
/// what it did, its reason in its words, what it acted on, the reverse or
/// "can't be undone from here" (C-11.3). `target` is the workspace the
/// notice sits on.
pub(crate) fn acted(me: &AdminAgentCaller, target: &str, did: &str, why: &str, source: Option<&str>, reverse: &str) {
    let agent = me.display_name();
    let from = format!("{}{}", acted_on(source), self_reported(me));
    let title = format!("{agent} {did}");
    let body = format!(
        "{PRODUCT_NAME} wrote this, not the agent.\n\n{agent}, your {PRODUCT_NAME} Admin Agent, {did}.\n\nIts reason, in its own words: {}\nWhat it acted on: {from}.\n\n{reverse}",
        quoted(why)
    );
    file(me, target, &title, &body);
    audit(me, &format!("{did} source={}", source.unwrap_or("-")));
}

/// The burst shut-off: the server switch went off (C-6.4).
/// An admin agent typed into one terminal as often as it may in an hour:
/// that terminal's question is its person's now.
pub(crate) fn braked(admin: &str, target: &str, address: &str) {
    let agent = super::name_of(admin);
    let title = format!("{agent} stopped answering in {address} for now");
    let body = format!(
        "{PRODUCT_NAME} wrote this, not the agent.\n\n{agent}, your {PRODUCT_NAME} Admin Agent, typed into the terminal of {address} {} times in the last hour, as often as it may, so {PRODUCT_NAME} types nothing more there from it for now. What that terminal asks is yours: open it to answer. What it typed is in {}.",
        super::questions::book::TYPED_PER_TERMINAL_HOUR,
        history::place()
    );
    let extra = members_hirer(target);
    if let Err(e) = crate::feedback_routes::file_people_notice(target, &agent, &title, &body, &extra) {
        k2_core::log_debug!("ERROR [admin-agent] notice for {target}: {e}");
    }
}

pub(crate) fn burst(me: &AdminAgentCaller, cap: &str) {
    let agent = me.display_name();
    let title = format!("{PRODUCT_NAME} Admin Agents turned off: {agent} made too many changes too fast");
    let body = format!(
        "{PRODUCT_NAME} wrote this, not the agent.\n\n{agent} tried three times as many changes as {PRODUCT_NAME} allows at most ({cap}), so {PRODUCT_NAME} turned Admin Agents off for this server. Nothing it changed was undone: see its changes in {}.\n\nThey all stay off until an Owner turns one on again: `{CLI_NAME} admin-agent on <agent>`.",
        history::place()
    );
    file(me, me.workspace_id(), &title, &body);
    audit(me, &format!("burst {cap}: server off"));
}

/// A "Kessel recommends" card was filed: its record (`card_origin =
/// admin_agent`); the card itself reaches people as any card does.
pub(crate) fn recommend_recorded(me: &AdminAgentCaller, target: &str, action: &str, card: Option<&str>) {
    let mut row = card_audit::base("asked", "admin", "permission", &Approver::admin_agent(me.workspace_id()), None);
    row.action = Some(action.to_string());
    row.request_id = card.map(str::to_string);
    row.asked_by_kind = "agent".into();
    row.asked_by_workspace_id = Some(me.workspace_id().to_string());
    row.target_workspace_id = Some(target.to_string());
    row.card_origin = Some("admin_agent".into());
    row.shown_sha256 = k2_core::card_answers::sha256_hex(json!({ "v": 1, "action": action, "card": card }).to_string().as_bytes());
    row.proof = "agent".into();
    row.surface = "cli".into();
    row.place = "none".into();
    row.decision = "asked".into();
    card_audit::write(&row);
    audit(me, &format!("recommend {target} {action} card={}", card.unwrap_or("-")));
}

/// Its recommends cap: the owner is told once per hit (C-6.11).
pub(crate) fn recommend_cap(me: &AdminAgentCaller) {
    let agent = me.display_name();
    let title = format!("{agent} has filed as many recommendations as it may for now");
    let body = format!("{PRODUCT_NAME} wrote this, not the agent.\n\n{agent} reached its cap on recommendation cards. Answer the open ones, or change its caps in {}.", history::settings_place());
    file(me, me.workspace_id(), &title, &body);
}

/// A recommendation note on a managed agent's card.
pub(crate) fn answer_recorded(me: &AdminAgentCaller, req: &k2_core::permission::request::PermissionRequest, allow: bool) {
    audit(me, &format!("recommend-{} {} {}", if allow { "allow" } else { "deny" }, req.workspace_id, req.display_id()));
}

/// A rule it proposed for its policy: the owner accepts or rejects it.
pub(crate) fn rule_proposed(me: &AdminAgentCaller, id: i64, text: &str, scope: &k2_core::admin_agent::Scope) {
    let agent = me.display_name();
    let title = format!("{agent} proposes a rule for how it manages your agents");
    let body = format!(
        "{PRODUCT_NAME} wrote this, not the agent.\n\n{agent} asks to add this to its policy, in its own words: {}\n\nWhat it would say: {}.\n\nIt is not its policy until you accept it: `{CLI_NAME} admin-agent policy accept {agent} {id}` (or `reject`), or {}.",
        quoted(text),
        history::scope_words(scope),
        history::settings_place(),
    );
    file(me, me.workspace_id(), &title, &body);
    audit(me, &format!("policy propose {id}"));
}

// ── the daily summary (C-11.6) ───────────────────────────────────────

/// How often the summary runs, at most.
pub const DIGEST_EVERY_SECS: i64 = 86_400;

/// How many changes a summary lists before it says "and N more".
pub const DIGEST_LISTS: usize = 10;

/// One summary for each admin agent that changed anything since its last
/// one (and at least a day after it): the newest [`DIGEST_LISTS`] in the
/// history's words, and how many more there are. Logged as a `digest` step
/// that names the last step it covered, so the next one starts there. Off
/// while the server switch is off. Returns how many it filed.
pub fn digest_once(now: i64) -> usize {
    if !k2_core::admin_agent::server_on() {
        return 0;
    }
    let admins = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::admin_agent::stored_admin_agents(&conn).unwrap_or_default()
    };
    let mut filed = 0;
    for admin in admins {
        let read = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            steps_to_tell(&conn, &admin, now)
        };
        let Tell { steps, count, newest, questions } = match read {
            Ok(Some(r)) => r,
            Ok(None) => continue,
            Err(e) => {
                k2_core::log_debug!("ERROR [admin-agent] the daily summary for {admin} can't be read: {e}");
                continue;
            }
        };
        let newest = newest.to_string();
        let agent = super::name_of(&admin);
        // Questions of other agents are a count, never a line each.
        let mut lines: Vec<String> = questions.iter().map(|q| format!("- It {q}")).collect();
        lines.extend(steps.iter().map(|s| format!("- {}", history::words(s))));
        let more = count.saturating_sub(steps.len());
        if more > 0 {
            lines.push(format!("and {more} more"));
        }
        let title = match &questions {
            Some(q) if count == 0 => format!("{agent} {q} since its last summary"),
            _ => format!("{agent}'s changes since its last summary: {count}"),
        };
        let body = format!(
            "{PRODUCT_NAME} wrote this, not the agent.\n\nWhat {agent} did or tried since its last summary, the newest first:\n{}\n\nEvery change, with its reason, what it acted on and how to undo it: {}.",
            lines.join("\n"),
            history::place()
        );
        if let Err(e) = crate::feedback_routes::file_people_notice(&admin, &agent, &title, &body, &[]) {
            k2_core::log_debug!("ERROR [admin-agent] the daily summary for {admin}: {e}");
            continue;
        }
        let db = k2_core::db::shared();
        let conn = db.lock();
        let _ = k2_core::admin_agent::log_action(
            &conn,
            &k2_core::admin_agent::NewAction { admin: &admin, target: &admin, kind: "digest", writer: "digest", detail: Some(&newest), outcome: "sent", at: now, ..Default::default() },
        );
        filed += 1;
    }
    filed
}

/// What `admin`'s next summary tells.
struct Tell {
    /// The newest changes, and how many there are in all.
    steps: Vec<k2_core::admin_agent::Action>,
    count: usize,
    /// The last step it covers, of any kind.
    newest: i64,
    /// The questions it answered or handed over, in words.
    questions: Option<String>,
}

/// `None`: nothing to tell, or the last one was less than a day ago. Having
/// only looked at questions is nothing to tell.
fn steps_to_tell(conn: &rusqlite::Connection, admin: &str, now: i64) -> rusqlite::Result<Option<Tell>> {
    use k2_core::admin_agent as core;
    let last = core::last_digest(conn, admin)?;
    if last.is_some_and(|(_, at)| now - at < DIGEST_EVERY_SECS) {
        return Ok(None);
    }
    let after = last.map_or(0, |(id, _)| id);
    let Some(newest) = core::history(conn, Some(admin), None, None, 1)?.first().map(|s| s.id).filter(|id| *id > after) else { return Ok(None) };
    let (steps, count) = core::changes_after(conn, admin, after, DIGEST_LISTS as u32)?;
    let (answered, handed) = core::questions_after(conn, admin, after)?;
    let n = |v: i64| usize::try_from(v).unwrap_or(0);
    let questions = super::questions::record::summary(n(answered), n(handed));
    Ok((!steps.is_empty() || questions.is_some()).then_some(Tell { steps, count: n(count), newest, questions }))
}

/// The daemon's hourly look for a summary that is due, headless.
///
/// First, once after the update, the owner's line about an admin agent that
/// was already on ([`super::update_note`]).
pub fn spawn_digest() {
    let booted = chrono::Utc::now().timestamp();
    std::thread::Builder::new()
        .name("admin-agent-digest".into())
        .spawn(move || {
            super::update_note::tell_when_ready(booted);
            loop {
                std::thread::sleep(std::time::Duration::from_secs(3600));
                if k2_core::db::try_shared().is_some() {
                    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
                    digest_once(now);
                }
            }
        })
        .map(|_| ())
        .unwrap_or_else(|e| k2_core::log_debug!("[admin-agent] could not start the daily summary: {e}"));
}
