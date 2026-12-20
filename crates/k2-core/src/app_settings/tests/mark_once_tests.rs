//! [`super::super::mark_once`]: a one-time step is the caller's once, and
//! only on a server that has a settings file.

use super::*;

#[test]
fn a_step_is_marked_once_and_leaves_every_other_key() {
    let _g = TEST_LOCK.lock();
    let _home = HomeGuard::new();
    assert_eq!(mark_once("someStepDone"), Ok(false), "no settings file: nothing to mark, nothing written");
    assert!(!settings_file().exists(), "no file was made");
    let file = settings_file();
    std::fs::create_dir_all(file.parent().expect("settings dir")).expect("mkdir");
    std::fs::write(&file, r#"{"airgap": true, "betaUpdates": false}"#).expect("write");
    assert_eq!(mark_once("someStepDone"), Ok(true), "the first call takes the step");
    assert_eq!(mark_once("someStepDone"), Ok(false), "and only the first");
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&file).expect("read")).expect("json");
    assert_eq!(v["someStepDone"], serde_json::json!(true));
    assert_eq!((v["airgap"].clone(), v["betaUpdates"].clone()), (serde_json::json!(true), serde_json::json!(false)), "{v}");
}

/// The database switch's mark is a setting of its own: another setting's
/// write keeps it.
#[test]
fn a_later_settings_write_keeps_the_mark() {
    let _g = TEST_LOCK.lock();
    let _home = HomeGuard::new();
    let file = settings_file();
    std::fs::create_dir_all(file.parent().expect("settings dir")).expect("mkdir");
    std::fs::write(&file, r#"{"airgap": false}"#).expect("write");
    assert_eq!(mark_once("dbRolesNoticeDone"), Ok(true));
    update(serde_json::json!({ "airgap": true })).expect("another setting");
    assert_eq!(mark_once("dbRolesNoticeDone"), Ok(false), "still marked after the write");
}
