//! The roles of one database: what a workspace's agent may make in the
//! databases it owns, as typed steps (`db role add | set | password | grant
//! | revoke | drop | list`). An agent sends names and choices, never SQL;
//! every statement is built here ([`sql`]) and run through the superuser
//! path K2 already has, in the database, as one transaction.

pub mod names;
pub mod snapshot;
pub mod sql;

#[cfg(test)]
mod own_logins_real_pg;
#[cfg(test)]
mod pg_rules_real_pg;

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
            ("db_switch_off" | "role_required", _) => "403 Forbidden",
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
