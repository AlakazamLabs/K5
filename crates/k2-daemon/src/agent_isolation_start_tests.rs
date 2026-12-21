//! Whose session a start in a folder is: the workspace the folder is, or
//! the fenced one it belongs to. Both spawn doors, the recovered start, the
//! launch and the delegate.
use super::*;
use std::collections::HashMap;

/// `<base>/<name>`, registered with this isolation mode.
fn workspace(base: &Path, name: &str, mode: &str) -> (String, PathBuf) {
    let dir = base.join(name);
    std::fs::create_dir_all(dir.join(".worktrees/k2-side/src")).expect("workspace");
    let dir = dunce::canonicalize(&dir).expect("canonical");
    let id = uuid::Uuid::new_v4().to_string();
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT INTO projects (id, name, path, handle, isolation_mode) VALUES (?1, ?2, ?3, ?1, ?4)",
        rusqlite::params![id, name, dir.to_string_lossy(), mode],
    )
    .expect("project row");
    (id, dir)
}

fn worktree_row(ws: &str, path: &Path) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT INTO workspaces (id, project_id, name, worktree_path) VALUES (?1, ?2, 'wt', ?3)",
        rusqlite::params![uuid::Uuid::new_v4().to_string(), ws, path.to_string_lossy()],
    )
    .expect("worktree row");
}

fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// A session's isolation carries the folder it starts in.
#[test]
fn a_fenced_start_carries_its_folder() {
    let home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let (held, dir) = workspace(home.path(), "held", "fence");
    let wt = dir.join(".worktrees/k2-side");
    let iso = for_spawn(&SessionId::new(), &held, &s(&wt), true, false).expect("fenced");
    assert!(iso.fence);
    assert_eq!((iso.workspace, iso.start), (Some(dir), Some(wt)));
}

#[test]
fn a_folder_of_a_fenced_workspace_starts_as_that_workspace() {
    let home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let base = home.path().join("ws");
    let (open, open_dir) = workspace(&base, "open", "off");
    let wt = |d: &Path| d.join(".worktrees/k2-side");
    // No workspace is fenced: the folder itself, exactly, or none.
    assert_eq!(start_workspace(&s(&open_dir)), Ok(open.clone()));
    assert_eq!(start_workspace(&s(&wt(&open_dir))), Ok(String::new()));

    let (held, held_dir) = workspace(&base, "held", "fence");
    for (dir, of) in [
        (held_dir.clone(), &held),
        (wt(&held_dir), &held),
        (wt(&held_dir).join("src"), &held),
        (open_dir.clone(), &open),
    ] {
        assert_eq!(start_workspace(&s(&dir)).as_ref(), Ok(of), "{}", dir.display());
    }
    // One without a fence is unchanged by another's.
    for dir in [wt(&open_dir), wt(&open_dir).join("src"), home.path().to_path_buf()] {
        assert_eq!(start_workspace(&s(&dir)), Ok(String::new()), "{}", dir.display());
    }
    // A workspace of its own inside it.
    let (inner, inner_dir) = workspace(&held_dir, "inner", "off");
    assert_eq!(start_workspace(&s(&inner_dir)), Ok(inner));
    assert_eq!(start_workspace(&s(&wt(&inner_dir))), Ok(String::new()));
    // A worktree elsewhere: the fence opens only the workspace's folder.
    let far = home.path().join("far");
    std::fs::create_dir_all(&far).unwrap();
    worktree_row(&held, &far);
    assert!(start_workspace(&s(&far)).unwrap_err().contains("leads outside its folder"));
    // The worktree's place taken by a link out of the workspace: no start.
    let turned = held_dir.join(".worktrees/turned");
    std::os::unix::fs::symlink(&open_dir, &turned).unwrap();
    assert!(start_workspace(&s(&turned)).unwrap_err().contains("leads outside its folder"));
    let far_open = home.path().join("far-open");
    std::fs::create_dir_all(&far_open).unwrap();
    worktree_row(&open, &far_open);
    assert_eq!(start_workspace(&s(&far_open)), Ok(String::new()));
    // Which workspace it is can't be read: no start.
    let rename = |a: &str, b: &str| k2_core::db::shared().lock().execute(&format!("ALTER TABLE {a} RENAME TO {b}"), []).unwrap();
    rename("projects", "projects_away");
    assert!(start_workspace(&s(&wt(&open_dir))).is_err());
    rename("projects_away", "projects");
}

/// A tab in a worktree comes back as its own chat in a fenced workspace,
/// where its saved row is the workspace's; a workspace without a fence
/// keeps its rule (the exact folder).
#[test]
fn a_saved_tab_in_a_worktree_is_found_in_a_fenced_workspace() {
    let home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let conv = uuid::Uuid::new_v4().to_string();
    let tab = |ws: &str, dir: &Path| {
        let key = format!("tab-{}", uuid::Uuid::new_v4());
        let row = k2_core::db::schema::WorkspaceTabSession {
            project_id: ws.into(),
            pane_group_id: key[4..].into(),
            agent_name: key.clone(),
            session_id: Some(conv.clone()),
            command: Some("claude".into()),
            args_json: Some("[]".into()),
            cwd: Some(s(dir)),
            last_seen_at: 0,
            pinned_cols: None,
            pinned_rows: None,
            pinned_set_by: None,
        };
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::db::schema::WorkspaceTabSession::upsert(&conn, &row).expect("tab row");
        key
    };
    for (mode, found) in [("fence", true), ("off", false)] {
        let (id, dir) = workspace(home.path(), mode, mode);
        let wt = dir.join(".worktrees/k2-side");
        let key = tab(&id, &wt);
        let got = crate::v2_spawn::recovered_launch(&key, &s(&wt));
        assert_eq!(got.is_some(), found, "{mode}: {got:?}");
        if let Some((command, args)) = got {
            assert_eq!(command, "claude");
            assert!(args.windows(2).any(|a| a[0] == "--resume" && a[1] == conv), "{args:?}");
        }
        assert!(crate::v2_spawn::recovered_launch(&tab(&id, &dir), &s(&dir)).is_some(), "{mode}: in the workspace's own folder");
    }
}

/// `terminal spawn` naming one project from a folder of a fenced one: the
/// folder's workspace is the session's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_terminal_in_a_fenced_folder_is_that_workspaces_whatever_project_is_named() {
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let (_, open) = workspace(home.path(), &format!("open-{}", uuid::Uuid::new_v4()), "off");
    let (held, held_dir) = workspace(home.path(), &format!("held-{}", uuid::Uuid::new_v4()), "fence");
    let spawn = |cwd: &Path| {
        let p: HashMap<String, String> = [("command", "/bin/cat"), ("cwd", &s(cwd))].map(|(k, v)| (k.to_string(), v.to_string())).into();
        crate::terminal_routes::handle_terminal_spawn_background(&p, &s(&open))
    };
    // The unit tests have no exec helper that can fence (or no Landlock): a
    // start as the fenced workspace is refused rather than run without.
    let r = spawn(&held_dir.join(".worktrees/k2-side"));
    if r.status.starts_with("200") {
        let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
        let id = v["terminalId"].as_str().or(v["id"].as_str()).unwrap_or_default().to_string();
        assert_eq!(crate::session_token::workspace_for_session(&id), Some(held), "{}", r.body);
    } else {
        assert!(r.body.contains("fence") || r.body.contains("isolated"), "{}", r.body);
    }
    let r = spawn(&open.join(".worktrees/k2-side"));
    assert!(r.status.starts_with("200"), "{}", r.body);
    for (key, s) in crate::v2_session_map::snapshot() {
        if s.cwd.as_ref().is_some_and(|c| c.starts_with(home.path())) {
            crate::v2_session_map::unregister(&key);
            s.kill();
        }
    }
}

/// A folder of a fenced workspace never runs as another workspace's
/// session, whoever names it: through the app's door (a tab named by a
/// workspace's id) or the agent door (`project_id`). An id no workspace has
/// gives way to the folder's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fenced_folder_never_runs_as_another_workspace() {
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let (open, open_dir) = workspace(home.path(), &format!("open-{}", uuid::Uuid::new_v4()), "off");
    let (held, dir) = workspace(home.path(), &format!("held-{}", uuid::Uuid::new_v4()), "fence");
    let wt = dir.join(".worktrees/k2-side");
    let turned = dir.join(".worktrees/turned");
    // Nor does the fenced workspace's session start in another's folder.
    for at in [&open_dir, &open_dir.join(".worktrees/k2-side")] {
        if at == &open_dir {
            assert!(session_workspace(Some(&held), &s(at)).unwrap_err().contains("another workspace's folder"), "{}", at.display());
        } else {
            assert_eq!(session_workspace(Some(&held), &s(at)).as_deref(), Ok(held.as_str()), "a folder in it that names no workspace: as before");
        }
    }
    assert_eq!(session_workspace(Some(&open), &s(&open_dir)).as_deref(), Ok(open.as_str()));
    std::os::unix::fs::symlink(home.path(), &turned).unwrap();
    let unknown = uuid::Uuid::new_v4().to_string();
    for at in [&dir, &wt] {
        assert!(session_workspace(Some(&open), &s(at)).unwrap_err().contains("folder fence is on"), "{}", at.display());
        assert_eq!(session_workspace(Some(&held), &s(at)).as_deref(), Ok(held.as_str()));
        assert_eq!(session_workspace(Some(&unknown), &s(at)).as_deref(), Ok(held.as_str()));
        assert_eq!(session_workspace(None, &s(at)).as_deref(), Ok(held.as_str()));
    }
    assert!(session_workspace(Some(&held), &s(&turned)).is_err(), "named by its own id, a link out of it still doesn't start");
    // The doors.
    let r = crate::v2_spawn::handle_v2_spawn(serde_json::json!({ "agent_name": open, "cwd": s(&wt), "command": "/bin/cat" }).to_string().as_bytes());
    assert!(r.status.starts_with("409") && r.body.contains("start_folder_refused"), "{} {}", r.status, r.body);
    let e = crate::spawn::spawn_agent_session_v2_blocking(crate::spawn::SpawnWorkspaceSessionRequest {
        agent_name: format!("tab-{}", uuid::Uuid::new_v4()),
        project_id: Some(open.clone()),
        cwd: s(&wt),
        command: Some("/bin/cat".into()),
        cols: 80,
        rows: 24,
        ..Default::default()
    })
    .expect_err("refused");
    assert!(e.contains("folder fence is on"), "{e}");
}

/// A fenced agent's passport on the launch, with an inbox item next: no
/// worktree is made for it, and the item stays. A person's launch isn't
/// held to that.
#[test]
fn a_fenced_passports_launch_makes_no_worktree() {
    let home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let (held, dir) = workspace(home.path(), "held", "fence");
    let item = k2_core::workspace::scheduler::agent_work_dir(&s(&dir), "scout", "inbox").join("task.md");
    std::fs::create_dir_all(item.parent().unwrap()).unwrap();
    std::fs::write(&item, "---\ntitle: Next\npriority: high\n---\n\nbody\n").unwrap();
    let mut p: HashMap<String, String> = [("agent", "scout"), ("command", "true")].map(|(k, v)| (k.to_string(), v.to_string())).into();
    p.insert(crate::caller_workspace::PRINCIPAL_BOUND_KEY.into(), "1".into());
    p.insert("project_id".into(), held);
    let r = crate::agents_routes::handle_agents_launch(&p, &s(&dir));
    assert_eq!(r.status, "403 Forbidden", "{}", r.body);
    assert!(r.body.contains(FENCED_GIT), "{}", r.body);
    assert!(item.is_file(), "the item stays");
    // A person's: it goes on to git, which this folder isn't.
    p.remove(crate::caller_workspace::PRINCIPAL_BOUND_KEY);
    let r = crate::agents_routes::handle_agents_launch(&p, &s(&dir));
    assert!(!r.body.contains(FENCED_GIT) && r.body.contains("orktree"), "{}", r.body);
}

/// The older terminal has no fence to run in: none in a fenced workspace's
/// folder or its worktrees. In any other folder it goes on.
#[test]
fn no_older_terminal_starts_in_a_fenced_workspace() {
    let home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let (_, held) = workspace(home.path(), "held", "fence");
    let (_, open) = workspace(home.path(), "open", "off");
    let create = |dir: &Path| {
        let body = serde_json::json!({ "id": uuid::Uuid::new_v4().to_string(), "cwd": s(dir), "command": "true" });
        crate::terminal_lifecycle_routes::handle_create(body.to_string().as_bytes())
    };
    // By `~` too: the home is expanded before anything is checked.
    for dir in [held.clone(), held.join(".worktrees/k2-side/src"), PathBuf::from("~/held"), PathBuf::from("~/held/.worktrees/k2-side")] {
        let r = create(&dir);
        assert_eq!(r.status, "409 Conflict", "{}", r.body);
        assert!(r.body.contains("fence_needs_new_tab"), "{}", r.body);
    }
    for dir in [open.clone(), open.join(".worktrees/k2-side/src")] {
        assert!(!create(&dir).body.contains("fence_needs_new_tab"));
    }
}

/// Which older terminals are in a folder: by its name or where it really
/// is, never a folder whose name only begins the same.
#[test]
fn an_older_terminal_is_in_a_folder_by_either_name() {
    let home = crate::test_support::TempHome::new();
    let ws = home.path().join("ws");
    std::fs::create_dir_all(ws.join("sub")).unwrap();
    std::fs::create_dir_all(home.path().join("ws-x")).unwrap();
    let alias = home.path().join("alias");
    std::os::unix::fs::symlink(&ws, &alias).unwrap();
    let in_folder = crate::terminal_lifecycle_routes::in_folder;
    for cwd in [ws.clone(), ws.join("sub"), alias.clone(), alias.join("sub")] {
        assert!(in_folder(&s(&cwd), &s(&ws)) && in_folder(&s(&cwd), &s(&alias)), "{}", cwd.display());
        assert!(in_folder(&format!("{}/", s(&cwd)), &format!("{}/", s(&ws))), "{}", cwd.display());
    }
    assert!(!in_folder(&s(&home.path().join("ws-x")), &s(&ws)));
    assert!(!in_folder(&s(&ws), ""));
}
