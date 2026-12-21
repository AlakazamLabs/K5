//! A database's dump in the workspace: a file of its own that only this user
//! may read. And the one K2 makes itself before it deletes people for good:
//! either whole and read back, or an error and no file.

use super::*;

/// A new dump's path in the workspace: no two are the same, also within a
/// second.
fn dump_name(tag: &str) -> String {
    format!(".k2/db/dumps/{}-{}{tag}.dump", now_secs(), &uuid::Uuid::new_v4().simple().to_string()[..8])
}

/// The mode of a new dump of workspace `project_id`: 0600 by default, since
/// it holds every row, the people's addresses with them. 0644 only for a
/// dump asked for while an agent of that very workspace runs in the sandbox
/// under a user of its own (`sandboxed`: those workspaces), so that agent
/// can read its dump. The one made before a removal is always 0600.
pub fn dump_mode(whose: For, sandboxed: &[String], project_id: &str) -> u32 {
    if whose == For::Asked && sandboxed.iter().any(|w| w == project_id) {
        0o644
    } else {
        0o600
    }
}

/// The file pg_dump writes into, with its `mode` from its first byte on.
/// Never a link (an `--out` named as one is refused). Whether the file is
/// new.
fn private_file(dest: &std::path::Path, mode: u32) -> Result<bool, OpsError> {
    let new = std::fs::symlink_metadata(dest).is_err();
    #[cfg(not(unix))]
    let _ = mode;
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(false);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, mode);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut o, libc::O_NOFOLLOW);
    let f = o.open(dest).map_err(|e| OpsError::Engine(format!("{}: {e}", dest.display())))?;
    #[cfg(unix)]
    f.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(mode)).map_err(|e| OpsError::Engine(format!("{}: {e}", dest.display())))?;
    drop(f);
    Ok(new)
}

/// Who a dump is for: one asked for, or the one K2 makes before it deletes
/// people (never readable by others, whoever runs in the workspace).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum For {
    Asked,
    Safety,
}

/// The dump, left in its file (never read into memory). The one before a
/// removal waits for its locks a migration's time at most ([`LOCK_WAIT`]).
pub(super) fn dump_file(ops: &dyn SystemOps, secrets: &dyn SecretStore, project_id: &str, db: Option<&str>, ws_path: &str, out: Option<&str>, whose: For) -> Result<serde_json::Value, OpsError> {
    require_running()?;
    let row = target_row(project_id, db)?;
    let (user, pw) = migrator_creds(secrets, &row)?;
    let rel = match out.map(str::trim).filter(|s| !s.is_empty()) {
        Some(p) => p.to_string(),
        None => dump_name(""),
    };
    let dest = resolve_out_path(ws_path, &rel).map_err(OpsError::Usage)?;
    let dest_s = dest.to_string_lossy().into_owned();
    let cl = cluster_of(&row.name)?;
    let port = cl.port_arg();
    let args = ["-Fc", "-h", "127.0.0.1", "-p", &port, "-U", &user, "-d", &row.name];
    let more: &[&str] = if whose == For::Safety { &[LOCK_WAIT] } else { &[] };
    let args = [&args[..], more, &["-f", &dest_s]].concat();
    let new = private_file(&dest, dump_mode(whose, &crate::host::get().sandboxed_workspaces(), project_id))?;
    ops.run_cmd(&cl.client_bin(ops, "pg_dump"), &args, &[("PGPASSWORD", pw.as_str())], None).map_err(|e| {
        // Half a dump on a full disk helps nobody; a file that was there stays.
        if new {
            let _ = std::fs::remove_file(&dest);
        }
        OpsError::Engine(e)
    })?;
    let grants = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let mut out = Vec::new();
        for g in grants_for(&conn, &row.id) {
            out.push(serde_json::json!({
                "projectId": g.project_id,
                "level": g.level,
                "canManage": g.can_manage,
                "role": default_agent_role(&g.project_id),
                "relations": restore_grants::relations_recorded(&conn, &row.id, &g.project_id)?,
            }));
        }
        out
    };
    let sidecar = serde_json::json!({
        "databaseId": row.id,
        "databaseName": row.name,
        "grants": grants,
    });
    sidecar_refuses_secrets(&sidecar)?;
    let sidecar_rel = grants_sidecar_rel(&rel);
    let sidecar_dest = resolve_out_path(ws_path, &sidecar_rel).map_err(OpsError::Usage)?;
    let sidecar_bytes = serde_json::to_vec_pretty(&sidecar)
        .map_err(|e| OpsError::Engine(format!("serialize grants sidecar: {e}")))?;
    // Only this user's from its first byte on, too.
    private_file(&sidecar_dest, 0o600)?;
    std::fs::write(&sidecar_dest, &sidecar_bytes)
        .map_err(|e| OpsError::Engine(format!("write {sidecar_rel}: {e}")))?;
    Ok(serde_json::json!({ "ok": true, "path": rel, "grantsPath": sidecar_rel, "format": "custom" }))
}

/// People are being removed from the database: what puts other contents
/// into it, or drops it, waits (423).
pub const REMOVAL_RUNNING: &str = "removal_running";

/// [`REMOVAL_RUNNING`] while the host says so.
pub(crate) fn refuse_if_held(db: &str) -> Result<(), OpsError> {
    match crate::host::get().db_held(db) {
        Some(why) => Err(OpsError::Refused(REMOVAL_RUNNING, why)),
        None => Ok(()),
    }
}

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
    // A restore, an import or a switch that began before the removal was on
    // record may still run: a dump taken now could lack what it is there to
    // keep. One that begins later is refused ([`refuse_if_held`]), so having
    // the database once, for a moment, is enough. A drop that began earlier
    // ends in that moment, so the record is read again.
    drop(crate::switch::DbBusy::hold(&row.name)?);
    let row = target_row(project_id, Some(&row.name))?;
    let (user, pw) = migrator_creds(secrets, &row)?;
    let rel = dump_name("-before-removal");
    let dest = resolve_out_path(ws_path, &rel).map_err(OpsError::Usage)?;
    // The disk is often the one Postgres writes to: a dump that fills it
    // would stop every database. The dump is packed, so the database's own
    // size is more than it takes.
    let size = exec_as(ops, &row.name, &user, &pw, "SELECT pg_catalog.pg_database_size(pg_catalog.current_database());")?;
    let size: u64 = size.trim().parse().map_err(|e| OpsError::Engine(format!("the size of {}: {size:?}: {e}", row.name)))?;
    // Whatever the guard's mode: warn and off only let other work go ahead.
    if let k2_core::disk_guard::Verdict::Refuse(f) = k2_core::disk_guard::check_as_on(std::slice::from_ref(&dest), size) {
        return Err(OpsError::Engine(f.sentence("dump")));
    }
    let gib = k2_core::disk_guard::human_gib;
    step(&format!("dumping {} first ({} in the database)", row.name, gib(size)));
    let done = dump_file(ops, secrets, project_id, Some(db), ws_path, Some(&rel), For::Safety).and_then(|_| {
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
