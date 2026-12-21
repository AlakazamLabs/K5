//! Which databases' logins hold a Postgres role that reaches past their own
//! database, for `db doctor`.
//!
//! A bound role (`db bind`) is granted to the database's own login. A plain
//! role made for that database's tables is what it is for. One of Postgres's
//! own `pg_*` roles, a role with SUPERUSER, CREATEROLE, REPLICATION or
//! BYPASSRLS, a role K5 made (by its records or its mark, an inspect role
//! too), the server's `k2_*`, the Supabase layer's `service_role` (and its
//! `anon` and `authenticated` through the bind role or a role in between),
//! or a member of any of these, however far up, reaches further. A grant's
//! role is how a workspace shares another's database: only one recorded for
//! the database's own workspace, held directly, is fine.
//! [`held_by_databases`] lists those; it changes nothing.
//!
//! It also lists a plain role with rights in more than one database, held
//! directly or through another: two databases may have the same one bound.
//! That works and stays.

use super::own_roles::K2Roles;
use super::*;

/// One role a login reaches through a role granted to it.
#[derive(Debug, serde::Deserialize)]
struct Reached {
    login: String,
    /// The role granted to the login itself.
    granted: String,
    /// `granted`, or a role it is a member of.
    role: String,
    superuser: bool,
    createrole: bool,
    replication: bool,
    bypassrls: bool,
    /// K5's, as [`super::settle::k2_role_sql`] says (records or a mark).
    #[serde(default)]
    made_here: bool,
    /// Where it owns something or has a right.
    #[serde(default)]
    databases: Vec<String>,
}

/// Every role reached from `pairs` (a login and the role recorded for it)
/// and from what is granted to `logins` now, as one JSON array. A role that
/// doesn't exist gives no row.
fn reach_sql(pairs: &[(&str, &str)], logins: &[&str]) -> Result<String, OpsError> {
    let lit = |s: &&str| pg_quote_literal(s);
    let made_here = super::settle::k2_role_sql("r.rolname")?;
    // Never an empty VALUES list: no role has an empty name.
    let values: Vec<String> =
        [("", "")].iter().chain(pairs).map(|(l, g)| format!("({}::text, {}::text)", lit(l), lit(g))).collect();
    Ok(format!(
        "WITH RECURSIVE k2_role_reach(login, granted, id) AS (\n\
           SELECT s.login, s.granted, r.oid FROM (VALUES {values}) AS s(login, granted)\n\
             JOIN pg_catalog.pg_roles r ON r.rolname::text = s.granted\n\
           UNION\n\
           SELECT l.rolname::text, g.rolname::text, g.oid FROM pg_catalog.pg_auth_members m\n\
             JOIN pg_catalog.pg_roles l ON l.oid = m.member\n\
             JOIN pg_catalog.pg_roles g ON g.oid = m.roleid\n\
             WHERE l.rolname::text = ANY (ARRAY[{logins}]::text[])\n\
           UNION\n\
           SELECT w.login, w.granted, m.roleid FROM k2_role_reach w\n\
             JOIN pg_catalog.pg_auth_members m ON m.member = w.id\n\
         )\n\
         SELECT coalesce(json_agg(json_build_object('login', w.login, 'granted', w.granted, 'role', r.rolname::text,\n\
           'superuser', r.rolsuper, 'createrole', r.rolcreaterole, 'replication', r.rolreplication, 'bypassrls', r.rolbypassrls, 'made_here', ({made_here}),\n\
           'databases', (SELECT coalesce(json_agg(DISTINCT d.datname::text), '[]') FROM pg_catalog.pg_shdepend s JOIN pg_catalog.pg_database d ON d.oid = s.dbid\n\
             WHERE s.refclassid = 'pg_catalog.pg_authid'::pg_catalog.regclass AND s.refobjid = r.oid))\n\
           ORDER BY w.login, w.granted, r.rolname::text <> w.granted, r.rolname::text), '[]')\n\
         FROM k2_role_reach w JOIN pg_catalog.pg_roles r ON r.oid = w.id;",
        values = values.join(", "),
        logins = logins.iter().map(lit).collect::<Vec<_>>().join(", "),
    ))
}

fn reach(ops: &dyn SystemOps, cl: &Cluster, pairs: &[(&str, &str)], logins: &[&str]) -> Result<Vec<Reached>, OpsError> {
    let sql = reach_sql(pairs, logins)?;
    let out = su_psql(ops, cl, "postgres", &["-v", "ON_ERROR_STOP=1", "-tA"], Some(sql.as_bytes()))?;
    serde_json::from_str(out.trim())
        .map_err(|e| OpsError::Engine(format!("Postgres's answer about role memberships can't be read: {e}")))
}

/// Why a role reached from `row`'s login reaches past its database.
fn name_problem(r: &Reached, row: &DbRow, own: &K2Roles) -> Option<&'static str> {
    let role = r.role.as_str();
    if role.starts_with("pg_") {
        return Some("is one of Postgres's own roles, which act on the whole server");
    }
    if role.starts_with("k2_") {
        return Some("is one of the server's own roles");
    }
    // The Supabase layer's login's alone; the other two only through the
    // bind role or another role in between.
    let through_bind = r.granted != r.role || row.bind_role.as_deref().map(str::trim) == Some(r.granted.as_str());
    if role == "service_role" || (through_bind && ["anon", "authenticated"].contains(&role)) {
        return Some("is a role of the Supabase layer, which reaches every database that has it");
    }
    // A grant's role is how a workspace shares a database: fine when it is
    // recorded for this database's own workspace and held directly.
    let shared = r.granted == r.role && own.granted_to(&row.project_id, role);
    ((r.made_here && !shared) || own.made_by_an_agent(role)).then_some(concat!("is a role ", k2_core::product_name!(), " made for a database"))
}

fn problem(r: &Reached, row: &DbRow, own: &K2Roles) -> Option<&'static str> {
    if r.superuser {
        return Some("is a superuser");
    }
    if r.createrole {
        return Some("can make and change other roles (CREATEROLE)");
    }
    if r.replication {
        return Some("can copy the whole server (REPLICATION)");
    }
    if r.bypassrls {
        return Some("reads past row security (BYPASSRLS)");
    }
    name_problem(r, row, own)
}

/// "role x is a superuser", or "role x is a member of y, which is …".
fn said(granted: &str, role: &str, why: &str) -> String {
    if granted == role {
        format!("role {granted} {why}")
    } else {
        format!("role {granted} is a member of {role}, which {why}")
    }
}

/// The databases whose login holds a role that reaches past them, or whose
/// record names one, and what couldn't be checked. Changes
/// nothing.
pub(crate) fn held_by_databases(ops: &dyn SystemOps) -> (Vec<serde_json::Value>, Vec<String>) {
    let (mut held, mut unread) = (Vec::new(), Vec::new());
    let rows: Result<Vec<DbRow>, rusqlite::Error> = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.prepare(&format!("SELECT {DB_ROW_COLS} FROM sql_databases WHERE status != 'dropped' ORDER BY name"))
            .and_then(|mut s| {
                let rows = s.query_map([], db_row_from)?.collect();
                rows
            })
    };
    let (rows, own) = match (rows, K2Roles::load()) {
        (Ok(rows), Ok(own)) => (rows, own),
        (Err(e), _) => return (held, vec![format!("read the database records: {e}")]),
        (_, Err(e)) => return (held, vec![e.hint().to_string()]),
    };
    let mut by_cluster: Vec<(Cluster, Vec<&DbRow>)> = Vec::new();
    for row in &rows {
        match cluster_of(&row.name) {
            Ok(cl) => match by_cluster.iter_mut().find(|(c, _)| c.port == cl.port) {
                Some((_, on)) => on.push(row),
                None => by_cluster.push((cl, vec![row])),
            },
            Err(e) => unread.push(format!("{}: {}", row.name, e.hint())),
        }
    }
    for (cl, on) in &by_cluster {
        let logins: Vec<String> = on.iter().map(|row| agent_login_for(row)).collect();
        let recorded: Vec<(&str, &str)> = on
            .iter()
            .zip(&logins)
            .filter_map(|(row, login)| Some((login.as_str(), row.bind_role.as_deref()?.trim())))
            .filter(|(login, bind)| !bind.is_empty() && bind != login)
            .collect();
        let found = match reach(ops, cl, &recorded, &logins.iter().map(String::as_str).collect::<Vec<_>>()) {
            Ok(found) => found,
            Err(e) => {
                unread.push(format!("{}: {}", cl.label(), e.hint()));
                continue;
            }
        };
        for (row, login) in on.iter().zip(&logins) {
            let (mut seen, mut several): (Vec<&str>, Vec<&str>) = (Vec::new(), Vec::new());
            for r in found.iter().filter(|r| &r.login == login) {
                let Some(why) = problem(r, row, &own) else {
                    if r.databases.len() > 1 && !several.contains(&r.granted.as_str()) {
                        several.push(&r.granted);
                        let why = format!("has rights in {} databases ({})", r.databases.len(), r.databases.join(", "));
                        held.push(serde_json::json!({
                            "database": row.name,
                            "login": login,
                            "role": r.granted,
                            "recorded": row.bind_role.as_deref() == Some(r.granted.as_str()),
                            "databases": r.databases,
                            "problem": said(&r.granted, &r.role, &why),
                        }));
                    }
                    continue;
                };
                if seen.contains(&r.granted.as_str()) {
                    continue;
                }
                seen.push(&r.granted);
                held.push(serde_json::json!({
                    "database": row.name,
                    "login": login,
                    "role": r.granted,
                    "recorded": row.bind_role.as_deref() == Some(r.granted.as_str()),
                    "problem": said(&r.granted, &r.role, why),
                }));
            }
        }
    }
    (held, unread)
}

/// What `db doctor` says about [`held_by_databases`]; None when there is
/// nothing to say.
pub(crate) fn held_hint(held: &[serde_json::Value], unread: &[String]) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    let (several, held): (Vec<&serde_json::Value>, Vec<&serde_json::Value>) = held.iter().partition(|h| h["databases"].is_array());
    if !several.is_empty() {
        let each: Vec<String> = several.iter().map(|h| format!("{}: {}", h["database"].as_str().unwrap_or(""), h["problem"].as_str().unwrap_or(""))).collect();
        parts.push(format!(
            "bind roles with rights in more than one database ({}). That works and stays: whoever may act as such a role has its rights in each of those databases they can open, so a change to the role counts in all of them. \
             For a role of its own: {CLI_NAME} db bind --db <database> --role <new name>",
            each.join("; ")
        ));
    }
    if !held.is_empty() {
        let each: Vec<String> = held
            .iter()
            .map(|h| format!("{}: {}", h["database"].as_str().unwrap_or(""), h["problem"].as_str().unwrap_or("")))
            .collect();
        let (first_db, login, role) = (
            held[0]["database"].as_str().unwrap_or(""),
            held[0]["login"].as_str().unwrap_or(""),
            held[0]["role"].as_str().unwrap_or(""),
        );
        parts.push(format!(
            "logins that hold a role that reaches past their database ({}). They are left as they are. To take one away: \
             {CLI_NAME} db bind --db {first_db} --role {login}; if the doctor still lists it, also run, as the Postgres superuser, \
             REVOKE {} FROM {}",
            each.join("; "),
            pg_quote_ident(role),
            pg_quote_ident(login),
        ));
    }
    if !unread.is_empty() {
        parts.push(format!("bound roles not checked ({})", unread.join("; ")));
    }
    (!parts.is_empty()).then(|| parts.join(". "))
}
