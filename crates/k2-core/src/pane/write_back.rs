//! The vendor session id, written back (§6.2; S5b).
//!
//! The pane names the vendor's own session in its `session` event; S1
//! stores it in `pane_sessions.vendor_session_id`. Over the protocol the
//! vendor names the session, so the id K2 may have pre-minted at the door
//! (Grok's `--session-id`) names a session the vendor never made. This
//! writes the pane's id where K2 resumes from, with no disk read:
//!
//! - **The pinned chat** (the agent is the workspace's canonical one): the
//!   pin (`workspace_sessions.session_id`) becomes the vendor's id, with
//!   the pane's harness, and the pinned Thread, keyed by the pin, moves
//!   with it, both in one savepoint under the caller's held lock, so the
//!   person's first message is still there. The overlay's move listener
//!   tells open Thread clients (the `moved` frame). The pin is marked as
//!   pane-reported (`pane_session_id`), which the resolver trusts.
//! - **Once per pane session, from the id it launched with.** The re-pin
//!   happens only while the session has no vendor id stored yet (its
//!   `vendor_session_id` unset), and only while the
//!   pin is still what the launch started from: the id it resumed (its
//!   LaunchSpec), the door's pre-minted id that never started, or no pin.
//!   A pin a person (or a refresh) changed since is left alone; a re-sent
//!   `session` event (a re-hello), a takeover's new run and any later
//!   report of another id never re-pin.
//! - **A tab or a sidecar:** its `workspace_tab_sessions` row is stamped
//!   with the id, which moves the pane-keyed Thread too. A sidecar still
//!   waiting for its own adoption (`adopt_since`) is left to it.
//! - **A heartbeat's or an API host session:** left alone.
//! - **Only an id of the vendor's shape** (`vendor_session_id_ok`: one
//!   plain token, and a UUID for claude, grok, codex and agy). Any other is
//!   refused here, and the link never stores it.
//! - **Only an id this workspace may take** (`resume_chat`'s
//!   `reusable_pin` rule, and more): no other workspace pins it, no tab
//!   row of any workspace (or, for a tab, of another tab) holds it, no
//!   pinned chat holds it when a tab reports it, it is no Thread key of
//!   another kind (`overlay::key_kind`), and its Thread, if it has one,
//!   is this workspace's. Refused, nothing moves, nothing merges and no
//!   trust mark is set. The checks and the writes stand in one savepoint.
//!
//! **What stays stale until the next launch:** the running
//! agent's `K2_SESSION_ID` and its brief's `session:` line name the id the
//! launch started with.

use rusqlite::{params, Connection, OptionalExtension};

use crate::db::schema::{WorkspaceSession, WorkspaceTabSession};
use crate::workspace_session_handles::{is_api_agent_name, is_canonical_agent_name, is_tab_agent_name};

/// What a write-back did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WriteBack {
    /// The pinned chat's pin moved off `from` (and its Thread with it).
    Repinned { from: Option<String> },
    /// The tab's row was stamped.
    Stamped { pane_group_id: String },
    /// Already the id: nothing to do (the pin is marked pane-reported).
    Unchanged,
    /// Not written, and why.
    Left(&'static str),
}

/// Is the pinned chat of `project_id` on `vendor_id`, as one of its own
/// agent panes reported it, with `harness` the pin's? Then the resolver
/// resumes it with no read of the vendor's files (and disk adoption keeps
/// it). Scoped to this workspace's own pin row and harness, and never for
/// an id not of the vendor's shape (`vendor_session_id_ok`).
pub fn pin_reported_by_pane(conn: &Connection, project_id: &str, vendor_id: &str, harness: &str) -> bool {
    let id = vendor_id.trim();
    k5_agent_link::vendor_session_id_ok(harness, id)
        && conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM workspace_sessions
                   WHERE project_id = ?1 AND session_id = ?2 AND pane_session_id = ?2 AND harness = ?3)",
                params![project_id, id, harness],
                |r| r.get::<_, bool>(0),
            )
            .unwrap_or(false)
}

/// The launch resumed `vendor_id` and the agent couldn't (it can't resume,
/// or it doesn't hold that session). The pin stops being
/// trusted with no disk read, so the next launch takes the resolver's
/// missing-chat path, with its guidance, instead of failing the same way
/// on every launch. True when a mark was cleared.
pub fn distrust(conn: &Connection, project_id: &str, vendor_id: &str) -> rusqlite::Result<bool> {
    let n = conn.execute(
        "UPDATE workspace_sessions SET pane_session_id = NULL WHERE project_id = ?1 AND pane_session_id = ?2",
        params![project_id, vendor_id],
    )?;
    Ok(n > 0)
}

/// [`distrust`] keyed on the pin alone: every pin that is
/// `vendor_id` under `harness` and marked pane-reported loses its mark.
/// It needs nothing but the store, so it holds when the failed pane has
/// already exited and left the session map. A vendor id names one
/// vendor session, and losing the mark only costs a disk check.
pub fn distrust_pin(conn: &Connection, vendor_id: &str, harness: &str) -> rusqlite::Result<bool> {
    let n = conn.execute(
        "UPDATE workspace_sessions SET pane_session_id = NULL WHERE pane_session_id = ?1 AND session_id = ?1 AND harness = ?2",
        params![vendor_id, harness],
    )?;
    Ok(n > 0)
}

/// Tests: the next pinned-chat Thread move fails.
#[cfg(any(test, feature = "test-util"))]
pub fn fail_next_move_for_tests() {
    FAIL_NEXT_MOVE.store(true, std::sync::atomic::Ordering::SeqCst);
}

#[cfg(any(test, feature = "test-util"))]
static FAIL_NEXT_MOVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Tests: the next pinned-chat Thread move commits its rows (the overlay's
/// own store) and then fails, as a stop or a failed SQLite commit right
/// after it would.
#[cfg(any(test, feature = "test-util"))]
pub fn fail_after_next_move_for_tests() {
    FAIL_AFTER_MOVE.store(true, std::sync::atomic::Ordering::SeqCst);
}

#[cfg(any(test, feature = "test-util"))]
static FAIL_AFTER_MOVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The pinned Thread's move. The move commits the Thread's rows in the
/// overlay's own store (redb) inside this write-back's SQLite savepoint,
/// and the two can't be one commit. The order is safe by design: the rows
/// move first, the pin (and the overlay catalog) commit last. A stop or
/// failure between them leaves the pin on the old id and the rows already
/// under the vendor's; the link never acknowledges a batch whose write-back
/// failed (`pane_link::routes`), so the pane sends the same `session` event
/// again, the write-back runs again, and the move from the now empty old id
/// merges nothing and lets the pin and the catalog catch up: the Thread is
/// whole under the new pin.
fn move_thread(conn: &Connection, from: &str, to: &str) -> Result<(), String> {
    #[cfg(any(test, feature = "test-util"))]
    if FAIL_NEXT_MOVE.swap(false, std::sync::atomic::Ordering::SeqCst) {
        return Err("a test's failed move".to_owned());
    }
    crate::overlay::move_conversation(conn, from, to).map(drop)?;
    #[cfg(any(test, feature = "test-util"))]
    if FAIL_AFTER_MOVE.swap(false, std::sync::atomic::Ordering::SeqCst) {
        return Err("a test's failure after the move committed".to_owned());
    }
    Ok(())
}

/// Write `vendor_id` back for pane session `session_id` (map key
/// `agent_name`) in workspace `project_id`. Hold `conn` (the shared lock)
/// across the call: the pin and its Thread move together. Call it before
/// the `session` event is stored (`sessions::note_session_event`), so the
/// row still holds what the session reported before. `project_id` and
/// `agent_name` are the daemon's (the session map and the store), never
/// the pane's.
pub fn write_back(conn: &Connection, project_id: &str, agent_name: &str, session_id: &str, vendor_id: &str) -> Result<WriteBack, String> {
    let vendor_id = vendor_id.trim();
    if vendor_id.is_empty() || project_id.is_empty() {
        return Ok(WriteBack::Left("no id"));
    }
    // Every read below (the pane session, the pin, the pre-minted id, who
    // holds the id) and every write stand together, or not at all.
    in_savepoint(conn, || write_back_in(conn, project_id, agent_name, session_id, vendor_id))
}

fn write_back_in(conn: &Connection, project_id: &str, agent_name: &str, session_id: &str, vendor_id: &str) -> Result<WriteBack, String> {
    let Some(pane) = super::sessions::get(conn, session_id).map_err(|e| format!("read the pane session: {e}"))? else {
        return Ok(WriteBack::Left("not a pane session"));
    };
    if !k5_agent_link::vendor_session_id_ok(pane.harness.as_deref().unwrap_or(""), vendor_id) {
        return Ok(WriteBack::Left(NOT_SHAPED));
    }
    if is_canonical_agent_name(agent_name, project_id) {
        return repin(conn, project_id, &pane, vendor_id);
    }
    if is_api_agent_name(agent_name) || !is_tab_agent_name(agent_name) {
        // A heartbeat's own lane (`<id>:hb:<name>`) is never written back;
        // each heartbeat run starts a fresh vendor session, as typed keys
        // does. Nothing resumes per lane. API host sessions resume through
        // their own rows.
        return Ok(WriteBack::Left("not the pinned chat or a tab"));
    }
    stamp_tab(conn, project_id, agent_name, vendor_id)
}

/// Run one write-back's checks and writes in the savepoint
/// `pane_write_back`: what it read stays what it writes against (a write by
/// another connection in between fails the commit, and the report is tried
/// again), a refusal leaves nothing behind, and a failure undoes all of it.
fn in_savepoint(conn: &Connection, f: impl FnOnce() -> Result<WriteBack, String>) -> Result<WriteBack, String> {
    conn.execute_batch("SAVEPOINT pane_write_back").map_err(|e| format!("savepoint: {e}"))?;
    let undo = || {
        let _ = conn.execute_batch("ROLLBACK TO pane_write_back; RELEASE pane_write_back");
    };
    match f() {
        Ok(left @ WriteBack::Left(_)) => {
            undo();
            Ok(left)
        }
        Ok(done) => match conn.execute_batch("RELEASE pane_write_back") {
            Ok(()) => Ok(done),
            Err(e) => {
                undo();
                Err(format!("commit: {e}; the pin is as it was"))
            }
        },
        Err(e) => {
            undo();
            Err(format!("{e}; the pin is as it was"))
        }
    }
}

/// A tab: its row is stamped with the vendor's id (and its pane-keyed
/// Thread follows), unless the id is someone else's.
fn stamp_tab(conn: &Connection, project_id: &str, agent_name: &str, vendor_id: &str) -> Result<WriteBack, String> {
    let Some(tab) = WorkspaceTabSession::get_by_agent_name(conn, project_id, agent_name).map_err(|e| format!("read the tab: {e}"))? else {
        return Ok(WriteBack::Left("no tab row"));
    };
    if tab.session_id.as_deref() == Some(vendor_id) {
        return Ok(WriteBack::Unchanged);
    }
    // A `k2 sidecar` tab still waiting for its conversation is adopted by
    // the sidecar's own watch (it moves the pane-keyed name onto the id and
    // clears `adopt_since`); stamping first would end that watch early.
    if crate::sidecar::meta(conn, project_id, &tab.pane_group_id).and_then(|m| m.adopt_since).is_some() {
        return Ok(WriteBack::Left("the sidecar's own adoption is pending"));
    }
    if let Some(why) = held_elsewhere(conn, project_id, vendor_id, Some(&tab.pane_group_id))? {
        return Ok(WriteBack::Left(why));
    }
    WorkspaceTabSession::stamp_session_id(conn, project_id, &tab.pane_group_id, vendor_id).map_err(|e| format!("stamp the tab: {e}"))?;
    Ok(WriteBack::Stamped { pane_group_id: tab.pane_group_id })
}

/// Why an id is refused for not being of the vendor's shape.
pub const NOT_SHAPED: &str = "not a vendor session id of the harness's shape";

/// Why an id is refused for being another tab's pane key.
pub const PANE_KEYED: &str = "another tab's Thread is keyed on the id";

/// Why an id is refused for being a Thread key that isn't a workspace's
/// own conversation.
pub const RESERVED_KEY: &str = "a Thread key that isn't a workspace's own";

/// A Thread key of any kind but a workspace's own conversation
/// (`overlay::key_kind`: a ticket's, a project's, a Grok Bot's by key or
/// address, an import's, a Voice & Chat only login's), a bare prefix
/// included.
fn reserved_key(id: &str) -> bool {
    crate::overlay::key_kind::kind_of(id) != crate::overlay::key_kind::KeyKind::Workspace
}

/// Is `vendor_id` already someone else's? `resume_chat`'s
/// `reusable_pin` rule (no other workspace pins it; its Thread, if it has
/// one, is this workspace's), plus: no tab row holds it (for a tab
/// `tab`, no other tab row), and, for a tab, no pinned chat holds it.
/// `Some(why)` refuses it.
fn held_elsewhere(conn: &Connection, project_id: &str, vendor_id: &str, tab: Option<&str>) -> Result<Option<&'static str>, String> {
    // Only a workspace's own conversation may take the id: never a
    // ticket's, a project's, a Grok Bot's, an import's or a Voice & Chat
    // only login's Thread, whether or not it exists yet.
    if reserved_key(vendor_id) {
        return Ok(Some(RESERVED_KEY));
    }
    let exists = |sql: &str, p: &[&dyn rusqlite::ToSql]| -> Result<bool, String> {
        conn.query_row(sql, p, |r| r.get::<_, bool>(0)).map_err(|e| format!("check who holds the id: {e}"))
    };
    let pinned = match tab {
        None => exists("SELECT EXISTS(SELECT 1 FROM workspace_sessions WHERE session_id = ?1 AND project_id <> ?2)", params![vendor_id, project_id])?,
        Some(_) => exists("SELECT EXISTS(SELECT 1 FROM workspace_sessions WHERE session_id = ?1)", params![vendor_id])?,
    };
    if pinned {
        return Ok(Some("a pinned chat already holds the id"));
    }
    let tabbed = exists(
        "SELECT EXISTS(SELECT 1 FROM workspace_tab_sessions WHERE session_id = ?1 AND NOT (project_id = ?2 AND pane_group_id IS ?3))",
        params![vendor_id, project_id, tab],
    )?;
    if tabbed {
        return Ok(Some("another tab already holds the id"));
    }
    // A tab or sidecar not adopted yet keys its Thread on its
    // pane key (`normalize_pane_key` of its `pane_group_id`, often a
    // UUID), so an id that is another tab's pane key is that tab's Thread.
    let pane_keyed = exists(
        "SELECT EXISTS(SELECT 1 FROM workspace_tab_sessions
           WHERE (pane_group_id = ?1 OR pane_group_id = 'tab-' || ?1) AND NOT (project_id = ?2 AND pane_group_id IS ?3))",
        params![vendor_id, project_id, tab],
    )?;
    if pane_keyed {
        return Ok(Some(PANE_KEYED));
    }
    match crate::overlay::catalog::get(conn, vendor_id)? {
        Some((owner, _, _)) if owner != project_id => Ok(Some("its Thread is another workspace's")),
        _ => Ok(None),
    }
}

/// The pinned chat: the pin (with the pane's harness) and its Thread move
/// to the vendor's id (in the caller's savepoint), once per pane session and only
/// from the id the session launched with, and only for an id this workspace may
/// take: a pane must not pin another workspace's conversation.
fn repin(conn: &Connection, project_id: &str, pane: &super::sessions::PaneSession, vendor_id: &str) -> Result<WriteBack, String> {
    let Some(row) = WorkspaceSession::get(conn, project_id).map_err(|e| format!("read the pin: {e}"))? else {
        return Ok(WriteBack::Left("no pinned chat row"));
    };
    let harness = pane.harness.clone().filter(|h| !h.is_empty()).unwrap_or_else(|| row.harness.clone());
    if !k5_agent_link::vendor_session_id_ok(&harness, vendor_id) {
        return Ok(WriteBack::Left(NOT_SHAPED));
    }
    let old = row.session_id.clone().filter(|s| !s.trim().is_empty());
    if old.as_deref() == Some(vendor_id) {
        if let Some(why) = held_elsewhere(conn, project_id, vendor_id, None)? {
            return Ok(WriteBack::Left(why));
        }
        mark(conn, project_id, vendor_id)?;
        return Ok(WriteBack::Unchanged);
    }
    // Once per pane session: only while the session has no vendor id
    // stored does a report re-pin. A re-sent `session` event (a re-hello's
    // snapshot), a takeover's new run and any later report of another id
    // find one stored. A report whose write-back failed is not stored
    // (the link's `session` handling), so the session still has
    // none and its next report may re-pin.
    match pane.vendor_session_id.as_deref() {
        Some(v) if v == vendor_id => return Ok(WriteBack::Left("a re-sent session event")),
        Some(_) => return Ok(WriteBack::Left("this session has already reported its vendor id")),
        None => {}
    }
    let resumed = pane.launch_spec().and_then(Result::ok).and_then(|s| s.resume_vendor_session_id);
    let unstarted: Option<String> = conn
        .query_row("SELECT unstarted_session_id FROM workspace_sessions WHERE project_id = ?1", params![project_id], |r| r.get(0))
        .optional()
        .map_err(|e| format!("read the pre-minted id: {e}"))?
        .flatten();
    let launched_from = match old.as_deref() {
        None => true,
        // The id it resumed, or the door's pre-minted id that never started.
        Some(p) => resumed.as_deref() == Some(p) || unstarted.as_deref() == Some(p),
    };
    if !launched_from {
        return Ok(WriteBack::Left("the pin is no longer the one this session launched with"));
    }
    if let Some(why) = held_elsewhere(conn, project_id, vendor_id, None)? {
        return Ok(WriteBack::Left(why));
    }
    // The pin first, then its mark: the trigger that drops a mark when the
    // pin moves fires on this update, so the mark set after it stays.
    WorkspaceSession::update_session_id_and_harness(conn, project_id, vendor_id, &harness).map_err(|e| format!("re-pin: {e}"))?;
    mark(conn, project_id, vendor_id)?;
    if let Some(old) = old.as_deref() {
        move_thread(conn, old, vendor_id).map_err(|e| format!("move the pinned Thread: {e}"))?;
    }
    Ok(WriteBack::Repinned { from: old })
}

/// The pin is the id an agent pane of this workspace reported.
fn mark(conn: &Connection, project_id: &str, vendor_id: &str) -> Result<(), String> {
    conn.execute(
        "UPDATE workspace_sessions SET pane_session_id = ?2 WHERE project_id = ?1 AND session_id = ?2",
        params![project_id, vendor_id],
    )
    .map(drop)
    .map_err(|e| format!("mark the pin: {e}"))
}
