//! Which login a name stands for. A session, a pairing code and a password
//! ticket are a login's by the login's own id, and end with it.

use chrono::{DateTime, Utc};

use super::{ConnectUser, Role, SessionRecord};

/// One login at one epoch: what a code or a ticket is made for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginStamp {
    id: String,
    pub(super) epoch: u64,
}

impl LoginStamp {
    /// What a session made for it keeps.
    pub(super) fn login_id(&self) -> Option<String> {
        Some(self.id.clone()).filter(|id| !id.is_empty())
    }
}

/// What a login's row says that its sessions depend on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LoginNow {
    id: String,
    created_at: DateTime<Utc>,
    pub(super) disabled: bool,
    epoch: u64,
    pub(super) role: Role,
}

impl From<&ConnectUser> for LoginNow {
    fn from(u: &ConnectUser) -> Self {
        Self { id: u.id.clone(), created_at: u.created_at, disabled: u.disabled, epoch: u.token_epoch, role: u.role }
    }
}

impl LoginNow {
    pub(super) fn stamp(&self) -> LoginStamp {
        LoginStamp { id: self.id.clone(), epoch: self.epoch }
    }

    /// Was `rec` made for this login? One that names none is, unless it is
    /// older than the login.
    pub(super) fn owns(&self, rec: &SessionRecord) -> bool {
        match rec.login_id.as_deref() {
            Some(id) if !self.id.is_empty() => id == self.id,
            _ => rec.created_at >= self.created_at,
        }
    }

    /// May `rec` go on?
    pub(super) fn holds(&self, rec: &SessionRecord) -> bool {
        !self.disabled && self.epoch == rec.token_epoch && self.owns(rec)
    }
}

/// The login `username` names now; `None` when there is none, or the logins
/// can't be read.
pub(super) fn login_now(username: &str) -> Option<LoginNow> {
    let name = super::normalize_username(username).ok()?;
    super::load_store().ok()?.users.iter().find(|u| u.username == name).map(LoginNow::from)
}

/// The enabled login `username` names now, for a code or a ticket to be made
/// for and checked against.
pub fn login_stamp(username: &str) -> Option<LoginStamp> {
    login_now(username).filter(|l| !l.disabled).map(|l| l.stamp())
}

#[cfg(test)]
#[path = "connect_users_which_tests.rs"]
mod tests;
