//! The record of a grant, and where its rights are kept.
//!
//! A new grant's rights are on a role of its own ([`super::groups`]). One
//! whose rights are on the workspace's login is served from there, sessions and Apps alike, until a start has moved it
//! ([`super::groups::boot`]): however long that takes, nothing stops working.
//! It stays there for as long as something in the database depends on the
//! login itself ([`super::names`]).

use super::{default_agent_role, groups, now_secs, OpsError};
use std::collections::{BTreeMap, BTreeSet};

/// One `app_settings` row: `{database id: {workspace id: when its grant was
/// made}}`. A grant taken back and made again has another
/// time, so it isn't taken for a moved one.
const KEY: &str = "db_grants_moved_v1";
type Moved = BTreeMap<String, BTreeMap<String, i64>>;

fn read(conn: &rusqlite::Connection) -> rusqlite::Result<Moved> {
    use rusqlite::OptionalExtension as _;
    let had: Option<String> = conn.query_row("SELECT value FROM app_settings WHERE key = ?1", [KEY], |r| r.get(0)).optional()?;
    had.map_or(Ok(Moved::new()), |v| {
        serde_json::from_str(&v).map_err(|e| rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e)))
    })
}

fn made(conn: &rusqlite::Connection, database_id: &str) -> rusqlite::Result<BTreeMap<String, i64>> {
    conn.prepare("SELECT project_id, created_at FROM sql_grants WHERE database_id = ?1")?
        .query_map([database_id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect()
}

/// Grants Postgres has on their own roles whose record couldn't be written
/// after the move (`{workspace id: when its grant was made}`): a file of the
/// database's, read with the records until they have it ([`record`]).
fn pending_path(database_id: &str) -> std::path::PathBuf {
    k2_core::paths::k2_home().join("db").join(format!("grants-moved-{database_id}.json"))
}

fn pending(database_id: &str) -> BTreeMap<String, i64> {
    let p = pending_path(database_id);
    match std::fs::read_to_string(&p) {
        Ok(body) => serde_json::from_str(&body).unwrap_or_else(|e| {
            eprintln!("[db] {}: {e}", p.display());
            BTreeMap::new()
        }),
        Err(_) => BTreeMap::new(),
    }
}

/// Is there a [`pending`] file for the database?
pub(super) fn has_pending(database_id: &str) -> bool {
    pending_path(database_id).exists()
}

/// The workspaces whose grant on the database is on its own role.
pub(super) fn of(conn: &rusqlite::Connection, database_id: &str) -> Result<BTreeSet<String>, OpsError> {
    let run = || -> rusqlite::Result<BTreeSet<String>> {
        let mut moved = read(conn)?.remove(database_id).unwrap_or_default();
        moved.extend(pending(database_id));
        Ok(made(conn, database_id)?.into_iter().filter(|(p, at)| moved.get(p) == Some(at)).map(|(p, _)| p).collect())
    };
    run().map_err(|e| OpsError::Engine(format!("read {KEY}: {e}")))
}

/// The role that has the rights of `project_id`'s grant.
pub(super) fn role(conn: &rusqlite::Connection, database_id: &str, db: &str, project_id: &str) -> Result<String, OpsError> {
    Ok(if of(conn, database_id)?.contains(project_id) { groups::group_role(db, project_id) } else { default_agent_role(project_id) })
}

/// These grants, on record, are on their own role now. What is there of
/// grants that are gone is forgotten.
fn record_in(conn: &rusqlite::Connection, database_id: &str, projects: &[String]) -> rusqlite::Result<()> {
    let mut all = read(conn)?;
    let made = made(conn, database_id)?;
    let of = all.entry(database_id.to_string()).or_default();
    of.retain(|p, at| made.get(p) == Some(at));
    of.extend(made.into_iter().filter(|(p, _)| projects.contains(p)));
    all.retain(|_, v| !v.is_empty());
    let v = serde_json::to_string(&all).map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
    conn.execute("INSERT OR REPLACE INTO app_settings (key, value) VALUES (?1, ?2)", [KEY, &v]).map(|_| ())
}

/// [`record_in`], with the Apps of those workspaces on record with the
/// grant's role: both or neither. What a [`pending`] file holds goes in too,
/// and the file goes.
///
/// It is called once Postgres has the grants on their own roles: until the
/// records say so, a migration's rights would go to the logins alone and an
/// App on the grant's role would miss them. So it is tried a few times, and
/// if the records still can't be written the grants are kept in the pending
/// file, which every reading of the records reads too. Only when neither can
/// be written is it an error.
pub(super) fn record(row: &super::DbRow, projects: &[String]) -> Result<(), OpsError> {
    let mut last = String::new();
    for wait in [0u64, 50, 200, 500, 1000] {
        std::thread::sleep(std::time::Duration::from_millis(wait));
        match record_once(row, projects) {
            Ok(()) => {
                let p = pending_path(&row.id);
                if p.exists() {
                    if let Err(e) = std::fs::remove_file(&p) {
                        eprintln!("[db] {}: {e}", p.display());
                    }
                }
                return Ok(());
            }
            Err(e) => last = e,
        }
    }
    let keep = || -> Result<(), String> {
        let made = made(&k2_core::db::shared().lock(), &row.id).map_err(|e| e.to_string())?;
        let mut all = pending(&row.id);
        all.extend(made.into_iter().filter(|(p, _)| projects.contains(p)));
        let p = pending_path(&row.id);
        if let Some(dir) = p.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let tmp = p.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string(&all).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &p).map_err(|e| e.to_string())
    };
    match keep() {
        Ok(()) => {
            eprintln!("[db] {}: the records of the moved grants weren't written ({last}); kept beside them until they are", row.name);
            Ok(())
        }
        Err(e) => Err(OpsError::Engine(format!("record where the grants are: {last}; and the file beside the records: {e}"))),
    }
}

fn record_once(row: &super::DbRow, projects: &[String]) -> Result<(), String> {
    let kept = pending(&row.id);
    let h = k2_core::db::shared();
    let conn = h.lock();
    // Only a grant the file names as it is on record now: one taken back and
    // made again since has another time, and wasn't moved.
    let now = made(&conn, &row.id).map_err(|e| e.to_string())?;
    let had: Vec<String> = kept.into_iter().filter(|(p, at)| now.get(p) == Some(at)).map(|(p, _)| p).collect();
    let all: Vec<String> = projects.iter().chain(had.iter()).cloned().collect();
    let write = || -> rusqlite::Result<()> {
        for p in &all {
            conn.execute(
                "UPDATE app_db_connections SET inherit_from = ?1 WHERE database_name = ?2 AND inherit_from = ?3",
                rusqlite::params![groups::group_role(&row.name, p), row.name, default_agent_role(p)],
            )?;
        }
        record_in(&conn, &row.id, &all)
    };
    let run = || -> rusqlite::Result<()> {
        conn.execute_batch("SAVEPOINT k2_sql_moved")?;
        match write() {
            Ok(()) => conn.execute_batch("RELEASE SAVEPOINT k2_sql_moved"),
            Err(e) => {
                conn.execute_batch("ROLLBACK TO SAVEPOINT k2_sql_moved; RELEASE SAVEPOINT k2_sql_moved")?;
                Err(e)
            }
        }
    };
    run().map_err(|e| e.to_string())
}

pub(super) fn catalog_replace_grant(
    database_id: &str,
    project_id: &str,
    level: &str,
    can_manage: bool,
    sref: &str,
    relations: &[(String, String)],
) -> Result<(), OpsError> {
    let now = now_secs();
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute_batch("SAVEPOINT k2_sql_grant")
        .map_err(|e| OpsError::Engine(format!("catalog grant: {e}")))?;
    let had: i64 = conn
        .query_row("SELECT count(*) FROM sql_grants WHERE database_id = ?1 AND project_id = ?2", [database_id, project_id], |r| r.get(0))
        .map_err(|e| OpsError::Engine(format!("catalog grant: {e}")))?;
    let write = (|| -> Result<(), rusqlite::Error> {
        conn.execute(
            "INSERT INTO sql_grants (database_id, project_id, level, can_manage, created_at, updated_at, agent_secret_ref) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?6)
             ON CONFLICT (database_id, project_id) DO UPDATE SET \
               level = excluded.level, can_manage = excluded.can_manage, updated_at = excluded.updated_at, \
               agent_secret_ref = COALESCE(sql_grants.agent_secret_ref, excluded.agent_secret_ref)",
            rusqlite::params![
                database_id,
                project_id,
                level,
                if can_manage { 1 } else { 0 },
                now,
                sref
            ],
        )?;
        conn.execute(
            "DELETE FROM sql_grant_relations WHERE database_id = ?1 AND project_id = ?2",
            rusqlite::params![database_id, project_id],
        )?;
        for (i, (schema, name)) in relations.iter().enumerate() {
            conn.execute(
                "INSERT INTO sql_grant_relations \
                 (database_id, project_id, schema_name, relation_name, position) \
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                rusqlite::params![database_id, project_id, schema, name, i as i64],
            )?;
        }
        // A new grant is on its own role from the start.
        if had == 0 {
            record_in(&conn, database_id, &[project_id.to_string()])?;
        }
        Ok(())
    })();
    match write {
        Ok(()) => {
            conn.execute_batch("RELEASE SAVEPOINT k2_sql_grant")
                .map_err(|e| OpsError::Engine(format!("catalog grant: {e}")))?;
            Ok(())
        }
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK TO SAVEPOINT k2_sql_grant");
            let _ = conn.execute_batch("RELEASE SAVEPOINT k2_sql_grant");
            Err(OpsError::Engine(format!("catalog grant: {e}")))
        }
    }
}
