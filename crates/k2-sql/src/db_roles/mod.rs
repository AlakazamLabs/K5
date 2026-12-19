//! The roles of one database: what a workspace's agent may make in the
//! databases it owns, as typed steps (`db role add | set | password | join
//! | leave | drop | list`). An agent sends names and choices, never SQL;
//! every statement is built here ([`sql`]) and run through the superuser
//! path K2 already has, in the database, as one transaction.
//!
//! What holds for every step ([`steps`]):
//!
//! - it is for a database the caller's workspace owns, never one it was
//!   granted, and it waits for nobody by default ([`access`]);
//! - it is written down before it runs ([`record`]), with what changed in
//!   the catalog ([`snapshot`]), and settled after a crash
//!   ([`settle`]);
//! - it makes a password itself and puts it in the workspace's vault
//!   ([`password`]): no answer, log or argument ever holds one;
//! - a role that skips row security can never enter another database of the
//!   cluster, also not because of a later grant ([`sql::reach_guard`]).
//!
//! [`platform`] keeps `k2.platform_roles()`: which roles of a database are
//! K2's own.

pub mod access;
pub mod list;
pub mod names;
pub mod password;
pub mod platform;
pub mod record;
pub mod rights;
pub mod routes;
pub mod settle;
pub mod snapshot;
pub mod sql;
pub mod steps;

#[cfg(test)]
mod edges_real_pg;
#[cfg(test)]
mod own_logins_real_pg;
#[cfg(test)]
mod pg_rules_real_pg;
#[cfg(test)]
mod real_pg;

use serde_json::{json, Value};

/// A step that didn't happen: its code, the words for the agent, and the
/// exit code both CLIs end with (1 failed, 2 wrong usage, 3 refused).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepError {
    pub code: &'static str,
    pub exit: u8,
    pub hint: String,
    /// More fields for the error's JSON.
    pub more: Option<Value>,
}

impl StepError {
    pub fn usage(code: &'static str, hint: impl Into<String>) -> Self {
        Self { code, exit: 2, hint: hint.into(), more: None }
    }
    pub fn refused(code: &'static str, hint: impl Into<String>) -> Self {
        Self { code, exit: 3, hint: hint.into(), more: None }
    }
    pub fn failed(code: &'static str, hint: impl Into<String>) -> Self {
        Self { code, exit: 1, hint: hint.into(), more: None }
    }
    pub fn with(mut self, more: Value) -> Self {
        self.more = Some(more);
        self
    }

    /// 400 usage, 403 the switch is off, 409 refused, 502 failed.
    pub fn status(&self) -> &'static str {
        match (self.code, self.exit) {
            (access::SWITCH_OFF | "role_required", _) => "403 Forbidden",
            (_, 2) => "400 Bad Request",
            (_, 3) | ("db_busy" | "not_ready", _) => "409 Conflict",
            ("not_found" | "role_not_found", _) => "404 Not Found",
            _ => "502 Bad Gateway",
        }
    }

    pub fn json(&self) -> Value {
        let mut e = json!({ "code": self.code, "hint": self.hint, "exit": self.exit });
        if let (Some(Value::Object(m)), Some(o)) = (&self.more, e.as_object_mut()) {
            for (k, v) in m {
                o.insert(k.clone(), v.clone());
            }
        }
        json!({ "ok": false, "error": e })
    }
}

impl From<crate::ops::OpsError> for StepError {
    fn from(e: crate::ops::OpsError) -> Self {
        use crate::ops::OpsError as O;
        let hint = sql::scrub(e.hint());
        match e {
            O::Usage(_) => Self::usage("usage", hint),
            O::NotFound(_) => Self::failed("not_found", hint),
            O::NotReady(_) => Self::failed("not_ready", hint),
            O::Refused("busy", _) => Self::failed("db_busy", hint),
            O::Refused(code, _) => Self::refused(code, hint),
            O::RoleRequired => Self::refused("role_required", hint),
            O::Forbidden(_) => Self::refused("forbidden", hint),
            _ => Self::failed("postgres", hint),
        }
    }
}

/// After `k2 db drop`: the roles the agent made for that database go too, on
/// every cluster K2 knows (a move leaves them on both). Best effort, as for
/// K2's own two: the database is gone already, and a role a kept rollback
/// copy still needs stays. Answers the short names gone and kept.
pub fn drop_with_database(ops: &dyn crate::sysops::SystemOps, row: &crate::ops::DbRow) -> (Vec<String>, Vec<String>) {
    let roles = match record::roles(&row.id) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("[db] drop {}: its roles weren't read: {}", row.name, e.hint);
            return (Vec::new(), Vec::new());
        }
    };
    let names: Vec<String> = roles.iter().map(|r| r.pg_role.clone()).collect();
    let mut kept = std::collections::BTreeSet::new();
    if !names.is_empty() {
        let script: String = roles.iter().map(|r| sql::drop_after_database(&r.pg_role, &sql::mark(&r.id))).collect();
        for cl in crate::cluster::k2_clusters() {
            match crate::ops::su_psql(ops, &cl, "postgres", &["-v", "ON_ERROR_STOP=1", "-tA"], Some(script.as_bytes())) {
                Ok(out) => {
                    let lines: Vec<String> = out.lines().map(str::to_string).collect();
                    kept.extend(sql::tagged(&lines, "k2kept").into_iter().map(|r| r.join("|")));
                }
                Err(e) => {
                    eprintln!("[db] drop {}: its roles on {} weren't dropped: {}", row.name, cl.label(), sql::scrub(e.hint()));
                    kept.extend(names.iter().cloned());
                }
            }
        }
    }
    let secrets = crate::secrets::FileSecretStore::default();
    for r in &roles {
        if let Err(e) = password::turn_off(&row.project_id, row, r) {
            eprintln!("[db] drop {}: {}", row.name, e.hint);
        }
        password::forget_verifier(&secrets, r.verifier_ref.as_deref());
    }
    if let Err(e) = record::database_dropped(&row.id) {
        eprintln!("[db] drop {}: {}", row.name, e.hint);
    }
    let (stay, gone): (Vec<_>, Vec<_>) = roles.into_iter().partition(|r| kept.contains(&r.pg_role));
    (gone.into_iter().map(|r| r.name).collect(), stay.into_iter().map(|r| r.name).collect())
}

/// After a move to another Postgres: its roles were made anew there, and
/// K2 knows its own by their marks.
pub fn marks_after_move(ops: &dyn crate::sysops::SystemOps, db_name: &str) -> Result<(), StepError> {
    let script: String = record::roles_of_name(db_name)?.iter().filter(|r| r.origin == "made").map(|r| sql::mark_again(&r.pg_role, &r.id)).collect();
    if script.is_empty() {
        return Ok(());
    }
    let cl = crate::ops::cluster_of(db_name)?;
    crate::ops::su_psql(ops, &cl, "postgres", &["-v", "ON_ERROR_STOP=1"], Some(script.as_bytes()))?;
    Ok(())
}

/// The logins of a database an agent made: their passwords are its, so a
/// database doesn't change hands while there are any.
pub fn recorded_logins(db_name: &str) -> Result<Vec<String>, StepError> {
    Ok(record::roles_of_name(db_name)?.into_iter().filter(|r| r.login).map(|r| r.name).collect())
}

/// Why `db_name` can't go to another workspace now, if it can't.
pub fn handover_refusal(db_name: &str) -> Result<Option<String>, String> {
    let logins = recorded_logins(db_name).map_err(|e| e.hint)?;
    Ok((!logins.is_empty()).then(|| handover_words(db_name, &logins)))
}

pub fn handover_words(db_name: &str, logins: &[String]) -> String {
    let one = logins.first().map(String::as_str).unwrap_or_default();
    format!(
        "{db_name} has logins its agent made ({}), and their passwords would stay with the workspace that gives it away. Drop them first: {} db role drop {one} --yes --db {db_name}.",
        logins.join(", "),
        k2_core::brand::CLI_NAME
    )
}

/// The roles that keep a database from moving to another Postgres version
/// for now: its owner role, and any that skips row security.
pub fn move_stoppers(db_name: &str) -> Result<Vec<String>, StepError> {
    Ok(record::roles_of_name(db_name)?.into_iter().filter(|r| r.owner || r.bypass_rls).map(|r| r.name).collect())
}
