//! `k2 compute secrets`: which secrets a workspace's compute jobs get on
//! which nodes. Names and machines, never a value.
//!
//! | Route | Method | Who |
//! |---|---|---|
//! | `/cli/compute/secrets` | GET | an agent (its own workspace's); the owner or an Admin, any |
//! | `/cli/compute/secrets/add` | POST | an agent files one card for its own workspace (`vault.grant-compute` with `shares=`); the owner, in two calls with one confirm between them |
//! | `/cli/compute/secrets/remove` | POST | an agent (what its own jobs get); the owner or an Admin, any |
//!
//! **The owner's two calls.** The first answers with the whole list and a
//! plan (`csp_…`), kept in memory for [`PLAN_SECS`] and only for this
//! caller. The person confirms it ([`CONFIRM`], bound to the plan and the
//! list's digest), and the second call brings the plan and the token. A plan
//! is used up by the second call, whatever that answers; under the one lock
//! (`compute_node_taken`) every name must still mean what it meant.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, OnceLock};

use k2_core::brand::CLI_NAME;
use k2_core::compute::{codes, store};
use k2_vault::{Actor, HumanProof, SecretStore, Selector, VaultError};
use serde_json::{json, Value};

use crate::caller_who::{no, Refusal, Who, R};
use crate::compute_routes::{json_body, need_admin, need_owner, s, target_ws};
use crate::compute_secret_shares::{self as shares, Item, List};
use crate::permission::actions::{vault_grant_compute as card, Answerer};
use crate::vault::request_peer;

pub(crate) const LIST: &str = "/cli/compute/secrets";
pub(crate) const ADD: &str = "/cli/compute/secrets/add";
pub(crate) const REMOVE: &str = "/cli/compute/secrets/remove";
pub(crate) const ROUTES: &[&str] = &[LIST, ADD, REMOVE];
pub(crate) const POST_ROUTES: &[&str] = &[ADD, REMOVE];

/// The confirm of the owner's list (`secretId` = the plan).
pub(crate) const CONFIRM: &str = "compute-secrets-add";
/// The Access Audit event of each share made this way.
pub(crate) const AUDIT_EVENT: &str = "compute-secrets-add";
/// How long a plan waits: the phone's five minutes and the reading.
pub(crate) const PLAN_SECS: i64 = 600;
const PLANS_MAX: usize = 64;
const PLANS_PER_CALLER: usize = 8;

pub(crate) fn is_route(p: &str) -> bool {
    ROUTES.contains(&p)
}

pub(crate) fn handle(p: &str, who: &Who, body: &[u8], params: &HashMap<String, String>) -> R<Value> {
    match p {
        LIST => list(who, params),
        ADD => add(who, body),
        _ => remove(who, body),
    }
}

fn refusal(e: VaultError) -> Refusal {
    no(e.code, e.status, e.hint)
}

fn bad(why: String) -> Refusal {
    no(codes::BAD_REQUEST, 400, why)
}

/// `shares`: the groups as typed.
fn asked(v: &Value) -> R<Vec<Item>> {
    let groups: Vec<String> = match v.get("shares") {
        Some(Value::Array(a)) if a.iter().all(Value::is_string) => a.iter().filter_map(Value::as_str).map(str::to_string).collect(),
        _ => return Err(bad("shares is a list of NAME[,NAME…]@node[,node…]".into())),
    };
    shares::parse(&groups).map_err(bad)
}

// ── list ─────────────────────────────────────────────────────────────

/// One share as the list shows it.
struct Row {
    grant: k2_vault::Grant,
    secret: String,
    scope: String,
    /// `node`, `all` (every node this server owns) or `lane`.
    on: &'static str,
    /// The node's name, `*`, or the lane.
    name: String,
    node: Option<store::NodeRow>,
}

fn rows(ws_id: &str) -> R<Vec<Row>> {
    let vault = crate::vault::get().map_err(refusal)?;
    let sys = Actor::System("compute".into());
    let mut out = Vec::new();
    for (grant, secret) in vault.compute_shares(ws_id).map_err(refusal)? {
        let scope = vault.meta(&Selector::Id(grant.secret_id.clone()), &sys).ok().and_then(|m| crate::vault_routes::scope_flag(&m.scope)).unwrap_or_default();
        let (on, name, node) = match grant.consumer.compute_parts() {
            Some((_, "*")) => ("all", "*".to_string(), None),
            Some((_, id)) => {
                let n = store::node_by_id(&k2_core::db::shared().lock(), id);
                ("node", n.as_ref().map(|n| n.name.clone()).unwrap_or_else(|| id.to_string()), n)
            }
            None => ("lane", crate::compute_secrets::label(&grant.consumer).split_once('/').map(|x| x.1.to_string()).unwrap_or_default(), None),
        };
        out.push(Row { grant, secret, scope, on, name, node });
    }
    out.sort_by(|a, b| (&a.secret, &a.scope, &a.name).cmp(&(&b.secret, &b.scope, &b.name)));
    Ok(out)
}

fn list(who: &Who, params: &HashMap<String, String>) -> R<Value> {
    if who.passport().is_none() {
        need_admin(who)?;
    }
    let get = |k: &str| params.get(k).map(|x| x.trim()).filter(|x| !x.is_empty());
    let ws = target_ws(who, get("workspace"))?;
    let node = get("node");
    let shown: Vec<Value> = rows(&ws.id)?
        .iter()
        .filter(|r| node.is_none_or(|n| r.name == n || r.node.as_ref().is_some_and(|x| x.id == n)))
        .map(|r| {
            json!({
                "secret": r.secret,
                "scope": r.scope,
                "env": r.grant.env_name,
                "on": r.on,
                "node": r.name,
                "nodeState": r.node.as_ref().map(|n| if n.state == "revoked" { "removed" } else { n.state.as_str() }),
                "owner": r.node.as_ref().and_then(|n| n.owner_label.clone()),
                "by": r.grant.granted_by,
                "at": r.grant.granted_at,
                "expiresAt": r.grant.expires_at,
                "grantId": r.grant.id,
            })
        })
        .collect();
    Ok(json!({ "ok": true, "workspace": ws.handle, "shares": shown }))
}

// ── add ──────────────────────────────────────────────────────────────

struct Plan {
    caller: String,
    items: Vec<Item>,
    pins: Value,
    list: List,
    expires: i64,
}

fn plans() -> MutexGuard<'static, HashMap<String, Plan>> {
    static P: OnceLock<Mutex<HashMap<String, Plan>>> = OnceLock::new();
    P.get_or_init(Mutex::default).lock().unwrap_or_else(|p| p.into_inner())
}

/// The one a plan is for: the owner token, or a login in this very session.
fn caller_key(stamp: &str) -> String {
    if stamp == Actor::Owner.stamp() {
        stamp.to_string()
    } else {
        format!("{stamp}{}", request_peer::bind())
    }
}

fn keep(caller: &str, items: Vec<Item>, list: List) -> R<String> {
    let now = k2_core::overlay::now_secs();
    let mut all = plans();
    all.retain(|_, p| p.expires > now);
    // A caller's own oldest makes room for its next; nobody else's does.
    let mut own: Vec<(i64, String)> = all.iter().filter(|(_, p)| p.caller == caller).map(|(id, p)| (p.expires, id.clone())).collect();
    own.sort();
    while own.len() >= PLANS_PER_CALLER {
        all.remove(&own.remove(0).1);
    }
    if all.len() >= PLANS_MAX {
        return Err(no("too_many_plans", 429, "too many lists wait for a confirm on this server; try again in a few minutes"));
    }
    let id = format!("csp_{}", uuid::Uuid::new_v4().simple());
    all.insert(id.clone(), Plan { caller: caller.to_string(), items, pins: list.pins(), list, expires: now + PLAN_SECS });
    Ok(id)
}

/// What a confirm for plan `id` is bound to, its short words, and the whole
/// list in one sentence (the phone's card). Only for the owner whose plan
/// it is.
pub(crate) fn confirm_step(actor: &Actor, id: Option<&str>) -> Result<(String, String, String), VaultError> {
    if !matches!(actor, Actor::Owner | Actor::Login { role: k2_vault::Role::Owner, .. }) {
        return Err(VaultError::new("owner_only", 403, "only the server's owner shares secrets with compute jobs this way"));
    }
    let id = id.map(str::trim).unwrap_or_default();
    let all = plans();
    let p = all
        .get(id)
        .filter(|p| p.caller == caller_key(&actor.stamp()) && p.expires > k2_core::overlay::now_secs())
        .ok_or_else(|| VaultError::new("bad_secret_id", 400, "that list isn't waiting for a confirm (it waits ten minutes, for the one who made it): run the command again"))?;
    let words = format!("send {} to {}'s compute jobs: list {}", p.list.size(), p.list.ws_handle, p.list.code());
    let mut whole = format!("{words}. {}", p.list.lines().replace('\n', " "));
    if let Some(o) = p.list.owners() {
        whole.push_str(&format!(" {o}"));
    }
    Ok((bound(id, &p.list), words, whole))
}

fn bound(id: &str, l: &List) -> String {
    format!("{id}|{}", l.digest())
}

fn answerer(who: &Who) -> R<Answerer> {
    need_owner(who)?;
    match who {
        Who::Owner => Ok(Answerer::OwnerToken),
        Who::Login { username, role } => Ok(Answerer::Login { user: username.clone(), role: role.as_wire().to_string() }),
        _ => Err(crate::compute_routes::owner_only()),
    }
}

fn add(who: &Who, body: &[u8]) -> R<Value> {
    let v = json_body(body)?;
    if let Some((ws, session)) = who.passport() {
        return ask(ws, session, &v);
    }
    let person = answerer(who)?;
    if let Some(id) = s(&v, "plan") {
        return make(&person, id, s(&v, "confirmToken"));
    }
    let ws = target_ws(who, s(&v, "workspace"))?;
    let items = asked(&v)?;
    crate::vault::get().map_err(refusal)?;
    let all = shares::resolve(&ws.id, &ws.handle, true, &items).map_err(|why| no("cannot_share", 409, why))?.sorted();
    let (list, there) = all.missing();
    if list.entries.is_empty() {
        return Ok(json!({ "ok": true, "workspace": ws.handle, "made": 0, "there": there }));
    }
    let shown = json!({ "ok": true, "workspace": ws.handle, "size": list.size(), "code": list.code(), "list": list.rows(), "owners": list.owners(), "there": there, "confirm": CONFIRM, "confirmBy": if matches!(who, Who::Login { .. }) { "login" } else { "owner" } });
    let items = list.entries.iter().map(|e| e.item.clone()).collect();
    let id = keep(&caller_key(&person.stamp()), items, list)?;
    let mut out = shown;
    out["plan"] = id.into();
    Ok(out)
}

/// The owner's second call.
fn make(person: &Answerer, id: &str, token: Option<&str>) -> R<Value> {
    let stamp = person.stamp();
    let gone = || no("plan_gone", 409, "that list isn't waiting any more (it waits ten minutes, once, for the one who made it): run the command again");
    let token = token.ok_or_else(|| no("vault_confirm_required", 403, format!("confirm the list first ({CLI_NAME} compute secrets add does)")))?;
    let p = {
        let mut all = plans();
        if all.get(id).is_none_or(|p| p.caller != caller_key(&stamp)) {
            return Err(gone());
        }
        all.remove(id).filter(|p| p.expires > k2_core::overlay::now_secs()).ok_or_else(gone)?
    };
    // The vault as it is under the lock: a restore replaces it under the same.
    let _lock = crate::compute_node_taken::hold();
    let vault = crate::vault::get().map_err(refusal)?;
    // Something must be removed first: the list and its proof stay good.
    if let Err(e) = crate::compute_node_taken::before_share(&p.list.ws_id) {
        plans().insert(id.to_string(), p);
        return Err(refusal(e));
    }
    let HumanProof::Confirmed { method } = vault.confirm.take(token, CONFIRM, Some(&bound(id, &p.list)), &stamp).map_err(refusal)? else {
        return Err(no("vault_confirm_required", 403, "confirm again"));
    };
    let now = shares::resolve(&p.list.ws_id, &p.list.ws_handle, true, &p.items)
        .and_then(|l| l.same_as(Some(&p.pins)).map(|()| l))
        .map_err(|why| no("stale", 409, format!("{why}. Nothing was shared: run the command again")))?;
    let (l, _) = now.missing();
    let n = l.entries.len();
    if n > 0 {
        let user = match person {
            Answerer::Login { user, .. } => format!("login:{user}"),
            _ => "owner".to_string(),
        };
        card::make(&vault, &l, &crate::permission::actions::vault::caller_of(person).actor, AUDIT_EVENT, &user, &format!("via=cli confirm={method}"), "cli").map_err(refusal)?;
    }
    Ok(json!({ "ok": true, "workspace": l.ws_handle, "made": n, "list": l.rows() }))
}

/// An agent's: one card for its own workspace.
fn ask(ws_id: &str, session: &str, v: &Value) -> R<Value> {
    let who = crate::caller_who::ws_by_id(ws_id).ok_or_else(|| no("workspace_not_found", 404, "your workspace is not registered"))?;
    if let Some(named) = s(v, "workspace") {
        if crate::caller_who::ws_by_token(named).is_none_or(|w| w.id != who.id) {
            return Err(no("forbidden", 403, "an agent asks for its own workspace only"));
        }
    }
    let items = asked(v)?;
    let texts: Vec<String> = items.iter().map(Item::text).collect();
    if !k2_core::permission::gate::enabled_for(ws_id) {
        return Err(no(
            "compute_secrets_needs_person",
            403,
            format!("only a person lets a secret leave this server for a compute node; ask your owner to run: {CLI_NAME} compute secrets add {} --workspace {}", texts.join(" "), who.handle),
        ));
    }
    let to: Option<Vec<String>> = s(v, "to").map(|t| t.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect());
    let (status, mut out) = crate::permission::routes::raise_card(ws_id, session, card::ACTION, json!({ card::SHARES: texts }), s(v, "why").unwrap_or_default(), to.as_deref());
    if status != 200 {
        let e = &out["error"];
        let hint = e["hint"].as_str().unwrap_or("the card couldn't be made").to_string();
        return Err(no("cannot_ask", status, hint).with("reason", e["code"].as_str().unwrap_or_default().to_string()));
    }
    out["workspace"] = who.handle.into();
    Ok(out)
}

// ── remove ───────────────────────────────────────────────────────────

fn remove(who: &Who, body: &[u8]) -> R<Value> {
    let v = json_body(body)?;
    if who.passport().is_none() {
        need_admin(who)?;
    }
    let ws = target_ws(who, s(&v, "workspace"))?;
    let items = asked(&v)?;
    let _lock = crate::compute_node_taken::hold();
    let there = rows(&ws.id)?;
    let person = who.passport().is_none();
    let mut go: Vec<&Row> = Vec::new();
    let mut missing: Vec<String> = Vec::new();
    for it in &items {
        // Found as `compute run` finds it; one it may not name reads like
        // one that isn't shared.
        let id = crate::compute_secrets::find(&ws.id, &ws.handle, person, &[crate::compute_secrets::Ask { name: it.secret.clone(), env: None }]).ok().and_then(|f| f.into_iter().next()).map(|f| f.secret_id);
        let hit = there.iter().find(|r| {
            r.on == "node"
                && Some(&r.grant.secret_id) == id.as_ref()
                && (r.name == it.node || r.node.as_ref().is_some_and(|n| n.id == it.node))
                && it.env.as_ref().is_none_or(|e| r.grant.env_name.as_ref() == Some(e))
        });
        match hit {
            Some(r) if !go.iter().any(|g| g.grant.id == r.grant.id) => go.push(r),
            Some(_) => {}
            None => missing.push(it.text()),
        }
    }
    if !missing.is_empty() {
        let all = there.iter().any(|r| r.on == "all");
        return Err(no(
            "not_shared",
            404,
            format!(
                "nothing was removed: no share with {}'s compute jobs for {} ({CLI_NAME} compute secrets lists them){}",
                ws.handle,
                missing.join(", "),
                if all { format!(". A share for every machine (*) is removed by itself: {CLI_NAME} vault revoke NAME --from 'compute:{}/*'", ws.handle) } else { String::new() }
            ),
        ));
    }
    let actor = match who {
        Who::Owner => Actor::Owner,
        Who::Login { username, .. } => Actor::Login { username: username.clone(), role: if who.is_owner() { k2_vault::Role::Owner } else { k2_vault::Role::Admin } },
        _ => Actor::Agent(k2_vault::AgentActor {
            workspace_id: ws.id.clone(),
            session_id: who.passport().map(|(_, sid)| sid.to_string()),
            shell: matches!(who, Who::Shell { .. }),
            vault_manage: false,
        }),
    };
    let ids: Vec<String> = go.iter().map(|r| r.grant.id.clone()).collect();
    crate::vault::get().and_then(|vault| vault.revoke_many(&ids, &actor)).map_err(refusal)?;
    let running: Vec<Value> = go.iter().flat_map(|r| crate::compute_secrets::running_with(&r.grant.secret_id, &r.grant.consumer)).collect();
    Ok(json!({
        "ok": true,
        "workspace": ws.handle,
        "removed": go.iter().map(|r| json!({ "secret": r.secret, "node": r.name })).collect::<Vec<_>>(),
        "running": running,
    }))
}

#[cfg(test)]
#[path = "compute_secret_routes_tests.rs"]
mod tests;
