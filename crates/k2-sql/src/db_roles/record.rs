//! What K2 knows about the roles of a database, in its own records (tables
//! of migration 0364): the roles an agent made, who is a member of what, the
//! time limits of App logins, and one row per privileged step.
//!
//! The rule of [`begin`]: a step that can't be written down doesn't run.

use super::StepError;
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// Steps stay this long after their database is gone.
const KEEP_AFTER_DROP: i64 = 90 * 86_400;

/// Time limits by the name an agent gives them (`statement`, …).
pub type Timeouts = BTreeMap<String, String>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Role {
    pub id: String,
    pub database_id: String,
    /// The agent's short name.
    pub name: String,
    /// The name in Postgres.
    pub pg_role: String,
    pub origin: String,
    pub exact_name: bool,
    pub owner: bool,
    pub login: bool,
    pub bypass_rls: bool,
    pub set_principal: bool,
    pub connection_limit: Option<u32>,
    pub timeouts: Timeouts,
    pub vault_name: Option<String>,
    pub verifier_ref: Option<String>,
    pub state: String,
    pub created_by: String,
}

impl Role {
    pub fn ready(&self) -> bool {
        self.state == "ready"
    }
    /// Its real name with the mark it carries.
    pub fn marked(&self) -> k2_root_proto::k2_db::MarkedRole {
        k2_root_proto::k2_db::MarkedRole { role: self.pg_role.clone(), mark: super::sql::mark(&self.id) }
    }
    /// Only to grant things to: no login, no bypass, not the owner.
    pub fn plain(&self) -> bool {
        !self.owner && !self.login && !self.bypass_rls
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    pub role: String,
    pub member: String,
    pub member_label: String,
    pub inherit: bool,
    pub can_set: bool,
}

/// One step as it is written down before it runs.
#[derive(Debug, Clone)]
pub struct NewStep<'a> {
    pub database_id: &'a str,
    pub database_name: &'a str,
    pub project_id: &'a str,
    pub actor: &'a str,
    pub operation: &'a str,
    pub role: Option<&'a str>,
    pub detail: Value,
    pub dry_run: bool,
}

/// How a step ended.
#[derive(Debug, Clone, Default)]
pub struct Outcome {
    pub outcome: &'static str,
    pub sqlstate: Option<String>,
    pub before_hash: Option<String>,
    pub after_hash: Option<String>,
    pub change_count: Option<i64>,
    pub changes: Vec<String>,
    pub settled: bool,
}

const COLS: &str = "id, database_id, name, pg_role, origin, exact_name, is_owner, can_login, bypass_rls, set_principal, \
     connection_limit, timeouts, vault_name, verifier_ref, state, created_by";

fn role_from(r: &Row<'_>) -> rusqlite::Result<Role> {
    let timeouts: String = r.get(11)?;
    Ok(Role {
        id: r.get(0)?,
        database_id: r.get(1)?,
        name: r.get(2)?,
        pg_role: r.get(3)?,
        origin: r.get(4)?,
        exact_name: r.get::<_, i64>(5)? != 0,
        owner: r.get::<_, i64>(6)? != 0,
        login: r.get::<_, i64>(7)? != 0,
        bypass_rls: r.get::<_, i64>(8)? != 0,
        set_principal: r.get::<_, i64>(9)? != 0,
        connection_limit: r.get::<_, Option<i64>>(10)?.map(|n| n.max(0) as u32),
        timeouts: serde_json::from_str(&timeouts).map_err(|e| rusqlite::Error::FromSqlConversionFailure(11, rusqlite::types::Type::Text, Box::new(e)))?,
        vault_name: r.get(12)?,
        verifier_ref: r.get(13)?,
        state: r.get(14)?,
        created_by: r.get(15)?,
    })
}

fn kept(e: rusqlite::Error) -> StepError {
    StepError::failed("record_failed", format!("{} couldn't read or write its own record of this database's roles: {e}", k2_core::brand::PRODUCT_NAME))
}

pub fn with<T>(f: impl FnOnce(&Connection) -> rusqlite::Result<T>) -> Result<T, StepError> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    f(&conn).map_err(kept)
}

pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// The roles of a database that aren't dropped, in the order they were made.
pub fn roles_in(conn: &Connection, database_id: &str) -> rusqlite::Result<Vec<Role>> {
    conn.prepare(&format!("SELECT {COLS} FROM db_roles WHERE database_id = ?1 AND state <> 'dropped' ORDER BY created_at, name"))?
        .query_map([database_id], role_from)?
        .collect()
}

pub fn roles(database_id: &str) -> Result<Vec<Role>, StepError> {
    with(|c| roles_in(c, database_id))
}

/// The roles an agent made that aren't dropped (of one database, or of
/// all), each as its name in Postgres and the mark it carries: what K2's
/// "is this role K2's, or the database's own" goes by, with both the name and
/// the mark. None where this server has no such record yet.
pub fn marked(database_id: Option<&str>) -> Result<Vec<(String, String)>, StepError> {
    with(|c| {
        if c.query_row("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'db_roles'", [], |_| Ok(())).optional()?.is_none() {
            return Ok(Vec::new());
        }
        c.prepare("SELECT pg_role, id FROM db_roles WHERE state <> 'dropped' AND (?1 IS NULL OR database_id = ?1) ORDER BY created_at, name")?
            .query_map([database_id], |r| Ok((r.get::<_, String>(0)?, super::sql::mark(&r.get::<_, String>(1)?))))?
            .collect()
    })
}

/// The memberships an agent gave in a database's roles that aren't dropped,
/// as `(member, role)` by real names: what K2's own passes keep. None where
/// this server has no such record yet.
pub fn joined(database_id: &str) -> Result<Vec<(String, String)>, StepError> {
    with(|c| {
        if c.query_row("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'db_role_members'", [], |_| Ok(())).optional()?.is_none() {
            return Ok(Vec::new());
        }
        c.prepare(
            "SELECT m.member, m.role FROM db_role_members m WHERE m.database_id = ?1 \
             AND EXISTS (SELECT 1 FROM db_roles r WHERE r.database_id = m.database_id AND r.pg_role = m.role AND r.state <> 'dropped') ORDER BY m.role, m.member",
        )?
        .query_map([database_id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect()
    })
}

/// The live database of this Postgres name that K2 works on: the newest, as
/// [`crate::cluster::for_db`] picks it. Only for a caller that has no id:
/// two workspaces may each have one of the name, on clusters of their own.
pub fn database_of_name(db_name: &str) -> Result<Option<String>, StepError> {
    with(|c| c.query_row("SELECT id FROM sql_databases WHERE name = ?1 AND status <> 'dropped' ORDER BY created_at DESC LIMIT 1", [db_name], |r| r.get(0)).optional())
}

/// [`database_of_name`] in a test, where there is one.
#[cfg(test)]
pub fn id_of(db_name: &str) -> String {
    database_of_name(db_name).expect("the record").expect("a database of the name")
}

/// The live database `name` of a workspace.
pub fn database_of(project_id: &str, name: &str) -> Result<Option<String>, StepError> {
    with(|c| c.query_row("SELECT id FROM sql_databases WHERE name = ?1 AND project_id = ?2 AND status = 'active'", [name, project_id], |r| r.get(0)).optional())
}

pub fn role(database_id: &str, name: &str) -> Result<Option<Role>, StepError> {
    with(|c| {
        c.query_row(
            &format!("SELECT {COLS} FROM db_roles WHERE database_id = ?1 AND name = ?2 AND state <> 'dropped'"),
            params![database_id, name],
            role_from,
        )
        .optional()
    })
}

/// Every database that has a role of this Postgres name in K2's records:
/// its id, name and workspace.
pub fn holders_of(pg_role: &str) -> Result<Vec<(String, String, String)>, StepError> {
    with(|c| {
        c.prepare(
            "SELECT d.id, d.name, d.project_id FROM db_roles r JOIN sql_databases d ON d.id = r.database_id \
             WHERE r.pg_role = ?1 AND r.state <> 'dropped' AND d.status <> 'dropped' ORDER BY d.name",
        )?
        .query_map([pg_role], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect()
    })
}

/// The roles an agent made and dropped, in a database that is still there.
pub fn dropped(database_id: &str) -> Result<Vec<Role>, StepError> {
    with(|c| {
        c.prepare(&format!("SELECT {COLS} FROM db_roles WHERE database_id = ?1 AND state = 'dropped' AND origin = 'made' ORDER BY updated_at, name"))?
            .query_map([database_id], role_from)?
            .collect()
    })
}

/// Every `db role leave` that was done: the role and the member as the agent
/// called them, and the member's real names.
pub fn leaves(database_id: &str) -> Result<Vec<(String, String, Vec<String>)>, StepError> {
    with(|c| {
        c.prepare(
            "SELECT role, coalesce(json_extract(detail, '$.member'), ''), coalesce(json_extract(detail, '$.memberRealNames'), '[]') FROM db_admin_steps \
             WHERE database_id = ?1 AND operation = 'role.leave' AND outcome = 'done' AND dry_run = 0 AND role IS NOT NULL ORDER BY seq",
        )?
        .query_map([database_id], |r| {
            let names: String = r.get(2)?;
            let names = serde_json::from_str(&names).map_err(|e| rusqlite::Error::FromSqlConversionFailure(2, rusqlite::types::Type::Text, Box::new(e)))?;
            Ok((r.get(0)?, r.get(1)?, names))
        })?
        .collect()
    })
}

/// Every step that asked for rights on tables and was done, oldest first:
/// the role, when, which step, and what.
pub fn rights_asked(database_id: &str) -> Result<Vec<(String, i64, String, super::rights::Want)>, StepError> {
    with(|c| {
        c.prepare(
            "SELECT role, at, operation, coalesce(json_extract(detail, '$.tables'), '{}') FROM db_admin_steps \
             WHERE database_id = ?1 AND operation IN ('role.add', 'role.set') AND outcome = 'done' AND dry_run = 0 AND role IS NOT NULL ORDER BY seq",
        )?
        .query_map([database_id], |r| {
            let v: Value = serde_json::from_str(&r.get::<_, String>(3)?).map_err(|e| rusqlite::Error::FromSqlConversionFailure(3, rusqlite::types::Type::Text, Box::new(e)))?;
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, super::rights::Want::from_json(&v)))
        })?
        .collect()
    })
}

pub fn members(database_id: &str) -> Result<Vec<Member>, StepError> {
    with(|c| {
        c.prepare("SELECT role, member, member_label, inherit, can_set FROM db_role_members WHERE database_id = ?1 ORDER BY role, member")?
            .query_map([database_id], |r| {
                Ok(Member {
                    role: r.get(0)?,
                    member: r.get(1)?,
                    member_label: r.get(2)?,
                    inherit: r.get::<_, i64>(3)? != 0,
                    can_set: r.get::<_, i64>(4)? != 0,
                })
            })?
            .collect()
    })
}

pub fn put_member(database_id: &str, m: &Member) -> Result<(), StepError> {
    with(|c| {
        c.execute(
            "INSERT INTO db_role_members (database_id, role, member, member_label, inherit, can_set, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) \
             ON CONFLICT (database_id, role, member) DO UPDATE SET member_label = excluded.member_label, inherit = excluded.inherit, can_set = excluded.can_set",
            params![database_id, m.role, m.member, m.member_label, m.inherit as i64, m.can_set as i64, now()],
        )
        .map(|_| ())
    })
}

pub fn forget_member(database_id: &str, role: &str, member: &str) -> Result<(), StepError> {
    with(|c| {
        c.execute("DELETE FROM db_role_members WHERE database_id = ?1 AND role = ?2 AND member = ?3", params![database_id, role, member]).map(|_| ())
    })
}

/// A new role, `making`. The unique indexes refuse a second one of the same
/// name, and a second owner role, whatever the caller checked before.
pub fn insert(r: &Role) -> Result<(), StepError> {
    with(|c| {
        c.execute(
            "INSERT INTO db_roles (id, database_id, name, pg_role, origin, exact_name, is_owner, can_login, bypass_rls, set_principal, \
             connection_limit, timeouts, vault_name, verifier_ref, state, created_by, created_at, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?17)",
            params![
                r.id,
                r.database_id,
                r.name,
                r.pg_role,
                r.origin,
                r.exact_name as i64,
                r.owner as i64,
                r.login as i64,
                r.bypass_rls as i64,
                r.set_principal as i64,
                r.connection_limit,
                json!(r.timeouts).to_string(),
                r.vault_name,
                r.verifier_ref,
                r.state,
                r.created_by,
                now()
            ],
        )
        .map(|_| ())
    })
}

/// Everything that can change about a role, as it is now.
pub fn update(r: &Role) -> Result<(), StepError> {
    with(|c| {
        c.execute(
            "UPDATE db_roles SET can_login = ?2, bypass_rls = ?3, set_principal = ?4, connection_limit = ?5, timeouts = ?6, \
             vault_name = ?7, verifier_ref = ?8, state = ?9, updated_at = ?10 WHERE id = ?1",
            params![
                r.id,
                r.login as i64,
                r.bypass_rls as i64,
                r.set_principal as i64,
                r.connection_limit,
                json!(r.timeouts).to_string(),
                r.vault_name,
                r.verifier_ref,
                r.state,
                now()
            ],
        )
        .map(|_| ())
    })
}

/// A role that was never made: its row goes.
pub fn delete(id: &str) -> Result<(), StepError> {
    with(|c| c.execute("DELETE FROM db_roles WHERE id = ?1", [id]).map(|_| ()))
}

/// A dropped role keeps its row (its steps name it); its memberships go.
pub fn mark_dropped(r: &Role) -> Result<(), StepError> {
    with(|c| {
        c.execute("DELETE FROM db_role_members WHERE database_id = ?1 AND (role = ?2 OR member = ?2)", params![r.database_id, r.pg_role])?;
        c.execute("UPDATE db_roles SET state = 'dropped', verifier_ref = NULL, updated_at = ?2 WHERE id = ?1", params![r.id, now()]).map(|_| ())
    })
}

pub fn app_timeouts(database_id: &str, app: &str) -> Result<Timeouts, StepError> {
    let s: Option<String> = with(|c| {
        c.query_row("SELECT timeouts FROM db_app_timeouts WHERE database_id = ?1 AND app_id = ?2", params![database_id, app], |r| r.get(0)).optional()
    })?;
    match s {
        None => Ok(Timeouts::new()),
        Some(s) => serde_json::from_str(&s).map_err(|e| StepError::failed("record_failed", format!("the kept time limits of {app} can't be read: {e}"))),
    }
}

pub fn put_app_timeouts(database_id: &str, app: &str, t: &Timeouts) -> Result<(), StepError> {
    with(|c| {
        if t.is_empty() {
            return c.execute("DELETE FROM db_app_timeouts WHERE database_id = ?1 AND app_id = ?2", params![database_id, app]).map(|_| ());
        }
        c.execute(
            "INSERT INTO db_app_timeouts (database_id, app_id, timeouts, updated_at) VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT (database_id, app_id) DO UPDATE SET timeouts = excluded.timeouts, updated_at = excluded.updated_at",
            params![database_id, app, json!(t).to_string(), now()],
        )
        .map(|_| ())
    })
}

// ── K2's own roles, as last listed ───────────────────────────────────

pub fn platform(database_id: &str) -> Result<Vec<(String, String)>, StepError> {
    with(|c| {
        c.prepare("SELECT role, kind FROM db_platform_roles WHERE database_id = ?1 ORDER BY role")?
            .query_map([database_id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect()
    })
}

pub fn put_platform(database_id: &str, now_list: &[(String, String)]) -> Result<(), StepError> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let tx = conn.unchecked_transaction().map_err(kept)?;
    tx.execute("DELETE FROM db_platform_roles WHERE database_id = ?1", [database_id]).map_err(kept)?;
    for (role, kind) in now_list {
        tx.execute("INSERT INTO db_platform_roles (database_id, role, kind) VALUES (?1, ?2, ?3)", params![database_id, role, kind]).map_err(kept)?;
    }
    tx.commit().map_err(kept)
}

// ── steps ────────────────────────────────────────────────────────────

/// Write a step down before it runs. `Err`: it must not run.
pub fn begin(s: &NewStep<'_>) -> Result<String, StepError> {
    write_step(s, None).map_err(|e| StepError::failed("record_failed", format!("{} Nothing was changed: a step that can't be written down doesn't run.", e.hint)))
}

fn write_step(s: &NewStep<'_>, ended: Option<&str>) -> Result<String, StepError> {
    let id = format!("st_{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
    with(|c| {
        c.execute(
            "INSERT INTO db_admin_steps (id, seq, at, database_id, database_name, project_id, actor, operation, role, detail, dry_run, outcome, finished_at) \
             VALUES (?1, (SELECT coalesce(max(seq), 0) + 1 FROM db_admin_steps), ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, coalesce(?11, 'running'), CASE WHEN ?11 IS NULL THEN NULL ELSE ?2 END)",
            params![id, now(), s.database_id, s.database_name, s.project_id, s.actor, s.operation, s.role, s.detail.to_string(), s.dry_run as i64, ended],
        )
        .map(|_| ())
    })?;
    Ok(id)
}

pub fn finish(id: &str, o: &Outcome) -> Result<(), StepError> {
    with(|c| {
        c.execute(
            "UPDATE db_admin_steps SET finished_at = ?2, outcome = ?3, sqlstate = ?4, before_hash = ?5, after_hash = ?6, change_count = ?7, \
             changes = ?8, settled = ?9 WHERE id = ?1",
            params![
                id,
                now(),
                o.outcome,
                o.sqlstate,
                o.before_hash,
                o.after_hash,
                o.change_count,
                json!(o.changes).to_string(),
                o.settled as i64
            ],
        )
        .map(|_| ())
    })
}

/// One thing that happened on its own (a change of K2's own roles): never
/// open, so nothing ever settles it.
pub fn note(database_id: &str, database_name: &str, project_id: &str, operation: &str, role: &str, detail: Value) -> Result<(), StepError> {
    let s = NewStep { database_id, database_name, project_id, actor: "system", operation, role: Some(role), detail, dry_run: false };
    write_step(&s, Some("done")).map(|_| ())
}

/// The steps this process is in the middle of: running, not cut off.
fn in_flight() -> std::sync::MutexGuard<'static, std::collections::HashSet<String>> {
    static S: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<String>>> = std::sync::OnceLock::new();
    S.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

/// Marks a step as running for as long as it is held. One that is still open
/// when this is gone was cut off, whoever began it.
#[derive(Debug)]
pub struct Running(String);

impl Running {
    pub fn new(step: &str) -> Self {
        in_flight().insert(step.to_string());
        Self(step.to_string())
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        in_flight().remove(&self.0);
    }
}

/// A step whose end K2 never heard (it stopped in the middle).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Open {
    pub id: String,
    pub database_id: String,
    pub database_name: String,
    pub operation: String,
    pub role: Option<String>,
    pub dry_run: bool,
}

/// The open steps that nothing is running any more.
pub fn cut_off() -> Result<Vec<Open>, StepError> {
    let open = open_steps()?;
    let running = in_flight();
    Ok(open.into_iter().filter(|s| !running.contains(&s.id)).collect())
}

/// Every open step, also one that is running right now.
pub fn open_steps() -> Result<Vec<Open>, StepError> {
    with(|c| {
        c.prepare("SELECT id, database_id, database_name, operation, role, dry_run FROM db_admin_steps WHERE outcome = 'running' ORDER BY seq")?
            .query_map([], |r| {
                Ok(Open {
                    id: r.get(0)?,
                    database_id: r.get(1)?,
                    database_name: r.get(2)?,
                    operation: r.get(3)?,
                    role: r.get(4)?,
                    dry_run: r.get::<_, i64>(5)? != 0,
                })
            })?
            .collect()
    })
}

/// The steps of a database, newest first.
pub fn history(database_id: &str, limit: u32) -> Result<Vec<Value>, StepError> {
    with(|c| {
        c.prepare(
            "SELECT id, at, finished_at, actor, operation, role, detail, dry_run, outcome, settled, sqlstate, approved_by, before_hash, after_hash, \
             change_count, changes, file_name, file_sha256 FROM db_admin_steps WHERE database_id = ?1 ORDER BY seq DESC LIMIT ?2",
        )?
        .query_map(params![database_id, limit], |r| {
            let parsed = |s: Option<String>, empty: Value| s.and_then(|s| serde_json::from_str::<Value>(&s).ok()).unwrap_or(empty);
            Ok(json!({
                "id": r.get::<_, String>(0)?,
                "at": r.get::<_, i64>(1)?,
                "finishedAt": r.get::<_, Option<i64>>(2)?,
                "actor": r.get::<_, String>(3)?,
                "operation": r.get::<_, String>(4)?,
                "role": r.get::<_, Option<String>>(5)?,
                "detail": parsed(r.get(6)?, json!({})),
                "dryRun": r.get::<_, i64>(7)? != 0,
                "outcome": r.get::<_, String>(8)?,
                "settled": r.get::<_, i64>(9)? != 0,
                "sqlstate": r.get::<_, Option<String>>(10)?,
                "approvedBy": r.get::<_, Option<String>>(11)?,
                "before": r.get::<_, Option<String>>(12)?,
                "after": r.get::<_, Option<String>>(13)?,
                "changeCount": r.get::<_, Option<i64>>(14)?,
                "changes": parsed(r.get(15)?, json!([])),
                "file": r.get::<_, Option<String>>(16)?,
                "sha256": r.get::<_, Option<String>>(17)?,
            }))
        })?
        .collect()
    })
}

/// The database is gone: so are its roles and their memberships. Its steps
/// stay for 90 days ([`prune`]).
pub fn database_dropped(database_id: &str) -> Result<(), StepError> {
    with(|c| {
        c.execute("UPDATE db_roles SET state = 'dropped', verifier_ref = NULL, updated_at = ?2 WHERE database_id = ?1 AND state <> 'dropped'", params![database_id, now()])?;
        c.execute("DELETE FROM db_role_members WHERE database_id = ?1", [database_id])?;
        c.execute("DELETE FROM db_app_timeouts WHERE database_id = ?1", [database_id])?;
        c.execute("DELETE FROM db_platform_roles WHERE database_id = ?1", [database_id]).map(|_| ())
    })
}

/// Steps and dropped roles of databases gone for more than 90 days.
pub fn prune() -> Result<usize, StepError> {
    let before = now() - KEEP_AFTER_DROP;
    with(|c| {
        let gone = "(SELECT id FROM sql_databases WHERE status = 'dropped' AND dropped_at IS NOT NULL AND dropped_at < ?1)";
        let n = c.execute(&format!("DELETE FROM db_admin_steps WHERE database_id IN {gone}"), [before])?;
        c.execute(&format!("DELETE FROM db_roles WHERE state = 'dropped' AND database_id IN {gone}"), [before])?;
        Ok(n)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn role(db: &str, name: &str) -> Role {
        Role {
            id: uuid::Uuid::new_v4().to_string(),
            database_id: db.into(),
            name: name.into(),
            pg_role: format!("jobs__{name}"),
            origin: "made".into(),
            exact_name: false,
            owner: false,
            login: false,
            bypass_rls: false,
            set_principal: false,
            connection_limit: None,
            timeouts: Timeouts::new(),
            vault_name: None,
            verifier_ref: None,
            state: "making".into(),
            created_by: "person".into(),
        }
    }

    #[test]
    fn a_role_keeps_what_it_may_do_and_its_name_is_free_again_after_a_drop() {
        let _g = crate::sql_server_test_lock();
        k2_core::db::init_for_tests();
        let db = uuid::Uuid::new_v4().to_string();
        let mut r = role(&db, "loader");
        insert(&r).expect("insert");
        assert!(insert(&role(&db, "loader")).is_err(), "one role of a name");
        r.login = true;
        r.bypass_rls = true;
        r.connection_limit = Some(7);
        r.timeouts.insert("statement".into(), "30s".into());
        r.vault_name = Some("LOADER_DATABASE_URL".into());
        r.state = "ready".into();
        update(&r).expect("update");
        assert_eq!(super::role(&db, "loader").unwrap().as_ref(), Some(&r));
        put_member(&db, &Member { role: "jobs__marker".into(), member: r.pg_role.clone(), member_label: "loader".into(), inherit: true, can_set: false }).unwrap();
        assert_eq!(members(&db).unwrap().len(), 1);
        mark_dropped(&r).unwrap();
        assert!(super::role(&db, "loader").unwrap().is_none() && members(&db).unwrap().is_empty());
        insert(&role(&db, "loader")).expect("the name is free again");
    }

    #[test]
    fn a_database_has_one_owner_role() {
        let _g = crate::sql_server_test_lock();
        k2_core::db::init_for_tests();
        let db = uuid::Uuid::new_v4().to_string();
        insert(&Role { owner: true, ..role(&db, "owner") }).unwrap();
        assert!(insert(&Role { owner: true, ..role(&db, "owner2") }).is_err());
        insert(&Role { owner: true, ..role(&uuid::Uuid::new_v4().to_string(), "owner") }).expect("another database");
    }

    #[test]
    fn a_step_is_open_until_it_is_finished_and_the_newest_comes_first() {
        let _g = crate::sql_server_test_lock();
        k2_core::db::init_for_tests();
        let db = uuid::Uuid::new_v4().to_string();
        let new = |op: &'static str| NewStep {
            database_id: &db,
            database_name: "jobs",
            project_id: "w1",
            actor: "person",
            operation: op,
            role: Some("loader"),
            detail: json!({"login": true}),
            dry_run: false,
        };
        let a = begin(&new("role.add")).unwrap();
        let b = begin(&new("role.password")).unwrap();
        assert!(open_steps().unwrap().iter().any(|o| o.id == a && o.role.as_deref() == Some("loader")));
        finish(&a, &Outcome { outcome: "done", changes: vec!["+ role jobs__loader".into()], change_count: Some(1), ..Outcome::default() }).unwrap();
        let open: Vec<String> = open_steps().unwrap().into_iter().filter(|o| o.database_id == db).map(|o| o.id).collect();
        assert_eq!(open.iter().collect::<Vec<_>>(), [&b]);
        let h = history(&db, 10).unwrap();
        assert_eq!((h[0]["id"].as_str(), h[1]["id"].as_str()), (Some(b.as_str()), Some(a.as_str())));
        assert_eq!(h[1]["changes"], json!(["+ role jobs__loader"]));
        assert_eq!(h[0]["outcome"], "running");
    }
}
