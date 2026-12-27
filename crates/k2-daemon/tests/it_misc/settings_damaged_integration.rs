//! While this server's settings file is damaged, a save from afar is refused
//! and the owner can put it right from there: over the tunnel, signed in,
//! with nothing but the routes the window uses.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use k2_core::app_settings::CANT_SAVE;
use k2_core::connect_users::{self, Role};
use k2_daemon::test_harness;
use serde_json::{json, Value};

const OWNER_TOKEN: &str = "owner-token-settings-damaged-1";
const DAMAGED: &str = r#"{"airgap": true, "defaultAg"#;

/// `POST path` over the tunnel, signed in as `session`.
fn post(port: u16, path: &str, session: &str, body: &Value) -> (u16, Value) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    s.set_read_timeout(Some(Duration::from_secs(20))).expect("timeout");
    let body = body.to_string();
    write!(
        s,
        "POST {path} HTTP/1.1\r\nHost: oona.example.com\r\nAuthorization: Bearer {session}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .expect("send");
    let mut raw = String::new();
    s.read_to_string(&mut raw).expect("an answer");
    let (head, body) = raw.split_once("\r\n\r\n").expect("head and body");
    let status = head.split_whitespace().nth(1).and_then(|n| n.parse().ok()).expect("a status");
    (status, serde_json::from_str(body).unwrap_or_else(|e| panic!("not JSON ({e}): {raw}")))
}

fn signed_in(name: &str, role: Role) -> String {
    connect_users::add_user(name, "password123").expect("add");
    connect_users::set_role(name, role).expect("role");
    connect_users::create_session(name)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_owner_puts_damaged_settings_right_from_afar() {
    let _home = k2_core::test_env::TempHome::new();
    let _ = k2_core::db::init_for_tests();
    let (owner, admin, member) = (signed_in("oona", Role::Owner), signed_in("ada", Role::Admin), signed_in("mel", Role::Member));
    let d = test_harness::start(OWNER_TOKEN).await;
    let file = k2_core::paths::k2_home().join("settings.json");
    std::fs::write(&file, DAMAGED).expect("damage it");
    let as_it_was = |when: &str| assert_eq!(std::fs::read_to_string(&file).expect("read"), DAMAGED, "{when}");
    let change = json!({ "sidebarCollapsed": true });

    // Anybody but the owner: it can't be saved, and not a word of the file.
    for (who, session) in [("a Member", &member), ("an Admin", &admin)] {
        let (status, v) = post(d.tunnel_port, "/cli/settings/update", session, &change);
        assert_eq!((status, &v["error"]), (400, &json!(CANT_SAVE)), "{who}: {v}");
        let (status, _) = post(d.tunnel_port, "/cli/settings/reset", session, &json!({}));
        assert_eq!(status, 403, "{who} can't reset");
        as_it_was(who);
    }

    // The owner hears what is wrong and what to do.
    let (status, v) = post(d.tunnel_port, "/cli/settings/update", &owner, &change);
    let said = v["error"].as_str().unwrap_or_default().to_string();
    assert_eq!(status, 400, "{v}");
    for part in ["is damaged", file.to_str().expect("path"), "Reset all settings", "settings.json.damaged-1"] {
        assert!(said.contains(part), "{part:?} in {said}");
    }
    as_it_was("the owner's refused save");

    // And does it from there: the damaged file is kept, saves work again.
    let (status, v) = post(d.tunnel_port, "/cli/settings/reset", &owner, &json!({}));
    assert_eq!((status, &v["damagedSettingsKeptAs"]), (200, &json!("settings.json.damaged-1")), "{v}");
    assert_eq!(std::fs::read_to_string(file.with_file_name("settings.json.damaged-1")).expect("kept"), DAMAGED);
    let (status, v) = post(d.tunnel_port, "/cli/settings/update", &member, &change);
    assert_eq!((status, &v["sidebarCollapsed"]), (200, &json!(true)), "{v}");
    let (status, v) = post(d.tunnel_port, "/cli/settings/reset", &owner, &json!({}));
    assert_eq!((status, v.get("damagedSettingsKeptAs")), (200, None), "nothing to keep: {v}");
}
