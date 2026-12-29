//! A person's look back at their year: what THEY did (messages they wrote to
//! agents, questions they answered) and what THEIR agents did. Never the
//! server's totals and never another person's numbers.
//!
//! **Counted only when that person asks.** Nothing here runs by itself, and
//! nothing is kept but the answer, for [`KEEP`], in memory. On disk are only
//! the person's own yes or no ([`choice`]) and since when which login is the
//! owner's connection ([`link`]).
//!
//! **Whose row is it?** Only a stamp the daemon took from the caller's
//! credential counts ([`who`]). A row that doesn't know its person is left
//! out, never given to somebody.
//!
//! **Their agents** ([`gather`]): the ones they wrote to, or answered a card or
//! ticket of, this year, that are still on this server.
//!
//! Counts, ids, agents' names and days leave this module: no text, no path, no
//! tokens or cost, no other person's name.

pub mod choice;
mod gather;
pub mod link;
mod scenes;
pub mod who;

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use chrono::{Datelike, NaiveDate, TimeZone, Utc};
use chrono_tz::Tz;
use serde_json::Value;

pub use who::{Asker, Person};

/// The first year there is a look back for.
pub const FIRST_YEAR: i32 = 2026;

/// How long an answer is kept for the same person, year and zone.
const KEEP: Duration = Duration::from_secs(300);
/// Answers kept per person.
const KEEP_EACH: usize = 2;
/// The least time from the end of one count to the next for the same person.
const PAUSE: Duration = Duration::from_secs(3);

/// The year asked for, as whole days in the asking person's zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub year: i32,
    pub tz: Tz,
    /// Unix seconds: 1 January 00:00 in `tz`.
    pub from: i64,
    /// Unix seconds: the next 1 January 00:00 in `tz`, or now if that is
    /// earlier. Not part of the year.
    pub until: i64,
}

impl Span {
    pub fn of(year: i32, tz: Tz, now: i64) -> Span {
        Span { year, tz, from: new_year(year, tz), until: new_year(year + 1, tz).min(now + 1) }
    }

    pub fn has(&self, at: i64) -> bool {
        at >= self.from && at < self.until
    }

    pub fn day(&self, at: i64) -> NaiveDate {
        self.local(at).date_naive()
    }

    pub fn local(&self, at: i64) -> chrono::DateTime<Tz> {
        Utc.timestamp_opt(at, 0).single().unwrap_or_default().with_timezone(&self.tz)
    }
}

/// 1 January 00:00 in `tz`, or the first moment after it in a zone that skips
/// midnight that day.
fn new_year(year: i32, tz: Tz) -> i64 {
    let day = NaiveDate::from_ymd_opt(year, 1, 1).unwrap_or_default();
    (0..24)
        .filter_map(|h| day.and_hms_opt(h, 0, 0))
        .find_map(|t| tz.from_local_datetime(&t).earliest())
        .map_or(0, |t| t.timestamp())
}

/// `year` as asked: digits, from [`FIRST_YEAR`] to the year it is now in `tz`.
pub fn parse_year(raw: Option<&str>, tz: Tz, now: i64) -> Option<i32> {
    let y: i32 = raw.map(str::trim).filter(|y| y.len() == 4 && y.bytes().all(|b| b.is_ascii_digit()))?.parse().ok()?;
    let this = Utc.timestamp_opt(now, 0).single()?.with_timezone(&tz).year();
    (FIRST_YEAR..=this).contains(&y).then_some(y)
}

/// An IANA zone name, named by the asking page. None: not one.
pub fn parse_zone(raw: Option<&str>) -> Option<Tz> {
    raw.map(str::trim).filter(|z| !z.is_empty() && z.len() <= 64)?.parse().ok()
}

/// What an answer was counted for, beside the person's key.
#[derive(Debug, Clone, PartialEq, Eq)]
struct For {
    person: Person,
    admin: bool,
    year: i32,
    tz: Tz,
}

/// One person's answers, the newest last, and when their last count ended.
#[derive(Default)]
struct Kept {
    answers: Vec<(For, Instant, Value)>,
    counted: Option<Instant>,
}

fn kept() -> &'static Mutex<HashMap<String, Kept>> {
    static KEPT: OnceLock<Mutex<HashMap<String, Kept>>> = OnceLock::new();
    KEPT.get_or_init(Default::default)
}

/// Why there is no answer now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum No {
    /// This person had a count a moment ago: ask again in so many seconds.
    Busy(u64),
    /// What says who wrote what couldn't be read.
    Unread(String),
}

/// `person`'s look back. `admin`: they may see the message log and usage on
/// this server today (Owner, Admin); without it the scenes built on them are
/// `withheld`. The caller lets one count run at a time; no lock is held here
/// while it does.
pub fn answer(person: &Person, year: i32, tz: Tz, admin: bool, now: i64) -> Result<Value, No> {
    let what = For { person: person.clone(), admin, year, tz };
    {
        let mut all = kept().lock().unwrap_or_else(|p| p.into_inner());
        all.retain(|_, k| {
            k.answers.retain(|(_, at, _)| at.elapsed() < KEEP);
            !k.answers.is_empty() || k.counted.is_some_and(|at| at.elapsed() < PAUSE)
        });
        if let Some(k) = all.get(&person.key) {
            if let Some((_, _, v)) = k.answers.iter().find(|(f, _, _)| *f == what) {
                return Ok(v.clone());
            }
            if let Some(left) = k.counted.and_then(|at| PAUSE.checked_sub(at.elapsed())).filter(|l| !l.is_zero()) {
                return Err(No::Busy(left.as_secs() + 1));
            }
        }
    }
    let counted = count(person, Span::of(year, tz, now), admin, now);
    let mut all = kept().lock().unwrap_or_else(|p| p.into_inner());
    let mine = all.entry(person.key.clone()).or_default();
    mine.counted = Some(Instant::now());
    let v = counted.map_err(No::Unread)?;
    // Never kept: the next request after a login is linked is that login's.
    if v["who"] != who::NOT_LINKED {
        mine.answers.push((what, Instant::now(), v.clone()));
        let old = mine.answers.len().saturating_sub(KEEP_EACH);
        mine.answers.drain(..old);
    }
    Ok(v)
}

/// [`answer`] counted anew.
pub(crate) fn count(person: &Person, span: Span, admin: bool, now: i64) -> Result<Value, String> {
    if person.not_linked() {
        return Ok(scenes::not_linked(&span, now));
    }
    Ok(match gather::gather(person, &span, admin)? {
        gather::Outcome::NotLinked => scenes::not_linked(&span, now),
        gather::Outcome::Found(found) => scenes::build(&found, &span, now),
    })
}

/// A source that couldn't be read: its scenes are left out, and the log says
/// which.
fn unread(source: &str, e: impl std::fmt::Display) {
    crate::log_debug!("[look-back] {source} not read: {e}");
}
