//! 0359's soft failure (K2's choice B): the message log's upgrade failed at
//! boot and was rolled back (`k2_core::db::soft_migration`). Until it
//! applies:
//! - every send is refused in plain words (`msg_log_upgrading`), inbound
//!   Postal and federation stay with their sender's server and are retried,
//!   reading works at the old schema, and pane launches stay in typed keys
//!   (each where it happens, by `hire::deliveries::rule::ready`);
//! - the owner is told once, with the notice the disk watch files for a full
//!   disk (an fyi ticket to every Owner and Admin);
//! - this thread retries every minute. The moment it applies, one line says
//!   so, the notice closes itself, and everything works again (no restart).

use std::time::Duration;

use k2_core::db::soft_migration::{self, Retry};
use k2_core::hire::deliveries::rule::MSG_LOG_UPGRADING_WORDS;

/// Who files the notice (its sender on the Tickets board).
const NOTICE_FROM: &str = "Message log";
const NOTICE_TITLE: &str = "Messages are paused: the message log couldn't be upgraded";
const EVERY: Duration = Duration::from_secs(60);

/// Where the notice goes (the board, or a test's record).
pub(crate) trait Notices {
    /// File the notice; its id, to close it later.
    fn file(&self, title: &str, body: &str) -> Option<String>;
    fn close(&self, id: &str);
}

struct Board;

impl Notices for Board {
    fn file(&self, title: &str, body: &str) -> Option<String> {
        match crate::feedback_routes::file_owner_notice(k2_core::db::AUDIT_SENTINEL_IDS[0], NOTICE_FROM, title, body) {
            Ok(item) => Some(item.id),
            Err(e) => {
                k2_core::log_debug!("[msg-log] owner notice: {e}");
                None
            }
        }
    }
    fn close(&self, id: &str) {
        if let Err(e) = k2_core::feedback::set_status(id, "resolved") {
            k2_core::log_debug!("[msg-log] owner notice not closed: {e}");
        }
    }
}

/// The retry's state across ticks.
#[derive(Debug, Default)]
pub(crate) struct Upgrade {
    /// The notice filed (once per daemon run).
    notice: Option<String>,
    filed: bool,
}

/// The notice's body: what is wrong first, then why, then what happens.
pub(crate) fn notice_body(reason: &str) -> String {
    format!("{MSG_LOG_UPGRADING_WORDS}\n\nWhy it failed: {reason}.\n\nThis notice closes itself once the upgrade succeeds.")
}

/// One tick: tell the owner (once), retry, close the notice when it
/// applied. True when there is nothing left to do.
pub(crate) fn tick(state: &mut Upgrade, notices: &dyn Notices) -> bool {
    if !state.filed {
        if let Some(f) = soft_migration::soft_failure() {
            // Not filed (a full disk): the next tick tries again.
            state.notice = notices.file(NOTICE_TITLE, &notice_body(&f.reason));
            state.filed = state.notice.is_some();
        }
    }
    let retry = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        soft_migration::retry(&conn)
    };
    after_retry(state, notices, retry)
}

/// What a retry's answer means for the notice and the thread. True when
/// there is nothing left to do: every migration is applied (not only 0359).
pub(crate) fn after_retry(state: &mut Upgrade, notices: &dyn Notices, retry: rusqlite::Result<Retry>) -> bool {
    match retry {
        Ok(Retry::StillFailing(_)) => false,
        Ok(Retry::Applied(_) | Retry::NothingPending) => {
            if let Some(id) = state.notice.take() {
                notices.close(&id);
            }
            true
        }
        // 0359 applied: messages work again, so the notice that says they
        // are paused closes (it isn't true). A migration that
        // waited for 0359 still fails: retried every minute, logged once.
        Ok(Retry::OthersPending { name, reason }) => {
            if let Some(id) = state.notice.take() {
                notices.close(&id);
            }
            soft_migration::log_once("msg-log retry", &format!("[msg-log] messages work again; migration {name} still fails ({reason}); retried every minute"));
            false
        }
        Err(e) => {
            soft_migration::log_once("msg-log retry", &format!("[msg-log] retry: {e}"));
            false
        }
    }
}

/// Start the retry when boot left 0359 unapplied.
pub(crate) fn spawn() {
    if soft_migration::soft_failure().is_none() {
        return;
    }
    let spawned = std::thread::Builder::new().name("msg-log-upgrade".into()).spawn(|| {
        let mut state = Upgrade::default();
        // The owner is told at once; the first retry waits a minute.
        if let Some(f) = soft_migration::soft_failure() {
            state.notice = Board.file(NOTICE_TITLE, &notice_body(&f.reason));
            state.filed = state.notice.is_some();
        }
        loop {
            std::thread::sleep(EVERY);
            if tick(&mut state, &Board) {
                return;
            }
        }
    });
    if let Err(e) = spawned {
        k2_core::log_debug!("[msg-log] retry thread not started: {e}");
    }
}

#[cfg(test)]
#[path = "msg_log_upgrade_tests.rs"]
mod tests;
