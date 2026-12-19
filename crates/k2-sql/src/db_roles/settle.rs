//! Finding out how a step ended when K2 didn't hear it: it stopped in the
//! middle, or the answer was lost. Postgres ran the step in one transaction,
//! so it is there whole or not at all; the catalog says which, and K2's
//! record follows it. A login's password is set again from the vault, which
//! got the new one before Postgres did, so the two agree whatever happened.
//!
//! Every open step is settled at the next start ([`at_start`]), and at once
//! when only the answer was lost ([`one`]).

use super::record::{self, Member, Open, Outcome, Role};
use super::{password, sql, StepError};
use crate::ops::{self, DbRow};
use crate::secrets::SecretStore;
use crate::sysops::SystemOps;
use serde_json::Value;
use std::collections::BTreeMap;

/// One role as the catalog has it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Seen {
    pub comment: String,
    pub login: bool,
    pub bypass_rls: bool,
    pub connect: bool,
    pub limit: i64,
    pub set_principal: bool,
    pub timeouts: record::Timeouts,
    pub member_of: Vec<(String, bool, bool)>,
    pub members: Vec<(String, bool, bool)>,
}

fn seen_from(v: &Value) -> Seen {
    let flag = |k: &str| v[k].as_bool().unwrap_or(false);
    let list = |k: &str| -> Vec<(String, bool, bool)> {
        v[k].as_array()
            .map(|a| {
                a.iter()
                    .map(|m| (m["role"].as_str().unwrap_or_default().to_string(), m["inherit"].as_bool().unwrap_or(false), m["set"].as_bool().unwrap_or(false)))
                    .collect()
            })
            .unwrap_or_default()
    };
    let timeouts = v["settings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s.as_str()?.split_once('='))
        .filter_map(|(k, val)| Some((sql::TIMEOUTS.iter().find(|(_, s)| *s == k)?.0.to_string(), val.to_string())))
        .collect();
    Seen {
        comment: v["comment"].as_str().unwrap_or_default().to_string(),
        login: flag("login"),
        bypass_rls: flag("bypassRls"),
        connect: flag("connect"),
        limit: v["limit"].as_i64().unwrap_or(-1),
        set_principal: flag("setPrincipal"),
        timeouts,
        member_of: list("memberOf"),
        members: list("members"),
    }
}

/// The roles in the catalog, by their real names; one that isn't there is
/// left out.
pub fn look_all(ops: &dyn SystemOps, db: &str, roles: &[String]) -> Result<BTreeMap<String, Seen>, StepError> {
    let cl = ops::cluster_of(db)?;
    let lines = sql::ask(ops, &cl, db, &sql::role_query(roles))?;
    let mut out = BTreeMap::new();
    for j in lines.iter().filter_map(|l| l.strip_prefix("k2role|")) {
        let v: Value = serde_json::from_str(j).map_err(|e| StepError::failed("postgres", format!("Postgres's answer about {db}'s roles can't be read: {e}")))?;
        out.insert(v["name"].as_str().unwrap_or_default().to_string(), seen_from(&v));
    }
    Ok(out)
}

/// One role in the catalog; `None`: it isn't there.
pub fn look(ops: &dyn SystemOps, db: &str, pg_role: &str) -> Result<Option<Seen>, StepError> {
    Ok(look_all(ops, db, &[pg_role.to_string()])?.remove(pg_role))
}

/// Make K2's record of `role` say what the catalog says. Returns the role as
/// the record has it now, `None` when it is gone.
fn follow(ops: &dyn SystemOps, secrets: &dyn SecretStore, row: &DbRow, role: &Role) -> Result<Option<Role>, StepError> {
    let seen = look(ops, &row.name, &role.pg_role)?;
    // A role that was there before under this name never becomes ours.
    let ours = seen.filter(|s| role.origin != "made" || s.comment == sql::mark(&role.id));
    let Some(s) = ours else {
        password::turn_off(&row.project_id, row, role)?;
        password::forget_verifier(secrets, role.verifier_ref.as_deref());
        if role.ready() {
            record::mark_dropped(role)?;
        } else {
            record::delete(&role.id)?;
        }
        return Ok(None);
    };
    let mut now = Role {
        login: s.login,
        bypass_rls: s.bypass_rls,
        set_principal: s.set_principal,
        connection_limit: u32::try_from(s.limit).ok(),
        timeouts: s.timeouts.clone(),
        state: "ready".into(),
        ..role.clone()
    };
    if now.login && now.vault_name.is_none() {
        now.vault_name = Some(super::names::vault_name(&now.name));
    }
    if now.login {
        match password::current(&row.project_id, &now) {
            Ok(pw) => {
                let cl = ops::cluster_of(&row.name)?;
                let verifier = sql::verifier(&pw);
                let scope = [role.pg_role.clone()];
                sql::run(ops, &cl, &row.name, &scope, &sql::password(&role.pg_role, &verifier), false, None)
                    .map_err(|f| StepError::failed("postgres", format!("{}'s password couldn't be set again: {f:?}", role.name)))?;
                let kept = secrets.store("role", &verifier).map_err(|e| StepError::failed("vault", e))?;
                password::forget_verifier(secrets, role.verifier_ref.as_deref());
                now.verifier_ref = Some(kept);
            }
            // The vault has no password for it: `role password` makes one.
            Err(e) => eprintln!("[db] {}: role {}: {}", row.name, role.name, e.hint),
        }
    } else {
        password::turn_off(&row.project_id, row, role)?;
    }
    record::update(&now)?;
    follow_members(row, &now, &s)?;
    Ok(Some(now))
}

/// The memberships K2 keeps of a role, as the catalog has them.
fn follow_members(row: &DbRow, role: &Role, s: &Seen) -> Result<(), StepError> {
    for m in record::members(&row.id)?.iter().filter(|m| m.role == role.pg_role) {
        match s.members.iter().find(|(n, _, _)| *n == m.member) {
            None => record::forget_member(&row.id, &m.role, &m.member)?,
            Some((_, inherit, set)) if (*inherit, *set) != (m.inherit, m.can_set) => {
                record::put_member(&row.id, &Member { inherit: *inherit, can_set: *set, ..m.clone() })?
            }
            Some(_) => {}
        }
    }
    let known = super::steps::member_names(row)?;
    let have: Vec<String> = record::members(&row.id)?.into_iter().filter(|m| m.role == role.pg_role).map(|m| m.member).collect();
    for (name, inherit, set) in s.members.iter().filter(|(n, _, _)| !have.contains(n)) {
        if let Some((_, label)) = known.iter().find(|(n, _)| n == name) {
            record::put_member(&row.id, &Member { role: role.pg_role.clone(), member: name.clone(), member_label: label.clone(), inherit: *inherit, can_set: *set })?;
        }
    }
    Ok(())
}

/// Did the step happen, going by what is there now?
fn happened(sys: &dyn SystemOps, operation: &str, detail: &Value, role: Option<&Role>, row: &DbRow) -> Result<bool, StepError> {
    let Some(r) = role else { return Ok(operation == "role.drop") };
    Ok(match operation {
        "role.add" => true,
        "role.drop" => false,
        // The vault's password is Postgres's now.
        "role.password" => true,
        "role.set" => {
            let same = |k: &str, have: bool| detail[k].as_bool().is_none_or(|want| want == have);
            let want = super::rights::Want::from_json(&detail["tables"]);
            let owner = record::roles(&row.id)?.into_iter().find(|o| o.owner).map(|o| o.pg_role);
            let migrator = super::rights::migrator_of(&row.name);
            let makers = super::rights::Makers { migrator: &migrator, owner: owner.as_deref() };
            // Nothing left to give or take: it was done.
            let tables = super::rights::work_out(sys, &ops::cluster_of(&row.name)?, &row.name, &r.pg_role, &want, makers)?.sql.is_empty();
            let limits = detail["timeouts"].as_object().is_none_or(|t| t.iter().all(|(k, v)| r.timeouts.get(k).map(String::as_str) == v.as_str()));
            same("login", r.login) && same("bypassRls", r.bypass_rls) && same("setPrincipal", r.set_principal) && limits && tables
        }
        "role.join" | "role.leave" => {
            let to = detail["member"].as_str().unwrap_or_default();
            let there = record::members(&row.id)?.iter().any(|m| m.role == r.pg_role && m.member_label == to);
            there == (operation == "role.join")
        }
        _ => false,
    })
}

/// Settle one open step. The caller holds the database's lock, or nothing
/// else runs yet.
pub fn one(ops: &dyn SystemOps, secrets: &dyn SecretStore, step: &Open) -> Result<bool, StepError> {
    let end = |happened: bool| -> Result<bool, StepError> {
        record::finish(&step.id, &Outcome { outcome: if happened { "done" } else { "failed" }, settled: true, ..Outcome::default() })?;
        Ok(happened)
    };
    if step.dry_run {
        return end(false);
    }
    let Some(row) = row_of(&step.database_id)? else { return end(false) };
    let (Some(name), detail) = (step.role.as_deref(), detail_of(&step.id)?) else { return end(false) };
    if let Some(app) = name.strip_prefix("app:") {
        // What K2 keeps for an App's login is what counts.
        reapply_app(ops, &row, app)?;
        return end(false);
    }
    let Some(role) = record::role(&row.id, name)? else {
        // `leave <role> pg_…`: nothing of K2's own to bring up to date.
        return end(step.operation == "role.drop");
    };
    let now = follow(ops, secrets, &row, &role)?;
    let did = happened(ops, &step.operation, &detail, now.as_ref(), &row)?;
    end(did)
}

fn detail_of(step: &str) -> Result<Value, StepError> {
    let s: String = record::with(|c| c.query_row("SELECT detail FROM db_admin_steps WHERE id = ?1", [step], |r| r.get(0)))?;
    Ok(serde_json::from_str(&s).unwrap_or(Value::Null))
}

fn row_of(database_id: &str) -> Result<Option<DbRow>, StepError> {
    match ops::row_by_id(database_id) {
        Ok(r) => Ok(Some(r)),
        Err(ops::OpsError::NotFound(_)) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn reapply_app(ops: &dyn SystemOps, row: &DbRow, app: &str) -> Result<(), StepError> {
    let logins = super::steps::app_logins(&row.id, app)?;
    let t = record::app_timeouts(&row.id, app)?;
    let cl = ops::cluster_of(&row.name)?;
    let body: String = logins
        .iter()
        .flat_map(|l| sql::TIMEOUTS.iter().filter(|(w, _)| cl.major == 0 || cl.major >= 17 || *w != "transaction").filter_map(|(w, _)| sql::timeout(&row.name, l, w, t.get(*w).map(String::as_str))))
        .collect();
    if body.is_empty() {
        return Ok(());
    }
    sql::run(ops, &cl, &row.name, &logins, &body, false, None).map(|_| ()).map_err(|f| StepError::failed("postgres", format!("the time limits of {app} couldn't be set again: {f:?}")))
}

/// The start-up pass: every step K2 was in the middle of. One line each;
/// one that can't be settled now stays open for the next start.
pub fn at_start(ops: &dyn SystemOps, secrets: &dyn SecretStore) -> Vec<String> {
    let open = match record::open_steps() {
        Ok(o) => o,
        Err(e) => return vec![format!("role steps: {}", e.hint)],
    };
    let mut out: Vec<String> = open
        .iter()
        .map(|s| {
            let what = format!("{}: {} {}", s.database_name, s.operation, s.role.as_deref().unwrap_or(""));
            match one(ops, secrets, s) {
                Ok(true) => format!("{what}: it had happened"),
                Ok(false) => format!("{what}: it had not happened"),
                Err(e) => format!("{what}: not settled ({})", e.hint),
            }
        })
        .collect();
    if let Err(e) = record::prune() {
        out.push(format!("role steps: {}", e.hint));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_role_is_read_as_the_catalog_has_it() {
        let s = seen_from(&json!({
            "comment": "k2:dbrole:1", "login": true, "bypassRls": false, "limit": 10, "connect": true, "setPrincipal": true,
            "settings": ["statement_timeout=30s", "work_mem=8MB", "idle_session_timeout=1h"],
            "memberOf": [{"role": "jobs__marker", "inherit": true, "set": false}], "members": []
        }));
        assert_eq!(s.timeouts.get("statement").map(String::as_str), Some("30s"));
        assert_eq!(s.timeouts.len(), 2, "only the time limits: {:?}", s.timeouts);
        assert_eq!(s.member_of, [("jobs__marker".to_string(), true, false)]);
        assert!(s.login && s.set_principal && !s.bypass_rls && s.limit == 10);
    }
}
