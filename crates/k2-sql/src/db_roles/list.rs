//! `db role list` (`--check`, `--platform`) and `db history`: what the
//! database's roles may do, what the catalog says that K2's record doesn't,
//! and the steps so far. Read only; it takes no lock and needs no switch.

use super::record::{self, Role};
use super::settle::{self, Seen};
use super::steps::{member_names, Ask};
use super::access;
use super::{platform, rights, sql, StepError};
use crate::ops;
use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
use serde_json::{json, Value};

const HISTORY: u32 = 50;

fn kind(r: &Role) -> &'static str {
    match (r.owner, r.login) {
        (true, _) => "owner",
        (_, true) => "login",
        _ => "group",
    }
}

fn label(names: &[(String, String)], pg_role: &str) -> Option<String> {
    names.iter().find(|(n, _)| n == pg_role).map(|(_, l)| l.clone())
}

/// `marker`, or `marker (set only)`: how a member holds it.
fn held(name: &str, inherit: bool, set: bool) -> String {
    match (inherit, set) {
        (true, true) => name.to_string(),
        (true, false) => format!("{name} (no SET ROLE)"),
        (false, true) => format!("{name} (SET ROLE only)"),
        (false, false) => format!("{name} (member only)"),
    }
}

pub fn list(ask: Ask<'_>, check: bool) -> Result<Value, StepError> {
    let row = ask.row()?;
    access::may_use(&row.name)?;
    let roles: Vec<Role> = record::roles(&row.id)?;
    let names = member_names(&row)?;
    let cl = ops::cluster_of_row(&row)?;
    let mut rows = Vec::new();
    let mut lines = Vec::new();
    let mut findings: Vec<Value> = Vec::new();
    let mut say = |code: &str, role: &str, text: String| findings.push(json!({ "code": code, "role": role, "text": text }));
    if roles.is_empty() {
        lines.push(format!("{} has no roles of its own yet. Make one: {CLI_NAME} db role add <name>.", row.name));
    } else {
        lines.push(format!("{:<21} {:<7} {:<34} {:<26} WHAT ELSE", "NAME", "KIND", "REAL NAME", "TABLES"));
    }
    let all: Vec<String> = roles.iter().map(|r| r.pg_role.clone()).collect();
    let tables = rights::summaries(ask.ops, &cl, &row.name, &all, &rights::migrator_of(&row.name))?;
    let mut there = if all.is_empty() { Default::default() } else { settle::look_all(ask.ops, &row, &all)? };
    for r in &roles {
        let seen = there.remove(&r.pg_role);
        let s = seen.clone().unwrap_or_default();
        let member_of: Vec<String> = s.member_of.iter().map(|(g, i, set)| held(&label(&names, g).unwrap_or_else(|| g.clone()), *i, *set)).collect();
        let members: Vec<String> = s.members.iter().map(|(m, i, set)| held(&label(&names, m).unwrap_or_else(|| m.clone()), *i, *set)).collect();
        let mut may: Vec<String> = Vec::new();
        if seen.is_none() {
            may.push("not in Postgres".into());
        }
        if s.login {
            may.push(format!("log in (at most {} connections)", s.limit));
        }
        if s.bypass_rls {
            may.push("skip row security".into());
        }
        if s.set_principal {
            may.push("set_principal".into());
        }
        may.extend(s.timeouts.iter().map(|(w, v)| format!("{w}={v}")));
        if !member_of.is_empty() {
            may.push(format!("is in {}", member_of.join(", ")));
        }
        if !members.is_empty() {
            may.push(format!("has {}", members.join(", ")));
        }
        let on = tables.get(&r.pg_role).cloned().unwrap_or_default();
        lines.push(format!("{:<21} {:<7} {:<34} {:<26} {}", r.name, kind(r), r.pg_role, on.words(), if may.is_empty() { "-".into() } else { may.join("; ") }));
        if check {
            for (code, text) in differences(r, seen.as_ref(), &names) {
                say(code, &r.name, text);
            }
        }
        rows.push(json!({
            "name": r.name, "realName": r.pg_role, "kind": kind(r), "exactName": r.exact_name, "there": seen.is_some(),
            "login": s.login, "bypassRls": s.bypass_rls, "setPrincipal": s.set_principal,
            "connections": s.login.then_some(s.limit), "timeouts": s.timeouts, "memberOf": member_of, "members": members, "tables": on.json(),
            "vault": r.vault_name.as_ref().filter(|_| r.login),
        }));
    }
    let mut out = json!({ "ok": true, "db": row.name, "roles": rows });
    if check {
        let mut known = all.clone();
        known.extend(platform::expected(&row.id, &row.name)?.into_iter().map(|(r, _)| r));
        for r in super::as_recorded::there_though_dropped(ask.ops, &cl, &row)? {
            say("dropped_but_there", &r.name, super::as_recorded::stays(&row.name, &r));
            known.push(r.pg_role);
        }
        let got = sql::ask(ask.ops, &cl, &row.name, &format!("{}{}", sql::reach_query(&row.name, &sql::marked_names(&roles)), sql::stray_query(&known)))?;
        for r in sql::tagged(&got, "k2reach").iter().filter(|r| r.len() == 2 && r[1] != "0") {
            let name = roles.iter().find(|x| x.pg_role == r[0]).map_or(r[0].as_str(), |x| x.name.as_str());
            say("cluster_open", name, format!("{name} skips row security and could enter {} other database(s) on this cluster too.", r[1]));
        }
        for r in sql::tagged(&got, "k2stray").iter().filter(|r| r.len() == 2) {
            let can = if r[1] == "t" || r[1] == "true" { "can log in" } else { "can't log in" };
            say("not_made_here", &r[0], format!("{} isn't {PRODUCT_NAME}'s and wasn't made with {CLI_NAME} db role; it has rights in {} and {can}.", r[0], row.name));
        }
        lines.push(String::new());
        if findings.is_empty() {
            lines.push("Checked: every role is as its record says, and no other role has rights here.".into());
        } else {
            lines.push("Checked. Look at these:".into());
            lines.extend(findings.iter().map(|f| format!("  {}", f["text"].as_str().unwrap_or_default())));
        }
        out["findings"] = json!(findings);
    }
    out["lines"] = json!(lines);
    Ok(out)
}

/// What the catalog says about a role that K2's record doesn't.
fn differences(r: &Role, seen: Option<&Seen>, names: &[(String, String)]) -> Vec<(&'static str, String)> {
    let n = &r.name;
    let Some(s) = seen else {
        return vec![("missing", format!("{n} isn't in Postgres any more. To forget it: {CLI_NAME} db role drop {n} --yes."))];
    };
    let mut out = Vec::new();
    if r.origin == "made" && s.comment != sql::mark(&r.id) {
        out.push(("not_the_same", format!("The role {} isn't the one {PRODUCT_NAME} made: someone dropped it and made another by hand.", r.pg_role)));
    }
    if r.login && !s.login {
        out.push(("login_off", format!("{n} can't log in, though it should. A new password turns it on again: {CLI_NAME} db role password {n}.")));
    }
    if !r.login && s.login {
        out.push(("login_on", format!("{n} can log in, and {PRODUCT_NAME} didn't let it.")));
    }
    if r.bypass_rls != s.bypass_rls {
        let (is, should) = if s.bypass_rls { ("skips", "shouldn't") } else { ("obeys", "should skip it") };
        out.push(("bypass_differs", format!("{n} {is} row security, and by {PRODUCT_NAME}'s record it {should}.")));
    }
    if r.timeouts != s.timeouts {
        out.push(("timeouts_differ", format!("The time limits of {n} aren't the ones set with {CLI_NAME} db role set.")));
    }
    for (g, _, _) in s.member_of.iter().filter(|(g, _, _)| label(names, g).is_none()) {
        out.push(("member_of", format!("{n} is a member of {g}, which isn't a role of this database. To take it away: {CLI_NAME} db role leave {n} {g} (a pg_ role), or by hand.")));
    }
    if r.owner || s.bypass_rls {
        for (m, _, _) in &s.members {
            let who = label(names, m).unwrap_or_else(|| m.clone());
            out.push(("has_member", format!("{who} is a member of {n}, so it can do everything {n} can.")));
        }
    }
    out
}

/// `db role list --platform`: what `k2.platform_roles()` is there to say.
pub fn platform_roles(ask: Ask<'_>) -> Result<Value, StepError> {
    let row = ask.row()?;
    access::may_use(&row.name)?;
    let cl = ops::cluster_of_row(&row)?;
    let got = sql::ask(ask.ops, &cl, &row.name, &platform::list_sql())?;
    let rows: Vec<Value> = sql::tagged(&got, "k2platform").iter().filter(|r| r.len() == 3).map(|r| json!({ "name": r[0], "kind": r[1], "database": r[2] })).collect();
    let mut lines = vec![format!("{PRODUCT_NAME}'s own roles in {}. In SQL: SELECT * FROM k2.platform_roles();", row.name), format!("{:<15} NAME", "KIND")];
    lines.extend(rows.iter().map(|r| format!("{:<15} {}", r["kind"].as_str().unwrap_or_default(), r["name"].as_str().unwrap_or_default())));
    Ok(json!({ "ok": true, "db": row.name, "platform": rows, "lines": lines }))
}

fn when(at: i64) -> String {
    chrono::DateTime::from_timestamp(at, 0).map(|t| t.format("%Y-%m-%d %H:%M:%S").to_string()).unwrap_or_default()
}

/// `db history`: the steps on the database, newest first.
pub fn history(ask: Ask<'_>) -> Result<Value, StepError> {
    let row = ask.row()?;
    access::may_use(&row.name)?;
    let steps = record::history(&row.id, HISTORY)?;
    let mut lines = Vec::new();
    if steps.is_empty() {
        lines.push(format!("No steps on {} yet.", row.name));
    }
    for s in &steps {
        let text = |k: &str| s[k].as_str().unwrap_or_default().to_string();
        let mut end = text("outcome");
        if s["dryRun"] == true {
            end = format!("dry run, {end}");
        }
        if s["settled"] == true {
            end.push_str(" (found out later)");
        }
        let who = match s["detail"]["member"].as_str() {
            Some(m) => format!("{m} {} {}", if text("operation") == "role.leave" { "out of" } else { "in" }, text("role")),
            None => text("role"),
        };
        lines.push(format!("{} UTC  {:<16} {who}  {end}  by {}", when(s["at"].as_i64().unwrap_or(0)), text("operation"), text("actor")));
        lines.extend(s["changes"].as_array().into_iter().flatten().filter_map(Value::as_str).map(|c| format!("    {c}")));
    }
    Ok(json!({ "ok": true, "db": row.name, "steps": steps, "lines": lines }))
}

/// For `db doctor`: the roles that skip row security and could enter
/// another database of their cluster (someone opened one later), and the
/// clusters where everyone may make things in `template1`, which every new
/// database is copied from.
pub fn doctor(ops: &dyn crate::sysops::SystemOps, secrets: &dyn crate::secrets::SecretStore) -> Vec<Value> {
    let dbs: Vec<(String, String)> = record::with(|c| {
        c.prepare("SELECT DISTINCT d.id, d.name FROM sql_databases d JOIN db_roles r ON r.database_id = d.id WHERE d.status <> 'dropped' AND r.state = 'ready' ORDER BY d.name")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect()
    })
    .unwrap_or_default();
    let mut out = Vec::new();
    let mut seen_ports = std::collections::BTreeSet::new();
    for (id, db) in dbs {
        let checked = (|| -> Result<(), StepError> {
            let roles = record::roles(&id)?;
            let cl = crate::cluster::for_database(&id, &db).map_err(ops::OpsError::NotReady)?;
            for r in sql::tagged(&sql::ask(ops, &cl, &db, &sql::reach_query(&db, &sql::marked_names(&roles)))?, "k2reach").iter().filter(|r| r.len() == 2 && r[1] != "0") {
                out.push(json!({ "code": "cluster_open", "db": db, "role": r[0],
                    "text": format!("{} skips row security in {db} and could enter {} other database(s) on {} too. Close them to everyone, or take its bypass away.", r[0], r[1], cl.label()) }));
            }
            if seen_ports.insert(cl.port) && roles.iter().any(|r| r.bypass_rls) && template_open(ops, secrets, &id, &cl)? {
                out.push(json!({ "code": "template_open", "db": "template1",
                    "text": format!("On {}, every login may create things in template1, and every new database is copied from it. As its superuser, in template1: REVOKE CREATE ON SCHEMA public FROM PUBLIC;", cl.label()) }));
            }
            Ok(())
        })();
        if let Err(e) = checked {
            out.push(json!({ "code": "not_checked", "db": db, "text": format!("The roles of {db} couldn't be checked: {}", e.hint) }));
        }
    }
    // Whatever its migration login can't read stops its dumps.
    let all: Vec<String> = record::with(|c| c.prepare("SELECT id FROM sql_databases WHERE status = 'active' ORDER BY name")?.query_map([], |r| r.get(0))?.collect()).unwrap_or_default();
    for id in all {
        let Ok(row) = ops::row_by_id(&id) else { continue };
        // A doctor never waits on a database that is busy.
        match ops::with_short_limits(|| ops::unreadable(ops, &row)) {
            Ok(lines) => out.extend(lines.into_iter().map(|t| json!({ "code": "dump_unreadable", "db": row.name, "text": t }))),
            Err(e) => out.push(json!({ "code": "not_checked", "db": row.name, "text": format!("Whether {} can be dumped couldn't be checked: {}", row.name, e.hint()) })),
        }
    }
    out
}

/// Asked as an ordinary login (the root helper opens no superuser session in
/// `template1`): may it create there? One that can't even enter can't.
fn template_open(ops: &dyn crate::sysops::SystemOps, secrets: &dyn crate::secrets::SecretStore, database_id: &str, cl: &crate::cluster::Cluster) -> Result<bool, StepError> {
    let row = ops::row_by_id(database_id)?;
    let (user, pw) = ops::migrator_creds(secrets, &row)?;
    let psql = cl.client_bin(ops, "psql");
    let c = ops::one_query::RoleSql { psql: &psql, port: cl.port, db: "template1", user: &user, password: &pw, set_role: None, limits: ops::one_query::Limits::ORDINARY, left: &Default::default(), guest: None };
    Ok(match ops.run_sql(&c, "SELECT 'k2tmpl|' || pg_catalog.has_schema_privilege(current_user, 'public', 'CREATE')") {
        Ok(o) => String::from_utf8_lossy(&o).lines().any(|l| l == "k2tmpl|true" || l == "k2tmpl|t"),
        Err(_) => false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn role() -> Role {
        Role {
            id: "r1".into(),
            database_id: "d1".into(),
            name: "loader".into(),
            pg_role: "jobs__loader".into(),
            origin: "made".into(),
            exact_name: false,
            owner: false,
            login: true,
            bypass_rls: true,
            set_principal: false,
            connection_limit: Some(10),
            timeouts: Default::default(),
            vault_name: None,
            verifier_ref: None,
            state: "ready".into(),
            created_by: "person".into(),
        }
    }

    #[test]
    fn a_role_that_drifted_is_named_with_what_to_do() {
        let codes = |s: Option<&Seen>| differences(&role(), s, &[("jobs__marker".into(), "marker".into())]).into_iter().map(|(c, _)| c).collect::<Vec<_>>();
        let same = Seen { comment: sql::mark("r1"), login: true, bypass_rls: true, limit: 10, member_of: vec![("jobs__marker".into(), true, true)], ..Seen::default() };
        assert!(codes(Some(&same)).is_empty());
        assert_eq!(codes(None), ["missing"]);
        // After a restore to a moment: its login is off.
        assert_eq!(codes(Some(&Seen { login: false, ..same.clone() })), ["login_off"]);
        assert_eq!(codes(Some(&Seen { comment: String::new(), ..same.clone() })), ["not_the_same"]);
        assert_eq!(codes(Some(&Seen { member_of: vec![("pg_monitor".into(), true, true)], members: vec![("x".into(), true, true)], ..same })), ["member_of", "has_member"]);
    }
}
