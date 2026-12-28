use crate::connect_users::add_user;
use crate::db::{scoped_for_test, shared};
use crate::stash_sync::{pull, push};
use crate::tunnel::test_support::with_temp_home;
use serde_json::{json, Value};

const NOW: i64 = 1_760_000_000_000;
const PW: &str = "password123";

fn message(n: u32, text: &str) -> Value {
    json!({
        "v": 1, "id": format!("00000000-0000-4000-8000-{n:012x}"), "text": text, "attachments": [], "quotes": [],
        "source": {"server_id": "x.k2.dev", "server_label": null, "user": "mel", "agent": null, "agent_name": null},
        "created_at": NOW, "updated_at": NOW, "deleted_at": null
    })
}

fn save(person: &str, n: u32, text: &str) {
    let r = push(&shared().lock(), person, "laptop", &[message(n, text)], NOW).expect("push");
    assert_eq!(r.applied, 1, "{:?}", r.rejected.iter().map(|x| x.reason).collect::<Vec<_>>());
}

fn saved(person: &str) -> Vec<String> {
    let p = pull(&shared().lock(), person, None, None, NOW).expect("pull");
    p.changes.iter().map(|r| r.body["text"].as_str().expect("text").to_string()).collect()
}

/// Each login has its own saved messages, and adding a name that is taken
/// changes nothing.
#[test]
fn a_login_has_its_own_saved_messages() {
    with_temp_home(|| {
        let _db = scoped_for_test();
        add_user("mel", PW).expect("mel");
        save("mel", 1, "mel's");
        add_user("bo", PW).expect("bo");
        assert_eq!((saved("mel"), saved("bo")), (vec!["mel's".to_string()], vec![]));
        assert!(add_user("Mel", PW).expect_err("taken").contains("already exists"));
        assert_eq!(saved("mel"), ["mel's"]);
    });
}
