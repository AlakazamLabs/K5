//! What reaches an agent whose session is started for the first of several
//! messages, and is slow to go on with its conversation: overdue schedules
//! that fire together after a computer slept, and messages from two senders.
//!
//! The real scheduler scan and the delivery every sender uses; the agent is
//! `slow_resume_agent.py`, which drops what is typed before it is ready.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use k2_core::db::schema::{AgentHeartbeat, WorkspaceSession};
use k2_daemon::{triage, v2_session_map, workspace_msg};

static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

const CONVERSATION: &str = "5b0f1c9e-6a39-4c0e-9d3b-0d3f5a7c1e42";

struct Asleep {
    ws: PathBuf,
    id: String,
    _shim: k2_core::test_env::AgentShim,
    _serial: k2_core::test_env::SerialGuard,
    _home: k2_core::test_env::StubHome,
}

impl Asleep {
    /// A workspace whose agent isn't running and has a conversation to go on
    /// with; started again it is ready after `slow`.
    fn new(tag: &str, slow: &str) -> Self {
        let home = k2_core::test_env::StubHome::new(tag);
        let serial = k2_core::test_env::serial(&TEST_LOCK);
        k2_core::db::init_for_tests();
        v2_session_map::clear_for_tests();
        let stand_in = home.path().join("slow_resume_agent.py");
        std::fs::write(&stand_in, include_str!("slow_resume_agent.py")).expect("stand-in");
        let shim = k2_core::test_env::AgentShim::with_body(&format!("exec python3 -I '{}' \"$@\"", stand_in.display()));
        let ws = home.path().join(tag);
        std::fs::create_dir_all(&ws).expect("folder");
        let ws = ws.canonicalize().expect("folder");
        std::fs::write(ws.join("slow"), slow).expect("slow");
        let path = ws.to_string_lossy().into_owned();
        let told = home.path().join(".claude/projects").join(k2_core::chat_history::claude_project_hash(&path));
        std::fs::create_dir_all(&told).expect("conversations");
        std::fs::write(told.join(format!("{CONVERSATION}.jsonl")), format!("{{\"type\":\"user\",\"sessionId\":\"{CONVERSATION}\",\"cwd\":\"{path}\",\"message\":{{\"role\":\"user\",\"content\":\"hello\"}}}}\n")).expect("conversation");
        let id = format!("ws-{tag}");
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.execute("INSERT INTO projects (id, path, name, agent_mode, agent_enabled) VALUES (?1, ?2, ?3, 'custom', 1)", rusqlite::params![id, path, tag])
                .expect("project");
        }
        k2_core::workspace::session::k2_agents_lock(path, tag.to_string(), None, Some("system".into())).expect("session row");
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            WorkspaceSession::update_session_id(&conn, &id, CONVERSATION).expect("conversation id");
        }
        Asleep { ws, id, _shim: shim, _serial: serial, _home: home }
    }

    fn path(&self) -> String {
        self.ws.to_string_lossy().into_owned()
    }

    /// A schedule of this workspace whose time passed a while ago.
    fn overdue(&self, name: &str, prompt: &str) {
        let file = format!("{name}.md");
        std::fs::write(self.ws.join(&file), prompt).expect("prompt");
        let db = k2_core::db::shared();
        let conn = db.lock();
        AgentHeartbeat::insert(&conn, &format!("{}-{name}", self.id), &self.id, name, "hourly", "{\"every_seconds\":3600}", &file, true).expect("schedule");
        let ago = (chrono::Local::now() - chrono::Duration::hours(4)).to_rfc3339();
        conn.execute(
            "UPDATE workspace_heartbeats SET use_workspace_session = 1, created_at = unixepoch() - 90000, last_fired = ?1 WHERE project_id = ?2 AND name = ?3",
            rusqlite::params![ago, self.id, name],
        )
        .expect("overdue");
    }

    /// What the run history says: name, decision and reason.
    fn history(&self) -> Vec<(String, String, String)> {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let mut q = conn.prepare("SELECT schedule_name, decision, COALESCE(reason, '') FROM heartbeat_fires WHERE project_id = ?1 ORDER BY fired_at, id").expect("history");
        let rows = q.query_map([&self.id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).expect("history");
        rows.collect::<rusqlite::Result<_>>().expect("history")
    }

    /// The agent's own record, once nothing was added for `quiet`.
    fn record(&self, quiet: Duration) -> String {
        let log = self.ws.join("log");
        let (mut last, mut since) = (String::new(), Instant::now());
        let limit = Instant::now() + Duration::from_secs(120);
        while since.elapsed() < quiet {
            assert!(Instant::now() < limit, "its record never came to rest:\n{last}");
            let now = std::fs::read_to_string(&log).unwrap_or_default();
            if now != last {
                (last, since) = (now, Instant::now());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        last
    }
}

impl Drop for Asleep {
    fn drop(&mut self) {
        for (_, s) in v2_session_map::snapshot() {
            s.kill();
        }
        v2_session_map::clear_for_tests();
    }
}

/// How often each of `texts` was taken by the agent.
fn taken(record: &str, texts: &[&str]) -> Vec<usize> {
    let got: Vec<String> = record
        .lines()
        .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap_or_else(|e| panic!("{l}: {e}")))
        .filter_map(|v| v["got"].as_str().map(str::to_string))
        .collect();
    texts.iter().map(|t| got.iter().map(|g| g.matches(t).count()).sum()).collect()
}

const PROMPTS: [(&str, &str); 3] = [("morning", "Read the morning letters."), ("backup", "Check last night's copy."), ("report", "Write the weekly page.")];

fn three_schedules(tag: &str, slow: &str) {
    let a = Asleep::new(tag, slow);
    for (name, prompt) in PROMPTS {
        a.overdue(name, prompt);
    }
    let answer = triage::handle_scheduler_fire(&a.path());
    let record = a.record(Duration::from_secs(20));
    let history = a.history();
    println!("WAKE {tag}: the scan says {answer}\nWAKE {tag}: history {history:#?}\nWAKE {tag}: the agent:\n{record}");
    assert_eq!(taken(&record, &PROMPTS.map(|p| p.1)), [1, 1, 1], "each prompt reaches the agent, once; history {history:#?}; the agent:\n{record}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn three_overdue_schedules_reach_an_agent_that_shows_its_box_early() {
    three_schedules("early", "8 early");
}

/// Three with the same words, as three schedules with the usual prompt have:
/// each goes in and has ended, so neither the sweep of forgotten leases nor the
/// next scan sends one again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn three_overdue_schedules_with_the_same_text_all_reach_a_slow_agent() {
    const SAME: &str = "Look what is new.";
    let a = Asleep::new("alike", "8 early");
    let names = PROMPTS.map(|p| p.0);
    for name in names {
        a.overdue(name, SAME);
    }
    triage::handle_scheduler_fire(&a.path());
    let record = a.record(Duration::from_secs(20));
    let history = a.history();
    assert_eq!(taken(&record, &[SAME]), [3], "once for each; history {history:#?}; the agent:\n{record}");
    for name in names {
        // Hours late, a run counts as one caught up on.
        let fired = |d: &str| d == "fired" || d == "fired_catchup";
        assert_eq!(history.iter().filter(|(n, d, _)| n == name && fired(d)).count(), 1, "{name}: {history:#?}");
    }
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        for name in names {
            let hb = AgentHeartbeat::get_by_name(&conn, &a.id, name).expect("read").expect("row");
            assert_eq!(hb.in_flight_started_at, None, "{name} has ended");
        }
        AgentHeartbeat::sweep_stale_leases(&conn, 0).expect("sweep");
    }
    triage::handle_scheduler_fire(&a.path());
    assert_eq!(taken(&a.record(Duration::from_secs(10)), &[SAME]), [3], "none a second time: {:#?}", a.history());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn three_overdue_schedules_reach_an_agent_that_shows_nothing_yet() {
    three_schedules("blank", "8 blank");
}

/// Three within a second, from two senders. `inbox`: the last is a package for
/// the inbox that wakes the agent.
async fn right_after_a_wake(tag: &str, slow: &str, inbox: bool) {
    let a = Asleep::new(tag, slow);
    let texts = ["please look at the first page", "the second page is ready", "and a third one"];
    let start = Instant::now();
    let send = |from: &'static str, text: &'static str, after: u64| {
        let to = a.path();
        tokio::task::spawn_blocking(move || {
            std::thread::sleep(Duration::from_millis(after));
            let r = workspace_msg::deliver_live(&to, text, from, "", true, Duration::from_secs(20));
            format!("{:.1} s: {}", start.elapsed().as_secs_f32(), serde_json::to_string(&r).expect("answer"))
        })
    };
    let mut sent = vec![send("sales", texts[0], 0), send("support", texts[1], 300)];
    let mut want = vec![texts[0], texts[1]];
    if inbox {
        let file = a.ws.join("page.txt");
        std::fs::write(&file, "a page").expect("page");
        let params: HashMap<String, String> = [("workspace", a.path()), ("path", file.to_string_lossy().into_owned()), ("title", "the new page".into()), ("from", "support".into()), ("wake", "1".into())]
            .map(|(k, v)| (k.to_string(), v))
            .into();
        sent.push(tokio::task::spawn_blocking(move || {
            std::thread::sleep(Duration::from_millis(700));
            let r = k2_daemon::inbox_routes::handle_deliver_post(&params);
            format!("{:.1} s: {} {}", start.elapsed().as_secs_f32(), r.status, r.body)
        }));
        want.push("the new page");
    } else {
        sent.push(send("sales", texts[2], 700));
        want.push(texts[2]);
    }
    let mut answers = Vec::new();
    for s in sent {
        answers.push(s.await.expect("send"));
    }
    let record = a.record(Duration::from_secs(20));
    println!("WAKE {tag}: answers {answers:#?}\nWAKE {tag}: the agent:\n{record}");
    assert_eq!(taken(&record, &want), [1, 1, 1], "each reaches the agent, once; answers {answers:#?}; the agent:\n{record}");
    let at: Vec<_> = want.iter().map(|t| record.find(t).expect("taken")).collect();
    assert!(at.is_sorted(), "in the order they were sent:\n{record}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn messages_right_after_a_wake_reach_an_agent_that_shows_its_box_early() {
    right_after_a_wake("msg-early", "8 early", false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn messages_right_after_a_wake_reach_an_agent_that_shows_nothing_yet() {
    right_after_a_wake("msg-blank", "8 blank", false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_inbox_wake_right_after_a_wake_reaches_a_slow_agent() {
    right_after_a_wake("inbox-early", "8 early", true).await;
}

/// An agent that is ready at once: nothing here depends on it being slow.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn messages_right_after_a_wake_reach_a_quick_agent() {
    right_after_a_wake("msg-quick", "0.1 early", false).await;
}
