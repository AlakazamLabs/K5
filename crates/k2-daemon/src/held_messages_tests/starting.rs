//! An agent that was started with its first message on its command line (a
//! wake): what else comes for it waits until that turn has begun.

use super::*;
use crate::prompt_gate::{self, STARTS_WITHIN};
use k2_core::activity::Evidence;
use k2_core::db::schema::AgentHeartbeat;

/// The rig as an agent just woken: its box is on the screen, as Claude's is
/// while it still reads an old conversation.
fn woken(kind: &str) -> (Rig, std::path::PathBuf) {
    let (rig, dir) = workspace_rig(kind);
    prompt_gate::starts_with_message(&rig.live.session_id());
    (rig, dir)
}

fn turn_begins(rig: &Rig) {
    crate::activity_store::apply(&rig.id(), Evidence::LegacyHook("start"));
}

#[test]
fn what_comes_after_the_wake_waits_for_its_first_turn_and_goes_in_order() {
    let _db = k2_core::db::scoped_for_test();
    let (rig, _dir) = woken("claude");
    let sent = [send_recorded(&rig, "one"), send_recorded(&rig, "two"), send_recorded(&rig, "three")];
    for (answer, id) in &sent {
        assert_held(answer);
        assert_eq!(answer[REASON], msg_hold::HELD_WHILE_STARTING, "{answer}");
        assert!(!row(id).delivered && row(id).finished_at_ms.is_none(), "not delivered: {:?}", row(id));
    }
    assert_untouched(&rig, "its first turn hasn't begun");
    turn_begins(&rig);
    let want: Vec<String> = sent.iter().zip(["one", "two", "three"]).map(|((_, id), t)| format!("[from sales · {id}] {t}")).collect();
    assert_eq!(rig.wait_received(3), want);
    // Now it is as any agent at work.
    let since = Instant::now();
    assert!(send(&rig, "four").get("state").is_none());
    assert!(since.elapsed() < Duration::from_secs(3), "an agent at work waits for nothing: {:?}", since.elapsed());
}

/// The time ends nothing where the sign must still come: the row says that the
/// agent is slow, the message goes on waiting.
#[test]
fn an_agent_that_never_starts_is_never_typed_into() {
    let _db = k2_core::db::scoped_for_test();
    let (mut rig, _dir) = woken("claude");
    rig.scene("other");
    let (answer, id) = send_recorded(&rig, "hello");
    assert_held(&answer);
    prompt_gate::quiet_longer(&rig.live, STARTS_WITHIN * 10);
    wait_for("the row to say so", || row(&id).reason.as_deref() == Some(msg_hold::HELD_NOT_STARTED));
    assert_untouched(&rig, "nothing shows that it has started");
    assert!(!row(&id).delivered && row(&id).state.as_deref() == Some("held_at_prompt"), "{:?}", row(&id));
    let (late, next) = send_recorded(&rig, "and this");
    assert!(late["state"] == "held_at_prompt" && late[REASON] == msg_hold::HELD_NOT_STARTED, "said at once: {late}");
    wait_for("its row to say so", || row(&next).reason.as_deref() == Some(msg_hold::HELD_NOT_STARTED));
    // Its hook never comes, but its box does.
    rig.scene("idle");
    assert_eq!(rig.wait_received(2).len(), 2);
}

/// The switch is about open questions.
#[test]
fn it_waits_also_where_the_hold_at_questions_is_off() {
    let (rig, dir) = woken("claude");
    set_hold(&dir, false);
    assert_held(&send(&rig, "one"));
    assert_held(&send(&rig, "two"));
    assert_untouched(&rig, "its first turn hasn't begun");
    turn_begins(&rig);
    assert_eq!(rig.wait_received(2), ["[from sales] one", "[from sales] two"]);
}

/// A daemon that was away doesn't take it for ready.
#[test]
fn a_restart_while_it_starts_keeps_them_waiting_in_order() {
    let _db = k2_core::db::scoped_for_test();
    let (rig, _dir) = woken("claude");
    let (_, a) = send_recorded(&rig, "first");
    let (_, b) = send_recorded(&rig, "second");
    testing::stop(&rig.id());
    prompt_gate::forget_start(&rig.live.session_id());
    assert_eq!(restart(&rig), 2);
    // Longer than an agent taken for ready is looked at before it is typed into.
    std::thread::sleep(crate::held_messages::CLEAR_FOR * 4);
    assert_untouched(&rig, "still starting after the restart");
    turn_begins(&rig);
    assert_eq!(rig.wait_received(2), vec![format!("[from sales · {a}] first"), format!("[from sales · {b}] second")]);
}

/// A CLI that never says when a turn begins waits as long as one takes to
/// start, and no longer.
#[test]
fn a_program_that_gives_no_sign_waits_a_short_while() {
    let _db = k2_core::db::scoped_for_test();
    let rig = Rig::start_as("pi", "claude");
    prompt_gate::starts_with_message(&rig.live.session_id());
    assert_held(&send(&rig, "hello"));
    assert_untouched(&rig, "it has only been started");
    prompt_gate::quiet_longer(&rig.live, STARTS_WITHIN);
    assert_eq!(rig.wait_received(1), ["[from sales] hello"]);
}

/// The sign of the first turn never comes, whatever the CLI: what waits goes in
/// soon after the time a CLI has to start, and not before. Over the list of
/// CLIs itself, and each has to be in the table of signs.
#[test]
fn a_sign_that_never_comes_keeps_no_message_whatever_the_cli() {
    const SOON: Duration = Duration::from_secs(6);
    let providers = k2_core::workspace::provider_resume::known_providers();
    let mut listed = prompt_gate::listed_for_signs();
    let mut known: Vec<&str> = providers.iter().map(|p| p.provider).collect();
    (listed.sort_unstable(), known.sort_unstable());
    assert_eq!(listed, known, "a listed CLI has no word on its sign");
    let _db = k2_core::db::scoped_for_test();
    for p in providers {
        let screens = match p.provider {
            "codex" | "gemini" | "agy" => p.provider,
            "cursor" => "cursor-agent",
            _ => "claude",
        };
        let rig = Rig::start_as(p.command, screens);
        prompt_gate::starts_with_message(&rig.live.session_id());
        let answer = send(&rig, "hello");
        assert_held(&answer);
        assert_eq!(answer[REASON], msg_hold::HELD_WHILE_STARTING, "{}: {answer}", p.provider);
        assert_untouched(&rig, p.provider);
        prompt_gate::quiet_longer(&rig.live, STARTS_WITHIN);
        let since = Instant::now();
        while rig.received().is_empty() {
            assert!(since.elapsed() < SOON, "{}: its message still waits; the screen:\n{}", p.provider, rig.screen());
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(rig.wait_received(1), ["[from sales] hello"], "{}", p.provider);
    }
}

// ── A schedule's wake ─────────────────────────────────────────────────

/// A schedule of `dir`'s workspace with its lease taken, and its wake sent to
/// the rig: it waits. Its workspace's id.
fn waiting_wake(rig: &Rig, dir: &std::path::Path, name: &str) -> String {
    let (ws, hb) = claimed(dir, name);
    let tag = crate::heartbeat_launch::heartbeat_tag(&ws, &hb);
    assert_eq!(workspace_msg::deliver_heartbeat_wake(&rig.live, "Check the queue.", None, &tag), Ok(workspace_msg::Reached::Waits));
    let said = crate::heartbeat_launch::record_held(&ws, "agent", &hb, held_messages::STATE, "");
    assert_eq!(said["decision"], "held", "{said}");
    ws
}

/// A new schedule of `dir`'s workspace with its lease taken: its workspace's id,
/// and its row.
fn claimed(dir: &std::path::Path, name: &str) -> (String, AgentHeartbeat) {
    let path = dir.to_string_lossy().into_owned();
    let db = k2_core::db::shared();
    let conn = db.lock();
    let id: String = conn.query_row("SELECT id FROM projects WHERE path = ?1", [&path], |r| r.get(0)).expect("workspace");
    AgentHeartbeat::insert(&conn, &uuid::Uuid::new_v4().to_string(), &id, name, "hourly", "{}", "WAKEUP.md", true).expect("schedule");
    assert!(AgentHeartbeat::try_acquire_heartbeat(&conn, &id, name).expect("claim"));
    let hb = AgentHeartbeat::get_by_name(&conn, &id, name).expect("read").expect("row");
    (id, hb)
}

fn schedule(ws: &str, name: &str) -> (AgentHeartbeat, Vec<String>, bool) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let hb = AgentHeartbeat::get_by_name(&conn, ws, name).expect("read").expect("row");
    let mut q = conn.prepare("SELECT decision FROM heartbeat_fires WHERE project_id = ?1 ORDER BY id").expect("runs");
    let runs = q.query_map([ws], |r| r.get(0)).expect("runs").map(|r| r.expect("run")).collect();
    let held = AgentHeartbeat::occurrence_held(&conn, ws, name, hb.in_flight_started_at.as_deref());
    (hb, runs, held)
}

#[test]
fn a_schedules_wake_is_fired_once_it_is_typed_in() {
    let _db = k2_core::db::scoped_for_test();
    let (rig, dir) = woken("claude");
    let ws = waiting_wake(&rig, &dir, "queue");
    let (hb, runs, held) = schedule(&ws, "queue");
    assert_eq!((hb.last_fired, runs, held), (None, vec!["held".to_string()], true), "it waits: not fired, and its slot stays taken");
    assert_eq!(restart(&rig), 1, "over a restart too");
    assert!(schedule(&ws, "queue").2);
    turn_begins(&rig);
    assert_eq!(rig.wait_received(1), ["Check the queue."]);
    wait_for("fired", || schedule(&ws, "queue").1 == ["held", "fired"]);
    let (hb, _, held) = schedule(&ws, "queue");
    assert!(hb.last_fired.is_some() && hb.in_flight_started_at.is_none() && !held, "{hb:?}");
}

/// The agent never starts: after 24 hours the text is in its inbox, the slot
/// counts as missed, and the schedule goes on. It never fires a second time.
#[test]
fn a_schedules_wake_that_never_goes_in_is_missed_and_the_schedule_goes_on() {
    let _db = k2_core::db::scoped_for_test();
    let (rig, dir) = woken("claude");
    let ws = waiting_wake(&rig, &dir, "queue");
    testing::age(&rig.id(), msg_hold::HELD_MAX_AGE_MS + 60_000);
    wait_for("the slot to end", || schedule(&ws, "queue").1 == ["held", "skipped_missed"]);
    let (hb, _, held) = schedule(&ws, "queue");
    assert!(hb.last_fired.is_some() && hb.in_flight_started_at.is_none() && !held && hb.enabled, "past this slot, free for the next: {hb:?}");
    assert_eq!(hb.consecutive_failures, 0, "no failure is counted");
    assert_eq!(k2_core::inbox::search(&dir, "Check the queue.").len(), 1, "its text is in the inbox, once");
    turn_begins(&rig);
    std::thread::sleep(Duration::from_millis(2_500));
    assert_eq!(rig.received(), Vec::<String>::new(), "never typed as well");
}

/// How many leases the scheduler's sweep takes back now, whatever their age.
fn swept() -> usize {
    let db = k2_core::db::shared();
    let conn = db.lock();
    AgentHeartbeat::sweep_stale_leases(&conn, 0).expect("sweep")
}

/// Two waiting wakes of `ws` go in: each once, each fired, no lease left that
/// would let one fire again. `go`: what lets the agent take them.
fn both_arrive_and_end(rig: &mut Rig, ws: &str, names: [&str; 2], texts: &[&str], go: fn(&mut Rig)) {
    assert_eq!(testing::count(&rig.id()), 2, "each has its own place in the hold");
    assert_eq!(swept(), 0, "both slots are held");
    for name in names {
        assert!(schedule(ws, name).2, "{name}: its occurrence waits");
    }
    assert_eq!(restart(rig), 2, "both over a restart");
    assert_untouched(rig, "nothing lets them in yet");
    go(rig);
    assert_eq!(rig.wait_received(2), texts);
    wait_for("both fired", || schedule(ws, names[0]).1.iter().filter(|d| *d == "fired").count() == 2);
    for name in names {
        let (hb, runs, held) = schedule(ws, name);
        assert!(hb.last_fired.is_some() && hb.in_flight_started_at.is_none() && !held, "{name}: {hb:?}");
        assert_eq!(runs, ["held", "held", "fired", "fired"], "{name}");
    }
    assert_eq!(swept(), 0, "no lease is left to take back");
    std::thread::sleep(Duration::from_millis(1_500));
    assert_eq!(rig.received().len(), 2, "nothing goes in again");
}

/// Two schedules with the same words (the usual WAKEUP.md) for one agent, that
/// is starting, or that has a question open: neither is the other's copy.
#[test]
fn two_schedules_with_the_same_text_both_go_in() {
    let _db = k2_core::db::scoped_for_test();
    for asks in [false, true] {
        let (mut rig, dir) = if asks { workspace_rig("claude") } else { woken("claude") };
        if asks {
            rig.scene("rm");
        }
        let ws = waiting_wake(&rig, &dir, "morning");
        assert_eq!(waiting_wake(&rig, &dir, "evening"), ws);
        let go: fn(&mut Rig) = if asks { |rig| rig.scene("idle") } else { |rig| turn_begins(rig) };
        both_arrive_and_end(&mut rig, &ws, ["morning", "evening"], &["Check the queue.", "Check the queue."], go);
    }
}

/// The same for two reminders, on the way they take: the workspace's own chat.
#[test]
fn two_reminders_with_the_same_text_both_go_in() {
    let _db = k2_core::db::scoped_for_test();
    let (mut rig, dir) = woken("claude");
    let mut ws = String::new();
    for name in ["one", "two"] {
        let (id, hb) = claimed(&dir, name);
        let tag = crate::heartbeat_launch::heartbeat_tag(&id, &hb);
        let sent = held_messages::once("Call back.", || workspace_msg::deliver_live_tagged(&rig.id(), "Call back.", workspace_msg::Sender::Named("reminder"), "", true, DEFAULT_WAKE_TIMEOUT, "reminder", tag));
        assert!(sent.success && sent.held(), "{sent:?}");
        assert_eq!(crate::heartbeat_launch::record_held(&id, "agent", &hb, held_messages::STATE, "")["decision"], "held");
        ws = id;
    }
    both_arrive_and_end(&mut rig, &ws, ["one", "two"], &["[from reminder] Call back.", "[from reminder] Call back."], |rig| turn_begins(rig));
}

/// The same schedule again while its wake waits is stopped at its lease, also
/// where a schedule may run beside itself.
#[test]
fn a_schedule_never_waits_twice_whatever_its_policy() {
    use k2_core::db::schema::{LeaseCheck, LeaseOutcome};
    let _db = k2_core::db::scoped_for_test();
    for policy in ["forbid", "allow", "replace"] {
        let (rig, dir) = woken("claude");
        let ws = waiting_wake(&rig, &dir, "queue");
        let db = k2_core::db::shared();
        db.lock().execute("UPDATE workspace_heartbeats SET concurrency_policy = ?1 WHERE project_id = ?2", rusqlite::params![policy, ws]).expect("policy");
        for check in [LeaseCheck::Manual, LeaseCheck::Scheduled(None), LeaseCheck::App] {
            let (said, lease) = AgentHeartbeat::try_acquire_heartbeat_lease(&db.lock(), &ws, "queue", check).expect("claim");
            assert!(said == LeaseOutcome::Held && lease.is_none(), "{policy}: {said:?}");
        }
        assert_eq!(testing::count(&rig.id()), 1, "{policy}");
    }
}
