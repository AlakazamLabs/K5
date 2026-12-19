//! The one line an owner gets after the update (0.47.7).
//!
//! An admin agent no longer waits for its chat to be refreshed, or for a
//! computer that can fence it, so one that was turned on before can start
//! working again by itself. Its owner is told once, on that agent's Thread:
//! who it is, since when, and where the switch is. K2's own line: no card,
//! no push, nothing to confirm, and never sent to the agent.
//!
//! Only agents that were on when this daemon started: one turned on later
//! was the owner's own step a moment ago. Said once per agent, and after the
//! first boot with nothing left to say, never again ([`DONE`]).

use chrono::{Datelike, TimeZone};
use k2_core::brand::PRODUCT_NAME;
use k2_core::{db, log_debug};

/// `code_migrations`: every agent was told, or there was none.
const DONE: &str = "admin_agent_update_note_0477";
const CODE: &str = "admin_agent.on_since";
/// Tries when a Thread can't be written yet, and how long between them; the
/// next boot goes on after that.
const TRIES: usize = 20;
const AGAIN: std::time::Duration = std::time::Duration::from_secs(30);

/// `12 Oct`, with the year when it isn't this one, on the owner's clock.
fn day(at: i64, now: i64, zone: Option<&str>) -> String {
    fn say<Z: TimeZone>(z: &Z, at: i64, now: i64) -> Option<String>
    where
        Z::Offset: std::fmt::Display,
    {
        let (at, now) = (z.timestamp_opt(at, 0).single()?, z.timestamp_opt(now, 0).single()?);
        let pattern = if at.year() == now.year() { "%-d %b" } else { "%-d %b %Y" };
        Some(at.format(pattern).to_string())
    }
    let said = match zone.and_then(|z| z.parse::<chrono_tz::Tz>().ok()) {
        Some(z) => say(&z, at, now),
        None => say(&chrono::Local, at, now),
    };
    said.unwrap_or_else(|| "an unknown day".to_string())
}

fn text(name: &str, since: &str, several: bool) -> String {
    let is = if several { "one of this server's Admin Agents" } else { "this server's Admin Agent" };
    format!("{name} is {is} (turned on {since}). Settings → Access → Permission Cards.")
}

fn told(ws: &str) -> String {
    format!("{DONE}:{ws}")
}

/// Tell the owner of each agent that was an admin agent before `booted`
/// (unix seconds). `true`: there's nothing left to say, now or later.
pub(crate) fn tell_once(booted: i64, now: i64) -> bool {
    let left = {
        let db = db::shared();
        let conn = db.lock();
        if db::has_code_migration_applied(&conn, DONE) {
            return true;
        }
        match k2_core::admin_agent::acting_since(&conn, booted) {
            Ok(all) => all,
            Err(e) => {
                log_debug!("[admin-agent] the update note waits, the switches can't be read: {e}");
                return false;
            }
        }
    };
    let zone = k2_core::heartbeats::when::default_schedule_zone();
    let mut all_told = true;
    for (ws, since) in &left {
        let said = {
            let db = db::shared();
            let conn = db.lock();
            db::has_code_migration_applied(&conn, &told(ws))
        };
        if said {
            continue;
        }
        let line = text(&super::name_of(ws), &day(*since, now, zone.as_deref()), left.len() > 1);
        match crate::overlay_routes::post_workspace_note(ws, &line, "thread", k2_core::overlay::SystemNotice::info(CODE)) {
            Ok(()) => mark(&told(ws)),
            Err(e) => {
                log_debug!("[admin-agent] the {PRODUCT_NAME} update note for {ws} waits: {e}");
                all_told = false;
            }
        }
    }
    if all_told {
        mark(DONE);
    }
    all_told
}

fn mark(id: &str) {
    let db = db::shared();
    let conn = db.lock();
    db::mark_code_migration_applied(&conn, id, None);
}

/// [`tell_once`] as soon as the database and the Threads are up (blocking;
/// on the admin agents' own background thread).
pub(crate) fn tell_when_ready(booted: i64) {
    for _ in 0..TRIES {
        std::thread::sleep(AGAIN);
        if db::try_shared().is_some() && tell_once(booted, chrono::Utc::now().timestamp()) {
            return;
        }
    }
}

#[cfg(test)]
#[path = "update_note_tests.rs"]
mod tests;
