//! Unit checks for the link's pure parts; the routes run end to end in
//! `tests/pane_link_integration.rs` and under k2-ptyd in
//! `tests/pane_link_ptyd_integration.rs`.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use super::routes::{parse_query_for_tests, Route};
use super::sink::{self, PaneEventSink, PaneSessionRef};

#[test]
fn the_poll_query_needs_a_run_and_a_cursor_and_caps_the_wait() {
    let (run, from, wait) = parse_query_for_tests("pane_run_id=run-1&from=7&wait=20").unwrap();
    assert_eq!((run.as_str(), from, wait), ("run-1", 7, 20));
    let (_, _, wait) = parse_query_for_tests("pane_run_id=run-1&from=7&wait=999").unwrap();
    assert_eq!(wait, k5_agent_link::POLL_WAIT_SECS, "the wait is capped");
    let (_, _, wait) = parse_query_for_tests("from=1&pane_run_id=r").unwrap();
    assert_eq!(wait, k5_agent_link::POLL_WAIT_SECS, "the contract's wait by default");
    assert!(parse_query_for_tests("from=1").is_err());
    assert!(parse_query_for_tests("pane_run_id=r").is_err());
    assert!(parse_query_for_tests("pane_run_id=bad%20id&from=1").is_err());
    // A repeated key fails closed, whichever copy a reader would take.
    for q in ["pane_run_id=a&pane_run_id=b&from=1", "pane_run_id=a&from=1&from=9", "pane_run_id=a&from=1&wait=1&wait=20"] {
        assert_eq!(parse_query_for_tests(q).unwrap_err(), "a query key is repeated", "{q}");
    }
    // Other keys may repeat (they are not read).
    assert!(parse_query_for_tests("x=1&x=2&pane_run_id=a&from=1").is_ok());
    // The contract's own writer is read back.
    let q = k5_agent_link::CommandsQuery {
        pane_run_id: k5_agent_link::PaneRunId::new("run-9").unwrap(),
        from: 3,
        wait: 20,
    };
    assert_eq!(parse_query_for_tests(&q.to_query()).unwrap().1, 3);
}

#[test]
fn routes_are_the_contracts_and_each_has_one_method() {
    for r in Route::ALL {
        assert_eq!(Route::of(r.path()), Some(r));
        assert!(r.path().starts_with("/pane/"));
    }
    assert_eq!(Route::Commands.method(), "GET");
    assert_eq!(Route::Hello.method(), "POST");
    assert_eq!(Route::of("/pane/other"), None);
}

#[test]
fn a_panicking_sink_never_stops_the_others() {
    struct Boom;
    impl PaneEventSink for Boom {
        fn name(&self) -> &'static str {
            "boom"
        }
        fn on_pane_dead(&self, s: &PaneSessionRef<'_>, _reason: &str) {
            if s.session_id == "sink-unit-session" {
                panic!("a sink failed");
            }
        }
    }
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    struct Count;
    impl PaneEventSink for Count {
        fn name(&self) -> &'static str {
            "count"
        }
        fn on_pane_dead(&self, s: &PaneSessionRef<'_>, _reason: &str) {
            if s.session_id == "sink-unit-session" {
                COUNT.fetch_add(1, Ordering::SeqCst);
            }
        }
    }
    sink::register(Arc::new(Boom));
    sink::register(Arc::new(Count));
    let session = PaneSessionRef { session_id: "sink-unit-session", pane_run_id: None };
    sink::each("on_pane_dead", "sink-unit-session", |s| s.on_pane_dead(&session, "no_poll"));
    assert_eq!(COUNT.load(Ordering::SeqCst), 1, "the sink after the panicking one still ran");
}
