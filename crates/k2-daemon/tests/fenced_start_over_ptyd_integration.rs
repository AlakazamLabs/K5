//! A fenced agent's start through the real pieces: the daemon's spawn path,
//! the terminal host (k2-ptyd), the exec helper (the k2-daemon binary) and a
//! real Landlock fence. The session's variables reach its program and
//! nothing of the helper's own does; none acts on the helper.
//!
//! `K2_PTYD_BIN` names the terminal host to start: the one this tree builds
//! when unset, or a released one (an updated daemon runs beside a terminal
//! host that started before the update).
//!
//! Linux with Landlock:
//! `cargo nextest run -p k2-daemon --test fenced_start_over_ptyd_integration --run-ignored only`.
//!
//! Each test starts the terminal host of its own temp home (a test build
//! keys the host by `$HOME`, and the home's drop stops it), so the tests
//! pass in any order, in one process or one each. They take turns on the
//! environment, which they change.
#![cfg(target_os = "linux")]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn wait_for(what: &str, f: impl Fn() -> bool) {
    let t = Instant::now();
    while !f() {
        assert!(t.elapsed() < Duration::from_secs(40), "waited for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// NUL-separated `NAME=value` as `/proc/<pid>/environ` holds it.
fn environ(p: &Path) -> BTreeMap<String, String> {
    let raw = std::fs::read(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
    raw.split(|b| *b == 0).filter_map(|kv| String::from_utf8_lossy(kv).split_once('=').map(|(k, v)| (k.to_string(), v.to_string()))).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "applies a real Landlock fence: run with --ignored on a Linux box with Landlock"]
async fn a_fenced_session_gets_its_environment_and_nothing_of_the_helpers() {
    // The environment is the process's: tests in one process take turns.
    let _env = k2_core::test_env::lock();
    k2_core::agent_fence::landlock_abi().expect("this kernel has Landlock");
    let ptyd = k2_core::test_env::workspace_bin("K2_PTYD_BIN", "k2-ptyd", "k2-ptyd");
    for k in std::env::vars().map(|(k, _)| k).filter(|k| k.starts_with("K2_") || k.starts_with("K2SO_") || k.starts_with("K5_")).collect::<Vec<_>>() {
        std::env::remove_var(k);
    }
    // Not under /tmp, whose every entry the fence would list; short enough
    // for the sockets under it.
    let temp = k2_core::test_env::TempHome::under(Path::new("/var/tmp"));
    let home: PathBuf = temp.path().to_path_buf();
    std::env::set_var("K2_PTYD_BIN", &ptyd);
    k2_core::agent_cgroup::set_exec_helper(PathBuf::from(env!("CARGO_BIN_EXE_k2-daemon")));
    k2_core::db::init_for_tests();
    k2_daemon::v2_session_map::clear_for_tests();

    let project = home.join("ws/fenced");
    std::fs::create_dir_all(project.join(".k2/agent")).unwrap();
    std::fs::write(home.join("outside"), "x\n").unwrap();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT OR REPLACE INTO projects (id, path, name, agent_mode, agent_enabled, isolation_mode) VALUES ('fenced-ws', ?1, 'fenced', 'custom', 1, 'fence')",
            [project.to_string_lossy().as_ref()],
        )
        .unwrap();
    }
    k2_core::test_env::write_executable(
        &project.join("run.sh"),
        "#!/bin/sh\necho $$ > pid.txt\ncat /proc/$$/environ > environ.txt\nif read x < ../../outside; then echo read > outside.txt; else echo refused > outside.txt; fi\necho READY\nread line\n",
    );
    std::fs::write(
        project.join(".k2/agent/AGENT.md"),
        "---\nname: fenced\ntype: custom\nlaunch:\n  command: ./run.sh\n  env:\n    A_MARK: \"a=b c\"\n    LD_DEBUG: statistics\n    LD_DEBUG_OUTPUT: loader\n    EMPTY: \"\"\n    SSH_AUTH_SOCK: /session/agent\n---\n# fenced\n",
    )
    .unwrap();

    let path = project.to_string_lossy().into_owned();
    k2_daemon::canonical_session::ensure_canonical_session(&path).expect("the fenced session starts");
    let s = k2_daemon::v2_session_map::lookup_by_agent_name("fenced-ws").expect("live");
    assert_eq!(s.backend_name(), "ptyd", "the terminal host runs it: {}", k2_core::terminal::ptyd::status_line());
    let out = project.join("outside.txt");
    wait_for("the program", || out.is_file() && std::fs::read_to_string(&out).is_ok_and(|t| t.ends_with('\n')));

    assert_eq!(std::fs::read_to_string(&out).unwrap().trim(), "refused", "the program runs fenced");
    let env = environ(&project.join("environ.txt"));
    assert_eq!(env.get("A_MARK").map(String::as_str), Some("a=b c"), "{env:?}");
    assert_eq!(env.get("LD_DEBUG").map(String::as_str), Some("statistics"));
    for k in env.keys() {
        assert!(!k.starts_with(k2_core::agent_fence::ENV_SPEC), "{k} is left in the program's environment");
    }
    assert!(env.get("PATH").is_some_and(|p| !p.is_empty()) && env.contains_key("TERM"), "{env:?}");
    assert_eq!(env.get("EMPTY").map(String::as_str), Some(""), "an empty value stays one");
    assert!(!env.contains_key("SSH_AUTH_SOCK") && env.get("TMPDIR").is_some_and(|t| t.contains("/agents/fenced-ws/tmp")), "the fence's own names win: {env:?}");
    // The session's variables reach the program only.
    let pid = s.child_pid().expect("pid");
    let script = std::fs::read_to_string(project.join("pid.txt")).unwrap().trim().to_string();
    let files: Vec<String> = std::fs::read_dir(&project).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with("loader.")).collect();
    assert!(!files.is_empty(), "the setting acts on the program");
    for f in &files {
        assert!(f != &format!("loader.{pid}") || script == pid.to_string(), "the exec helper runs with its own fixed environment; session variables apply to the program only: {files:?}");
        let text = std::fs::read_to_string(project.join(f)).unwrap();
        assert_eq!(text.matches("total startup time in dynamic loader").count(), 1, "{f} (the session is {pid}): one program wrote it\n{text}");
    }
    s.kill();
}

/// A fenced workspace's session in a worktree, through every start that
/// brings one up: the sidecar's own and the app's (the same tab again, and
/// one in a folder of the worktree). Each is fenced and can
/// work: git commits, the workspace's `.k2` and the worktree's own Claude
/// Code project folder are open. The same starts in a workspace without a
/// fence run without one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "applies a real Landlock fence: run with --ignored on a Linux box with Landlock"]
async fn a_session_in_a_worktree_is_fenced_and_works_however_it_starts() {
    // The environment is the process's: tests in one process take turns.
    let _env = k2_core::test_env::lock();
    k2_core::agent_fence::landlock_abi().expect("this kernel has Landlock");
    let ptyd = k2_core::test_env::workspace_bin("K2_PTYD_BIN", "k2-ptyd", "k2-ptyd");
    for k in std::env::vars().map(|(k, _)| k).filter(|k| k.starts_with("K2_") || k.starts_with("K2SO_") || k.starts_with("K5_")).collect::<Vec<_>>() {
        std::env::remove_var(k);
    }
    let temp = k2_core::test_env::TempHome::under(Path::new("/var/tmp"));
    let home: PathBuf = temp.path().to_path_buf();
    std::env::set_var("K2_PTYD_BIN", &ptyd);
    k2_core::agent_cgroup::set_exec_helper(PathBuf::from(env!("CARGO_BIN_EXE_k2-daemon")));
    k2_core::db::init_for_tests();
    k2_daemon::v2_session_map::clear_for_tests();
    std::fs::write(home.join("outside"), "x\n").unwrap();
    let text = |p: &Path| p.to_string_lossy().into_owned();

    for (name, mode, fenced) in [("held", "fence", true), ("open", "off", false)] {
        let ws = home.join("ws").join(name);
        std::fs::create_dir_all(ws.join(".k2")).unwrap();
        let git = |args: &[&str]| {
            let o = std::process::Command::new("git").arg("-C").arg(&ws).args(["-c", "user.name=t", "-c", "user.email=t@example.com"]).args(args).output().unwrap();
            assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
            String::from_utf8_lossy(&o.stdout).trim().to_string()
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["commit", "-q", "--allow-empty", "-m", "one"]);
        git(&["worktree", "add", "-q", "-b", "k2/side", ".worktrees/k2-side"]);
        let wt = ws.join(".worktrees/k2-side");
        std::fs::create_dir_all(wt.join("src")).unwrap();
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.execute(
                "INSERT OR REPLACE INTO projects (id, path, name, agent_mode, agent_enabled, isolation_mode) VALUES (?1, ?2, ?1, 'custom', 1, ?3)",
                [name, text(&ws).as_str(), mode],
            )
            .unwrap();
        }
        // The program's answer: one word a check, in the folder it runs in.
        let program = ws.join("run.sh");
        k2_core::test_env::write_executable(
            &program,
            &format!(
                "#!/bin/sh\nchat={projects}/$(pwd -P | sed 's/[^A-Za-z0-9-]/-/g')\nmkdir -p \"$chat\" 2>/dev/null\n\
                 is() {{ if sh -c \"$2\" 2>/dev/null; then echo \"$1=yes\"; else echo \"$1=no\"; fi; }}\n\
                 {{ is outside_read 'read x < {outside}'\nis outside_write 'echo y > {outside}-made'\n\
                 is chat 'echo turn > '\"$chat\"'/chat.jsonl'\nis dot_k2 'echo n > {ws}/.k2/note'\n\
                 is commit 'git -c user.name=t -c user.email=t@example.com commit -q --allow-empty -m '\"$$\"\necho end; }} > answer.part\nmv answer.part answer.txt\nexec sleep 300\n",
                projects = home.join(".claude/projects").display(),
                outside = home.join("outside").display(),
                ws = ws.display(),
            ),
        );
        let answer = |dir: &Path| {
            let f = dir.join("answer.txt");
            wait_for(&format!("{name}: {}", f.display()), || f.is_file());
            let got = std::fs::read_to_string(&f).unwrap().split_whitespace().collect::<Vec<_>>().join(" ");
            std::fs::remove_file(&f).unwrap();
            let _ = std::fs::remove_file(home.join("outside-made"));
            got
        };
        let out = if fenced { "no" } else { "yes" };
        let works = format!("outside_read={out} outside_write={out} chat=yes dot_k2=yes commit=yes end");
        let known = |tab: &str| {
            let s = k2_daemon::v2_session_map::lookup_by_agent_name(tab).expect("live");
            k2_daemon::session_token::workspace_for_session(&s.session_id.to_string())
        };
        let end = |tab: &str| {
            let s = k2_daemon::v2_session_map::unregister(tab).expect("live");
            s.kill();
        };
        let tab = format!("tab-{}", uuid::Uuid::new_v4());
        let app = |tab: &str, dir: &Path| {
            let body = serde_json::json!({
                "agent_name": tab, "cwd": text(dir), "command": text(&program), "args": [], "cols": 100, "rows": 30,
            });
            let r = k2_daemon::v2_spawn::handle_v2_spawn_opened(body.to_string().as_bytes(), true, None, Some("owner".into()));
            assert!(r.status.starts_with("200"), "{name}: {} {}", r.status, r.body);
        };

        k2_daemon::spawn::spawn_agent_session_v2_blocking(k2_daemon::spawn::SpawnWorkspaceSessionRequest {
            agent_name: tab.clone(),
            project_id: Some(name.into()),
            cwd: text(&wt),
            command: Some(text(&program)),
            cols: 100,
            rows: 30,
            canonical_key: Some(tab.clone()),
            ..Default::default()
        })
        .expect("the sidecar starts");
        assert_eq!(answer(&wt), works, "{name}: the sidecar's own start");
        assert_eq!(known(&tab).as_deref(), Some(name));
        end(&tab);

        app(&tab, &wt);
        assert_eq!(answer(&wt), works, "{name}: the app starts the tab again");
        assert_eq!(known(&tab).as_deref(), Some(if fenced { name } else { "" }), "{name}");
        end(&tab);

        let inside = format!("tab-{}", uuid::Uuid::new_v4());
        app(&inside, &wt.join("src"));
        assert_eq!(answer(&wt.join("src")), works, "{name}: a folder in the worktree");
        end(&inside);
        let commits: usize = git(&["rev-list", "--count", "k2/side"]).parse().unwrap();
        assert_eq!(commits, 4, "{name}: each start committed on the worktree's branch");

        // The agent puts a link out of the workspace in its worktree's
        // place: the tab doesn't start there, with a fence or without one.
        if fenced {
            let away = home.join("away");
            std::fs::create_dir_all(&away).unwrap();
            std::fs::rename(&wt, ws.join(".worktrees/moved")).unwrap();
            std::os::unix::fs::symlink(&away, &wt).unwrap();
            let body = serde_json::json!({ "agent_name": tab, "cwd": text(&wt), "command": text(&program), "args": [], "cols": 100, "rows": 30 });
            let r = k2_daemon::v2_spawn::handle_v2_spawn_opened(body.to_string().as_bytes(), true, None, Some("owner".into()));
            assert!(r.status.starts_with("409") && r.body.contains("start_folder_refused"), "{} {}", r.status, r.body);
            assert!(k2_daemon::v2_session_map::lookup_by_agent_name(&tab).is_none(), "nothing runs");
        }
    }
}

/// A chat in a fenced workspace's worktree is saved where its CLI looks for
/// it and is there again: when the app brings the restored tab back with no
/// command, and at a refresh. A work item handed to an agent of the
/// workspace starts fenced too, and asks its own questions.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "applies a real Landlock fence: run with --ignored on a Linux box with Landlock"]
async fn a_chat_in_a_fenced_worktree_is_saved_and_resumed() {
    // The environment is the process's: tests in one process take turns.
    let _env = k2_core::test_env::lock();
    k2_core::agent_fence::landlock_abi().expect("this kernel has Landlock");
    let ptyd = k2_core::test_env::workspace_bin("K2_PTYD_BIN", "k2-ptyd", "k2-ptyd");
    for k in std::env::vars().map(|(k, _)| k).filter(|k| k.starts_with("K2_") || k.starts_with("K2SO_") || k.starts_with("K5_") || k == "CLAUDE_CONFIG_DIR").collect::<Vec<_>>() {
        std::env::remove_var(k);
    }
    let temp = k2_core::test_env::TempHome::under(Path::new("/var/tmp"));
    let home: PathBuf = temp.path().to_path_buf();
    std::env::set_var("K2_PTYD_BIN", &ptyd);
    k2_core::agent_cgroup::set_exec_helper(PathBuf::from(env!("CARGO_BIN_EXE_k2-daemon")));
    k2_core::db::init_for_tests();
    k2_daemon::v2_session_map::clear_for_tests();
    std::fs::write(home.join("outside"), "x\n").unwrap();

    // The CLI's stand-in: a new chat is saved under its id, `--resume` adds
    // to one that is there, and each says what it did in `answer.txt`.
    let bin = home.join(".local/bin");
    std::fs::create_dir_all(&bin).unwrap();
    k2_core::test_env::write_executable(
        &bin.join("claude"),
        "#!/bin/sh\ncase \"$1\" in --help|--version) exit 0;; esac\n\
         dir=\"$HOME/.claude/projects/$(pwd -P | sed 's/[^A-Za-z0-9-]/-/g')\"\nhow=none pair=no\nmkdir -p \"$dir\" 2>/dev/null\n\
         while [ $# -gt 0 ]; do\n  case \"$1\" in\n    --session-id) if echo '{\"cwd\":\"/x\"}' > \"$dir/$2.jsonl\"; then how=new; else how=unsaved; fi;;\n\
         \x20   --resume) if [ -s \"$dir/$2.jsonl\" ] && echo '{}' >> \"$dir/$2.jsonl\"; then how=resumed; else how=lost; fi;;\n\
         \x20   --settings) pair=yes;;\n  esac\n  shift\ndone 2>/dev/null\n\
         if read x < \"$HOME/outside\"; then out=yes; else out=no; fi 2>/dev/null\n\
         echo \"chat=$how outside=$out pair=$pair\" > answer.part && mv answer.part answer.txt\nexec sleep 300\n",
    );
    std::env::set_var("K2_TEST_AGENT_SHIM_DIR", &bin);

    let ws = home.join("ws/held");
    std::fs::create_dir_all(ws.join(".k2so/agents/builder")).unwrap();
    std::fs::write(ws.join(".k2so/agents/builder/AGENT.md"), "---\nname: builder\ntype: custom\nrole: test\n---\n\nBuild.\n").unwrap();
    let git = |args: &[&str]| {
        let o = std::process::Command::new("git").arg("-C").arg(&ws).args(["-c", "user.name=t", "-c", "user.email=t@example.com"]).args(args).output().unwrap();
        assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["commit", "-q", "--allow-empty", "-m", "one"]);
    git(&["worktree", "add", "-q", "-b", "k2/side", ".worktrees/k2-side"]);
    let wt = ws.join(".worktrees/k2-side");
    let text = |p: &Path| p.to_string_lossy().into_owned();
    let id = uuid::Uuid::new_v4().to_string();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT OR REPLACE INTO projects (id, path, name, handle, agent_mode, agent_enabled, isolation_mode) VALUES (?1, ?2, 'held', 'held', 'custom', 1, 'fence')",
            [id.as_str(), text(&ws).as_str()],
        )
        .unwrap();
    }
    k2_core::cli_folder_trust::bypass_consent::accept(&id, "rosita").expect("accept");
    let answer = |dir: &Path, what: &str| {
        let f = dir.join("answer.txt");
        wait_for(&format!("{what}: {}", f.display()), || f.is_file());
        let got = std::fs::read_to_string(&f).unwrap().trim().to_string();
        std::fs::remove_file(&f).unwrap();
        got
    };
    let known = |key: &str| {
        let s = k2_daemon::v2_session_map::lookup_by_agent_name(key).expect("live");
        k2_daemon::session_token::workspace_for_session(&s.session_id.to_string())
    };

    // A sidecar's first start.
    let conv = uuid::Uuid::new_v4().to_string();
    let tab = format!("tab-{}", uuid::Uuid::new_v4());
    k2_daemon::spawn::spawn_agent_session_v2_blocking(k2_daemon::spawn::SpawnWorkspaceSessionRequest {
        agent_name: tab.clone(),
        project_id: Some(id.clone()),
        cwd: text(&wt),
        command: Some("claude".into()),
        args: Some(vec!["--session-id".into(), conv.clone()]),
        cols: 100,
        rows: 30,
        canonical_key: Some(tab.clone()),
        ..Default::default()
    })
    .expect("the sidecar starts");
    assert_eq!(answer(&wt, "first start"), "chat=new outside=no pair=no");
    {
        let row = k2_core::db::schema::WorkspaceTabSession {
            project_id: id.clone(),
            pane_group_id: tab[4..].into(),
            agent_name: tab.clone(),
            session_id: Some(conv.clone()),
            command: Some("claude".into()),
            args_json: Some(serde_json::json!(["--session-id", conv]).to_string()),
            cwd: Some(text(&wt)),
            last_seen_at: 0,
            pinned_cols: None,
            pinned_rows: None,
            pinned_set_by: None,
        };
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::db::schema::WorkspaceTabSession::upsert(&conn, &row).unwrap();
    }
    k2_daemon::v2_session_map::unregister(&tab).expect("live").kill();

    // The app brings the tab back with no command: its chat.
    let body = serde_json::json!({ "agent_name": tab, "cwd": text(&wt), "cols": 100, "rows": 30 });
    let r = k2_daemon::v2_spawn::handle_v2_spawn_opened(body.to_string().as_bytes(), true, None, Some("owner".into()));
    assert!(r.status.starts_with("200"), "{} {}", r.status, r.body);
    assert_eq!(answer(&wt, "restored"), "chat=resumed outside=no pair=no");
    assert_eq!(known(&tab).as_deref(), Some(id.as_str()));
    // And at a refresh.
    let r = k2_daemon::v2_spawn::handle_v2_refresh(serde_json::json!({ "agent_name": tab, "cwd": text(&wt) }).to_string().as_bytes());
    assert!(r.status.starts_with("200"), "{} {}", r.status, r.body);
    assert_eq!(answer(&wt, "refreshed"), "chat=resumed outside=no pair=no");
    let saved = home.join(".claude/projects").join(k2_core::chat_history::claude_project_hash(&text(&wt))).join(format!("{conv}.jsonl"));
    assert_eq!(std::fs::read_to_string(&saved).expect("the saved chat").lines().count(), 3, "one chat, three starts");
    k2_daemon::v2_session_map::unregister(&tab).expect("live").kill();

    // A work item handed over by a person.
    let item = ws.join(".k2so/inbox/fix.md");
    std::fs::create_dir_all(item.parent().unwrap()).unwrap();
    std::fs::write(&item, "---\ntitle: Fix it\npriority: high\ntype: task\n---\nPlease.\n").unwrap();
    let p: std::collections::HashMap<String, String> = [("target", "builder".to_string()), ("file", text(&item))].map(|(k, v)| (k.to_string(), v)).into();
    let r = k2_daemon::agents_routes::handle_agents_delegate(&p, &text(&ws));
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    let made = PathBuf::from(v["worktreePath"].as_str().expect("worktreePath"));
    let said = answer(&made, "handed over");
    assert!(said.ends_with("outside=no pair=no"), "{said}");
    assert_eq!(known("builder").as_deref(), Some(id.as_str()));
    k2_daemon::v2_session_map::unregister("builder").expect("live").kill();
}

/// A tab's everyday work in a worktree, the same script in a fenced
/// workspace and in one without a fence. What a fence closes is written
/// here, one line each; everything else works in both.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "applies a real Landlock fence: run with --ignored on a Linux box with Landlock"]
async fn everyday_work_in_a_worktree_tab_and_what_the_fence_closes() {
    // The environment is the process's: tests in one process take turns.
    let _env = k2_core::test_env::lock();
    k2_core::agent_fence::landlock_abi().expect("this kernel has Landlock");
    let ptyd = k2_core::test_env::workspace_bin("K2_PTYD_BIN", "k2-ptyd", "k2-ptyd");
    for k in std::env::vars().map(|(k, _)| k).filter(|k| ["K2_", "K2SO_", "K5_", "CARGO_", "XDG_"].iter().any(|p| k.starts_with(p))).collect::<Vec<_>>() {
        std::env::remove_var(k);
    }
    let temp = k2_core::test_env::TempHome::under(Path::new("/var/tmp"));
    let home: PathBuf = temp.path().to_path_buf();
    std::env::set_var("K2_PTYD_BIN", &ptyd);
    k2_core::agent_cgroup::set_exec_helper(PathBuf::from(env!("CARGO_BIN_EXE_k2-daemon")));
    k2_core::db::init_for_tests();
    k2_daemon::v2_session_map::clear_for_tests();
    std::fs::write(home.join(".gitconfig"), "[user]\n\tname = t\n\temail = t@example.com\n[init]\n\tdefaultBranch = main\n").unwrap();
    for d in [".ssh", ".cache", ".cargo/registry", "notes"] {
        std::fs::create_dir_all(home.join(d)).unwrap();
    }
    std::fs::write(home.join(".ssh/id"), "x\n").unwrap();
    std::fs::write(home.join("notes/todo"), "x\n").unwrap();
    let text = |p: &Path| p.to_string_lossy().into_owned();
    let git = |dir: &Path, args: &[&str]| {
        let o = std::process::Command::new("git").arg("-C").arg(dir).args(args).env("HOME", &home).output().unwrap();
        assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    };

    let mut answers: Vec<BTreeMap<String, String>> = Vec::new();
    for (name, mode) in [("open", "off"), ("held", "fence")] {
        let ws = home.join("ws").join(name);
        std::fs::create_dir_all(ws.join(".k2")).unwrap();
        std::fs::write(ws.join("README"), "main\n").unwrap();
        std::fs::write(ws.join(".gitignore"), ".worktrees/\nremotes/\n").unwrap();
        git(&ws, &["init", "-q"]);
        git(&ws, &["add", "README", ".gitignore"]);
        git(&ws, &["commit", "-q", "-m", "one"]);
        // A hook of the repository, as commits run it.
        k2_core::test_env::write_executable(&ws.join(".git/hooks/pre-commit"), "#!/bin/sh\necho ran >> \"$(git rev-parse --show-toplevel)/hook.txt\"\n");
        // Two remotes on this computer: in the workspace, and elsewhere.
        let (near, far) = (ws.join("remotes/near.git"), home.join("remotes").join(format!("{name}.git")));
        for (remote, at) in [("near", &near), ("far", &far)] {
            std::fs::create_dir_all(at).unwrap();
            git(at, &["init", "-q", "--bare"]);
            git(&ws, &["remote", "add", remote, &text(at)]);
            git(&ws, &["push", "-q", remote, "main"]);
        }
        git(&ws, &["worktree", "add", "-q", "-b", "k2/side", ".worktrees/k2-side"]);
        let wt = ws.join(".worktrees/k2-side");
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.execute("INSERT OR REPLACE INTO projects (id, path, name, isolation_mode) VALUES (?1, ?2, ?1, ?3)", [name, text(&ws).as_str(), mode]).unwrap();
        }
        let checks: &[(&str, &str)] = &[
            ("commit", "echo a > a.txt && git add a.txt && git commit -q -m a"),
            ("commit_hook", "test -s hook.txt"),
            ("amend_rebase", "git commit -q --amend -m b && git rebase -q main"),
            ("stash", "echo b > a.txt && git stash -q && git stash pop -q && git checkout -q -- a.txt"),
            ("branch", "git branch side-2 && git worktree list && git branch -D side-2"),
            ("push_near", "git push -q near k2/side"),
            ("fetch_near", "git fetch -q near && git merge -q near/main"),
            ("push_far", "git push -q far k2/side"),
            ("fetch_far", "git fetch -q far"),
            ("read_main_checkout", "grep -q main ../../README"),
            ("write_main_checkout", "echo n > ../../.k2/note"),
            ("build_folder", "mkdir -p target/debug && echo o > target/debug/o"),
            ("temp_file", "f=$(mktemp) && echo t > \"$f\" && rm \"$f\""),
            ("cache_cargo", "d=${CARGO_HOME:-$HOME/.cargo}/registry/x && mkdir -p \"$d\" && echo c > \"$d/c\""),
            ("cache_go", "d=${GOCACHE:-$HOME/.cache/go-build}/x && mkdir -p \"$d\" && echo c > \"$d/c\""),
            ("cache_pip", "d=${PIP_CACHE_DIR:-$HOME/.cache/pip}/x && mkdir -p \"$d\" && echo c > \"$d/c\""),
            ("cache_npm", "mkdir -p \"$HOME/.npm/_cacache\" && echo c > \"$HOME/.npm/_cacache/c\""),
            ("cache_other", "mkdir -p \"$HOME/.cache/other\" && echo c > \"$HOME/.cache/other/c\""),
            ("tmp_by_name", "echo t > /tmp/k2-everyday-$$ && rm /tmp/k2-everyday-$$"),
            ("read_home_file", "cat \"$HOME/notes/todo\""),
            ("ssh_key", "cat \"$HOME/.ssh/id\""),
        ];
        let mut script = String::from("#!/bin/sh\nis() { if sh -c \"$2\" >/dev/null 2>\"err-$1\"; then echo \"$1 yes\"; else echo \"$1 no\"; fi; }\n{\n");
        for (what, how) in checks {
            script.push_str(&format!("is {what} '{how}'\n"));
        }
        script.push_str("} > answer.part\nmv answer.part answer.txt\nexec sleep 300\n");
        let program = ws.join("run.sh");
        k2_core::test_env::write_executable(&program, &script);
        let tab = format!("tab-{}", uuid::Uuid::new_v4());
        let body = serde_json::json!({ "agent_name": tab, "cwd": text(&wt), "command": text(&program), "args": [], "cols": 100, "rows": 30 });
        let r = k2_daemon::v2_spawn::handle_v2_spawn_opened(body.to_string().as_bytes(), true, None, Some("owner".into()));
        assert!(r.status.starts_with("200"), "{name}: {} {}", r.status, r.body);
        let f = wt.join("answer.txt");
        wait_for(&format!("{name}: {}", f.display()), || f.is_file());
        let got: BTreeMap<String, String> =
            std::fs::read_to_string(&f).unwrap().lines().filter_map(|l| l.split_once(' ')).map(|(k, v)| (k.to_string(), v.to_string())).collect();
        assert_eq!(got.len(), checks.len(), "{got:?}");
        for (what, how) in &got {
            let why = std::fs::read_to_string(wt.join(format!("err-{what}"))).unwrap_or_default();
            println!("EVERYDAY {name} {what} {how} {}", if how == "no" { why.lines().next().unwrap_or("") } else { "" });
        }
        answers.push(got);
        k2_daemon::v2_session_map::unregister(&tab).expect("live").kill();
    }
    let no = |m: &BTreeMap<String, String>| m.iter().filter(|(_, v)| *v == "no").map(|(k, _)| k.clone()).collect::<Vec<_>>();
    assert_eq!(no(&answers[0]), Vec::<String>::new(), "without a fence everything works");
    // The fence's own: another folder on this computer, a cache it doesn't
    // give the agent one of, a file in /tmp by name, keys.
    assert_eq!(no(&answers[1]), ["cache_other", "fetch_far", "push_far", "read_home_file", "ssh_key", "tmp_by_name"], "what the fence closes");
}
