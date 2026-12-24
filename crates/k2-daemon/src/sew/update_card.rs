//! "An update for chat and calls is ready": one card per server and version.
//!
//! When this build brings a newer chat server than the one running
//! ([`sup::pin_pending`]), the server's owner and admins get one of the
//! product's own Thread cards (every client already draws those). Its button does what
//! Settings → Chat / Voice → Updates does, through the same route entry, as
//! the person who tapped, after the same question Settings asks first
//! ([`Kind::Confirm`]).
//!
//! The health loop calls [`tick`] every minute, and the update route when an
//! update ends. A tick:
//! - posts the card only when the update would start now (the route's own dry
//!   run) and no call or recording is running;
//! - waits [`HELPER_WAIT`] for a root helper that is still the older one,
//!   then says what to do instead;
//! - brings a card nobody answered, or one put away, back after [`AGAIN`];
//! - takes every card down once the server is up to date, whoever did it;
//! - says when an update didn't finish, with the next step.
//!
//! It never pushes. What it remembers is one small record beside the chat
//! server's others ([`RECORD`]), so a restart changes nothing.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};

use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
use k2_core::{log_debug, overlay};
use k2_root_proto::sew::{pinned, version_cmp, UNIT_SEW};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::routes::{handle_env, need_manage};
use super::store::{self, Row};
use super::supervisor::{self as sup, Env};
use crate::caller_who::Who;

/// The card action ([`crate::action_cards::run`]).
pub(crate) const CARD_ACTION: &str = "chat.update";
/// The record's name ([`super::ops::SewOps::record_load`]).
const RECORD: &str = "update-card";
const ROUTE: &str = "/cli/sew/server/upgrade";

/// A card nobody answered, or one put away, comes back after this.
const AGAIN: i64 = 3 * 86_400;
/// How long the root helper may stay behind before the card says so. It
/// follows an update of the daemon by itself, within minutes.
const HELPER_WAIT: i64 = 30 * 60;
/// How long "Chat and calls are up to date." stays.
const DONE_FOR: i64 = 5 * 60;
/// An update that was started but left no trace (the daemon stopped in
/// between) stops counting as running after this.
const LOST_AFTER: i64 = 10 * 60;

pub(crate) const UPDATE: &str = "Update chat and calls";
pub(crate) const UPDATE_NOW: &str = "Update now";
pub(crate) const GOT_IT: &str = "Got it";

/// How long chat and calls are away, wherever a card says it.
const AWAY: &str = "about 11 seconds";
pub(crate) const DONE: &str = "Chat and calls are up to date.";
const NOT_FINISHED: &str = "The update didn’t finish.";
const IN_USE: &str = "Not updated: a call or recording is running. Try again when it ends.";
const ALREADY_RUNNING: &str = "Not updated twice: an update is already running.";
const OUT_OF_DATE: &str = "Not updated: this card is out of date.";
const NOT_STARTED: &str = "Not updated: it couldn’t start. Settings → Cores → Chat / Voice shows more.";
const WHERE: &str = "Settings → Cores → Chat / Voice";

fn ready_words() -> String {
    format!("An update for chat and calls is ready. Chat and calls pause for {AWAY} while it installs.")
}

/// The question Settings asks too before it updates.
fn confirm_words() -> String {
    format!(
        "Update chat and calls now? {PRODUCT_NAME} saves a copy first, then updates. Chat and calls pause for {AWAY}. \
         If anything goes wrong, it goes back to this version by itself."
    )
}

fn updating_words() -> String {
    format!("Updating… this can take a few minutes. Chat and calls pause for {AWAY} of it.")
}

fn helper_words() -> String {
    format!(
        "An update for chat and calls is ready, but this server needs one step first: someone with admin rights runs \
         {CLI_NAME} root-helper update on the server. The update is offered here once that’s done."
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Ready,
    Confirm,
    Helper,
    Failed,
    /// The confirm card, answered: its result line follows the update.
    Updating,
    Done,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Card {
    kind: Kind,
    project: String,
    conversation: String,
    id: String,
    at: i64,
}

/// [`RECORD`]: everything here is about `version`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct State {
    version: String,
    /// First seen; an update that failed before is not this one's news.
    since: i64,
    /// The server was seen at `version`: going back later was a person's step.
    current: bool,
    helper_since: Option<i64>,
    /// No card before this time.
    not_before: Option<i64>,
    /// The card that was put away was the root helper's.
    helper_put_away: bool,
    /// The failed update already told (its end).
    failure_told: Option<i64>,
    card: Option<Card>,
    /// Answered cards that leave the Thread with the last one.
    answered: Vec<Card>,
}

static ONE: Mutex<()> = Mutex::new(());

fn one() -> MutexGuard<'static, ()> {
    ONE.lock().unwrap_or_else(|p| p.into_inner())
}

fn load(env: &Env) -> Option<State> {
    serde_json::from_value(env.ops.record_load(RECORD)?).ok()
}

fn save(env: &Env, st: Option<&State>) -> Result<(), String> {
    let v = st.map(|s| json!(s));
    if v == env.ops.record_load(RECORD) {
        return Ok(());
    }
    env.ops.record_save(RECORD, v.as_ref())
}

// ── the cards ────────────────────────────────────────────────────────

/// Post `kind` on `at` (a project and its conversation), or on the first
/// workspace that has a Thread. No push.
fn post(at: Option<(&str, &str)>, kind: Kind, prompt: &str, option: &str, version: &str, now: i64) -> Option<Card> {
    let step = json!(kind);
    let action = overlay::CardAction {
        id: CARD_ACTION.into(),
        params: json!({"version": version, "step": step, "at": now, "subject": "the chat update"}),
        dedupe: format!("chat-update-{}", step.as_str().unwrap_or_default()),
        result: None,
        view: None,
    };
    let places: Vec<(String, String)> = match at {
        Some((p, c)) => vec![(p.into(), c.into())],
        None => match k2_core::projects_ops::projects_list() {
            Ok(all) => all.into_iter().filter_map(|p| crate::overlay_routes::pinned_chat_of(&p.id).map(|c| (p.id, c))).collect(),
            Err(e) => {
                log_debug!("[chat-update] no workspaces to post on: {e}");
                return None;
            }
        },
    };
    for (project, conversation) in places {
        // The tick replaces it after AGAIN; the hour is slack for that.
        let expires = overlay::now_secs() + AGAIN + 3600;
        let audience = crate::overlay_routes::CardAudience::Logins(Vec::new());
        match crate::overlay_routes::present_action_card(Some(&conversation), &project, prompt, &[option], action.clone(), true, expires, audience) {
            Ok(crate::overlay_routes::Presented::Card { id, .. }) => return Some(Card { kind, project, conversation, id, at: now }),
            other => log_debug!("[chat-update] card on {project}: {other:?}"),
        }
    }
    None
}

/// Take a card nobody answered down.
fn take_down(card: Option<Card>) {
    let Some(c) = card else { return };
    if !matches!(state_of(&c), Seen::Open) {
        return;
    }
    match overlay::void_card(&c.conversation, &c.project, &c.id, None) {
        Ok(cb) => crate::overlay_routes::publish_action_frame(&cb),
        Err(e) => log_debug!("[chat-update] take down {}: {e}", c.id),
    }
}

/// Take answered cards out of the Thread.
fn clear_answered(cards: &mut Vec<Card>) {
    for c in cards.drain(..) {
        match overlay::retire_answered_action_card(&c.conversation, &c.id) {
            Ok(cb) => crate::overlay_routes::publish_action_frame(&cb),
            Err(e) => log_debug!("[chat-update] retire {}: {e}", c.id),
        }
    }
}

/// Write the line under an answered card's button.
fn say(c: &Card, message: &str) -> bool {
    match overlay::record_action_result(&c.conversation, &c.id, json!({"message": message})) {
        Ok(cb) => {
            crate::overlay_routes::publish_action_frame(&cb);
            true
        }
        Err(e) => {
            log_debug!("[chat-update] result on {}: {}", c.id, String::from(e));
            false
        }
    }
}

enum Seen {
    Open,
    /// Answered, dismissed, expired or gone, at this time.
    Closed(i64),
}

fn state_of(c: &Card) -> Seen {
    match overlay::get_thread_doc(&c.conversation, &c.id) {
        Ok(Some(d)) if d.is_pending_choice() && !d.is_due(overlay::now_secs()) => Seen::Open,
        Ok(Some(d)) => Seen::Closed(d.choice.and_then(|c| c.answered_at).unwrap_or(c.at)),
        Ok(None) => Seen::Closed(c.at),
        // Unreadable now: leave it, the next tick looks again.
        Err(_) => Seen::Open,
    }
}

// ── what the server says ─────────────────────────────────────────────

/// Is anybody in a call, or is a recording running? `Err`: it can't be told.
fn in_use(env: &Env) -> Result<bool, String> {
    if !env.ops.unit(UNIT_SEW).is_active() {
        return Ok(false);
    }
    let s = sup::mgmt(env, "GET", "/mgmt/v1/status", None).map_err(|e| e.to_string())?;
    let n = |p: &str| s.pointer(p).and_then(Value::as_u64);
    if s.pointer("/voice/enabled") == Some(&json!(true)) && n("/voice/calls").is_none() {
        return Err("the chat server doesn't say how many calls are running".into());
    }
    Ok(["/voice/calls", "/voice/participants", "/voice/media/calls_active", "/recording/active"].iter().any(|p| n(p).unwrap_or(0) > 0))
}

enum Start {
    Would,
    HelperBehind,
    Not(String),
}

/// Would the update start now? The route's own dry run.
fn would_start(env: &Env) -> Start {
    match sup::upgrade_begin(env, &sup::UpgradeRequest { dry_run: true, ..Default::default() }) {
        Ok(Err(v)) if v["dryRun"] == true => Start::Would,
        Ok(_) => Start::Not("already current".into()),
        Err(f) if matches!(f.code, "helper_outdated" | "helper_needed") => Start::HelperBehind,
        Err(f) => Start::Not(format!("{}: {}", f.code, f.hint)),
    }
}

/// How the last update to `version` ended, when it ended since `since`.
struct Ended {
    at: i64,
    done: bool,
}

fn ended(row: &Row, version: &str, since: i64) -> Option<Ended> {
    let p = row.upgrade_progress.as_ref()?;
    let at = p["finishedAt"].as_i64().filter(|t| *t >= since)?;
    let result = p["result"].as_str()?;
    // The speech model's step is retried by itself.
    (p["to"] == version && p["recordingOnly"] != true).then(|| Ended { at, done: result == "done" })
}

/// The words and the button after an update that didn't finish.
fn failed_words(row: &Row, pending: bool) -> (String, &'static str) {
    if pending {
        return (format!("The update for chat and calls didn’t finish. Chat is still on the previous version and works as before. You can try again here, or later in {WHERE}."), UPDATE);
    }
    if row.status == "error" {
        return (format!("The update for chat and calls didn’t finish, and chat needs a person’s help. Next: run {CLI_NAME} hostchat doctor on this server, or open {WHERE}."), GOT_IT);
    }
    (format!("Chat is up to date, but the update for calls didn’t finish. Next: run {CLI_NAME} hostchat status on this server; it says what to do."), GOT_IT)
}

// ── the tick ─────────────────────────────────────────────────────────

/// One look (headless). See the module's words.
pub(crate) fn tick(env: &Env) {
    let _one = one();
    look(env);
}

fn look(env: &Env) {
    let before = load(env);
    let (released, row) = (env.ops.sew_released(), store::load());
    let Some(row) = row.filter(|_| released) else {
        if let Some(mut st) = before {
            take_down(st.card.take());
            clear_answered(&mut st.answered);
            log_save(env, None);
        }
        return;
    };
    let (now, version) = (env.ops.now(), pinned().version);
    let mut st = match before {
        Some(s) if s.version == version => s,
        other => {
            if let Some(mut old) = other {
                take_down(old.card.take());
                clear_answered(&mut old.answered);
            }
            State { version: version.into(), since: now, ..Default::default() }
        }
    };
    decide(env, &mut st, &row, now);
    log_save(env, Some(&st));
}

fn log_save(env: &Env, st: Option<&State>) {
    if let Err(e) = save(env, st) {
        log_debug!("[chat-update] record not saved: {e}");
    }
}

fn decide(env: &Env, st: &mut State, row: &Row, now: i64) {
    let end = ended(row, &st.version, st.since);
    let started = st.card.clone().filter(|c| c.kind == Kind::Updating);
    if row.status == "upgrading" {
        if started.is_none() {
            take_down(st.card.take());
        }
        return;
    }
    if env.latch.load(std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    let pending = sup::pin_pending_for(Some(row), &st.version).is_some();
    let current = !pending
        && matches!(row.status.as_str(), "running" | "degraded" | "stopped")
        && row.installed_version.as_deref().and_then(|v| version_cmp(v, &st.version)).is_some_and(|o| o != Ordering::Less);

    // The update this card started: say how it went.
    if let Some(c) = started {
        let mine = end.as_ref().filter(|e| e.at >= c.at);
        let words = match mine {
            Some(e) if e.done => DONE,
            Some(_) => NOT_FINISHED,
            None if current => DONE,
            None if now - c.at < LOST_AFTER => return,
            None => NOT_FINISHED,
        };
        // Its answer is written right after the update starts: a very short
        // update can end first, then the next tick says it.
        if !say(&c, words) && now - c.at < LOST_AFTER {
            return;
        }
        if words == DONE {
            st.card = Some(Card { kind: Kind::Done, at: now, ..c });
        } else {
            st.answered.push(c);
            st.card = None;
        }
    }
    if let Some(c) = st.card.clone().filter(|c| c.kind == Kind::Done) {
        if now - c.at < DONE_FOR {
            return;
        }
        st.answered.push(c);
        st.card = None;
    }

    if let Some(e) = end.as_ref().filter(|e| !e.done) {
        if st.failure_told != Some(e.at) {
            take_down(st.card.take());
            let (words, button) = failed_words(row, pending);
            if let Some(c) = post(None, Kind::Failed, &words, button, &st.version, now) {
                st.card = Some(c);
                st.failure_told = Some(e.at);
            }
            return;
        }
    } else if st.card.as_ref().is_some_and(|c| c.kind == Kind::Failed) {
        take_down(st.card.take());
    }

    if !pending {
        if !st.card.as_ref().is_some_and(|c| c.kind == Kind::Failed) {
            take_down(st.card.take());
        }
        if st.card.is_none() {
            clear_answered(&mut st.answered);
        }
        st.current |= current;
        return;
    }
    if std::mem::take(&mut st.current) {
        // It was up to date and went back: a person did that just now.
        st.not_before = Some(now + AGAIN);
        st.helper_put_away = false;
    }

    let mut helper_up = false;
    if let Some(c) = st.card.clone() {
        match state_of(&c) {
            Seen::Open if now - c.at < AGAIN => {
                if c.kind != Kind::Helper {
                    return;
                }
                helper_up = true;
            }
            // Left alone all that time: a fresh one takes its place.
            Seen::Open => take_down(st.card.take()),
            Seen::Closed(at) => {
                st.not_before = Some(at + AGAIN);
                st.helper_put_away = c.kind == Kind::Helper;
                st.card = None;
                st.answered.push(c);
            }
        }
    }
    let away = st.not_before.is_some_and(|t| now < t);
    if away && !st.helper_put_away {
        return;
    }
    match would_start(env) {
        Start::Would => {
            st.helper_since = None;
            if helper_up {
                take_down(st.card.take());
            }
            match in_use(env) {
                Ok(false) => {}
                Ok(true) => return,
                Err(e) => return log_debug!("[chat-update] calls: {e}"),
            }
            st.card = post(None, Kind::Ready, &ready_words(), UPDATE, &st.version, now);
        }
        Start::HelperBehind => {
            let since = *st.helper_since.get_or_insert(now);
            if !helper_up && !away && now - since >= HELPER_WAIT {
                st.card = post(None, Kind::Helper, &helper_words(), GOT_IT, &st.version, now);
            }
        }
        Start::Not(why) => log_debug!("[chat-update] not offered: {why}"),
    }
}

// ── a person's tap ───────────────────────────────────────────────────

fn person(by: &str) -> Option<Who> {
    if crate::session_author::is_owner_token(by) {
        return Some(Who::Owner);
    }
    if k2_core::connect_users::is_reserved_username(by) {
        return None;
    }
    k2_core::connect_users::role_for_user(by).map(|role| Who::Login { username: by.to_string(), role })
}

/// Who answers or puts away these cards: the people who may update chat in
/// Settings (the route's own check).
pub(crate) fn may(by: &str, verb: &str) -> Result<(), String> {
    match person(by) {
        Some(who) if need_manage(&who).is_ok() => Ok(()),
        _ => Err(format!("only this server's owner or an admin {verb} this card (the same people as {WHERE})")),
    }
}

/// The environment of an answer, and whether its update runs behind it.
fn answer_env() -> (Env<'static>, bool) {
    #[cfg(test)]
    if let Some(e) = tests::answer_env() {
        return (e, false);
    }
    (sup::live(), true)
}

/// A person's tap (the answer route already checked who, and the option).
pub(crate) fn run_card(params: &Value, answer: &str, by: &str) -> Result<Value, String> {
    if answer == GOT_IT {
        return Ok(json!({"message": "Noted."}));
    }
    let who = person(by).ok_or(OUT_OF_DATE)?;
    let (env, behind) = answer_env();
    let env = &env;
    let before = {
        let _one = one();
        let st = load(env).filter(|s| params["version"] == s.version.as_str() && s.version == pinned().version).ok_or(OUT_OF_DATE)?;
        let row = store::load().ok_or(OUT_OF_DATE)?;
        let up = st.card.clone().ok_or(OUT_OF_DATE)?;
        if row.status == "upgrading" || up.kind == Kind::Updating {
            return Err(ALREADY_RUNNING.into());
        }
        if sup::pin_pending_for(Some(&row), &st.version).is_none() {
            look(env);
            return Err(DONE.into());
        }
        if params["step"] != json!(up.kind) || params["at"] != up.at {
            return Err(OUT_OF_DATE.into());
        }
        match would_start(env) {
            Start::Would => {}
            Start::HelperBehind => return Err(helper_words()),
            Start::Not(why) => {
                log_debug!("[chat-update] {by}: {why}");
                return Err(NOT_STARTED.into());
            }
        }
        if in_use(env).map_err(|e| {
            log_debug!("[chat-update] calls: {e}");
            NOT_STARTED
        })? {
            return Err(IN_USE.into());
        }
        let mut next = st.clone();
        let now = env.ops.now();
        match (answer, up.kind) {
            (UPDATE, Kind::Ready | Kind::Failed) => {
                let c = post(Some((&up.project, &up.conversation)), Kind::Confirm, &confirm_words(), UPDATE_NOW, &st.version, now).ok_or(NOT_STARTED)?;
                next.answered.push(up);
                next.card = Some(c);
                save(env, Some(&next))?;
                return Ok(json!({"message": "Confirm it on the next card."}));
            }
            (UPDATE_NOW, Kind::Confirm) => {
                next.card = Some(Card { kind: Kind::Updating, at: now, ..up });
                save(env, Some(&next))?;
            }
            _ => return Err(OUT_OF_DATE.into()),
        }
        st
    };
    let r = handle_env(*env, ROUTE, &who, b"{}", &HashMap::new(), behind);
    if r.status.starts_with('2') {
        return Ok(json!({"message": updating_words()}));
    }
    log_debug!("[chat-update] {by}: {}", r.body);
    let _one = one();
    save(env, Some(&before))?;
    Err(NOT_STARTED.into())
}

#[cfg(test)]
#[path = "update_card_tests.rs"]
mod tests;
