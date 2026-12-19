//! Retiring an agent and bringing one back, on a card (0.47.7).
//!
//! - `agent.retire-and-keep agent= note= successor=`: retire an agent. It
//!   stops working here and is kept (`agent_retirement_routes`).
//! - `agent.unretire agent=`: bring a retired one back.
//!
//! `k2 agent retire` and `unretire` refuse an agent with `person_only`; the
//! refusal ends with the line that asks with one of these. They name the
//! agent the request named, the asker's own or another. Not `agent.retire`,
//! which is from before 0.47.7 and removes the asker's own workspace
//! ([`super::own_workspace`]).
//!
//! **Who answers:** whoever may do it directly, the owner or an Admin. On
//! Allow the route's own handler runs as the person who clicked. The rule
//! is the one for removing an agent: only an Admin Agent does it without a
//! card, by its policy (`admin_agent::act::retirement_step`); "Let this
//! agent hire agents" doesn't cover it.
//!
//! **Stale:** the agent is gone, or already retired (already back).

use k2_core::permission::catalog::{
    ActionSpec, Area, Direction, Expiry, Floor, Grant, NotCardableSpec, ParamFrom, ParamKind, ParamSpec, Proof, SettingsRef,
    Undo, Wall, WallCoverage, WallMatch, WallMethod, Words,
};
use k2_core::product_name;
use serde_json::{json, Value};

use super::held::{error_of, route_floor, text_param};
use super::switches::applied;
use super::{Answerer, Applied, Check, Ctx, Registered};
use crate::agent_retirement_routes::{self as routes, CLEAR, SET};
use crate::sidecar_routes::Caller;

pub(crate) const RETIRE_ACTION: &str = "agent.retire-and-keep";
pub(crate) const UNRETIRE_ACTION: &str = "agent.unretire";

const SETTINGS: SettingsRef = SettingsRef { page: "workspaces/{agent}", path: "right-click {agent} in the agent list" };

const fn text(key: &'static str, required: bool) -> ParamSpec {
    ParamSpec { key, kind: ParamKind::Text, required, list: false, choices: &[] }
}

const fn spec(id: &'static str, params: &'static [ParamSpec], words: Words, walls: &'static [Wall]) -> ActionSpec {
    ActionSpec {
        id,
        area: Area::Misc,
        params,
        floor: Floor::Admin,
        direction: Direction::Loosen,
        grant: Grant::OneTime,
        proof: Proof::Click,
        expiry: Expiry::STANDARD,
        words,
        undo: Undo::None,
        settings: SETTINGS,
        walls,
        coverage: WallCoverage::Code,
        form: None,
        machine_hints: &[],
    }
}

pub(crate) static RETIRE: ActionSpec = spec(
    RETIRE_ACTION,
    &[text("agent", true), text("note", false), text("successor", false)],
    Words {
        setting: "{agent}'s retirement",
        what_changes: "Retire {agent}: it stops working here and is kept",
        consequences: concat!(
            "{agent}'s open sessions close now, a heartbeat in the middle of a run too. Its heartbeats, reminders and jobs are turned off, its open cards are closed and its permissions are turned off. ",
            product_name!(),
            " keeps its folder, Thread and history. {told} The owner or an admin can bring it back; nothing that was turned off comes back by itself."
        ),
        scope: "{agent}",
        duration: "until someone brings it back",
        retry: "",
    },
    &[Wall {
        matches: WallMatch::Code { status: 403, code: "person_only" },
        route_prefix: SET,
        method: WallMethod::Post,
        params: &[
            ("agent", ParamFrom::Body("/q")),
            ("note", ParamFrom::Body("/note")),
            ("successor", ParamFrom::Body("/successor")),
        ],
    }],
);

pub(crate) static UNRETIRE: ActionSpec = spec(
    UNRETIRE_ACTION,
    &[text("agent", true)],
    Words {
        setting: "{agent} working here",
        what_changes: "Bring {agent} back: it can work here again",
        consequences: "Messages reach {agent} again and it can start sessions. Its heartbeats, reminders, jobs and permissions stay off until a person turns each one on, and the cards that were closed stay closed.",
        scope: "{agent}",
        duration: "until someone retires it again",
        retry: "",
    },
    &[Wall {
        matches: WallMatch::Code { status: 403, code: "person_only" },
        route_prefix: CLEAR,
        method: WallMethod::Post,
        params: &[("agent", ParamFrom::Body("/q"))],
    }],
);

/// `{told}`: what a sender will read, from the note and successor asked for.
pub(crate) fn with_computed(action: &str, ctx: &Ctx) -> Option<Ctx> {
    if action != RETIRE_ACTION {
        return None;
    }
    let mut out = ctx.clone();
    let agent = text_param(ctx, "agent").unwrap_or("that agent");
    let mut told = format!("Anyone who messages {agent} is told that it no longer works here");
    if let Some(s) = text_param(ctx, "successor") {
        told.push_str(&format!(" and to ask {s} instead"));
    }
    if let Some(n) = text_param(ctx, "note") {
        told.push_str(&format!(", with this note: \"{n}\""));
    }
    told.push('.');
    out.params.insert("told".into(), json!(told));
    Some(out)
}

/// The refused answer as the card's check: already done (retired already,
/// or back already), else the reason it can't go ahead.
fn moved(r: &crate::cli_response::CliResponse) -> Check {
    let v: Value = serde_json::from_str(&r.body).unwrap_or(Value::Null);
    let (code, why) = error_of(&v, "refused");
    match code.as_str() {
        "already_retired" | "not_retired" => Check::AlreadyDone,
        _ => Check::Moved(why),
    }
}

/// A person answers these cards; an Admin Agent acts by its own policy
/// step, never by Allow on an agent's card.
fn person_only(who: &Answerer) -> Result<(), Applied> {
    match who {
        Answerer::AdminAgent(_) => Err(Applied::Refused { code: "person_only".into(), message: "a person answers this card: an Admin Agent retires or brings back by its own step".into() }),
        Answerer::OwnerToken | Answerer::Login { .. } => Ok(()),
    }
}

fn set_body(ctx: &Ctx) -> Value {
    let get = |k: &str| text_param(ctx, k).unwrap_or_default();
    json!({ "q": get("agent"), "note": get("note"), "successor": get("successor") })
}

fn check_retire(ctx: &Ctx) -> Check {
    if text_param(ctx, "note").is_some_and(crate::permission::routes::secret_shaped) {
        return Check::Moved("the note looks like it holds a secret, and everyone who messages the agent would see it: write it without".into());
    }
    match routes::check_set(set_body(ctx).to_string().as_bytes()) {
        Ok(()) => Check::Needed,
        Err(r) => moved(&r),
    }
}

fn check_unretire(ctx: &Ctx) -> Check {
    match routes::check_clear(set_body(ctx).to_string().as_bytes()) {
        Ok(()) => Check::Needed,
        Err(r) => moved(&r),
    }
}

fn caller_of(who: &Answerer) -> Caller {
    match who {
        Answerer::OwnerToken => Caller::Owner,
        Answerer::Login { user, .. } => Caller::Login { username: user.clone() },
        // Refused before ([`person_only`]); never a person.
        Answerer::AdminAgent(_) => Caller::Invalid,
    }
}

fn apply_retire(ctx: &Ctx, who: &Answerer, _confirm: Option<&str>) -> Applied {
    if let Err(refused) = person_only(who) {
        return refused;
    }
    if let Err(refused) = route_floor(SET, who) {
        return refused;
    }
    let r = routes::handle_set(caller_of(who), true, set_body(ctx).to_string().as_bytes(), "permission-card");
    let agent = text_param(ctx, "agent").unwrap_or("that agent");
    applied(&r, format!("{agent} is retired. Its folder, Thread and history are kept."))
}

fn apply_unretire(ctx: &Ctx, who: &Answerer, _confirm: Option<&str>) -> Applied {
    if let Err(refused) = person_only(who) {
        return refused;
    }
    if let Err(refused) = route_floor(CLEAR, who) {
        return refused;
    }
    let agent = text_param(ctx, "agent").unwrap_or("that agent").to_string();
    let body = json!({ "q": agent }).to_string();
    let r = routes::handle_clear(caller_of(who), true, body.as_bytes(), "permission-card");
    let v: Value = serde_json::from_str(&r.body).unwrap_or(Value::Null);
    applied(&r, format!("{agent} can work here again. {}", routes::off_words(&v["off"])))
}

pub(crate) fn actions() -> Vec<Registered> {
    vec![
        Registered { spec: &RETIRE, check: check_retire, apply: apply_retire },
        Registered { spec: &UNRETIRE, check: check_unretire, apply: apply_unretire },
    ]
}

pub(crate) fn not_cardable() -> Vec<&'static NotCardableSpec> {
    Vec::new()
}

#[cfg(test)]
#[path = "agent_retirement_tests.rs"]
mod tests;
