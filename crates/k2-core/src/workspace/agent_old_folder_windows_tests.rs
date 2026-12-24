//! The same as `agent_old_folder_tests.rs` with junctions, which anybody can
//! make on Windows.

use super::*;
use std::path::PathBuf;

/// `path` with `\` alone: `mklink` takes what follows a `/` for a switch.
fn for_cmd(path: &Path) -> PathBuf {
    path.components().collect()
}

/// Make a junction at `at` to `to`, and see that it is one: a reparse point
/// that leads there, not a folder.
pub(in crate::workspace) fn junction(at: &Path, to: &Path) {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
    fs::create_dir_all(at.parent().unwrap()).unwrap();
    let out = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(for_cmd(at)).arg(for_cmd(to)).output().unwrap();
    assert!(out.status.success(), "{}: {}", at.display(), String::from_utf8_lossy(&out.stderr));
    let made = fs::symlink_metadata(at).unwrap();
    assert_ne!(made.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT, 0, "{}: made, and no junction", at.display());
    assert_eq!(fs::canonicalize(at).unwrap(), fs::canonicalize(to).unwrap(), "{}: it leads elsewhere", at.display());
    assert!(made.file_type().is_symlink(), "Rust counts a junction as a link");
    assert!(is_link(&made), "and so does K5");
}

/// A workspace, and beside it a folder with 25 notes, 25 files named like
/// backups, and a folder; with an `AGENT.md` if `role`.
fn lay(role: bool) -> (PathBuf, PathBuf, PathBuf) {
    let top = std::env::temp_dir().join(format!("k2-junction-{}", uuid::Uuid::new_v4()));
    let (ws, outside) = (top.join("ws"), top.join("outside"));
    fs::create_dir_all(ws.join(".k2")).unwrap();
    fs::create_dir_all(outside.join("folder")).unwrap();
    for n in 0..25 {
        fs::write(outside.join(format!("note-{n:02}.md")), "x").unwrap();
        fs::write(outside.join(format!("agent-{n:02}.md")), "x").unwrap();
    }
    if role {
        fs::write(outside.join("AGENT.md"), "role").unwrap();
    }
    (top, ws, outside)
}

fn count(dir: &Path) -> usize {
    fs::read_dir(dir).unwrap().count()
}

#[test]
fn a_junction_is_never_emptied_filled_or_pruned() {
    let _db = crate::db::scoped_for_test();
    // The old agent folder itself, and the folder it would be in.
    for at in [".k2/agents/x", ".k2/agents"] {
        let (top, ws, outside) = lay(true);
        let target = if at == ".k2/agents" { top.join("all") } else { outside.clone() };
        if at == ".k2/agents" {
            fs::create_dir_all(&target).unwrap();
            fs::rename(&outside, target.join("x")).unwrap();
        }
        junction(&ws.join(at), &target);
        assert!(!repoint_stray_legacy_agent(&ws.to_string_lossy()), "{at}");
        assert_eq!(count(&if at == ".k2/agents" { target.join("x") } else { outside }), 52, "{at}");
        let _ = fs::remove_dir_all(&top);
    }
    // Where it would go, and a junction among what would be moved.
    let (top, ws, outside) = lay(false);
    let old = ws.join(".k2/agents/x");
    fs::create_dir_all(&old).unwrap();
    fs::write(old.join("AGENT.md"), "role").unwrap();
    junction(&old.join("elsewhere"), &outside);
    junction(&ws.join(".k2/agent"), &outside);
    assert!(!repoint_stray_legacy_agent(&ws.to_string_lossy()));
    assert_eq!((count(&old), count(&outside)), (2, 51));
    fs::remove_dir(ws.join(".k2/agent")).unwrap();
    assert!(repoint_stray_legacy_agent(&ws.to_string_lossy()), "a plain folder is moved");
    assert!(ws.join(".k2/agent/AGENT.md").is_file());
    assert!(old.join("elsewhere").exists() && !ws.join(".k2/agent/elsewhere").exists(), "the junction stays");
    // Backups.
    junction(&ws.join(".k2/agent/agent-backups"), &outside);
    cleanup_agent_backups(&ws.to_string_lossy(), &ws.join(".k2/agent/agent-backups"), 20);
    assert_eq!(count(&outside), 51);
    let _ = fs::remove_dir_all(&top);
}
