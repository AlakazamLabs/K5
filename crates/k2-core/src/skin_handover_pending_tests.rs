//! What was given while one agent led the App ends when it changes hands:
//! unused links, and rooms opened to test logins. Both ways.

use super::*;
use crate::skin::invites::{activate, consume, mint, Consume, PURPOSE_INVITE, PURPOSE_OWNER_RESET, PURPOSE_RESET};
use crate::skin::*;

const SVC: &str = "5d5d5d5d-1111-4222-8333-444444444444";
const OTHER: &str = "6e6e6e6e-1111-4222-8333-444444444444";
const NEW_PASSWORD: &str = "chosen-by-the-person-1";

fn room() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// Somebody the owner added: a box login, and a login on each of `apps`.
fn person(name: &str, apps: &[&str]) -> String {
    let p = add_principal(name).expect("person");
    for app in apps {
        create_grant(&SkinGrantWrite {
            subject_kind: "principal".into(),
            subject_id: p.id.clone(),
            kind: "app".into(),
            target_id: (*app).into(),
            role: None,
            scope: Some("[]".into()),
            created_by: Some("owner-token".into()),
        })
        .expect("grant");
    }
    p.id
}

/// A link that works, tied to `ws` when it is used.
fn link(pid: &str, app: &str, purpose: &str, ws: Option<&str>) -> String {
    let m = mint(pid, app, purpose, 3600, None, false, ws.map(|w| (w, ties::REASON_INVITE)), "agent:sales").expect("link");
    activate(&m.id).unwrap().expect("its clock runs");
    m.token
}

fn works(token: &str) -> bool {
    consume(token, NEW_PASSWORD).expect("asked") == Consume::Ok
}

/// A test login of the App whose role names `own` and `extra`, made by the
/// agent of `own`, with `extra` opened to it.
fn test_login(name: &str, own: &str, extra: &str) -> String {
    let mut p = RoomPolicy::new();
    for r in [own, extra] {
        p.insert(r.to_string(), vec![CAP_THREAD_READ.to_string()]);
    }
    let role = create_role_for_app(&format!("{name}-role"), &p, Some(SVC)).unwrap();
    let pid = add_principal_for_app(name, None, SVC, Some(&role.id), "agent:sales").unwrap().id;
    creators::stamp(&pid, own).unwrap();
    creators::tie(&pid, own, "agent:sales", ties::REASON_CREATED).unwrap();
    test_guests::record(&pid, SVC, own, "agent:sales", now_secs() + 3600).unwrap();
    test_guests::open_rooms(&pid, SVC, &role.id, &[extra.to_string()], "owner").unwrap();
    assert_eq!(opened(&pid), [extra], "open before the handover");
    pid
}

/// The rooms opened to a login, as its tie sees them.
fn opened(pid: &str) -> Vec<String> {
    ties::get(pid).unwrap().expect("tied").rooms_ok.into_iter().map(|(_, room)| room).collect()
}

fn hand_over(a: &str, b: &str) -> Ended {
    apply_guests(SVC, a, b, &[], "ho-1", false).expect("handover").ended
}

#[test]
fn unused_links_of_the_app_stop_working() {
    let _home = crate::test_env::TempHome::new();
    let (a, b) = (room(), room());
    let (ann, bo, cy) = (person("ann", &[SVC]), person("bo", &[SVC]), person("cy", &[SVC, OTHER]));
    let invite = link(&ann, SVC, PURPOSE_INVITE, Some(&a));
    let reset = link(&bo, SVC, PURPOSE_RESET, Some(&a));
    let elsewhere = link(&cy, OTHER, PURPOSE_RESET, Some(&a));

    let ended = hand_over(&a, &b);
    assert_eq!(ended.links, [("ann".to_string(), "invite".to_string()), ("bo".to_string(), "reset".to_string())]);
    assert_eq!(ended.links_voided, 2);
    assert!(!serde_json::to_string(&ended).unwrap().contains("ann"), "stored with the handover: the number, no names");
    for (pid, token) in [(&ann, &invite), (&bo, &reset)] {
        assert!(!works(token));
        assert_eq!(ties::get(pid).unwrap(), None, "tied to nobody");
    }
    assert!(!verify_principal_password("ann", NEW_PASSWORD));
    assert!(works(&elsewhere), "another App's link is not this one's");
    assert!(works(&link(&bo, SVC, PURPOSE_RESET, Some(&b))), "a new one works");
}

#[test]
fn the_owners_own_reset_link_stays_and_ended_ones_arent_counted() {
    let _home = crate::test_env::TempHome::new();
    let (a, b) = (room(), room());
    let ann = person("ann", &[SVC]);
    let used = link(&ann, SVC, PURPOSE_RESET, None);
    assert!(works(&used));
    let owners = link(&ann, SVC, PURPOSE_OWNER_RESET, None);
    let bo = person("bo", &[SVC]);
    link(&bo, SVC, PURPOSE_RESET, None);
    with_conn(|c| c.execute("UPDATE app_user_invites SET expires_at = 1 WHERE principal_id = ?1", params![bo]).map_err(|e| e.to_string())).unwrap();
    assert_eq!(hand_over(&a, &b), Ended::default());
    assert!(works(&owners));
}

/// Links that a re-tied login loses are told too.
#[test]
fn links_of_a_login_the_agent_made_are_counted() {
    let _home = crate::test_env::TempHome::new();
    let (a, b) = (room(), room());
    let pid = add_principal_for_app("dee", None, SVC, None, "agent:sales").unwrap().id;
    creators::stamp(&pid, &a).unwrap();
    creators::tie(&pid, &a, "agent:sales", ties::REASON_CREATED).unwrap();
    let token = link(&pid, SVC, PURPOSE_INVITE, Some(&a));
    assert_eq!(hand_over(&a, &b).links, [("dee".to_string(), "invite".to_string())]);
    assert!(!works(&token));
}

#[test]
fn undo_ends_what_was_sent_meanwhile_and_brings_nothing_back() {
    let _home = crate::test_env::TempHome::new();
    let (a, b, extra) = (room(), room(), room());
    let (ann, bo) = (person("ann", &[SVC]), person("bo", &[SVC]));
    let before = link(&ann, SVC, PURPOSE_RESET, Some(&a));
    let tester = test_login("tess", &a, &extra);
    hand_over(&a, &b);
    let meanwhile = link(&bo, SVC, PURPOSE_RESET, Some(&b));
    let role = list_grants().unwrap().into_iter().find(|g| g.subject_id == tester).unwrap().role_id.unwrap();
    test_guests::open_rooms(&tester, SVC, &role, &[extra.clone()], "owner").unwrap();
    assert_eq!(opened(&tester), [extra.as_str()]);

    let ended = undo_guests(SVC, &a, &b, "ho-1").unwrap().ended;
    assert_eq!(ended.links, [("bo".to_string(), "reset".to_string())]);
    assert_eq!(ended.test_guests, ["tess"]);
    assert!(!works(&before) && !works(&meanwhile));
    assert_eq!(ties::get(&tester).unwrap().unwrap().workspace_id, a, "with the first agent again");
    assert!(opened(&tester).is_empty(), "neither the first approval nor the second");
}

#[test]
fn rooms_opened_to_a_test_login_close() {
    let _home = crate::test_env::TempHome::new();
    let (a, b, extra) = (room(), room(), room());
    let tester = test_login("tess", &a, &extra);
    let ended = hand_over(&a, &b);
    assert_eq!((ended.test_guests, ended.test_rooms_closed), (vec!["tess".to_string()], 1));
    assert_eq!(ties::get(&tester).unwrap().unwrap().workspace_id, b, "it changed hands");
    assert!(opened(&tester).is_empty());
}

/// Released before the handover, tied by the new agent after it: the old
/// approval doesn't wait there.
#[test]
fn a_test_login_tied_again_later_finds_nothing_open() {
    let _home = crate::test_env::TempHome::new();
    let (a, b, extra) = (room(), room(), room());
    let tester = test_login("tess", &a, &extra);
    with_conn(|c| c.execute("DELETE FROM principal_agent_ties WHERE principal_id = ?1", params![tester]).map_err(|e| e.to_string())).unwrap();
    hand_over(&a, &b);
    creators::tie(&tester, &b, "agent:ops", ties::REASON_CREATED).unwrap();
    assert!(opened(&tester).is_empty());
}

#[test]
fn a_refused_handover_ends_nothing() {
    let _home = crate::test_env::TempHome::new();
    let (a, b, extra) = (room(), room(), room());
    let token = link(&person("ann", &[SVC]), SVC, PURPOSE_RESET, Some(&a));
    let tester = test_login("tess", &a, &extra);
    let mut p = RoomPolicy::new();
    for r in [&a, &b] {
        p.insert(r.clone(), vec![CAP_FILES_READ.to_string()]);
    }
    let r = create_role_for_app("both", &p, Some(SVC)).unwrap();
    paths::set_role_room_paths(&r.id, &a, &RoomPathScope { read: vec!["jobs".into()], ..Default::default() }).unwrap();
    assert!(apply_guests(SVC, &a, &b, &[], "ho-1", false).is_err());
    assert_eq!(opened(&tester), [extra.as_str()]);
    assert!(works(&token));
}
