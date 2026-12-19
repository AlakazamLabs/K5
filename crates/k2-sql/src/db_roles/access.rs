//! Who may take a role step, and whether it waits for a person.
//!
//! Today there is one answer for a whole workspace: its database switch
//! (`projects.db_agent_access`). [`effective`] is the one place that works
//! it out, so a setting for one database, or 'ask me first', changes this
//! function and nothing that calls it.

use super::StepError;
use crate::host;
use k2_core::brand::PRODUCT_NAME;

pub const SWITCH_OFF: &str = "db_switch_off";

/// What an agent may do with the roles of one database.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Setting {
    Off,
    On,
}

/// Where a [`Setting`] comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Switch,
}

/// The setting of a database (`_database_id`) of the workspace at `path`.
pub fn effective(path: &str, _database_id: &str) -> (Setting, Source) {
    let on = k2_core::workspace::settings::db_agent_access_for_path(path) == "write";
    (if on { Setting::On } else { Setting::Off }, Source::Switch)
}

/// What a step widens or takes away for good: what 'ask me first' waits
/// for. Nothing waits yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Weight {
    /// Plain roles, memberships, time limits, a new password.
    Light,
    /// A login, skipping row security, `set_principal`, an App's role, a
    /// drop.
    Heavy,
}

/// Who asks: an agent by its passport, else a person.
pub fn actor() -> String {
    match host::get().request_principal() {
        Some(p) => format!("agent:{}", p.agent_address),
        None => "person".to_string(),
    }
}

/// An Owner or Admin asks. Nothing here is ever one of K2's own calls, so a
/// request with nobody recorded on it isn't one.
fn person_manages() -> bool {
    host::get().recorded_person_manages() == Some(true)
}

/// May the caller change the roles of this database now? `name`: the
/// database, for the words.
pub fn may_change(path: &str, database_id: &str, name: &str, _weight: Weight) -> Result<(), StepError> {
    let h = host::get();
    if h.request_principal().is_none() {
        return if person_manages() {
            Ok(())
        } else {
            Err(StepError::refused("role_required", format!("Only an Owner or Admin can change the roles of {name}.")))
        };
    }
    match effective(path, database_id) {
        (Setting::On, _) => Ok(()),
        (Setting::Off, Source::Switch) => Err(StepError::refused(
            SWITCH_OFF,
            format!(
                "db_agent_access isn't write for this workspace, so {PRODUCT_NAME} won't change roles or logins in {name}. An Owner or Admin can turn it on: \
                 Settings → Workspaces / Agents → this workspace → Permissions → Database."
            ),
        )),
    }
}

/// May the caller use a login of this database (`db run --role`), or see its
/// roles and their history? Its own agent, or an Owner or Admin; the switch
/// is for changing roles.
pub fn may_use(name: &str) -> Result<(), StepError> {
    let h = host::get();
    if h.request_principal().is_some() || person_manages() {
        return Ok(());
    }
    Err(StepError::refused("role_required", format!("Only an Owner or Admin, or the workspace's own agent, can use the logins of {name} or see its roles.")))
}
