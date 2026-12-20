//! One change of a database at a time ([`crate::switch::DbBusy`]), and a
//! look at the database again once a change has its turn.

use super::{refuse_if_moving, row_by_id, DbRow, OpsError};
use k2_core::brand::CLI_NAME;

/// The database's change lock ([`crate::switch::DbBusy::hold`]), held for
/// the whole change: a second one waits a few seconds for its turn, and is
/// then told another change is running.
pub(crate) fn lock_db(db_name: &str) -> Result<crate::switch::DbBusy, OpsError> {
    crate::switch::DbBusy::hold(db_name)
}

/// [`lock_db`] for a database the caller looked up first.
pub(crate) fn lock_row(row: &DbRow) -> Result<crate::switch::DbBusy, OpsError> {
    lock_checked(&row.id, &row.name, &row.project_id)
}

/// [`lock_db`], and then the database is looked at again: while this waited
/// for its turn, another change may have handed it to another workspace,
/// dropped it (maybe making a new one of the name), or begun to move it.
/// Then nothing is done.
pub(crate) fn lock_checked(id: &str, name: &str, project_id: &str) -> Result<crate::switch::DbBusy, OpsError> {
    checked(id, name, project_id, || lock_db(name))
}

/// [`lock_row`] without the wait: for a step that holds something others
/// wait for (`db drop`).
pub(crate) fn lock_row_at_once(row: &DbRow) -> Result<crate::switch::DbBusy, OpsError> {
    checked(&row.id, &row.name, &row.project_id, || crate::switch::DbBusy::at_once(&row.name))
}

fn checked(id: &str, name: &str, project_id: &str, lock: impl FnOnce() -> Result<crate::switch::DbBusy, OpsError>) -> Result<crate::switch::DbBusy, OpsError> {
    let place = placement(id);
    let busy = lock()?;
    let changed = |what: &str| {
        OpsError::Refused(
            "db_changed",
            format!("{name} {what} while this waited for its turn. Nothing was changed. Look again ({CLI_NAME} db list) and run it again if it still applies."),
        )
    };
    let now = row_by_id(id).map_err(|_| changed("was dropped"))?;
    if now.project_id != project_id {
        return Err(changed("went to another workspace"));
    }
    if now.name != name {
        return Err(changed("got another name"));
    }
    if placement(id) != place {
        return Err(changed("went to another Postgres"));
    }
    refuse_if_moving(name)?;
    Ok(busy)
}

/// Where the record puts a database: its cluster's major and name.
fn placement(id: &str) -> Option<(Option<i64>, Option<String>)> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row("SELECT cluster_major, cluster_name FROM sql_databases WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?))).ok()
}
