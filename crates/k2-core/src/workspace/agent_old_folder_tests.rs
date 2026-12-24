//! Emptying an old agent folder and pruning backups touch only the
//! workspace's own folders, by their own names.

use super::*;
use std::os::unix::fs::symlink;
use std::path::PathBuf;

struct Ws {
    top: PathBuf,
    ws: PathBuf,
    _db: crate::db::TestDbGuard,
}

impl Drop for Ws {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.top);
    }
}

impl Ws {
    /// A workspace with its folder fence `off` or on (`fence`), and files
    /// beside it in `outside`.
    fn new(fence: &str) -> Ws {
        let db = crate::db::scoped_for_test();
        let top = std::env::temp_dir().join(format!("k2-old-folder-{}", uuid::Uuid::new_v4()));
        let ws = top.join("ws");
        for (dir, names) in [(ws.clone(), ["AGENT.md", "code.rs"]), (top.join("outside"), ["AGENT.md", "letter.txt"])] {
            fs::create_dir_all(dir.join("folder")).unwrap();
            fs::write(dir.join("folder/inner.txt"), "inner").unwrap();
            for n in names {
                fs::write(dir.join(n), n).unwrap();
            }
        }
        fs::create_dir_all(ws.join(".k2")).unwrap();
        crate::db::shared()
            .lock()
            .execute("INSERT INTO projects (id, name, path, isolation_mode) VALUES ('w', 'w', ?1, ?2)", rusqlite::params![ws.to_string_lossy(), fence])
            .unwrap();
        Ws { top, ws, _db: db }
    }
    fn path(&self) -> String {
        self.ws.to_string_lossy().into_owned()
    }
}

/// Every name below `dir`, links as links.
fn all(dir: &Path) -> Vec<String> {
    fn walk(top: &Path, dir: &Path, out: &mut Vec<String>) {
        for e in fs::read_dir(dir).unwrap().flatten() {
            out.push(e.path().strip_prefix(top).unwrap().to_string_lossy().into_owned());
            if e.file_type().unwrap().is_dir() {
                walk(top, &e.path(), out);
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}

fn emptied(fence: &str, link: &str, to: fn(&Ws) -> PathBuf) -> Option<String> {
    let w = Ws::new(fence);
    let at = w.ws.join(link);
    if link == ".k2" {
        fs::remove_dir(&at).unwrap();
    }
    fs::create_dir_all(at.parent().unwrap()).unwrap();
    let to = to(&w);
    symlink(&to, &at).unwrap();
    let before = all(&w.top);
    let said = repoint_stray_legacy_agent(&w.path());
    let after = all(&w.top);
    let gone: Vec<_> = before.iter().filter(|n| !after.contains(n)).cloned().collect();
    (said || before != after).then(|| format!("{fence}, {link} -> {}: moved {gone:?}", to.display()))
}

#[test]
fn an_agent_folder_that_is_a_link_to_the_workspace_is_not_emptied() {
    let wrong: Vec<_> = ["off", "fence"].iter().filter_map(|f| emptied(f, ".k2/agents/x", |w| w.ws.clone())).collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn an_agent_folder_that_is_a_link_to_a_folder_outside_is_not_emptied() {
    let wrong: Vec<_> = ["off", "fence"].iter().filter_map(|f| emptied(f, ".k2/agents/x", |w| w.top.join("outside"))).collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn nothing_is_emptied_through_a_link_further_up() {
    // `outside` as the `agents` folder, and one with an `agents` folder as `.k2`.
    let agents = |w: &Ws| {
        fs::create_dir_all(w.top.join("roles/x")).unwrap();
        fs::write(w.top.join("roles/x/AGENT.md"), "x").unwrap();
        w.top.join("roles")
    };
    let k2 = |w: &Ws| {
        fs::create_dir_all(w.top.join("synced/agents/x")).unwrap();
        fs::write(w.top.join("synced/agents/x/AGENT.md"), "x").unwrap();
        w.top.join("synced")
    };
    let wrong: Vec<_> = ["off", "fence"].iter().flat_map(|f| [emptied(f, ".k2/agents", agents), emptied(f, ".k2", k2)]).flatten().collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn a_plain_old_folder_is_moved_and_its_links_stay() {
    let w = Ws::new("off");
    let old = w.ws.join(".k2/agents/x");
    fs::create_dir_all(old.join("docs")).unwrap();
    fs::write(old.join("AGENT.md"), "role").unwrap();
    fs::write(old.join("docs/a.md"), "a").unwrap();
    symlink(w.top.join("outside"), old.join("agent-backups")).unwrap();
    symlink(w.top.join("none"), old.join("ROLE.md")).unwrap();
    // Passed over: a link, and a folder whose role is a link.
    symlink(&w.ws, w.ws.join(".k2/agents/a-link")).unwrap();
    fs::create_dir_all(w.ws.join(".k2/agents/b")).unwrap();
    symlink(w.top.join("outside/AGENT.md"), w.ws.join(".k2/agents/b/AGENT.md")).unwrap();
    assert!(repoint_stray_legacy_agent(&w.path()));
    let own = w.ws.join(".k2/agent");
    assert_eq!(all(&own), ["AGENT.md", "docs", "docs/a.md"]);
    assert_eq!(fs::read_to_string(own.join("AGENT.md")).unwrap(), "role");
    assert_eq!(all(&old), ["ROLE.md", "agent-backups"]);
    assert_eq!(all(&w.top.join("outside")), ["AGENT.md", "folder", "folder/inner.txt", "letter.txt"]);
}

#[test]
fn nothing_is_moved_where_the_agents_own_folder_is_a_link() {
    let mut wrong = Vec::new();
    for fence in ["off", "fence"] {
        for to in ["ws/src", "outside", "nowhere"] {
            let w = Ws::new(fence);
            fs::create_dir_all(w.ws.join("src")).unwrap();
            fs::create_dir_all(w.ws.join(".k2/agents/x")).unwrap();
            fs::write(w.ws.join(".k2/agents/x/AGENT.md"), "role").unwrap();
            fs::write(w.ws.join(".k2/agents/x/notes.md"), "n").unwrap();
            // Without a role of its own, so the workspace has none yet.
            let _ = fs::remove_file(w.top.join("outside/AGENT.md"));
            symlink(w.top.join(to), w.ws.join(".k2/agent")).unwrap();
            let before = all(&w.top);
            let said = repoint_stray_legacy_agent(&w.path());
            let after = all(&w.top);
            if said || before != after {
                wrong.push(format!("{fence}, .k2/agent -> {to}: {:?}", after.iter().filter(|n| !before.contains(n)).collect::<Vec<_>>()));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn backups_are_pruned_only_in_the_workspaces_own_folder() {
    let mut wrong = Vec::new();
    for fence in ["off", "fence"] {
        for inside in [false, true] {
            let w = Ws::new(fence);
            let notes = if inside { w.ws.join("docs") } else { w.top.join("notes") };
            fs::create_dir_all(&notes).unwrap();
            for n in 0..25 {
                fs::write(notes.join(format!("note-{n:02}.md")), "x").unwrap();
                fs::write(notes.join(format!("agent-{n:02}.md")), "x").unwrap();
            }
            fs::create_dir_all(w.ws.join(".k2/agent")).unwrap();
            let backups = w.ws.join(".k2/agent/agent-backups");
            symlink(&notes, &backups).unwrap();
            cleanup_agent_backups(&w.path(), &backups, 20);
            let left = fs::read_dir(&notes).unwrap().count();
            if left != 50 {
                wrong.push(format!("{fence}, inside the workspace: {inside}: {} of 50 files removed", 50 - left));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn only_backups_are_pruned() {
    let w = Ws::new("off");
    let backups = w.ws.join(".k2/agent/agent-backups");
    fs::create_dir_all(&backups).unwrap();
    for n in 0..25 {
        fs::write(backups.join(format!("agent-{n:02}.md")), "x").unwrap();
        fs::write(backups.join(format!("a-note-{n:02}.md")), "x").unwrap();
    }
    symlink(w.top.join("outside/AGENT.md"), backups.join("agent-000.md")).unwrap();
    cleanup_agent_backups(&w.path(), &backups, 20);
    let left = all(&backups);
    assert_eq!(left.iter().filter(|n| n.starts_with("a-note-")).count(), 25, "{left:?}");
    assert_eq!(left.iter().filter(|n| n.starts_with("agent-")).count(), 21, "20 backups and the link: {left:?}");
    assert!(!left.contains(&"agent-04.md".to_string()) && left.contains(&"agent-05.md".to_string()), "{left:?}");
}
