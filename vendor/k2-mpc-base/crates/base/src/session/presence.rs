//! Presence shared by every session kind (text sessions and tier-0 blob sessions): the
//! per-connection core, participant checks, rights refusals, idle expiry and the roster
//! fold (one entry per pid; role, away and hold from its connections).
//!
//! A session's own connection type wraps a [`Presence`] and derefs to it, adding what is
//! kind-specific (a text caret and view; a blob view region).

use std::ops::Deref;

use super::config::Config;
use super::error::{Result, SessionError};
use super::host::{Need, Rights};
use super::participant::{ConnId, Participant, Role, RosterEntry, Stay, RESERVED_PID_PREFIX};

/// One connection's presence, whatever the doc kind.
pub(crate) struct Presence {
    pub p: Participant,
    pub conn: ConnId,
    /// Reusable by `join_shared`.
    pub shared: bool,
    pub rights: Rights,
    pub stay: Stay,
    /// Join order within the session.
    pub joined: u64,
    /// When it joined (host clock; v0.29.1).
    pub joined_ms: u64,
    /// Since when its pid has been here (host clock; v0.29.1): its own join, or the pid's
    /// since when the pid had connections here already (a second tab, a reconnect, a
    /// hand-over), or kept through a rollback (`holds::HoldsLink::rejoin_since`). The
    /// roster's and the holds index's since is the least among the pid's connections.
    pub since_ms: u64,
    /// Its doing line ([`super::Session::set_doing`]) and when it was set (host clock); the pid's
    /// row shows the one set last.
    pub doing: Option<(String, u64)>,
    pub last_active_ms: u64,
    pub last_edit_ms: Option<u64>,
    /// Latest caret move (text) or other sign of editing intent.
    pub last_cursor_ms: Option<u64>,
    pub hidden_since_ms: Option<u64>,
    /// Joined past [`Config::participants_max`]: read-only, no presence detail, counted
    /// in the roster only as `watching`.
    pub watcher: bool,
}

impl Presence {
    pub fn new(
        p: Participant,
        shared: bool,
        rights: Rights,
        stay: Stay,
        joined: u64,
        now: u64,
    ) -> Self {
        Self {
            p,
            conn: ConnId::fresh(),
            shared,
            rights,
            stay,
            joined,
            joined_ms: now,
            since_ms: now,
            doing: None,
            last_active_ms: now,
            last_edit_ms: None,
            last_cursor_ms: None,
            hidden_since_ms: None,
            watcher: false,
        }
    }

    /// `set_visible`: a connection is away once hidden for [`Config::away_after_ms`].
    pub fn set_visible(&mut self, visible: bool, now: u64) {
        if visible {
            self.hidden_since_ms = None;
        } else if self.hidden_since_ms.is_none() {
            self.hidden_since_ms = Some(now);
        }
    }

    /// Without a hold and idle for [`Config::idle_leave_ms`].
    pub fn is_idle(&self, now: u64, c: &Config) -> bool {
        self.stay == Stay::UntilIdle && now.saturating_sub(self.last_active_ms) >= c.idle_leave_ms
    }

    /// Whether `join_shared` with `p` may reuse this connection.
    pub fn shares_with(&self, p: &Participant) -> bool {
        self.shared
            && self.p.pid == p.pid
            && self.p.via == p.via
            && self.p.on_behalf_of == p.on_behalf_of
            && self.p.part_of == p.part_of
    }
}

/// A host-stamped participant the kit accepts: a non-empty, non-reserved pid, and a valid
/// `on_behalf_of` and `part_of`.
pub(crate) fn check_participant(p: &Participant) -> Result<()> {
    if p.pid.is_empty() || p.pid.starts_with(RESERVED_PID_PREFIX) {
        return Err(SessionError::BadParticipant(format!(
            "pid {:?} is empty or reserved ({RESERVED_PID_PREFIX}*)",
            p.pid
        )));
    }
    for (field, o) in [("on_behalf_of", &p.on_behalf_of), ("part_of", &p.part_of)] {
        if let Some(o) = o {
            if o.is_empty() || o.starts_with(RESERVED_PID_PREFIX) || *o == p.pid {
                return Err(SessionError::BadParticipant(format!(
                    "{field} {o:?} is empty, reserved, or the participant itself"
                )));
            }
        }
    }
    Ok(())
}

/// The order of a pid's connections, most active first (latest edit or caret move, then latest
/// call, then newest): the roster's, whose first is the one its role and caret come from.
pub(crate) fn activity_order<M: Deref<Target = Presence>>(conns: &mut [&M]) {
    conns.sort_by_key(|m| {
        std::cmp::Reverse((
            m.last_edit_ms.max(m.last_cursor_ms),
            m.last_active_ms,
            m.joined,
        ))
    });
}

/// The roster's role for a pid whose most active connection is `top`: `Editor` when it may edit
/// and edited or moved a caret within [`Config::editor_window_ms`], or `editing` (a lease
/// holder). With it, when that role ends by time alone (`None`: it doesn't, or isn't editor).
/// One rule for the roster and the holds index, so they never disagree.
pub(crate) fn role_of(top: &Presence, now: u64, c: &Config, editing: bool) -> (Role, Option<u64>) {
    let recent = |t: Option<u64>| t.is_some_and(|t| now.saturating_sub(t) < c.editor_window_ms);
    if !top.rights.edit {
        return (Role::Viewer, None);
    }
    if editing {
        return (Role::Editor, None);
    }
    if recent(top.last_edit_ms) || recent(top.last_cursor_ms) {
        let latest = top.last_edit_ms.max(top.last_cursor_ms).unwrap_or(now);
        return (
            Role::Editor,
            Some(latest.saturating_add(c.editor_window_ms)),
        );
    }
    (Role::Viewer, None)
}

/// The doing line a pid's connections show: the one set last.
pub(crate) fn doing_of<M: Deref<Target = Presence>>(conns: &[&M]) -> Option<String> {
    conns
        .iter()
        .filter_map(|m| m.doing.as_ref())
        .max_by_key(|(_, at)| *at)
        .map(|(d, _)| d.clone())
}

/// The right `rights` lacks for a call needing `need`, if any. Every call needs read.
pub(crate) fn refusal(rights: Rights, need: Need) -> Option<Need> {
    if !rights.read {
        Some(Need::Read)
    } else if need == Need::Edit && !rights.edit {
        Some(Need::Edit)
    } else if need == Need::History && !rights.history {
        Some(Need::History)
    } else if need == Need::Owner && !rights.owner {
        Some(Need::Owner)
    } else if need == Need::Comment && !comment_ok(rights) {
        Some(Need::Comment)
    } else {
        None
    }
}

/// [`Rights::may_comment`], with its mutants planted.
fn comment_ok(rights: Rights) -> bool {
    if crate::anchor::planted!(CommentNeedsRead) {
        return true;
    }
    if crate::anchor::planted!(EditWithoutComment) {
        return rights.read && rights.comment;
    }
    rights.may_comment()
}

/// Distinct pids among the connections.
pub(crate) fn participants<M: Deref<Target = Presence>>(members: &[M]) -> usize {
    let mut p: Vec<&str> = members.iter().map(|m| m.p.pid.as_str()).collect();
    p.sort_unstable();
    p.dedup();
    p.len()
}

/// One row of [`fold_roster`]: the pid's connections (most active first), its entry, and
/// when it first joined.
pub(crate) type Folded<'a, M> = (Vec<&'a M>, RosterEntry, u64);

/// The roster fold: one row per pid, its connections most active first (latest edit or
/// caret move, then latest call, then newest), with the kind-independent fields filled.
/// `editing(pid)` forces the editor role for a pid with edit rights (a lease holder). The
/// caller fills the kind's own fields from the connections, then the rows are sorted by
/// [`sort_roster`].
pub(crate) fn fold_roster<'a, M: Deref<Target = Presence>>(
    members: &'a [M],
    now: u64,
    c: &Config,
    editing: impl Fn(&str) -> bool,
) -> Vec<Folded<'a, M>> {
    // members are in join order, so pids come out in order of first join; watchers (past
    // participants_max) have no row
    let mut pids: Vec<&str> = Vec::new();
    for m in members.iter().filter(|m| !m.watcher) {
        if !pids.contains(&m.p.pid.as_str()) {
            pids.push(&m.p.pid);
        }
    }
    pids.into_iter()
        .map(|pid| {
            let mut conns: Vec<&M> = members
                .iter()
                .filter(|m| m.p.pid == pid && !m.watcher)
                .collect();
            activity_order(&mut conns);
            let top = conns[0];
            let (role, _) = role_of(top, now, c, editing(pid));
            let away = conns.iter().all(|m| {
                m.hidden_since_ms
                    .is_some_and(|t| now.saturating_sub(t) >= c.away_after_ms)
            });
            let first_joined = conns.iter().map(|m| m.joined).min().unwrap_or(0);
            let stay = if conns.iter().any(|m| m.stay == Stay::Held) {
                Stay::Held
            } else {
                Stay::UntilIdle
            };
            let entry = RosterEntry {
                participant: top.p.clone(),
                role,
                away,
                cursor: None,
                cell: None,
                view: None,
                last_edit_ms: conns.iter().filter_map(|m| m.last_edit_ms).max(),
                stay,
                connections: conns.len(),
                region: None,
                holds_lease: false,
                claims: Vec::new(),
                last_edit: None,
                devices: Vec::new(),
                selection: None,
                pointer: None,
                viewport: None,
                focus: None,
                range: None,
                cells: None,
                view_address: None,
                time: None,
                since_ms: conns.iter().map(|m| m.since_ms).min().unwrap_or(now),
                last_active_ms: conns.iter().map(|m| m.last_active_ms).max().unwrap_or(now),
                doing: doing_of(&conns),
            };
            (conns, entry, first_joined)
        })
        .collect()
}

/// Editors first, then viewers, then away; by first join within each.
pub(crate) fn sort_roster<X>(rows: Vec<(X, RosterEntry, u64)>) -> Vec<RosterEntry> {
    sort_roster_with(rows).into_iter().map(|r| r.1).collect()
}

/// [`sort_roster`], keeping each row's `X` with it.
pub(crate) fn sort_roster_with<X>(mut rows: Vec<(X, RosterEntry, u64)>) -> Vec<(X, RosterEntry)> {
    rows.sort_by_key(|(_, e, joined)| (e.away, e.role, *joined));
    rows.into_iter().map(|(x, e, _)| (x, e)).collect()
}
