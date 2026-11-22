//! The link against the fake daemon: hello's answers, an outage and its
//! recovery, received-once commands, acks, refused batches and overflow.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use k5_agent_link::{AckResult, Command, PaneRunId};
use k5_agent_proto::{Event, TurnStarted};
use serde_json::json;

use super::fake::{hello_ok, link_error, FakeDaemon};
use super::hello::{hello, HelloFailed, Retry};
use super::*;

const SECRET: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn client(f: &FakeDaemon) -> LinkClient {
    LinkClient::new(f.path.clone(), SECRET.into(), PaneRunId::new("run-1").unwrap())
}

fn quick() -> Retry {
    Retry { first: Duration::from_millis(10), cap: Duration::from_millis(40), give_up_after: Some(Duration::from_secs(5)) }
}

fn ev(n: u32) -> Event {
    Event::TurnStarted(TurnStarted { turn_id: format!("t{n}"), delivery_id: None })
}

fn start_link(f: &FakeDaemon) -> (Arc<Link>, Arc<Mutex<Vec<Note>>>) {
    let c = client(f);
    let h = hello(&c, Some("claim"), || None, quick(), || false).expect("hello");
    let notes = Arc::new(Mutex::new(Vec::new()));
    let n2 = Arc::clone(&notes);
    let link = Link::new(c, &h, Box::new(move |n| n2.lock().unwrap().push(n)), Box::new(|_| {}));
    link.start();
    (link, notes)
}

#[test]
fn hello_retries_not_ready_and_a_503_and_carries_on() {
    let f = FakeDaemon::start("notready");
    f.with(|s| {
        s.hello_script.push_back((503, link_error("not_ready", "wait")));
        s.hello_script.push_back((503, link_error("not_ready", "store busy")));
    });
    let r = hello(&client(&f), Some("claim"), || None, quick(), || false).expect("hello after two 503s");
    assert_eq!(r.next_command_seq, 1);
    f.with(|s| {
        assert_eq!(s.hellos.len(), 3);
        assert!(s.hellos.iter().all(|h| h["claim"] == "claim" && h["link_secret"] == SECRET));
    });
}

#[test]
fn hello_ends_on_500_403_and_409_with_the_reason() {
    for (status, body, want) in [
        (500, json!({"error": "the stored launch does not parse; this pane cannot start"}).to_string(), HelloFailed::Fault("the stored launch does not parse; this pane cannot start".into())),
        (403, link_error("claim_spent", "the start-up claim is missing, wrong or already used"), HelloFailed::Refused("the start-up claim is missing, wrong or already used".into())),
        (403, link_error("peer_refused", "not the session's PTY child"), HelloFailed::Refused("not the session's PTY child".into())),
        (409, link_error("stale_pane", "newer"), HelloFailed::Stale),
    ] {
        let f = FakeDaemon::start(&format!("final{status}"));
        f.with(|s| s.hello_script.push_back((status, body)));
        let got = hello(&client(&f), Some("c"), || None, quick(), || false).unwrap_err();
        assert_eq!(got, want);
        f.with(|s| assert_eq!(s.hellos.len(), 1, "a final answer is not retried"));
    }
}

#[test]
fn hello_gives_up_on_an_unreachable_daemon_after_its_bound() {
    let gone = std::env::temp_dir().join(format!("k5a-none-{}.sock", std::process::id()));
    let c = LinkClient::new(gone, SECRET.into(), PaneRunId::new("r").unwrap());
    let retry = Retry { first: Duration::from_millis(10), cap: Duration::from_millis(50), give_up_after: Some(Duration::from_millis(400)) };
    let t = std::time::Instant::now();
    let e = hello(&c, Some("c"), || None, retry, || false).unwrap_err();
    assert!(matches!(e, HelloFailed::Unreachable(_)), "{e:?}");
    assert!(t.elapsed() < Duration::from_secs(2));
    assert_eq!(Retry::STARTUP.give_up_after, Some(Duration::from_secs(300)));
    assert_eq!(Retry::STARTUP.cap, Duration::from_secs(30));
    assert_eq!(Retry::RECOVER.give_up_after, None);
}

/// The daemon goes away mid-turn and comes back: every event is stored
/// once, in order, and every request used the one secret (no claim after
/// the first hello).
#[test]
fn a_daemon_outage_loses_and_repeats_nothing() {
    let f = FakeDaemon::start("outage");
    let (link, notes) = start_link(&f);
    for i in 0..10 {
        link.push(ev(i));
    }
    f.wait_for(Duration::from_secs(5), "the first ten events", |s| s.last_stored_seq == 10);
    f.with(|s| s.down = true);
    for i in 10..30 {
        link.push(ev(i));
    }
    std::thread::sleep(Duration::from_millis(300));
    f.with(|s| s.down = false);
    f.wait_for(Duration::from_secs(10), "all thirty events", |s| s.last_stored_seq == 30);
    assert!(link.flush(Duration::from_secs(5)));
    f.with(|s| {
        let seqs: Vec<u64> = s.stored.iter().map(|(q, _)| *q).collect();
        assert_eq!(seqs, (1..=30).collect::<Vec<_>>(), "each once, in order");
        assert!(s.hellos.len() >= 2, "a hello after the outage");
        assert!(s.hellos.iter().all(|h| h["link_secret"] == SECRET), "the same secret every time");
        assert!(s.hellos[1..].iter().all(|h| h.get("claim").is_none()), "no claim after the first hello");
        assert!(s.secrets.iter().all(|x| x == SECRET));
    });
    assert!(notes.lock().unwrap().iter().any(|n| matches!(n, Note::Rehello { restart_requested: false })));
    link.shutdown();
}

fn deliver(seq: u64) -> serde_json::Value {
    json!({"seq": seq, "at_ms": 1, "body": {"kind": "deliver", "delivery_id": format!("d{seq}"), "text": "hi", "source": "msg"}})
}

/// A command number already received is not handed on again, and a later
/// hello's lower cursor never replaces the pane's own.
#[test]
fn seen_command_numbers_are_dropped_and_the_cursor_is_the_panes() {
    let f = FakeDaemon::start("seen");
    f.with(|s| {
        s.serve.push_back(vec![deliver(1)]);
        s.serve.push_back(vec![deliver(1), deliver(2)]);
    });
    let (link, notes) = start_link(&f);
    let wait_notes = |n: usize| {
        let t = std::time::Instant::now();
        while notes.lock().unwrap().iter().filter(|x| matches!(x, Note::Command(_))).count() < n {
            assert!(t.elapsed() < Duration::from_secs(5), "commands never arrived");
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    wait_notes(2);
    std::thread::sleep(Duration::from_millis(200));
    let seqs: Vec<u64> = notes
        .lock()
        .unwrap()
        .iter()
        .filter_map(|n| match n {
            Note::Command(Ok(c)) => Some(c.seq),
            _ => None,
        })
        .collect();
    assert_eq!(seqs, vec![1, 2], "1 was served twice and handed on once");
    assert_eq!(link.next_command_seq(), 3);
    // The daemon restarts and says the next command is 1: ignored.
    f.with(|s| {
        s.down = true;
        s.next_command_seq = 1;
        s.serve.push_back(vec![deliver(2), deliver(3)]);
    });
    std::thread::sleep(Duration::from_millis(200));
    f.with(|s| s.down = false);
    wait_notes(3);
    f.wait_for(Duration::from_secs(5), "a poll after the later hello", |s| s.hellos.len() >= 2 && s.polls.len() >= 4);
    f.with(|s| {
        let after = *s.polls.last().unwrap();
        assert!(after >= 3, "polled from {after}, not the daemon's 1");
    });
    let all: Vec<u64> = notes.lock().unwrap().iter().filter_map(|n| match n {
        Note::Command(Ok(c)) => Some(c.seq),
        _ => None,
    }).collect();
    assert_eq!(all, vec![1, 2, 3]);
    assert!(matches!(&notes.lock().unwrap().iter().find_map(|n| match n {
        Note::Command(Ok(c)) => Some(c.body.clone()),
        _ => None,
    }), Some(Command::Deliver { .. })));
    link.shutdown();
}

#[test]
fn an_unreadable_command_is_handed_on_for_an_unsupported_ack() {
    let f = FakeDaemon::start("unreadable");
    f.with(|s| s.serve.push_back(vec![json!({"seq": 1, "at_ms": 1, "body": {"kind": "brand_new_kind"}}), deliver(2)]));
    let (link, notes) = start_link(&f);
    let t = std::time::Instant::now();
    while notes.lock().unwrap().len() < 2 {
        assert!(t.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(10));
    }
    let n = notes.lock().unwrap();
    assert!(matches!(&n[0], Note::Command(Err(Unreadable { seq: 1, .. }))), "{:?}", n[0]);
    assert!(matches!(&n[1], Note::Command(Ok(c)) if c.seq == 2));
    link.shutdown();
}

#[test]
fn acks_are_retried_on_503_and_dropped_on_404() {
    let f = FakeDaemon::start("acks");
    f.with(|s| {
        s.ack_script.push_back((503, link_error("not_ready", "busy")));
        s.ack_script.push_back((204, String::new()));
        s.ack_script.push_back((404, json!({"error": "no command with that number"}).to_string()));
    });
    let (link, _) = start_link(&f);
    link.ack(1, Some("d1".into()), AckResult::Accepted { turn_id: Some("t".into()) });
    link.ack(9, None, AckResult::WaitingInTurn);
    assert!(link.flush(Duration::from_secs(5)));
    f.with(|s| {
        let seqs: Vec<u64> = s.acks.iter().map(|a| a["command_seq"].as_u64().unwrap()).collect();
        assert_eq!(seqs, vec![1, 1, 9], "1 again after the 503; 9 once, dropped on its 404");
    });
    link.shutdown();
}

#[test]
fn a_refused_batch_is_split_and_a_refused_event_becomes_a_gap() {
    let f = FakeDaemon::start("refused");
    f.with(|s| {
        s.events_script.push_back((413, link_error("too_large", "events batch over its byte limit")));
        s.events_script.push_back((400, json!({"error": "events body: not the route's body"}).to_string()));
    });
    let c = client(&f);
    let h = hello(&c, Some("c"), || None, quick(), || false).unwrap();
    let link = Link::new(c, &h, Box::new(|_| {}), Box::new(|_| {}));
    for i in 0..2 {
        link.push(ev(i));
    }
    link.start();
    f.wait_for(Duration::from_secs(5), "the rest stored", |s| s.stored.iter().any(|(_, e)| e["body"]["kind"] == "gap"));
    assert!(link.flush(Duration::from_secs(5)));
    f.with(|s| {
        let kinds: Vec<(u64, String)> = s.stored.iter().map(|(q, e)| (*q, e["body"]["kind"].as_str().unwrap().to_owned())).collect();
        // 1+2 refused (413) → split; 1 alone refused (400) → dropped, and
        // a gap for it numbered after everything; then 2 and the gap go.
        assert_eq!(kinds, vec![(2, "turn_started".to_owned()), (3, "gap".to_owned())], "{kinds:?}");
        assert_eq!(s.batches, vec![2], "the refused batches never reached the store");
        let g = &s.stored[1].1["body"];
        assert_eq!((g["from_seq"].as_u64(), g["to_seq"].as_u64()), (Some(1), Some(1)));
    });
    link.shutdown();
}

/// While the daemon is away the buffer passes its event cap: one gap
/// stands for everything lost, and the link tells the caller to re-read.
#[test]
fn a_buffer_overflow_sends_one_gap() {
    let f = FakeDaemon::start("overflow");
    f.with(|s| s.down = true);
    let c = client(&f);
    let h: k5_agent_link::HelloResponse = serde_json::from_str(&hello_ok(0, 1, false)).unwrap();
    let link = Link::new(c, &h, Box::new(|_| {}), Box::new(|_| {}));
    let mut overflowed = 0;
    for i in 0..(k5_agent_link::PANE_BUFFER_MAX_EVENTS as u32 + 5) {
        if link.push(ev(i)) == Pushed::Overflowed {
            overflowed += 1;
        }
    }
    assert_eq!(overflowed, 1);
    link.start();
    f.with(|s| s.down = false);
    assert!(link.flush(Duration::from_secs(20)), "everything delivered");
    f.with(|s| {
        let gaps: Vec<&serde_json::Value> = s.stored.iter().map(|(_, e)| &e["body"]).filter(|b| b["kind"] == "gap").collect();
        assert_eq!(gaps.len(), 1, "one gap");
        assert_eq!(gaps[0]["from_seq"], 1);
        assert_eq!(gaps[0]["to_seq"], k5_agent_link::PANE_BUFFER_MAX_EVENTS as u64 + 1);
        assert_eq!(s.stored.len(), 1 + 4, "the gap and the four events after it");
    });
    link.shutdown();
}

#[test]
fn a_409_or_403_after_hello_ends_the_link() {
    let f = FakeDaemon::start("stale");
    f.with(|s| s.events_script.push_back((409, link_error("stale_pane", "newer"))));
    let (link, notes) = start_link(&f);
    link.push(ev(1));
    let t = std::time::Instant::now();
    while !notes.lock().unwrap().iter().any(|n| matches!(n, Note::Final(Final::Stale))) {
        assert!(t.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(10));
    }
    std::thread::sleep(Duration::from_millis(200));
    f.with(|s| assert_eq!(s.hellos.len(), 1, "never a new hello after 409"));
    drop(link);

    let f = FakeDaemon::start("forbidden");
    f.with(|s| s.events_script.push_back((403, link_error("claim_spent", "no valid pane-link credential"))));
    let (link, notes) = start_link(&f);
    link.push(ev(1));
    let t = std::time::Instant::now();
    while !notes.lock().unwrap().iter().any(|n| matches!(n, Note::Final(Final::Refused(_)))) {
        assert!(t.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(10));
    }
    std::thread::sleep(Duration::from_millis(200));
    f.with(|s| assert_eq!(s.hellos.len(), 1, "never a hello with a new secret after a 403"));
    link.shutdown();
}
