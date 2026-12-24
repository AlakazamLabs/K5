//! Heartbeat folders written to the old place, brought to the new one at the
//! start of the daemon.

use std::fs;

use k2_core::log_debug;

/// Move heartbeat WAKEUP.md files from `.k2so/agent/heartbeats/<sched>/`
/// (the agent-relative path that 0.37.0's incomplete heartbeat
/// write-path fix used) to the workspace-level
/// `.k2so/heartbeats/<sched>/`. DB rows are already pointed at the
/// workspace-level path, so this aligns disk with DB.
///
/// Idempotent — workspaces with no orphaned files are no-ops. GH#27:
/// when the destination already exists the orphan is no longer left in
/// place forever — the workspace-level file stays authoritative and the
/// orphan dir is preserved as `<name>.orphaned` (renamed aside, never
/// deleted; diverging contents log a loud warning). Already-archived
/// `*.orphaned` dirs are skipped so re-boots are no-ops.
///
/// The paths of the workspaces where something couldn't be moved.
pub(super) fn migrate_orphaned_agent_heartbeats(projects: &[k2_core::db::schema::Project]) -> Vec<String> {
    let mut moved = 0usize;
    let mut left = Vec::new();
    for project in projects {
        if !std::path::Path::new(&project.path).exists() {
            continue;
        }
        // Resolver-anchored so a post-cutover `.k2/` workspace is inspected at
        // `.k2/agent/heartbeats` (and never has a stray `.k2so/` rebuilt here).
        let dot_dir = k2_core::workspace_dot_dir(&project.path);
        let orphan_root = dot_dir.join("agent/heartbeats");
        if !orphan_root.exists() {
            continue;
        }
        let may = k2_core::workspace::old_layout::heartbeats(&project.path);
        if may.is_nothing() {
            continue;
        }
        // Every step as the workspace's own (`own_file`): nothing outside
        // the workspace is made, moved or removed.
        let own = &project.path;
        let workspace_hb_root = dot_dir.join("heartbeats");
        if let Err(e) = k2_core::workspace::own_file::make_dir(own, &workspace_hb_root) {
            log_debug!(
                "[daemon/unification] WARN: create {workspace_hb_root:?}: {e}"
            );
            left.push(own.clone());
            continue;
        }
        let Ok(entries) = fs::read_dir(&orphan_root) else {
            left.push(own.clone());
            continue;
        };
        for entry in entries.flatten() {
            let Ok(file_type) = entry.file_type() else { continue };
            if !file_type.is_dir() || !may.take(&entry.file_name()) {
                continue;
            }
            let sched_name = entry.file_name();
            // GH#27: skip dirs a previous boot already archived aside.
            if sched_name.to_string_lossy().ends_with(".orphaned") {
                continue;
            }
            let from = orphan_root.join(&sched_name);
            let to = workspace_hb_root.join(&sched_name);
            if to.exists() {
                // GH#27: the workspace-level dir wins. If it is missing
                // its WAKEUP.md, adopt the orphan's copy (user data,
                // never dropped); then rename the orphan aside as
                // `<name>.orphaned` (or plain-remove it when empty).
                let canonical_wakeup = to.join("WAKEUP.md");
                let orphan_wakeup = from.join("WAKEUP.md");
                if !canonical_wakeup.exists() && orphan_wakeup.exists() {
                    match k2_core::workspace::own_file::rename(own, &orphan_wakeup, &canonical_wakeup) {
                        Ok(_) => {
                            log_debug!(
                                "[daemon/unification] adopted orphan WAKEUP.md {orphan_wakeup:?} \
                                 → {canonical_wakeup:?} (workspace-level dir existed without one)"
                            );
                            moved += 1;
                        }
                        Err(e) => {
                            log_debug!(
                                "[daemon/unification] WARN: adopt orphan WAKEUP.md \
                                 {orphan_wakeup:?} → {canonical_wakeup:?}: {e}"
                            );
                            left.push(own.clone());
                            continue;
                        }
                    }
                }
                if k2_core::workspace::own_file::remove(own, &from).is_ok() {
                    // Orphan was empty (or emptied by the adopt above).
                    continue;
                }
                k2_core::workspace::migrations::archive_agent_tree_orphan(
                    own,
                    &from,
                    &canonical_wakeup,
                );
                continue;
            }
            match k2_core::workspace::own_file::rename(own, &from, &to) {
                Ok(_) => {
                    log_debug!(
                        "[daemon/unification] moved orphan heartbeat: {from:?} → {to:?}"
                    );
                    moved += 1;
                }
                Err(e) => {
                    log_debug!(
                        "[daemon/unification] WARN: move orphan heartbeat {from:?} → {to:?}: {e}"
                    );
                    left.push(own.clone());
                }
            }
        }
        // Best-effort cleanup of the now-empty .k2so/agent/heartbeats/.
        if may.is_all() { let _ = k2_core::workspace::own_file::remove(own, &orphan_root); }
    }
    if moved > 0 {
        log_debug!(
            "[daemon/unification] moved {moved} orphaned heartbeat dir(s) from \
             .k2so/agent/heartbeats/ to workspace-level .k2so/heartbeats/"
        );
    }
    left
}
