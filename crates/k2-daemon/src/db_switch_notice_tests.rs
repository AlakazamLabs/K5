//! The database switch's one notice: to the owners, once per server, only
//! when an agent had the switch on, naming those agents.

use super::*;
use serde_json::json;

fn workspace(name: &str, access: &str) {
    let h = k2_core::db::shared();
    let c = h.lock();
    let id = uuid::Uuid::new_v4().to_string();
    c.execute(
        "INSERT INTO projects (id, name, path, handle, db_agent_access) VALUES (?1, ?2, ?3, ?2, ?4)",
        rusqlite::params![id, name, format!("/tmp/{id}"), access],
    )
    .expect("a workspace");
}

fn notices() -> Vec<k2_core::feedback::FeedbackItem> {
    k2_core::feedback::list_for_project(k2_core::db::AUDIT_SENTINEL_IDS[0], &k2_core::feedback::ListFilter::All)
        .expect("tickets")
        .into_iter()
        .filter(|i| i.title == NOTICE_TITLE)
        .collect()
}

#[test]
fn the_owner_hears_once_which_agents_have_the_switch_on() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    workspace("ledger", "write");
    workspace("notes", "off");
    workspace("reports", "read");
    assert!(!notify(), "a server that never saved a setting has nothing to mark");
    assert!(notices().is_empty());
    k2_core::app_settings::update(json!({})).expect("a settings file");
    assert!(notify(), "the first start after the update files it");
    let n = notices();
    assert_eq!(n.len(), 1, "one notice");
    let body = n[0].body.clone().expect("a body");
    assert!(body.contains("It is on for: ledger.") && !body.contains("notes") && !body.contains("reports"), "{body}");
    assert!(body.contains("tables, data, logins, their rights and passwords") && body.contains("Permissions \u{2192} Database"), "{body}");
    assert!(!notify(), "never again");
    assert_eq!(notices().len(), 1);
}

#[test]
fn a_server_with_the_switch_off_everywhere_gets_none_later_either() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    workspace("notes", "off");
    k2_core::app_settings::update(json!({})).expect("a settings file");
    assert!(!notify(), "nobody had it on");
    workspace("ledger", "write");
    assert!(!notify(), "turned on after the update: the card already said what it allows");
    assert!(notices().is_empty());
}
