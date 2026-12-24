//! The engine switch: off by default and unwritten, read once at each
//! spawn door, off = the doors' call as it always was, and its routes.

use super::*;
use crate::settings_routes::{handle_settings_reset, handle_settings_update, SettingsActor};

fn body(r: &CliResponse) -> Value {
    serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("not JSON ({e}): {}", r.body))
}

/// The Access Audit's lines for the switch.
fn flips() -> Vec<Value> {
    k2_core::auth_audit::tail(1000).expect("audit tail").into_iter().filter(|v| v["event"] == AUDIT_EVENT).collect()
}

fn settings_file() -> Option<Value> {
    let raw = std::fs::read_to_string(k2_core::paths::k2_home().join("settings.json")).ok()?;
    Some(serde_json::from_str(&raw).expect("settings JSON"))
}

/// Off by default, and a settings file never holds the key while it is
/// off: a server that never turns it on keeps its file as it was.
#[test]
fn off_by_default_and_never_written_while_off() {
    crate::test_support::with_temp_home(|| {
        assert!(!k2_core::app_settings::AppSettings::default().kessel_term);
        assert_eq!(Engine::at_start_in(true), Engine::Classic, "no settings file");
        let stored = serde_json::to_value(k2_core::app_settings::AppSettings::default()).expect("json");
        assert!(stored.get(SETTING_KEY).is_none(), "the default isn't written: {stored}");
        k2_core::app_settings::update(json!({ "linkPreviews": false })).expect("another setting");
        assert!(settings_file().expect("a file").get(SETTING_KEY).is_none(), "a save while off doesn't add it");
        assert_eq!(Engine::at_start_in(true), Engine::Classic, "a settings file without the key");
    });
}

/// On, the next start reads kessel-term; off again, the next reads the
/// old path. Only what the next start reads changes.
#[test]
fn each_start_reads_the_setting_as_it_is_then() {
    crate::test_support::with_temp_home(|| {
        assert_eq!(Engine::from_setting(false), Engine::Classic);
        assert_eq!(Engine::from_setting(true), Engine::KesselTerm);
        let r = handle_set_in(true, Some("owner-token"), Some("true"));
        assert_eq!(r.status, "200 OK", "{}", r.body);
        assert_eq!(settings_file().expect("a file")[SETTING_KEY], json!(true));
        assert_eq!(Engine::at_start_in(true), Engine::KesselTerm);
        let r = handle_set_in(true, Some("owner-token"), Some("false"));
        assert_eq!(r.status, "200 OK", "{}", r.body);
        assert_eq!(Engine::at_start_in(true), Engine::Classic);
        assert!(settings_file().expect("a file").get(SETTING_KEY).is_none(), "off is unwritten again");
    });
}

/// The block each spawn door has where it starts the session: the engine
/// read once, and with it off the call the door always made.
const DOOR_BRANCH: &str = "match crate::terminal_engine::Engine::at_start() {
        crate::terminal_engine::Engine::Classic => DaemonPtySession::spawn(cfg),
        crate::terminal_engine::Engine::KesselTerm => crate::terminal_engine::spawn_on_kessel_term(cfg),
    }";

/// Both doors branch exactly once, right at the call: nothing between
/// the engine's read and `DaemonPtySession::spawn(cfg)` touches `cfg`, and
/// the off arm is the old call itself. So with the switch off the doors
/// start every session with the argv, env and actions they had before.
#[test]
fn both_doors_branch_once_at_the_call_and_off_is_the_old_call() {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for (f, before) in [("spawn.rs", "    let session = "), ("v2_spawn.rs", "    let spawned = ")] {
        let s = std::fs::read_to_string(src.join(f)).expect("the door's source");
        assert_eq!(s.matches(DOOR_BRANCH).count(), 1, "{f}: the branch, once");
        assert!(s.contains(&format!("{before}{DOOR_BRANCH}")), "{f}: the branch is the session's start");
        assert_eq!(s.matches("Engine::at_start()").count(), 1, "{f}: the engine is read once");
        assert_eq!(s.matches("DaemonPtySession::spawn(").count(), 1, "{f}: one call");
        let give = s.find("crate::agent_isolation::give(").expect("the isolation step");
        assert!(give < s.find(DOOR_BRANCH).expect("the branch"), "{f}: every step that builds cfg is before the branch");
    }
    let me = std::fs::read_to_string(src.join("terminal_engine.rs")).expect("this module");
    let path = me.split_once("pub fn spawn_on_kessel_term(").expect("the kessel-term path").1;
    let path = &path[..path.find("\n}\n").expect("its end")];
    // Both of its starts take the door's cfg as it came: the reason is read
    // from it, nothing is changed in it.
    assert_eq!(path.matches("DaemonPtySession::spawn(cfg)").count(), 1, "the classic start, cfg unchanged: {path}");
    assert_eq!(path.matches("DaemonPtySession::spawn_kessel(cfg)").count(), 1, "kessel-term's start, cfg unchanged: {path}");
    assert!(path.contains("kessel_fallback_reason(&cfg)"), "the reason is read before either: {path}");
    assert!(!path.contains("mut cfg") && !path.replace("cfg.session_id", "").contains("cfg."), "nothing in cfg is set here, only its id read for the log: {path}");
}

/// The read: any caller the dispatcher let through; `canChange` says
/// whether they may change it.
#[test]
fn the_read_says_the_switch_and_who_may_change_it() {
    crate::test_support::with_temp_home(|| {
        let r = handle_get_in(true, false, false);
        assert_eq!(r.status, "200 OK");
        assert_eq!(body(&r), json!({ "on": false, "available": true, "canChange": false, "note": NOTE, "identityNote": null }));
        assert_eq!(body(&handle_get_in(true, true, false))["canChange"], json!(true));
        assert_eq!(NOTE, format!("New terminals use the new engine; running ones keep theirs. {} Agent sessions keep the current engine for now.", k2_core::brand::PRODUCT_NAME));
    });
}

/// On a server that gives agents their own identity, the read says its
/// workspace terminals keep the current engine (they're isolated, so they
/// start on the classic path); without it, it says nothing more. A build
/// that can't reach the switch says neither. Bite: leave `identityNote` out.
#[test]
fn the_read_says_when_this_server_keeps_workspace_terminals_on_the_current_engine() {
    crate::test_support::with_temp_home(|| {
        let with = body(&handle_get_in(true, true, true));
        assert_eq!(with, json!({ "on": false, "available": true, "canChange": true, "note": NOTE, "identityNote": IDENTITY_NOTE }));
        assert_eq!(IDENTITY_NOTE, "On this server, terminals in a workspace keep the current engine for now: it gives each agent its own identity.");
        assert_eq!(body(&handle_get_in(true, true, false))["identityNote"], json!(null));
        assert_eq!(body(&handle_get_in(false, true, true))["identityNote"], json!(null), "no switch, no note");
        // The emergency off switch turns the identity off: no note.
        let _off = k2_core::test_env::EnvVar::set(k2_core::agent_cgroup::ENV_SWITCH, "0");
        assert_eq!(body(&handle_get(true))["identityNote"], json!(null));
        // The change answers with the same note as the read.
        assert_eq!(body(&handle_set(Some("owner-token"), Some("true")))["identityNote"], json!(null));
    });
}

/// The owner or an Admin changes it: saved, audited once per change, and a
/// change to what it is already writes nothing.
#[test]
fn the_owner_or_an_admin_changes_it_and_each_change_is_audited() {
    crate::test_support::with_temp_home(|| {
        // The agents' own identity off, whatever this box has: no identityNote.
        let _off = k2_core::test_env::EnvVar::set(k2_core::agent_cgroup::ENV_SWITCH, "0");
        let r = handle_set_in(true, Some("user:bea"), Some("true"));
        assert_eq!(r.status, "200 OK", "{}", r.body);
        assert_eq!(body(&r), json!({ "on": true, "available": true, "canChange": true, "note": NOTE, "identityNote": null, "changed": true }));
        assert_eq!(flips().len(), 1);
        assert_eq!(flips()[0]["outcome"], "on");
        let r = handle_set_in(true, Some("owner-token"), Some("true"));
        assert_eq!(body(&r)["changed"], json!(false));
        assert_eq!(flips().len(), 1, "no change, no audit line");
        let r = handle_set_in(true, Some("owner-token"), Some("false"));
        assert_eq!(body(&r), json!({ "on": false, "available": true, "canChange": true, "note": NOTE, "identityNote": null, "changed": true }));
        assert_eq!(flips().len(), 2);
        assert_eq!(flips()[1]["outcome"], "off");
    });
}

/// Anyone else is refused, a word other than true or false is a bad
/// request, and neither saves anything.
#[test]
fn a_refusal_or_a_bad_word_changes_nothing() {
    crate::test_support::with_temp_home(|| {
        let r = handle_set_in(true, None, Some("true"));
        assert_eq!(r.status, "403 Forbidden", "{}", r.body);
        assert_eq!(body(&r), json!({ "error": MANAGERS_ONLY, "code": "owner_or_admin_only" }));
        for bad in [None, Some(""), Some("on"), Some("1"), Some("TRUE")] {
            let r = handle_set_in(true, Some("owner-token"), bad);
            assert_eq!(r.status, "400 Bad Request", "{bad:?}: {}", r.body);
        }
        assert!(!k2_core::app_settings::load().kessel_term);
        assert!(flips().is_empty(), "nothing audited");
    });
}

/// A settings write never changes it, from the Owner either: this route
/// is the one way. A settings reset puts it back off.
#[test]
fn only_this_route_changes_it_and_a_reset_turns_it_off() {
    crate::test_support::with_temp_home(|| {
        for actor in [SettingsActor::Owner, SettingsActor::Admin, SettingsActor::Member] {
            let r = handle_settings_update(json!({ SETTING_KEY: true }).to_string().as_bytes(), actor);
            assert_eq!(r.status, "403 Forbidden", "{actor:?}: {}", r.body);
            assert!(r.body.contains(SET_PATH), "{}", r.body);
        }
        assert!(!k2_core::app_settings::load().kessel_term);
        handle_set_in(true, Some("owner-token"), Some("true"));
        assert!(k2_core::app_settings::load().kessel_term);
        let r = handle_settings_reset(SettingsActor::Owner);
        assert_eq!(r.status, "200 OK", "{}", r.body);
        assert!(!k2_core::app_settings::load().kessel_term, "a reset turns it off");
        assert_eq!(Engine::at_start_in(true), Engine::Classic);
    });
}

/// This build on macOS and Linux: kessel-term runs sessions, so the switch
/// can be reached. The read says available; the owner's change is saved and
/// the next start reads it. Bite: set `AVAILABLE` to false.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn in_this_build_the_switch_can_be_reached() {
    let available = AVAILABLE;
    assert!(available, "kessel-term runs sessions in this build");
    crate::test_support::with_temp_home(|| {
        let _off = k2_core::test_env::EnvVar::set(k2_core::agent_cgroup::ENV_SWITCH, "0");
        assert_eq!(body(&handle_get(true)), json!({ "on": false, "available": true, "canChange": true, "note": NOTE, "identityNote": null }));
        let r = handle_set(Some("owner-token"), Some("true"));
        assert_eq!(r.status, "200 OK", "{}", r.body);
        assert_eq!(body(&r)["on"], json!(true));
        assert_eq!(Engine::at_start(), Engine::KesselTerm, "the next start reads it");
        assert_eq!(flips().len(), 1, "audited");
        let r = handle_set(Some("owner-token"), Some("false"));
        assert_eq!(r.status, "200 OK", "{}", r.body);
        assert_eq!(Engine::at_start(), Engine::Classic);
    });
}

/// A build where kessel-term doesn't run sessions can't reach the switch:
/// the read says not available and off, every change the owner or an Admin
/// asks for is refused with its line (anyone else gets 403 first) and saves
/// and audits nothing, and a start
/// stays on the classic path even from a file that says `kesselTerm: true`.
#[test]
fn a_build_without_kessel_term_cannot_reach_the_switch() {
    crate::test_support::with_temp_home(|| {
        assert_eq!(body(&handle_get_in(false, true, true)), json!({ "on": false, "available": false, "canChange": false, "note": NOTE, "identityNote": null }));
        for (by, on) in [(Some("owner-token"), Some("true")), (Some("user:bea"), Some("false")), (Some("owner-token"), Some("x"))] {
            let r = handle_set_in(false, by, on);
            assert_eq!(r.status, "409 Conflict", "{by:?} {on:?}: {}", r.body);
            assert_eq!(body(&r), json!({ "error": NOT_IN_THIS_BUILD, "code": "not_in_this_build" }));
        }
        // Anyone else is refused as anyone else, before the build is said.
        let r = handle_set_in(false, None, Some("true"));
        assert_eq!(r.status, "403 Forbidden", "{}", r.body);
        assert_eq!(body(&r)["code"], "owner_or_admin_only");
        assert!(settings_file().is_none_or(|f| f.get(SETTING_KEY).is_none()), "nothing saved");
        assert!(flips().is_empty(), "nothing audited");
        // A file that says on (written by hand, or by a later build) is not read.
        handle_set_in(true, Some("owner-token"), Some("true"));
        assert!(k2_core::app_settings::load().kessel_term);
        assert_eq!(Engine::at_start_in(false), Engine::Classic, "every start stays on the classic path");
        assert_eq!(body(&handle_get_in(false, true, false))["on"], json!(false));
    });
}

/// Windows: kessel-term's ConPTY path is built but not yet run, so this
/// build can't reach the switch there.
#[cfg(windows)]
#[test]
fn on_windows_the_switch_is_not_in_this_build_yet() {
    let available = AVAILABLE;
    assert!(!available, "not on Windows until a real run proves it");
    crate::test_support::with_temp_home(|| {
        assert_eq!(body(&handle_get(true))["available"], json!(false));
        assert_eq!(handle_set(Some("owner-token"), Some("true")).status, "409 Conflict");
        assert_eq!(Engine::at_start(), Engine::Classic);
    });
}

fn cat_cfg() -> k2_core::terminal::DaemonPtyConfig {
    k2_core::terminal::DaemonPtyConfig {
        program: Some(k2_core::test_env::pty_idle_program("/bin/cat")),
        cwd: Some(std::env::temp_dir()),
        ..Default::default()
    }
}

/// The kessel-term path starts a plain session on kessel-term (a survivor
/// too, with k2-ptyd on or off), and a launch the door marked for the pane
/// whose plan isn't the pane (here no provider's program) as well. Bite:
/// fall back on the pane mark again.
#[cfg(unix)]
#[test]
fn the_kessel_path_takes_plain_sessions_and_hands_the_rest_to_the_classic_one() {
    crate::test_support::with_temp_home(|| {
        let plain = {
            let _ptyd = k2_core::test_env::EnvVar::set("K2_PTYD", "off");
            let s = spawn_on_kessel_term(k2_core::terminal::DaemonPtyConfig { survive: true, ..cat_cfg() }).expect("a plain session");
            let name = s.backend_name();
            s.kill();
            name
        };
        assert_eq!(plain, "kessel-term", "a survivor ptyd won't host is plain");
        // The door marks every workspace launch; the mark alone is no pane:
        // only a plan that starts the pane keeps the classic path
        // (k2-core's pane tests).
        let pane = k2_core::pane::launch::PaneLaunch { workspace_id: "ws-1".into(), identity_brief: None, first_prompt_line: None, env: Default::default() };
        let s = spawn_on_kessel_term(k2_core::terminal::DaemonPtyConfig { pane: Some(pane), ..cat_cfg() }).expect("a marked launch");
        assert_eq!(s.backend_name(), "kessel-term", "a pane mark with no pane plan: kessel-term");
        s.kill();
        let _ptyd = k2_core::test_env::EnvVar::set("K2_PTYD", "on");
        let s = spawn_on_kessel_term(k2_core::terminal::DaemonPtyConfig { survive: true, ..cat_cfg() }).expect("a survivor");
        assert_eq!(s.backend_name(), "kessel-term", "a survivor ptyd may host: kessel-term (on the host where it is up)");
        s.kill();
    });
}

/// An isolated session is never started on kessel-term (its fence and
/// cgroup start through the classic path's exec helper): whatever the
/// classic start makes of it here, kessel-term never sees it. Bite: drop
/// the isolation check in `kessel_fallback_reason`.
#[test]
fn an_isolated_session_never_starts_on_kessel_term() {
    crate::test_support::with_temp_home(|| {
        let iso = k2_core::agent_cgroup::SessionIsolation {
            ws: "ws-1".into(),
            identity: true,
            root_placed: false,
            fence: true,
            workspace: Some(std::env::temp_dir()),
            scope: None,
            secrets_dir: None,
            given: Default::default(),
            profile_reads: Vec::new(),
            start: None,
            record: false,
        };
        let _ptyd = k2_core::test_env::EnvVar::set("K2_PTYD", "off");
        match spawn_on_kessel_term(k2_core::terminal::DaemonPtyConfig { isolation: Some(iso), ..cat_cfg() }) {
            Ok(s) => {
                assert_ne!(s.backend_name(), "kessel-term");
                s.kill();
            }
            Err(e) => assert!(!e.to_string().contains("kessel-term"), "refused by the classic path, not kessel-term's: {e}"),
        }
    });
}
