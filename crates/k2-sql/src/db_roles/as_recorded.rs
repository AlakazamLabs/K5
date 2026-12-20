//! A database that goes to another copy of itself (a switch, or `db upgrade
//! --rollback`) finds the roles its agent made as they were when that copy
//! was left. None of them may do more there than K2's record says now:
//! [`no_more_than_recorded`] sees to it before the copy opens to anyone.
//!
//! - One the record says is dropped is dropped there. When Postgres won't,
//!   it is shut: no login, no password, nobody in it and it in nobody.
//! - A login that is off by the record is off there, and so are a bypass of
//!   row security and connections past the recorded limit.
//! - A membership taken away with `db role leave` is taken away there.
//!
//! Only roles with this database's own mark are touched, whatever has their
//! name. It looks first and changes what differs, so a second run after one
//! that was cut off finishes it. What the copy lacks is not made here.

use super::record::{self, Role};
use super::sql::{self, is_ours, MarkedName};
use super::StepError;
use crate::cluster::Cluster;
use crate::ops::{pg_quote_ident as ident, pg_quote_literal as lit, DbRow};
use crate::sysops::SystemOps;

/// A membership the agent took away and hasn't given again.
struct Left {
    /// As the agent called them.
    role: String,
    member: String,
    /// The real name of the group, and its mark when it is one of ours.
    of: MarkedName,
    members: Vec<MarkedName>,
}

/// What is taken away on `cl`, a line each for the answer. An error: the
/// copy may still let someone do more, so it isn't to be opened. `since`:
/// the moment the copy is of; rights on tables taken away after it are only
/// said ([`super::rights_since`]).
pub fn no_more_than_recorded(ops: &dyn SystemOps, cl: &Cluster, row: &DbRow, since: Option<i64>) -> Result<Vec<String>, StepError> {
    let db = row.name.as_str();
    let (roles, gone, left) = (made(record::roles(&row.id)?), record::dropped(&row.id)?, left(row)?);
    if roles.is_empty() && gone.is_empty() && left.is_empty() {
        return Ok(Vec::new());
    }
    let mut q = String::new();
    for (i, r) in gone.iter().enumerate() {
        q.push_str(&found("dropped", i, &one(r), ""));
    }
    for (i, r) in roles.iter().enumerate() {
        if !r.login {
            q.push_str(&found("login", i, &one(r), "AND r.rolcanlogin"));
        }
        if !r.bypass_rls {
            q.push_str(&found("bypass", i, &one(r), "AND r.rolbypassrls"));
        }
        if let Some(n) = r.connection_limit.filter(|_| r.login) {
            q.push_str(&found("limit", i, &one(r), &format!("AND r.rolcanlogin AND (r.rolconnlimit < 0 OR r.rolconnlimit > {n})")));
        }
    }
    for (i, l) in left.iter().enumerate() {
        q.push_str(&format!(
            "SELECT 'k2more|join|{i}' WHERE EXISTS (SELECT 1 FROM pg_auth_members am JOIN pg_roles g ON g.oid = am.roleid JOIN pg_roles m ON m.oid = am.member WHERE {} AND {});\n",
            is_ours("g", std::slice::from_ref(&l.of)),
            is_ours("m", &l.members)
        ));
    }
    let more = sql::tagged(&sql::ask(ops, cl, db, &q)?, "k2more");
    let mut lines = Vec::new();
    for m in &more {
        let Some(i) = m.get(1).and_then(|i| i.parse::<usize>().ok()) else { continue };
        let run = |scope: &[String], body: &str, end: Option<&str>| {
            sql::run(ops, cl, db, scope, body, false, end).map(|_| ()).map_err(|f| {
                StepError::failed("postgres", format!("a role of {db} could do more on {} than its record says, and that couldn't be changed: {}", cl.label(), sql::scrub(&format!("{f:?}"))))
            })
        };
        match (m[0].as_str(), gone.get(i), roles.get(i), left.get(i)) {
            ("dropped", Some(r), _, _) => {
                run(std::slice::from_ref(&r.pg_role), &dropped_again(db, r), Some(&r.pg_role))?;
                lines.push(format!("{} was dropped, so it is dropped on this copy too.", r.name));
            }
            ("login", _, Some(r), _) => {
                run(std::slice::from_ref(&r.pg_role), &(guard(r) + &sql::login_off(db, &r.pg_role)), Some(&r.pg_role))?;
                lines.push(format!("{}'s login was turned off, so it is off on this copy too.", r.name));
            }
            ("bypass", _, Some(r), _) => {
                run(std::slice::from_ref(&r.pg_role), &(guard(r) + &sql::bypass(&r.pg_role, false)), None)?;
                lines.push(format!("{} obeys row security, on this copy too.", r.name));
            }
            ("limit", _, Some(r), _) => {
                let n = r.connection_limit.unwrap_or_default();
                run(std::slice::from_ref(&r.pg_role), &(guard(r) + &format!("ALTER ROLE {} CONNECTION LIMIT {n};\n", ident(&r.pg_role))), None)?;
                lines.push(format!("{} has at most {n} connections, on this copy too.", r.name));
            }
            ("join", _, _, Some(l)) => {
                let members: Vec<String> = l.members.iter().map(|(n, _)| n.clone()).collect();
                let scope: Vec<String> = std::iter::once(&l.of.0).chain(&members).cloned().collect();
                run(&scope, &(ours(std::iter::once(&l.of).chain(&l.members)) + &sql::revoke(&l.of.0, &members)), None)?;
                lines.push(format!("{} was taken out of {}, so it is out of it on this copy too.", l.member, l.role));
            }
            _ => {}
        }
    }
    // One that stays is said instead of "dropped".
    for r in there_though_dropped(ops, cl, row)? {
        let was = format!("{} was dropped, so it is dropped on this copy too.", r.name);
        lines.retain(|l| *l != was);
        lines.push(stays(db, &r));
    }
    if let Some(since) = since {
        lines.extend(super::rights_since::lines(db, &row.id, &roles, since)?);
    }
    Ok(lines)
}

/// The roles the record says are dropped that are on `cl` with their mark.
pub fn there_though_dropped(ops: &dyn SystemOps, cl: &Cluster, row: &DbRow) -> Result<Vec<Role>, StepError> {
    let gone = record::dropped(&row.id)?;
    if gone.is_empty() {
        return Ok(Vec::new());
    }
    let q: String = gone.iter().enumerate().map(|(i, r)| found("dropped", i, &one(r), "")).collect();
    let at: Vec<usize> = sql::tagged(&sql::ask(ops, cl, &row.name, &q)?, "k2more").iter().filter_map(|m| m.get(1)?.parse().ok()).collect();
    Ok(gone.into_iter().enumerate().filter(|(i, _)| at.contains(i)).map(|(_, r)| r).collect())
}

/// What is said of a dropped role Postgres wouldn't let go.
pub fn stays(db: &str, r: &Role) -> String {
    format!(
        "{} was dropped, but its role {} is still on this copy, because something there needs it. It can't log in, has no password, and nobody is in it. \
         To be rid of it, as the superuser in {db}: REASSIGN OWNED BY {it} TO {m}; DROP OWNED BY {it}; DROP ROLE {it};",
        r.name,
        r.pg_role,
        it = ident(&r.pg_role),
        m = ident(&format!("{db}_migrator"))
    )
}

fn made(roles: Vec<Role>) -> Vec<Role> {
    roles.into_iter().filter(|r| r.origin == "made").collect()
}

fn one(r: &Role) -> MarkedName {
    (r.pg_role.clone(), Some(sql::mark(&r.id)))
}

/// Each of `roles` that has a mark must be there with it, checked in the
/// block that then changes it.
fn ours<'a>(roles: impl Iterator<Item = &'a MarkedName>) -> String {
    roles
        .filter(|(_, mark)| mark.is_some())
        .map(|r| format!("IF NOT EXISTS (SELECT 1 FROM pg_roles r WHERE {}) THEN RAISE EXCEPTION 'k2:not_the_same|%', {}; END IF;\n", is_ours("r", std::slice::from_ref(r)), lit(&r.0)))
        .collect()
}

fn guard(r: &Role) -> String {
    sql::mark_guard([(r.pg_role.as_str(), r.id.as_str())].into_iter())
}

/// `k2more|<what>|<i>` when the role is there with its mark and `and` holds.
fn found(what: &str, i: usize, role: &MarkedName, and: &str) -> String {
    format!("SELECT 'k2more|{what}|{i}' FROM pg_roles r WHERE {} {and};\n", is_ours("r", std::slice::from_ref(role)))
}

/// Drop it with what it may do, and the policies that name only it; when
/// that can't be, shut it. (A role that owns a table goes on owning it.)
fn dropped_again(db: &str, r: &Role) -> String {
    let it = lit(&r.pg_role);
    format!(
        "{guard}BEGIN\n{drop}EXCEPTION WHEN OTHERS THEN\n{off}{plain}\
         FOR k2r IN SELECT g.rolname AS grp, m.rolname AS member, o.rolname AS grantor FROM pg_auth_members am JOIN pg_roles g ON g.oid = am.roleid \
         JOIN pg_roles m ON m.oid = am.member JOIN pg_roles o ON o.oid = am.grantor WHERE {it} IN (g.rolname, m.rolname) LOOP\n\
         EXECUTE format('REVOKE %I FROM %I GRANTED BY %I CASCADE', k2r.grp, k2r.member, k2r.grantor);\nEND LOOP;\nEND;\n",
        guard = guard(r),
        drop = sql::drop(&r.pg_role, true),
        off = sql::login_off(db, &r.pg_role),
        plain = sql::bypass(&r.pg_role, false),
    )
}

/// The memberships taken away with `db role leave` that the record doesn't
/// have again. (Others may be made by hand: those are nobody's here.)
fn left(row: &DbRow) -> Result<Vec<Left>, StepError> {
    let roles = record::roles(&row.id)?;
    let joined = record::members(&row.id)?;
    let mut out: Vec<Left> = Vec::new();
    for (role, member, members) in record::leaves(&row.id)? {
        let of = match roles.iter().find(|r| r.name == role) {
            Some(r) => one(r),
            None if role.starts_with("pg_") => (role.clone(), None),
            // Dropped since: it goes with everyone in it.
            None => continue,
        };
        // By name alone only the database's login and an App's: K2 made
        // those. One the agent made goes by its mark; dropped since, it has
        // none here, and a role of its name there is somebody else's.
        let by_name = member == "agent" || member.starts_with("app:");
        let members: Vec<MarkedName> = members
            .into_iter()
            .filter(|m| !joined.iter().any(|j| j.role == of.0 && j.member == *m))
            .filter_map(|m| roles.iter().find(|r| r.pg_role == m).map(one).or_else(|| by_name.then(|| (m, None))))
            .collect();
        if !members.is_empty() && !out.iter().any(|l| l.of == of && l.members == members) {
            out.push(Left { role, member, of, members });
        }
    }
    Ok(out)
}
