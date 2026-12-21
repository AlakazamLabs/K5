//! Which settings a card may change, who answers, and what it says.

use std::collections::BTreeSet;

use k2_core::app_settings::{self, AppSettings};
use k2_core::pane::settings::PaneSettings;
use k2_core::permission::request::RequestState;
use serde::de::{self, Visitor};
use serde_json::json;

use super::super::actions::request_once;
use super::super::said::tests::*;
use super::super::store;
use super::*;
use crate::settings_routes::{handle_settings_update, SettingsActor, OWNER_ONLY_KEYS, REMOTE_ACCESS_KEYS};

const GROUPS: &[(&str, &[&str])] = &[
    ("agents", AGENTS),
    ("doors", DOORS),
    ("card system", CARD_SYSTEM),
    ("card readers", CARD_READERS),
    ("sign-in", SIGN_IN),
    ("sent to", SENT_TO),
    ("refused", REFUSED),
    ("ordinary", ORDINARY),
];

/// Reads a struct's own field names, as its JSON spells them.
struct Fields<'a>(&'a mut BTreeSet<String>);

impl<'de> de::Deserializer<'de> for Fields<'_> {
    type Error = de::value::Error;
    fn deserialize_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Self::Error> {
        Err(de::Error::custom("not a struct"))
    }
    fn deserialize_struct<V: Visitor<'de>>(self, _: &'static str, fields: &'static [&'static str], _: V) -> Result<V::Value, Self::Error> {
        self.0.extend(fields.iter().map(|f| f.to_string()));
        Err(de::Error::custom("read"))
    }
    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf option unit
        unit_struct newtype_struct seq tuple tuple_struct map enum identifier ignored_any
    }
}

/// The settings' own fields, as their JSON spells them. The pane's settings
/// are flattened in, and serde names no fields for a struct that has such a
/// part: the pane's come from its own struct, the rest from the source.
fn own_fields() -> BTreeSet<String> {
    let mut keys = BTreeSet::new();
    let read = <PaneSettings as serde::Deserialize>::deserialize(Fields(&mut keys)).expect_err("only its fields are read");
    assert_eq!(read.to_string(), "read");
    let source = include_str!("../../../k2-core/src/app_settings.rs").replace("\r\n", "\n");
    let fields = source.split_once("pub struct AppSettings {\n").expect("the settings").1.split_once("\n}").expect("their end").0;
    let mut serde = String::new();
    for line in fields.lines().map(str::trim) {
        if line.starts_with("#[serde(") {
            serde.push_str(line);
        }
        let Some((name, _)) = line.strip_prefix("pub ").and_then(|l| l.split_once(':')) else { continue };
        let said = std::mem::take(&mut serde);
        if said.contains("flatten") {
            continue;
        }
        let renamed = said.split_once("rename = \"").and_then(|(_, r)| r.split_once('"')).map(|(r, _)| r.to_string());
        keys.insert(renamed.unwrap_or_else(|| {
            let mut words = name.split('_');
            let first = words.next().unwrap_or_default().to_string();
            words.fold(first, |said, w| format!("{said}{}{}", w[..1].to_uppercase(), &w[1..]))
        }));
    }
    let stored = serde_json::to_value(AppSettings::default()).expect("the settings");
    for key in stored.as_object().expect("an object").keys() {
        assert!(keys.contains(key), "{key} is stored, and not among the fields read here");
    }
    keys
}

/// Every key `/cli/settings/update` reads: the settings' own fields, the
/// keys its handler gates, and the ones it reads by name.
fn every_key() -> BTreeSet<String> {
    let mut keys = own_fields();
    assert!(keys.len() > 100 && keys.contains("apiEnabled"), "the settings' fields: {keys:?}");
    keys.extend(OWNER_ONLY_KEYS.iter().chain(REMOTE_ACCESS_KEYS).chain(app_settings::ADMIN_AGENTS_KEYS).map(|k| k.to_string()));
    keys.insert(crate::cross_brand_clients::CONFIRM_KEY.to_string());
    let handler = include_str!("../settings_routes.rs");
    keys.extend(handler.split("partial.get(\"").skip(1).filter_map(|rest| rest.split('"').next()).map(str::to_string));
    keys
}

/// A new setting is put in a group, so it is said whether a card may change
/// it and who answers.
#[test]
fn every_setting_is_in_exactly_one_group() {
    let keys = every_key();
    for key in &keys {
        let of: Vec<&str> = GROUPS.iter().flat_map(|(name, g)| g.iter().filter(|k| *k == key).map(|_| *name)).collect();
        assert_eq!(of.len(), 1, "{key} is in {of:?}: put it in exactly one group of setting_cards.rs");
    }
    for (name, group) in GROUPS {
        for key in *group {
            assert!(keys.contains(*key) || *key == "projects", "{key} ({name}) is no setting the route reads");
        }
    }
}

/// The settings with a card of their own words have them, and no others.
#[test]
fn the_page_words_are_for_the_two_card_groups() {
    let words: BTreeSet<&str> = page_words().as_object().expect("an object").keys().map(String::as_str).collect();
    let want: BTreeSet<&str> = AGENTS.iter().chain(DOORS).copied().chain([APP_DOOR]).chain(POSTAL.iter().map(|(_, key)| *key)).collect();
    assert_eq!(words, want);
    for key in want {
        assert!(page_words()[key]["label"].as_str().is_some_and(|l| !l.is_empty()), "{key}");
    }
}

/// What the route refuses from an Owner is what the group says.
#[test]
fn a_refused_setting_is_refused_from_an_owner_too() {
    let _w = world();
    for key in REFUSED {
        let r = handle_settings_update(json!({ *key: {} }).to_string().as_bytes(), SettingsActor::Owner);
        assert_ne!(r.status, "200 OK", "{key}: {}", r.body);
    }
}

async fn each_door(w: &World, body: &Value) -> [(&'static str, Value); 2] {
    both_doors(&w.ws, ROUTE, "", &body.to_string()).await
}

/// Each group's answer, at both doors.
#[tokio::test]
async fn each_group_gets_its_answer() {
    let w = world();
    for key in AGENTS.iter().chain(DOORS) {
        let owner = DOORS.contains(key) || OWNER_ONLY_KEYS.contains(key);
        for (door, v) in each_door(&w, &json!({ *key: true })).await {
            assert_eq!(v["action"], request_once::ACTION, "{door} {key}: {v}");
            assert_eq!(v["approvers"], if owner { "owner" } else { "owner or admin" }, "{door} {key}: {v}");
        }
    }
    for key in CARD_SYSTEM.iter().chain(CARD_READERS).chain(SIGN_IN).chain(SENT_TO).chain(REFUSED) {
        for (door, v) in each_door(&w, &json!({ *key: true })).await {
            assert_eq!(v["never"], true, "{door} {key}: {v}");
        }
        // Beside a setting that has a card, too.
        for (door, v) in each_door(&w, &json!({ "agentHooks": false, *key: true })).await {
            assert_eq!(v["never"], true, "{door} {key} beside another: {v}");
        }
    }
    for (door, v) in each_door(&w, &json!({ "noSuchSetting": true })).await {
        assert!(v["never"] == true && v["hint"].as_str().is_some_and(|h| h.contains("no setting called noSuchSetting")), "{door}: {v}");
    }
}

/// An Owner answers where the route takes the setting from an Owner alone.
#[tokio::test]
async fn an_owner_s_setting_asks_an_owner() {
    let w = world();
    for (body, approvers) in [
        (json!({"computePreview": true}), "owner"),
        (json!({"setupChecklist": true}), "owner or admin"),
        (json!({"setupChecklist": false}), "owner"),
        (json!({"orgChart": true}), "owner or admin"),
        (json!({"orgChart": true, "computePreview": true}), "owner"),
        (json!({"mailOauthGmailClientId": "mine.apps.googleusercontent.com"}), "owner"),
        (json!({"mailOauthMicrosoftClientId": "11111111-2222-3333-4444-555555555555"}), "owner"),
        (json!({"mailOauthMicrosoftTenant": "consumers"}), "owner"),
    ] {
        for (door, v) in each_door(&w, &body).await {
            assert_eq!(v["approvers"], approvers, "{door} {body}: {v}");
        }
    }
}

/// The settings `write` changes, by key.
fn written(write: impl FnOnce() -> crate::cli_response::CliResponse) -> BTreeSet<String> {
    let now = || serde_json::to_value(app_settings::load()).expect("json");
    let before = now();
    let r = write();
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let after = now();
    after.as_object().expect("an object").iter().filter(|(k, v)| before[k.as_str()] != **v).map(|(k, _)| k.clone()).collect()
}

/// The same setting asks the same person, whichever route changes it.
#[tokio::test]
async fn another_route_to_a_setting_asks_the_same_person() {
    use crate::remote_session_routes::{handle_disable, handle_enable};
    let w = world();
    let mut seen: std::collections::BTreeMap<&str, BTreeSet<String>> = Default::default();
    let mut saw = |path: &'static str, wrote: BTreeSet<String>| seen.entry(path).or_default().extend(wrote);
    saw("/cli/remote-session/enable", written(handle_enable));
    saw("/cli/remote-session/disable", written(handle_disable));
    for (path, keys) in OTHER_ROUTES {
        assert_eq!(seen.remove(path), Some(keys.iter().map(|k| k.to_string()).collect()), "{path} writes these settings");
        assert!(keys.iter().all(|k| DOORS.contains(k)), "{path}");
        for (door, v) in both_doors(&w.ws, path, "", "{}").await {
            assert_eq!((&v["action"], &v["approvers"]), (&json!(request_once::ACTION), &json!("owner")), "{door} {path}: {v}");
        }
    }
    assert!(seen.is_empty(), "{seen:?}");
}

/// An id that can't go on a card says where a person sets it, and the route
/// that writes its secret too has no card.
#[tokio::test]
async fn a_mail_app_id_kept_off_cards_names_its_place() {
    let w = world();
    let id = format!("123456789012-{}.apps.googleusercontent.com", "ab1".repeat(10));
    for (door, v) in each_door(&w, &json!({ "mailOauthGmailClientId": id })).await {
        assert!(v["requestable"] == false && v["hint"].as_str().is_some_and(|h| h.contains("owner sets it in Settings")), "{door}: {v}");
    }
    for (path, body) in [("set", json!({"provider": "gmail", "clientId": "abc", "clientSecret": "x"})), ("set", json!({"provider": "microsoft", "tenant": "consumers"})), ("clear", json!({"provider": "gmail"}))] {
        for (door, v) in both_doors(&w.ws, &format!("/cli/mail/oauth-config/{path}"), "", &body.to_string()).await {
            assert_eq!(v["never"], true, "{door} {path} {body}: {v}");
        }
    }
}

/// The sign-in door of every App here is an Owner's, and its card says from
/// what to what; one App's own is its route's.
#[tokio::test]
async fn the_door_of_every_app_asks_an_owner() {
    const SET: &str = "/cli/app/auth/set";
    let w = world();
    let _reset = NoRunner;
    let runs = recording_runner();
    for body in [json!({"door": "on"}), json!({"door": true, "app": ""})] {
        for (door, v) in both_doors(&w.ws, SET, "", &body.to_string()).await {
            assert_eq!((&v["action"], &v["approvers"]), (&json!(request_once::ACTION), &json!("owner")), "{door} {body}: {v}");
        }
        let said = words(&changes(SET, Some(&body)));
        assert!(said.contains("own sign-in page\" from Off to On"), "{body}: {said}");
    }
    for (door, v) in both_doors(&w.ws, SET, "", &json!({"door": "on", "app": "jobs"}).to_string()).await {
        assert_eq!(v["approvers"], "owner or admin", "{door}: {v}");
    }
    let card = ask(&w.ws, &over_socket(&w.ws, SET, "", &json!({"door": "on"}).to_string()));
    k2_core::skin::auth_door::set_box_on(true, "owner").expect("on");
    let a = allow(&w.ws, &card);
    assert!(runs.borrow().is_empty(), "nothing runs once it is on: {a}");
    assert_eq!(row_of(&card).state, RequestState::Stale);
}

/// What the card says changes.
fn what(w: &World, card: &Value) -> String {
    let view = k2_core::overlay::card_action(&w.ws.conv, card["card"].as_str().expect("card")).expect("db").expect("action").view.expect("view");
    let item = if view["items"].is_array() { &view["items"][0] } else { &view };
    item["whatChanges"].as_str().unwrap_or_else(|| panic!("what changes: {view}")).to_string()
}

fn asks(w: &World, body: &Value) -> Value {
    ask(&w.ws, &over_socket(&w.ws, ROUTE, "", &body.to_string()))
}

fn row_of(card: &Value) -> k2_core::permission::request::PermissionRequest {
    store::get_by_display_id(card["id"].as_str().expect("id")).expect("db").expect("the request")
}

/// The card names the setting in the settings page's words, from what to what.
#[test]
fn a_setting_s_card_says_from_what_to_what() {
    let w = world();
    app_settings::update(json!({"connectLoginIngress": "off", "terminal": {"fontSize": 12}})).expect("set");
    let edge = format!("from Off to Only at its {} address", k2_core::tunnel::names::box_zone());
    for (body, says) in [
        (json!({"apiEnabled": true}), "\"Public API\" from Off to On".to_string()),
        (json!({"connectLoginIngress": "edge"}), format!("\"Password sign-in from the internet\" {edge}")),
        (json!({"bootStatusPublic": "ghost"}), "\"Hide this server's details from the internet\" from Off to On".to_string()),
        (json!({"mailAgentSend": "approval"}), "from Off to Approval".to_string()),
        (json!({"mailOauthMicrosoftTenant": "consumers"}), "(whose accounts may sign in to mail)\" from not set to \"consumers\"".to_string()),
        (json!({"airgap": false}), "\"Air-gap mode\" stays Off".to_string()),
        (json!({"terminal": {"fontSize": 14}}), "\"terminal.fontSize\" from 12 to 14".to_string()),
    ] {
        let said = words(&changes(ROUTE, Some(&body)));
        assert!(said.contains(&says) && said.contains("change the server setting"), "{body}: {said}");
    }
    let body = json!({"apiEnabled": true});
    let said = what(&w, &asks(&w, &body));
    assert!(said.contains(&words(&changes(ROUTE, Some(&body)))), "{said}");
}

/// A value reads as the write stores it, however it is spelled, and an unset
/// mode as what it means.
#[test]
fn a_value_reads_as_it_is_stored() {
    let _w = world();
    let says = |path: &str, body: Value| words(&changes(path, Some(&body)));
    app_settings::update(json!({"bootStatusPublic": "ghost"})).expect("set");
    assert!(says(ROUTE, json!({"bootStatusPublic": null})).ends_with("from On to Off"));
    assert!(says(ROUTE, json!({"bootStatusPublic": " COMPAT "})).ends_with("from On to Off"));
    assert!(says(ROUTE, json!({"connectLoginIngress": "ANY"})).ends_with("to From any app"));
    assert!(says(ROUTE, json!({"connectLoginIngress": "anyone"})).ends_with("to \"anyone\""), "no mode: as it was sent");
    let stored = app_settings::update(json!({"connectLoginIngress": " Any "})).expect("set");
    assert_eq!(stored.connect_login_ingress, "any");
    assert!(says(ROUTE, json!({"connectLoginIngress": "ANY"})).ends_with("stays From any app"));
    assert!(says(ROUTE, json!({"activeFocusGroupId": ""})).ends_with("stays not set"), "nothing and an empty text are both unset");
}

/// The other routes say from what to what too, and don't run once it
/// changed.
#[test]
fn another_route_s_card_says_what_it_changes() {
    let w = world();
    let _reset = NoRunner;
    let runs = recording_runner();
    let says = |path: &str, body: Value| words(&changes(path, Some(&body)));
    let sessions = page_words()["remoteSessionsEnabled"]["label"].as_str().expect("a label");
    assert_eq!(says("/cli/remote-session/disable", json!({})), format!("change the server setting \"{sessions}\" stays Off"));
    let card = ask(&w.ws, &over_socket(&w.ws, "/cli/remote-session/enable", "", "{}"));
    assert!(what(&w, &card).contains(&format!("\"{sessions}\" from Off to On")));
    app_settings::update(json!({"remoteSessionsEnabled": true})).expect("set");
    let a = allow(&w.ws, &card);
    assert!(runs.borrow().is_empty(), "nothing runs: {a}");
    assert_eq!(row_of(&card).state, RequestState::Stale);
}

/// Several settings at once: each is named, and the strictest decides.
#[test]
fn a_card_names_every_setting_and_the_strictest_decides() {
    let w = world();
    let card = asks(&w, &json!({"orgChart": true, "agentHooks": false, "listenLan": true}));
    let said = what(&w, &card);
    for says in ["change 3 server settings", "\"orgChart\" from ", "\"Keep status hooks in the agent tools' own settings\" from On to Off", "\"Reachable on the local network\" from Off to On"] {
        assert!(said.contains(says), "{says}: {said}");
    }
    assert_eq!(row_of(&card).floor, "owner");
    assert!(card_words(&w.ws, &card).contains("Only an Owner can allow this"));
    let card = asks(&w, &json!({"orgChart": true, "agentHooks": false}));
    assert_eq!(row_of(&card).floor, "admin");
}

/// Nothing runs once a setting has another value than the card shows.
#[test]
fn a_setting_changed_since_the_card_stops_the_run() {
    let w = world();
    let _reset = NoRunner;
    let runs = recording_runner();
    let body = json!({"connectLoginIngress": "any", "agentHooks": false});
    let card = asks(&w, &body);
    app_settings::update(json!({"connectLoginIngress": "off"})).expect("set");
    let a = allow(&w.ws, &card);
    assert!(runs.borrow().is_empty(), "nothing runs: {a}");
    let row = row_of(&card);
    assert_eq!(row.state, RequestState::Stale, "{row:?}");
    assert!(row.result_message.as_deref().unwrap_or_default().contains("has another value than when it was asked"), "{row:?}");
    // Asked again it shows the value now, and runs.
    let card = asks(&w, &body);
    assert!(what(&w, &card).contains("from Off to From any app"));
    // Another setting may change meanwhile.
    app_settings::update(json!({"apiEnabled": true})).expect("set");
    let a = allow(&w.ws, &card);
    assert_eq!(runs.borrow().len(), 1, "{a}");
}

/// Turning Postal off, or who may accept, is an Owner's card that says from
/// what to what; turning it on has its own card.
#[tokio::test]
async fn postal_s_settings_have_a_card_but_not_for_turning_it_on() {
    const SETTINGS: &str = "/cli/postal/settings";
    let w = world();
    app_settings::update(json!({"postalEnabled": true})).expect("set");
    for body in [json!({"enabled": false}), json!({"adminsMayAccept": true}), json!({"enabled": false, "adminsMayAccept": true})] {
        for (door, v) in both_doors(&w.ws, SETTINGS, "", &body.to_string()).await {
            assert_eq!((&v["action"], &v["approvers"]), (&json!(request_once::ACTION), &json!("owner")), "{door} {body}: {v}");
        }
    }
    let said = words(&changes(SETTINGS, Some(&json!({"enabled": false, "adminsMayAccept": true}))));
    assert!(said.contains("\"Let agents have friends on other machines\" from On to Off") && said.contains("\"Admins may accept friend requests\" from Off to On"), "{said}");
    for body in [json!({"enabled": true}), json!({"enabled": true, "adminsMayAccept": true}), json!({"link": true}), json!({"enabled": false, "link": true})] {
        for (door, v) in both_doors(&w.ws, SETTINGS, "", &body.to_string()).await {
            assert_eq!(v["never"], true, "{door} {body}: {v}");
        }
    }
}
