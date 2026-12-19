//! Which roles of a database are K2's own (`k2.platform_roles()`), so a
//! model's checks for stray logins can skip exactly those.
//!
//! K2 marks each of its roles with a comment on the role
//! (`k2:platform:<kind>:<database>`). Only someone who may manage a role can
//! comment on it, so no role of an agent's can pretend. The function reads
//! the marks, so its text is the same in every database. A role of a
//! workspace the database is shared with is listed as `shared`: it carries
//! another database's mark, or one with no database, and may enter this one.
//!
//! [`refresh`] brings the marks up to K2's records and writes one line in
//! the database's history for each role that came onto the list or left it.

use super::{names, record, sql, StepError};
use crate::ops::{self, pg_quote_literal as lit};
use crate::sysops::SystemOps;
use serde_json::json;

const PREFIX: &str = k2_root_proto::k2_db::PLATFORM_MARK;

/// Every role K2's records say is its own on the database, with its kind.
/// `shared` ones are the other workspaces'.
pub fn expected(database_id: &str, db: &str) -> Result<Vec<(String, &'static str)>, StepError> {
    let mut out: Vec<(String, &'static str)> = vec![
        (format!("{db}_migrator"), "migration"),
        (format!("{db}_agent"), "agent"),
        (names::pg_name(db, "inspect"), "inspect"),
    ];
    let pairs = |q: &str| -> Result<Vec<(String, String)>, StepError> {
        record::with(|c| c.prepare(q)?.query_map([database_id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect())
    };
    for (group, login) in pairs("SELECT group_role, login_role FROM app_db_connections WHERE database_id = ?1 AND kind = 'box' ORDER BY app_id, as_name")? {
        out.push((group, "app-group"));
        out.push((login, "app-login"));
    }
    for (role, _) in pairs("SELECT authenticator_role, database_name FROM app_compat WHERE database_id = ?1")? {
        out.push((role, "supabase-login"));
    }
    for (project, _) in pairs("SELECT project_id, level FROM sql_grants WHERE database_id = ?1 ORDER BY project_id")? {
        out.push((ops::default_agent_role(&project), "shared"));
    }
    let mut seen = std::collections::BTreeSet::new();
    out.retain(|(r, _)| seen.insert(r.clone()));
    Ok(out)
}

/// The list as `k2platform|<name>|<kind>|<database>` lines, from Postgres's
/// own catalog: never through `k2.platform_roles()`, which the database's
/// owner may have replaced.
pub fn list_sql() -> String {
    format!("SELECT 'k2platform|' || q.name || '|' || q.kind || '|' || q.database FROM (\n{}\n) q;\n", k2_root_proto::k2_db::PLATFORM_ROLES_QUERY)
}

/// Set the marks: each role that exists gets its own; one that carries a
/// mark of this database and isn't K2's here any more loses it. A shared
/// role's mark is its own database's, so it only gets one when it has none.
pub fn marks_sql(db: &str, roles: &[(String, &'static str)]) -> String {
    let rows: Vec<String> = roles
        .iter()
        .map(|(r, kind)| {
            let mark = if *kind == "shared" { format!("{PREFIX}workspace:") } else { format!("{PREFIX}{kind}:{db}") };
            format!("({}, {}, {})", lit(r), lit(&mark), *kind == "shared")
        })
        .collect();
    format!(
        "DO $k2marks$\nDECLARE x record;\nBEGIN\n\
         FOR x IN SELECT r.rolname FROM pg_roles r JOIN pg_shdescription d ON d.objoid = r.oid AND d.classoid = 'pg_authid'::regclass \
         WHERE starts_with(d.description, {p}) AND split_part(d.description, ':', 4) = {db_lit} AND r.rolname <> ALL ({own}) LOOP\n\
         EXECUTE format('COMMENT ON ROLE %I IS NULL', x.rolname);\nEND LOOP;\n\
         FOR x IN SELECT r.rolname, v.mark FROM (VALUES {rows}) v (name, mark, shared) JOIN pg_roles r ON r.rolname = v.name \
         WHERE CASE WHEN v.shared THEN shobj_description(r.oid, 'pg_authid') IS NULL ELSE shobj_description(r.oid, 'pg_authid') IS DISTINCT FROM v.mark END LOOP\n\
         EXECUTE format('COMMENT ON ROLE %I IS %L', x.rolname, x.mark);\nEND LOOP;\nEND\n$k2marks$;\n\
         {ask}",
        ask = list_sql(),
        p = lit(PREFIX),
        db_lit = lit(db),
        own = sql::names_array(&roles.iter().filter(|(_, k)| *k != "shared").map(|(r, _)| r.clone()).collect::<Vec<_>>()),
        rows = rows.join(", "),
    )
}

/// The list as the database answers it, after bringing the marks up to
/// date. What changed since the last time goes into the history; the first
/// list of a database is only remembered.
pub fn refresh(ops: &dyn SystemOps, database_id: &str, db: &str, project_id: &str) -> Result<Vec<(String, String)>, StepError> {
    let cl = ops::cluster_of(db)?;
    let sql = marks_sql(db, &expected(database_id, db)?);
    let out = ops::su_psql(ops, &cl, db, &["-v", "ON_ERROR_STOP=1", "-tA"], Some(sql.as_bytes()))?;
    let lines: Vec<String> = out.lines().map(str::to_string).collect();
    let mut now: Vec<(String, String)> = sql::tagged(&lines, "k2platform").into_iter().filter(|r| r.len() == 3).map(|r| (r[0].clone(), r[1].clone())).collect();
    now.sort();
    let before = record::platform(database_id)?;
    if before == now {
        return Ok(now);
    }
    if !before.is_empty() {
        for (role, kind) in now.iter().filter(|x| !before.contains(x)) {
            record::note(database_id, db, project_id, "platform.added", role, json!({ "kind": kind }))?;
        }
        for (role, kind) in before.iter().filter(|x| !now.contains(x)) {
            record::note(database_id, db, project_id, "platform.removed", role, json!({ "kind": kind }))?;
        }
    }
    record::put_platform(database_id, &now)?;
    Ok(now)
}

/// [`refresh`] by the database's name, for K2's own paths (create, grant,
/// an App's connect): a failure there never undoes what they did; the next
/// start does it again.
pub fn refresh_named(ops: &dyn SystemOps, db: &str) {
    let rows: Result<Vec<(String, String)>, StepError> = record::with(|c| {
        c.prepare("SELECT id, project_id FROM sql_databases WHERE name = ?1 AND status <> 'dropped'")?
            .query_map([db], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect()
    });
    let done = rows.and_then(|rows| rows.iter().try_for_each(|(id, project)| refresh(ops, id, db, project).map(|_| ())));
    if let Err(e) = done {
        eprintln!("[db] {db}: the list of {}'s own roles wasn't brought up to date: {}", k2_core::brand::PRODUCT_NAME, e.hint);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mark_names_the_kind_and_the_database_and_a_shared_role_keeps_its_own() {
        let s = marks_sql("jobs", &[("jobs_agent".into(), "agent"), ("ws_b_agent".into(), "shared")]);
        assert!(s.contains("('jobs_agent', 'k2:platform:agent:jobs', false), ('ws_b_agent', 'k2:platform:workspace:', true)"), "{s}");
        assert!(s.contains("r.rolname <> ALL (ARRAY['jobs_agent']::text[])"), "{s}");
    }
}
