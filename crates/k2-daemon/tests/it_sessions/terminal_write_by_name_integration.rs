//! `k5 terminal write <workspace> "text"`, the CLI against a real daemon
//! port and real `/bin/cat` terminals: the text arrives with its Enter and
//! the command says so; when nothing goes in it says why and does not end
//! with 0. The owner types here; the Admin Agent's own session is in
//! `admin_agent::questions::terminal_tests`.

use crate::support::app_fixture::*;

use serde_json::json;

async fn spawn_cat(port: u16, key: &str, cwd: &std::path::Path) -> String {
    let body = json!({
        "agent_name": key,
        "cwd": cwd.to_string_lossy(),
        "command": k2_core::test_env::pty_idle_program("/bin/cat"),
        "cols": 80,
        "rows": 24,
    });
    let r = post(port, "/cli/sessions/v2/spawn", OWNER, body).await;
    assert_eq!(r.status, 200, "spawn {key}: {}", r.body);
    r.json()["sessionId"].as_str().expect("a session id").to_string()
}

/// What stands on the terminal once `want` does, or after 10 seconds.
async fn screen(port: u16, sid: &str, want: &str) -> String {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let body = get(port, "/cli/terminal/read", OWNER, &format!("id={sid}")).await.body;
        if body.contains(want) || std::time::Instant::now() > until {
            return body;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn it_arrives_and_a_write_that_did_not_says_so() {
    let env = setup(&[]);
    let d = k2_daemon::test_harness::start(OWNER).await;
    let port = d.port;
    let tag = &uuid::Uuid::new_v4().to_string()[..6];
    let (awake, asleep) = (seed_ws(&env, &format!("twa{tag}")), seed_ws(&env, &format!("twb{tag}")));
    let main = spawn_cat(port, &awake.id, &awake.path).await;
    let helper = spawn_cat(port, "helper", &awake.path).await;

    let home = env.path().to_path_buf();
    std::fs::create_dir_all(k2_core::test_env::cli_home(&home)).unwrap();
    std::fs::write(k2_core::paths::home_in_use(&home).join("heartbeat.port"), port.to_string()).unwrap();
    std::fs::write(k2_core::paths::home_in_use(&home).join("heartbeat.token"), OWNER).unwrap();
    let cwd = asleep.path.clone();
    let k5 = move |args: &[&str]| {
        let args: Vec<String> = ["terminal", "write"].iter().chain(args).map(|a| a.to_string()).collect();
        let (home, cwd) = (home.clone(), cwd.clone());
        async move {
            let out = tokio::task::spawn_blocking(move || {
                std::process::Command::new(k2_core::test_env::bash_program())
                    .arg(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../cli/k2"))
                    .args(&args)
                    .env_clear()
                    .envs(k2_core::test_env::cli_base_env())
                    .env("PATH", std::env::var("PATH").expect("PATH"))
                    .env("HOME", &home)
                    .current_dir(&cwd)
                    .output()
                    .expect("run cli/k2")
            })
            .await
            .unwrap();
            (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
        }
    };

    let mut wrong = Vec::new();
    // `/bin/cat` says a line back only after its Enter: the text stands twice.
    let by_path = awake.path.to_string_lossy().into_owned();
    for (i, (what, args, sid)) in [
        ("its name", vec![awake.handle.as_str()], &main),
        ("its path", vec![by_path.as_str()], &main),
        ("its id", vec![awake.id.as_str()], &main),
        ("the session's id", vec![main.as_str()], &main),
        ("--agent", vec![awake.handle.as_str(), "--agent", "helper"], &helper),
    ]
    .into_iter()
    .enumerate()
    {
        let text = format!("line-{i} \u{e9} {tag}");
        let args: Vec<&str> = args.into_iter().chain([text.as_str()]).collect();
        let (rc, out, err) = k5(&args).await;
        let seen = screen(port, sid, &text).await;
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        let times = screen(port, sid, &text).await.matches(text.as_str()).count();
        eprintln!("ARRIVES {what}: rc={rc:?} out={out:?} err={err:?} times={times}");
        if rc != Some(0) || !out.contains("\"success\":true") || times != 2 {
            wrong.push(format!("{what}: rc={rc:?} out={out:?} err={err:?}, on the screen {times} times: {seen}"));
        }
    }
    let gone = uuid::Uuid::new_v4().to_string();
    for (what, args, says) in [
        ("asleep", vec![asleep.handle.as_str(), "hi"], "no live session"),
        ("asleep, --no-submit", vec![asleep.handle.as_str(), "--no-submit", "hi"], "no live session"),
        ("asleep, --agent", vec![asleep.handle.as_str(), "--agent", "qa", "hi"], "no live session"),
        ("no such workspace", vec!["nobody-here", "hi"], "nobody-here"),
        ("a session that is gone", vec![gone.as_str(), "hi"], "session not found"),
        ("the id of a workspace asleep", vec![asleep.id.as_str(), "hi"], "session not found"),
    ] {
        let (rc, out, err) = k5(&args).await;
        eprintln!("REFUSED {what}: rc={rc:?} out={out:?} err={err:?}");
        if rc == Some(0) || !format!("{out}{err}").contains(says) {
            wrong.push(format!("{what}: rc={rc:?} out={out:?} err={err:?}"));
        }
    }
    // Each line stands where it was sent, and nowhere else.
    let (on_main, on_helper) = (screen(port, &main, "line-0").await, screen(port, &helper, "line-4").await);
    for i in 0..5 {
        let (here, there) = if i == 4 { (&on_helper, &on_main) } else { (&on_main, &on_helper) };
        let line = format!("line-{i} \u{e9} {tag}");
        if !here.contains(&line) || there.contains(&line) {
            wrong.push(format!("{line}: main {on_main}, helper {on_helper}"));
        }
    }
    drop(d);
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
}
