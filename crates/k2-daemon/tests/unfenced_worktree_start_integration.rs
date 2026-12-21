//! A workspace without a folder fence: what its sessions start with (the
//! program's arguments, its whole environment, whether it is confined) goes
//! by the workspace alone, in its folder, a worktree or a folder inside it,
//! and another workspace's fence changes nothing for it.
//!
//! Each start is printed (`START …`), its ids and paths by name, so two
//! builds can be compared line by line.
#![cfg(target_os = "linux")]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn text(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// Every id (a UUID, with or without dashes) as `<id>`.
fn without_ids(s: &str) -> String {
    let (b, mut out, mut i) = (s.as_bytes(), String::new(), 0);
    let hex = |r: std::ops::Range<usize>| b.get(r).is_some_and(|x| x.iter().all(u8::is_ascii_hexdigit));
    while i < b.len() {
        let dashed = hex(i..i + 8) && b.get(i + 8) == Some(&b'-') && hex(i + 9..i + 13) && b.get(i + 13) == Some(&b'-') && hex(i + 14..i + 18) && b.get(i + 18) == Some(&b'-') && hex(i + 19..i + 23) && b.get(i + 23) == Some(&b'-') && hex(i + 24..i + 36);
        let step = if dashed { 36 } else if hex(i..i + 32) { 32 } else { 0 };
        if step > 0 {
            out.push_str("<id>");
            i += step;
        } else {
            let c = s[i..].chars().next().unwrap();
            out.push(c);
            i += c.len_utf8();
        }
    }
    out
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_workspace_without_a_fence_starts_as_it_does_whatever_another_has() {
    for k in std::env::vars().map(|(k, _)| k).filter(|k| ["K2_", "K2SO_", "K5_", "CLAUDE_"].iter().any(|p| k.starts_with(p))).collect::<Vec<_>>() {
        std::env::remove_var(k);
    }
    let temp = k2_core::test_env::TempHome::under(Path::new("/var/tmp"));
    let home: PathBuf = temp.path().to_path_buf();
    k2_core::db::init_for_tests();
    k2_daemon::v2_session_map::clear_for_tests();
    let bin = home.join(".local/bin");
    std::fs::create_dir_all(&bin).unwrap();
    k2_core::test_env::write_executable(
        &bin.join("claude"),
        "#!/bin/sh\ncase \"$1\" in --help|--version) exit 0;; esac\n\
         { for a in \"$@\"; do printf 'ARG %s\\n' \"$a\"; done; env | sort; grep NoNewPrivs /proc/self/status\n\
         \x20 if read x < \"$HOME/outside\"; then echo OUTSIDE read; else echo OUTSIDE closed; fi; } > start.part 2>/dev/null\n\
         mv start.part start.txt\nexec sleep 300\n",
    );
    std::env::set_var("K2_TEST_AGENT_SHIM_DIR", &bin);
    std::fs::write(home.join("outside"), "x\n").unwrap();

    let ws = home.join("ws/open");
    let wt = ws.join(".worktrees/k2-side");
    std::fs::create_dir_all(wt.join("src")).unwrap();
    let held = home.join("ws/held");
    std::fs::create_dir_all(&held).unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    let row = |id: &str, dir: &Path, name: &str, mode: &str| {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("INSERT INTO projects (id, path, name, handle, isolation_mode) VALUES (?1, ?2, ?3, ?3, ?4)", [id, text(dir).as_str(), name, mode]).unwrap();
    };
    row(&id, &ws, "open", "off");
    k2_core::cli_folder_trust::bypass_consent::accept(&id, "rosita").expect("accept");
    // A repository, with an agent and a work item for the launch and the
    // delegate; a link to the worktree; the older kind of terminal's events.
    let git = |args: &[&str]| {
        let o = std::process::Command::new("git").arg("-C").arg(&ws).args(["-c", "user.name=t", "-c", "user.email=t@example.com"]).args(args).output().unwrap();
        assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    };
    std::fs::write(ws.join(".gitignore"), ".worktrees/\n").unwrap();
    git(&["init", "-q", "-b", "main"]);
    git(&["add", ".gitignore"]);
    git(&["commit", "-q", "-m", "one"]);
    std::fs::create_dir_all(ws.join(".k2so/agents/builder")).unwrap();
    std::fs::write(ws.join(".k2so/agents/builder/AGENT.md"), "---\nname: builder\ntype: custom\nrole: test\n---\n\nBuild.\n").unwrap();
    let link = home.join("side-link");
    std::os::unix::fs::symlink(&wt, &link).unwrap();
    k2_daemon::terminal_event_sink::register(tokio::sync::broadcast::channel::<k2_daemon::events::WireEvent>(64).0);
    let claude = text(&bin.join("claude"));
    let conv = uuid::Uuid::new_v4().to_string();

    // What a start wrote, as lines that can be compared.
    let lines_of = |at: &str, said: &str, of: Option<String>, all: &mut Vec<String>| {
        let of = of.unwrap_or_else(|| panic!("{at}: a passport"));
        all.push(format!("{at} | workspace {}", if of == id { "this one" } else if of.is_empty() { "none" } else { "another" }));
        let number = said.lines().find_map(|l| l.strip_prefix("K2_SIDECAR_NAME=")).unwrap_or("none").to_string();
        for l in said.lines() {
            let l = match l.split_once('=') {
                Some((k, _)) if k.contains("TOKEN") => format!("{k}=<set>"),
                Some((k, v)) if k.ends_with("SIDECAR_NAME") && v == number => format!("{k}=<number>"),
                _ => l.replace(&text(&home), "<home>").replace(&format!("open/{number}"), "open/<number>"),
            };
            all.push(format!("{at} | {}", without_ids(&l)));
        }
    };
    let said_in = |dir: &Path| -> String {
        let f = dir.join("start.txt");
        let t = Instant::now();
        while !f.is_file() {
            assert!(t.elapsed() < Duration::from_secs(40), "waited for {}", f.display());
            std::thread::sleep(Duration::from_millis(50));
        }
        let said = std::fs::read_to_string(&f).unwrap();
        std::fs::remove_file(&f).unwrap();
        said
    };
    let of_key = |key: &str| {
        let s = k2_daemon::v2_session_map::lookup_by_agent_name(key).unwrap_or_else(|| panic!("{key} live"));
        k2_daemon::session_token::workspace_for_session(&s.session_id.to_string())
    };
    let end = |key: &str| {
        if let Some(s) = k2_daemon::v2_session_map::unregister(key) {
            s.kill();
        }
    };
    let app = |tab: &str, dir: &Path, command: Option<&str>| {
        let mut body = serde_json::json!({ "agent_name": tab, "cwd": text(dir), "cols": 100, "rows": 30 });
        if let Some(c) = command {
            body["command"] = c.into();
            body["args"] = serde_json::json!(["--dangerously-skip-permissions"]);
        }
        let r = k2_daemon::v2_spawn::handle_v2_spawn_opened(body.to_string().as_bytes(), true, None, Some("owner".into()));
        assert!(r.status.starts_with("200"), "{} {}", r.status, r.body);
    };
    // The starts the app and K5 make by themselves, and the older terminal.
    let more = |all: &mut Vec<String>| {
        // Through a link to the worktree.
        let tab = format!("tab-{}", uuid::Uuid::new_v4());
        app(&tab, &link, Some("claude"));
        lines_of("+app link", &said_in(&wt), of_key(&tab), all);
        end(&tab);
        // A saved tab brought back with no command, then refreshed.
        let tab = format!("tab-{}", uuid::Uuid::new_v4());
        {
            let row = k2_core::db::schema::WorkspaceTabSession {
                project_id: id.clone(),
                pane_group_id: tab[4..].into(),
                agent_name: tab.clone(),
                session_id: Some(conv.clone()),
                command: Some("claude".into()),
                args_json: Some(serde_json::json!(["--session-id", conv]).to_string()),
                cwd: Some(text(&ws)),
                last_seen_at: 0,
                pinned_cols: None,
                pinned_rows: None,
                pinned_set_by: None,
            };
            let db = k2_core::db::shared();
            let conn = db.lock();
            k2_core::db::schema::WorkspaceTabSession::upsert(&conn, &row).unwrap();
        }
        app(&tab, &ws, None);
        lines_of("+app restored", &said_in(&ws), of_key(&tab), all);
        let r = k2_daemon::v2_spawn::handle_v2_refresh(serde_json::json!({ "agent_name": tab, "cwd": text(&ws) }).to_string().as_bytes());
        assert!(r.status.starts_with("200"), "refresh: {} {}", r.status, r.body);
        lines_of("+refresh", &said_in(&ws), of_key(&tab), all);
        end(&tab);
        // The same in the worktree: nothing is saved for it, so no agent starts.
        let tab = format!("tab-{}", uuid::Uuid::new_v4());
        app(&tab, &wt, None);
        std::thread::sleep(Duration::from_secs(2));
        all.push(format!("+app restored in the worktree | agent started: {}", wt.join("start.txt").is_file()));
        end(&tab);
        // k5 terminal spawn, in the background.
        let p: std::collections::HashMap<String, String> = [("command", "claude".to_string()), ("cwd", text(&wt))].map(|(k, v)| (k.to_string(), v)).into();
        let r = k2_daemon::terminal_routes::handle_terminal_spawn_background(&p, &text(&ws));
        assert!(r.status.starts_with("200"), "terminal spawn: {} {}", r.status, r.body);
        let sid = serde_json::from_str::<serde_json::Value>(&r.body).unwrap()["terminalId"].as_str().expect("terminalId").to_string();
        lines_of("+terminal spawn", &said_in(&wt), k2_daemon::session_token::workspace_for_session(&sid), all);
        for (key, s) in k2_daemon::v2_session_map::snapshot() {
            if s.session_id.to_string() == sid {
                end(&key);
            }
        }
        // The agent's launch (no work item: in the workspace's folder).
        let p: std::collections::HashMap<String, String> = [("agent", "builder")].map(|(k, v)| (k.to_string(), v.to_string())).into();
        let r = k2_daemon::agents_routes::handle_agents_launch(&p, &text(&ws));
        assert!(r.status.starts_with("200"), "launch: {} {}", r.status, r.body);
        lines_of("+launch", &said_in(&ws), of_key(&id), all);
        end(&id);
        // A work item handed to it: a new worktree.
        let item = ws.join(".k2so/inbox/fix-it.md");
        std::fs::create_dir_all(item.parent().unwrap()).unwrap();
        std::fs::write(&item, "---\ntitle: Fix it\npriority: high\ntype: task\n---\nPlease.\n").unwrap();
        let p: std::collections::HashMap<String, String> = [("target", "builder".to_string()), ("file", text(&item))].map(|(k, v)| (k.to_string(), v)).into();
        let r = k2_daemon::agents_routes::handle_agents_delegate(&p, &text(&ws));
        assert_eq!(r.status, "200 OK", "delegate: {}", r.body);
        let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
        let made = PathBuf::from(v["worktreePath"].as_str().expect("worktreePath"));
        lines_of("+delegate", &said_in(&made), of_key("builder"), all);
        end("builder");
        git(&["worktree", "remove", "--force", &text(&made)]);
        git(&["branch", "-D", v["branch"].as_str().expect("branch")]);
        std::fs::remove_dir_all(ws.join(".k2so/agents/builder/work")).unwrap();
        k2_core::db::shared().lock().execute("DELETE FROM workspaces WHERE worktree_path = ?1", [text(&made)]).unwrap();
        // The older kind of terminal.
        let tid = uuid::Uuid::new_v4().to_string();
        let body = serde_json::json!({ "id": tid, "cwd": text(&wt), "command": claude, "args": ["--dangerously-skip-permissions"], "cols": 100, "rows": 30 });
        let r = k2_daemon::terminal_lifecycle_routes::handle_create(body.to_string().as_bytes());
        assert!(r.status.starts_with("200"), "terminal create: {} {}", r.status, r.body);
        lines_of("+older terminal", &said_in(&wt), k2_daemon::session_token::workspace_for_session(&tid), all);
        let r = k2_daemon::terminal_lifecycle_routes::handle_kill(serde_json::json!({ "id": tid }).to_string().as_bytes());
        assert!(r.status.starts_with("200"), "{}", r.body);
    };

    let round = || -> Vec<String> {
        let mut all = Vec::new();
        for (door, dir, named) in [
            ("app", &ws, false),
            ("app", &wt, false),
            ("app", &wt.join("src"), false),
            ("agent", &ws, false),
            ("agent", &wt, false),
            ("agent", &wt, true),
        ] {
            let tab = format!("tab-{}", uuid::Uuid::new_v4());
            let args = vec!["--dangerously-skip-permissions".to_string()];
            if door == "app" {
                let body = serde_json::json!({ "agent_name": tab, "cwd": text(dir), "command": "claude", "args": args, "cols": 100, "rows": 30 });
                let r = k2_daemon::v2_spawn::handle_v2_spawn_opened(body.to_string().as_bytes(), true, None, Some("owner".into()));
                assert!(r.status.starts_with("200"), "{} {}", r.status, r.body);
            } else {
                k2_daemon::spawn::spawn_agent_session_v2_blocking(k2_daemon::spawn::SpawnWorkspaceSessionRequest {
                    agent_name: tab.clone(),
                    project_id: named.then(|| id.clone()),
                    cwd: text(dir),
                    command: Some("claude".into()),
                    args: Some(args),
                    cols: 100,
                    rows: 30,
                    canonical_key: Some(tab.clone()),
                    ..Default::default()
                })
                .expect("starts");
            }
            let said = said_in(dir);
            // Its passport ends with it: read first.
            let of = of_key(&tab);
            end(&tab);
            let at = format!("{door} {}{}", dir.strip_prefix(&home).unwrap().display(), if named { " named" } else { "" });
            lines_of(&at, &said, of, &mut all);
        }
        more(&mut all);
        all
    };

    let alone = round();
    for l in &alone {
        println!("START {l}");
    }
    // As free as this test's own process is (a compute job sets the flag).
    let own = std::fs::read_to_string("/proc/self/status").unwrap();
    let own = own.lines().find(|l| l.starts_with("NoNewPrivs")).expect("the kernel says it").to_string();
    // The first six (the others are compared below and with the base).
    let count = |l: &str| alone.iter().filter(|x| !x.starts_with('+') && x.ends_with(&format!("| {l}"))).count();
    assert_eq!((count("OUTSIDE read"), count(&own)), (6, 6), "confined by nothing");
    assert_eq!((count("workspace this one"), count("workspace none")), (3, 3), "a tab in a worktree names no workspace, unless its caller does");
    assert_eq!(count("ARG --settings"), 3, "the accepted question goes with the workspace the caller names, or its own folder");
    row(&uuid::Uuid::new_v4().to_string(), &held, "held", "fence");
    let beside = round();
    let differs: Vec<_> = alone.iter().zip(&beside).filter(|(a, b)| a != b).collect();
    assert!(differs.is_empty() && alone.len() == beside.len(), "another workspace's fence changed a start: {differs:?}");
}
