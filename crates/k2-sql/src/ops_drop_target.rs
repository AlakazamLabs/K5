//! Which database a verb without `--db` is for, and what `db drop` refuses.
//!
//! One that is only shared with the workspace is never it. A drop can't be
//! undone, so without a name it takes the workspace's only database and
//! never picks one of several, and it waits until no App uses the database.

use super::{cluster, db_row_from, pg_quote_ident, pg_quote_literal, su_psql, target_row, DbRow, OpsError, SystemOps, DB_ROW_COLS};
use k2_core::brand::CLI_NAME;

fn unread(e: rusqlite::Error) -> OpsError {
    OpsError::Engine(format!("read the database records: {e}"))
}

/// The database `db` names; without a name, the workspace's only one.
pub(super) fn to_drop(project_id: &str, db: Option<&str>) -> Result<DbRow, OpsError> {
    if db.is_some_and(|s| !s.trim().is_empty()) {
        return target_row(project_id, db);
    }
    let mut own = own_rows(project_id)?;
    match own.len() {
        0 => Err(none_of_its_own(project_id)),
        1 => Ok(own.remove(0).0),
        n => {
            let lines: String = own
                .iter()
                .map(|(row, id)| format!("\n  {CLI_NAME} db drop --db {} --yes{}", row.name, id.as_deref().map(made_with).unwrap_or_default()))
                .collect();
            Err(OpsError::Usage(format!("this workspace has {n} databases and a drop can't be undone, so name the one to drop. Nothing was dropped. One of:{lines}")))
        }
    }
}

/// `now` is what a second look found, once the turn came. Another one than
/// `row` stops the drop: nothing is dropped, and the answer says to look.
pub(super) fn still(row: &DbRow, now: DbRow) -> Result<(), OpsError> {
    if now.id == row.id {
        return Ok(());
    }
    Err(OpsError::NotReady(format!("the workspace's databases changed while {} was about to be dropped, so nothing was dropped: '{CLI_NAME} db list' shows them", row.name)))
}

/// An `--id` is any text: only a plain one is printed beside a command.
fn made_with(id: &str) -> String {
    if id.bytes().all(|b| b.is_ascii_graphic()) {
        format!("   (made with --id {id})")
    } else {
        String::new()
    }
}

/// The live databases the workspace owns (not the test one), oldest first,
/// each with its `--id`.
fn own_rows(project_id: &str) -> Result<Vec<(DbRow, Option<String>)>, OpsError> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let mut st = conn
        .prepare(&format!("SELECT {DB_ROW_COLS}, client_id FROM sql_databases WHERE project_id = ?1 AND status = 'active' ORDER BY created_at, rowid"))
        .map_err(unread)?;
    let rows = st.query_map([project_id], |r| Ok((db_row_from(r)?, r.get("client_id")?))).map_err(unread)?;
    rows.collect::<rusqlite::Result<_>>().map_err(unread)
}

/// The workspace owns no database: the ones shared with it are named, with
/// their owners.
pub(crate) fn none_of_its_own(project_id: &str) -> OpsError {
    let shared = || -> rusqlite::Result<Vec<(String, String)>> {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let mut st = conn.prepare(
            "SELECT d.name, COALESCE(p.name, d.project_id) FROM sql_grants g JOIN sql_databases d ON d.id = g.database_id \
             LEFT JOIN projects p ON p.id = d.project_id \
             WHERE g.project_id = ?1 AND d.project_id != ?1 AND d.status = 'active' ORDER BY d.created_at, d.rowid",
        )?;
        let rows = st.query_map([project_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect()
    };
    let shared = match shared() {
        Ok(v) => v,
        Err(e) => return unread(e),
    };
    let mut hint = format!("this workspace has no database of its own: '{CLI_NAME} db create' makes one.");
    if !shared.is_empty() {
        hint.push_str(" These are only shared with it, and are their owner's to migrate, dump, restore or drop:");
        for (name, owner) in shared {
            hint.push_str(&format!("\n  {name} (workspace {owner}'s)"));
        }
    }
    OpsError::NotFound(hint)
}

/// Was the workspace's database of this name dropped?
pub fn dropped(project_id: &str, name: &str) -> Result<bool, OpsError> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row(
        "SELECT COALESCE(SUM(project_id = ?1), 0) > 0 AND MIN(status = 'dropped') FROM sql_databases WHERE name = ?2",
        [project_id, name],
        |r| r.get(0),
    )
    .map_err(unread)
}

/// Does `project_id` own this database, or was it dropped? By name and id
/// both; a record that can't be read is neither.
pub fn is_own_or_gone(project_id: &str, name: &str, id: &str) -> bool {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row(
        "SELECT status = 'dropped' OR project_id = ?1 FROM sql_databases WHERE id = ?3 AND name = ?2",
        [project_id, name, id],
        |r| r.get(0),
    )
    .is_ok_and(|yes| yes)
}

/// The database `store` works on when it is one shared with `project_id`,
/// and the workspace it is of.
pub fn shared_default(project_id: &str) -> Option<(String, String)> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let (row, via, _) = super::resolve_unscoped(&conn, project_id)?;
    (via == super::ResolvedVia::Grant).then(|| {
        let owner = conn.query_row("SELECT name FROM projects WHERE id = ?1", [&row.project_id], |r| r.get(0)).unwrap_or(row.project_id);
        (row.name, owner)
    })
}

/// A database with an App on it isn't dropped. The answer is the commands
/// that take each App off.
pub(super) fn refuse_while_apps_use(row: &DbRow) -> Result<(), OpsError> {
    let used = || -> rusqlite::Result<Vec<(String, bool)>> {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let mut st = conn.prepare(
            "SELECT 'app db disconnect ' || c.app_id || ' --as ' || c.as_name, COALESCE(a.owner_workspace, ?3) = ?3 \
             FROM app_db_connections c LEFT JOIN apps a ON a.app_id = c.app_id \
             WHERE c.kind = 'box' AND (c.database_id = ?1 OR c.database_name = ?2) \
             UNION ALL \
             SELECT 'app compat off ' || c.app_id, COALESCE(a.owner_workspace, ?3) = ?3 \
             FROM app_compat c LEFT JOIN apps a ON a.app_id = c.app_id \
             WHERE c.database_id = ?1 OR c.database_name = ?2 ORDER BY 1",
        )?;
        let rows = st.query_map([&row.id, &row.name, &row.project_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect()
    };
    let used = used().map_err(|e| OpsError::Engine(format!("read which Apps use {}: {e}", row.name)))?;
    if used.is_empty() {
        return Ok(());
    }
    let lines: String = used
        .iter()
        .map(|(cmd, own)| format!("\n  {CLI_NAME} {cmd}{}", if *own { "" } else { "   (another workspace's App: for its agent, or a person)" }))
        .collect();
    Err(OpsError::Refused("db_in_use", format!("an App still uses {}, so nothing was dropped. Take it off first, then drop again:{lines}", row.name)))
}

/// The two roles K2 made for one database alone (`<db>_migrator`,
/// `<db>_agent`; never a bind role or another workspace's grantee).
pub(super) fn database_only_roles(db_name: &str) -> [String; 2] {
    [format!("{db_name}_migrator"), format!("{db_name}_agent")]
}

/// `DROP ROLE` of [`database_only_roles`] on one cluster, each in its own
/// statement; a role that still owns or holds something there (a kept
/// rollback copy) stays.
pub(super) fn drop_database_roles_sql(db_name: &str, grant_roles: &[String]) -> String {
    grant_roles
        .iter()
        .chain(&database_only_roles(db_name))
        .map(|r| {
            format!(
                "DO $k2$BEGIN DROP ROLE IF EXISTS {q}; EXCEPTION WHEN dependent_objects_still_exist THEN \
                 RAISE WARNING 'k2: role % still holds objects; kept', {l}; END$k2$;\n",
                q = pg_quote_ident(r),
                l = pg_quote_literal(r)
            )
        })
        .collect()
}

/// After `k2 db drop` the database's own roles go on every K2 cluster, so a
/// later move or restore finds their names free. Best effort: the drop has
/// happened; a cluster that can't be reached keeps them, named in the answer.
pub(super) fn drop_database_roles(ops: &dyn SystemOps, db_name: &str, grant_roles: &[String], left_over: &str) -> Vec<String> {
    let sql = drop_database_roles_sql(db_name, grant_roles) + left_over;
    let mut kept = Vec::new();
    for cl in cluster::k2_clusters() {
        if let Err(e) = su_psql(ops, &cl, "postgres", &["-v", "ON_ERROR_STOP=1"], Some(sql.as_bytes())) {
            eprintln!("[db] drop {db_name}: roles on {}: {e:?}", cl.major);
            kept.push(format!("{}", cl.major));
        }
    }
    kept
}
