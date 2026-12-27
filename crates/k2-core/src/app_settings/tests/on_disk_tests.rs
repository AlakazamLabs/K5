//! [`super::super::on_disk`]: what a refused save tells whom, and settings
//! for whoever must know that they are the file's.

use super::*;
use serde_json::json;

fn put(raw: &str) {
    fs::create_dir_all(settings_file().parent().expect("settings dir")).expect("mkdir");
    fs::write(settings_file(), raw).expect("write settings.json");
}

#[test]
fn only_the_owner_hears_of_the_file_and_the_ways_out() {
    let _g = TEST_LOCK.lock();
    let _home = HomeGuard::new();
    assert_eq!(cant_save_for_the_owner(), None, "no file: nothing is wrong");
    put("{");
    assert_eq!(update(json!({ "airgap": true })).expect_err("refused"), CANT_SAVE);
    let said = cant_save_for_the_owner().expect("why");
    let file = settings_file().display().to_string();
    for part in ["is damaged", "stays as it is", &file, "Reset all settings", "settings.json.damaged-1"] {
        assert!(said.contains(part), "{part:?} in {said}");
    }
    // The name told is the name used, also the second time.
    assert_eq!(reset_keeping().expect("reset").1.as_deref(), Some("settings.json.damaged-1"));
    assert_eq!(cant_save_for_the_owner(), None);
    put("");
    assert!(cant_save_for_the_owner().expect("why").contains("settings.json.damaged-2"));
    assert_eq!(reset_keeping().expect("reset").1.as_deref(), Some("settings.json.damaged-2"));
    assert_eq!(reset_keeping().expect("reset").1, None, "nothing to keep");
}

#[test]
fn settings_that_cant_be_told_are_not_no_settings() {
    let _g = TEST_LOCK.lock();
    let _home = HomeGuard::new();
    let owners = || load_surely(&["ownerAccounts"]).map(|s| s.owner_accounts);
    assert_eq!(owners(), Ok(vec![]), "no file: nobody is linked");
    put(r#"{"ownerAccounts": ["ada"], "airgap": "on"}"#);
    assert_eq!(owners(), Ok(vec!["ada".to_string()]), "another field is wrong");
    put(r#"{"ownerAccounts": "ada"}"#);
    assert_eq!(owners(), Err(CantTell::Damaged));
    assert!(load_surely(&["airgap"]).is_ok());
    put("");
    assert_eq!(owners(), Err(CantTell::Damaged));
    #[cfg(unix)]
    {
        fs::remove_file(settings_file()).expect("rm");
        std::os::unix::fs::symlink(settings_file(), settings_file()).expect("link");
        assert_eq!(owners(), Err(CantTell::Unreadable));
        let said = cant_save_for_the_owner().expect("why");
        assert!(said.contains("can't be read") && said.contains("Try again") && !said.contains("Reset"), "{said}");
    }
}
