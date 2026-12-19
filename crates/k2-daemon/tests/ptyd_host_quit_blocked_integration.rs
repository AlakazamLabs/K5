//! A quit while a host restart is launching its new host: the launch (or an
//! upgrade) holds the owner connection for up to half a minute, longer than
//! a shutdown step may take. The quit must finish the restart's record before
//! it asks for that connection: else it runs out of time, and the next start
//! brings back the agents the person quit.
//!
//! No ptyd runs here: the test holds the connection itself. Temp `HOME`.
#![cfg(unix)]

use std::time::{Duration, Instant};

use k2_daemon::ptyd_host::{read_record, write_record, Record};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_quit_finishes_the_record_before_it_waits_for_the_hosts_connection() {
    for k in std::env::vars().map(|(k, _)| k).filter(|k| k.starts_with("K2_") || k.starts_with("K2SO_") || k.starts_with("K5_")).collect::<Vec<_>>() {
        std::env::remove_var(k);
    }
    let home = k2_core::test_env::short_tmp(format!("k2hqb-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let k2 = k2_core::paths::home_in_use(&home);
    std::fs::create_dir_all(&k2).unwrap();
    std::env::set_var("HOME", &home);
    k2_core::terminal::ptyd::client::set_home_for_tests(&k2);
    k2_core::db::init_for_tests();
    k2_daemon::rt::install(tokio::runtime::Handle::current());

    let rec = Record { phase: "starting".into(), started_ms: 1, updated_ms: 1, resume: vec!["hqb-ws".into()], ..Record::default() };
    write_record(&k2, &rec).expect("an unfinished restart's record");

    let launching = k2_core::terminal::ptyd::client::global().hold_connecting_for_tests();
    k2_daemon::daemon_stop::request_quit();
    let quit = std::thread::spawn(k2_daemon::daemon_stop::on_shutdown);
    let t = Instant::now();
    while read_record(&k2).expect("record").unfinished() && t.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(20));
    }
    let rec = read_record(&k2).expect("record");
    let waits = !quit.is_finished();
    drop(launching);
    quit.join().expect("the quit ends once the launch has");
    assert!(!rec.unfinished(), "the quit waits for the host's connection before it finished the record: {rec:?}");
    assert_eq!(rec.phase, "failed", "{rec:?}");
    assert!(waits, "the connection was free, so this shows nothing");
    let _ = std::fs::remove_dir_all(&home);
}
