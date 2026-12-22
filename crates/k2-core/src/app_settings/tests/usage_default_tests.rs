//! The usage default passes: 0.47.5 one usage record ([`super::super::apply_usage_single_record_default`]) and 0.47.7 Antigravity limits ([`super::super::apply_antigravity_limits_default`]).

use super::*;
/// 0.47.5: one usage record per token is the default. A fresh server
/// reads on with nothing written; a new server's file is marked (bite:
/// the serde default or `Default` back to off).
#[test]
fn usage_single_record_default_on_for_a_fresh_server() {
    let _g = TEST_LOCK.lock();
    let _home = HomeGuard::new();
    assert!(AppSettings::default().usage_single_record, "the default is on");
    assert!(load().usage_single_record, "no settings file: on");
    assert_eq!(apply_usage_single_record_default().unwrap(), UsageSingleRecordDefault::NoFile);
    assert!(!settings_file().exists(), "the pass writes nothing for a fresh server");
    assert_eq!(apply_new_server_defaults(&not_in_use).unwrap(), NewServerDefaults::TurnedOn);
    assert_eq!(stored_json()[USAGE_SINGLE_RECORD_DEFAULT_KEY], true, "a new server's file is already marked");
    assert_eq!(apply_usage_single_record_default().unwrap(), UsageSingleRecordDefault::AlreadyApplied);
    assert!(load().usage_single_record);
    // A file from before the key existed reads on.
    fs::write(settings_file(), r#"{"defaultAgent": "codex"}"#).unwrap();
    assert!(load().usage_single_record, "a file without the key reads the new default");
}

/// An existing install that never chose: every save wrote the old
/// default (`false`), so the pass turns it on once and keeps every
/// other key (bite: skip the pass's write).
#[test]
fn usage_single_record_turns_on_once_on_an_existing_server() {
    let _g = TEST_LOCK.lock();
    let _home = HomeGuard::new();
    ensure_dir();
    fs::write(settings_file(), r#"{"defaultAgent": "codex", "usageSingleRecord": false}"#).unwrap();
    assert!(!load().usage_single_record, "the stored off reads as off before the pass");
    assert_eq!(apply_usage_single_record_default().unwrap(), UsageSingleRecordDefault::TurnedOn);
    let v = stored_json();
    assert_eq!(v["usageSingleRecord"], true, "{v}");
    assert_eq!(v[USAGE_SINGLE_RECORD_DEFAULT_KEY], true, "{v}");
    assert_eq!(v["defaultAgent"], "codex", "{v}");
    assert_eq!(v.as_object().unwrap().len(), 3, "nothing else is added: {v}");
    assert!(load().usage_single_record);
    assert_eq!(apply_usage_single_record_default().unwrap(), UsageSingleRecordDefault::AlreadyApplied);

    // A person turned the preview on: kept.
    fs::write(settings_file(), r#"{"usageSingleRecord": true}"#).unwrap();
    assert_eq!(apply_usage_single_record_default().unwrap(), UsageSingleRecordDefault::KeptOn);
    assert!(load().usage_single_record);
}

/// Off still works: a person's off after the pass, or before any pass
/// ran, survives every later boot (bite: don't mark a person's write).
#[test]
fn usage_single_record_a_persons_off_sticks() {
    let _g = TEST_LOCK.lock();
    let _home = HomeGuard::new();
    ensure_dir();
    fs::write(settings_file(), r#"{}"#).unwrap();
    assert_eq!(apply_usage_single_record_default().unwrap(), UsageSingleRecordDefault::TurnedOn);
    update(serde_json::json!({"usageSingleRecord": false})).unwrap();
    for _ in 0..3 {
        assert_eq!(apply_usage_single_record_default().unwrap(), UsageSingleRecordDefault::AlreadyApplied);
        assert!(!load().usage_single_record, "off sticks across boots");
    }

    fs::remove_file(settings_file()).unwrap();
    update(serde_json::json!({"usageSingleRecord": false})).unwrap();
    assert_eq!(stored_json()[USAGE_SINGLE_RECORD_DEFAULT_KEY], true, "the write itself marks the choice");
    assert_eq!(apply_usage_single_record_default().unwrap(), UsageSingleRecordDefault::AlreadyApplied);
    assert!(!load().usage_single_record);
}

/// 0.47.7: "Show Antigravity limits" is on by default on every OS, macOS
/// too. A fresh server reads on with nothing written; a new server's file
/// is marked (bite: the 0.47.4 Mac default, `!cfg!(target_os = "macos")`,
/// fails here on a Mac).
#[test]
fn antigravity_limits_default_on_everywhere() {
    let _g = TEST_LOCK.lock();
    let _home = HomeGuard::new();
    assert!(default_antigravity_limits(), "on by default, macOS too");
    assert!(AppSettings::default().usage_antigravity_limits);
    assert!(load().usage_antigravity_limits, "no settings file: on");
    assert_eq!(apply_antigravity_limits_default().unwrap(), UsageDefaultPass::NoFile);
    assert!(!settings_file().exists(), "the pass writes nothing for a fresh server");
    assert_eq!(apply_new_server_defaults(&not_in_use).unwrap(), NewServerDefaults::TurnedOn);
    let v = stored_json();
    assert_eq!((v["usageAntigravityLimits"].clone(), v[ANTIGRAVITY_LIMITS_DEFAULT_KEY].clone()), (serde_json::json!(true), serde_json::json!(true)), "{v}");
    assert_eq!(apply_antigravity_limits_default().unwrap(), UsageDefaultPass::AlreadyApplied);
    // A file from before the key existed reads on.
    fs::write(settings_file(), r#"{"defaultAgent": "codex"}"#).unwrap();
    assert!(load().usage_antigravity_limits, "a file without the key reads the new default");
}

/// A Mac that saved any setting from 0.47.4 to 0.47.6 stored the old Mac
/// default (`false`), and nothing says whether a person chose it, so the
/// pass turns it on once and keeps every other key; then a person's off
/// sticks (bite: skip the pass's write, or don't mark a person's write).
#[test]
fn antigravity_limits_a_macs_stored_off_turns_on_once() {
    let _g = TEST_LOCK.lock();
    let _home = HomeGuard::new();
    ensure_dir();
    fs::write(settings_file(), r#"{"defaultAgent": "codex", "usageAntigravityLimits": false}"#).unwrap();
    assert!(!load().usage_antigravity_limits, "the stored off reads as off before the pass");
    assert_eq!(usage_default::apply_antigravity_limits_default_for(true).unwrap(), UsageDefaultPass::TurnedOn);
    let v = stored_json();
    assert_eq!(v["usageAntigravityLimits"], true, "{v}");
    assert_eq!(v[ANTIGRAVITY_LIMITS_DEFAULT_KEY], true, "{v}");
    assert_eq!(v["defaultAgent"], "codex", "{v}");
    assert_eq!(v.as_object().unwrap().len(), 3, "nothing else is added: {v}");
    assert!(load().usage_antigravity_limits);
    assert_eq!(usage_default::apply_antigravity_limits_default_for(true).unwrap(), UsageDefaultPass::AlreadyApplied);

    // The owner turns it off after the pass: it stays off across boots.
    update(serde_json::json!({"usageAntigravityLimits": false})).unwrap();
    for _ in 0..3 {
        assert_eq!(usage_default::apply_antigravity_limits_default_for(true).unwrap(), UsageDefaultPass::AlreadyApplied);
        assert!(!load().usage_antigravity_limits, "off sticks across boots");
    }
    // An off set before any pass ran is marked by the write itself.
    fs::remove_file(settings_file()).unwrap();
    update(serde_json::json!({"usageAntigravityLimits": false})).unwrap();
    assert_eq!(stored_json()[ANTIGRAVITY_LIMITS_DEFAULT_KEY], true, "the write itself marks the choice");
    assert_eq!(usage_default::apply_antigravity_limits_default_for(true).unwrap(), UsageDefaultPass::AlreadyApplied);
    assert!(!load().usage_antigravity_limits);
    // Stored on: kept, marked.
    fs::write(settings_file(), r#"{"usageAntigravityLimits": true}"#).unwrap();
    assert_eq!(usage_default::apply_antigravity_limits_default_for(true).unwrap(), UsageDefaultPass::KeptOn);
    assert_eq!(stored_json()[ANTIGRAVITY_LIMITS_DEFAULT_KEY], true);
}

/// Off the Mac the default was always on, so a stored off is a person's:
/// kept and marked, never turned on (bite: treat it as a Mac's).
#[test]
fn antigravity_limits_elsewhere_a_stored_off_is_kept() {
    let _g = TEST_LOCK.lock();
    let _home = HomeGuard::new();
    ensure_dir();
    fs::write(settings_file(), r#"{"usageAntigravityLimits": false}"#).unwrap();
    assert_eq!(usage_default::apply_antigravity_limits_default_for(false).unwrap(), UsageDefaultPass::KeptOff);
    let v = stored_json();
    assert_eq!((v["usageAntigravityLimits"].clone(), v[ANTIGRAVITY_LIMITS_DEFAULT_KEY].clone()), (serde_json::json!(false), serde_json::json!(true)), "{v}");
    assert!(!load().usage_antigravity_limits);
    assert_eq!(usage_default::apply_antigravity_limits_default_for(false).unwrap(), UsageDefaultPass::AlreadyApplied);
    // Never stored: reads on already; marked, on.
    fs::write(settings_file(), r#"{}"#).unwrap();
    assert_eq!(usage_default::apply_antigravity_limits_default_for(false).unwrap(), UsageDefaultPass::KeptOn);
    assert!(load().usage_antigravity_limits);

    // The pass this OS runs at boot: a stored off turns on only on a Mac.
    fs::write(settings_file(), r#"{"usageAntigravityLimits": false}"#).unwrap();
    let mac = cfg!(target_os = "macos");
    let want = if mac { UsageDefaultPass::TurnedOn } else { UsageDefaultPass::KeptOff };
    assert_eq!(apply_antigravity_limits_default().unwrap(), want);
    assert_eq!(load().usage_antigravity_limits, mac);
}
