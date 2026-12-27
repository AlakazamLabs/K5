//! More of the admin agent's own verbs, beside [`super::act`]:
//!
//! - `POST /cli/admin-agent/resume {workspace, why, source}`: a managed
//!   agent's heartbeats on again, the ones its own pause turned off and
//!   nobody has changed since (a loosening).
//! - `POST /cli/admin-agent/connect {workspace, with, why, source}` and
//!   `disconnect {workspace, with, why, source?}`: two managed agents of
//!   this server (connect loosens, disconnect tightens). Never itself, never
//!   another admin agent, never a Member's agent.

use k2_core::admin_agent::{self as core, codes, CapCheck};
use serde_json::json;

use super::act::{body_of, burst, code, direct_only, log_step, managed_target, now, ok, step_policy, str_of, why_of};
use super::history::{agent_name, by_hand_line};
use super::{notice, undo, AdminAgentCaller, Refusal};
use crate::cli_response::CliResponse;
use crate::sidecar_routes::{Caller, Workspace};

fn log_refused(me: &AdminAgentCaller, a: core::NewAction<'_>) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let _ = core::log_action(&conn, &core::NewAction { admin: me.workspace_id(), fenced: me.started_fenced(), ..a });
}

/// The heartbeats its pauses turned off, the newest pause of each first
/// (`Err`: a pause that doesn't say which).
fn paused_beats(pauses: &[core::Action]) -> Result<Vec<core::Beat>, ()> {
    let mut out: Vec<core::Beat> = Vec::new();
    for p in pauses {
        for b in p.facts.heartbeats.as_ref().ok_or(())? {
            if !out.iter().any(|o| o.id == b.id) {
                out.push(b.clone());
            }
        }
    }
    Ok(out)
}

pub(super) fn resume(me: &AdminAgentCaller, body: &[u8]) -> Result<CliResponse, CliResponse> {
    let m = body_of(body, &["workspace", "why", "source"]).map_err(|r| r.response())?;
    let why = why_of(&m)?;
    let ws = managed_target(me, str_of(&m, "workspace").unwrap_or(""))?;
    let at = now();
    let (step, source) = step_policy(me, &ws.id, core::RESUME, "resume", core::kind::LOOSEN, true, why, &m, at)?;
    direct_only(step, core::RESUME)?;
    let base = core::NewAction { target: &ws.id, kind: core::kind::LOOSEN, writer: core::RESUME, why, source: source.as_deref(), at, ..Default::default() };
    let nothing = |hint: String| {
        log_refused(me, core::NewAction { outcome: "refused:admin_agent_nothing_to_resume", ..base.clone() });
        Refusal::new(409, code::NOTHING_TO_RESUME, hint).response()
    };
    let _one = undo::one_at_a_time();
    let pauses = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        core::pauses_to_resume(&conn, me.workspace_id(), &ws.id).map_err(|e| CliResponse::internal_error(e.to_string()))?
    };
    if pauses.is_empty() {
        return Err(nothing("there is no pause of yours to end: you didn't pause that agent, or it was resumed since".into()));
    }
    let beats = paused_beats(&pauses).map_err(|()| nothing("which heartbeats your pause turned off isn't written down: ask your person to turn them on".into()))?;
    let plan = undo::sort_beats(me.workspace_id(), &ws.id, &beats, true).map_err(|e| CliResponse::internal_error(e.to_string()))?;
    if plan.go.is_empty() {
        return Err(nothing(if plan.changed.is_empty() {
            "none of the heartbeats your pause turned off is off now".into()
        } else {
            format!("somebody changed these heartbeats since your pause, so they stay as they are: {}", plan.changed.join(", "))
        }));
    }
    let (went, refused) = undo::turn_beats(&Caller::AdminAgent(me.clone()), &ws, &plan.go, true, "admin-agent");
    if went.is_empty() {
        log_refused(me, core::NewAction { outcome: "refused:resume", ..base.clone() });
        return Err(refused.unwrap_or_else(CliResponse::not_found));
    }
    let id = log_step(me, core::NewAction { heartbeats: Some(&went), ..base.clone() });
    let names: Vec<&str> = went.iter().map(|b| b.name.as_str()).collect();
    notice::acted(
        me,
        &ws.id,
        &format!("turned {}'s heartbeats on again ({})", super::name_of(&ws.id), names.join(", ")),
        why,
        source.as_deref(),
        &by_hand_line("the agent's heartbeats"),
    );
    Ok(ok(json!({ "ok": true, "applied": true, "action": id, "workspace": ws.handle, "heartbeatsResumed": names, "leftOff": plan.changed })))
}

/// One of the two agents of a connection: managed, and not a Member's.
fn end_of(me: &AdminAgentCaller, token: Option<&str>) -> Result<Workspace, CliResponse> {
    let token = token.ok_or_else(|| Refusal::new(400, "usage", "name both agents: workspace and with").response())?;
    let ws = managed_target(me, token)?;
    let members = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        core::is_members_agent_with(&conn, &ws.id)
    };
    if members {
        return Err(Refusal::new(403, codes::NO_READ, "that agent was hired by a Member: an admin agent never changes what it is connected to; a person does it").response());
    }
    Ok(ws)
}

pub(super) fn connect(me: &AdminAgentCaller, body: &[u8], on: bool) -> Result<CliResponse, CliResponse> {
    let m = body_of(body, &["workspace", "with", "why", "source"]).map_err(|r| r.response())?;
    let why = why_of(&m)?;
    let a = end_of(me, str_of(&m, "workspace"))?;
    let b = end_of(me, str_of(&m, "with"))?;
    if a.id == b.id {
        return Err(Refusal::new(400, "bad_request", "name two different agents").response());
    }
    let at = now();
    let kind = if on { core::kind::LOOSEN } else { core::kind::TIGHTEN };
    let (step, source) = step_policy(me, &a.id, core::CONNECTION, "connect", kind, on, why, &m, at)?;
    direct_only(step, core::CONNECTION)?;
    let base = core::NewAction { target: &a.id, kind, writer: core::CONNECTION, value: Some(on), detail: Some(&b.id), why, source: source.as_deref(), at, ..Default::default() };
    if on {
        // The rule and the cap for one agent hold for the other one too.
        let rule = source.as_deref().and_then(|s| s.strip_prefix("policy:")).and_then(|n| n.parse::<i64>().ok());
        let (covers, room) = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            (rule.is_none_or(|id| core::rule_allows(&conn, me.workspace_id(), id, "connect", &b.id, true)), core::check_caps(&conn, me.workspace_id(), &b.id, kind, at))
        };
        if !covers {
            log_refused(me, core::NewAction { outcome: "refused:admin_agent_policy_unknown", ..base.clone() });
            return Err(Refusal::new(409, code::POLICY_UNKNOWN, format!("that rule doesn't cover {}: a connection needs a rule for both agents", b.handle)).response());
        }
        match room {
            CapCheck::Ok => {}
            CapCheck::Burst(lim) => return Err(burst(me, lim, &b.id, core::CONNECTION, at)),
            CapCheck::Over(lim) => {
                log_refused(me, core::NewAction { outcome: "refused:admin_agent_cap", ..base.clone() });
                return Err(Refusal::new(429, code::CAP, format!("for {}, {}", b.handle, lim.words())).response());
            }
        }
        if let Some(r) = [&a, &b].iter().find(|w| k2_core::agent_retirement::is_retired(&w.id)) {
            log_refused(me, core::NewAction { outcome: "refused:retired", ..base.clone() });
            return Err(Refusal::new(409, "agent_retired", format!("{} is retired: it gets no new connections", r.handle)).response());
        }
    }
    let _one = undo::one_at_a_time();
    if k2_core::connections::are_local_peers(&a.id, &b.id) == on {
        return Ok(ok(json!({ "ok": true, "applied": false, "changed": false, "workspace": a.handle, "with": b.handle, "connected": on })));
    }
    if let Err(r) = undo::set_connection(&a, &b, on) {
        log_refused(me, core::NewAction { outcome: "refused:connection", ..base.clone() });
        return Err(r);
    }
    let id = log_step(me, base.clone());
    let names = format!("{} and {}", agent_name(&a.id, None), agent_name(&b.id, None));
    notice::acted(me, &a.id, &format!("{} {names}", if on { "connected" } else { "disconnected" }), why, source.as_deref(), &by_hand_line("the agents' connections"));
    Ok(ok(json!({ "ok": true, "applied": true, "changed": true, "action": id, "workspace": a.handle, "with": b.handle, "connected": on })))
}

#[cfg(test)]
#[path = "verbs_tests.rs"]
mod tests;
