//! 0.47.6: the launch record (`<home>/run/ptyd/launched-by.json`) says this
//! app launched the running k2-ptyd, so macOS charges its agents to this
//! app. It must be written only when THIS daemon's launch started the ptyd:
//! a launcher that answers "already running" (exit 3) found a ptyd someone
//! else started (after a switch: K2's), and recording it as ours would hide
//! the stale host for good.
//!
//! The launcher here is a stand-in that runs the real one (which starts a
//! ptyd) and then exits 3, as a launcher racing another launch would: the
//! client connects to that ptyd, and must not record it. Then a real fresh
//! launch for another home does write the record, naming its ptyd.
//!
//! Needs the `k2-ptyd` binary: `K2_PTYD_BIN`, else the test builds it.
//! Temp homes only; kills only the ptyds it started.
#![cfg(unix)]

use std::path::{Path, PathBuf};

use k2_core::terminal::ptyd::client::Ptyd;
use k2_core::terminal::ptyd::host_origin::read_launch_record;
use k2_ptyd::proto::{Reply, Request};

fn ptyd_bin() -> PathBuf {
    k2_core::test_env::workspace_bin("K2_PTYD_BIN", "k2-ptyd", "k2-ptyd")
}

fn shut_down(ptyd: &Ptyd) {
    let o = ptyd.current_owner().expect("connected");
    assert_eq!(o.request(Request::Shutdown { end_sessions: true }).expect("shutdown"), Reply::Ok);
}

fn write_exec(p: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(p, body).unwrap();
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn only_a_fresh_launch_writes_the_launch_record() {
    let real = ptyd_bin();
    for k in std::env::vars().map(|(k, _)| k).filter(|k| k.starts_with("K2_") || k.starts_with("K2SO_")).collect::<Vec<_>>() {
        std::env::remove_var(k);
    }
    let base = k2_core::test_env::short_tmp(format!("k2lr-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    std::env::set_var("HOME", &base);

    // A launcher that started the ptyd but says another launch had.
    let racing = base.join("racing-launcher");
    write_exec(&racing, &format!("#!/bin/sh\n'{}' \"$@\"\nexit 3\n", real.display()));
    let home_a = base.join("a");
    std::fs::create_dir_all(&home_a).unwrap();
    std::env::set_var("K2_PTYD_BIN", &racing);
    let a = Ptyd::for_home(&home_a);
    let owner = a.owner().expect("connected to the ptyd that was running");
    assert!(!owner.boot_id.is_empty());
    assert_eq!(
        read_launch_record(&home_a),
        None,
        "a launch that found a ptyd running recorded it as this app's (boot {})",
        owner.boot_id
    );
    shut_down(&a);

    // A real fresh launch records its ptyd.
    let home_b = base.join("b");
    std::fs::create_dir_all(&home_b).unwrap();
    std::env::set_var("K2_PTYD_BIN", &real);
    let b = Ptyd::for_home(&home_b);
    let owner = b.owner().expect("launched and connected");
    let rec = read_launch_record(&home_b).expect("a fresh launch writes the record");
    assert_eq!(rec.boot_id, owner.boot_id);
    assert_eq!(rec.app_id, k2_core::brand::ids::DAEMON);
    shut_down(&b);
    let _ = std::fs::remove_dir_all(&base);
}
