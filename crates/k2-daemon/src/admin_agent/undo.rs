//! What the admin agent's own steps share: one step at a time
//! ([`one_at_a_time`]), a person's change going first ([`a_persons_turn`]),
//! the heartbeats a pause turns off and on again, a connection, and what a
//! switch is set to now ([`on_now`]). A person undoes one of its switch
//! changes with `POST /cli/admin-agent/undo` ([`super::routes`]).

use k2_core::admin_agent::{self as core, Beat};

use super::Refusal;
use crate::cli_response::CliResponse;
use crate::sidecar_routes::{Caller, Workspace};

/// `detail` of an `agent.retire` step: taken off this server, retired where
/// it is, or brought back.
pub const REMOVED: &str = "removed";
pub const RETIRED: &str = "retired";
pub const BROUGHT_BACK: &str = "brought-back";

/// The heartbeats of a step, by what turning them now would do.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Beats {
    pub go: Vec<Beat>,
    /// As asked already.
    pub already: Vec<String>,
    /// Changed, renamed or removed by somebody since.
    pub changed: Vec<String>,
}

/// Sort `beats` of agent `ws`, written down by a step of `admin`, for
/// turning them `on` or off.
pub(crate) fn sort_beats(admin: &str, ws: &str, beats: &[Beat], on: bool) -> rusqlite::Result<Beats> {
    let actor = format!("agent:{}", crate::heartbeat_other::handle_of(admin));
    let db = k2_core::db::shared();
    let conn = db.lock();
    let mut out = Beats::default();
    for b in beats {
        let now = k2_core::db::schema::AgentHeartbeat::get_by_name(&conn, ws, &b.name)?;
        match now {
            Some(h) if h.id == b.id && h.archived_at.is_none() && !core::beat_changed_since(&conn, ws, b, &actor)? => {
                if h.enabled == on {
                    out.already.push(b.name.clone());
                } else {
                    out.go.push(b.clone());
                }
            }
            _ => out.changed.push(b.name.clone()),
        }
    }
    Ok(out)
}

/// Turn `beats` on or off as `caller`: the ones that went (with their new
/// history rows), and the first refusal.
pub(crate) fn turn_beats(caller: &Caller, ws: &Workspace, beats: &[Beat], on: bool, ingress: &str) -> (Vec<Beat>, Option<CliResponse>) {
    let mut went = Vec::new();
    let mut refused = None;
    for b in beats {
        let r = crate::heartbeat_other::handle(None, Some(&ws.id), &b.name, on, caller, ingress);
        if !r.status.starts_with("200") {
            refused.get_or_insert(r);
            continue;
        }
        let row = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            core::last_beat_row(&conn, &ws.id, &b.name).unwrap_or(0)
        };
        went.push(Beat { row, ..b.clone() });
    }
    (went, refused)
}

/// Is `switch` on for `ws` now (`None`: not a switch this reads)?
pub(super) fn on_now(switch: &str, ws: &Workspace, core_name: Option<&str>) -> Result<Option<bool>, String> {
    let column = match switch {
        "agents_manage" => "agents_can_manage_agents",
        "agents_hire" => "agents_can_hire_agents",
        "compute" => "agents_can_use_compute",
        "compute_operate" => "agents_can_operate_compute",
        "compute_manage" => "agents_can_manage_compute",
        "vault_manage" => "agents_can_manage_vault",
        "projects_manage" => "agents_can_manage_projects",
        "apps_build" | "apps_manage" => "agents_can_manage_skin",
        "apps_manage_full" => "agents_can_manage_apps_full",
        "apps_open" => "agents_can_publish_open_apps",
        "app_users" => "agents_can_manage_app_users",
        "chat_manage" => "agents_can_manage_chat",
        "chat_refresh" => "agents_can_refresh_chat",
        "gardens_manage" => "agents_can_manage_gardens",
        "db_upgrade" => "agents_can_upgrade_postgres",
        "permission_cards" => "agents_can_request_permissions",
        "general_cards" => "agents_can_ask_person",
        "sim" => "agents_can_use_sim",
        "desktop" => "agents_can_use_desktop",
        "org_chart_manage" => "agents_can_manage_org_chart",
        "remote_instruct" => "allow_remote_instruct",
        "dns_manage" => "dns_manage_enabled",
        "mail_manage" => "mail_manage_enabled",
        "create_connections" => "agents_can_create_connections",
        "db_agent_create" => "db_agent_access IS NOT NULL AND db_agent_access <> 'off'",
        "app_core" => return Ok(core_name.map(|c| crate::apps::cores::ticked(&ws.id).iter().any(|t| t == c))),
        "voice_transcripts" => return k2_core::voice_transcripts::can_read_now(&ws.id).map(Some),
        "fence" => return Ok(Some(crate::agent_isolation::is_fenced(&ws.id))),
        _ => return Ok(None),
    };
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row(&format!("SELECT {column} FROM projects WHERE id = ?1"), [&ws.id], |r| r.get::<_, Option<i64>>(0))
        .map(|v| Some(v.unwrap_or(0) != 0))
        .map_err(|e| e.to_string())
}

/// Connect or disconnect two agents of this server, by the writer
/// `/cli/connections` has.
pub(crate) fn set_connection(a: &Workspace, b: &Workspace, on: bool) -> Result<(), CliResponse> {
    let send = |from: &Workspace, to: &Workspace| {
        let p = [("project", from.path.as_str()), ("action", if on { "add" } else { "remove" }), ("target", to.path.as_str()), ("actor_privileged", "1")];
        let p = p.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        crate::misc_routes::dispatch("/cli/connections", &p).unwrap_or_else(CliResponse::not_found)
    };
    let mut r = send(a, b);
    // A connection is one row, whichever of the two made it.
    if !on && !r.status.starts_with("200") && !r.body.contains(k2_core::connections::MANAGED_BY_LINK) {
        r = send(b, a);
    }
    if !r.status.starts_with("200") {
        return Err(r);
    }
    if k2_core::connections::are_local_peers(&a.id, &b.id) != on {
        return Err(Refusal::new(409, "changed_since", "the two agents are connected another way too (a team link): change that one").response());
    }
    Ok(())
}

/// Steps people and admin agents take on what a step changed go one after
/// the other.
pub(crate) fn one_at_a_time() -> std::sync::MutexGuard<'static, ()> {
    STEP.lock().unwrap_or_else(|e| e.into_inner())
}

static STEP: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The longest a person's own change waits for a step.
const A_PERSON_WAITS: std::time::Duration = std::time::Duration::from_millis(300);

/// A person's own change of a switch takes its turn too, so an admin agent's
/// step sees it or comes after it. It never waits noticeably: `None` after
/// [`A_PERSON_WAITS`], and the change is made all the same.
pub(crate) fn a_persons_turn() -> Option<std::sync::MutexGuard<'static, ()>> {
    let until = std::time::Instant::now() + A_PERSON_WAITS;
    loop {
        match STEP.try_lock() {
            Ok(turn) => return Some(turn),
            Err(std::sync::TryLockError::Poisoned(e)) => return Some(e.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) if std::time::Instant::now() >= until => return None,
            Err(std::sync::TryLockError::WouldBlock) => std::thread::sleep(std::time::Duration::from_millis(5)),
        }
    }
}
