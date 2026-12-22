//! Self-view timing: the age windows, the two clocks, the log lines (numbers
//! only) and the switch.

use super::*;

#[test]
fn a_window_summarises_by_nearest_rank_and_starts_over() {
    let mut w = AgeWindow::default();
    assert_eq!(w.take(), None, "an empty window has no summary");
    for us in [40_000, 10_000, 30_000, 20_000, 50_000] {
        w.push(us);
    }
    assert_eq!(w.take(), Some(AgeSummary { n: 5, p50: 30_000, p95: 40_000, max: 50_000 }));
    assert_eq!(w.take(), None, "taken: the next window starts empty");
}

#[test]
fn a_window_keeps_its_first_samples_and_clamps_a_bad_age() {
    let mut w = AgeWindow::default();
    for _ in 0..AGE_SAMPLES + 50 {
        w.push(1_000);
    }
    w.push(u64::MAX);
    let s = w.take().expect("a summary");
    assert_eq!(s.n, AGE_SAMPLES as u64);
    assert_eq!(s.max, 1_000, "samples past the cap are not kept");

    let mut w = AgeWindow::default();
    w.push(u64::MAX);
    assert_eq!(w.take().expect("a summary").max, AGE_MAX_US);
}

#[test]
fn the_ages_come_from_the_samples_own_time_and_from_the_delegate() {
    let clock = FrameClock { capture_ns: Some(1_000_000_000), now_ns: Some(1_085_000_000), capture_us: 5_000, now_us: 65_000 };
    assert_eq!(clock.since_sample_us(), Some(85_000));
    assert_eq!(clock.since_delegate_us(), Some(60_000));

    let mut ages = NativeAges::default();
    ages.arrived(&clock);
    ages.shown(&clock);
    let line = ages.line("buffers", 0, 2);
    assert_eq!(
        line,
        "camera self_view timing host=panel path=buffers capture_us=85000/85000/85000 capture_n=1 delivered_us=60000/60000/60000 delivered_n=1 shown_us=85000/85000/85000 shown_n=1 no_buffer=0 dropped=2"
    );
    assert_eq!(
        ages.line("preview", 0, 0),
        "camera self_view timing host=panel path=preview capture_n=0 delivered_n=0 shown_n=0 no_buffer=0 dropped=0",
        "each line is its own window"
    );
}

#[test]
fn with_no_sample_time_shown_counts_from_the_delegate_and_a_clock_that_runs_back_counts_nothing() {
    let no_mach = FrameClock { capture_ns: None, now_ns: None, capture_us: 1_000, now_us: 41_000 };
    let mut ages = NativeAges::default();
    ages.arrived(&no_mach);
    ages.shown(&no_mach);
    assert_eq!(ages.capture.take(), None);
    assert_eq!(ages.delivered.take().expect("delivered").p50, 40_000);
    assert_eq!(ages.shown.take().expect("shown").p50, 40_000);

    let backwards = FrameClock { capture_ns: Some(10), now_ns: Some(5), capture_us: 9, now_us: 3 };
    let mut ages = NativeAges::default();
    ages.arrived(&backwards);
    ages.shown(&backwards);
    assert_eq!(
        ages.line("buffers", 7, 0),
        "camera self_view timing host=panel path=buffers capture_n=0 delivered_n=0 shown_n=0 no_buffer=7 dropped=0",
        "frames with no OS buffer show in the line"
    );
}

#[test]
fn the_page_report_is_numbers_only_and_unknown_fields_are_refused() {
    let t: PageTiming = serde_json::from_value(serde_json::json!({
        "received": { "n": 290, "p50": 61000, "p95": 90000, "max": 120000 },
        "decoded": null,
        "drawn": { "n": 280, "p50": 95000, "p95": 130000, "max": 180000 },
        "painted": null,
        "decodeQueuePeak": 3,
        "dropped": 4,
        "clockRttUs": 800
    }))
    .expect("a page report");
    assert_eq!(
        page_line(&t),
        "camera self_view timing host=page path=webview received_us=61000/90000/120000 received_n=290 decoded_n=0 drawn_us=95000/130000/180000 drawn_n=280 painted_n=0 decode_queue_peak=3 dropped=4 clock_rtt_us=800"
    );
    let extra = serde_json::from_value::<PageTiming>(serde_json::json!({
        "received": null, "decoded": null, "drawn": null, "painted": null,
        "decodeQueuePeak": 0, "dropped": 0, "clockRttUs": 0, "note": "text"
    }));
    assert!(extra.is_err(), "a field the page may not send is refused");
}

#[test]
fn a_page_report_is_logged_only_while_the_switch_is_on() {
    let t = PageTiming { received: None, decoded: None, drawn: None, painted: None, decode_queue_peak: 0, dropped: 0, clock_rtt_us: 0 };
    set_on(false);
    assert!(!page_report(&t), "off: dropped");
    set_on(true);
    assert!(is_on());
    assert!(page_report(&t), "on: logged");
    set_on(false);
    assert!(!is_on());
}

#[test]
fn mach_ticks_convert_with_the_timebase() {
    assert_eq!(mach_ticks_to_ns(1_000, 125, 3), 41_666);
    assert_eq!(mach_ticks_to_ns(7, 1, 0), 7, "a zero denom counts ticks as ns");
    assert_eq!(mach_ticks_to_ns(u64::MAX, 2, 1), u64::MAX, "no overflow");
}

#[cfg(target_os = "macos")]
#[test]
fn mach_now_moves_forward() {
    let a = mach_now_ns().expect("mach time on macOS");
    std::thread::sleep(std::time::Duration::from_millis(2));
    let b = mach_now_ns().expect("mach time on macOS");
    assert!(b >= a + 1_000_000, "{a} then {b}");
}

#[test]
fn the_file_moves_aside_past_its_cap_and_keeps_one_line_per_record() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let path = dir.path().join("sub").join(LOG_FILE_NAME);
    append_capped(&path, "one", 10);
    append_capped(&path, "two", 10);
    assert_eq!(std::fs::read_to_string(&path).expect("the file"), "one\ntwo\n");
    append_capped(&path, "three", 10);
    assert_eq!(std::fs::read_to_string(&path).expect("the file"), "three\n");
    let mut old = path.as_os_str().to_owned();
    old.push(".1");
    assert_eq!(std::fs::read_to_string(std::path::PathBuf::from(old)).expect("the old copy"), "one\ntwo\n");
}

#[cfg(unix)]
#[test]
fn the_file_is_the_persons_alone_and_never_written_through_a_link() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().expect("a temp dir");
    let path = dir.path().join(LOG_FILE_NAME);
    append_capped(&path, "one", 1024);
    let mode = std::fs::metadata(&path).expect("the file").permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "a new file: owner read and write only");

    let target = dir.path().join("elsewhere");
    std::fs::write(&target, "keep\n").expect("the target");
    let link = dir.path().join("linked.log");
    std::os::unix::fs::symlink(&target, &link).expect("a link");
    append_capped(&link, "two", 1024);
    assert_eq!(std::fs::read_to_string(&target).expect("the target"), "keep\n", "never through a link");
}

#[test]
fn lines_from_many_threads_stay_whole() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let path = dir.path().join(LOG_FILE_NAME);
    let handles: Vec<_> = (0..8)
        .map(|t| {
            let path = path.clone();
            std::thread::spawn(move || {
                for i in 0..50 {
                    append_capped(&path, &format!("thread={t} line={i} {}", "x".repeat(200)), 64 * 1024 * 1024);
                }
            })
        })
        .collect();
    for h in handles {
        h.join().expect("a writer");
    }
    let text = std::fs::read_to_string(&path).expect("the file");
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 400);
    assert!(lines.iter().all(|l| l.starts_with("thread=") && l.ends_with(&"x".repeat(200))), "a torn line");
}

#[test]
fn an_age_summary_with_an_unknown_field_is_refused() {
    let bad = serde_json::from_value::<AgeSummary>(serde_json::json!({ "n": 1, "p50": 1, "p95": 1, "max": 1, "note": "x" }));
    assert!(bad.is_err());
}
