//! Finding out how a step ended when K2 didn't hear it: it stopped in the
//! middle, or the answer was lost. Postgres ran the step in one transaction,
//! so it is there whole or not at all; the catalog says which, and K2's
//! record follows it. A new password is in the vault before Postgres has it,
//! so one the vault got is set there too, and the two agree. A step that
//! never made one has failed, and the old one stays.
//!
//! A step is settled at once when only the answer was lost ([`one`]), before
//! the next step of its database ([`of_database`]), and by the pass that
//! runs at the start and every minute ([`at_start`], [`left_over`]). Always
//! under the database's change lock, and only a step that nothing is running
//! any more ([`record::cut_off`]): one that can't be settled now (the
//! vault isn't open, Postgres doesn't answer) stays open.

use super::record::{self, Member, Open, Outcome, Role};
use super::{password, sql, StepError};
use crate::ops::{self, DbRow};
use crate::secrets::SecretStore;
use crate::sysops::SystemOps;
use serde_json::Value;
use std::collections::BTreeMap;

/// Taking an uninstalled App's access away, left for when the database is
/// free (`ops::revoke_app_roles_for_good`).
pub const APP_REVOKE: &str = "app.revoke";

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
pub fn look_all(ops: &dyn SystemOps, row: &DbRow, roles: &[String]) -> Result<BTreeMap<String, Seen>, StepError> {
    let (cl, db) = (ops::cluster_of_row(row)?, row.name.as_str());
    let lines = sql::ask(ops, &cl, db, &sql::role_query(roles))?;
    let mut out = BTreeMap::new();
    for j in lines.iter().filter_map(|l| l.strip_prefix("k2role|")) {
        let v: Value = serde_json::from_str(j).map_err(|e| StepError::failed("postgres", format!("Postgres's answer about {db}'s roles can't be read: {e}")))?;
        out.insert(v["name"].as_str().unwrap_or_default().to_string(), seen_from(&v));
    }
    Ok(out)
}

/// One role in the catalog; `None`: it isn't there.
pub fn look(ops: &dyn SystemOps, row: &DbRow, pg_role: &str) -> Result<Option<Seen>, StepError> {
    Ok(look_all(ops, row, &[pg_role.to_string()])?.remove(pg_role))
}

/// What [`follow`] found and did.
struct Followed {
    role: Option<Role>,
    /// Postgres has the vault's password now.
    password_set: bool,
}

/// Make K2's record of `role` say what the catalog says. Returns the role as
/// the record has it now, `None` when it is gone. `password`: the step put a
/// new one in the vault, so Postgres gets it.
fn follow(ops: &dyn SystemOps, secrets: &dyn SecretStore, row: &DbRow, role: &Role, password: bool) -> Result<Followed, StepError> {
    let seen = look(ops, row, &role.pg_role)?;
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
        return Ok(Followed { role: None, password_set: false });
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
    let mut password_set = false;
    if now.login && password {
        match password::current(&row.project_id, &now) {
            Ok(pw) => {
                let cl = ops::cluster_of_row(row)?;
                let verifier = sql::verifier(&pw);
                let scope = [role.pg_role.clone()];
                let body = sql::mark_guard([(role.pg_role.as_str(), role.id.as_str())].into_iter()) + &sql::password(&role.pg_role, &verifier);
                sql::run(ops, &cl, &row.name, &scope, &body, false, None)
                    .map_err(|f| StepError::failed("postgres", format!("{}'s password couldn't be set again: {f:?}", role.name)))?;
                let kept = secrets.store("role", &verifier).map_err(|e| StepError::failed("vault", e))?;
                password::forget_verifier(secrets, role.verifier_ref.as_deref());
                now.verifier_ref = Some(kept);
                password_set = true;
            }
            // The vault has none for it: `role password` makes one.
            Err(e) if e.code == "no_password" => eprintln!("[db] {}: role {}: {}", row.name, role.name, e.hint),
            // It can't say: not settled.
            Err(e) => return Err(e),
        }
    } else if !now.login {
        password::turn_off(&row.project_id, row, role)?;
        password::forget_verifier(secrets, role.verifier_ref.as_deref());
        now.verifier_ref = None;
    }
    record::update(&now)?;
    follow_members(row, &now, &s)?;
    Ok(Followed { role: Some(now), password_set })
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

/// How a step ended. `why`: what is worth saying about one that wasn't done.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ended {
    pub happened: bool,
    pub why: Option<String>,
}

fn ended(happened: bool) -> Ended {
    Ended { happened, why: None }
}

/// Did the step happen, going by what is there now?
fn happened(sys: &dyn SystemOps, operation: &str, detail: &Value, now: &Followed, row: &DbRow) -> Result<Ended, StepError> {
    let Some(r) = now.role.as_ref() else { return Ok(ended(operation == "role.drop")) };
    Ok(match operation {
        "role.add" => ended(true),
        "role.drop" => ended(false),
        "role.password" if now.password_set => ended(true),
        "role.password" => Ended {
            happened: false,
            why: Some(format!(
                "{} got no new password: {} stopped before it was made, and the old one still works. Run it once more: {} db role password {} --db {}.",
                r.name,
                k2_core::brand::PRODUCT_NAME,
                k2_core::brand::CLI_NAME,
                r.name,
                row.name
            )),
        },
        "role.set" => {
            let same = |k: &str, have: bool| detail[k].as_bool().is_none_or(|want| want == have);
            let want = super::rights::Want::from_json(&detail["tables"]);
            let owner = record::roles(&row.id)?.into_iter().find(|o| o.owner).map(|o| o.pg_role);
            let migrator = super::rights::migrator_of(&row.name);
            let makers = super::rights::Makers { migrator: &migrator, owner: owner.as_deref() };
            let tables = match super::rights::work_out(sys, &ops::cluster_of_row(row)?, &row.name, &r.pg_role, &want, makers) {
                // Nothing left to give or take: it was done.
                Ok(p) => p.sql.is_empty(),
                Err(e) if e.code == "postgres" => return Err(e),
                // A table it names is gone, or somebody else's by now: it
                // can't be told any more, nor done.
                Err(e) => return Ok(Ended { happened: false, why: Some(format!("The last step on the tables of {} was cut off and can't be finished: {}", r.name, e.hint)) }),
            };
            let limits = detail["timeouts"].as_object().is_none_or(|t| t.iter().all(|(k, v)| r.timeouts.get(k).map(String::as_str) == v.as_str()));
            let connections = detail["connections"].as_u64().is_none_or(|n| r.connection_limit.map(u64::from) == Some(n));
            ended(same("login", r.login) && connections && same("bypassRls", r.bypass_rls) && same("setPrincipal", r.set_principal) && limits && tables)
        }
        "role.join" | "role.leave" => {
            let to = detail["member"].as_str().unwrap_or_default();
            let join = operation == "role.join";
            let as_asked = |m: &Member| !join || (detail["inherit"].as_bool().is_none_or(|i| i == m.inherit) && detail["set"].as_bool().is_none_or(|x| x == m.can_set));
            let there = record::members(&row.id)?.iter().any(|m| m.role == r.pg_role && m.member_label == to && as_asked(m));
            ended(there == join)
        }
        _ => ended(false),
    })
}

/// Did the step get as far as a new password in the vault? It wrote down
/// which version it found there.
fn new_password_made(step: &Open, detail: &Value, row: &DbRow, role: &Role) -> Result<bool, StepError> {
    let makes_one = matches!(step.operation.as_str(), "role.add" | "role.password" | "role.set");
    let (Some(entry), Some(found)) = (detail["vault"].as_str(), detail.get("vaultVersion").filter(|_| makes_one)) else { return Ok(false) };
    password::next_after(&row.project_id, entry, &row.id, &role.name, found.as_u64())
}

/// Settle one open step. The caller holds the database's lock. `Err`: it
/// can't be told now, and the step stays open.
pub fn one(ops: &dyn SystemOps, secrets: &dyn SecretStore, step: &Open) -> Result<Ended, StepError> {
    let end = |e: Ended| -> Result<Ended, StepError> {
        let outcome = if e.happened { "done" } else { "failed" };
        record::finish(&step.id, &Outcome { outcome, settled: true, changes: e.why.iter().cloned().collect(), ..Outcome::default() })?;
        Ok(e)
    };
    if step.dry_run {
        return end(ended(false));
    }
    let Some(row) = row_of(&step.database_id)? else { return end(ended(false)) };
    let (Some(name), detail) = (step.role.as_deref(), detail_of(&step.id)?) else { return end(ended(false)) };
    if step.operation == APP_REVOKE {
        revoke_app(ops, &row, &detail)?;
        return end(ended(true));
    }
    if let Some(app) = name.strip_prefix("app:") {
        // What K2 keeps for an App's login is what counts.
        let kept = reapply_app(ops, &row, app)?;
        return end(ended(detail["timeouts"].as_object().is_some_and(|t| t.iter().all(|(k, v)| kept.get(k).map(String::as_str) == v.as_str()))));
    }
    let Some(role) = record::role(&row.id, name)? else {
        // `leave <role> pg_…`: nothing of K2's own to bring up to date.
        return end(ended(step.operation == "role.drop"));
    };
    let password = new_password_made(step, &detail, &row, &role)?;
    let now = follow(ops, secrets, &row, &role, password)?;
    end(happened(ops, &step.operation, &detail, &now, &row)?)
}

/// What an uninstalled App still has on the database. One of the same name
/// that is connected there since keeps what it uses now, and only that: its
/// workspace may have fewer rights than the old one's.
fn revoke_app(ops: &dyn SystemOps, row: &DbRow, detail: &Value) -> Result<(), StepError> {
    ops::refuse_if_moving(&row.name)?;
    let text = |k: &str| detail[k].as_str().unwrap_or_default().to_string();
    let (group, from) = (text("group"), text("inheritFrom"));
    let used: Vec<(String, String, String)> = record::with(|c| {
        c.prepare("SELECT group_role, login_role, inherit_from FROM app_db_connections WHERE database_id = ?1 OR (database_id IS NULL AND database_name = ?2 AND database_project = ?3)")?
            .query_map([&row.id, &row.name, &row.project_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect()
    })?;
    let logins: Vec<String> = detail["logins"].as_array().into_iter().flatten().filter_map(Value::as_str).filter(|l| !used.iter().any(|(_, u, _)| u == l)).map(str::to_string).collect();
    let mut again = used.iter().filter(|(g, _, _)| *g == group).peekable();
    let in_use = again.peek().is_some();
    let same_rights = again.any(|(_, _, f)| *f == from);
    ops::revoke_app_roles(ops, Some(&row.id), &row.name, &group, &logins, !in_use, false)?;
    if in_use && !same_rights {
        // The group goes on, without what the old App had through it.
        let cl = ops::cluster_of_row(row)?;
        ops::su_psql(ops, &cl, "postgres", &["-v", "ON_ERROR_STOP=1"], Some(sql::take_out(&from, &group).as_bytes()))?;
    }
    super::platform::refresh_id(ops, &row.id);
    Ok(())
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

/// The App's kept time limits, on its logins again.
fn reapply_app(ops: &dyn SystemOps, row: &DbRow, app: &str) -> Result<record::Timeouts, StepError> {
    let logins = super::steps::app_logins(&row.id, app)?;
    let t = record::app_timeouts(&row.id, app)?;
    let cl = ops::cluster_of_row(row)?;
    let body: String = logins
        .iter()
        .flat_map(|l| sql::TIMEOUTS.iter().filter(|(w, _)| cl.major == 0 || cl.major >= 17 || *w != "transaction").filter_map(|(w, _)| sql::timeout(&row.name, l, w, t.get(*w).map(String::as_str))))
        .collect();
    if body.is_empty() {
        return Ok(t);
    }
    sql::run(ops, &cl, &row.name, &logins, &body, false, None).map(|_| t).map_err(|f| StepError::failed("postgres", format!("the time limits of {app} couldn't be set again: {f:?}")))
}

/// What settling the steps of one database came to.
#[derive(Debug, Default)]
pub struct Settling {
    /// The roles whose steps stay open, with why.
    pub open: Vec<(String, String)>,
    /// What an agent should hear about the ones that weren't done.
    pub told: Vec<String>,
}

/// Before a step of this database, under its lock: what was cut off there.
pub fn of_database(ops: &dyn SystemOps, secrets: &dyn SecretStore, database_id: &str) -> Result<Settling, StepError> {
    let mut out = Settling::default();
    for s in record::cut_off()?.iter().filter(|s| s.database_id == database_id) {
        match ops::with_short_limits(|| one(ops, secrets, s)) {
            Ok(e) => out.told.extend(e.why),
            Err(e) => out.open.push((s.role.clone().unwrap_or_default(), e.hint)),
        }
    }
    Ok(out)
}

/// What a step was, and how it ended or why it stays open.
type Settled = (String, Result<Ended, String>);

/// Every step that was cut off, database by database, each under its lock
/// and with short limits. One that is busy is left for later.
fn pass(ops: &dyn SystemOps, secrets: &dyn SecretStore) -> Result<Vec<Settled>, StepError> {
    let mut out = Vec::new();
    let databases: std::collections::BTreeMap<String, String> = record::cut_off()?.into_iter().map(|s| (s.database_id, s.database_name)).collect();
    for (id, db) in databases {
        let Ok(_busy) = crate::switch::DbBusy::take(&db) else {
            eprintln!("[db] {db}: a step that was cut off is looked at in a minute; another change is running");
            continue;
        };
        // A database that is being copied to another Postgres waits: what is
        // set here now might not reach the copy.
        if ops::refuse_if_moving(&db).is_err() {
            continue;
        }
        // Again, now that nothing else runs on it.
        for s in record::cut_off()?.iter().filter(|s| s.database_id == id) {
            let what = format!("{db}: {} {}", s.operation, s.role.as_deref().unwrap_or(""));
            out.push((what, ops::with_short_limits(|| one(ops, secrets, s)).map_err(|e| e.hint)));
        }
    }
    Ok(out)
}

fn say(what: &str, e: &Ended) -> String {
    match &e.why {
        Some(why) => format!("{what}: it had not happened. {why}"),
        None => format!("{what}: it had {}happened", if e.happened { "" } else { "not " }),
    }
}

/// The start-up pass. One line each.
pub fn at_start(ops: &dyn SystemOps, secrets: &dyn SecretStore) -> Vec<String> {
    let mut out = match pass(ops, secrets) {
        Ok(v) => v
            .into_iter()
            .map(|(what, r)| match r {
                Ok(e) => say(&what, &e),
                Err(why) => format!("{what}: not settled yet ({why})"),
            })
            .collect(),
        Err(e) => vec![format!("role steps: {}", e.hint)],
    };
    if let Err(e) = record::prune() {
        out.push(format!("role steps: {}", e.hint));
    }
    out
}

/// The same every minute after that, for what couldn't be settled then: only
/// what it settled is worth a line.
pub fn left_over(ops: &dyn SystemOps, secrets: &dyn SecretStore) -> Vec<String> {
    pass(ops, secrets).unwrap_or_default().into_iter().filter_map(|(what, r)| r.ok().map(|e| say(&what, &e))).collect()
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
