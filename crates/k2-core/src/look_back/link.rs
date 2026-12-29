//! Since when the owner's connection (the owner token) is the login linked to
//! it now. One small file beside the choices: the settings only say who is
//! linked, not since when, nor who was before.
//!
//! - The FIRST login ever linked counts back to the day it was made.
//! - Every later change counts only from the moment of the change.
//! - Several linked, or none: nobody. When one of several goes, the one left
//!   inherits nothing.
//! - In doubt nothing over that connection counts: no record, one that can't
//!   be read, or one that names another login than the settings do.
//!
//! The first start with this version writes the record, whoever is linked then
//! being the first, and puts a mark into the database ([`MARK`]). A record that
//! is missing beside the mark was lost: somebody may have been linked before.

use std::sync::atomic::{AtomicBool, Ordering};

use chrono::Utc;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use super::who::sole_linked;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    /// Somebody was linked before: the next one linked isn't the first.
    pub taken: bool,
    /// The one login linked, by its key; None: none, or several.
    pub login: Option<String>,
    /// Unix seconds the link counts from; 0: from the login's own beginning.
    pub from: i64,
}

static FILE: Mutex<()> = Mutex::new(());

fn path() -> std::path::PathBuf {
    super::choice::path().with_file_name("link.json")
}

/// `Ok(None)`: never written.
fn load() -> Result<Option<Link>, String> {
    match std::fs::read(path()) {
        Ok(raw) => serde_json::from_slice(&raw).map(Some).map_err(|e| format!("look-back link: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("look-back link: {e}")),
    }
}

/// What the record says after the settings name `linked` (`Err(())`: several).
fn next(before: Link, linked: Result<Option<String>, ()>, now: i64) -> Link {
    match linked {
        Ok(login) if login == before.login => before,
        Ok(None) => Link { login: None, from: now, ..before },
        Err(()) if before.taken && before.login.is_none() => before,
        Err(()) => Link { taken: true, login: None, from: now },
        Ok(login) => Link { taken: true, login, from: if before.taken { now } else { 0 } },
    }
}

/// Write down who is linked now. Called by the one writer of the login store
/// and the one writer of the settings, so by whatever changes a role, turns a
/// login off, removes one or changes the list. Failing leaves the old record,
/// which then names another login than those do: nothing counts.
///
/// A record missing after the start was lost. Before it, only [`note_start`] can
/// say what a missing one means; this can't ask the database, since it runs
/// under either writer's lock and so takes none but its own.
pub fn note() {
    write_down(|| STARTED.load(Ordering::SeqCst).then(|| Link { taken: true, login: None, from: now() }));
}

/// [`note_start`] ran in this process.
static STARTED: AtomicBool = AtomicBool::new(false);

/// [`note`] at every start, before anybody can change a thing: here a missing
/// record is written, too.
pub fn note_start() {
    let marked = crate::db::read(|c| {
        c.query_row("SELECT EXISTS (SELECT 1 FROM code_migrations WHERE id = ?1)", [MARK], |r| r.get::<_, bool>(0))
    });
    let lost = marked.unwrap_or_else(|e| {
        super::unread("the link's mark", e);
        true
    }) || super::choice::path().exists();
    write_down(|| Some(Link { taken: lost, login: None, from: now() }));
    if path().exists() {
        crate::db::mark_code_migration_applied(&crate::db::shared().lock(), MARK, None);
    }
    STARTED.store(true, Ordering::SeqCst);
}

/// In the database's list of what was done once: the record was written.
const MARK: &str = "look_back_link_noted";

/// `missing`: what a missing record stands for; None: leave it so.
fn write_down(missing: impl FnOnce() -> Option<Link>) {
    let _g = FILE.lock();
    let done = sole_linked().and_then(|linked| {
        let there = load().unwrap_or_else(|e| {
            // One nobody can read says that there was one.
            super::unread("the link's record", e);
            Some(Link { taken: true, ..Link::default() })
        });
        let Some(before) = there.clone().or_else(missing) else { return Ok(()) };
        let after = next(before, linked, now());
        if there.as_ref() == Some(&after) {
            return Ok(());
        }
        super::choice::write(&path(), &after)
    });
    if let Err(e) = done {
        super::unread("the linked login", e);
    }
}

#[cfg(not(test))]
fn now() -> i64 {
    Utc::now().timestamp()
}

#[cfg(test)]
thread_local! {
    /// The time a test says it is, on its own thread.
    pub(super) static NOW: std::cell::Cell<Option<i64>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
fn now() -> i64 {
    NOW.get().unwrap_or_else(|| Utc::now().timestamp())
}

/// Since when the login `key`, the only one linked now, is the owner's
/// connection. None: it can't be told, so nothing counts.
pub(super) fn since(key: &str) -> Option<i64> {
    let _g = FILE.lock();
    let link = load().unwrap_or_else(|e| {
        super::unread("the link's record", e);
        None
    })?;
    (link.login.as_deref() == Some(key)).then_some(link.from)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(name: &str) -> Result<Option<String>, ()> {
        Ok(Some(name.into()))
    }

    fn is(login: Option<&str>, from: i64) -> impl Fn(&Link) -> bool + '_ {
        move |l| l.login.as_deref() == login && l.from == from
    }

    #[test]
    fn only_the_first_link_counts_back() {
        let l = next(Link::default(), one("alice"), 100);
        assert!(is(Some("alice"), 0)(&l), "{l:?}");
        assert_eq!(next(l.clone(), one("alice"), 200), l, "every start says the same");
        let l = next(l, one("bob"), 300);
        assert!(is(Some("bob"), 300)(&l), "{l:?}");
        let l = next(l, one("alice"), 400);
        assert!(is(Some("alice"), 400)(&l), "back again: from now on, {l:?}");
    }

    #[test]
    fn nobody_inherits_when_one_of_several_goes() {
        let l = next(Link::default(), Err(()), 100);
        assert!(l.login.is_none());
        let l = next(l, one("bob"), 200);
        assert!(is(Some("bob"), 200)(&l), "{l:?}");
        // Linked, unlinked, linked by somebody else.
        let l = next(next(next(Link::default(), one("alice"), 1), Ok(None), 2), one("bob"), 300);
        assert!(is(Some("bob"), 300)(&l), "{l:?}");
        // Nobody was linked at the first start: the first link is the first.
        let l = next(next(Link::default(), Ok(None), 1), one("alice"), 300);
        assert!(is(Some("alice"), 0)(&l), "{l:?}");
    }
}
