//! A message to a new agent whose screen K2 can't read (0.47.7): a program
//! without screen rules gets it at once; a CLI K2 knows, whose start screen has
//! changed, after its wait (`msg_hold::STARTS_WITHIN`); one with a menu on its screen not before that is
//! gone. The sender is told it waits, and why.
//!
//! The real daemon: the spawn route over HTTP, the delivery every sender uses,
//! and its own loop that lets waiting messages go, in their real time.

use std::time::{Duration, Instant};

use k2_daemon::{test_harness, v2_session_map, workspace_msg};

static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
const OWNER: &str = "owner-token-unknown-screen";
const STARTING: &str = "waiting for the agent to start";
const ASKS: &str = "a question is open";

async fn post(port: u16, path: &str, body: String) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.expect("connect");
    let req = format!("POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
    s.write_all(req.as_bytes()).await.expect("write");
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).await.expect("read");
    String::from_utf8_lossy(&raw).into_owned()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_new_agent_with_an_unknown_screen_gets_its_message() {
    let home = k2_core::test_env::StubHome::new("unknown-screen");
    let _serial = k2_core::test_env::serial(&TEST_LOCK);
    k2_core::db::init_for_tests();
    let stand_in = home.path().join("stand_in.py");
    std::fs::write(&stand_in, include_str!("unknown_screen_agent.py")).expect("stand-in");
    let run = format!("exec python3 -I '{}'", stand_in.display());
    let shim = k2_core::test_env::AgentShim::with_body(&run);
    // A test's shims are the only programs its daemon starts.
    let own = shim.dir().join("my-agent");
    k2_core::test_env::write_executable(&own, &format!("#!/bin/sh\n{run}\n"));
    let port = test_harness::start(OWNER).await.port;

    // All at once: each waits on its own.
    let wait = k2_core::msg_hold::STARTS_WITHIN;
    let mut agents = Vec::new();
    for (name, program, waits) in [("own-script", own.to_string_lossy().into_owned(), None), ("changed-cli", "claude".into(), Some(STARTING)), ("menu", "claude".into(), Some(ASKS))] {
        let ws = home.path().join(name);
        std::fs::create_dir_all(&ws).expect("folder");
        let body = serde_json::json!({ "agent_name": name, "cwd": ws, "command": program, "cols": 120, "rows": 30 }).to_string();
        let answer = post(port, &format!("/cli/sessions/v2/spawn?token={OWNER}"), body).await;
        assert!(answer.starts_with("HTTP/1.1 200"), "{name}: {answer}");
        let live = v2_session_map::lookup_by_agent_name(name).expect("live");
        let drawn = Instant::now() + Duration::from_secs(20);
        while !live.visible_text_rows().iter().any(|r| r.contains("2. ")) {
            assert!(Instant::now() < drawn, "{name}: {:?}", live.visible_text_rows());
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let (to, sent) = (live.session_id.to_string(), Instant::now());
        let r = tokio::task::spawn_blocking(move || workspace_msg::deliver_live_with_via(&to, "hello there", "sales", "", false, Duration::from_millis(500), "msg"))
            .await
            .expect("delivery");
        assert!(r.success, "{name}: {:?} {:?}", r.reason, r.hint);
        assert_eq!((r.state.as_deref(), r.state_reason.as_deref()), (waits.map(|_| "held_at_prompt"), waits), "{name}");
        agents.push((name, live, ws.join("log"), sent));
    }

    let got = |log: &std::path::Path| std::fs::read_to_string(log).expect("log");
    for (name, live, log, sent) in &agents[..2] {
        let until = *sent + if *name == "own-script" { Duration::from_secs(10) } else { wait + Duration::from_secs(30) };
        while got(log).is_empty() {
            assert!(Instant::now() < until, "{name}: never arrived: {:?}", live.visible_text_rows());
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let took = sent.elapsed();
        assert!(*name == "own-script" || took >= wait.saturating_sub(Duration::from_secs(5)), "{name}: typed on a guess after {took:?}");
        println!("MESSAGE: {name} got it after {took:?}");
    }
    // Past the menu agent's wait, and long enough to see a second copy.
    let last = agents.last().expect("agents").3;
    tokio::time::sleep((last + wait + Duration::from_secs(15)).saturating_duration_since(Instant::now())).await;
    for (name, live, log, sent) in &agents {
        let want = if *name == "menu" { "" } else { "enter [from sales] hello there\n" };
        assert_eq!(got(log), want, "{name} after {:?}: {:?}", sent.elapsed(), live.visible_text_rows());
    }
    for (_, live, _, _) in &agents {
        live.kill();
    }
}

/// The shared stand-in's input box (`test_env::AGENT_READY_SCREEN`), as the
/// daemon's grid holds it, makes a new agent ready: its message goes in at once,
/// long before the wait would have let it. Other tests' stand-ins rely on that.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_stand_ins_input_box_makes_an_agent_ready() {
    let home = k2_core::test_env::StubHome::new("ready-screen");
    let _serial = k2_core::test_env::serial(&TEST_LOCK);
    k2_core::db::init_for_tests();
    let got = home.path().join("got");
    let _shim = k2_core::test_env::AgentShim::with_body(&format!("{}exec cat > '{}'", k2_core::test_env::AGENT_READY_SCREEN, got.display()));
    let port = test_harness::start(OWNER).await.port;
    for name in ["claude", "codex"] {
        let ws = home.path().join(format!("ready-{name}"));
        std::fs::create_dir_all(&ws).expect("folder");
        let _ = std::fs::remove_file(&got);
        let body = serde_json::json!({ "agent_name": format!("ready-{name}"), "cwd": ws, "command": name, "cols": 120, "rows": 30 }).to_string();
        let answer = post(port, &format!("/cli/sessions/v2/spawn?token={OWNER}"), body).await;
        assert!(answer.starts_with("HTTP/1.1 200"), "{name}: {answer}");
        let live = v2_session_map::lookup_by_agent_name(&format!("ready-{name}")).expect("live");
        let drawn = Instant::now() + Duration::from_secs(20);
        while !live.visible_text_rows().iter().any(|r| r.contains('❯') || r.contains('›')) {
            assert!(Instant::now() < drawn, "{name}: never drawn: {:?}", live.visible_text_rows());
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let to = live.session_id.to_string();
        let r = tokio::task::spawn_blocking(move || workspace_msg::deliver_live_with_via(&to, "hello there", "sales", "", false, Duration::from_millis(500), "msg"))
            .await
            .expect("delivery");
        assert!(r.success && r.state.is_none(), "{name}: held ({:?}, {:?}); the grid: {:#?}", r.state, r.state_reason, live.visible_text_rows());
        let until = Instant::now() + Duration::from_secs(5);
        while !std::fs::read_to_string(&got).unwrap_or_default().contains("hello there") {
            assert!(Instant::now() < until, "{name}: typed but never arrived; the grid: {:#?}", live.visible_text_rows());
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        live.kill();
    }
}
