//! prd-daemon-activity-and-thread-working-v1 S3: transcript and screen
//! evidence for the activity store (DA27, DA28 / A13, A18, A19).
//!
//! - T-S3d: a Claude session with no hooks runs on its transcript both
//!   ways, and the row says `evidence: transcript`. Its file is adopted
//!   (no premint) and stamped into the tab's row.
//! - T-S3b (daemon): a Codex tab's rollout drives working → idle.
//! - T-S3g: two fresh Codex tabs in one cwd adopt distinct rollouts, and
//!   nothing re-locates per tick (resolve scans are counted).
//! - T-S3f: a Chat view subscriber and an activity follower on the same
//!   file both see every turn.
//! - T-S3h: a Hermes session with its interrupt marker on screen is
//!   working (`evidence: screen`); a cursor-agent session showing prose
//!   ("waiting for") is not.
//!
//! No agent CLI runs: transcripts are synthetic files under a temp HOME,
//! and the PTYs are `exec cat` shims named after the harness.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use k2_core::terminal::{DaemonPtyConfig, DaemonPtySession};
use k2_daemon::activity_store::{self, SessionFacts};
use k2_daemon::activity_transcript::{self, ConversationSource};
use k2_daemon::v2_session_map;

static TEST_LOCK: StdMutex<()> = StdMutex::new(());

/// Serializes the tests, points `$HOME` (and the agent shim dir) at temp
/// dirs, and refuses to run where production is reachable.
pub(super) struct Env {
    _g: k2_core::test_env::SerialGuard,
    pub(super) home: PathBuf,
    prev_home: Option<std::ffi::OsString>,
    prev_shim: Option<std::ffi::OsString>,
}

impl Env {
    pub(super) fn new(tag: &str) -> Self {
        let g = k2_core::test_env::serial(&TEST_LOCK);
        k2_core::test_isolation::assert_no_prod_env();
        let home = tmp_dir(&format!("home-{tag}"));
        let prev_home = std::env::var_os("HOME");
        let prev_shim = std::env::var_os("K2_TEST_AGENT_SHIM_DIR");
        std::env::set_var("HOME", &home);
        let shims = home.join("shims");
        std::fs::create_dir_all(&shims).expect("shim dir");
        for name in ["claude", "codex", "hermes", "cursor-agent"] {
            let shim = shims.join(name);
            k2_core::test_env::write_executable(&shim, "#!/bin/sh\nexec cat\n");
        }
        std::env::set_var("K2_TEST_AGENT_SHIM_DIR", &shims);
        k2_core::test_isolation::assert_isolated_from_prod();
        let _db = k2_core::db::init_for_tests();
        activity_store::clear_for_tests();
        Self { _g: g, home, prev_home, prev_shim }
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        activity_store::clear_for_tests();
        match self.prev_home.take() {
            Some(v) => std::env::set_var("HOME", v),
            None => std::env::remove_var("HOME"),
        }
        match self.prev_shim.take() {
            Some(v) => std::env::set_var("K2_TEST_AGENT_SHIM_DIR", v),
            None => std::env::remove_var("K2_TEST_AGENT_SHIM_DIR"),
        }
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

pub(super) fn tmp_dir(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!(
        "k2-act3-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).expect("clock").as_nanos()
    ));
    std::fs::create_dir_all(&p).expect("tmp dir");
    dunce::canonicalize(&p).expect("canonical tmp dir")
}

pub(super) fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub(super) fn seed_project(id: &str, path: &Path) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT OR REPLACE INTO projects (id, path, name, color, agent_mode, pinned, tab_order) \
         VALUES (?1, ?2, 'transcript-test', '#123456', 'off', 0, 0)",
        rusqlite::params![id, path.to_string_lossy().as_ref()],
    )
    .expect("insert project");
}

fn seed_tab_row(project_id: &str, pane_group_id: &str, cwd: &Path) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let row = k2_core::db::schema::WorkspaceTabSession {
        project_id: project_id.to_string(),
        pane_group_id: pane_group_id.to_string(),
        agent_name: format!("tab-{pane_group_id}"),
        session_id: None,
        command: Some("claude".into()),
        args_json: None,
        cwd: Some(cwd.to_string_lossy().into_owned()),
        last_seen_at: 0,
        pinned_cols: None,
        pinned_rows: None,
        pinned_set_by: None,
    };
    k2_core::db::schema::WorkspaceTabSession::upsert(&conn, &row).expect("tab row");
}

pub(super) fn tab_session_id(project_id: &str, pane_group_id: &str) -> Option<String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::db::schema::WorkspaceTabSession::get(&conn, project_id, pane_group_id)
        .expect("query tab row")
        .expect("tab row exists")
        .session_id
}

pub(super) fn register(sid: &str, agent: &str, program: &str, cwd: &Path) {
    activity_store::register(SessionFacts {
        session_id: sid.to_string(),
        agent_name: agent.to_string(),
        cwd: Some(cwd.to_string_lossy().into_owned()),
        program: Some(program.to_string()),
    });
}

pub(super) fn append(path: &Path, lines: &[&str]) {
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(path).expect("open transcript");
    for l in lines {
        writeln!(f, "{l}").expect("append");
    }
}

fn row(sid: &str) -> serde_json::Value {
    activity_store::row_json(sid).expect("row exists")
}

/// Poll every follower until `done(row)` or 3 s pass (the follower reads
/// on its own cadence, so a few passes may be needed).
fn poll_until(sid: &str, what: &str, done: impl Fn(&serde_json::Value) -> bool) -> serde_json::Value {
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    loop {
        activity_transcript::poll_all_once(now_ms());
        let r = row(sid);
        if done(&r) {
            return r;
        }
        assert!(std::time::Instant::now() < deadline, "timed out waiting for {what}: {r}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn claude_dir(home: &Path, cwd: &Path) -> PathBuf {
    let dir = home
        .join(".claude")
        .join("projects")
        .join(k2_core::chat_history::claude_project_hash(&cwd.to_string_lossy()));
    std::fs::create_dir_all(&dir).expect("claude project dir");
    dir
}

pub(super) fn codex_day_dir(home: &Path) -> PathBuf {
    let day = chrono::Local::now().format("%Y/%m/%d").to_string();
    let dir = home.join(".codex").join("sessions").join(day);
    std::fs::create_dir_all(&dir).expect("codex day dir");
    dir
}

fn codex_rollout(dir: &Path, id: &str, cwd: &Path, at_ms: i64) -> PathBuf {
    let path = dir.join(format!("rollout-synthetic-{id}.jsonl"));
    let ts = chrono::DateTime::from_timestamp_millis(at_ms).expect("ts").to_rfc3339();
    let header = serde_json::json!({
        "timestamp": ts,
        "type": "session_meta",
        "payload": {"id": id, "timestamp": ts, "cwd": cwd.to_string_lossy(), "originator": "codex_cli_rs"}
    });
    append(&path, &[&header.to_string()]);
    path
}

const CLAUDE_TURN: &[&str] = &[
    r#"{"type":"user","timestamp":"2026-09-21T14:13:20.000Z","message":{"role":"user","content":"Synthetic prompt."}}"#,
    r#"{"type":"assistant","timestamp":"2026-09-21T14:13:21.000Z","message":{"id":"m1","role":"assistant","stop_reason":"tool_use","content":[{"type":"tool_use","id":"toolu_1","name":"Bash","input":{"command":"cargo build"}}]}}"#,
];
const CLAUDE_END: &[&str] = &[
    r#"{"type":"user","timestamp":"2026-09-21T14:13:25.000Z","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_1","content":"synthetic output"}]}}"#,
    r#"{"type":"assistant","timestamp":"2026-09-21T14:13:26.000Z","message":{"id":"m2","role":"assistant","stop_reason":"end_turn","content":[{"type":"text","text":"Synthetic answer."}]}}"#,
];

/// T-S3d.
#[test]
fn claude_without_hooks_runs_on_its_adopted_transcript() {
    let env = Env::new("d");
    let ws = tmp_dir("ws-d");
    let pid = format!("act3-d-{}", uuid::Uuid::new_v4());
    seed_project(&pid, &ws);
    seed_tab_row(&pid, "claude-d", &ws);
    let sid = uuid::Uuid::new_v4().to_string();
    register(&sid, "tab-claude-d", "claude", &ws);
    assert_eq!(row(&sid)["reason"], "unconfirmed");

    // A fresh tab (no premint, no hooks): the transcript appears after
    // the spawn and is adopted.
    let conv = uuid::Uuid::new_v4().to_string();
    let path = claude_dir(&env.home, &ws).join(format!("{conv}.jsonl"));
    // As Claude Code's own records do, the first one names the folder.
    let first = CLAUDE_TURN[0].replacen('{', &format!("{{\"cwd\":{},", serde_json::json!(ws.to_string_lossy())), 1);
    append(&path, &[&first]);
    append(&path, &CLAUDE_TURN[1..]);
    let r = poll_until(&sid, "working from the transcript", |r| r["display"] == "working");
    assert_eq!(r["evidenceSource"], "transcript");
    assert_eq!(r["lead"]["state"], "working");
    assert_eq!(
        activity_transcript::conversation_of(&sid),
        Some((conv.clone(), ConversationSource::Adopted))
    );
    assert_eq!(tab_session_id(&pid, "claude-d").as_deref(), Some(conv.as_str()), "A18: the adoption is stamped");

    append(&path, CLAUDE_END);
    let r = poll_until(&sid, "idle from end_turn", |r| r["display"] == "idle");
    assert_eq!(r["reason"], "transcript_turn_end");
    assert_eq!(r["evidenceSource"], "transcript");
    // DA27: `k2 hooks status` lists the hookless session by its evidence.
    let status = k2_daemon::hook_ingest::status_json();
    let entry = &status["sessions"][sid.as_str()];
    assert_eq!(entry["evidence"], "transcript", "{status}");
    assert_eq!(entry["conversationId"], conv.as_str());
    activity_store::unregister(&sid);
    assert!(activity_transcript::conversation_of(&sid).is_none(), "unregister stops the follower");
}

/// A workspace below a folder that can be entered but not listed, so nobody
/// can tell whether another folder has its name. A file that names no folder
/// is followed there only for the conversation the session was started on, and
/// not when that is on record for another workspace. An id that only the
/// agent's hook names, or a file that names the other folder, isn't followed.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn where_a_folder_above_cannot_be_listed_only_the_started_conversation_is_followed() {
    use std::os::unix::fs::PermissionsExt;
    let env = Env::new("closed");
    let above = tmp_dir("closed");
    let (ws, twin) = (above.join("a.b"), above.join("a-b"));
    let mut made = Vec::new();
    for at in [&ws, &twin] {
        std::fs::create_dir_all(at).expect("folder");
        let pid = format!("act3-closed-{}", uuid::Uuid::new_v4());
        seed_project(&pid, at);
        made.push(pid);
    }
    let names_none = r#"{"type":"user","timestamp":"2026-09-21T14:13:20.000Z","message":{"role":"user","content":"Synthetic."}}"#.to_string();
    let names_twin = serde_json::json!({"type": "user", "cwd": twin.to_string_lossy(), "message": {"role": "user", "content": "Synthetic."}}).to_string();
    std::fs::set_permissions(&above, std::fs::Permissions::from_mode(0o311)).expect("close");
    // SAFETY: geteuid has no preconditions.
    let root = unsafe { libc::geteuid() } == 0;
    assert_eq!(std::fs::read_dir(&above).is_ok(), root, "only root lists it");
    let mut followed = Vec::new();
    for (what, line, started, others) in [
        ("started on it", &names_none, true, false),
        ("only a hook names it", &names_none, false, false),
        ("started on it, another workspace's on record", &names_none, true, true),
        ("only a hook names it, another workspace's on record", &names_none, false, true),
        ("started on it, the file names the other folder", &names_twin, true, false),
    ] {
        let conv = uuid::Uuid::new_v4().to_string();
        append(&claude_dir(&env.home, &ws).join(format!("{conv}.jsonl")), &[line]);
        if others {
            seed_tab_row(&made[1], &conv, &twin);
            k2_core::db::shared().lock().execute("UPDATE workspace_tab_sessions SET session_id = ?1 WHERE pane_group_id = ?1", [&conv]).expect("on record");
        }
        let args = if started { vec!["--session-id".to_string(), conv.clone()] } else { vec![] };
        let cfg = DaemonPtyConfig { cols: 80, rows: 24, cwd: Some(ws.clone()), program: Some("claude".into()), args, ..DaemonPtyConfig::default() };
        let session = DaemonPtySession::spawn(cfg).expect("spawn shim PTY");
        let key = format!("tab-{}", uuid::Uuid::new_v4());
        v2_session_map::register(key.clone(), Arc::clone(&session));
        let sid = session.session_id.to_string();
        activity_transcript::note_conversation(&sid, &conv);
        activity_transcript::poll_all_once(now_ms());
        assert_eq!(activity_transcript::conversation_of(&sid).map(|(c, _)| c), Some(conv), "{what}");
        followed.push((what, activity_transcript::transcript_read_at(&sid).is_some()));
        v2_session_map::unregister(&key);
        session.kill();
    }
    std::fs::set_permissions(&above, std::fs::Permissions::from_mode(0o755)).expect("open");
    let _ = std::fs::remove_dir_all(&above);
    // Root lists it and sees the other folder, so there it isn't followed.
    let want: Vec<_> = followed.iter().enumerate().map(|(n, (what, _))| (*what, n == 0 && !root)).collect();
    assert_eq!(followed, want, "root: {root}");
}

/// T-S3g + T-S3b (daemon).
#[test]
fn two_fresh_codex_tabs_adopt_distinct_rollouts_without_relocating() {
    let env = Env::new("g");
    let ws = tmp_dir("ws-g");
    let pid = format!("act3-g-{}", uuid::Uuid::new_v4());
    seed_project(&pid, &ws);
    let (a, b) = (uuid::Uuid::new_v4().to_string(), uuid::Uuid::new_v4().to_string());
    register(&a, "tab-codex-a", "codex", &ws);
    std::thread::sleep(Duration::from_millis(5));
    register(&b, "tab-codex-b", "codex", &ws);

    let day = codex_day_dir(&env.home);
    let t = now_ms();
    let ra = codex_rollout(&day, "conv-codex-a", &ws, t);
    let rb = codex_rollout(&day, "conv-codex-b", &ws, t + 10);
    // Another cwd's rollout is never adopted.
    let other = tmp_dir("ws-other");
    codex_rollout(&day, "conv-codex-other", &other, t + 5);

    activity_transcript::poll_all_once(now_ms());
    let ca = activity_transcript::conversation_of(&a).expect("A adopted");
    let cb = activity_transcript::conversation_of(&b).expect("B adopted");
    assert_eq!(ca, ("conv-codex-a".to_string(), ConversationSource::Adopted));
    assert_eq!(cb, ("conv-codex-b".to_string(), ConversationSource::Adopted));

    // A's rollout drives A only.
    append(&ra, &[
        r#"{"timestamp":"2026-09-21T14:13:21.000Z","type":"event_msg","payload":{"type":"task_started"}}"#,
        r#"{"timestamp":"2026-09-21T14:13:22.000Z","type":"response_item","payload":{"type":"function_call","name":"exec_command","arguments":"{\"cmd\":\"cargo test\"}","call_id":"c1"}}"#,
    ]);
    let r = poll_until(&a, "A working", |r| r["display"] == "working");
    assert_eq!(r["evidenceSource"], "transcript");
    assert_ne!(row(&b)["display"], "working", "B's row is untouched by A's rollout");
    append(&ra, &[r#"{"timestamp":"2026-09-21T14:13:29.000Z","type":"event_msg","payload":{"type":"task_complete"}}"#]);
    let r = poll_until(&a, "A idle", |r| r["display"] == "idle");
    assert_eq!(r["reason"], "transcript_turn_end");
    append(&rb, &[r#"{"timestamp":"2026-09-21T14:13:21.000Z","type":"event_msg","payload":{"type":"task_started"}}"#]);
    poll_until(&b, "B working", |r| r["display"] == "working");

    // No per-tick re-locate: a resolved follower never scans again.
    let scans = activity_transcript::resolve_scans();
    let mut at = now_ms();
    for _ in 0..15 {
        at += 200;
        activity_transcript::poll_all_once(at);
    }
    assert_eq!(activity_transcript::resolve_scans(), scans, "resolved followers re-located");

    // A miss backs off (5 s, doubling), never per tick.
    let lonely = tmp_dir("ws-lonely");
    let c = uuid::Uuid::new_v4().to_string();
    register(&c, "tab-codex-c", "codex", &lonely);
    let start = now_ms();
    activity_transcript::poll_all_once(start);
    let after_first = activity_transcript::resolve_scans();
    for step in 1..=20 {
        activity_transcript::poll_all_once(start + step * 200);
    }
    assert_eq!(activity_transcript::resolve_scans(), after_first, "a miss re-scanned inside its backoff");
    activity_transcript::poll_all_once(start + 5_000);
    assert_eq!(activity_transcript::resolve_scans(), after_first + 1);
    for id in [&a, &b, &c] {
        activity_store::unregister(id);
    }
}

pub(super) const STAMPED_TURN: &[&str] = &[
    r#"{"timestamp":"2026-11-19T14:13:20.000Z","type":"event_msg","payload":{"type":"user_message","message":"[thread:sales] run the tests please"}}"#,
    r#"{"timestamp":"2026-11-19T14:13:20.100Z","type":"event_msg","payload":{"type":"task_started"}}"#,
];

/// The `[thread:<addr>]` stamps the follower published for `sid`.
pub(super) fn stamps(rx: &mut tokio::sync::broadcast::Receiver<activity_transcript::TranscriptEvent>, sid: &str) -> Vec<String> {
    let mut out = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        if ev.session_id == sid {
            if let Some(addr) = ev.signal.thread_addr() {
                out.push(addr.to_string());
            }
        }
    }
    out
}

/// The Codex report: a Codex session idle for over two minutes has a
/// parked reader. A Thread line K2 typed in wakes it, so one pass reads
/// the stamped `user_message` + `task_started`: the stamp is published
/// (the take check sees it) and the row is working.
#[test]
fn a_delivered_line_wakes_a_long_idle_codex_reader() {
    let env = Env::new("wake");
    let ws = tmp_dir("ws-wake");
    let pid = format!("act3-wake-{}", uuid::Uuid::new_v4());
    seed_project(&pid, &ws);
    let sid = uuid::Uuid::new_v4().to_string();
    register(&sid, "tab-codex-wake", "codex", &ws);
    let day = codex_day_dir(&env.home);
    let rollout = codex_rollout(&day, "conv-codex-wake", &ws, now_ms());
    let start = now_ms();
    activity_transcript::poll_all_once(start);
    assert_eq!(
        activity_transcript::conversation_of(&sid),
        Some(("conv-codex-wake".to_string(), ConversationSource::Adopted))
    );
    let mut rx = activity_transcript::subscribe();

    // Three minutes idle: past IDLE_FOLLOW_MS, the reader is parked.
    let t = start + activity_transcript::IDLE_FOLLOW_MS + 60_000;
    activity_transcript::poll_all_once(t);
    append(&rollout, STAMPED_TURN);
    activity_transcript::poll_all_once(t + 200);
    assert_ne!(row(&sid)["display"], "working", "parked: the new records are not read without a wake");
    assert!(stamps(&mut rx, &sid).is_empty(), "parked: no stamp read");

    // K2 types the line in: one pass reads it.
    activity_transcript::note_delivery(&sid);
    activity_transcript::poll_all_once(t + 400);
    assert_eq!(stamps(&mut rx, &sid), vec!["sales".to_string()], "the stamp is read in one pass");
    let r = row(&sid);
    assert_eq!(r["display"], "working", "{r}");
    assert_eq!(r["evidenceSource"], "transcript");
    assert_eq!(activity_transcript::transcript_read_at(&sid), Some(t + 400), "the take check sees a fresh read");
    activity_store::unregister(&sid);
}

/// Codex `/new` sends no hook: while a delivered line is watched, the
/// follower switches to the newer rollout for its cwd and reads it.
#[test]
fn a_watched_codex_session_follows_its_newer_rollout() {
    let env = Env::new("new");
    let ws = tmp_dir("ws-new");
    let pid = format!("act3-new-{}", uuid::Uuid::new_v4());
    seed_project(&pid, &ws);
    let sid = uuid::Uuid::new_v4().to_string();
    register(&sid, "tab-codex-new", "codex", &ws);
    let day = codex_day_dir(&env.home);
    codex_rollout(&day, "conv-codex-old", &ws, now_ms());
    activity_transcript::poll_all_once(now_ms());
    assert_eq!(
        activity_transcript::conversation_of(&sid),
        Some(("conv-codex-old".to_string(), ConversationSource::Adopted))
    );
    // `/new`: a fresh rollout begins after the old one went quiet.
    let fresh = codex_rollout(&day, "conv-codex-fresh", &ws, now_ms() + 1_000);
    let mut rx = activity_transcript::subscribe();
    // Without a delivery the follower stays where it is.
    activity_transcript::poll_all_once(now_ms());
    assert_eq!(activity_transcript::conversation_of(&sid).map(|c| c.0).as_deref(), Some("conv-codex-old"));

    activity_transcript::note_delivery(&sid);
    append(&fresh, STAMPED_TURN);
    activity_transcript::poll_all_once(now_ms());
    assert_eq!(
        activity_transcript::conversation_of(&sid),
        Some(("conv-codex-fresh".to_string(), ConversationSource::Adopted))
    );
    assert_eq!(stamps(&mut rx, &sid), vec!["sales".to_string()]);
    assert_eq!(row(&sid)["display"], "working");
    activity_store::unregister(&sid);
}

/// 0.45.0 integration (k2 sidecar × A18): a sidecar tab still waiting for
/// its conversation (`adopt_since` set) is adopted by the sidecar's own
/// watch, which also moves the pane-keyed Chats name. The follower may
/// follow the rollout for activity, but it never stamps that row.
#[test]
fn follower_leaves_a_pending_sidecar_row_to_the_sidecar_adoption() {
    let env = Env::new("s");
    let ws = tmp_dir("ws-s");
    let pid = format!("act3-s-{}", uuid::Uuid::new_v4());
    seed_project(&pid, &ws);
    seed_tab_row(&pid, "codex-s", &ws);
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::sidecar::stamp_meta(&conn, &pid, "codex-s", Some("owner"), None, Some(1))
            .expect("stamp sidecar meta");
    }
    let sid = uuid::Uuid::new_v4().to_string();
    register(&sid, "tab-codex-s", "codex", &ws);

    let day = codex_day_dir(&env.home);
    codex_rollout(&day, "conv-codex-s", &ws, now_ms());
    activity_transcript::poll_all_once(now_ms());

    assert_eq!(
        activity_transcript::conversation_of(&sid),
        Some(("conv-codex-s".to_string(), ConversationSource::Adopted)),
        "the follower still follows the rollout for activity"
    );
    assert_eq!(tab_session_id(&pid, "codex-s"), None, "a pending sidecar row is not stamped by the follower");
    let meta = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::sidecar::meta(&conn, &pid, "codex-s").expect("sidecar meta")
    };
    assert_eq!(meta.adopt_since, Some(1), "the sidecar's adoption is still pending");
    activity_store::unregister(&sid);
}

/// The tab's row says it runs `command` on `conversation`.
fn set_tab(project_id: &str, pane: &str, command: &str, conversation: &str) {
    let db = k2_core::db::shared();
    db.lock()
        .execute(
            "UPDATE workspace_tab_sessions SET command = ?3, session_id = ?4 WHERE project_id = ?1 AND pane_group_id = ?2",
            [project_id, pane, command, conversation],
        )
        .expect("tab row");
}

/// A Codex or Gemini tab in its own workspace, as the tab bar sees it: the
/// row, the number, the live session and a person's renames by the tab's
/// pane key (all the app has until it hears the conversation).
struct NamedTab<'a> {
    env: &'a Env,
    harness: &'a str,
    ws: PathBuf,
    pid: String,
    pane: String,
    sid: String,
}

impl<'a> NamedTab<'a> {
    fn open(env: &'a Env, harness: &'a str) -> Self {
        let ws = tmp_dir(&format!("ws-n-{harness}"));
        let pid = format!("act3-n-{}", uuid::Uuid::new_v4());
        seed_project(&pid, &ws);
        let pane = uuid::Uuid::new_v4().to_string();
        seed_tab_row(&pid, &pane, &ws);
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.execute("UPDATE workspace_tab_sessions SET command = ?2 WHERE project_id = ?1", rusqlite::params![pid, harness])
                .expect("harness of the row");
            k2_core::workspace_session_handles::allocate_ordinal(&conn, &pid, &pane).expect("ordinal");
        }
        let sid = uuid::Uuid::new_v4().to_string();
        register(&sid, &format!("tab-{pane}"), harness, &ws);
        Self { env, harness, ws, pid, pane, sid }
    }

    fn rename(&self, key: &str, name: &str) -> k2_core::chat_history::RenameOutcome {
        k2_core::chat_history::rename_session_scoped(self.harness, key, name, Some(&self.ws.to_string_lossy())).expect("rename")
    }

    /// The CLI begins a conversation in this folder; its id.
    fn begin_conversation(&self) -> String {
        let conv = uuid::Uuid::new_v4().to_string();
        if self.harness == "codex" {
            codex_rollout(&codex_day_dir(&self.env.home), &conv, &self.ws, now_ms());
        } else {
            let gemini = self.env.home.join(".gemini");
            let chats = gemini.join("tmp").join("n").join("chats");
            std::fs::create_dir_all(&chats).expect("gemini chats");
            let projects = serde_json::json!({ "projects": { self.ws.to_string_lossy(): "n" } });
            std::fs::write(gemini.join("projects.json"), projects.to_string()).expect("projects.json");
            append(&chats.join(format!("session-{conv}.jsonl")), &[&serde_json::json!({ "sessionId": conv }).to_string()]);
        }
        conv
    }

    /// A name K2 has under `key` since `secs_ago`.
    fn leave_name(&self, key: &str, name: &str, secs_ago: i64) {
        let db = k2_core::db::shared();
        db.lock()
            .execute(
                "INSERT INTO chat_session_names (provider, session_id, custom_name, pinned, updated_at) \
                 VALUES (?1, ?2, ?3, 0, unixepoch() - ?4)",
                rusqlite::params![self.harness, key, name, secs_ago],
            )
            .expect("name");
    }

    fn name_of(&self, key: &str) -> Option<String> {
        k2_core::chat_history::get_custom_names().expect("names").remove(&format!("{}:{key}", self.harness))
    }

    fn address(&self, key: &str) -> Option<String> {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::workspace_session_handles::current_address_for(&conn, &self.pid, key).expect("address")
    }

    /// The chat a message to `<workspace>/<name>` reaches.
    fn reached_at(&self, name: &str) -> String {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::workspace_session_handles::resolve_for_delivery(&conn, &self.pid, name)
            .unwrap_or_else(|e| panic!("{name} reaches a chat: {e}"))
            .conversation_key
    }
}

impl Drop for NamedTab<'_> {
    fn drop(&mut self) {
        activity_store::unregister(&self.sid);
        let _ = std::fs::remove_dir_all(&self.ws);
    }
}

/// A tab a person named before its conversation was known keeps the name
/// (and so its address) once the conversation is adopted.
#[test]
fn a_name_given_before_adoption_moves_to_the_conversation() {
    let env = Env::new("n");
    for harness in ["codex", "gemini"] {
        let tab = NamedTab::open(&env, harness);
        let name = format!("Named {harness}");
        tab.rename(&tab.pane, &name);
        let before = tab.address(&tab.pane).expect("address before");
        assert!(before.ends_with(&format!("/named-{harness}")), "{before}");

        let conv = tab.begin_conversation();
        activity_transcript::poll_all_once(now_ms());
        assert_eq!(tab_session_id(&tab.pid, &tab.pane).as_deref(), Some(conv.as_str()), "{harness}: adopted");
        assert_eq!(tab.address(&conv), Some(before), "{harness}: the same address");
        assert_eq!(tab.name_of(&conv), Some(name), "{harness}");
        assert_eq!(tab.name_of(&tab.pane), None, "{harness}: one name, on the conversation");
    }
}

/// The app names a tab by its pane key until it hears the conversation, so
/// a rename minutes into the chat comes in under a key K2 no longer uses:
/// it names the conversation all the same.
#[test]
fn a_rename_by_the_pane_key_names_the_known_conversation() {
    let env = Env::new("p");
    for harness in ["codex", "gemini"] {
        let tab = NamedTab::open(&env, harness);
        let conv = tab.begin_conversation();
        activity_transcript::poll_all_once(now_ms());
        assert_eq!(tab_session_id(&tab.pid, &tab.pane).as_deref(), Some(conv.as_str()), "{harness}: adopted");

        let out = tab.rename(&tab.pane, "Late name");
        assert_eq!(out.conversation_key, conv, "{harness}");
        assert_eq!(tab.name_of(&conv).as_deref(), Some("Late name"), "{harness}");
        assert_eq!(tab.name_of(&tab.pane), None, "{harness}: nothing left on the pane key");
        assert!(tab.address(&conv).expect("address").ends_with("/late-name"), "{harness}");
    }
}

/// A cleared name stays cleared, also one an earlier version had left on the
/// pane key; and the old name still reaches the chat.
#[test]
fn a_cleared_name_never_comes_back() {
    let env = Env::new("clear");
    let tab = NamedTab::open(&env, "codex");
    let conv = tab.begin_conversation();
    activity_transcript::poll_all_once(now_ms());
    tab.leave_name(&tab.pane, "Old name", 60);

    tab.rename(&tab.pane, "");
    assert_eq!(tab.name_of(&conv).as_deref(), Some(""), "cleared");
    assert_eq!(tab.name_of(&tab.pane), None, "nothing left to come back");
    assert_eq!(tab.reached_at("old-name"), conv);

    // Cleared in Chats after the tab was named, both before K2 paired them.
    let tab = NamedTab::open(&env, "gemini");
    let conv = tab.begin_conversation();
    tab.leave_name(&tab.pane, "Tab name", 60);
    tab.rename(&conv, "");
    activity_transcript::poll_all_once(now_ms());
    assert_eq!(tab_session_id(&tab.pid, &tab.pane).as_deref(), Some(conv.as_str()), "adopted");
    assert_eq!(tab.name_of(&conv).as_deref(), Some(""));
}

/// Pinning a conversation in Chats gives it no name and takes none: a
/// cleared one stays cleared, and one never named gets the tab's.
#[test]
fn a_pin_is_no_name() {
    let env = Env::new("pin");
    for cleared in [true, false] {
        let tab = NamedTab::open(&env, "codex");
        let conv = tab.begin_conversation();
        tab.leave_name(&tab.pane, "Tab name", 60);
        if cleared {
            tab.rename(&conv, "");
        }
        k2_core::chat_history::toggle_pin("codex", &conv, true).expect("pin");
        activity_transcript::poll_all_once(now_ms());
        assert_eq!(tab_session_id(&tab.pid, &tab.pane).as_deref(), Some(conv.as_str()), "adopted");
        assert_eq!(tab.name_of(&conv).as_deref(), Some(if cleared { "" } else { "Tab name" }), "cleared: {cleared}");
        assert!(k2_core::chat_history::get_pinned().expect("pins").contains(&format!("codex:{conv}")), "still pinned");
    }
}

/// A name lands only on the conversation of its own tab: not on that of a
/// tab with the same key in another workspace, nor on the conversation
/// another tool had in the tab.
#[test]
fn a_name_never_lands_in_another_workspace_or_tool() {
    let env = Env::new("cross");
    let tab = NamedTab::open(&env, "codex");
    let theirs = uuid::Uuid::new_v4().to_string();
    let other_ws = tmp_dir("ws-cross-other");
    let other = format!("act3-x-{}", uuid::Uuid::new_v4());
    seed_project(&other, &other_ws);
    seed_tab_row(&other, &tab.pane, &other_ws);
    set_tab(&other, &tab.pane, "codex", &theirs);
    let out = tab.rename(&tab.pane, "Mine");
    assert_eq!(out.conversation_key, tab.pane, "its conversation isn't known yet");
    assert_eq!(tab.name_of(&theirs), None);

    let tab = NamedTab::open(&env, "codex");
    let claudes = uuid::Uuid::new_v4().to_string();
    set_tab(&tab.pid, &tab.pane, "claude", &claudes);
    tab.rename(&tab.pane, "Codex name");
    assert_eq!(tab.name_of(&claudes), None, "never under Codex");
    let names = k2_core::chat_history::get_custom_names().expect("names");
    assert!(!names.contains_key(&format!("claude:{claudes}")), "{names:?}");
    let _ = std::fs::remove_dir_all(&other_ws);
}

/// Two names in the same second: the conversation's own stays.
#[test]
fn a_tie_keeps_the_conversations_own_name() {
    let env = Env::new("tie");
    let tab = NamedTab::open(&env, "codex");
    let conv = tab.begin_conversation();
    tab.leave_name(&tab.pane, "Tab name", 0);
    tab.rename(&conv, "Chats name");
    {
        let db = k2_core::db::shared();
        db.lock().execute("UPDATE chat_session_names SET updated_at = 1790000000 WHERE session_id IN (?1, ?2)", [&conv, &tab.pane])
            .expect("the same second");
    }
    activity_transcript::poll_all_once(now_ms());
    assert_eq!(tab.name_of(&conv).as_deref(), Some("Chats name"));
    assert_eq!(tab.reached_at("tab-name"), conv);
}

/// Named twice before K2 knew it was one chat, as a tab and as a
/// conversation: the name given last is the name, and the other one still
/// reaches the chat.
#[test]
fn of_two_names_the_last_one_given_stays_and_both_reach_the_chat() {
    let env = Env::new("two");
    for tab_named_last in [true, false] {
        let tab = NamedTab::open(&env, "codex");
        let conv = tab.begin_conversation();
        tab.rename(&tab.pane, "Tab name");
        tab.rename(&conv, "Chats name");
        let (older, last, old_slug) =
            if tab_named_last { (&conv, "Tab name", "chats-name") } else { (&tab.pane, "Chats name", "tab-name") };
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.execute("UPDATE chat_session_names SET updated_at = updated_at - 60 WHERE session_id = ?1", [older])
                .expect("given a minute earlier");
        }
        activity_transcript::poll_all_once(now_ms());
        assert_eq!(tab_session_id(&tab.pid, &tab.pane).as_deref(), Some(conv.as_str()), "adopted");
        assert_eq!(tab.name_of(&conv).as_deref(), Some(last));
        assert_eq!(tab.name_of(&tab.pane), None);
        assert_eq!(tab.reached_at(&last.to_lowercase().replace(' ', "-")), conv);
        assert_eq!(tab.reached_at(old_slug), conv, "the other name still reaches it");
    }
}

/// A named Codex tab outlives the daemon that started it (a restart, the
/// switch to a new app). Its process names no conversation in its argv, so
/// a Codex begun in the same folder afterwards looked like its own: the tab
/// moved onto it and lost its name. It stays on the conversation it had,
/// and the new tab gets the new one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_kept_tab_stays_on_its_named_conversation_after_a_restart() {
    let env = Env::new("kept");
    let ws = tmp_dir("ws-kept");
    let pid = format!("act3-kept-{}", uuid::Uuid::new_v4());
    seed_project(&pid, &ws);
    let day = codex_day_dir(&env.home);
    let (a, b) = (uuid::Uuid::new_v4().to_string(), uuid::Uuid::new_v4().to_string());
    let kept = spawn_pty("codex", &ws, &format!("tab-{a}"));
    let path = ws.to_string_lossy().into_owned();
    k2_core::chat_history::rename_session_scoped("codex", &a, "Night shift", Some(&path)).expect("rename");
    let first = uuid::Uuid::new_v4().to_string();
    codex_rollout(&day, &first, &ws, now_ms());
    activity_transcript::poll_all_once(now_ms());
    assert_eq!(tab_session_id(&pid, &a).as_deref(), Some(first.as_str()), "paired before the restart");

    // The daemon leaves; past the adoption slack, the next one adopts the
    // running process.
    let sid = kept.session_id.to_string();
    assert!(activity_store::save_for_restart(&sid).expect("carried over"));
    std::thread::sleep(Duration::from_millis(2_500));
    activity_store::clear_for_tests();
    v2_session_map::register(format!("tab-{a}"), Arc::clone(&kept));
    assert!(activity_store::restore_after_adoption(&sid), "taken over");
    let fresh = spawn_pty("codex", &ws, &format!("tab-{b}"));
    let second = uuid::Uuid::new_v4().to_string();
    codex_rollout(&day, &second, &ws, now_ms());
    activity_transcript::poll_all_once(now_ms());

    assert_eq!(tab_session_id(&pid, &a).as_deref(), Some(first.as_str()), "the kept tab stays");
    assert_eq!(tab_session_id(&pid, &b).as_deref(), Some(second.as_str()), "the new tab has the new conversation");
    let names = k2_core::chat_history::get_custom_names().expect("names");
    assert_eq!(names.get(&format!("codex:{first}")).map(String::as_str), Some("Night shift"), "{names:?}");
    for (key, s) in [(&a, &kept), (&b, &fresh)] {
        v2_session_map::unregister(&format!("tab-{key}"));
        s.kill();
    }
    let _ = std::fs::remove_dir_all(&ws);
}

/// A Codex tab whose daemon leaves and whose next one adopts it: paired
/// with `first` before, its carried file as the old daemon left it.
struct KeptTab {
    ws: PathBuf,
    pid: String,
    pane: String,
    sid: String,
    first: String,
    kept: Arc<DaemonPtySession>,
}

impl KeptTab {
    fn leave(env: &Env, edit: impl Fn(&mut serde_json::Value)) -> Self {
        let ws = tmp_dir("ws-kept");
        let pid = format!("act3-kept-{}", uuid::Uuid::new_v4());
        seed_project(&pid, &ws);
        let pane = uuid::Uuid::new_v4().to_string();
        let kept = spawn_pty("codex", &ws, &format!("tab-{pane}"));
        let first = uuid::Uuid::new_v4().to_string();
        codex_rollout(&codex_day_dir(&env.home), &first, &ws, now_ms());
        activity_transcript::poll_all_once(now_ms());
        assert_eq!(tab_session_id(&pid, &pane).as_deref(), Some(first.as_str()), "paired before the restart");
        let sid = kept.session_id.to_string();
        assert!(activity_store::save_for_restart(&sid).expect("carried over"));
        let file = activity_store::carried_rows_dir().join(format!("{sid}.json"));
        let mut carried: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).expect("carried file")).expect("json");
        edit(&mut carried);
        std::fs::write(&file, carried.to_string()).expect("carried file");
        std::thread::sleep(Duration::from_millis(2_500));
        activity_store::clear_for_tests();
        Self { ws, pid, pane, sid, first, kept }
    }

    fn register(&self) {
        v2_session_map::register(format!("tab-{}", self.pane), Arc::clone(&self.kept));
    }

    fn conversation(&self) -> Option<String> {
        tab_session_id(&self.pid, &self.pane)
    }
}

impl Drop for KeptTab {
    fn drop(&mut self) {
        v2_session_map::unregister(&format!("tab-{}", self.pane));
        self.kept.kill();
        let _ = std::fs::remove_dir_all(&self.ws);
    }
}

/// The follower may look between the adoption and the rest of the hand-over,
/// and the restart may have taken long or the clock been set: the tab is on
/// its conversation all the same, as long as its session runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_kept_tab_is_on_its_conversation_from_its_first_look() {
    let env = Env::new("seed");
    let hour = 3_600_000;
    for saved_at in [now_ms(), now_ms() - 24 * hour, now_ms() + 24 * hour] {
        let tab = KeptTab::leave(&env, |file| file["saved_at"] = saved_at.into());
        // Begun in the folder while the daemon was away.
        codex_rollout(&codex_day_dir(&env.home), &uuid::Uuid::new_v4().to_string(), &tab.ws, now_ms());
        tab.register();
        activity_transcript::poll_all_once(now_ms());
        activity_store::restore_after_adoption(&tab.sid);
        activity_transcript::poll_all_once(now_ms() + 60_000);
        assert_eq!(tab.conversation().as_deref(), Some(tab.first.as_str()), "saved at {saved_at}");
        assert_eq!(activity_transcript::conversation_of(&tab.sid).map(|c| c.0), Some(tab.first.clone()), "saved at {saved_at}");
    }
}

/// A kept tab whose daemon left no conversation for it (the first update to
/// a version that does; an empty id is none): what begins after another tab
/// of the folder started is never taken for its own. Alone in the folder, it
/// goes on as before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_kept_tab_with_no_conversation_left_for_it_takes_no_other_tabs() {
    let env = Env::new("bare");
    let day = codex_day_dir(&env.home);
    let none = |file: &mut serde_json::Value| drop(file.as_object_mut().expect("object").remove("conversation"));
    let empty = |file: &mut serde_json::Value| file["conversation"] = " ".into();
    for edit in [none as fn(&mut serde_json::Value), empty] {
        let tab = KeptTab::leave(&env, edit);
        tab.register();
        activity_store::restore_after_adoption(&tab.sid);
        let other = uuid::Uuid::new_v4().to_string();
        let fresh = spawn_pty("codex", &tab.ws, &format!("tab-{other}"));
        let second = uuid::Uuid::new_v4().to_string();
        codex_rollout(&day, &second, &tab.ws, now_ms());
        activity_transcript::poll_all_once(now_ms());
        assert_eq!(tab.conversation().as_deref(), Some(tab.first.as_str()), "the kept tab stays");
        assert_eq!(tab_session_id(&tab.pid, &other).as_deref(), Some(second.as_str()), "the new tab has its own");

        // Also once the other tab has closed.
        v2_session_map::unregister(&format!("tab-{other}"));
        fresh.kill();
        activity_transcript::poll_all_once(now_ms() + 120_000);
        assert_eq!(tab.conversation().as_deref(), Some(tab.first.as_str()), "a closed tab's is no more its own");
    }

    let alone = KeptTab::leave(&env, none);
    alone.register();
    let next = uuid::Uuid::new_v4().to_string();
    codex_rollout(&day, &next, &alone.ws, now_ms());
    activity_transcript::poll_all_once(now_ms());
    assert_eq!(alone.conversation().as_deref(), Some(next.as_str()), "the only tab of the folder");
}

/// Two Codex tabs of one folder kept across a restart: one knows its
/// conversation (its daemon left it), one has none yet. Whichever registers
/// first, the one with none takes the conversation it begins: the other has
/// its own and takes nothing new.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_kept_tab_that_has_its_conversation_leaves_the_other_kept_tab_free() {
    let env = Env::new("kept2");
    let day = codex_day_dir(&env.home);
    for paired_first in [true, false] {
        let ws = tmp_dir("ws-kept2");
        let pid = format!("act3-kept2-{}", uuid::Uuid::new_v4());
        seed_project(&pid, &ws);
        let (a, b) = (uuid::Uuid::new_v4().to_string(), uuid::Uuid::new_v4().to_string());
        let pa = spawn_pty("codex", &ws, &format!("tab-{a}"));
        let first = uuid::Uuid::new_v4().to_string();
        codex_rollout(&day, &first, &ws, now_ms());
        activity_transcript::poll_all_once(now_ms());
        let pb = spawn_pty("codex", &ws, &format!("tab-{b}"));
        assert_eq!(tab_session_id(&pid, &a).as_deref(), Some(first.as_str()), "paired before the restart");
        for s in [&pa, &pb] {
            assert!(activity_store::save_for_restart(&s.session_id.to_string()).expect("carried over"));
        }
        std::thread::sleep(Duration::from_millis(2_500));
        activity_store::clear_for_tests();
        let order = if paired_first { [(&a, &pa), (&b, &pb)] } else { [(&b, &pb), (&a, &pa)] };
        for (key, s) in order {
            v2_session_map::register(format!("tab-{key}"), Arc::clone(s));
        }
        let second = uuid::Uuid::new_v4().to_string();
        codex_rollout(&day, &second, &ws, now_ms());
        activity_transcript::poll_all_once(now_ms());
        assert_eq!(tab_session_id(&pid, &a).as_deref(), Some(first.as_str()), "paired first: {paired_first}");
        assert_eq!(tab_session_id(&pid, &b).as_deref(), Some(second.as_str()), "paired first: {paired_first}");
        for (key, s) in [(&a, &pa), (&b, &pb)] {
            v2_session_map::unregister(&format!("tab-{key}"));
            s.kill();
        }
        let _ = std::fs::remove_dir_all(&ws);
    }
}

fn detect_started(ws: &Path, pane: &str) -> Option<String> {
    let r = k2_daemon::chat_routes::handle_detect_active(&std::collections::HashMap::from([
        ("provider".to_string(), "codex".to_string()),
        ("project_path".to_string(), ws.to_string_lossy().into_owned()),
        ("mode".to_string(), "started".to_string()),
        ("pane".to_string(), pane.to_string()),
    ]));
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
    v["sessionId"].as_str().map(str::to_string)
}

/// `chat/detect-active?mode=started`, what a tab just started is in:
/// - a running main chat whose conversation K2 has (not followed: agy, or a
///   kept one) doesn't keep a new tab from its own;
/// - a kept tab with none takes nothing begun after another tab started,
///   also once that tab has closed;
/// - a tab running in another folder is in nothing of this one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_a_tab_that_just_started_is_in() {
    let env = Env::new("started");
    let day = codex_day_dir(&env.home);
    let ws = tmp_dir("ws-started");
    let pid = format!("act3-started-{}", uuid::Uuid::new_v4());
    seed_project(&pid, &ws);
    {
        let db = k2_core::db::shared();
        db.lock()
            .execute(
                "INSERT INTO workspace_sessions (id, project_id, session_id, harness, owner, status, created_at) \
                 VALUES (?1, ?2, 'conv-main', 'codex', 'user', 'running', unixepoch())",
                rusqlite::params![uuid::Uuid::new_v4().to_string(), pid],
            )
            .expect("the main chat's conversation");
    }
    let main = spawn_pty("codex", &ws, &pid);
    let fresh = uuid::Uuid::new_v4().to_string();
    let tab = spawn_pty("codex", &ws, &format!("tab-{fresh}"));
    let begun = uuid::Uuid::new_v4().to_string();
    codex_rollout(&day, &begun, &ws, now_ms());
    assert_eq!(detect_started(&ws, &fresh), Some(begun), "the main chat has its own");
    for (key, s) in [(pid.clone(), &main), (format!("tab-{fresh}"), &tab)] {
        v2_session_map::unregister(&key);
        s.kill();
    }

    // A kept tab that never had a conversation; another opens, begins one
    // and closes.
    let kept_pane = uuid::Uuid::new_v4().to_string();
    let kept = spawn_pty("codex", &ws, &format!("tab-{kept_pane}"));
    assert!(activity_store::save_for_restart(&kept.session_id.to_string()).expect("carried over"));
    std::thread::sleep(Duration::from_millis(2_500));
    activity_store::clear_for_tests();
    v2_session_map::register(format!("tab-{kept_pane}"), Arc::clone(&kept));
    let other = spawn_pty("codex", &ws, "tab-other");
    codex_rollout(&day, &uuid::Uuid::new_v4().to_string(), &ws, now_ms());
    v2_session_map::unregister("tab-other");
    other.kill();
    assert_eq!(detect_started(&ws, &kept_pane), None, "the closed tab's is not the kept tab's");
    v2_session_map::unregister(&format!("tab-{kept_pane}"));
    kept.kill();

    // A tab running elsewhere, asked about under this folder.
    let elsewhere = tmp_dir("ws-elsewhere");
    let away = spawn_pty("codex", &elsewhere, "tab-away");
    codex_rollout(&day, &uuid::Uuid::new_v4().to_string(), &elsewhere, now_ms());
    activity_transcript::poll_all_once(now_ms());
    assert!(activity_transcript::conversation_of(&away.session_id.to_string()).is_some(), "it follows its own");
    assert_eq!(detect_started(&ws, "away"), None);
    v2_session_map::unregister("tab-away");
    away.kill();
    let _ = std::fs::remove_dir_all(&ws);
    let _ = std::fs::remove_dir_all(&elsewhere);
}

/// A running tab in a worktree has no row of its own (its folder is no
/// workspace): its conversation is taken in the project all the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_tab_never_resumes_what_a_running_worktree_tab_is_in() {
    let env = Env::new("wt-live");
    let ws = tmp_dir("ws-wt-live");
    let pid = format!("act3-wt-{}", uuid::Uuid::new_v4());
    seed_project(&pid, &ws);
    let wt = ws.join(".worktrees").join("feat");
    std::fs::create_dir_all(&wt).expect("worktree");
    let day = codex_day_dir(&env.home);
    let free = uuid::Uuid::new_v4().to_string();
    let older = codex_rollout(&day, &free, &ws, now_ms() - 60_000);
    let an_hour_ago = std::time::SystemTime::now() - Duration::from_secs(3_600);
    std::fs::File::options().write(true).open(&older).and_then(|f| f.set_modified(an_hour_ago)).expect("mtime");
    let live = spawn_pty("codex", &wt, "tab-wt-live");
    let held = uuid::Uuid::new_v4().to_string();
    codex_rollout(&day, &held, &wt, now_ms());
    activity_transcript::poll_all_once(now_ms());
    assert_eq!(activity_transcript::conversation_of(&live.session_id.to_string()).map(|c| c.0), Some(held), "the worktree tab's");
    let path = ws.to_string_lossy().into_owned();
    let found = k2_core::chat_history::newest_to_resume("codex", &path, &path, Some("new-pane")).expect("look");
    assert_eq!(found.as_deref(), Some(free.as_str()));
    v2_session_map::unregister("tab-wt-live");
    live.kill();
    let _ = std::fs::remove_dir_all(&ws);
}

/// T-S3f: the activity follower sees every turn appended to the file. (The
/// Chat view's tail that once shared the file was deleted in 0.46.5; the
/// follower runs on its own.)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn activity_follower_sees_every_turn() {
    let env = Env::new("f");
    let ws = tmp_dir("ws-f");
    let conv = uuid::Uuid::new_v4().to_string();
    let path = claude_dir(&env.home, &ws).join(format!("{conv}.jsonl"));
    let first = serde_json::json!({"type": "user", "uuid": "u0", "cwd": ws.to_string_lossy(), "timestamp": "2026-09-21T14:13:00.000Z",
        "message": {"role": "user", "content": "Earlier synthetic prompt."}});
    append(&path, &[&first.to_string()]);

    let sid = uuid::Uuid::new_v4().to_string();
    register(&sid, "tab-claude-f", "claude", &ws);
    // The owner's hook claim names the conversation (no hooks after that).
    activity_transcript::note_conversation(&sid, &conv);
    let mut signals = activity_transcript::subscribe();
    activity_transcript::poll_all_once(now_ms());
    assert_eq!(activity_transcript::conversation_of(&sid), Some((conv.clone(), ConversationSource::Hook)));

    let mut act_signals = 0usize;
    let turns = 6;
    for i in 0..turns {
        append(&path, &[&format!(
            r#"{{"type":"user","uuid":"u{i}x","timestamp":"2026-09-21T14:14:0{i}.000Z","message":{{"role":"user","content":"Synthetic prompt {i}."}}}}"#
        )]);
        activity_transcript::poll_all_once(now_ms());
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    // The file was born just before the spawn (inside the adoption
    // slack), so the activity follower reads it from its first record:
    // `turns` appended prompts plus the seed one.
    let want_signals = turns + 1;
    while act_signals < want_signals && tokio::time::Instant::now() < deadline {
        activity_transcript::poll_all_once(now_ms());
        while let Ok(ev) = signals.try_recv() {
            if ev.session_id == sid {
                act_signals += 1;
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    // One more poll after a pause: a turn counted twice would show up here.
    tokio::time::sleep(Duration::from_millis(300)).await;
    activity_transcript::poll_all_once(now_ms());
    while let Ok(ev) = signals.try_recv() {
        if ev.session_id == sid {
            act_signals += 1;
        }
    }
    assert_eq!(act_signals, want_signals, "the activity follower saw one turn start per record, each once");
    assert_eq!(row(&sid)["evidenceSource"], "transcript");
    activity_store::unregister(&sid);
}

fn spawn_pty(program: &str, cwd: &Path, key: &str) -> Arc<DaemonPtySession> {
    let cfg = DaemonPtyConfig {
        cols: 80,
        rows: 24,
        cwd: Some(cwd.to_path_buf()),
        program: Some(program.to_string()),
        ..DaemonPtyConfig::default()
    };
    let session = DaemonPtySession::spawn(cfg).expect("spawn shim PTY");
    v2_session_map::register(key.to_string(), Arc::clone(&session));
    session
}

/// T-S3h.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hermes_marker_is_working_and_prose_is_not() {
    let _env = Env::new("h");
    let ws = tmp_dir("ws-h");
    let hermes = spawn_pty("hermes", &ws, "tab-hermes-h");
    let cursor = spawn_pty("cursor-agent", &ws, "tab-cursor-h");
    let (hs, cs) = (hermes.session_id.to_string(), cursor.session_id.to_string());
    assert_eq!(row(&hs)["harness"], "hermes");
    assert_eq!(row(&cs)["harness"], "cursor");

    // `cat` echoes what it reads: the grid shows the text.
    hermes.write(&b"msg=interrupt . /queue . Ctrl+C cancel\n"[..]);
    cursor.write(&b"I'm waiting for the build to finish.\n"[..]);
    let r = poll_until(&hs, "hermes working from its marker", |r| r["display"] == "working");
    assert_eq!(r["evidenceSource"], "screen");
    // Give the prose the same chances: it never counts.
    for _ in 0..5 {
        activity_transcript::poll_all_once(now_ms() + 1_100);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let c = row(&cs);
    assert_eq!(c["display"], "idle");
    assert_eq!(c["reason"], "unconfirmed", "prose is not evidence: {c}");

    for (key, s) in [("tab-hermes-h", &hermes), ("tab-cursor-h", &cursor)] {
        v2_session_map::unregister(key);
        s.kill();
    }
}
