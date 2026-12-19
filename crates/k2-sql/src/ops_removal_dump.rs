//! The dump K2 makes itself before it deletes people for good: either whole
//! and read back, or an error and no file.

use super::*;

/// What `pg_restore` writes the read-back to.
const NOWHERE: &str = if cfg!(windows) { "NUL" } else { "/dev/null" };

/// A dump of `db` into the workspace, read back from its first byte to its
/// last. `Err`: there is none, and no part of one left on the disk.
pub fn dump_before_removal(ops: &dyn SystemOps, secrets: &dyn SecretStore, project_id: &str, db: &str, ws_path: &str) -> Result<serde_json::Value, OpsError> {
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
    let done = dump_file(ops, secrets, project_id, Some(db), ws_path, Some(&rel)).and_then(|done| {
        dump_reads_back(ops, &row.name, &dest)?;
        Ok(done)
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
