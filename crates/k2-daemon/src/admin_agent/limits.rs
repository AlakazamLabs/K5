//! `/cli/admin-agent/caps`: how much an admin agent may do on its own in an
//! hour or a day. Owners and Admins read it; the Owner sets it, from 0 up to
//! what this version allows at most.

use k2_core::admin_agent::{self as core, codes, kind, Caps};
use serde_json::{json, Map, Value};

use super::routes::{self, Request, Who};
use super::Refusal;
use crate::cli_response::CliResponse;

/// Above what this version allows (400).
pub const CAP_TOO_HIGH: &str = "cap_too_high";
/// Caps are an admin agent's only (409).
pub const NOT_ADMIN_AGENT: &str = "not_an_admin_agent";

/// Each cap, as [`Caps`] stores it, and what people read.
const LABELS: &[(&str, &str)] = &[
    ("loosenPerHour", "Permissions it turns on, per hour"),
    ("loosenPerTargetHour", "Permissions it turns on for one agent, per hour"),
    ("tightenPerHour", "Permissions it turns off and agents it pauses, per hour"),
    ("hiresPerHour", "Agents it hires, per hour"),
    ("hiresPerDay", "Agents it hires, per day"),
    ("retiresPerDay", "Agents it retires, per day"),
    ("answersPerMinute", "Recommendations on cards, per minute"),
    ("recommendsOpen", "Cards of its own that wait for an answer"),
    ("recommendsPerDay", "Cards it files, per day"),
];

fn numbers(c: &Caps) -> Result<Map<String, Value>, CliResponse> {
    match serde_json::to_value(c) {
        Ok(Value::Object(m)) => Ok(m),
        _ => Err(CliResponse::internal_error("the caps can't be written")),
    }
}

/// What `ws` used of each cap in its window.
fn used(conn: &rusqlite::Connection, ws: &str, at: i64) -> rusqlite::Result<Map<String, Value>> {
    let mut out = Map::new();
    for k in [kind::LOOSEN, kind::TIGHTEN, kind::HIRE, kind::RETIRE, kind::ANSWER, kind::RECOMMEND] {
        for lim in core::limits_for(&Caps::default(), k) {
            let since = at - lim.window_secs;
            let n = if lim.per_target { core::most_on_one_target(conn, ws, k, since)? } else { core::count_since(conn, ws, k, None, since)? };
            out.insert(lim.name.into(), json!(n));
        }
    }
    out.insert("recommendsOpen".into(), json!(core::open_recommends(conn, ws)));
    Ok(out)
}

fn document(ws: &str) -> Result<CliResponse, CliResponse> {
    let (stored, used) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        (core::caps_stored(&conn, ws), used(&conn, ws, routes::now()).map_err(|e| CliResponse::internal_error(format!("the caps can't be read: {e}")))?)
    };
    // Caps that can't be read allow nothing, and say so.
    let unreadable = stored.is_err();
    let (values, most) = (numbers(&stored.unwrap_or(Caps::NONE))?, numbers(&Caps::default())?);
    let caps: Vec<Value> = LABELS
        .iter()
        .map(|(key, label)| json!({ "key": key, "label": label, "value": values.get(*key), "max": most.get(*key), "used": used.get(*key) }))
        .collect();
    let mut out = json!({ "ok": true, "workspace": ws, "caps": caps });
    if unreadable {
        out["unreadable"] = json!(true);
    }
    Ok(routes::ok(out))
}

/// The admin agent `token` names.
fn admin_agent(token: &str) -> Result<String, CliResponse> {
    let Some((_, ws)) = crate::comms::resolve_target_project(token.trim()) else {
        return Err(Refusal::new(404, "workspace_not_found", format!("no workspace {token:?} on this server")).response());
    };
    let is = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        core::agent_flag(&conn, &ws).map_err(|e| CliResponse::internal_error(e.to_string()))?
    };
    if !is {
        return Err(Refusal::new(409, NOT_ADMIN_AGENT, format!("{} is no {} Admin Agent, so it has no caps", super::name_of(&ws), k2_core::brand::PRODUCT_NAME)).response());
    }
    Ok(ws)
}

/// `GET /cli/admin-agent/caps?workspace=`.
pub(crate) fn get(req: &Request<'_>) -> Result<CliResponse, CliResponse> {
    let token = crate::routes::http::parse_params("/", req.query).remove("workspace").unwrap_or_default();
    document(&admin_agent(&token)?)
}

/// `POST /cli/admin-agent/caps {workspace, caps: {<key>: <n>}}` (the Owner):
/// the caps named, the others as they are.
pub(crate) fn set(who: &Who, req: &Request<'_>) -> Result<CliResponse, CliResponse> {
    let m = routes::body_of(req.body, &["workspace", "caps"]).map_err(|r| r.response())?;
    let ws = admin_agent(routes::str_of(&m, "workspace").unwrap_or(""))?;
    let bad = |hint: String| Refusal::new(400, "bad_request", hint).response();
    let Some(asked) = m.get("caps").and_then(Value::as_object).filter(|c| !c.is_empty()) else {
        return Err(bad("caps names each cap and its number".into()));
    };
    let most = numbers(&Caps::default())?;
    for (key, v) in asked {
        let Some(max) = most.get(key).and_then(Value::as_u64) else {
            return Err(Refusal::new(400, codes::UNKNOWN_KEY, format!("{key:?} isn't a cap (caps: {})", LABELS.iter().map(|(k, _)| *k).collect::<Vec<_>>().join(", "))).response());
        };
        match v.as_u64() {
            None => return Err(bad(format!("{key} is a whole number from 0 to {max}"))),
            Some(n) if n > max => return Err(Refusal::new(400, CAP_TOO_HIGH, format!("{key} is at most {max}")).response()),
            Some(_) => {}
        }
    }
    let stored = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let mut now = numbers(&core::caps_stored(&conn, &ws).unwrap_or(Caps::NONE))?;
        now.extend(asked.iter().map(|(k, v)| (k.clone(), v.clone())));
        let caps: Caps = serde_json::from_value(Value::Object(now)).map_err(|e| bad(e.to_string()))?;
        core::set_caps(&conn, &ws, caps).map_err(CliResponse::internal_error)?
    };
    if !stored {
        return Err(Refusal::new(409, NOT_ADMIN_AGENT, "it is no Admin Agent any more, so nothing was changed").response());
    }
    let said: Vec<String> = asked.iter().map(|(k, v)| format!("{k}={v}")).collect();
    routes::audit_step(who, &format!("caps {ws} {}", said.join(" ")), req.ingress);
    document(&ws)
}

#[cfg(test)]
#[path = "limits_tests.rs"]
mod tests;
