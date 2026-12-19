//! The dump K2 makes itself before it deletes people for good: either whole
//! and read back, or an error and no file.

use super::*;

/// What `pg_restore` writes the read-back to.
const NOWHERE: &str = if cfg!(windows) { "NUL" } else { "/dev/null" };

/// pg_dump waits for a lock on every table, and without this for ever: a
/// migration's limit ([`one_query::Limits::MIGRATION`]).
const LOCK_WAIT: &str = "--lock-wait-timeout=300000";

/// A dump of `db` into the workspace, read back from its first byte to its
/// last: its path in the workspace and its size. `Err`: there is none, and
/// no part of one left on the disk. `step` hears what is being done.
pub fn dump_before_removal(ops: &dyn SystemOps, secrets: &dyn SecretStore, project_id: &str, db: &str, ws_path: &str, step: &dyn Fn(&str)) -> Result<(String, u64), OpsError> {
    let row = target_row(project_id, Some(db))?;
    let (user, pw) = migrator_creds(secrets, &row)?;
    let rel = format!(".k2/db/dumps/{}-before-removal.dump", now_secs());
    let dest = resolve_out_path(ws_path, &rel).map_err(OpsError::Usage)?;
    // The disk is often the one Postgres writes to: a dump that fills it
    // would stop every database. The dump is packed, so the database's own
    // size is more than it takes.
    let size = exec_as(ops, &row.name, &user, &pw, "SELECT pg_catalog.pg_database_size(pg_catalog.current_database());")?;
    let size: u64 = size.trim().parse().map_err(|e| OpsError::Engine(format!("the size of {}: {size:?}: {e}", row.name)))?;
    if let k2_core::disk_guard::Verdict::Refuse(f) = k2_core::disk_guard::check(std::slice::from_ref(&dest), size) {
        return Err(OpsError::Engine(f.sentence("dump")));
    }
    let gib = k2_core::disk_guard::human_gib;
    step(&format!("dumping {} first ({} in the database)", row.name, gib(size)));
    let done = dump_file(ops, secrets, project_id, Some(db), ws_path, Some(&rel), &[LOCK_WAIT]).and_then(|_| {
        let bytes = std::fs::metadata(&dest).map_err(|e| OpsError::Engine(format!("the dump: {e}")))?.len();
        step(&format!("reading the dump back ({})", gib(bytes)));
        dump_reads_back(ops, &row.name, &dest)?;
        Ok((rel.clone(), bytes))
    });
    if done.is_err() {
        let _ = std::fs::remove_file(&dest);
        if let Ok(grants) = resolve_out_path(ws_path, &grants_sidecar_rel(&rel)) {
            let _ = std::fs::remove_file(grants);
        }
    }
    done
}

/// Reads and unpacks the whole dump (its list alone says nothing about the
/// rows after it).
pub fn dump_reads_back(ops: &dyn SystemOps, db: &str, dump: &std::path::Path) -> Result<(), OpsError> {
    let bin = cluster_of(db)?.restore_bin(ops).0;
    ops.run_cmd(&bin, &["-f", NOWHERE, &dump.to_string_lossy()], &[("LC_ALL", "C")], None)
        .map(|_| ())
        .map_err(|e| OpsError::Engine(format!("the dump can't be read back: {e}")))
}
