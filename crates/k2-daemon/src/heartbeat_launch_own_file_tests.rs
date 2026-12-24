//! The live wake (inject into a running session) sends a heartbeat's
//! WAKEUP.md only as the workspace's own file: a name that leads out of the
//! workspace, a second name for a file, or a pipe is a skip (the heartbeat
//! stays on), never waits, and nothing of the file reaches the terminal.

use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use super::*;
use crate::test_support::{at_once, mkfifo};

const ELSEWHERE: &str = "text-of-a-file-elsewhere";

/// Makes WAKEUP.md (second) a given kind of name for the file there (first).
type Make = fn(&Path, &Path);

fn cat_session(ws: &Ws) -> session_lookup::LiveSession {
    use k2_core::terminal::{DaemonPtyConfig, LabelSource};
    let cfg = DaemonPtyConfig {
        session_id: SessionId::new(),
        cols: 80,
        rows: 24,
        cwd: Some(PathBuf::from(&ws.path)),
        program: Some("cat".to_string()),
        args: Vec::new(),
        durable_args: None,
        env: Default::default(),
        drain_on_exit: true,
        label: String::new(),
        label_source: LabelSource::Pty,
        sandbox: k2_core::terminal::SandboxSpec::Passthrough,
        cell_uid: None,
        overlay: None,
        survive: false,
        ptyd_meta: None,
        isolation: None,
        pane: None,
    };
    session_lookup::LiveSession(k2_core::test_env::spawn_plain_pty(cfg).expect("spawn cat"))
}

struct Ws {
    path: String,
    id: String,
}

fn workspace(home: &crate::test_support::TempHome) -> Ws {
    let short = uuid::Uuid::new_v4().simple().to_string()[..10].to_string();
    let dir = home.path().join(format!("ws-inject-{short}"));
    std::fs::create_dir_all(dir.join(".k2/heartbeats/wake")).expect("heartbeat folder");
    let dir = dunce::canonicalize(&dir).expect("canonical");
    let ws = Ws { path: dir.to_string_lossy().into_owned(), id: format!("p-inject-{short}") };
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute("INSERT INTO projects (id, name, path) VALUES (?1, ?1, ?2)", rusqlite::params![ws.id, ws.path]).expect("project");
    AgentHeartbeat::insert(&conn, &uuid::Uuid::new_v4().to_string(), &ws.id, "wake", "hourly", "{}", ".k2/heartbeats/wake/WAKEUP.md", true)
        .expect("heartbeat");
    ws
}

fn row(ws: &Ws) -> AgentHeartbeat {
    let db = k2_core::db::shared();
    let conn = db.lock();
    AgentHeartbeat::get_by_name(&conn, &ws.id, "wake").expect("read").expect("the row")
}

fn inject(ws: &Ws, wakeup: &Path, live: &session_lookup::LiveSession) -> serde_json::Value {
    run_inject(&ws.path, &ws.id, "agent", &row(ws), wakeup, "", String::new(), live.clone(), None)
}

#[test]
fn a_live_wake_sends_only_the_workspaces_own_wakeup() {
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let ws = workspace(&home);
    let wakeup = Path::new(&ws.path).join(".k2/heartbeats/wake/WAKEUP.md");
    let elsewhere = home.path().join("elsewhere");
    std::fs::create_dir_all(&elsewhere).expect("elsewhere");

    let shapes: [(&str, Make); 3] = [
        ("a link out of the workspace", |there, w| symlink(there, w).expect("link")),
        ("a second name", |there, w| std::fs::hard_link(there, w).expect("hard link")),
        ("a pipe", |_, w| mkfifo(w)),
    ];
    for (i, (what, make)) in shapes.into_iter().enumerate() {
        let there = elsewhere.join(format!("notes-{i}.txt"));
        std::fs::write(&there, ELSEWHERE).expect("the file there");
        let _ = std::fs::remove_file(&wakeup);
        make(&there, &wakeup);
        let live = cat_session(&ws);
        let out = at_once(&wakeup, || inject(&ws, &wakeup, &live));
        assert_eq!(out["decision"], DECISION_WAKEUP_UNAVAILABLE, "{what}: a skip: {out}");
        std::thread::sleep(std::time::Duration::from_millis(300));
        let screen = live.visible_text_rows().join("\n");
        assert!(!screen.contains(ELSEWHERE), "{what}: nothing of the file reaches the terminal:\n{screen}");
        assert!(row(&ws).enabled, "{what}: the heartbeat stays on");
        live.0.kill();
    }
}

/// The wake itself is this workspace's work: it goes into a session of its
/// own and not into another workspace's, whoever chose the session.
#[test]
fn a_live_wake_is_typed_only_into_a_session_of_its_workspace() {
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let (ws, other) = (workspace(&home), workspace(&home));
    let wakeup = Path::new(&ws.path).join(".k2/heartbeats/wake/WAKEUP.md");
    std::fs::write(&wakeup, "WAKEHERE\n").expect("wakeup");
    for (whose, own) in [(&ws, true), (&other, false)] {
        let live = cat_session(whose);
        let out = inject(&ws, &wakeup, &live);
        std::thread::sleep(std::time::Duration::from_millis(500));
        let screen = live.visible_text_rows().join("\n");
        live.0.kill();
        assert_eq!(out["success"].as_bool(), Some(own), "own session {own}: {out}");
        assert_eq!(screen.contains("WAKEHERE"), own, "own session {own}:\n{screen}");
    }
}
