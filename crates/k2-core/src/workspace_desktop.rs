//! "Desktop mode" (0363, experimental): each workspace's shared desktop
//! layout, owned here. One row per (project, workspace) in
//! `workspace_desktops`, keyed like `workspace_layouts`.
//!
//! The state is structure only: each window's place and size as fractions
//! of the work area, its snap, whether it is minimised, and the dock pin.
//! Which window is on top and which one has focus are each client's own and
//! are never stored here (there is no z and no raise).
//!
//! Clients send ops; this applies them in order with the same rules as the
//! renderer's optimistic copy (`src/renderer/lib/desktop-mode/apply-ops.ts`):
//!
//! - every op is checked before any is applied, and one bad op refuses the
//!   whole list ([`DesktopError`], a 400): an id that is empty, longer than
//!   [`ID_BYTES`], holds a control character or is one of [`RESERVED_IDS`]; a rect that isn't four
//!   finite numbers with a positive width and height; an unknown slot (a
//!   parse error before this point);
//! - rects are clamped: w and h into [[`MIN_FRACTION`], 1], then x into
//!   [0, 1 - w] and y into [0, 1 - h] (the top-left stays inside), and
//!   never -0.0;
//! - `move`, `slot` and `min` on a window with no entry do nothing (a close
//!   from another client may have raced them); only `place` makes one, so a
//!   tab an agent opened stays "in the background" until a person places it;
//!   `place` on a window that has one moves only its free rect (its snap and
//!   minimise stay);
//! - the result may hold at most [`MAX_WINDOWS`] windows and serialize to at
//!   most [`MAX_STATE_BYTES`], or the whole list is refused;
//! - a list that changes nothing writes nothing and keeps the revision.
//!
//! [`apply`] writes only for a workspace of the project (`workspaces`),
//! only while the project's Desktop mode is on, and at most
//! [`MAX_DESKTOPS`] rows per project. It never writes over a stored state
//! that is newer than [`STATE_VERSION`] or doesn't parse.
//!
//! [`load`] and [`load_all`] read through the read pool and leave out
//! windows whose tab is no longer in the workspace's tab layout (`app:*`
//! drawer windows always stay); that is a view only. [`apply`] works on the
//! stored state as it is, so a window placed before the tab layout is saved
//! with its tab is kept.

use std::collections::{BTreeMap, HashSet};

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::db;

/// The state's version. A newer one on disk is never written over.
pub const STATE_VERSION: u32 = 1;
/// Longest window id, in bytes.
pub const ID_BYTES: usize = 128;
/// Most ops in one request.
pub const MAX_OPS: usize = 64;
/// Most windows in one workspace's state.
pub const MAX_WINDOWS: usize = 128;
/// Largest serialized state.
pub const MAX_STATE_BYTES: usize = 32 * 1024;
/// Most desktops (rows) in one project.
pub const MAX_DESKTOPS: i64 = 64;
/// Smallest stored width or height (a fraction of the work area).
pub const MIN_FRACTION: f64 = 0.05;
/// The prefix of a drawer app's window id (`app:files`, …).
pub const APP_PREFIX: &str = "app:";

/// Where a snapped window sits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Slot {
    L,
    R,
    Tl,
    Tr,
    Bl,
    Br,
    Max,
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// One window's entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DesktopWindow {
    /// `[x, y, w, h]`, fractions of the work area: the free rect.
    pub r: [f64; 4],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<Slot>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub min: bool,
}

/// One workspace's desktop.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopState {
    pub v: u32,
    #[serde(default)]
    pub windows: BTreeMap<String, DesktopWindow>,
    #[serde(default)]
    pub dock_pinned: bool,
}

impl Default for DesktopState {
    fn default() -> Self {
        Self { v: STATE_VERSION, windows: BTreeMap::new(), dock_pinned: false }
    }
}

/// One change. There is no raise: stacking is per client.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum DesktopOp {
    Place { id: String, r: [f64; 4] },
    Move { id: String, r: [f64; 4] },
    Slot { id: String, slot: Option<Slot> },
    Min { id: String, on: bool },
    Forget { id: String },
    Pin { on: bool },
}

impl DesktopOp {
    /// The window this op names (None for the dock pin).
    pub fn id(&self) -> Option<&str> {
        match self {
            Self::Pin { .. } => None,
            Self::Place { id, .. } | Self::Move { id, .. } | Self::Slot { id, .. } | Self::Min { id, .. } | Self::Forget { id } => Some(id),
        }
    }
}

/// Why a request was refused. The routes answer the first six with 400,
/// `NoProject` and `NoWorkspace` with 404, `ModeOff` and `NewerState` with
/// 409, and `Db` with 500.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DesktopError {
    BadId(String),
    BadRect(String),
    TooManyOps(usize),
    TooManyWindows(usize),
    StateTooBig(usize),
    TooManyDesktops,
    NoProject,
    NoWorkspace,
    ModeOff,
    NewerState,
    Db(String),
}

impl std::fmt::Display for DesktopError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BadId(id) => write!(f, "bad window id {id:?}: 1 to {ID_BYTES} bytes, no control characters"),
            Self::BadRect(id) => write!(f, "bad rect for {id:?}: four finite numbers, width and height above 0"),
            Self::TooManyOps(n) => write!(f, "{n} ops in one request; at most {MAX_OPS}"),
            Self::TooManyWindows(n) => write!(f, "{n} windows; at most {MAX_WINDOWS}"),
            Self::StateTooBig(n) => write!(f, "the layout would be {n} bytes; at most {MAX_STATE_BYTES}"),
            Self::TooManyDesktops => write!(f, "this project has {MAX_DESKTOPS} desktops already, the most it may have"),
            Self::NoProject => write!(f, "no such project"),
            Self::NoWorkspace => write!(f, "no such workspace in this project"),
            Self::ModeOff => write!(f, "Desktop mode is off for this workspace"),
            Self::NewerState => write!(f, "the stored desktop is from a newer version or unreadable; it is kept as it is"),
            Self::Db(e) => write!(f, "{e}"),
        }
    }
}

/// Ids a JavaScript client's own object lookups could mistake for a window;
/// refused here as the renderer refuses them.
pub const RESERVED_IDS: &[&str] = &["__proto__", "constructor", "prototype"];

/// A window id the store accepts.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= ID_BYTES && !id.chars().any(char::is_control) && !RESERVED_IDS.contains(&id)
}

/// Four finite numbers with a positive width and height, clamped (the
/// top-left inside the area, no -0.0); else None.
pub fn clean_rect(r: [f64; 4]) -> Option<[f64; 4]> {
    if !r.iter().all(|v| v.is_finite()) || r[2] <= 0.0 || r[3] <= 0.0 {
        return None;
    }
    let (w, h) = (r[2].clamp(MIN_FRACTION, 1.0), r[3].clamp(MIN_FRACTION, 1.0));
    // `+ 0.0` turns -0.0 into 0.0.
    Some([r[0].clamp(0.0, 1.0 - w) + 0.0, r[1].clamp(0.0, 1.0 - h) + 0.0, w, h])
}

fn check(op: &DesktopOp) -> Result<(), DesktopError> {
    let (id, rect) = match op {
        DesktopOp::Pin { .. } => return Ok(()),
        DesktopOp::Place { id, r } | DesktopOp::Move { id, r } => (id, Some(*r)),
        DesktopOp::Slot { id, .. } | DesktopOp::Min { id, .. } | DesktopOp::Forget { id } => (id, None),
    };
    if !valid_id(id) {
        return Err(DesktopError::BadId(id.chars().take(40).collect()));
    }
    if let Some(r) = rect {
        if clean_rect(r).is_none() {
            return Err(DesktopError::BadRect(id.clone()));
        }
    }
    Ok(())
}

/// Apply `ops` to `state`: all checked first, then in order, then the caps.
pub fn apply_ops(state: &DesktopState, ops: &[DesktopOp]) -> Result<DesktopState, DesktopError> {
    if ops.len() > MAX_OPS {
        return Err(DesktopError::TooManyOps(ops.len()));
    }
    for op in ops {
        check(op)?;
    }
    let mut next = state.clone();
    for op in ops {
        match op {
            DesktopOp::Pin { on } => next.dock_pinned = *on,
            DesktopOp::Place { id, r } => {
                let r = clean_rect(*r).expect("checked");
                next.windows.entry(id.clone()).and_modify(|w| w.r = r).or_insert(DesktopWindow { r, slot: None, min: false });
            }
            DesktopOp::Move { id, r } => {
                if let Some(w) = next.windows.get_mut(id) {
                    w.r = clean_rect(*r).expect("checked");
                    w.slot = None;
                }
            }
            DesktopOp::Slot { id, slot } => {
                if let Some(w) = next.windows.get_mut(id) {
                    w.slot = *slot;
                }
            }
            DesktopOp::Min { id, on } => {
                if let Some(w) = next.windows.get_mut(id) {
                    w.min = *on;
                }
            }
            DesktopOp::Forget { id } => {
                next.windows.remove(id);
            }
        }
    }
    if next.windows.len() > MAX_WINDOWS {
        return Err(DesktopError::TooManyWindows(next.windows.len()));
    }
    let bytes = serde_json::to_string(&next).map_err(|e| DesktopError::Db(e.to_string()))?.len();
    if bytes > MAX_STATE_BYTES {
        return Err(DesktopError::StateTooBig(bytes));
    }
    Ok(next)
}

/// A stored state as this version reads it: None when it doesn't parse or
/// is newer than [`STATE_VERSION`] (kept as it is, never written over).
fn parse_state(json: &str) -> Option<DesktopState> {
    serde_json::from_str::<DesktopState>(json).ok().filter(|s| s.v <= STATE_VERSION)
}

/// A database before 0363 has no `workspace_desktops`: it reads as empty
/// (revision 0, no rows), never as an error.
fn no_table(e: &rusqlite::Error) -> bool {
    e.to_string().contains("no such table")
}

fn read_row(conn: &Connection, project_id: &str, workspace_id: &str) -> rusqlite::Result<Option<(String, i64)>> {
    match conn
        .query_row(
            "SELECT state_json, revision FROM workspace_desktops WHERE project_id = ?1 AND workspace_id = ?2",
            params![project_id, workspace_id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
        )
        .optional()
    {
        Err(e) if no_table(&e) => Ok(None),
        other => other,
    }
}

/// Every tab of a tab layout, in every column: column 0's `tabs`, then
/// each split column's `extraGroups[*].tabs`. A missing or odd key is
/// skipped. The one walker for anything that asks which tabs a layout
/// holds (this store's orphan view, the daemon's shell-tab floor), so the
/// two can't drift.
pub fn layout_tabs(v: &serde_json::Value) -> impl Iterator<Item = &serde_json::Value> {
    fn tabs_of(g: &serde_json::Value) -> impl Iterator<Item = &serde_json::Value> {
        g.get("tabs").and_then(serde_json::Value::as_array).into_iter().flatten()
    }
    let split = v.get("extraGroups").and_then(serde_json::Value::as_array).into_iter().flatten().flat_map(tabs_of);
    tabs_of(v).chain(split)
}

/// The tab ids in a tab layout (every column, [`layout_tabs`]), or None
/// when there is no layout or it has no tab list (then nothing counts as
/// gone).
fn tab_ids_of(layout_json: Option<&str>) -> Option<HashSet<String>> {
    let v: serde_json::Value = serde_json::from_str(layout_json?).ok()?;
    // A layout without its tab list says nothing about which tabs are gone.
    v.get("tabs").and_then(|t| t.as_array())?;
    Some(layout_tabs(&v).filter_map(|t| t.get("id").and_then(|i| i.as_str())).map(str::to_string).collect())
}

/// Drop windows whose tab left the tab layout (drawer apps stay).
fn without_orphans(mut state: DesktopState, tabs: Option<HashSet<String>>) -> DesktopState {
    if let Some(tabs) = tabs {
        state.windows.retain(|id, _| id.starts_with(APP_PREFIX) || tabs.contains(id));
    }
    state
}

/// What a load shows for a stored row: its state without the windows whose
/// tab left the layout, or the empty state for one this version can't read.
fn view(state_json: &str, layout_json: Option<&str>) -> DesktopState {
    parse_state(state_json).map(|s| without_orphans(s, tab_ids_of(layout_json))).unwrap_or_default()
}

/// One workspace's desktop and its revision (0 and empty before any write).
pub fn load(project_id: &str, workspace_id: &str) -> Result<(DesktopState, i64), DesktopError> {
    db::read(|conn| load_with(conn, project_id, workspace_id))
}

fn load_with(conn: &Connection, project_id: &str, workspace_id: &str) -> Result<(DesktopState, i64), DesktopError> {
    let Some((json, revision)) = read_row(conn, project_id, workspace_id).map_err(|e| DesktopError::Db(e.to_string()))? else {
        return Ok((DesktopState::default(), 0));
    };
    let layout: Option<String> = conn
        .query_row(
            "SELECT layout_json FROM workspace_layouts WHERE project_id = ?1 AND workspace_id = ?2",
            params![project_id, workspace_id],
            |r| r.get(0),
        )
        .optional()
        .ok()
        .flatten();
    Ok((view(&json, layout.as_deref()), revision))
}

/// Every stored desktop: `(project_id, workspace_id, state, revision)`.
pub fn load_all() -> Result<Vec<(String, String, DesktopState, i64)>, DesktopError> {
    db::read(load_all_with)
}

/// One statement for every desktop and its tab layout.
fn load_all_with(conn: &Connection) -> Result<Vec<(String, String, DesktopState, i64)>, DesktopError> {
    let mut stmt = match conn.prepare(
        "SELECT d.project_id, d.workspace_id, d.state_json, d.revision, l.layout_json \
         FROM workspace_desktops d \
         LEFT JOIN workspace_layouts l ON l.project_id = d.project_id AND l.workspace_id = d.workspace_id \
         ORDER BY d.project_id, d.workspace_id",
    ) {
        Ok(stmt) => stmt,
        Err(e) if no_table(&e) => return Ok(Vec::new()),
        Err(e) => return Err(DesktopError::Db(e.to_string())),
    };
    let rows = stmt
        .query_map([], |r| {
            let (state, layout): (String, Option<String>) = (r.get(2)?, r.get(4)?);
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, view(&state, layout.as_deref()), r.get::<_, i64>(3)?))
        })
        .map_err(|e| DesktopError::Db(e.to_string()))?;
    Ok(rows.filter_map(Result::ok).collect())
}

/// The stored state as it is (no pruning) and its revision, for a write.
/// None when there is no row; [`DesktopError::NewerState`] for one this
/// version can't read.
fn load_raw_with(conn: &Connection, project_id: &str, workspace_id: &str) -> Result<Option<(DesktopState, i64)>, DesktopError> {
    match read_row(conn, project_id, workspace_id).map_err(|e| DesktopError::Db(e.to_string()))? {
        None => Ok(None),
        Some((json, revision)) => parse_state(&json).map(|s| Some((s, revision))).ok_or(DesktopError::NewerState),
    }
}

/// May this project's workspace get a desktop write? The project exists
/// with Desktop mode on, and the workspace is one of its own.
fn check_target(conn: &Connection, project_id: &str, workspace_id: &str) -> Result<(), DesktopError> {
    let db_err = |e: rusqlite::Error| DesktopError::Db(e.to_string());
    let mode: Option<i64> = conn
        .query_row("SELECT desktop_mode FROM projects WHERE id = ?1", params![project_id], |r| r.get(0))
        .optional()
        .map_err(db_err)?;
    let on = match mode {
        None => return Err(DesktopError::NoProject),
        Some(m) => m != 0,
    };
    let workspace: Option<i64> = conn
        .query_row("SELECT 1 FROM workspaces WHERE id = ?1 AND project_id = ?2", params![workspace_id, project_id], |r| r.get(0))
        .optional()
        .map_err(db_err)?;
    if workspace.is_none() {
        return Err(DesktopError::NoWorkspace);
    }
    if !on {
        return Err(DesktopError::ModeOff);
    }
    Ok(())
}

/// What an apply did.
#[derive(Debug, Clone, PartialEq)]
pub struct Applied {
    pub state: DesktopState,
    pub revision: i64,
    /// False when the ops changed nothing (no write, same revision).
    pub changed: bool,
}

/// Apply ops to one workspace's desktop in one locked write: the target
/// checked ([`check_target`]), the stored state as it is (never pruned),
/// and at most [`MAX_DESKTOPS`] rows in the project.
pub fn apply(project_id: &str, workspace_id: &str, ops: &[DesktopOp]) -> Result<Applied, DesktopError> {
    let db = db::shared();
    let conn = db.lock();
    check_target(&conn, project_id, workspace_id)?;
    let row = load_raw_with(&conn, project_id, workspace_id)?;
    let had_row = row.is_some();
    let (cur, revision) = row.unwrap_or_default();
    let next = apply_ops(&cur, ops)?;
    if next == cur {
        return Ok(Applied { state: cur, revision, changed: false });
    }
    if !had_row {
        let rows: i64 = conn
            .query_row("SELECT COUNT(*) FROM workspace_desktops WHERE project_id = ?1", params![project_id], |r| r.get(0))
            .map_err(|e| DesktopError::Db(e.to_string()))?;
        if rows >= MAX_DESKTOPS {
            return Err(DesktopError::TooManyDesktops);
        }
    }
    let json = serde_json::to_string(&next).map_err(|e| DesktopError::Db(e.to_string()))?;
    let revision = revision + 1;
    conn.execute(
        "INSERT INTO workspace_desktops (project_id, workspace_id, state_json, revision, updated_at) \
         VALUES (?1, ?2, ?3, ?4, unixepoch()) \
         ON CONFLICT(project_id, workspace_id) DO UPDATE SET state_json = excluded.state_json, \
         revision = excluded.revision, updated_at = excluded.updated_at",
        params![project_id, workspace_id, json, revision],
    )
    .map_err(|e| DesktopError::Db(e.to_string()))?;
    Ok(Applied { state: next, revision, changed: true })
}

/// Delete a workspace's desktop, or every desktop of the project when
/// `workspace_id` is None (its tab layout or the workspace went). A
/// database before 0363 has nothing to delete.
pub fn delete_with(conn: &Connection, project_id: &str, workspace_id: Option<&str>) -> rusqlite::Result<()> {
    let done = match workspace_id {
        Some(w) => conn.execute("DELETE FROM workspace_desktops WHERE project_id = ?1 AND workspace_id = ?2", params![project_id, w]),
        None => conn.execute("DELETE FROM workspace_desktops WHERE project_id = ?1", params![project_id]),
    };
    match done {
        Err(e) if no_table(&e) => Ok(()),
        other => other.map(|_| ()),
    }
}

#[cfg(test)]
#[path = "workspace_desktop_tests.rs"]
mod tests;
