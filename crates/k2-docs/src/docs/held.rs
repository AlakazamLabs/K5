//! Docs agents hold open, per workspace (hidden tabs, 0.47.7).
//!
//! `k5 doc open <file>` holds an agent in a doc (`Stay::Held`) with no tab
//! on anyone's screen: the hidden default. People see those docs in one
//! list per workspace, and open any of them as a tab. This module is the
//! daemon's canonical record of them, the same truth for every client:
//!
//! | What | Where |
//! |---|---|
//! | `openedAt` (ms): when the participant first joined the doc held, kept until it leaves | [`opened`] at every held join (`/cli/docs/open`, a tab's socket), [`on_left`] from the kit's `Left` event; `/cli/docs/who` shows it |
//! | `GET /cli/docs/held?workspace=<id>` | [`route`]: `{revision, docs: [{path, hasTab, agents: [{id, name, workspaceName, sidecar, role, lastEditMs, openedAt, claims, editing}]}]}` |
//! | `doc_presence_changed {projectId, workspace, revision}` | [`tick`], coalesced ([`COALESCE_MS`]): a held join or leave, a role change, editing ↔ viewing ([`EDITING_MS`]), a layout save that changes which files have a tab |
//! | `k5 doc open <file> --tab` | [`show_tab`]: a tab for the file at the end of the first column of the workspace's saved layout ([`k2_core::layout_file_tabs`]) |
//!
//! **Agents only, held only.** People and idle joins (`UntilIdle`, every
//! other verb) are never listed. Each doc is filtered by the ASKER's read
//! right on that file, as every docs route is: a doc they can't read is
//! left out entirely (no count, no hint). Neither the event nor the
//! revision names a file.
//!
//! **Truth stays the kit's.** The record keeps who joined held, when, and
//! through which connection. Role, last edit and claims are read from the
//! kit's roster through that agent's own connection when asked (it is a
//! call of theirs, needing read), never kept as a second copy. A connection
//! the kit no longer has (left, kicked, its rights gone, the session
//! closed) drops out at the next read.
//!
//! **Lock order.** The kit calls [`on_left`] and [`on_closed`] with the
//! session locked; they only touch this module's own lock. Nothing here
//! calls into a session while holding it.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::sync::{Mutex, MutexGuard, OnceLock};

use serde_json::{json, Value};

use k2_core::log_debug;
use k2_mpc_base::session::{AuditEvent, ConnId, ParticipantKind, Role, RosterEntry, Stay};
use k2_mpc_base::store::DocKey;

use super::caller::{refusal, DocCaller};
use super::host::{self, AGENT_PREFIX};
use super::routes::{self, Input};
use super::target::{self, Target};
use k2_daemon_ctx::CliResponse;

/// `GET /cli/docs/held?workspace=<id>`.
pub const HELD: &str = "/cli/docs/held";

/// An agent is "editing" while its last edit is this recent; "viewing"
/// after.
pub const EDITING_MS: u64 = 60_000;

/// Changes within this window go out as one `doc_presence_changed`.
pub const COALESCE_MS: u64 = 500;

/// While an agent holds a role or claims that can lapse on the kit's own
/// clock, how often its state is read again.
pub const RECHECK_MS: u64 = 15_000;

/// A new hold's state is first read this soon after the join.
const FIRST_CHECK_MS: u64 = 300;

/// What a change of shows in the list: role, editing, how many claims.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sig {
    pub editor: bool,
    pub editing: bool,
    pub claims: usize,
}

#[derive(Debug, Clone)]
struct Rec {
    pid: String,
    conn: ConnId,
    opened_at: u64,
    agent: bool,
    sig: Option<Sig>,
    check_at: Option<u64>,
}

/// One held agent of a doc, as [`State::agents_in`] lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldAgent {
    pub pid: String,
    pub conns: Vec<ConnId>,
    pub opened_at: u64,
}

/// The record, with every rule as a plain function of `now` (tests drive
/// the clock).
#[derive(Debug)]
pub struct State {
    docs: HashMap<DocKey, Vec<Rec>>,
    /// Per workspace (project id): the revision of its last change.
    revision: HashMap<String, u64>,
    /// The revision a workspace with no change since the start answers:
    /// the clock at the start, so revisions never go back across restarts.
    base: u64,
    last: u64,
    /// Per workspace: when its first change not sent yet happened.
    pending: BTreeMap<String, u64>,
    /// Workspaces with a held agent whose saved layout changed since.
    layout_dirty: BTreeSet<String>,
    /// Per workspace: the files its layout showed as a tab when last seen.
    tabs: HashMap<String, BTreeSet<String>>,
}

impl State {
    pub fn new(now: u64) -> Self {
        State {
            docs: HashMap::new(),
            revision: HashMap::new(),
            base: now,
            last: now,
            pending: BTreeMap::new(),
            layout_dirty: BTreeSet::new(),
            tabs: HashMap::new(),
        }
    }

    fn changed(&mut self, space: &str, now: u64) {
        self.last = (self.last + 1).max(now);
        self.revision.insert(space.to_string(), self.last);
        self.pending.entry(space.to_string()).or_insert(now);
    }

    /// The revision of `space`'s list now.
    pub fn revision_of(&self, space: &str) -> u64 {
        self.revision.get(space).copied().unwrap_or(self.base)
    }

    /// `pid` joined `key` held through `conn`. Its `openedAt` is its first
    /// held connection's: a second one (another tab) keeps it. A new
    /// agent in the doc is a change.
    pub fn opened(&mut self, key: &DocKey, pid: &str, conn: ConnId, agent: bool, now: u64) {
        let recs = self.docs.entry(key.clone()).or_default();
        if recs.iter().any(|r| r.conn == conn) {
            return;
        }
        let earlier = recs.iter().filter(|r| r.pid == pid).map(|r| r.opened_at).min();
        recs.push(Rec {
            pid: pid.to_string(),
            conn,
            opened_at: earlier.unwrap_or(now),
            agent,
            sig: None,
            check_at: agent.then_some(now + FIRST_CHECK_MS),
        });
        if agent && earlier.is_none() {
            self.changed(&key.space, now);
        }
    }

    /// `conn` left `key` (any reason). Its participant's last held
    /// connection gone: no longer held, its `openedAt` cleared.
    pub fn on_left(&mut self, key: &DocKey, conn: ConnId, now: u64) {
        let Some(recs) = self.docs.get_mut(key) else { return };
        let Some(i) = recs.iter().position(|r| r.conn == conn) else { return };
        let gone = recs.remove(i);
        let last_of_pid = !recs.iter().any(|r| r.pid == gone.pid);
        if recs.is_empty() {
            self.docs.remove(key);
        }
        if gone.agent && last_of_pid {
            self.changed(&key.space, now);
        }
        self.forget_if_none_held(&key.space);
    }

    /// The paths of `space` an agent holds now.
    fn held_paths(&self, space: &str) -> BTreeSet<String> {
        self.docs
            .iter()
            .filter(|(k, recs)| k.space == space && recs.iter().any(|r| r.agent))
            .map(|(k, _)| k.path.clone())
            .collect()
    }

    /// No agent holds a doc of `space` any more: what was kept about its
    /// layout goes too, so the next hold starts from the layout as it is
    /// then (a kept tab set would hide the first change after it).
    fn forget_if_none_held(&mut self, space: &str) {
        if self.held_paths(space).is_empty() {
            self.tabs.remove(space);
            self.layout_dirty.remove(space);
        }
    }

    /// The session of `key` closed (deleted, demoted, promoted, switched,
    /// a core turned off): everyone in it left.
    pub fn on_closed(&mut self, key: &DocKey, now: u64) {
        if let Some(recs) = self.docs.remove(key) {
            if recs.iter().any(|r| r.agent) {
                self.changed(&key.space, now);
            }
        }
        self.forget_if_none_held(&key.space);
    }

    /// `k5 doc mv`: the doc's key moved; its holds go with it.
    pub fn rekey(&mut self, old: &DocKey, new: &DocKey, now: u64) {
        if let Some(recs) = self.docs.remove(old) {
            let agent = recs.iter().any(|r| r.agent);
            self.docs.entry(new.clone()).or_default().extend(recs);
            if agent {
                self.changed(&old.space, now);
                self.changed(&new.space, now);
            }
        }
        self.forget_if_none_held(&old.space);
    }

    /// `pid` made a call on `key`: read its state again soon (an edit, a
    /// claim, a caret can change what the list shows).
    pub fn touched(&mut self, key: &DocKey, pid: &str, now: u64) {
        for r in self.docs.get_mut(key).into_iter().flatten().filter(|r| r.agent && r.pid == pid) {
            r.check_at = Some(r.check_at.map_or(now, |t| t.min(now)));
        }
    }

    /// When `pid` first joined `key` held, while it still holds it.
    pub fn opened_at(&self, key: &DocKey, pid: &str) -> Option<u64> {
        self.docs.get(key)?.iter().filter(|r| r.pid == pid).map(|r| r.opened_at).min()
    }

    /// A layout of `space` was saved: its tab set is read again at the
    /// next tick, when an agent holds a doc there (else the list can't
    /// change).
    pub fn layout_saved(&mut self, space: &str) {
        if self.docs.iter().any(|(k, recs)| k.space == space && recs.iter().any(|r| r.agent)) {
            self.layout_dirty.insert(space.to_string());
        }
    }

    /// The agents' connections whose state is due to be read.
    pub fn due_checks(&mut self, now: u64) -> Vec<(DocKey, String, ConnId)> {
        let mut out = Vec::new();
        for (k, recs) in &mut self.docs {
            for r in recs.iter_mut().filter(|r| r.agent && r.check_at.is_some_and(|t| t <= now)) {
                r.check_at = None;
                out.push((k.clone(), r.pid.clone(), r.conn));
            }
        }
        out
    }

    /// What a read of `conn`'s state found: `None`, it holds no more (gone
    /// from the kit, or no longer held). A changed state is a change;
    /// the first read only sets it (the join was one).
    pub fn apply_check(&mut self, key: &DocKey, conn: ConnId, found: Option<(Sig, Option<u64>)>, now: u64) {
        let Some((sig, last_edit)) = found else {
            self.on_left(key, conn, now);
            return;
        };
        let Some(r) = self.docs.get_mut(key).and_then(|recs| recs.iter_mut().find(|r| r.conn == conn)) else {
            return;
        };
        let was = r.sig.replace(sig);
        let next = if sig.editing {
            let until = last_edit.map_or(now + RECHECK_MS, |t| (t + EDITING_MS).max(now + 1));
            // A claim can lapse before the minute is up: read again sooner.
            Some(if sig.claims > 0 { until.min(now + RECHECK_MS) } else { until })
        } else if sig.editor || sig.claims > 0 {
            Some(now + RECHECK_MS)
        } else {
            None
        };
        r.check_at = match (r.check_at, next) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        if was.is_some_and(|w| w != sig) {
            self.changed(&key.space, now);
        }
    }

    pub fn take_layout_dirty(&mut self) -> Vec<String> {
        std::mem::take(&mut self.layout_dirty).into_iter().collect()
    }

    /// The files `space`'s layout shows as a tab now: a different set
    /// than last seen, among the docs agents hold there, is a change (a
    /// tab for any other file changes nothing in the list).
    pub fn apply_tabs(&mut self, space: &str, shown: BTreeSet<String>, now: u64) {
        let held = self.held_paths(space);
        if held.is_empty() {
            return;
        }
        let shown: BTreeSet<String> = shown.intersection(&held).cloned().collect();
        if self.tabs.get(space) != Some(&shown) {
            self.tabs.insert(space.to_string(), shown);
            self.changed(space, now);
        }
    }

    /// The route saw `space`'s tab set: kept only when none was, so a
    /// layout change the tick hasn't compared yet still goes out.
    pub fn saw_tabs(&mut self, space: &str, shown: &BTreeSet<String>) {
        let held = self.held_paths(space);
        if held.is_empty() {
            return;
        }
        self.tabs.entry(space.to_string()).or_insert_with(|| shown.intersection(&held).cloned().collect());
    }

    /// The events due: each workspace whose first unsent change is
    /// [`COALESCE_MS`] old, with its revision.
    pub fn due_emits(&mut self, now: u64) -> Vec<(String, u64)> {
        let due: Vec<String> = self.pending.iter().filter(|(_, at)| now.saturating_sub(**at) >= COALESCE_MS).map(|(s, _)| s.clone()).collect();
        due.into_iter()
            .map(|s| {
                self.pending.remove(&s);
                let rev = self.revision_of(&s);
                (s, rev)
            })
            .collect()
    }

    /// Every doc of `space` an agent holds, with those agents (by pid,
    /// their connections and `openedAt`), by path.
    pub fn agents_in(&self, space: &str) -> Vec<(DocKey, Vec<HeldAgent>)> {
        let mut out: Vec<(DocKey, Vec<HeldAgent>)> = self
            .docs
            .iter()
            .filter(|(k, _)| k.space == space)
            .filter_map(|(k, recs)| {
                let mut agents: Vec<HeldAgent> = Vec::new();
                for r in recs.iter().filter(|r| r.agent) {
                    match agents.iter_mut().find(|a| a.pid == r.pid) {
                        Some(a) => {
                            a.conns.push(r.conn);
                            a.opened_at = a.opened_at.min(r.opened_at);
                        }
                        None => agents.push(HeldAgent { pid: r.pid.clone(), conns: vec![r.conn], opened_at: r.opened_at }),
                    }
                }
                (!agents.is_empty()).then(|| (k.clone(), agents))
            })
            .collect();
        out.sort_by(|a, b| a.0.path.cmp(&b.0.path));
        out
    }
}

fn state() -> MutexGuard<'static, State> {
    static S: OnceLock<Mutex<State>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(State::new(host::now_ms()))).lock().unwrap_or_else(|p| p.into_inner())
}

// ── hooks ──────────────────────────────────────────────────────────────

/// A held join (`/cli/docs/open`, a tab's socket).
pub fn opened(key: &DocKey, pid: &str, conn: ConnId, agent: bool) {
    state().opened(key, pid, conn, agent, host::now_ms());
}

/// The kit's `Left` (with the session locked: this lock only).
pub fn on_left(key: &DocKey, conn: ConnId) {
    state().on_left(key, conn, host::now_ms());
}

/// The kit closed the session of `key` (with the session locked).
pub fn on_closed(key: &DocKey) {
    state().on_closed(key, host::now_ms());
}

/// The kit's events (with the session locked: this lock only): a
/// connection that left, a session that closed with everyone in it.
pub fn on_audit(ev: &AuditEvent) {
    super::types::on_audit(ev);
    super::plain_files::on_audit(ev);
    match ev {
        AuditEvent::Left { key, conn, .. } => on_left(key, *conn),
        AuditEvent::SessionClosed { key, .. }
        | AuditEvent::DocDeleted { key, .. }
        | AuditEvent::Demoted { key, .. }
        | AuditEvent::Promoted { key, .. }
        | AuditEvent::EngineSwitched { key, .. } => on_closed(key),
        _ => {}
    }
}

/// `k5 doc mv`.
pub fn rekey(old: &DocKey, new: &DocKey) {
    super::types::rekey(old, new);
    super::plain_files::rekey(old, new);
    state().rekey(old, new, host::now_ms());
}

/// A docs call by `pid` on `key` ended.
pub fn touched(key: &DocKey, pid: &str) {
    state().touched(key, pid, host::now_ms());
}

/// `openedAt` for `/cli/docs/who`.
pub fn opened_at(key: &DocKey, pid: &str) -> Option<u64> {
    state().opened_at(key, pid)
}

/// A saved layout of workspace `project_id` (every `tab_order_changed`).
pub fn layout_saved(project_id: &str) {
    state().layout_saved(project_id);
}

/// The docs store was released: nobody holds anything.
pub fn clear() {
    super::types::clear();
    super::plain_files::clear();
    let mut s = state();
    let spaces: BTreeSet<String> = s.docs.keys().map(|k| k.space.clone()).collect();
    s.docs.clear();
    s.tabs.clear();
    s.layout_dirty.clear();
    let now = host::now_ms();
    for sp in spaces {
        s.changed(&sp, now);
    }
}

// ── the docs timer ─────────────────────────────────────────────────────

/// The held agent `pid`'s state through its own connection `conn`, or
/// `None` when it holds no more.
fn read_state(rt: &super::Runtime, key: &DocKey, pid: &str, conn: ConnId, now: u64) -> Option<(Sig, Option<u64>)> {
    let roster = roster_via(rt, key, conn)?;
    let e = roster.iter().find(|e| e.participant.pid == pid && matches!(e.stay, Stay::Held))?;
    Some((sig_of(e, now), e.last_edit_ms))
}

fn roster_via(rt: &super::Runtime, key: &DocKey, conn: ConnId) -> Option<Vec<RosterEntry>> {
    if let Some(s) = rt.get(key) {
        return s.roster(conn).ok();
    }
    rt.get_blob(key)?.roster(conn).ok()
}

fn editing(e: &RosterEntry, now: u64) -> bool {
    e.last_edit_ms.is_some_and(|t| now.saturating_sub(t) < EDITING_MS)
}

fn sig_of(e: &RosterEntry, now: u64) -> Sig {
    Sig { editor: matches!(e.role, Role::Editor), editing: editing(e, now), claims: e.claims.len() }
}

fn root_of(project_id: &str) -> Option<String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::db::schema::Project::get(&conn, project_id).ok().map(|p| p.path).filter(|p| !p.is_empty())
}

/// From the docs timer: due state reads, layout tab sets, then the
/// coalesced events.
pub(super) fn tick(rt: &super::Runtime) {
    let now = host::now_ms();
    let checks = state().due_checks(now);
    for (key, pid, conn) in checks {
        let found = read_state(rt, &key, &pid, conn, now);
        state().apply_check(&key, conn, found, now);
    }
    let dirty = state().take_layout_dirty();
    for space in dirty {
        let Some(root) = root_of(&space) else { continue };
        match k2_core::layout_file_tabs::shown_files(&space, Path::new(&root)) {
            Ok(shown) => state().apply_tabs(&space, shown, now),
            Err(e) => log_debug!("[docs] held: the layout of {space} wasn't read: {e}"),
        }
    }
    let due = state().due_emits(now);
    for (space, revision) in due {
        let workspace = root_of(&space).unwrap_or_default();
        crate::events::emit(crate::events::DocsEvent::DocPresenceChanged { project_id: space, workspace, revision });
    }
}

// ── GET /cli/docs/held ─────────────────────────────────────────────────

fn workspace_name(project_id: &str, names: &mut HashMap<String, String>) -> String {
    names
        .entry(project_id.to_string())
        .or_insert_with(|| {
            let db = k2_core::db::shared();
            let conn = db.lock();
            k2_core::db::schema::Project::get(&conn, project_id).map(|p| p.name).unwrap_or_default()
        })
        .clone()
}

/// The asker's read right on `rel` of workspace `id`, the way every docs
/// route checks it; `None` when they can't read it (or it isn't there).
pub(super) fn readable(caller: &DocCaller, id: &str, rel: &str, store: Option<&k2_mpc_base::store::DocStore>) -> Option<Target> {
    if routes::early_refusal(caller, Some(id), rel).is_some() {
        return None;
    }
    let t = target::resolve(Some(id), rel, caller.default_workspace()).ok()?;
    routes::rights_or_refusal(caller, &t, Some(id), store).ok()?;
    Some(t)
}

/// `GET /cli/docs/held?workspace=<id>` (an agent: its own when absent).
pub(super) fn route(caller: &DocCaller, input: &Input<'_>) -> CliResponse {
    let named = match input.str("workspace").filter(|w| !w.trim().is_empty()).or_else(|| caller.default_workspace().map(str::to_string)) {
        Some(w) => w,
        None => return routes::bad(format!("name the workspace: {HELD}?workspace=<id>")),
    };
    let (id, root) = match target::workspace_root(named.trim()) {
        Ok(w) => w,
        Err(r) => return refusal(r.status, r.code, r.message),
    };
    if let DocCaller::Agent { project_id, .. } = caller {
        if project_id != &id && !k2_core::connections::are_local_peers(project_id, &id) {
            return routes::not_connected(named.trim());
        }
    }
    // The revision first: the list read after it is at least as new.
    let (revision, held) = {
        let s = state();
        (s.revision_of(&id), s.agents_in(&id))
    };
    let Ok(rt) = super::runtime() else {
        return routes::ok(json!({ "workspace": id, "revision": revision, "docs": [] }));
    };
    let store = rt.store();
    let shown = if held.is_empty() {
        BTreeSet::new()
    } else {
        match k2_core::layout_file_tabs::shown_files(&id, Path::new(&root)) {
            Ok(s) => {
                state().saw_tabs(&id, &s);
                s
            }
            Err(e) => {
                log_debug!("[docs] held: the layout of {id} wasn't read: {e}");
                BTreeSet::new()
            }
        }
    };
    let now = host::now_ms();
    let mut names = HashMap::new();
    let mut docs = Vec::new();
    for (key, agents) in held {
        if readable(caller, &id, &key.path, store.as_deref()).is_none() {
            continue;
        }
        // The roster through a held agent's own connection.
        let Some(roster) = agents.iter().flat_map(|a| a.conns.iter()).find_map(|c| roster_via(&rt, &key, *c)) else {
            continue;
        };
        let rows: Vec<Value> = agents
            .iter()
            .filter_map(|a| {
                let e = roster
                    .iter()
                    .find(|e| e.participant.pid == a.pid && matches!(e.stay, Stay::Held) && e.participant.kind == ParticipantKind::Agent)?;
                let ws = a.pid.strip_prefix(AGENT_PREFIX).map(|p| workspace_name(p, &mut names)).unwrap_or_default();
                Some(json!({
                    "id": a.pid,
                    "name": e.participant.name,
                    "workspaceName": ws,
                    // One participant per workspace today: a sidecar
                    // shares its agent's. Named once helpers are their own.
                    "sidecar": Value::Null,
                    "role": match e.role { Role::Editor => "editor", Role::Viewer => "viewer" },
                    "lastEditMs": e.last_edit_ms,
                    "openedAt": a.opened_at,
                    "claims": e.claims.len(),
                    "editing": editing(e, now),
                }))
            })
            .collect();
        if rows.is_empty() {
            continue;
        }
        docs.push(json!({ "path": key.path, "hasTab": shown.contains(&key.path), "agents": rows }));
    }
    routes::ok(json!({ "workspace": id, "revision": revision, "docs": docs }))
}

// ── k5 doc open --tab ──────────────────────────────────────────────────

/// `--tab`: a tab for the doc at the end of the first column of its
/// workspace's saved layout (revision-checked), selection and focus
/// unchanged; nothing when one is there. The `tab_order_changed` every
/// layout save sends goes out. Returns the answer's `tab`.
pub fn show_tab(t: &Target) -> Value {
    match k2_core::layout_file_tabs::ensure_file_tab(&t.project_id, &t.root, &t.rel) {
        Ok(k2_core::sidecar::LayoutWrite::Wrote { workspace_id, revision }) => {
            crate::events::emit(crate::events::DocsEvent::TabOrderChanged {
                workspace_path: t.root.to_string_lossy().into_owned(),
                project: t.project_id.clone(),
                workspace: workspace_id,
                revision,
            });
            json!({ "added": true, "revision": revision })
        }
        Ok(k2_core::sidecar::LayoutWrite::Unchanged { .. }) => json!({ "added": false, "already": true }),
        Ok(k2_core::sidecar::LayoutWrite::NoWorkspace) => json!({
            "added": false,
            "error": "this workspace has no saved layout yet: open it in the app once",
        }),
        Err(e) => json!({ "added": false, "error": format!("the layout wasn't saved: {e}") }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(space: &str, path: &str) -> DocKey {
        DocKey { space: space.into(), path: path.into() }
    }

    /// Distinct connection ids, from the kit's own counter.
    fn conns(n: usize) -> Vec<ConnId> {
        test_conns(n)
    }

    #[test]
    fn opened_at_is_the_first_held_join_and_is_kept_until_the_last_one_leaves() {
        let mut s = State::new(1_000);
        let k = key("ws-a", "notes/plan.md");
        let c = conns(2);
        s.opened(&k, "agent:ws-a", c[0], true, 2_000);
        assert_eq!(s.opened_at(&k, "agent:ws-a"), Some(2_000));
        // The same connection again (a second `doc open`): nothing moves.
        s.opened(&k, "agent:ws-a", c[0], true, 9_000);
        assert_eq!(s.opened_at(&k, "agent:ws-a"), Some(2_000));
        // A second held connection keeps the first time.
        s.opened(&k, "agent:ws-a", c[1], true, 5_000);
        assert_eq!(s.opened_at(&k, "agent:ws-a"), Some(2_000));
        // Edits are calls: they never move it.
        s.touched(&k, "agent:ws-a", 6_000);
        assert_eq!(s.opened_at(&k, "agent:ws-a"), Some(2_000));
        s.on_left(&k, c[0], 7_000);
        assert_eq!(s.opened_at(&k, "agent:ws-a"), Some(2_000), "still held through the other");
        s.on_left(&k, c[1], 8_000);
        assert_eq!(s.opened_at(&k, "agent:ws-a"), None, "left: cleared");
        assert!(s.agents_in("ws-a").is_empty());
        // Joined again later: a new time.
        s.opened(&k, "agent:ws-a", c[0], true, 10_000);
        assert_eq!(s.opened_at(&k, "agent:ws-a"), Some(10_000));
    }

    #[test]
    fn only_agents_are_listed_and_only_agents_change_the_revision() {
        let mut s = State::new(1_000);
        let k = key("ws-a", "a.md");
        let c = conns(2);
        let r0 = s.revision_of("ws-a");
        s.opened(&k, "person:owner", c[0], false, 2_000);
        assert_eq!(s.revision_of("ws-a"), r0, "a person's tab is no change to the list");
        assert!(s.agents_in("ws-a").is_empty(), "people are not listed");
        assert_eq!(s.opened_at(&k, "person:owner"), Some(2_000), "but /cli/docs/who has their openedAt");
        s.opened(&k, "agent:ws-b", c[1], true, 3_000);
        assert!(s.revision_of("ws-a") > r0);
        let listed = s.agents_in("ws-a");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].1, vec![HeldAgent { pid: "agent:ws-b".into(), conns: vec![c[1]], opened_at: 3_000 }]);
        assert!(s.agents_in("ws-b").is_empty(), "listed under the doc's workspace, not the agent's");
    }

    #[test]
    fn changes_go_out_coalesced_once_per_window() {
        let mut s = State::new(1_000);
        let c = conns(3);
        s.opened(&key("ws-a", "a.md"), "agent:x", c[0], true, 10_000);
        s.opened(&key("ws-a", "b.md"), "agent:x", c[1], true, 10_100);
        s.opened(&key("ws-a", "c.md"), "agent:x", c[2], true, 10_400);
        assert!(s.due_emits(10_499).is_empty(), "not before the window ends");
        let out = s.due_emits(10_500);
        assert_eq!(out, vec![("ws-a".to_string(), s.revision_of("ws-a"))], "three changes, one event");
        assert!(s.due_emits(20_000).is_empty(), "and only once");
        s.on_left(&key("ws-a", "b.md"), c[1], 30_000);
        assert_eq!(s.due_emits(30_500).len(), 1, "a leave is a change");
    }

    #[test]
    fn revisions_only_go_up() {
        let mut s = State::new(50_000);
        let c = conns(2);
        assert_eq!(s.revision_of("ws-a"), 50_000, "a workspace with no change answers the start");
        s.opened(&key("ws-a", "a.md"), "agent:x", c[0], true, 10);
        let r1 = s.revision_of("ws-a");
        assert!(r1 > 50_000);
        s.opened(&key("ws-a", "b.md"), "agent:x", c[1], true, 10);
        assert!(s.revision_of("ws-a") > r1, "even with the clock behind");
    }

    #[test]
    fn editing_to_viewing_is_a_change_found_by_the_timer() {
        let mut s = State::new(0);
        let k = key("ws-a", "a.md");
        let c = conns(1)[0];
        s.opened(&k, "agent:x", c, true, 1_000);
        let _ = s.due_emits(10_000);
        let due = s.due_checks(1_000 + FIRST_CHECK_MS);
        assert_eq!(due, vec![(k.clone(), "agent:x".to_string(), c)]);
        // First read: viewing. Sets it, no change.
        let viewing = Sig { editor: false, editing: false, claims: 0 };
        let r = s.revision_of("ws-a");
        s.apply_check(&k, c, Some((viewing, None)), 1_300);
        assert_eq!(s.revision_of("ws-a"), r, "the first read is no change");
        assert!(s.due_checks(1_000_000).is_empty(), "nothing to watch while it only views");
        // It edits: its call marks it; the read finds it editing.
        s.touched(&k, "agent:x", 2_000);
        let editing = Sig { editor: true, editing: true, claims: 0 };
        assert_eq!(s.due_checks(2_000).len(), 1);
        s.apply_check(&k, c, Some((editing, Some(2_000))), 2_000);
        assert!(s.revision_of("ws-a") > r, "viewing to editing is a change");
        let r = s.revision_of("ws-a");
        // The timer reads it again when the minute is up, not before.
        assert!(s.due_checks(2_000 + EDITING_MS - 1).is_empty());
        assert_eq!(s.due_checks(2_000 + EDITING_MS).len(), 1);
        s.apply_check(&k, c, Some((viewing, Some(2_000))), 2_000 + EDITING_MS);
        assert!(s.revision_of("ws-a") > r, "editing to viewing is a change");
    }

    #[test]
    fn a_read_that_finds_no_hold_drops_it() {
        let mut s = State::new(0);
        let k = key("ws-a", "a.md");
        let c = conns(1)[0];
        s.opened(&k, "agent:x", c, true, 1_000);
        let r = s.revision_of("ws-a");
        s.apply_check(&k, c, None, 2_000);
        assert!(s.agents_in("ws-a").is_empty());
        assert!(s.revision_of("ws-a") > r);
    }

    #[test]
    fn a_layout_save_counts_only_when_the_tab_set_changes_and_an_agent_holds_a_doc() {
        let mut s = State::new(0);
        s.layout_saved("ws-a");
        assert!(s.take_layout_dirty().is_empty(), "no held doc there: nothing to read");
        let c = conns(1)[0];
        s.opened(&key("ws-a", "a.md"), "agent:x", c, true, 1_000);
        let _ = s.due_emits(5_000);
        let set = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<BTreeSet<_>>();
        s.saw_tabs("ws-a", &set(&["b.md"]));
        s.layout_saved("ws-a");
        assert_eq!(s.take_layout_dirty(), vec!["ws-a".to_string()]);
        let r = s.revision_of("ws-a");
        s.apply_tabs("ws-a", set(&["b.md"]), 6_000);
        assert_eq!(s.revision_of("ws-a"), r, "the same tabs (another tab moved): no change");
        s.apply_tabs("ws-a", set(&["a.md", "b.md"]), 7_000);
        assert!(s.revision_of("ws-a") > r, "a.md got a tab");
        // The route seeing a newer set never hides a change from the timer.
        s.saw_tabs("ws-a", &set(&["c.md"]));
        let r = s.revision_of("ws-a");
        s.apply_tabs("ws-a", set(&["c.md"]), 8_000);
        assert!(s.revision_of("ws-a") > r);
    }

    /// The last agent leaves while its doc has a tab; the tab is closed
    /// with nobody holding anything; the agent holds it again (no tab),
    /// and then it gets a tab: that is a change, never hidden by the tab
    /// set kept from before the leave.
    #[test]
    fn a_tab_after_the_last_agent_left_and_came_back_is_a_change() {
        let mut s = State::new(0);
        let k = key("ws-a", "a.md");
        let c = conns(2);
        let set = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<BTreeSet<_>>();
        s.opened(&k, "agent:x", c[0], true, 1_000);
        s.saw_tabs("ws-a", &set(&["a.md"]));
        s.on_left(&k, c[0], 2_000);
        s.layout_saved("ws-a");
        assert!(s.take_layout_dirty().is_empty(), "nobody holds a doc there: nothing to read");
        s.opened(&k, "agent:x", c[1], true, 3_000);
        s.saw_tabs("ws-a", &set(&[]));
        let _ = s.due_emits(10_000);
        let r = s.revision_of("ws-a");
        s.apply_tabs("ws-a", set(&["a.md"]), 11_000);
        assert!(s.revision_of("ws-a") > r, "a.md got a tab again: a change");
        assert_eq!(s.due_emits(11_500).len(), 1, "and an event");
    }

    /// A person opening or closing a tab for a file no agent holds
    /// changes nothing in the list: no event.
    #[test]
    fn a_tab_for_a_file_no_agent_holds_is_no_change() {
        let mut s = State::new(0);
        let set = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<BTreeSet<_>>();
        s.opened(&key("ws-a", "a.md"), "agent:x", conns(1)[0], true, 1_000);
        s.saw_tabs("ws-a", &set(&["notes.md"]));
        let _ = s.due_emits(10_000);
        let r = s.revision_of("ws-a");
        s.apply_tabs("ws-a", set(&["notes.md", "other.md"]), 11_000);
        s.apply_tabs("ws-a", set(&[]), 12_000);
        assert_eq!(s.revision_of("ws-a"), r, "tabs for files nobody holds: no change");
        assert!(s.due_emits(20_000).is_empty());
    }

    /// Editing with a claim: read again within the recheck time, not only
    /// when the editing minute is up (a claim can lapse first).
    #[test]
    fn editing_with_a_claim_is_read_again_within_the_recheck_time() {
        let mut s = State::new(0);
        let k = key("ws-a", "a.md");
        let c = conns(1)[0];
        s.opened(&k, "agent:x", c, true, 1_000);
        let _ = s.due_checks(1_000 + FIRST_CHECK_MS);
        s.apply_check(&k, c, Some((Sig { editor: true, editing: true, claims: 1 }, Some(2_000))), 2_000);
        assert_eq!(s.due_checks(2_000 + RECHECK_MS).len(), 1, "due at the recheck time, before the minute is up");
    }

    #[test]
    fn closing_or_moving_a_doc_takes_its_holds_along() {
        let mut s = State::new(0);
        let c = conns(2);
        s.opened(&key("ws-a", "a.md"), "agent:x", c[0], true, 1_000);
        s.rekey(&key("ws-a", "a.md"), &key("ws-a", "b.md"), 2_000);
        assert_eq!(s.opened_at(&key("ws-a", "b.md"), "agent:x"), Some(1_000));
        assert_eq!(s.opened_at(&key("ws-a", "a.md"), "agent:x"), None);
        s.on_closed(&key("ws-a", "b.md"), 3_000);
        assert!(s.agents_in("ws-a").is_empty());
    }

    /// Distinct connection ids for unit tests (the kit mints them; a scratch
    /// session's joins give real ones).
    fn test_conns(n: usize) -> Vec<ConnId> {
        use k2_mpc_base::session::{Config, Participant, SessionManager};
        use std::sync::Arc;
        struct Open;
        impl k2_mpc_base::session::Host for Open {
            fn rights(&self, _: &k2_mpc_base::session::Participant, _: &DocKey) -> k2_mpc_base::session::Rights {
                k2_mpc_base::session::Rights::editor()
            }
            fn now_ms(&self) -> u64 {
                1_700_000_000_000
            }
            fn on_event(&self, _: &k2_mpc_base::session::AuditEvent) {}
        }
        let dir = std::env::temp_dir().join(format!("k2-docs-held-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("dir");
        let store = Arc::new(k2_mpc_base::store::DocStore::open(dir.join("docs.redb")).expect("store"));
        let mgr = SessionManager::new(store, Arc::new(Open), Config::default());
        let s = mgr
            .open(Arc::new(k2_mpc_base::session::TextFilePack::new("markdown", 4 << 20)), &key_for_conns(), Some(b"x\n"))
            .expect("open");
        (0..n)
            .map(|i| {
                s.join(Participant::new(format!("person:t{i}"), "T", "#123456", ParticipantKind::Person, "cli"), Stay::Held)
                    .expect("join")
                    .conn
            })
            .collect()
    }

    fn key_for_conns() -> DocKey {
        DocKey { space: "held-test".into(), path: "conns.md".into() }
    }
}
