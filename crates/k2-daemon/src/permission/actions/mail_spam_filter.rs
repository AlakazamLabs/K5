//! `mail.spam-filter mode=<off|learning|on|before|start-over>` (0.47.1): an agent
//! asks a person to set this server's "Self-learning filter" (hosted mail),
//! or to start it over. `k2 hostmail spam filter <mode>` (`POST
//! /cli/mail/spam-filter {mode}`) is a person's: an agent is refused
//! `owner_only` (the route is owner/admin on both methods and never opened
//! by "manage hosted mail"), and with cards on that refusal ends with this
//! card's line.
//!
//! - **Who answers:** the route's floor, an Admin (the owner token, an Owner
//!   or an Admin login). Proof: a click, like Settings.
//! - **On Allow:** [`crate::mail::spam_filter::apply_change`] (what the
//!   route and Settings run) as the person who clicked. Once. `on` is still
//!   refused there until people have marked enough mail of both kinds.

use k2_core::permission::catalog::{
    ActionSpec, Area, Direction, Expiry, Floor, Grant, NotCardableSpec, ParamFrom, ParamKind, ParamSpec, Proof, SettingsRef, Undo,
    Wall, WallCoverage, WallMatch, WallMethod, Words,
};
use k2_core::{cli_name, product_name};

use super::held::text_param;
use super::switches::applied;
use super::{Answerer, Applied, Check, Ctx, Registered};
use crate::mail::self_learning as filter;
use crate::mail::spam_filter::{self, Change};

pub(crate) const ACTION: &str = "mail.spam-filter";
pub(crate) const ROUTE: &str = spam_filter::ROUTE;
pub(crate) const MODES: [&str; 5] = ["off", "learning", "on", "before", "start-over"];

pub(crate) static SPAM_FILTER: ActionSpec = ActionSpec {
    id: ACTION,
    area: Area::Mail,
    params: &[ParamSpec { key: "mode", kind: ParamKind::Choice, required: true, list: false, choices: &MODES }],
    floor: Floor::Admin,
    direction: Direction::Loosen,
    grant: Grant::OneTime,
    proof: Proof::Click,
    expiry: Expiry::STANDARD,
    words: Words {
        setting: "this server's self-learning spam filter",
        what_changes: "Set the self-learning spam filter to {mode}",
        consequences: "Hosted mail on this server only. off: the filter neither learns nor scores. learning: it learns from what people mark and never moves mail. on: its verdict counts, kept below the spam line so it never sends a message to Junk alone (allowed only once people have marked 200 of each kind in learning). before: it works as it did before these modes came, and can send a message to Junk alone. start-over: it drops its model and the examples nobody marked, keeps what people marked, and restarts the mail server: mail can't be reached for some seconds. The rule checks (DKIM, SPF, DMARC, lists, links) always run. {ws} gets no other access to mail.",
        scope: "this server's hosted mail",
        duration: "until someone changes it again",
        retry: "",
    },
    undo: Undo::None,
    settings: SettingsRef { page: "email-hosting", path: concat!(cli_name!(), " hostmail spam filter <mode> (a terminal outside ", product_name!(), ")") },
    walls: &[Wall {
        matches: WallMatch::Code { status: 403, code: "owner_only" },
        route_prefix: ROUTE,
        method: WallMethod::Post,
        params: &[("mode", ParamFrom::Body("/mode"))],
    }],
    coverage: WallCoverage::PrefixOnly,
    form: None,
    machine_hints: &[],
};

fn change_of(ctx: &Ctx) -> Result<Change, String> {
    let word = text_param(ctx, "mode").ok_or("say which: mode=off|learning|on|before|start-over")?;
    spam_filter::parse_change(word)
}

fn check(ctx: &Ctx) -> Check {
    match change_of(ctx) {
        Err(e) => Check::Moved(e),
        Ok(Change::StartOver) => Check::Needed,
        // The route's own answer, so the card never says something else.
        Ok(Change::Mode(mode)) => match filter::load().and_then(|r| filter::may_choose(&r, mode)) {
            Ok(true) => Check::Needed,
            Ok(false) => Check::AlreadyDone,
            Err(e) => Check::Moved(e),
        },
    }
}

fn apply(ctx: &Ctx, who: &Answerer, _confirm: Option<&str>) -> Applied {
    let change = match change_of(ctx) {
        Ok(c) => c,
        Err(e) => return Applied::Refused { code: "bad_params".into(), message: e },
    };
    if let Err(r) = super::switches::route_floor(who, ROUTE) {
        return applied(&r, "");
    }
    let r = spam_filter::apply_change(change, &who.stamp());
    let done = match change {
        // The route's own words: done, and how long mail was away.
        Change::StartOver => serde_json::from_str::<serde_json::Value>(&r.body)
            .ok()
            .and_then(|v| v["hint"].as_str().map(|h| format!("The {}.", h.trim_start_matches("the "))))
            .unwrap_or_else(|| "The self-learning spam filter started over.".into()),
        Change::Mode(m) => format!("The self-learning spam filter is {} now ({}).", m.as_str(), spam_filter::mode_words(m)),
    };
    applied(&r, done)
}

pub(crate) fn actions() -> Vec<Registered> {
    vec![Registered { spec: &SPAM_FILTER, check, apply }]
}

pub(crate) fn not_cardable() -> Vec<&'static NotCardableSpec> {
    Vec::new()
}

#[cfg(test)]
#[path = "mail_spam_filter_tests.rs"]
mod tests;
