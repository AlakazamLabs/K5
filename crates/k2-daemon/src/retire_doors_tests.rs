//! Every door to a retired agent (prd-retire-agent-v1 S1): the ones that
//! came after the first list (held messages, jobs, hires, Postal, the folder
//! trust queue, heartbeats set from elsewhere, API cells), what a daemon
//! does while nobody can say who is retired, and a scan that fails when a
//! new way to start or type into an agent appears.

use std::path::{Path, PathBuf};

use super::*;

fn ids_of(steps: &Value, step: &str) -> Value {
    steps["steps"].as_array().expect("steps").iter().find(|s| s["step"] == step).cloned().unwrap_or_else(|| panic!("no step {step}: {steps}"))
}

// ── The list of doors ────────────────────────────────────────────────

fn source_files() -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(dir).expect("a source folder").flatten() {
            let p = e.path();
            if p.is_dir() {
                if p.file_name().is_some_and(|n| n.to_string_lossy().ends_with("tests")) {
                    continue;
                }
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }
    let mut out = Vec::new();
    walk(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut out);
    out.sort();
    out
}

/// The source lines outside comments and test modules. Code goes on after
/// a test module in many files, so only the module itself is left out: to
/// the line that closes it (rustfmt puts that `}` at the module's own
/// indent), or the one `mod x;` line.
fn code(src: &str) -> String {
    let mut out = String::new();
    let mut lines = src.lines().peekable();
    while let Some(l) = lines.next() {
        if l.trim() == "#[cfg(test)]" || l.trim().starts_with("#[cfg(all(test") {
            let indent = &l[..l.len() - l.trim_start().len()];
            while lines.peek().is_some_and(|n| n.trim_start().starts_with("#[") || n.trim_start().starts_with("//")) {
                lines.next();
            }
            let next = lines.peek().map(|n| n.trim()).unwrap_or("");
            let module = ["mod ", "pub mod ", "pub(crate) mod ", "pub(super) mod "].iter().any(|m| next.starts_with(m));
            if module {
                let one_line = next.ends_with(';') || next.ends_with('}');
                lines.next();
                if !one_line {
                    let close = format!("{indent}}}");
                    assert!(lines.any(|n| n == close), "a test module that doesn't end: {next}");
                }
                continue;
            }
        }
        if !l.trim_start().starts_with("//") {
            out.push_str(l);
            out.push('\n');
        }
    }
    out
}

/// The scan reads on after a test module, and skips only that. Bite: stop
/// at the first one.
#[test]
fn the_scan_reads_the_code_after_a_test_module() {
    let src = "fn a() {}\n#[cfg(test)]\n#[path = \"t.rs\"]\nmod t;\nfn b() {}\n#[cfg(test)]\nmod u {\n    fn in_test() {\n    }\n}\n// fn said() {}\nfn c() {}\n";
    assert_eq!(code(src), "fn a() {}\nfn b() {}\nfn c() {}\n");
}

/// One place that can start a session of an agent or type into one.
struct Door {
    file: &'static str,
    /// What starts or types, and how often the file does.
    call: &'static str,
    times: usize,
    /// The check in that file that stops it for a retired agent; `None`:
    /// why it needs none.
    guard: Result<&'static str, &'static str>,
}

const fn door(file: &'static str, call: &'static str, times: usize, guard: Result<&'static str, &'static str>) -> Door {
    Door { file, call, times, guard }
}

/// The calls that start a process for an agent or put bytes into one, below
/// which there is nothing to guard. Everything else goes through these.
const CALLS: &[&str] = &[
    "DaemonPtySession::spawn(",
    "DaemonPtySession::adopt(",
    // A session kept over a restart taken back on kessel-term.
    "DaemonPtySession::adopt_kessel(",
    // kessel-term: the new engine's start, and a viewer's input on it.
    "DaemonPtySession::spawn_kessel(",
    ".handle_inbound(",
    ".create_with_env(",
    ".try_write(",
    "session.write(",
    "attempt_delivery(",
    "attempt_sidecar_delivery(",
    "attempt_session_delivery(",
    "inject_framed_locked_as(",
    // An agent pane's doors: a command queued for a pane, the
    // signals that bypass the chokepoint, a launch's held first prompt.
    "pane_deliveries::queue(",
    "commands::queue_for(",
    "deliver_bypassing(",
    "hold_first_prompt(",
];

const DOORS: &[Door] = &[
    // Starts: A (messages, heartbeats, reminders, a hire's first turn, the
    // folder trust queue, sidecars, remote shells, a restarted terminal
    // host), B (a pane, a changed
    // model, the phone, /v1 sessions and cells), C (a legacy terminal), D
    // (sessions kept over a restart or a server move).
    door("spawn.rs", "DaemonPtySession::spawn(", 1, Ok("retire_guard::spawn_refusal(")),
    door("v2_spawn.rs", "DaemonPtySession::spawn(", 1, Ok("retire_guard::spawn_refused(")),
    door("model_test.rs", "DaemonPtySession::spawn(", 1, Ok("retire_guard::spawn_refusal(")),
    // kessel-term: the new engine's door, called only by spawn.rs and
    // v2_spawn.rs above, after their checks.
    door("terminal_engine.rs", "DaemonPtySession::spawn(", 1, Err("called only by the two spawn doors, after their checks")),
    door("terminal_engine.rs", "DaemonPtySession::spawn_kessel(", 1, Err("called only by the two spawn doors, after their checks")),
    door("terminal_lifecycle_routes.rs", ".create_with_env(", 1, Ok("retire_guard::spawn_refused(")),
    door("ptyd_adopt.rs", "DaemonPtySession::adopt(", 1, Ok("adopt_blocked(")),
    door("ptyd_adopt.rs", "DaemonPtySession::adopt_kessel(", 1, Ok("adopt_blocked(")),
    door("llm_accounts_runtime.rs", "DaemonPtySession::spawn(", 1, Err("a person's sign-in window, not an agent")),
    door("person_wallet_runtime.rs", "DaemonPtySession::spawn(", 1, Err("a person's sign-in window, not an agent")),
    // Typing. Every text from a message goes through `LiveSession::write`.
    door("session_lookup.rs", ".try_write(", 1, Ok("retire_guard::session_blocked(")),
    door("v1_sandboxes.rs", ".try_write(", 1, Ok("retire_guard::refuse_write(")),
    door("terminal_routes.rs", "session.write(", 2, Err("LiveSession::write")),
    door("watchdog.rs", "session.write(", 1, Err("LiveSession::write")),
    door("sessions_grid_ws.rs", ".try_write(", 1, Err("a person's own keys in an open pane")),
    // A kessel-term session's grid socket: the viewer's input goes in
    // through kessel-term's handle (`handle_inbound`).
    door("kessel_ws.rs", ".handle_inbound(", 3, Err("a person's own keys in an open pane")),
    door("sidecar_worktree.rs", ".try_write(", 2, Err("the stop key, and its second press")),
    door("llm_accounts_runtime.rs", ".try_write(", 1, Err("a person's sign-in window")),
    door("person_wallet_runtime.rs", ".try_write(", 1, Err("a person's sign-in window")),
    // A message's three ways to an agent, each called by the deliver funnel
    // and by a held message's release, which both ask first.
    door("workspace_msg.rs", "attempt_delivery(", 4, Ok("match retired_target(&target)")),
    door("workspace_msg.rs", "attempt_sidecar_delivery(", 3, Ok("if let Some(why) = retired_target(&target)")),
    door("workspace_msg.rs", "attempt_session_delivery(", 4, Ok("if let Some(why) = retired_target(&target)")),
    door("workspace_msg.rs", "inject_framed_locked_as(", 3, Ok("held_for_retired(why)")),
    // An agent pane. The branch's half (`pane_branch`) runs under the
    // inject funnel's check; `as=message` asks itself; a kept text typed,
    // then queued again, went through the funnel first.
    door("workspace_msg/pane.rs", "pane_deliveries::queue(", 2, Ok("retired_stop(live)")),
    door("workspace_msg/pane.rs", "commands::queue_for(", 1, Ok("retired_stop(live)")),
    // `queue` is the branch's own (its callers ask); the bypass asks itself.
    door("pane_deliveries/mod.rs", "commands::queue_for(", 2, Ok("retire_guard::session_id_blocked(")),
    door("pane_deliveries/mod.rs", "deliver_bypassing(", 1, Ok("retire_guard::session_id_blocked(")),
    door("pane_deliveries/mod.rs", "hold_first_prompt(", 1, Err("its definition: spawns A and B ask before and after register")),
    // The raw CLI closed before a kept text was typed: queued again.
    door("pane_deliveries/worker.rs", "commands::queue_for(", 1, Ok("retire_guard::session_id_blocked(")),
    // Signals drained into a session (the bus, an adoption, a spawn).
    door("providers.rs", "deliver_bypassing(", 1, Ok("retire_guard::refuse_write(")),
    door("ptyd_adopt.rs", "deliver_bypassing(", 1, Ok("adopt_blocked(")),
    door("spawn.rs", "deliver_bypassing(", 1, Ok("retire_guard::recheck_after_register(")),
    door("spawn.rs", "hold_first_prompt(", 1, Ok("retire_guard::recheck_after_register(")),
    door("v2_spawn.rs", "deliver_bypassing(", 1, Ok("retire_guard::recheck_registered(")),
    door("v2_spawn.rs", "hold_first_prompt(", 1, Ok("retire_guard::recheck_registered(")),
];

/// A new way to start an agent or type into one fails here until it is in
/// [`DOORS`] with its check. Bite: add `live.try_write(b"x")` to any file,
/// or remove a guard.
#[test]
fn every_way_to_start_or_type_into_an_agent_is_listed_with_its_check() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut wrong: Vec<String> = Vec::new();
    for p in source_files() {
        let name = p.strip_prefix(&root).expect("under src").to_string_lossy().replace('\\', "/");
        if name.ends_with("_tests.rs") || name.ends_with("/tests.rs") || name.starts_with("test_") {
            continue;
        }
        let src = code(&std::fs::read_to_string(&p).expect("a source file"));
        for call in CALLS {
            let seen = src.matches(call).count();
            let listed = DOORS.iter().find(|d| d.file == name && d.call == *call);
            let want = listed.map(|d| d.times).unwrap_or(0);
            if seen != want {
                wrong.push(format!("{name}: `{call}` {seen} time(s), {want} listed"));
            }
            if let Some(Ok(guard)) = listed.map(|d| d.guard) {
                if !src.contains(guard) {
                    wrong.push(format!("{name}: `{call}` without its check `{guard}`"));
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "a way to start an agent or type into one isn't in DOORS as it is now. Ask crate::retire_guard there (a retired agent is never woken), then list it:\n{}",
        wrong.join("\n")
    );
    let files: Vec<String> = source_files().iter().map(|p| p.strip_prefix(&root).expect("under src").to_string_lossy().replace('\\', "/")).collect();
    for d in DOORS {
        assert!(files.iter().any(|f| f == d.file), "{} is listed but isn't there", d.file);
    }
}

// ── The doors that came later ────────────────────────────────────────

/// A job of a retired agent doesn't run, by hand or because someone turned
/// it on again: `agent_retired`, counted, and no run is recorded. Bite:
/// remove the check in `jobs::runner::start_inner`.
#[test]
fn a_job_of_a_retired_agent_does_not_run() {
    let _e = env();
    let (id, _) = workspace("jobber", "Jobber");
    let job = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::jobs::insert(
            &conn,
            k2_core::jobs::NewJob {
                workspace_id: id.clone(),
                name: "collect".into(),
                schedule: k2_core::jobs::Schedule::Every(900),
                argv: vec!["true".into()],
                cwd: String::new(),
                timeout_secs: 60,
                created_by: "owner".into(),
            },
            chrono::Utc::now(),
        )
        .expect("a job")
    };
    retire_as_owner("jobber", "ask ops", "");
    for trigger in ["manual", "schedule"] {
        let e = crate::jobs::start_run(&job, trigger, "owner").expect_err("refused");
        assert_eq!((e.code, e.status), (ar::REASON, 409), "{trigger}: {e:?}");
        assert!(e.hint.contains("ask ops"), "{trigger}: {e:?}");
    }
    let rows = refusal_rows(&id);
    assert!(rows.iter().any(|r| r.sender == "job:collect" && r.path == "job" && r.count == 2), "{rows:?}");
}

/// Heartbeats and reminders of a retired agent: adding one, turning one on
/// and firing one by hand are refused with the answer; turning one off
/// isn't. Bite: remove `refuse_retired` from `heartbeat_routes`.
#[test]
fn a_retired_agents_heartbeats_cannot_be_turned_on_again() {
    let _e = env();
    let (id, path) = workspace("beats", "Beats");
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO workspace_heartbeats (id, project_id, name, frequency, spec_json, wakeup_path, enabled, kind) VALUES ('hb-x', ?1, 'triage', 'daily', '{}', 'WAKEUP.md', 1, 'heartbeat')",
            [&id],
        )
        .expect("a heartbeat");
    }
    retire_as_owner("beats", "ask ops", "");
    let p = |pairs: &[(&str, &str)]| pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<std::collections::HashMap<_, _>>();
    for (route, params) in [
        ("/cli/heartbeat/add", p(&[("name", "new-one"), ("frequency", "daily")])),
        ("/cli/heartbeat/enable", p(&[("name", "triage"), ("enabled", "true")])),
        ("/cli/heartbeat/fire", p(&[("name", "triage")])),
        ("/cli/heartbeat/launch", p(&[("name", "triage")])),
        ("/cli/heartbeat/reminder/add", p(&[("text", "call"), ("in", "10m")])),
    ] {
        let e = crate::heartbeat_routes::dispatch_get(route, &path, &params).expect_err(route);
        assert!(e.starts_with(ar::REASON) && e.contains("ask ops"), "{route}: {e}");
    }
    // Another workspace's heartbeat, turned on by a person.
    let r = crate::heartbeat_other::handle(None, Some("beats"), "triage", true, &Caller::Owner, "test");
    assert!(r.status.starts_with("400") && r.body.contains(ar::REASON), "{} {}", r.status, r.body);
    let r = crate::heartbeat_other::handle(None, Some("beats"), "triage", false, &Caller::Owner, "test");
    assert!(r.status.starts_with("200"), "off is fine: {} {}", r.status, r.body);
    let on: i64 = k2_core::db::read(|c| c.query_row("SELECT COUNT(*) FROM workspace_heartbeats WHERE project_id = ?1 AND enabled = 1", [&id], |r| r.get(0)).expect("count"));
    assert_eq!(on, 0);
}

/// A hire onto a retired agent's folder doesn't bring it back by the side
/// door, whoever asks; a new folder hires as ever. Bite: remove
/// `refuse_retired` from `hire::converge`.
#[test]
fn a_hire_onto_a_retired_agent_is_refused() {
    use k2_core::hire::converge::{converge, ConvergeAuthority, ConvergeRequest};
    let _e = env();
    let (id, path) = workspace("rehire", "Rehire");
    retire_as_owner("rehire", "ask ops", "");
    let req: ConvergeRequest = serde_json::from_value(json!({ "path": path })).expect("a hire");
    let e = converge(&req, &k2_core::hire::HireCaller::Owner, &ConvergeAuthority::unrestricted()).expect_err("refused");
    assert_eq!((e.status, e.code), (409, ar::REASON), "{}", e.hint);
    assert!(e.hint.contains("ask ops") && e.hint.contains("agent unretire rehire"), "{}", e.hint);
    assert!(retired(&id));
    assert!(refusal_rows(&id).iter().any(|r| r.path == "hire" && r.count == 1), "{:?}", refusal_rows(&id));
}

/// A start that waited for a person to trust the folder, and the folder is
/// trusted after the agent was retired: nothing starts. Bite: remove
/// `spawn_refusal` from `spawn.rs`.
#[test]
fn a_start_that_waited_for_folder_trust_does_not_run_after_the_retire() {
    let _e = env();
    let rt = runtime();
    let _in = rt.enter();
    let (id, path) = workspace("trusty", "Trusty");
    let req = crate::spawn::SpawnWorkspaceSessionRequest {
        agent_name: "trusty".into(),
        project_id: Some(id.clone()),
        cwd: path,
        command: Some("sh".into()),
        args: Some(vec!["-c".into(), "sleep 30".into()]),
        cols: 80,
        rows: 24,
        ..Default::default()
    };
    // What `folder_trust::after_decision` runs for each held start.
    let held = req.clone();
    retire_as_owner("trusty", "", "");
    let started: Started = Default::default();
    {
        let started = started.clone();
        crate::retire_guard::test_hook::on(&id, move |s| *started.lock().unwrap() = Some(s.clone()));
    }
    let e = crate::spawn::spawn_agent_session_v2_blocking(held).expect_err("refused");
    assert!(e.starts_with(ar::REASON), "{e}");
    assert!(started.lock().unwrap().is_none(), "no program was started at all");
    assert!(crate::v2_session_map::lookup_by_agent_name(&id).is_none());
}

/// What brings a main agent back by itself: a restart of the terminal host,
/// the sweep at the next start, the app opening the agent's Chat. All of
/// them go through `ensure_canonical_session`, and a retired agent stays
/// where it is. Bite: remove `spawn_refusal` from `spawn.rs`.
#[test]
fn a_restarted_terminal_host_does_not_bring_a_retired_agent_back() {
    let _e = env();
    let rt = runtime();
    let _in = rt.enter();
    let (id, path) = workspace("hosted", "Hosted");
    let persona = k2_core::workspace::agent_identity::workspace_agent_md_path(&path);
    std::fs::create_dir_all(persona.parent().expect("a parent")).expect("mkdir");
    std::fs::write(&persona, "---\nname: hosted\n---\n# hosted\n").expect("persona");
    retire_as_owner("hosted", "ask ops", "");
    let started: Started = Default::default();
    {
        let started = started.clone();
        crate::retire_guard::test_hook::on(&id, move |s| *started.lock().unwrap() = Some(s.clone()));
    }
    let e = crate::canonical_session::ensure_canonical_session(&path).map(|_| ()).expect_err("refused");
    assert!(e.contains(ar::REASON) && e.contains("ask ops"), "{e}");
    assert!(started.lock().unwrap().is_none(), "no program was started");
    assert!(crate::v2_session_map::lookup_by_agent_name(&id).is_none());
}

/// A sidecar's address (`agent/handle`) and a session's id are the agent
/// too. Bite: check only the plain address in `retired_target`.
#[cfg(unix)]
#[test]
fn a_sidecar_address_and_a_session_id_are_the_agent_too() {
    let _e = env();
    let rt = runtime();
    let _in = rt.enter();
    let (id, path) = workspace("sided", "Sided");
    let s = cat_session(Some(PathBuf::from(&path)));
    crate::v2_session_map::register("tab-sided", s.clone());
    row(&id);
    let r = crate::workspace_msg::deliver_live(&s.session_id.to_string(), "hello", "sales", "", true, std::time::Duration::from_secs(1));
    assert_eq!(r.reason.as_deref(), Some(ar::REASON), "{r:?}");
    // The awareness bus's line, the `--as message` write and the raw write
    // under all of them: nothing is typed.
    let live = crate::session_lookup::LiveSession(s.clone());
    assert_eq!(crate::workspace_msg::type_signal(&live, "signal-probe"), Err(ar::REASON));
    assert_eq!(crate::workspace_msg::type_message(&live, "message-probe").reason.as_deref(), Some(ar::REASON));
    let e = live.write(b"raw-probe").expect_err("the floor under every writer");
    assert!(e.to_string().contains(ar::REASON), "{e}");
    std::thread::sleep(std::time::Duration::from_millis(300));
    let screen = s.visible_text_rows().join("\n");
    assert!(!screen.contains("probe"), "{screen}");
    crate::v2_session_map::unregister("tab-sided");
    s.kill();
}

/// The app's list of agents says who is retired, since when, the note and
/// who to ask instead; a working agent's row has no such key.
#[test]
fn the_agent_list_says_who_is_retired() {
    let _e = env();
    let (gone, _) = workspace("lister", "Lister");
    let (here, _) = workspace("stayer", "Stayer");
    retire_as_owner("lister", "moved on", "stayer");
    let rows = serde_json::to_value(k2_core::projects_ops::projects_list_with_workspaces_read().expect("the list")).expect("json");
    let of = |id: &str| rows.as_array().expect("rows").iter().find(|r| r["id"] == id).cloned().unwrap_or_else(|| panic!("no row {id}"));
    assert_eq!(of(&gone)["retired"]["note"], "moved on");
    assert_eq!(of(&gone)["retired"]["successor"], "stayer");
    assert!(of(&gone)["retired"]["at"].as_i64().is_some_and(|at| at > 0));
    assert!(of(&here).get("retired").is_none(), "{}", of(&here));
    assert_eq!(clear(Caller::Owner, "lister").0, 200);
    let rows = serde_json::to_value(k2_core::projects_ops::projects_list_with_workspaces_read().expect("the list")).expect("json");
    assert!(rows.as_array().expect("rows").iter().all(|r| r.get("retired").is_none()), "{rows}");
}

/// One queued item per kind is answered once, held messages among them
/// (their own test drives a real prompt: `held_messages_tests`).
#[test]
fn a_retire_with_nothing_held_says_so() {
    let _e = env();
    let (_, _) = workspace("quiet", "Quiet");
    let v = retire_as_owner("quiet", "", "");
    assert_eq!(ids_of(&v, "answer-queued")["items"], json!([]));
}

// ── While nobody can say ─────────────────────────────────────────────

/// The table of retirements can't be read (a new daemon's first look).
fn unreadable() {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute_batch(
        "ALTER TABLE agent_retirements RENAME TO agent_retirements_moved; \
         CREATE VIEW agent_retirements AS SELECT X'00ff' AS project_id, 0 AS retired_at, '' AS retired_by, '' AS door, '' AS note, '' AS successor;",
    )
    .expect("an unreadable table");
}

fn readable_again() {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute_batch("DROP VIEW agent_retirements; ALTER TABLE agent_retirements_moved RENAME TO agent_retirements;").expect("back");
}

/// While it can't be read, a wake is refused (a retired agent doesn't slip
/// through) and the answer is "try again", never "retired"; nothing is
/// ended for it: a session kept over a restart is adopted, not killed. Once
/// it can be read, the same agent works, with no restart. Bites: answer
/// Live on a failed read; let `retired_of` say retired on it (every kept
/// session of every agent is ended at that boot).
#[cfg(unix)]
#[test]
fn while_nobody_can_say_wakes_wait_and_nothing_is_ended() {
    let _e = env();
    let rt = runtime();
    let _in = rt.enter();
    let (id, path) = workspace("cold", "Cold");
    unreadable();
    let r = crate::workspace_msg::deliver_live("cold", "hello", "sales", "", true, std::time::Duration::from_secs(1));
    assert!(!r.success);
    assert_eq!(r.reason.as_deref(), Some(ar::REASON_UNREADABLE), "{r:?}");
    assert!(r.hint.as_deref().is_some_and(|h| h.contains("Try again")), "{r:?}");
    let spawn = |key: &str| {
        crate::v2_spawn::handle_v2_spawn(json!({ "agent_name": key, "cwd": path, "command": "sh", "args": ["-c", "sleep 30"] }).to_string().as_bytes())
    };
    let s = spawn("tab-cold-1");
    assert!(s.status.starts_with("503") && s.body.contains(ar::REASON_UNREADABLE), "{} {}", s.status, s.body);
    assert_eq!(crate::ptyd_adopt::retired_workspace_of(&json!({ "workspace_uuid": id, "cwd": path }), &id), None, "a kept session isn't ended for it");
    // …nor adopted while nobody can say (P1-2): it is left running and tried
    // again, 10 s first, at most 10 minutes apart; never ended for it.
    assert_eq!(crate::ptyd_adopt::adopt_blocked(&json!({ "workspace_uuid": id, "cwd": path }), &id), Some(crate::retire_guard::Blocked::Unreadable));
    let waits: Vec<u64> = (1..=9).map(|n| crate::ptyd_adopt::unreadable_retry_after(n).as_secs()).collect();
    assert_eq!(waits, [10, 20, 40, 80, 160, 320, 600, 600, 600]);
    // A message to the agent is "try again", never "retired" (P1-1): a
    // sender drops a message it reads as gone for good, and none is counted.
    let mut p = std::collections::HashMap::new();
    p.insert("workspace".to_string(), "cold".to_string());
    p.insert("text".to_string(), "hello".to_string());
    let r = crate::workspace_routes::dispatch("/cli/workspace/msg", &p).expect("the msg route");
    let v: Value = serde_json::from_str(&r.body).expect("json");
    assert_eq!(v["reason"], ar::REASON_UNREADABLE, "{v}");
    readable_again();
    assert!(ar::refusals(&k2_core::db::shared().lock(), &id).is_empty(), "nothing counted as a refusal");
    // Readable again, the next try decides: adopted (nothing blocks it)…
    assert_eq!(crate::ptyd_adopt::adopt_blocked(&json!({ "workspace_uuid": id, "cwd": path }), &id), None, "a live agent's session is adopted");
    // …or ended, when it turns out retired.
    let (gone, gone_path) = workspace("cold-gone", "Cold Gone");
    retire_as_owner("cold-gone", "", "");
    assert_eq!(crate::ptyd_adopt::adopt_blocked(&json!({ "workspace_uuid": gone, "cwd": gone_path }), &gone), Some(crate::retire_guard::Blocked::Retired(gone.clone())), "a retired one is ended");
    let s = spawn("tab-cold-2");
    assert!(s.status.starts_with("200"), "{} {}", s.status, s.body);
    if let Some(live) = crate::v2_session_map::unregister("tab-cold-2") {
        live.kill();
    }
}
