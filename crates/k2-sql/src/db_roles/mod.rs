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
//!   cluster, also not because of a later grant ([`sql::alone_guard`]).
//!
//! [`platform`] keeps `k2.platform_roles()`: which roles of a database are
//! K2's own.

pub mod access;
pub mod as_recorded;
pub mod list;
pub mod names;
pub mod password;
pub mod platform;
pub mod record;
pub mod rights;
pub mod rights_since;
pub mod routes;
pub mod settle;
pub mod snapshot;
pub mod sql;
pub mod steps;

#[cfg(test)]
mod aftermath_real_pg;
#[cfg(test)]
mod edges_real_pg;
// Puts a link in a dump's place, beside a Postgres server: Unix only.
#[cfg(unix)]
#[cfg(test)]
mod kept_real_pg;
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
            // The database's change lock ([`crate::switch::DbBusy::hold`]).
            O::NotReady(h) if h.starts_with(crate::switch::BUSY) => Self::failed("db_busy", hint),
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

/// A move just made `created` anew on `cl`: those that are this database's
/// get their marks, which nothing copies. A role that was there before under
/// the same name isn't in `created` and stays whose it is.
pub fn mark_moved(ops: &dyn crate::sysops::SystemOps, cl: &crate::cluster::Cluster, database_id: &str, created: &[String]) -> Result<(), StepError> {
    let roles = record::roles(database_id)?;
    let script: String = roles.iter().filter(|r| r.origin == "made" && created.contains(&r.pg_role)).map(|r| sql::mark_again(&r.pg_role, &r.id)).collect();
    if !script.is_empty() {
        crate::ops::su_psql(ops, cl, "postgres", &["-v", "ON_ERROR_STOP=1"], Some(script.as_bytes()))?;
    }
    Ok(())
}

/// Of `names`, roles on `cl` that have a name of this database's roles and
/// aren't them: a move would hand them its rights.
pub fn strangers(ops: &dyn crate::sysops::SystemOps, cl: &crate::cluster::Cluster, database_id: &str, names: &[String]) -> Result<Vec<String>, StepError> {
    let roles: Vec<record::Role> = record::roles(database_id)?.into_iter().filter(|r| r.origin == "made" && names.contains(&r.pg_role)).collect();
    if roles.is_empty() {
        return Ok(Vec::new());
    }
    let pairs: Vec<String> = roles.iter().map(|r| format!("({}, {})", crate::ops::pg_quote_literal(&r.pg_role), crate::ops::pg_quote_literal(&sql::mark(&r.id)))).collect();
    let got = sql::ask(
        ops,
        cl,
        "postgres",
        &format!(
            "SELECT 'k2other|' || r.rolname FROM pg_roles r JOIN (VALUES {}) v (name, mark) ON v.name = r.rolname WHERE shobj_description(r.oid, 'pg_authid') IS DISTINCT FROM v.mark ORDER BY 1;\n",
            pairs.join(", ")
        ),
    )?;
    Ok(sql::tagged(&got, "k2other").into_iter().map(|r| r.join("|")).collect())
}

/// Before the copy of `db` on `cl` opens for logins: may one of its roles
/// that skips row security enter another database there?
pub fn refuse_open_reach(ops: &dyn crate::sysops::SystemOps, cl: &crate::cluster::Cluster, database_id: &str, db: &str) -> Result<(), StepError> {
    let roles = record::roles(database_id)?;
    if roles.is_empty() {
        return Ok(());
    }
    let got = sql::ask(ops, cl, "postgres", &sql::reach_query(db, &sql::marked_names(&roles)))?;
    match sql::tagged(&got, "k2reach").into_iter().find(|r| r.len() == 2 && r[1] != "0") {
        Some(r) => Err(StepError::refused("cluster_open", format!("{} skips row security in {db} and could enter {} other database(s) on {} too. Take its bypass away first, or close those databases to it.", r[0], r[1], cl.label()))),
        None => Ok(()),
    }
}

/// What K2 grants these roles and the platform's own on `cl`, where a move
/// just restored the database: its dump leaves K2's functions out, so the
/// rights on them too, and the move compares them before it opens the copy.
pub fn rights_after_restore(ops: &dyn crate::sysops::SystemOps, cl: &crate::cluster::Cluster, database_id: &str, db: &str) -> Result<(), StepError> {
    let sql = crate::ops::k2_function_rights_sql(db, &record::roles(database_id)?);
    crate::ops::su_psql(ops, cl, db, &["-v", "ON_ERROR_STOP=1"], Some(sql.as_bytes()))?;
    Ok(())
}

/// After a way back between two Postgres versions: each login the agent
/// made gets, on `cl`, the password K5 keeps for it where Postgres has
/// another (one changed on the other version). A role that isn't on `cl`
/// is left out. Answers the ones that were set.
pub fn logins_again(ops: &dyn crate::sysops::SystemOps, cl: &crate::cluster::Cluster, database_id: &str, secrets: &dyn crate::secrets::SecretStore) -> Result<Vec<String>, StepError> {
    let mut set = Vec::new();
    for r in record::roles(database_id)?.into_iter().filter(|r| r.login && r.origin == "made") {
        let Some(sref) = r.verifier_ref.as_deref() else { continue };
        let Some(verifier) = secrets.resolve(sref).map_err(|e| StepError::failed("vault", format!("{}'s verifier can't be read: {e}", r.name)))? else { continue };
        // Read back, never sent: a statement with it could be logged.
        // Only ours: a role there of the name alone is left as it is.
        let q = format!(
            "SELECT 'k2pw|' || coalesce(a.rolpassword, '') FROM pg_authid a WHERE a.rolname = {} AND coalesce(shobj_description(a.oid, 'pg_authid'), '') = {};\n",
            crate::ops::pg_quote_literal(&r.pg_role),
            crate::ops::pg_quote_literal(&sql::mark(&r.id))
        );
        let have = sql::tagged(&sql::ask(ops, cl, "postgres", &q)?, "k2pw");
        let Some(have) = have.first().map(|v| v.join("|")) else { continue };
        if have == verifier {
            continue;
        }
        let body = sql::mark_guard([(r.pg_role.as_str(), r.id.as_str())].into_iter()) + &sql::password(&r.pg_role, &verifier);
        sql::run(ops, cl, "postgres", std::slice::from_ref(&r.pg_role), &body, false, None)
            .map_err(|f| StepError::failed("postgres", format!("{}'s password couldn't be set on {}: {f:?}", r.name, cl.label())))?;
        set.push(r.name);
    }
    Ok(set)
}

/// Before a move: the roles the agent made that are on `to` already, with
/// its mark, and differ there from `from` (a password, login or connection
/// limit changed after an earlier way back). Unless `dry_run`, each gets on
/// `to` what it has on `from`, so the move finds them the same. Answers
/// their real names.
pub fn roles_in_line(
    ops: &dyn crate::sysops::SystemOps,
    from: &crate::cluster::Cluster,
    to: &crate::cluster::Cluster,
    database_id: &str,
    dry_run: bool,
) -> Result<Vec<String>, StepError> {
    let roles: Vec<record::Role> = record::roles(database_id)?.into_iter().filter(|r| r.origin == "made").collect();
    if roles.is_empty() {
        return Ok(Vec::new());
    }
    let names: Vec<String> = roles.iter().map(|r| r.pg_role.clone()).collect();
    // Read back, never sent: a statement with a verifier could be logged.
    let q = format!(
        "SELECT 'k2auth|' || a.rolname || '|' || a.rolcanlogin::text || '|' || a.rolconnlimit || '|' || coalesce(shobj_description(a.oid, 'pg_authid'), '') || '|' || coalesce(a.rolpassword, '') \
         FROM pg_authid a WHERE a.rolname = ANY ({});\n",
        sql::names_array(&names)
    );
    let read = |cl: &crate::cluster::Cluster| -> Result<std::collections::BTreeMap<String, Vec<String>>, StepError> {
        Ok(sql::tagged(&sql::ask(ops, cl, "postgres", &q)?, "k2auth").into_iter().filter(|r| r.len() >= 5).map(|r| (r[0].clone(), r[1..].to_vec())).collect())
    };
    let (src, dst) = (read(from)?, read(to)?);
    let mut out = Vec::new();
    for r in &roles {
        let (Some(s), Some(d)) = (src.get(&r.pg_role), dst.get(&r.pg_role)) else { continue };
        // [login, limit, mark, password...]: the password may hold no `|`,
        // but is joined back to be sure.
        let (s_pw, d_pw) = (s[3..].join("|"), d[3..].join("|"));
        if d[2] != sql::mark(&r.id) || s[2] != sql::mark(&r.id) || (s[0] == d[0] && s[1] == d[1] && s_pw == d_pw) {
            continue;
        }
        out.push(r.pg_role.clone());
        if dry_run {
            continue;
        }
        let it = crate::ops::pg_quote_ident(&r.pg_role);
        let limit: i64 = s[1].parse().map_err(|_| StepError::failed("postgres", format!("{}'s connection limit can't be read", r.name)))?;
        let mut body = sql::mark_guard([(r.pg_role.as_str(), r.id.as_str())].into_iter());
        body.push_str(&format!("ALTER ROLE {it} {} CONNECTION LIMIT {limit};\n", if s[0] == "true" { "LOGIN" } else { "NOLOGIN" }));
        body.push_str(&if s_pw.is_empty() { format!("ALTER ROLE {it} PASSWORD NULL;\n") } else { sql::password(&r.pg_role, &s_pw) });
        sql::run(ops, to, "postgres", std::slice::from_ref(&r.pg_role), &body, false, None)
            .map_err(|f| StepError::failed("postgres", format!("{} couldn't be set the same on {}: {f:?}", r.name, to.label())))?;
    }
    Ok(out)
}

/// The logins of a database an agent made: their passwords are its, so a
/// database doesn't change hands while there are any. Also one K2 is still
/// finding out about: it may be in Postgres.
pub fn recorded_logins(database_id: &str) -> Result<Vec<String>, StepError> {
    Ok(record::roles(database_id)?.into_iter().filter(|r| r.login).map(|r| r.name).collect())
}

/// [`recorded_logins`] of the live database `name` of a workspace.
pub fn logins_of(owner: &str, name: &str) -> Result<Vec<String>, StepError> {
    record::database_of(owner, name)?.map_or(Ok(Vec::new()), |id| recorded_logins(&id))
}

/// Why the database `name` of `owner` can't go to another workspace now, if
/// it can't.
pub fn handover_refusal(owner: &str, name: &str) -> Result<Option<String>, String> {
    let logins = logins_of(owner, name).map_err(|e| e.hint)?;
    Ok((!logins.is_empty()).then(|| handover_words(name, &logins)))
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
pub fn move_stoppers(database_id: &str) -> Result<Vec<String>, StepError> {
    Ok(record::roles(database_id)?.into_iter().filter(|r| r.owner || r.bypass_rls).map(|r| r.name).collect())
}
