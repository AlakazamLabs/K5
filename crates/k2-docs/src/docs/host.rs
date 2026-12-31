//! K2 as the multiplayer kit's [`Host`]: rights per participant, the clock,
//! and the audit sink (Markdown multiplayer v1, K2).
//!
//! **Rights come from the pid alone.** The kit asks [`Host::rights`] at join,
//! on every call (read), on every edit (edit) and on history reads
//! (history), with the session locked. K2 stamps every participant itself
//! ([`super::caller`]), so the pid names who it is, and this module
//! re-derives that principal's rights from K2's current state on each call:
//! a removed login, a removed connection or a revoked share takes effect on
//! the next call, and within the 2 s upkeep for open connections.
//!
//! | pid | Who | Rights |
//! |---|---|---|
//! | `person:owner` | the owner token, a shell tab (via `terminal`), a login the owner linked | all, any workspace |
//! | `person:<login>` | a Member, Admin or Owner Connect login | all, any workspace |
//! | `person:<login>` | a Voice & Chat only login (below Member) | none |
//! | `agent:<project id>` | an agent's passport (Loopback / its cell socket) | its own workspace: all. Another workspace: a connection **and** a share (MI25), see [`agent_rights`] |
//!
//! Rights are `{read, edit, history}` (kit amendment 1). History is never
//! implied by read or edit (K-PERM-9): people have it, an agent has it in
//! its own workspace, and elsewhere only where a share grants it. Acting on
//! someone's behalf never widens an agent's rights (K-PERM-10): the kit asks
//! about the agent's own pid.
//!
//! **Called under a session lock**: never call into the kit from here, and
//! take K2's DB lock only briefly (the DB lock is never held while calling
//! the kit anywhere in `docs`, so the order is always session, then DB).
//!
//! Audit: refusals, removals and approvals go to the Access Audit
//! (`auth_audit`) as metadata only (doc key, pid, action); joins and leaves
//! to the debug log.

use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, Weak};
use std::time::{SystemTime, UNIX_EPOCH};

use k2_core::log_debug;
use k2_mpc_base::session::{
    AuditEvent, ClaimEnd, ConnId, Host, LeaveReason, Participant, PurgedScope, ReservationEnd, Rights,
};
use k2_mpc_base::store::{DocKey, DocStore, PurgeCounts};
use k2_core::brand::CLI_NAME;

/// pid prefix for people.
pub const PERSON_PREFIX: &str = "person:";
/// pid prefix for agents (followed by the workspace's project id).
pub const AGENT_PREFIX: &str = "agent:";

/// Access Audit event names (Settings → Access Audit).
pub const AUDIT_REFUSED: &str = "doc-refused";
pub const AUDIT_REMOVED: &str = "doc-removed";
pub const AUDIT_APPROVAL: &str = "doc-approval";
/// The file under a live doc changed outside K2, went missing, stopped
/// decoding, came back, or failed to read/write.
pub const AUDIT_FILE: &str = "doc-file";
/// The audit `user` for file events (the kit's outside-edit participant).
const EXTERNAL: &str = k2_mpc_base::session::EXTERNAL_PID;
/// Tier 0: an owner broke someone's lease.
pub const AUDIT_LEASE_BROKEN: &str = "doc-lease-broken";
/// Tier 0: another program saved a file under someone's lease, over a
/// version the file never got, or (kit v0.14.0) over a version the kit
/// wrote (an agent's write, a restore, a merge): the save is current, the
/// replaced content is a version and a conflict copy. Since kit v0.15.0
/// also a live keyed doc's save over the kit's write.
pub const AUDIT_CONFLICT: &str = "doc-conflict";
/// A purge (owner only; not on `k2 doc`): scope and counts, never content.
pub const AUDIT_PURGED: &str = "doc-purged";
/// A removed workspace's tier-0 blob key was destroyed with its blobs.
pub const AUDIT_SPACE_KEY_PURGED: &str = "doc-space-key-purged";
/// An outside save may have removed or replaced text someone wrote through
/// the kit (kit v0.9.7.2): line numbers only, never the text.
pub const AUDIT_OUTSIDE_OVERRIDE: &str = "doc-outside-override";
/// K2 closed a doc's live session (a multiplayer core switched off): the
/// connections that were in it, as a count.
pub const AUDIT_SESSION_CLOSED: &str = "doc-session-closed";
/// Grouped commits (kit v0.23.0): a commit failed at the disk, so the store
/// reopened at what was on disk, and each live doc reloaded from it. The
/// doc and its versions (lost from, kept at), never content.
pub const AUDIT_ROLLED_BACK: &str = "doc-rolled-back";
/// Kit v0.29.0: rows of a doc that didn't decode were made again, from its
/// file (`sync`: the file holds exactly what the doc holds) or from its other
/// rows, and the doc works. The doc and which rows, never content.
pub const AUDIT_REBUILT: &str = "doc-rebuilt";

/// What a person reads in the doc's tab after a rollback (grouped commits):
/// plain words, what happened and what to do. The tab joins again by itself.
pub const ROLLED_BACK_NOTE: &str = "Saving to disk failed, so this document went back to what was last saved: \
     your last fraction of a second of edits was rolled back. Check your last change and make it again if it's missing.";

/// The connections the kit dropped with `LeaveReason::RolledBack`, until
/// their socket reads it ([`take_rolled_back_conn`]).
fn rolled_back_conns() -> &'static Mutex<HashSet<(DocKey, ConnId)>> {
    static S: std::sync::OnceLock<Mutex<HashSet<(DocKey, ConnId)>>> = std::sync::OnceLock::new();
    S.get_or_init(|| Mutex::new(HashSet::new()))
}

/// When the store last rolled back (`AuditEvent::StoreRolledBack`), ms; 0: never.
static STORE_ROLLED_BACK_AT: AtomicU64 = AtomicU64::new(0);

/// The kit dropped `conn` on `key` after a rollback (the `Left` event).
pub(super) fn note_rolled_back_conn(key: &DocKey, conn: ConnId) {
    let mut set = rolled_back_conns().lock().unwrap_or_else(|p| p.into_inner());
    // A socket that was already gone never reads its entry: keep the set small.
    if set.len() >= ROLLED_BACK_CONNS_MAX {
        set.clear();
    }
    set.insert((key.clone(), conn));
}

/// At most this many dropped connections wait for their socket to read them.
const ROLLED_BACK_CONNS_MAX: usize = 4096;

/// Whether the kit dropped `conn` on `key` after a rollback; it is
/// forgotten as it's read, so a socket says it once.
pub fn take_rolled_back_conn(key: &DocKey, conn: ConnId) -> bool {
    rolled_back_conns().lock().unwrap_or_else(|p| p.into_inner()).remove(&(key.clone(), conn))
}

/// When the store last rolled back (ms since the epoch), if it has since
/// this daemon started.
pub fn store_rolled_back_at() -> Option<u64> {
    Some(STORE_ROLLED_BACK_AT.load(Ordering::SeqCst)).filter(|ms| *ms > 0)
}

/// The audit line of a doc whose rows were made again ([`AUDIT_REBUILT`]):
/// its key, where they came from and which rows, never content.
pub fn rebuilt_outcome(key: &DocKey, what: &str) -> String {
    let from = if what == "sync" { "its file" } else { "its other rows" };
    format!("{} rebuilt from {from} what={what}", key_label(key))
}

/// The audit line of a doc's rollback: its key and versions.
pub fn rolled_back_outcome(key: &DocKey, lost_from: u64, durable_seq: u64) -> String {
    format!("{} rolled_back lost_from={lost_from} kept={durable_seq}", key_label(key))
}

thread_local! {
    /// While [`collect_disk_errors`] runs on this thread: the kit's
    /// `DiskError`s, by doc.
    static DISK_ERRORS: std::cell::RefCell<Option<Vec<(DocKey, String)>>> = const { std::cell::RefCell::new(None) };
}

/// Run `f` and collect the `AuditEvent::DiskError`s the kit reports while it
/// runs. The kit calls [`Host::on_event`] on the calling thread, so what is
/// collected is what `f`'s own kit calls reported (a host close's
/// write-backs), never another thread's.
pub fn collect_disk_errors<R>(f: impl FnOnce() -> R) -> (R, Vec<(DocKey, String)>) {
    let outer = DISK_ERRORS.with(|c| c.borrow_mut().replace(Vec::new()));
    let r = f();
    let got = DISK_ERRORS.with(|c| std::mem::replace(&mut *c.borrow_mut(), outer)).unwrap_or_default();
    (r, got)
}

/// What one principal may do with one doc (K2's copy of the kit's `Rights`,
/// with a wire shape). `owner` (break a tier-0 lease, purge, erase a
/// participant) is never implied by the others. `comment` is the explicit
/// comment grant of a read-only share: edit implies commenting
/// (the ruling), so editors need nothing extra, and a read-only share comments
/// only when it was granted (`k2 doc share --comment`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DocRights {
    pub read: bool,
    pub edit: bool,
    pub history: bool,
    pub owner: bool,
    pub comment: bool,
}

impl DocRights {
    pub const NONE: DocRights = DocRights { read: false, edit: false, history: false, owner: false, comment: false };
    pub const FULL: DocRights = DocRights { read: true, edit: true, history: true, owner: false, comment: false };
    /// The box owner and Admin logins: everything, and the doc owner's acts.
    pub const OWNER: DocRights = DocRights { read: true, edit: true, history: true, owner: true, comment: false };

    /// The kit's view. Nothing without read; edit, history, owner and the
    /// comment grant only with it (`Rights::with_comment`; edit implies it).
    pub fn kit(self) -> Rights {
        let base = match (self.read, self.edit) {
            (true, true) => Rights::editor(),
            (true, false) => Rights::read_only(),
            _ => return Rights::none(),
        };
        base.with_history(self.history).with_owner(self.owner).with_comment(self.comment)
    }

    /// Whether these rights may comment: read, and edit or the comment grant.
    pub fn may_comment(self) -> bool {
        self.kit().may_comment()
    }

    /// Wire shape: `{read, edit, history, comment}` (`comment`: may comment).
    pub fn json(self) -> serde_json::Value {
        serde_json::json!({ "read": self.read, "edit": self.edit, "history": self.history, "comment": self.may_comment() })
    }
}

/// Why a cross-workspace agent has no rights (for the refusal it gets).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CrossRefusal {
    /// No comms connection between the two workspaces (taught as
    /// `k2 connections add`, `walls.rs`).
    NotConnected,
    /// Connected, but nobody shared this file or a folder above it (MI25).
    NotShared,
    /// A path no share reaches (`shares::never_shared`: `.k2/secrets`, the
    /// secret-path rules): answered as no file at all.
    Hidden,
}

/// A parsed pid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Principal {
    /// `person:<person key>`: `owner` or a Connect login.
    Person(String),
    /// `agent:<project id>`.
    Agent(String),
}

impl Principal {
    pub fn parse(pid: &str) -> Option<Principal> {
        if let Some(k) = pid.strip_prefix(PERSON_PREFIX).filter(|k| !k.is_empty()) {
            return Some(Principal::Person(k.to_string()));
        }
        if let Some(id) = pid.strip_prefix(AGENT_PREFIX).filter(|k| !k.is_empty()) {
            return Some(Principal::Agent(id.to_string()));
        }
        None
    }

    pub fn pid(&self) -> String {
        match self {
            Principal::Person(k) => format!("{PERSON_PREFIX}{k}"),
            Principal::Agent(id) => format!("{AGENT_PREFIX}{id}"),
        }
    }
}

/// `named`, when it is a participant's id in any spelling, as the records
/// have it: a login is lower case ([`k2_core::notify_prefs::People::person_key`]).
/// The kit compares ids byte for byte. `None`: it is no id.
pub(super) fn pid_as_recorded(named: &str) -> Option<String> {
    let (kind, who) = named.trim().split_once(':')?;
    let (kind, who) = (format!("{}:", kind.trim().to_ascii_lowercase()), who.trim());
    match kind.as_str() {
        _ if who.is_empty() => None,
        PERSON_PREFIX => Some(format!("{kind}{}", who.to_ascii_lowercase())),
        AGENT_PREFIX => Some(format!("{kind}{}", uuid::Uuid::parse_str(who).map_or_else(|_| who.to_string(), |id| id.to_string()))),
        "kit:" => Some(format!("{kind}{who}")),
        _ => None,
    }
}

/// Whether `person_key` is a person on this box now: the owner, or a
/// Connect login that still exists, whatever its role. A Voice & Chat only
/// login is a person here (an agent may act for one it serves through a
/// shared Thread, and a log filter may name one) though it has no rights
/// on any doc ([`person_rights`]).
pub fn person_exists(person_key: &str) -> bool {
    person_key == k2_core::notify_prefs::OWNER || k2_core::connect_users::role_for_user(person_key).is_some()
}

/// Who a person asks for more access to a doc on this box (the editors'
/// read-only bar: "Ask <name> for edit access"): the box owner. People's
/// rights come from their login's role, which the owner (and Admin logins)
/// set, and only they share a doc with another workspace (`k2 doc share`,
/// an Admin route); a share record names workspaces, not people, and a
/// workspace's agent can't grant anything. So it is the owner's pid, as an
/// actor record where it goes out ([`super::live_deck::actor_record`]).
pub fn access_owner_pid() -> String {
    format!("{PERSON_PREFIX}{}", k2_core::notify_prefs::OWNER)
}

/// [`access_owner_pid`] as the routes' JSON: `{id, name, kind, colour}`.
pub fn access_owner_json() -> serde_json::Value {
    serde_json::from_str(&super::live_deck::actor_record(&access_owner_pid()).to_json()).unwrap_or(serde_json::Value::Null)
}

/// A person's rights on any doc on this box: the owner (and the logins the
/// owner linked, which resolve to `owner`) and every Member, Admin or Owner
/// login may do everything (Member writes files today: `/cli/fs/write-file`
/// is a Member route). A Voice & Chat only login (below Member,
/// prd-voice-chat-only-members-v1) and a login that no longer exists get
/// nothing. The doc owner's acts (breaking a tier-0 lease) are the box
/// owner's and Admin logins' (PRD Q21: the workspace owner and admins);
/// agents never have them.
pub fn person_rights(person_key: &str) -> DocRights {
    use k2_core::connect_users::Role;
    if person_key == k2_core::notify_prefs::OWNER {
        return DocRights::OWNER;
    }
    match k2_core::connect_users::role_for_user(person_key) {
        Some(role) if role >= Role::Admin => DocRights::OWNER,
        Some(role) if role >= Role::Member => DocRights::FULL,
        Some(_) | None => DocRights::NONE,
    }
}

/// 0.46.20: under a workspace's agent folder (`.k2/agent/`, under any of
/// the folder's names: the agent's role, whose launch line runs on its next
/// start) only a person with the doc owner's rights (the box owner, Owner
/// and Admin logins) edits; a Member login reads.
pub fn cap_agent_folder(r: DocRights, rel: &str) -> DocRights {
    if r.owner || !is_agent_folder(rel) {
        return r;
    }
    DocRights { edit: false, ..r }
}

/// `rel` (workspace-relative) is an agent folder or inside it, in any private
/// folder below the workspace's and in every layout
/// (`k2_core::workspace::agent_identity::agent_dir`).
pub fn is_agent_folder(rel: &str) -> bool {
    super::target::in_each_dot_dir(rel).iter().any(|l| {
        let mut parts = l.split('/').skip(1);
        match (parts.next(), parts.next(), parts.next(), parts.next()) {
            (Some("agent"), ..) | (Some("agents"), Some(_), Some(_), _) => true,
            (Some("skills" | "agent-templates"), Some(_), Some(file), None) => matches!(file.trim_end_matches(['.', ' ']), "role.md" | "agent.md"),
            _ => false,
        }
    })
}

/// An agent's rights on a doc in workspace `space`. Its own workspace: all.
/// Another workspace: a comms connection is required but not enough; a
/// person must have shared the file or a folder above it (MI25, K-PERM-4):
/// read, plus write, history and comment only where a share grants them.
/// `store` holds the shares (`None` once released: nothing is shared then).
pub fn agent_rights(agent_project: &str, space: &str, rel: &str, store: Option<&DocStore>) -> Result<DocRights, CrossRefusal> {
    if agent_project == space {
        return Ok(DocRights::FULL);
    }
    if !k2_core::connections::are_local_peers(agent_project, space) {
        return Err(CrossRefusal::NotConnected);
    }
    // Set-aside history keys stay within their owning workspace.
    if super::carry::is_shelf(rel) {
        return Err(CrossRefusal::NotShared);
    }
    // Secrets: never through a share, whatever it names.
    if super::shares::never_shared(rel) {
        return Err(CrossRefusal::Hidden);
    }
    let granted = store.and_then(|st| match super::shares::grant_all(st, space, agent_project, rel) {
        Ok(g) => g,
        Err(e) => {
            log_debug!("[docs] WARN: share lookup failed (refusing): {e}");
            None
        }
    });
    match granted {
        Some(g) => Ok(DocRights { read: true, edit: g.write, history: g.history, owner: false, comment: g.comment }),
        None => Err(CrossRefusal::NotShared),
    }
}

/// Rights for `pid` on `key`: the whole rule, used by the kit and by K2's
/// own pre-checks.
pub fn rights_for(pid: &str, key: &DocKey, store: Option<&DocStore>) -> DocRights {
    let r = match Principal::parse(pid) {
        Some(Principal::Person(k)) => cap_agent_folder(person_rights(&k), &key.path),
        Some(Principal::Agent(id)) => agent_rights(&id, &key.space, &key.path, store).unwrap_or(DocRights::NONE),
        None => DocRights::NONE,
    };
    // A `.blend` is read-only while the blend core is on, and so is a
    // drawing while the CAD core is on: no edit for anyone.
    super::cad_read_only::cap(&key.path, super::blend_read_only::cap(&key.path, r))
}

/// Who is being erased from which document right now.
static ERASING: std::sync::Mutex<Vec<(DocKey, String)>> = std::sync::Mutex::new(Vec::new());

/// While it lives, the participant, and an agent acting for them, has no
/// rights on the document: nobody joins or writes under an id that is being
/// taken out of its records.
pub(super) struct Erasing(DocKey, String);

impl Erasing {
    pub(super) fn begin(key: &DocKey, pid: &str) -> Erasing {
        let e = Erasing(key.clone(), pid.to_string());
        ERASING.lock().unwrap_or_else(|p| p.into_inner()).push((key.clone(), pid.to_string()));
        e
    }
}

impl Drop for Erasing {
    fn drop(&mut self) {
        let mut all = ERASING.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(i) = all.iter().position(|(k, p)| *k == self.0 && *p == self.1) {
            all.swap_remove(i);
        }
    }
}

pub(super) fn being_erased(who: &Participant, key: &DocKey) -> bool {
    let all = ERASING.lock().unwrap_or_else(|p| p.into_inner());
    all.iter().any(|(k, p)| k == key && (*p == who.pid || who.on_behalf_of.as_ref() == Some(p)))
}

/// The host. Holds only a weak handle on the store (for shares), so it never
/// keeps the file open past a release.
#[derive(Debug, Default)]
pub struct K2Host {
    store: Weak<DocStore>,
}

impl K2Host {
    pub fn new(store: Weak<DocStore>) -> Self {
        K2Host { store }
    }
}

impl Host for K2Host {
    fn rights(&self, who: &Participant, key: &DocKey) -> Rights {
        if being_erased(who, key) {
            return DocRights::NONE.kit();
        }
        let store = self.store.upgrade();
        rights_for(&who.pid, key, store.as_deref()).kit()
    }

    fn now_ms(&self) -> u64 {
        now_ms()
    }

    /// Tier 0's conflict copies go under the workspace's `.k2/conflicts/`
    /// (K-A11Y-5: out of the way, and out of Git: K2 writes a `*`
    /// `.gitignore` there the first time).
    fn conflict_dir(&self, file: &std::path::Path) -> Option<std::path::PathBuf> {
        conflict_dir_for(file)
    }

    /// Kit v0.14.0 (tier 0) and v0.15.0 (live keyed docs): the copy of an
    /// agent's replaced write is named after the agent (`notes (Ada's
    /// version).md`); anything else keeps the kit's name, with a person's
    /// name where the kit gave a pid ([`super::conflicts::copy_name`]).
    fn conflict_copy_name(&self, file_name: &str, at_ms: u64, who: &str) -> Option<String> {
        super::conflicts::copy_name(file_name, at_ms, who, &super::conflicts::K2Names)
    }

    /// Kit v0.19.0: a conflict copy the kit just wrote, as the doc K2
    /// serves there ([`super::target::doc_key_at`]), so a keyed watch's
    /// `outside_save` names it (`copy.doc`) and the view opens it as a doc.
    /// The copies go under the workspace's `.k2/conflicts/`, which K2 serves
    /// as docs. A file K2 wouldn't open (outside a workspace, K2's own
    /// configuration, the vault, over the cap) is `None`: the frame gives
    /// the path only. Called with the session locked: a path walk and the
    /// workspace list, as [`Host::rights`] already reads for shares.
    fn document_at(&self, file: &std::path::Path) -> Option<DocKey> {
        super::target::doc_key_at(file)
    }

    fn on_event(&self, ev: &AuditEvent) {
        // Docs agents hold (hidden tabs): a connection that left, a
        // session that closed. Its own lock only.
        super::held::on_audit(ev);
        match ev {
            AuditEvent::Refused { key, pid, action, need } => audit(
                AUDIT_REFUSED,
                pid,
                format!("{} action={action:?} need={need:?}", key_label(key)),
            ),
            AuditEvent::Approval { key, seq, pid, state } => audit(
                AUDIT_APPROVAL,
                pid,
                format!("{} change={seq} state={state:?}", key_label(key)),
            ),
            // Disk sync (kit C4): what happened to the file, metadata only.
            // A text doc's sockets also get the outside save as the keyed
            // watch's `outside_save` frame (the kit sends that frame to keyed
            // watches only): [`super::host_events::outside_save_on_text`].
            // `before_version`: the version the kit cut at the doc's version
            // just before the save (change `seq - 1`), in the commit it
            // made before this event ([`super::host_events::version_at`]).
            AuditEvent::ExternalEdit { key, seq } => {
                audit(AUDIT_FILE, EXTERNAL, format!("{} external_edit change={seq}", key_label(key)));
                let before = if super::host_events::is_text_doc(key) {
                    self.store
                        .upgrade()
                        .and_then(|st| super::host_events::version_at(&st, key, seq.saturating_sub(1)))
                } else {
                    None
                };
                super::host_events::outside_save_on_text(key, "ingested", Some(*seq), None, before, now_ms());
                // "Use their version": the save as the file holds it now.
                super::theirs::on_external_edit(key, *seq);
            }
            AuditEvent::FileMissing { key, unflushed } => {
                audit(AUDIT_FILE, EXTERNAL, format!("{} missing unflushed={unflushed}", key_label(key)));
                super::host_events::outside_save_on_text(key, "missing", None, None, None, now_ms());
            }
            AuditEvent::FileDeclined { key, code } => {
                audit(AUDIT_FILE, EXTERNAL, format!("{} declined code={code}", key_label(key)));
                super::host_events::outside_save_on_text(key, "declined", None, Some(*code), None, now_ms());
            }
            AuditEvent::FileRestored { key } => {
                audit(AUDIT_FILE, EXTERNAL, format!("{} restored", key_label(key)));
                super::host_events::file_restored(key);
            }
            // Kit v0.9.5: the file came back holding one of the kit's own
            // recent writes (a stale editor buffer), so it wasn't an edit.
            AuditEvent::EchoSuppressed { key } => {
                log_debug!("[docs] {}: a save of the kit's own earlier write was not taken as an edit", key_label(key))
            }
            // Kit v0.9.3's sampled edit check: never served, but a kit bug
            // to report (the doc takes the slow path until reloaded).
            AuditEvent::EditPathMismatch { key, client, change } => log_debug!(
                "[docs] WARN: kit edit check failed on {} (client {client}, change {change}); slow path until reloaded, report it to K2 Cores",
                key_label(key)
            ),
            AuditEvent::TextCacheMismatch { key, root, change } => log_debug!(
                "[docs] WARN: kit text cache check failed on {} (root {root}, change {change}); fresh reads until reloaded, report it to K2 Cores",
                key_label(key)
            ),
            AuditEvent::DiskError { key, error } => {
                DISK_ERRORS.with(|c| {
                    if let Some(v) = c.borrow_mut().as_mut() {
                        v.push((key.clone(), error.clone()));
                    }
                });
                log_debug!("[docs] WARN: disk error on {}: {error}", key_label(key));
                audit(AUDIT_FILE, EXTERNAL, format!("{} disk_error", key_label(key)))
            }
            AuditEvent::Left { key, pid, conn, reason } => {
                // The kit's session on this connection ended without a leave
                // (`k2 doc leave` ends only the leaver's origin itself): the
                // origins bound to it go ([`super::cad_origin`]).
                if !matches!(reason, LeaveReason::Left) {
                    super::cad_origin::kit_ended(key, *conn);
                }
                match reason {
                LeaveReason::Kicked | LeaveReason::RightsLost => audit(
                    AUDIT_REMOVED,
                    pid,
                    format!("{} {conn} reason={reason:?}", key_label(key)),
                ),
                LeaveReason::Left | LeaveReason::Idle => {
                    log_debug!("[docs] {pid} left {} ({conn}, {reason:?})", key_label(key))
                }
                // Kit v0.23.0, grouped commits: the doc reloaded at what was
                // on disk after a commit failed there; the socket tells its
                // person and joins again ([`rolled_back_conn`]).
                LeaveReason::RolledBack => {
                    note_rolled_back_conn(key, *conn);
                    log_debug!("[docs] {pid} rejoins {} after a rollback ({conn})", key_label(key))
                }
                // `LeaveReason` is `#[non_exhaustive]` since kit v0.23.0.
                _ => log_debug!("[docs] {pid} left {} ({conn}, {reason:?})", key_label(key)),
                }
            }
            // Purge stays off `k2 doc` (owner-only, a later surface); when it
            // runs, the audit gets what was reached (scope, counts), never
            // content and never a content hash (K-PURGE-1).
            AuditEvent::Purged { key, by, scope, counts } => {
                audit(AUDIT_PURGED, by, purged_outcome(key, scope, counts));
                // Previews (contract Item 8, hook 1): every scope drops the
                // doc's previews (purged text is in the pixels), off the lock.
                previews_purged(key, "purged");
                // A kept outside save may name a version the purge reached.
                super::host_events::forget_saves(key);
            }
            // Tier 0 (kit amendment 3): leases are presence (debug log);
            // a break and a conflicting save are audited, metadata only.
            AuditEvent::LeaseAcquired { key, pid, expires_ms, auto } => {
                log_debug!("[docs] {pid} holds the lease on {} until {expires_ms} (auto={auto})", key_label(key))
            }
            AuditEvent::LeaseEnded { key, pid, how } => {
                log_debug!("[docs] {pid}'s lease on {} ended ({how:?})", key_label(key))
            }
            AuditEvent::LeaseBroken { key, by, holder, expires_ms } => audit(
                AUDIT_LEASE_BROKEN,
                by,
                format!("{} holder={holder} expires_ms={expires_ms}", key_label(key)),
            ),
            AuditEvent::BlobConflict { key, current, kept, copy, lease_holder } => {
                audit(
                    AUDIT_CONFLICT,
                    EXTERNAL,
                    format!(
                        "{} current={current} kept={kept} copy={} lease_holder={}",
                        key_label(key),
                        copy.as_deref().unwrap_or("-"),
                        lease_holder.as_deref().unwrap_or("-")
                    ),
                );
                // The kit emits it once per copy (tier 0, and since kit
                // v0.15.0 a live keyed doc): the person is told once (a tab
                // notice and a Thread line) and the agents get an inbox note
                // (K-T0-3), off the session lock.
                super::conflicts::notify(super::conflicts::Conflict {
                    key: key.clone(),
                    current: *current,
                    kept: *kept,
                    copy: copy.clone(),
                    lease_holder: lease_holder.clone(),
                });
            }
            AuditEvent::BlobMerged { key, version } => {
                audit(AUDIT_FILE, EXTERNAL, format!("{} merged version={version}", key_label(key)))
            }
            // Agent presence (kit amendments 13/14): when a claim (or its
            // hand-off) ends with someone waiting, that agent is told the
            // lines are free and the version to re-read at. Off the lock.
            // Claims by node on a blob doc (kit A5): the roster's claims
            // changed; open tabs refresh the layer panel. Nobody waits in
            // line for a node claim (another's claim refuses, exit 5).
            AuditEvent::ClaimTaken { key, lines, .. } if lines.root == k2_mpc_base::session::NODE_CLAIM_ROOT => {
                super::indexer::changed(key, super::indexer::Change::ClaimTaken, None, None, None)
            }
            AuditEvent::ClaimEnded { key, pid, how, lines, version, .. } if lines.root == k2_mpc_base::session::NODE_CLAIM_ROOT => {
                log_debug!("[docs] {pid}'s node claim on {} ended ({})", key_label(key), how.as_str());
                super::indexer::changed(key, super::indexer::Change::ClaimEnded, Some(*version), None, None)
            }
            AuditEvent::ClaimEnded { key, pid, how, lines, version, next_waiter, .. } => {
                log_debug!("[docs] {pid}'s claim on {} lines {}-{} ended ({})", key_label(key), lines.first, lines.last, how.as_str());
                if let Some((_, waiter)) = next_waiter.as_ref().filter(|_| !matches!(how, ClaimEnd::Reset)) {
                    super::claims::notify_free(key.clone(), waiter.clone(), pid.clone(), (lines.first, lines.last), *version);
                }
            }
            AuditEvent::ReservationEnded { key, pid, how, lines, version, next_waiter, .. } => {
                log_debug!("[docs] {}'s hand-off on {} ended ({how:?})", pid, key_label(key));
                if let Some((_, waiter)) =
                    next_waiter.as_ref().filter(|_| !matches!(how, ReservationEnd::Claimed | ReservationEnd::Reset))
                {
                    super::claims::notify_free(key.clone(), waiter.clone(), pid.clone(), (lines.first, lines.last), *version);
                }
            }
            // The structure index (kit A1): a version wants indexing. The
            // session is locked: only queue the job (`indexer`).
            AuditEvent::IndexWanted { key, version } => super::indexer::want(key, *version),
            AuditEvent::IndexReady { key, version, nodes } => {
                log_debug!("[docs] {} version {version} indexed ({nodes} nodes)", key_label(key));
                super::indexer::changed(key, super::indexer::Change::IndexReady, Some(*version), None, None)
            }
            AuditEvent::IndexNotIndexed { key, version } => {
                log_debug!("[docs] {} version {version} has no index ({CLI_NAME} doc status says why)", key_label(key));
                super::indexer::changed(key, super::indexer::Change::IndexNotIndexed, Some(*version), None, None)
            }
            // Comments (kit A4): never a body. The people and agents a
            // comment mentions are told off the lock (the body is read with
            // `thread()` there); open tabs catch up with `comments --since`.
            AuditEvent::Annotation { key, seq, thread, comment, op, pid, on_behalf_of, mentions, anchor_key, .. } => {
                super::indexer::changed(key, super::indexer::Change::Annotation, None, Some(*seq), Some(thread.to_string()));
                // The docs socket's comment relay (contract gap 29): ids, op
                // and author only; the body is read through the routes.
                super::host_events::publish(super::host_events::HostEvent::Comment {
                    key: key.clone(),
                    thread: thread.to_string(),
                    comment: *comment,
                    op: op.name().to_string(),
                    author: pid.clone(),
                    at_ms: now_ms(),
                    anchor: anchor_key.as_ref().map(|k| k.to_string()),
                });
                if !mentions.is_empty() {
                    super::annotations::notify_mentions(super::annotations::Mention {
                        key: key.clone(),
                        thread: *thread,
                        comment: *comment,
                        op: op.name(),
                        by: pid.clone(),
                        on_behalf_of: on_behalf_of.clone(),
                        mentions: mentions.clone(),
                    });
                }
            }
            AuditEvent::AnchorState { key, thread, version, now, was, .. } => {
                log_debug!("[docs] {} {thread}: anchor {} at version {version}", key_label(key), now.name());
                super::host_events::publish(super::host_events::HostEvent::AnchorState {
                    key: key.clone(),
                    thread: thread.to_string(),
                    version: *version,
                    was: was.as_ref().map(|w| w.name().to_string()),
                    now: now.name().to_string(),
                });
                super::indexer::changed(key, super::indexer::Change::AnchorState, Some(*version), None, Some(thread.to_string()))
            }
            AuditEvent::RecheckFailed { key, error } => {
                log_debug!("[docs] WARN: rights re-check failed on {}: {error}", key_label(key))
            }
            // Kit v0.9.7.2: an outside save may have removed someone's text.
            // The note, with the text, goes to its author; the audit gets
            // line numbers only.
            AuditEvent::OutsideOverride { key, change, rule, region, by, version } => audit(
                AUDIT_OUTSIDE_OVERRIDE,
                EXTERNAL,
                format!(
                    "{} change={change} rule={rule} region={region} author={} version={}",
                    key_label(key),
                    by.as_deref().unwrap_or("-"),
                    version.map_or_else(|| "-".to_string(), |v| v.to_string())
                ),
            ),
            // Kit v0.9.7.2: K2 closed the session (`SessionManager::close_where`:
            // a multiplayer core switched off).
            AuditEvent::SessionClosed { key, connections, reason } => audit(
                AUDIT_SESSION_CLOSED,
                "k2",
                format!("{} reason={reason} connections={}", key_label(key), connections.len()),
            ),
            // Kit v0.17.0: a live text doc whose name now routes to tier 0
            // became a tier-0 doc under the same key (`open_blob_or_demote`).
            // Counts only; an outside save it kept beside the live state is
            // its own `BlobConflict` (the tab notice and the agents' note).
            AuditEvent::Demoted { key, connections, versions, changes, kept_both } => audit(
                AUDIT_FILE,
                "k2",
                format!(
                    "{} demoted to any-file versions={versions} changes={changes} kept_both={kept_both} connections={}",
                    key_label(key),
                    connections.len()
                ),
            ),
            AuditEvent::DocDeleted { key, connections } => {
                audit(AUDIT_FILE, "k2", format!("{} removed connections={}", key_label(key), connections.len()));
                // Previews, hook 2: a deleted doc's go with it.
                previews_purged(key, "doc_deleted");
            }
            AuditEvent::Joined { key, pid, conn, .. } => {
                log_debug!("[docs] {pid} joined {} ({conn})", key_label(key))
            }
            AuditEvent::CompactFailed { key, error } => {
                log_debug!("[docs] WARN: compaction failed for {}: {error}", key_label(key))
            }
            AuditEvent::Recovered { key, error } => {
                log_debug!("[docs] WARN: store write failed for {}; session reloaded: {error}", key_label(key))
            }
            // Kit v0.23.0, grouped commits: a commit failed at the disk and
            // the store reopened at what was on disk (each live doc then
            // raises `RolledBack`; a tier-0 doc is closed and reloads at its
            // next open). Calls in between were refused `MPC-E526`.
            AuditEvent::StoreRolledBack { error } => {
                STORE_ROLLED_BACK_AT.store(now_ms().max(1), Ordering::SeqCst);
                log_debug!("[docs] WARN: the docs store rolled back to what was on disk: {error}");
                audit(AUDIT_ROLLED_BACK, "k2", format!("store error={error}"));
            }
            // One live doc reloaded at what was on disk; its connections
            // leave with `LeaveReason::RolledBack` right after, and each
            // socket tells its person ([`ROLLED_BACK_NOTE`]) and joins again.
            AuditEvent::RolledBack { key, lost_from, durable_seq } => {
                log_debug!("[docs] WARN: {} rolled back to version {durable_seq} after a disk failure", key_label(key));
                audit(AUDIT_ROLLED_BACK, "k2", rolled_back_outcome(key, *lost_from, *durable_seq));
            }
            // Kit v0.10.0.3: the first sync after a reopen found the stored
            // disk replica (the merge base for the next outside save) stale
            // and reloaded it from the doc. Should never fire: a kit bug to
            // report. Byte lengths only, never content.
            AuditEvent::DiskReplicaRepaired { key, doc_len, replica_len } => {
                log_disk_replica_repaired(key, *doc_len, *replica_len)
            }
            // The write-back's sampled check (every
            // `Config::writeback_check_every` write-backs) found the disk
            // replica different from the live doc; repaired on the spot, the
            // file was right either way. Should never fire: a kit bug to
            // report (K2 Cores, 11-01). Metadata only.
            AuditEvent::DiskReplicaMismatch { key, version } => log_disk_replica_mismatch(key, *version),
            // Kit v0.29.0: a row of the doc that didn't decode was made
            // again (`what`: `sync` from its file, which holds exactly what
            // the doc holds; `revert counts` and `provenance` from its other
            // rows), so the doc opens and works. Once per load.
            AuditEvent::Rebuilt { key, what, .. } => {
                let outcome = rebuilt_outcome(key, what);
                log_debug!("[docs] {outcome}");
                audit(AUDIT_REBUILT, CLI_NAME, outcome);
            }
            // Kit v0.20.0: a doc holds 80% or more of its writers' room
            // (of K2's cap, [`super::WRITERS_MAX`]). Every writer stays in a
            // doc for good; said once per load. Counts only.
            AuditEvent::WritersNearCap { key, count, max } => log_writers_near_cap(key, *count, *max),
            // Kit v0.28.2: a person joined without a device key and typed on
            // a new writer, with 8 or more here already: each visit leaves
            // one, until the doc is full. Should never fire: a join of ours
            // that `person_writer` doesn't make. Once per load.
            AuditEvent::WriterPerVisit { key, pid, writers, why, .. } => log_writer_per_visit(key, pid, *writers, why),
            // Kit v0.21.0: the version an app opened (`note_opened`, which
            // K2 calls when it opens a doc's file in another app,
            // [`super::opened`]) was pinned, or the pin went (`cleared`, its
            // version gone at use, `replaced` by a later note). Metadata only.
            AuditEvent::OpenedNoted { key, version, .. } => audit(AUDIT_FILE, "k2", opened_noted_outcome(key, *version)),
            AuditEvent::OpenedDropped { key, version, why, .. } => {
                audit(AUDIT_FILE, "k2", opened_dropped_outcome(key, *version, why))
            }
            // `AuditEvent` is `#[non_exhaustive]` (the kit adds events in
            // patch releases), so a catch-all is required; it logs the event
            // rather than dropping it.
            other => log_debug!("[docs] event {other:?}"),
        }
    }
}

/// The warn line for [`AuditEvent::DiskReplicaRepaired`]. Stable prefix
/// `[docs] WARN: disk replica repaired` (grep for it). `key` is the doc's
/// `<project id>:<workspace-relative path>` ([`key_label`]), never an
/// absolute path; the lengths are bytes; never content.
pub fn disk_replica_repaired_line(key: &DocKey, doc_len: u64, replica_len: u64) -> String {
    format!(
        "[docs] WARN: disk replica repaired key={} doc_len={doc_len} replica_len={replica_len} (kit bug: report it to K2 Cores)",
        key_label(key)
    )
}

/// The warn line for [`AuditEvent::DiskReplicaMismatch`]. Stable prefix
/// `[docs] WARN: disk replica mismatch` (grep for it). `key` as in
/// [`disk_replica_repaired_line`]; `version` is the doc version checked.
pub fn disk_replica_mismatch_line(key: &DocKey, version: u64) -> String {
    format!(
        "[docs] WARN: disk replica mismatch key={} version={version} (kit bug: report it to K2 Cores)",
        key_label(key)
    )
}

/// The warn line for [`AuditEvent::WritersNearCap`]. Stable prefix
/// `[docs] WARN: writers near cap` (grep for it). `key` as in
/// [`disk_replica_repaired_line`]; `writers` is how many writers the doc
/// holds, `max` the cap it is near (K2's, [`super::WRITERS_MAX`]); never
/// content.
pub fn writers_near_cap_line(key: &DocKey, count: u64, max: u64) -> String {
    format!(
        "[docs] WARN: writers near cap key={} writers={count} max={max} (each writer stays in the doc for good)",
        key_label(key)
    )
}

/// The warn line for [`AuditEvent::WriterPerVisit`]. Stable prefix
/// `[docs] WARN: a writer per visit` (grep for it). `key` as in
/// [`disk_replica_repaired_line`], `pid` the person's id, `writers` how many
/// that person owns in the doc, `why` the kit's own fixed words; never
/// content.
pub fn writer_per_visit_line(key: &DocKey, pid: &str, writers: u64, why: &str) -> String {
    format!("[docs] WARN: a writer per visit key={} pid={pid} writers={writers} (a bug here: {why})", key_label(key))
}

/// The Access Audit outcome of [`AuditEvent::OpenedNoted`]: the doc and the
/// version an app opened (a live doc's change, a blob doc's version id).
pub fn opened_noted_outcome(key: &DocKey, version: u64) -> String {
    format!("{} opened_in_app version={version}", key_label(key))
}

/// The Access Audit outcome of [`AuditEvent::OpenedDropped`]: the doc, the
/// pinned version and why the pin went (`cleared`, `not_held`, `replaced`).
pub fn opened_dropped_outcome(key: &DocKey, version: u64, why: &str) -> String {
    format!("{} opened_in_app_dropped version={version} why={why}", key_label(key))
}

#[cfg(test)]
thread_local! {
    /// Tests: the disk-replica-repaired and -mismatch lines (and the
    /// writers-near-cap and writer-per-visit lines) logged on this thread.
    static REPAIRED_LINES: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn log_disk_replica_repaired(key: &DocKey, doc_len: u64, replica_len: u64) {
    let line = disk_replica_repaired_line(key, doc_len, replica_len);
    log_debug!("{line}");
    #[cfg(test)]
    REPAIRED_LINES.with(|v| v.borrow_mut().push(line));
}

fn log_disk_replica_mismatch(key: &DocKey, version: u64) {
    let line = disk_replica_mismatch_line(key, version);
    log_debug!("{line}");
    #[cfg(test)]
    REPAIRED_LINES.with(|v| v.borrow_mut().push(line));
}

fn log_writers_near_cap(key: &DocKey, count: u64, max: u64) {
    let line = writers_near_cap_line(key, count, max);
    log_debug!("{line}");
    #[cfg(test)]
    REPAIRED_LINES.with(|v| v.borrow_mut().push(line));
}

fn log_writer_per_visit(key: &DocKey, pid: &str, writers: u64, why: &str) {
    let line = writer_per_visit_line(key, pid, writers, why);
    log_debug!("{line}");
    #[cfg(test)]
    REPAIRED_LINES.with(|v| v.borrow_mut().push(line));
}

/// The folders with a workspace's own folder in them between `file` and the
/// edge of the workspace it really is in, nearest first. Only named: nothing
/// is made. `None` when that workspace can't be told.
///
/// Conflict copies go to the first one's ([`conflict_dir_for`]). An erasure
/// looks in all of them: copies may have been made when another was nearest.
pub(super) fn conflict_roots(file: &std::path::Path) -> Option<Vec<std::path::PathBuf>> {
    let folder = dunce::canonicalize(file.parent()?).ok()?;
    // Not one above the workspace the file is in: that is somebody else's.
    let (_, ws) = super::target::workspace_holding(&folder).ok()?;
    Some(folder.ancestors().take_while(|d| d.starts_with(&ws)).filter(|d| k2_core::workspace_dot_dir(d).is_dir()).map(Into::into).collect())
}

/// Where the conflict folder of `root` really is. `Ok(None)`: it has none
/// (none is made). An error when a link leads where it may not.
pub(super) fn conflict_folder_of(root: &std::path::Path) -> Result<Option<std::path::PathBuf>, String> {
    let dir = k2_core::workspace_dot_dir(root).join("conflicts");
    match std::fs::symlink_metadata(&dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        _ => real_conflict_folder(root, &dir).map(Some),
    }
}

/// `dir`, the conflict folder of `root`, resolved and checked: in the
/// workspace, or where a person keeps it if the workspace isn't held to its
/// folder.
fn real_conflict_folder(root: &std::path::Path, dir: &std::path::Path) -> Result<std::path::PathBuf, String> {
    let real = dunce::canonicalize(dir).map_err(|e| e.to_string())?;
    k2_core::workspace::own_file::may_follow(&root.to_string_lossy(), &real, true)?;
    Ok(real)
}

/// `<workspace>/.k2/conflicts` for a file: the nearest folder above it that
/// has a workspace's own folder, up to the workspace the file really is in.
/// `None` (beside the file) when there is none, when that workspace can't be
/// told, or when the folder isn't the workspace's own. Creates the folder
/// and its `.gitignore` once.
pub fn conflict_dir_for(file: &std::path::Path) -> Option<std::path::PathBuf> {
    let root = conflict_roots(file)?.into_iter().next()?;
    match conflict_folder(&root) {
        Ok(dir) => Some(dir),
        Err(e) => {
            log_debug!("[docs] WARN: {}: its conflict copies go beside the file: {e}", root.display());
            None
        }
    }
}

/// The conflict folder of `root`, made if it isn't there, where it really is:
/// in the workspace, or where a person keeps it if the workspace isn't held
/// to its folder. An error when a link leads anywhere else.
fn conflict_folder(root: &std::path::Path) -> Result<std::path::PathBuf, String> {
    use k2_core::workspace::own_file;
    let project = root.to_string_lossy();
    let dir = k2_core::workspace_dot_dir(root).join("conflicts");
    own_file::make_dir(&project, &dir)?;
    // The kit goes by the name it is given: the resolved one, checked.
    let real = real_conflict_folder(root, &dir)?;
    // Only where nothing has the name; without it the copies are still kept.
    let ignore = own_file::place(&project, &dir.join(".gitignore"))
        .and_then(|(top, rel)| k2_core::confined_fs::write_new_file(&top, &rel, b"*\n").map_err(|e| e.to_string()));
    if let Err(e) = ignore {
        log_debug!("[docs] WARN: no .gitignore in {}: {e}", real.display());
    }
    Ok(real)
}

/// Milliseconds since the epoch (the kit's clock and the share stamps).
/// A doc's previews go (a purge, a deleted doc): files and counts off the
/// session lock (the kit calls the host with it held).
fn previews_purged(key: &DocKey, reason: &'static str) {
    let key = key.clone();
    let spawned = std::thread::Builder::new().name("k2-docs-preview-purge".into()).spawn(move || {
        super::preview::service::doc_purged(&key, reason);
    });
    if let Err(e) = spawned {
        log_debug!("[docs] WARN: previews of a purged doc not dropped (no thread: {e}); the cache cap will");
    }
}

pub fn now_ms() -> u64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    now.saturating_add(CLOCK_AHEAD_MS.load(Ordering::Relaxed))
}

/// How far a test moved the docs' clock ahead; always 0 otherwise.
static CLOCK_AHEAD_MS: AtomicU64 = AtomicU64::new(0);

/// For tests alone (as [`super::live::set_core_gate`]): move the clock every
/// doc runs on ahead by `ms`, so a closed tab's hour is over without waiting
/// for it. No route, setting or environment variable reaches it.
#[doc(hidden)]
pub fn move_clock_ahead_for_tests(ms: u64) {
    CLOCK_AHEAD_MS.fetch_add(ms, Ordering::Relaxed);
}

/// `<space>:<path>`: metadata only.
pub fn key_label(key: &DocKey) -> String {
    format!("{}:{}", key.space, key.path)
}

/// One Access Audit line (metadata only, never doc content).
pub fn audit(event: &str, pid: &str, outcome: String) {
    k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(event, pid, outcome, "-", "-", "cli"));
}

/// A purge's Access Audit outcome: the doc, what was targeted and what
/// changed, as numbers. A purged text appears only as its byte length; an
/// erased participant only as its pseudonym. Never content, never a hash.
pub fn purged_outcome(key: &DocKey, scope: &PurgedScope, c: &PurgeCounts) -> String {
    let scope = match scope {
        PurgedScope::History => "history".to_string(),
        PurgedScope::Changes { from, to } => format!("changes:{from}-{to}"),
        PurgedScope::Versions { from, to } => format!("versions:{from}-{to}"),
        PurgedScope::Text { bytes } => format!("text:{bytes}B"),
        PurgedScope::Participant { pseudonym } => format!("participant:{pseudonym}"),
        PurgedScope::BlobVersions { version: Some(v) } => format!("blob_version:{v}"),
        PurgedScope::BlobVersions { version: None } => "blob_versions:all_but_current".to_string(),
        _ => "other".to_string(),
    };
    format!(
        "{} scope={scope} log_entries={} versions={} revert_hunks={} bytes={} attributions={} undo_batches={} read_bases={} blob_versions={} blobs_removed={} conflict_copies={}",
        key_label(key),
        c.log_entries,
        c.versions,
        c.revert_hunks,
        c.bytes,
        c.attributions,
        c.undo_batches,
        c.read_bases,
        c.blob_versions,
        c.blobs_removed,
        c.conflict_copies,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 0.46.20: a Member edits no file under a workspace's agent folder
    /// (any of the folder's names); it still reads it, and edits elsewhere.
    /// The owner's and an Admin's rights are unchanged.
    #[test]
    fn a_member_never_edits_the_agent_folder() {
        for rel in [".k2/agent/ROLE.md", ".K2/agent/ROLE.md", ".k5/agent/skills/x.md", "./.k2/agent/ROLE.md", ".k2/agent"] {
            let r = cap_agent_folder(DocRights::FULL, rel);
            assert!(r.read && !r.edit, "{rel}: {r:?}");
            assert_eq!(cap_agent_folder(DocRights::OWNER, rel), DocRights::OWNER, "{rel}");
        }
        for rel in ["notes/a.md", ".k2/wiki/a.md", ".k2/agents/x.md", "agent/ROLE.md"] {
            assert_eq!(cap_agent_folder(DocRights::FULL, rel), DocRights::FULL, "{rel}");
        }
    }

    #[test]
    fn pids_round_trip_and_reject_junk() {
        for p in [Principal::Person("owner".into()), Principal::Agent("abc-123".into())] {
            assert_eq!(Principal::parse(&p.pid()), Some(p));
        }
        for junk in ["", "person:", "agent:", "kit:import", "owner", "user:bob"] {
            assert_eq!(Principal::parse(junk), None, "{junk:?}");
        }
    }

    /// Kit v0.19.0's `Host::document_at`: the conflict copy of a keyed doc
    /// that an outside save replaced, written where this host says
    /// (`.k2/conflicts/`, named by this host), is a doc K2 serves, so the
    /// `outside_save` frame's `copy.doc` names it and Open the copy opens it
    /// as a doc. What K2 wouldn't open is `None`, never a guess.
    #[test]
    fn a_conflict_copy_is_named_as_the_doc_k2_serves_there() {
        let ws = std::env::temp_dir().join(format!("k2-docs-document-at-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(ws.join(".k2")).expect("workspace");
        let ws = dunce::canonicalize(&ws).expect("canonical workspace");
        struct Gone(std::path::PathBuf);
        impl Drop for Gone {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _gone = Gone(ws.clone());
        let id = uuid::Uuid::new_v4().to_string();
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.execute(
                "INSERT INTO projects (id, name, path) VALUES (?1, ?2, ?3)",
                rusqlite::params![id, "document-at-ws", ws.to_string_lossy()],
            )
            .expect("register the workspace");
        }
        let host = K2Host::default();
        let doc = ws.join("talk.pptx");
        std::fs::write(&doc, b"PK deck").expect("deck");
        // Where and how the kit writes the copy: this host's folder and name.
        let dir = host.conflict_dir(&doc).expect("the workspace's conflict folder");
        assert_eq!(dir, ws.join(".k2/conflicts"));
        let name = host.conflict_copy_name("talk.pptx", 1_700_000_000_000, "agent:x").unwrap_or_else(|| "talk (copy).pptx".into());
        let copy = dir.join(&name);
        std::fs::write(&copy, b"PK the replaced version").expect("copy");
        assert_eq!(
            host.document_at(&copy),
            Some(DocKey { space: id.clone(), path: format!(".k2/conflicts/{name}") }),
            "the copy is a doc K2 serves, keyed as every route keys it"
        );
        assert_eq!(super::super::target::doc_key_at(&doc), Some(DocKey { space: id.clone(), path: "talk.pptx".into() }));
        // K2's own configuration, the vault, a missing file and a file in no
        // workspace aren't docs here.
        let settings = ws.join(".k2/settings.json");
        std::fs::write(&settings, b"{}").expect("settings");
        assert_eq!(host.document_at(&settings), None, "K2's configuration");
        std::fs::create_dir_all(ws.join(".k2/vault")).expect("vault");
        let vaulted = ws.join(".k2/vault/key.txt");
        std::fs::write(&vaulted, b"x").expect("vault file");
        assert_eq!(host.document_at(&vaulted), None, "the vault");
        assert_eq!(host.document_at(&dir.join("never written.pptx")), None, "a missing file");
        let elsewhere = std::env::temp_dir().join(format!("k2-docs-document-at-out-{}.pptx", uuid::Uuid::new_v4()));
        std::fs::write(&elsewhere, b"PK").expect("outside");
        assert_eq!(host.document_at(&elsewhere), None, "a file in no workspace");
        let _ = std::fs::remove_file(&elsewhere);
    }

    /// The read-only bar's "Ask <name>": the box owner, who sets people's
    /// roles and shares docs, as an actor record with a name.
    #[test]
    fn the_person_to_ask_for_access_is_the_box_owner() {
        crate::test_support::with_temp_home(|| {
            assert_eq!(access_owner_pid(), "person:owner");
            let v = access_owner_json();
            assert_eq!((&v["id"], &v["kind"]), (&serde_json::json!("person:owner"), &serde_json::json!("person")), "{v}");
            assert!(v["name"].as_str().is_some_and(|n| !n.is_empty()), "a name to show: {v}");
            assert!(v["colour"].is_string(), "{v}");
        });
    }

    /// A Voice & Chat only login (below Member) has no rights on any doc,
    /// and loses them live when a Member is moved to it; Member and Admin
    /// logins keep theirs. It is still a person on this box (names, acting
    /// for it).
    #[test]
    fn a_voice_chat_only_login_has_no_doc_rights() {
        use k2_core::connect_users::{self, NewLogin, Role};
        crate::test_support::with_temp_home(|| {
            let vc = NewLogin { role: Some(Role::VoiceChat), ..NewLogin::default() };
            connect_users::add_user_with_role("vera", "password1", None, None, &vc).expect("add vera");
            connect_users::add_user("mo", "password1").expect("add mo");
            connect_users::add_user("anna", "password1").expect("add anna");
            connect_users::set_role("anna", Role::Admin).expect("admin");
            assert_eq!(connect_users::role_for_user("vera"), Some(Role::VoiceChat));

            assert_eq!(person_rights("vera"), DocRights::NONE);
            assert_eq!(person_rights("mo"), DocRights::FULL);
            assert_eq!(person_rights("anna"), DocRights::OWNER);
            assert_eq!(person_rights("nobody"), DocRights::NONE);
            assert!(person_exists("vera"), "still a person on this box");

            for path in ["a.md", "notes/b.md", ".k2/agent/ROLE.md", "c.png"] {
                let key = DocKey { space: "ws-a".into(), path: path.into() };
                let r = rights_for("person:vera", &key, None);
                assert!(!r.read && !r.edit && !r.history && !r.owner && !r.may_comment(), "{path}: {r:?}");
                assert!(rights_for("person:mo", &key, None).read, "{path}: a Member reads");
                assert!(rights_for("person:anna", &key, None).owner, "{path}: an Admin holds the owner's acts");
            }

            // Live both ways (the role change keeps the session, §7).
            connect_users::set_role("mo", Role::VoiceChat).expect("down");
            assert_eq!(person_rights("mo"), DocRights::NONE);
            connect_users::set_role("mo", Role::Member).expect("up");
            assert_eq!(person_rights("mo"), DocRights::FULL);
        });
    }

    #[test]
    fn unknown_pids_get_nothing() {
        let key = DocKey { space: "ws".into(), path: "a.md".into() };
        assert_eq!(rights_for("user:bob", &key, None), DocRights::NONE);
        assert_eq!(rights_for("kit:import", &key, None), DocRights::NONE);
    }

    #[test]
    fn the_owner_has_every_right_and_an_agent_has_its_own_workspace() {
        let key = DocKey { space: "ws-a".into(), path: "a.md".into() };
        assert_eq!(rights_for("person:owner", &key, None), DocRights::OWNER);
        assert_eq!(rights_for("agent:ws-a", &key, None), DocRights::FULL);
    }

    #[test]
    fn only_the_box_owner_holds_the_doc_owners_acts_never_an_agent() {
        let key = DocKey { space: "ws-a".into(), path: "a.png".into() };
        assert!(rights_for("person:owner", &key, None).owner);
        assert!(!rights_for("agent:ws-a", &key, None).owner, "an agent in its own workspace is not the doc owner");
        assert!(DocRights::OWNER.kit().owner, "owner reaches the kit");
        assert!(!DocRights::FULL.kit().owner, "owner is never implied");
    }

    #[test]
    fn kit_rights_follow_read_edit_and_history() {
        assert_eq!(DocRights::FULL.kit(), Rights::full());
        let r = |read, edit, history, owner| DocRights { read, edit, history, owner, comment: false };
        assert_eq!(r(true, false, true, false).kit(), Rights::read_only().with_history(true));
        assert_eq!(r(true, true, false, false).kit(), Rights::editor());
        assert_eq!(r(false, true, true, true).kit(), Rights::none());
    }

    #[test]
    fn a_purge_is_audited_as_numbers_never_content() {
        let key = DocKey { space: "ws".into(), path: "notes/a.md".into() };
        let mut c = PurgeCounts::default();
        c.bytes = 42;
        c.blob_versions = 2;
        let line = purged_outcome(&key, &PurgedScope::Text { bytes: 42 }, &c);
        assert_eq!(
            line,
            "ws:notes/a.md scope=text:42B log_entries=0 versions=0 revert_hunks=0 bytes=42 attributions=0 undo_batches=0 read_bases=0 blob_versions=2 blobs_removed=0 conflict_copies=0"
        );
        let blob = purged_outcome(&key, &PurgedScope::BlobVersions { version: None }, &c);
        assert!(blob.contains("scope=blob_versions:all_but_current"), "{blob}");
    }

    #[test]
    fn a_disk_replica_repair_is_logged_as_a_warn_line_with_lengths_only() {
        REPAIRED_LINES.with(|v| v.borrow_mut().clear());
        let key = DocKey { space: "proj-123".into(), path: "notes/a.md".into() };
        let ev = AuditEvent::DiskReplicaRepaired { key, doc_len: 120, replica_len: 87 };
        K2Host::default().on_event(&ev);
        let got = REPAIRED_LINES.with(|v| v.borrow().clone());
        assert_eq!(
            got,
            vec![
                "[docs] WARN: disk replica repaired key=proj-123:notes/a.md doc_len=120 replica_len=87 (kit bug: report it to K2 Cores)"
                    .to_string()
            ],
            "the event must reach its own arm (not the catch-all) and log exactly one line"
        );
    }

    #[test]
    fn a_disk_replica_mismatch_is_logged_as_a_warn_line_with_metadata_only() {
        REPAIRED_LINES.with(|v| v.borrow_mut().clear());
        let key = DocKey { space: "proj-123".into(), path: "notes/a.md".into() };
        let ev = AuditEvent::DiskReplicaMismatch { key, version: 42 };
        K2Host::default().on_event(&ev);
        let got = REPAIRED_LINES.with(|v| v.borrow().clone());
        assert_eq!(
            got,
            vec![
                "[docs] WARN: disk replica mismatch key=proj-123:notes/a.md version=42 (kit bug: report it to K2 Cores)"
                    .to_string()
            ],
            "the event must reach its own arm (not the catch-all) and log exactly one line"
        );
    }

    /// Kit v0.29.0's `Rebuilt`: the audit line names the doc and where its
    /// rows came from, never content (the daemon test
    /// `docs_damaged_store_integration` sees the arm fire on a sync row).
    #[test]
    fn a_rebuilt_row_names_the_doc_and_where_it_came_from() {
        let key = DocKey { space: "proj-123".into(), path: "notes/a.md".into() };
        assert_eq!(rebuilt_outcome(&key, "sync"), "proj-123:notes/a.md rebuilt from its file what=sync");
        assert_eq!(rebuilt_outcome(&key, "provenance"), "proj-123:notes/a.md rebuilt from its other rows what=provenance");
    }

    /// Kit v0.23.0, grouped saves: a store's rollback and each doc's are
    /// audited (the error, the doc's versions; never content), and each
    /// connection the kit drops with `LeaveReason::RolledBack` is told once
    /// (its socket's `closed {reason: rolled_back}`); a plain leave isn't.
    #[test]
    fn a_rollback_is_audited_and_each_dropped_connection_is_told_once() {
        use k2_mpc_base::session::{Config, Participant, ParticipantKind, SessionManager, Stay, TextFilePack};
        struct Editors;
        impl Host for Editors {
            fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
                Rights::editor()
            }
            fn now_ms(&self) -> u64 {
                1_700_000_000_000
            }
            fn on_event(&self, _: &AuditEvent) {}
        }
        crate::test_support::with_temp_home(|| {
            let dir = std::env::temp_dir().join(format!("k2-docs-rollback-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&dir).expect("dir");
            let store = std::sync::Arc::new(DocStore::open(dir.join("docs.redb")).expect("store"));
            let mgr = SessionManager::new(store, std::sync::Arc::new(Editors), Config::default());
            let key = DocKey { space: "proj-123".into(), path: "notes/a.md".into() };
            let s = mgr.open(std::sync::Arc::new(TextFilePack::new("markdown", 4 << 20)), &key, Some(b"one\n")).expect("open");
            let ada = s.join(Participant::new("person:ada", "Ada", "#7c3aed", ParticipantKind::Person, "tab"), Stay::Held).expect("ada").conn;
            let bob = s.join(Participant::new("person:bob", "Bob", "#16a34a", ParticipantKind::Person, "tab"), Stay::Held).expect("bob").conn;

            let h = K2Host::default();
            h.on_event(&AuditEvent::StoreRolledBack { error: "a commit failed at the disk".into() });
            assert!(store_rolled_back_at().is_some(), "the store's rollback is noted");
            h.on_event(&AuditEvent::RolledBack { key: key.clone(), lost_from: 8, durable_seq: 7 });
            let lines: Vec<String> = k2_core::auth_audit::tail(1000)
                .expect("audit tail")
                .into_iter()
                .filter(|e| e["event"] == AUDIT_ROLLED_BACK)
                .map(|e| e["outcome"].as_str().expect("outcome").to_string())
                .collect();
            assert_eq!(
                lines,
                ["store error=a commit failed at the disk", "proj-123:notes/a.md rolled_back lost_from=8 kept=7"],
                "one line each, in order"
            );

            h.on_event(&AuditEvent::Left { key: key.clone(), pid: "person:ada".into(), conn: ada, reason: LeaveReason::RolledBack });
            h.on_event(&AuditEvent::Left { key: key.clone(), pid: "person:bob".into(), conn: bob, reason: LeaveReason::Left });
            assert!(take_rolled_back_conn(&key, ada), "Ada's socket says it was rolled back");
            assert!(!take_rolled_back_conn(&key, ada), "once");
            assert!(!take_rolled_back_conn(&key, bob), "a plain leave is no rollback");
            let other = DocKey { space: "proj-123".into(), path: "notes/b.md".into() };
            h.on_event(&AuditEvent::Left { key: key.clone(), pid: "person:bob".into(), conn: bob, reason: LeaveReason::RolledBack });
            assert!(!take_rolled_back_conn(&other, bob), "per doc");
            assert!(take_rolled_back_conn(&key, bob));
            let _ = std::fs::remove_dir_all(&dir);
        });
    }

    /// Kit v0.23.0: the note a person reads after a rollback is plain words:
    /// what happened, how much, and what to do.
    #[test]
    fn the_rollback_note_says_what_happened_and_what_to_do() {
        assert!(ROLLED_BACK_NOTE.starts_with("Saving to disk failed"), "{ROLLED_BACK_NOTE}");
        assert!(ROLLED_BACK_NOTE.contains("last fraction of a second of edits was rolled back"), "{ROLLED_BACK_NOTE}");
        assert!(ROLLED_BACK_NOTE.contains("make it again"), "{ROLLED_BACK_NOTE}");
        for jargon in ["commit", "store", "MPC-", "durable", "grouped"] {
            assert!(!ROLLED_BACK_NOTE.contains(jargon), "no {jargon:?} in a person's note: {ROLLED_BACK_NOTE}");
        }
    }

    /// Kit v0.20.0's `AuditEvent::WritersNearCap`: its own warn line,
    /// counts and the doc's key only.
    #[test]
    fn writers_near_the_cap_are_logged_as_a_warn_line_with_counts_only() {
        REPAIRED_LINES.with(|v| v.borrow_mut().clear());
        let key = DocKey { space: "proj-123".into(), path: "notes/a.md".into() };
        let ev = AuditEvent::WritersNearCap { key, count: 6_554, max: 8_192 };
        K2Host::default().on_event(&ev);
        let got = REPAIRED_LINES.with(|v| v.borrow().clone());
        assert_eq!(
            got,
            vec![
                "[docs] WARN: writers near cap key=proj-123:notes/a.md writers=6554 max=8192 (each writer stays in the doc for good)"
                    .to_string()
            ],
            "the event must reach its own arm (not the catch-all) and log exactly one line"
        );
    }

    /// Kit v0.28.2's `AuditEvent::WriterPerVisit`, from the kit itself: a
    /// person who joins without K2's device key and types, visit after
    /// visit, is told of once, with the doc's key, the person's id and the
    /// count. With the key the same visits say nothing.
    #[test]
    fn a_writer_per_visit_is_logged_once_and_never_with_the_key() {
        use k2_mpc_base::session::{Config, JoinOptions, Participant, ParticipantKind, SessionManager, Stay, TextFilePack};
        /// K2's own event handler, with everybody an editor.
        #[derive(Debug, Default)]
        struct Editors(K2Host);
        impl Host for Editors {
            fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
                Rights::editor()
            }
            fn now_ms(&self) -> u64 {
                1_700_000_000_000
            }
            fn on_event(&self, ev: &AuditEvent) {
                self.0.on_event(ev)
            }
        }
        crate::test_support::with_temp_home(|| {
            let dir = std::env::temp_dir().join(format!("k2-docs-per-visit-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&dir).expect("dir");
            let store = std::sync::Arc::new(DocStore::open(dir.join("docs.redb")).expect("store"));
            let mut config = Config::default();
            // Every visit falls on the same moment here: no edit rate.
            config.edit_burst = 1_000;
            let mgr = SessionManager::new(store, std::sync::Arc::new(Editors::default()), config);
            let visits = |path: &str, opts: &JoinOptions| {
                REPAIRED_LINES.with(|v| v.borrow_mut().clear());
                let key = DocKey { space: "proj-123".into(), path: path.into() };
                let s = mgr.open(std::sync::Arc::new(TextFilePack::new("markdown", 4 << 20)), &key, Some(b"one\n")).expect("open");
                for n in 0..20 {
                    let pat = Participant::new("person:pat", "Pat", "#7c3aed", ParticipantKind::Person, "tab");
                    let conn = s.join_with(pat, Stay::Held, opts).expect("join").conn;
                    s.replace_text(conn, "source", &format!("visit {n}\n")).expect("types");
                    s.leave(conn).expect("leave");
                }
                REPAIRED_LINES.with(|v| v.borrow().clone())
            };
            let got = visits("notes/a.md", &JoinOptions::new());
            assert_eq!(got.len(), 1, "once per load: {got:?}");
            assert!(
                got[0].starts_with("[docs] WARN: a writer per visit key=proj-123:notes/a.md pid=person:pat writers=8 (a bug here: "),
                "{}",
                got[0]
            );
            assert!(!got[0].contains("visit 7"), "never content: {}", got[0]);
            assert_eq!(visits("notes/b.md", &crate::docs::person_writer::tab()), Vec::<String>::new(), "with the key: nothing");
            drop(mgr);
            let _ = std::fs::remove_dir_all(&dir);
        });
    }

    /// A registered workspace `ws`, with its folder fence on or off, and an
    /// empty folder `away` beside it.
    #[cfg(unix)]
    fn beside(mode: &str) -> (crate::test_support::Scratch, std::path::PathBuf, std::path::PathBuf) {
        let top = crate::test_support::Scratch::new();
        let real = dunce::canonicalize(top.path()).expect("the folder");
        let (ws, away) = (real.join("ws"), real.join("away"));
        for d in [&ws, &away] {
            std::fs::create_dir_all(d).expect("folders");
        }
        std::fs::write(ws.join("talk.pptx"), b"PK").expect("a file");
        let db = k2_core::db::shared();
        let conn = db.lock();
        let id = uuid::Uuid::new_v4().to_string();
        conn.execute("INSERT INTO projects (id, name, path, isolation_mode) VALUES (?1, ?1, ?2, ?3)", rusqlite::params![id, ws.to_string_lossy(), mode]).expect("registered");
        (top, ws, away)
    }

    #[cfg(unix)]
    fn names(dir: &std::path::Path) -> Vec<String> {
        let mut all: Vec<String> = std::fs::read_dir(dir).expect("list").map(|e| e.expect("an entry").file_name().to_string_lossy().into_owned()).collect();
        all.sort();
        all
    }

    /// The conflict folder and its `.gitignore` are made in the workspace.
    /// Where a link leads out of a workspace that is held to its folder,
    /// nothing is made there and the copy goes beside the file.
    #[cfg(unix)]
    #[test]
    fn a_conflict_folder_is_made_in_the_workspace_only() {
        use std::os::unix::fs::symlink;
        let _home = crate::test_support::TempHome::new();
        let _db = k2_core::db::scoped_for_test();
        let ignore = |dir: &std::path::Path| std::fs::read_to_string(dir.join(".gitignore")).expect("a .gitignore");

        let (_top, ws, _) = beside("fence");
        std::fs::create_dir(ws.join(".k2")).expect("the workspace's own folder");
        let dir = conflict_dir_for(&ws.join("talk.pptx")).expect("a conflict folder");
        assert_eq!(dir, ws.join(".k2/conflicts"));
        assert_eq!(ignore(&dir), "*\n");
        std::fs::write(dir.join(".gitignore"), "mine").expect("changed by a person");
        assert_eq!(conflict_dir_for(&ws.join("talk.pptx")), Some(dir.clone()));
        assert_eq!(ignore(&dir), "mine", "never written over");

        // The .gitignore is a link to nothing.
        let (_top, ws, away) = beside("fence");
        std::fs::create_dir_all(ws.join(".k2/conflicts")).expect("folders");
        symlink(away.join("new"), ws.join(".k2/conflicts/.gitignore")).expect("a link");
        assert_eq!(conflict_dir_for(&ws.join("talk.pptx")), Some(ws.join(".k2/conflicts")));
        assert_eq!(names(&away), [""; 0], "the link isn't followed");

        // The folder is a link, the one above it is, and one in a folder of the workspace.
        for (made, link) in [(".k2", ".k2/conflicts"), ("", ".k2"), ("sub/.k2", "sub/.k2/conflicts")] {
            let (_top, ws, away) = beside("fence");
            std::fs::create_dir_all(ws.join(made)).expect("folders");
            symlink(&away, ws.join(link)).expect("a link");
            let file = if link.starts_with("sub") { "sub/talk.pptx" } else { "talk.pptx" };
            assert_eq!(conflict_dir_for(&ws.join(file)), None, "{link}");
            assert_eq!(names(&away), [""; 0], "{link}: nothing made there");
        }

        // No such folder in the workspace: one further up isn't its own.
        let (top, ws, _) = beside("fence");
        let above = dunce::canonicalize(top.path()).expect("the folder").join(".k2");
        std::fs::create_dir(&above).expect("a folder above the workspace");
        assert_eq!(conflict_dir_for(&ws.join("talk.pptx")), None);
        assert_eq!(names(&above), [""; 0], "nothing made above the workspace");
    }

    /// The workspace is found by where the file really is: under another name
    /// for its folder, in no workspace, or while the workspaces can't be
    /// read, nothing above it is used.
    #[cfg(unix)]
    #[test]
    fn a_conflict_folder_is_found_by_where_the_file_really_is() {
        let _home = crate::test_support::TempHome::new();
        let _db = k2_core::db::scoped_for_test();
        let (top, ws, away) = beside("off");
        let top = dunce::canonicalize(top.path()).expect("the folder");
        let above = top.join(".k2");
        std::fs::create_dir(&above).expect("a folder above the workspace");
        let named = top.join("named");
        std::os::unix::fs::symlink(&ws, &named).expect("another name");

        assert_eq!(conflict_dir_for(&named.join("talk.pptx")), None, "by another name");
        assert_eq!(conflict_dir_for(&away.join("talk.pptx")), None, "in no workspace");
        assert_eq!(names(&above), [""; 0], "nothing made above the workspace");

        // An older workspace's folder, still under its first name.
        std::fs::create_dir(ws.join(".k2so")).expect("its own folder");
        assert_eq!(conflict_dir_for(&named.join("talk.pptx")), Some(ws.join(".k2so/conflicts")));

        k2_core::db::shared().lock().execute("DROP TABLE projects", []).expect("the workspaces can't be read");
        assert_eq!(conflict_dir_for(&ws.join("talk.pptx")), None, "the workspaces can't be read");
        assert_eq!(names(&above), [""; 0], "nothing made above the workspace");
    }

    /// Somebody who keeps the workspace's own folder on another disk, in a
    /// workspace that isn't held to its folder, gets the copies there.
    #[cfg(unix)]
    #[test]
    fn a_conflict_folder_kept_elsewhere_is_used_where_the_workspace_isnt_held() {
        let _home = crate::test_support::TempHome::new();
        let _db = k2_core::db::scoped_for_test();
        let (_top, ws, away) = beside("off");
        std::os::unix::fs::symlink(&away, ws.join(".k2")).expect("a link");
        let dir = conflict_dir_for(&ws.join("talk.pptx")).expect("a conflict folder");
        assert_eq!(dunce::canonicalize(&dir).expect("there"), away.join("conflicts"));
        assert_eq!(names(&away.join("conflicts")), [".gitignore"]);
    }
}
