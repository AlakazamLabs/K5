//! A wake-when check's state folder (`.k2/heartbeats/<name>`) is made only
//! in the workspace: never in a folder its name leads to elsewhere.

use std::collections::HashMap;
use std::os::unix::fs::symlink;
use std::sync::Arc;

use parking_lot::Mutex;

use super::run::{CheckRun, Tee};

#[test]
fn the_check_state_folder_is_made_only_in_the_workspace() {
    let home = crate::test_support::TempHome::new();
    let ws = home.path().join("ws-when-state");
    std::fs::create_dir_all(ws.join(".k2")).unwrap();
    let ws = dunce::canonicalize(&ws).unwrap();
    let there = home.path().join("elsewhere-when");
    std::fs::create_dir_all(&there).unwrap();
    symlink(&there, ws.join(".k2/heartbeats")).unwrap();
    let run = CheckRun { heartbeat_name: "watch".into(), last_woke: String::new(), tee: Arc::new(Mutex::new(Tee::default())) };
    let mut env = HashMap::new();
    run.add_env(&mut env, &ws);
    assert_eq!(std::fs::read_dir(&there).unwrap().count(), 0, "nothing is made there");
    assert!(env.contains_key("K2_CHECK_STATE"), "the run still gets its variables");

    // A plain workspace: the folder is made.
    std::fs::remove_file(ws.join(".k2/heartbeats")).unwrap();
    run.add_env(&mut env, &ws);
    assert!(ws.join(".k2/heartbeats/watch").is_dir());
}
