//! Asking on, with a helper, a systemd and a clock of the test's own.

use super::*;
use std::cell::{Cell, RefCell};

const NOT_YET: &str = "root helper refused `agents check`: caller_not_daemon — this daemon is not the process named";

struct Box_ {
    /// The helper's answers in turn, the last one for good.
    answers: Vec<Result<(), String>>,
    /// systemd names this daemon from this many seconds on.
    main_from: u64,
    placed_before: bool,
    db_from: u64,
    /// Stop the test's loop here.
    until: u64,
    asked: Cell<usize>,
    now: Cell<u64>,
    did: RefCell<Vec<String>>,
    /// What this box's `settle` starts, given the answer the helper gave last.
    settles: Option<fn(bool) -> String>,
}

impl Box_ {
    fn new(answers: Vec<Result<(), String>>) -> Self {
        Box_ { answers, main_from: u64::MAX, placed_before: false, db_from: 0, until: 100_000, asked: Cell::new(0), now: Cell::new(0), did: RefCell::default(), settles: None }
    }
    fn did(&self) -> Vec<String> {
        self.did.borrow().clone()
    }
}

struct Stopped;

impl Ops for Box_ {
    fn ask(&self) -> Result<(), String> {
        let i = self.asked.get();
        self.asked.set(i + 1);
        self.answers[i.min(self.answers.len() - 1)].clone()
    }
    fn is_main(&self) -> bool {
        self.now.get() >= self.main_from
    }
    fn database_open(&self) -> bool {
        self.now.get() >= self.db_from
    }
    fn placed_before(&self) -> bool {
        self.placed_before
    }
    fn settle(&self) {
        let answered = self.answers[(self.asked.get() - 1).min(self.answers.len() - 1)].is_ok();
        let what = self.settles.map(|f| format!(": {}", f(answered))).unwrap_or_default();
        self.did.borrow_mut().push(format!("settle at {}{what}", self.now.get()));
    }
    fn open(&self) {
        self.did.borrow_mut().push("open".into());
    }
    fn say(&self, line: &str) {
        self.did.borrow_mut().push(format!("say at {}: {line}", self.now.get()));
    }
    fn wait(&self, d: Duration) {
        self.now.set(self.now.get() + d.as_secs());
        if self.now.get() > self.until {
            std::panic::panic_any(Stopped);
        }
    }
    fn since(&self) -> Duration {
        Duration::from_secs(self.now.get())
    }
}

fn no() -> Result<(), String> {
    Err(NOT_YET.into())
}

#[test]
fn a_no_that_turns_into_a_yes_settles_first_and_opens_then() {
    let b = Box_::new(vec![no(), no(), Ok(())]);
    assert_eq!(ask_on(&b), End::Yes);
    assert_eq!(b.did(), ["settle at 15", "open"]);
    // Another refusal is an answer, too: the registration acts on it.
    let b = Box_::new(vec![no(), Err("the unit isn't delegated".into())]);
    assert_eq!(ask_on(&b), End::Yes);
    assert_eq!(b.did(), ["settle at 10", "open"]);
}

#[test]
fn nothing_is_settled_before_the_database_is_open() {
    let mut b = Box_::new(vec![Ok(())]);
    b.db_from = 300;
    ask_on(&b);
    assert_eq!(b.did(), ["settle at 300", "open"]);
}

/// systemd names this daemon and the helper still says no: a server whose
/// helper is set up for another unit isn't shut for ten minutes.
#[test]
fn a_real_no_is_acted_on_at_once() {
    let mut b = Box_::new(vec![no()]);
    b.main_from = 0;
    assert_eq!(ask_on(&b), End::RealNo);
    assert_eq!(b.did(), ["settle at 5", "open"]);
    // The yes that comes between the two questions isn't taken for a no.
    let mut b = Box_::new(vec![no(), Ok(())]);
    b.main_from = 0;
    assert_eq!(ask_on(&b), End::Yes);
}

#[test]
fn after_the_limit_it_opens_only_where_nothing_was_ever_placed() {
    let b = Box_::new(vec![no()]);
    assert_eq!(ask_on(&b), End::AsWithoutAnswer);
    assert_eq!(b.did(), ["settle at 630", "open"]);

    let mut b = Box_::new(vec![no()]);
    (b.placed_before, b.until) = (true, 5_000);
    let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| ask_on(&b)));
    assert!(stopped.is_err_and(|e| e.is::<Stopped>()), "it never opens by itself");
    let did = b.did();
    assert_eq!(did.len(), 1, "said once, nothing opened: {did:?}");
    assert!(did[0].starts_with("say at 630: ") && did[0].contains("Restart"), "{did:?}");
    // It asks on, seldom, and a late yes still counts.
    let mut answers = vec![no(); 140];
    answers.push(Ok(()));
    let mut b = Box_::new(answers);
    b.placed_before = true;
    assert_eq!(ask_on(&b), End::Yes);
    assert_eq!(b.did().last().map(String::as_str), Some("open"));
}

/// A server that records what the walls would refuse, its helper answering
/// this daemon or not yet.
struct Recording(bool);

impl crate::agent_walls_record::Host for Recording {
    fn facts(&self) -> crate::agent_walls_record::Facts {
        let badge_status = if self.0 { Ok(serde_json::json!({ "available": true, "ownerRecordOff": false })) } else { Err(NOT_YET.into()) };
        crate::agent_walls_record::Facts { linux: true, switch: true, owner: k2_core::agent_scope::OwnerChoice::NotSet, helper: Ok(()), badge_status }
    }
    fn agents(&self, _: &[&str]) -> Result<serde_json::Value, String> {
        assert!(self.0, "asked although it doesn't answer");
        Ok(serde_json::json!({ "recordReady": true }))
    }
}

/// Record mode waits for the helper, and records once it answers; where it
/// never does, agents start all the same after the limit, not recorded, also
/// where the helper placed some in the leaf before: it refuses nothing.
#[test]
fn a_server_that_records_waits_for_the_answer_and_never_stays_shut() {
    use crate::agent_walls_record::{may_record, start_with, Host};
    let early = Recording(false).facts();
    assert!(may_record(&early), "known without the helper's answer, or it wouldn't wait");
    assert!(start_with(&Recording(false)).is_err(), "asked too early, it wouldn't record until the next start");
    assert!(!may_record(&crate::agent_walls_record::Facts { switch: false, ..early.clone() }));

    let records = |answers: Vec<Result<(), String>>| {
        let mut b = Box_::new(answers);
        b.placed_before = stays_shut(false, may_record(&early), &|| true);
        b.until = 5_000;
        b.settles = Some(|answered| if start_with(&Recording(answered)).is_ok() { "records".into() } else { "off".into() });
        b
    };
    let b = records(vec![no(), no(), Ok(())]);
    assert_eq!((ask_on(&b), b.did()), (End::Yes, vec!["settle at 15: records".to_string(), "open".into()]));
    let b = records(vec![no()]);
    assert_eq!((ask_on(&b), b.did()), (End::AsWithoutAnswer, vec!["settle at 630: off".to_string(), "open".into()]));

    // The others as before.
    assert!(stays_shut(true, false, &|| false), "scopes on");
    assert!(stays_shut(false, false, &|| true), "agents placed in the leaf");
    assert!(!stays_shut(false, false, &|| false), "nothing ever placed");
    let me = include_str!("agent_isolation_not_yet.rs");
    assert!(me.contains("scopes_on() || crate::agent_walls_record::may_record_here() || agent_cgroup::availability().is_ok()"), "it waits there too");
}

/// It is only entered where a yes can still come and matters.
#[test]
fn it_holds_only_a_units_daemon_that_is_not_the_main_one_and_whose_helper_places() {
    let yes = || true;
    let no = || false;
    assert!(holds(true, &no, &yes));
    assert!(!holds(false, &no, &yes), "no systemd unit runs it: it would wait for good");
    assert!(!holds(true, &yes, &yes), "it is the main one: a real no");
    assert!(!holds(true, &no, &no), "nothing would be placed anyway");
}

/// The steps that belong to a settled placement don't run before it: the
/// sweep of terminal scopes needs the helper to empty them, and its retries
/// would run out while nobody can answer. They run once, before the door
/// opens.
#[test]
fn the_steps_after_the_placement_wait_for_it() {
    let main = include_str!("daemon_main.rs");
    let sweep = "crate::agent_isolation::sweep_terminal_scopes_at_boot();";
    assert_eq!(main.matches(sweep).count(), 1);
    assert!(main.contains(&format!("if k2_core::agent_cgroup::not_yet().is_none() {{\n        {sweep}\n    }}")), "the start's sweep only when settled");
    let me = include_str!("agent_isolation_not_yet.rs");
    let at = |n: &str| me.find(n).unwrap_or_else(|| panic!("no {n}"));
    let order = [
        at("crate::agent_isolation::register_root_placement();\n        crate::agent_isolation::adopt_after_db();"),
        at("        crate::agent_isolation::sweep_terminal_scopes_at_boot();"),
        at("        crate::agent_isolation_kernel::boot();"),
        at("        crate::agent_isolation_nft::apply_now("),
    ];
    assert!(order.windows(2).all(|w| w[0] < w[1]), "{order:?}");
}

/// A refused job run leaves no socket behind: it is refused before one is
/// made.
#[test]
fn a_job_is_refused_before_it_gets_a_socket() {
    let iso = include_str!("agent_isolation.rs");
    let job = &iso[iso.find("pub fn for_job(").expect("for_job")..];
    let (refused, bound) = (job.find("not_yet().is_some()").expect("the door"), job.find("UnixListener::bind(").expect("its socket"));
    assert!(refused < bound);
}

/// While it isn't settled, a terminal, a job and a service are refused with
/// the one line, also for an agent without a fence and where this server
/// gives sessions no identity at all. Then they go on as before.
#[test]
fn every_start_is_refused_with_one_line_while_placement_is_pending() {
    let _one = crate::test_support::TempHome::new();
    let start = || {
        let iso = agent_cgroup::intent("ws-not-yet", true, false, None)?;
        Some(agent_cgroup::wrap(&iso, "/bin/true".into(), Vec::new(), &Default::default()))
    };
    let before = start().is_some();
    agent_cgroup::set_not_yet(Some(agent_cgroup::NotYet { since: 1, why: "test".into(), unit: "k2-daemon.service".into() }));
    let line = start().expect("held starts return an intent that refuses cleanly").expect_err("refused");
    let status = agent_cgroup::status_json();
    agent_cgroup::set_not_yet(None);
    assert!(line.contains("isn't ready to start agents yet") && line.contains("sudo systemctl restart k2-daemon.service"), "{line}");
    assert_eq!((status["identity"].as_str(), status["waiting"].as_str()), (Some("waiting"), Some(line.as_str())));
    assert_eq!(start().is_some(), before, "open again");
}

/// Every place that starts something for an agent goes through that door,
/// and shows its words.
#[test]
fn terminals_jobs_and_services_go_through_the_one_door() {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let read = |f: &str| std::fs::read_to_string(src.join(f)).unwrap_or_else(|e| panic!("{f}: {e}"));
    let iso = read("src/agent_isolation.rs");
    let own = &iso[..iso.find("#[cfg(test)]\nmod tests").expect("the tests")];
    assert_eq!(own.matches("agent_cgroup::intent(").count(), 3, "a session, a job run, a service");
    for (what, f, wrap) in [
        ("a job run", "src/jobs/runner.rs", "agent_cgroup::wrap("),
        ("a service", "src/publish_runtime.rs", "agent_cgroup::wrap("),
        ("a session", "../k2-core/src/terminal/daemon_pty.rs", "agent_cgroup::wrap_with("),
    ] {
        assert!(read(f).contains(wrap), "{what} is wrapped in {f}");
    }
    let hold = read("src/agent_isolation_not_yet.rs");
    assert!(hold.contains("ops.settle();\n        ops.open();"), "settled first");
}
