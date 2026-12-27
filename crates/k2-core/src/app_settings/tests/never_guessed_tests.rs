//! No save makes a guess permanent: settings that can't be read are not
//! written over, and a field that doesn't fit costs itself alone.

use super::*;
use serde_json::json;

fn put(raw: &[u8]) {
    fs::create_dir_all(settings_file().parent().expect("settings dir")).expect("mkdir");
    fs::write(settings_file(), raw).expect("write settings.json");
}

fn bytes() -> Vec<u8> {
    fs::read(settings_file()).expect("read settings.json")
}

/// What isn't settings; an empty file is what a power cut leaves.
const DAMAGED: [&[u8]; 6] = [b"", b" \n", b"{\"airgap\": true, \"defaultAg", b"null", b"[1]", b"\xff\xfe{}"];

/// The steps of a start that save settings by themselves, in the daemon's
/// order. A step may be refused; none may stop the start.
fn a_starts_own_steps() {
    let _ = apply_permission_cards_default(&|| false);
    let _ = apply_card_tiers_default(&|| false);
    let _ = apply_k5_cli_default_in(true, &|| Some(false));
    let _ = usage_default::apply_usage_single_record_default();
    let _ = usage_default::apply_antigravity_limits_default_for(true);
    let _ = migrate_legacy_apps_switch();
    let _ = apply_new_server_defaults(&|| false);
    let _ = scrub_legacy_companion_block();
    let _ = mark_once("someStepDone");
}

#[test]
fn a_damaged_file_is_never_saved_over() {
    let _g = TEST_LOCK.lock();
    let _home = HomeGuard::new();
    for raw in DAMAGED {
        put(raw);
        a_starts_own_steps();
        assert_eq!(bytes(), raw, "a start leaves it");
        let e = update(json!({ "sidebarCollapsed": true })).expect_err("refused");
        assert!(e.contains("can't be saved"), "{e}");
        assert!(!e.contains("settings.json"), "it doesn't name the file: {e}");
        assert!(save(&AppSettings::default()).is_err(), "refused");
        assert_eq!(bytes(), raw, "the file is as it was");
    }
    // Mended by hand: a save works again at once, and everything is there.
    put(br#"{"airgap": true, "defaultAgent": "codex"}"#);
    let s = update(json!({ "sidebarCollapsed": true })).expect("saved");
    assert!(s.airgap && s.sidebar_collapsed && s.default_agent == "codex");
}

/// "Can't be read just now" isn't "no settings": the next save asks again.
#[cfg(unix)]
#[test]
fn a_file_that_cant_be_read_is_not_a_new_server() {
    let _g = TEST_LOCK.lock();
    let _home = HomeGuard::new();
    put(b"{}");
    // A link to itself, and one to a drive that isn't there just now: it is
    // there, and no read of it works.
    let away = settings_file().with_file_name("away/settings.json");
    for leads_to in [settings_file(), away] {
        fs::remove_file(settings_file()).expect("rm");
        std::os::unix::fs::symlink(&leads_to, settings_file()).expect("link");
        a_starts_own_steps();
        let e = update(json!({ "sidebarCollapsed": true })).expect_err("refused");
        assert!(e.contains("can't be saved"), "{e}");
        assert!(reset().is_err(), "nothing to keep it by, so no reset either");
        assert_eq!(fs::read_link(settings_file()).expect("still a link"), leads_to, "untouched");
    }
    fs::remove_file(settings_file()).expect("rm");
    put(br#"{"airgap": true}"#);
    assert!(update(json!({ "sidebarCollapsed": true })).expect("saved").airgap, "nothing of it stuck");
}

#[test]
fn a_missing_file_is_a_new_server() {
    let _g = TEST_LOCK.lock();
    let _home = HomeGuard::new();
    assert_eq!(load(), AppSettings::default());
    assert!(update(json!({ "airgap": true })).expect("saved").airgap);
    assert_eq!(stored_json()["airgap"], json!(true));
}

/// A field of the wrong type costs that field alone, and keeps its text
/// through every save until somebody sets it.
#[test]
fn one_wrong_field_costs_itself_alone() {
    let _g = TEST_LOCK.lock();
    let _home = HomeGuard::new();
    let raw = json!({
        "airgap": true, "defaultAgent": "codex",
        "focusGroupsEnabled": "yes", "betaUpdates": {}, "bootStatusPublic": {"mode": "ghost"}, "leftPanelTabs": 7,
        "pushE2E": {"a": 1}, "completionSound": "airhorn", "completionSoundVolume": "very", "useAgentPane": "claude",
        "terminal": {"fontSize": "big", "scrollback": 4321},
        "permissionCards": "never", "cardTiers": 0, "k5CliBeta": "no", "usageSingleRecord": "off", "usageAntigravityLimits": "off",
    });
    let wrong = [
        "focusGroupsEnabled", "betaUpdates", "bootStatusPublic", "leftPanelTabs", "pushE2E", "completionSound",
        "completionSoundVolume", "useAgentPane", "permissionCards", "cardTiers", "k5CliBeta", "usageSingleRecord", "usageAntigravityLimits",
    ];
    let as_they_were = |when: &str| {
        let v = stored_json();
        for k in wrong {
            assert_eq!(v[k], raw[k], "{k} {when}");
        }
        assert_eq!((&v["terminal"]["fontSize"], &v["terminal"]["scrollback"]), (&json!("big"), &json!(4321)), "{when}");
        assert_eq!((&v["airgap"], &v["defaultAgent"]), (&json!(true), &json!("codex")), "{when}");
    };
    put(raw.to_string().as_bytes());
    let s = load();
    assert!(s.airgap && s.default_agent == "codex" && s.terminal.scrollback == 4321, "the others are read");
    let d = AppSettings::default();
    assert_eq!((s.terminal.font_size, s.focus_groups_enabled, &s.push_e2e), (d.terminal.font_size, d.focus_groups_enabled, &d.push_e2e), "it reads as its default");
    a_starts_own_steps();
    as_they_were("after a start");
    update(json!({ "sidebarCollapsed": true, "terminal": {"cursorStyle": "block"} })).expect("saved");
    as_they_were("after a save of something else");
    assert_eq!((&stored_json()["sidebarCollapsed"], &stored_json()["terminal"]["cursorStyle"]), (&json!(true), &json!("block")));

    // Set, it is right again; the others wait.
    update(json!({ "terminal": {"fontSize": 15}, "pushE2E": "sealed-only", "permissionCards": false })).expect("saved");
    let v = stored_json();
    assert_eq!((&v["terminal"]["fontSize"], &v["pushE2E"], &v["permissionCards"]), (&json!(15), &json!("sealed-only"), &json!(false)));
    assert_eq!(v["leftPanelTabs"], json!(7));
}

/// The owner's reset goes past a damaged file and loses nothing: the file is
/// beside the new one, and stays there through the next reset.
#[test]
fn a_reset_keeps_the_damaged_file() {
    let _g = TEST_LOCK.lock();
    let _home = HomeGuard::new();
    let beside = |n: u32| settings_file().with_file_name(format!("settings.json.damaged-{n}"));
    for (n, raw) in [(1, DAMAGED[2]), (2, b"".as_slice()), (3, br#"{"airgap": "on"}"#.as_slice())] {
        put(raw);
        assert!(!reset().expect("reset").airgap);
        assert_eq!(fs::read(beside(n)).expect("kept"), raw);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(beside(n)).expect("kept").permissions().mode() & 0o777, 0o600);
        }
        assert!(update(json!({ "sidebarCollapsed": true })).expect("saves work again").sidebar_collapsed);
    }
    // Nothing to keep of a file that was read whole.
    reset().expect("reset");
    assert!(!beside(4).exists());
}

/// The file types that are off: an entry that can't be read keeps its text
/// until somebody sets it; a readable one is saved as ever.
#[test]
fn a_damaged_list_of_file_types_keeps_its_text() {
    let _g = TEST_LOCK.lock();
    let _home = HomeGuard::new();
    let stored = || serde_json::from_slice::<serde_json::Value>(&bytes()).expect("json")["multiplayerTypesOff"].clone();
    for damaged in [json!("text: tables"), json!(["tables"]), json!(null), json!(7)] {
        put(json!({ "multiplayerTypesOff": damaged, "airgap": true }).to_string().as_bytes());
        assert_eq!(load_surely(&["multiplayerTypesOff"]).err(), Some(CantTell::Damaged), "{damaged}");
        let s = update(json!({ "sidebarCollapsed": true })).expect("another setting");
        assert!(s.airgap && s.sidebar_collapsed);
        assert_eq!(stored(), damaged);
    }
    update(json!({ "multiplayerTypesOff": {"text": ["tables"]} })).expect("set again");
    update(json!({ "sidebarCollapsed": false })).expect("another setting");
    assert_eq!(stored(), json!({"text": ["tables"]}));
}
