use super::*;

/// A custom preset running the sample profile below, made in the test
/// database.
fn model(command: &str, profile: Option<serde_json::Value>) -> String {
    let id = format!("sp-{}", uuid::Uuid::new_v4().simple());
    k2_core::db_ops::presets_create_full(Some(&id), "My Model", command, None, None, None, None).expect("preset");
    if let Some(mut p) = profile {
        p["id"] = id.clone().into();
        let db = k2_core::db::shared();
        let conn = db.lock();
        let author = store::Author { by: "owner", origin: "person", workspace_id: None };
        let (rev, _) = store::save_draft(&conn, &p.to_string(), author).expect("draft");
        store::approve(&conn, &id, rev, "owner").expect("approve");
        store::use_for_preset(&conn, &id, &id, rev).expect("use");
    }
    id
}

fn profile() -> serde_json::Value {
    serde_json::json!({
        "format": 1, "id": "x", "name": "X", "program": { "find": ["sp-agent"] },
        "message": { "use": "keys@1", "steps": [["paste", 1], ["return", 2]] },
        "turns": [{ "use": "hook@1", "names": "claude" }],
    })
}

#[test]
fn a_sessions_start_is_kept_until_it_ends_and_survives_in_the_meta() {
    k2_core::db::init_for_tests();
    let id = model("x", Some(profile()));
    let key = format!("tab-{}", uuid::Uuid::new_v4());
    let started = Started::starting(&key, Some(&id));
    assert!(engine::is_agent_tab(&key), "its tab is an agent's");
    let mut meta = serde_json::Map::new();
    started.write_meta(&mut meta);
    let (a, b) = (SessionId::new(), SessionId::new());
    record_started(a, started);
    record(b, None);
    assert_eq!(of(&a).as_deref(), Some(id.as_str()));
    assert_eq!(turn_source(&a).as_deref(), Some("hook"), "the source its profile declares");
    assert_eq!((of(&b), turn_source(&b)), (None, None), "an explicit command has none");
    forget(&a);
    assert_eq!(of(&a), None);

    engine::set_agent_tab(&key, false);
    let back = Started::adopted(&key, &serde_json::Value::Object(meta));
    assert_eq!((back.preset_id.as_deref(), back.turn_source.as_deref()), (Some(id.as_str()), Some("hook")));
    assert_eq!(back.model.as_ref().and_then(|m| m.revision), Some(1));
    assert!(engine::is_agent_tab(&key), "and its tab is an agent's again");
    assert!(Started::adopted("tab-x", &serde_json::json!({})).preset_id.is_none(), "an older daemon's session");

    // The same tab now starts a plain command, and it runs.
    let plain = Started::starting(&key, None);
    record_started(SessionId::new(), plain);
    assert!(!engine::is_agent_tab(&key));
}

/// A start that never runs (refused, or its program failed) leaves the tab
/// as it was: a new tab isn't an agent's, and a live agent's tab stays one.
#[test]
fn a_start_that_never_runs_leaves_the_tab_as_it_was() {
    k2_core::db::init_for_tests();
    let id = model("x", Some(profile()));
    let new_tab = format!("tab-{}", uuid::Uuid::new_v4());
    {
        let _refused = Started::starting(&new_tab, Some(&id));
        assert!(engine::is_agent_tab(&new_tab), "while it starts");
    }
    assert!(!engine::is_agent_tab(&new_tab), "a refused start of a new tab");
    let live = format!("tab-{}", uuid::Uuid::new_v4());
    record_started(SessionId::new(), Started::starting(&live, Some(&id)));
    {
        let _refused = Started::starting(&live, None);
    }
    assert!(engine::is_agent_tab(&live), "a refused plain command under a live agent's tab");
}

#[test]
fn a_built_in_preset_and_a_terminal_only_one_make_no_agent_tab() {
    k2_core::db::init_for_tests();
    let built_in = k2_core::db_ops::presets_list().expect("presets").into_iter().find(|p| p.is_built_in == 1).expect("a built-in").id;
    let viewer = model("my-viewer", None);
    for id in [&built_in, &viewer] {
        let key = format!("tab-{}", uuid::Uuid::new_v4());
        let s = Started::starting(&key, Some(id));
        assert_eq!(s.preset_id.as_deref(), Some(id.as_str()));
        assert!(!engine::is_agent_tab(&key), "{id}");
        assert_eq!(s.turn_source, None);
    }
    assert!(Started::load(Some(&built_in), None).model.is_none(), "a built-in is never a custom model");
}

/// A built-in's brief and first message are what they were.
#[test]
fn a_session_of_a_known_cli_gets_the_brief_and_first_message_it_always_did() {
    let none = Started::default();
    for program in ["claude", "grok", "pi", "codex", "gemini", "cursor-agent", "agy", "hermes"] {
        let base = vec!["--x".to_string()];
        let (mut now, mut before) = (base.clone(), base.clone());
        none.add_brief(Some(program), &mut now, "brief");
        crate::cell_identity::splice_identity_brief(Some(program), &mut before, "brief");
        assert_eq!(now, before, "{program}");
        assert_eq!(
            none.with_first_message(program, &base, "hello"),
            k2_core::workspace::provider_launch_prompt::append_interactive_prompt(program, &base, "hello"),
            "{program}"
        );
    }
}

/// The names the profile checker refuses a plain value for are the ones the
/// preset's own environment check refuses.
#[test]
fn both_checks_call_the_same_names_secret() {
    for name in ["API_KEY", "x_api_key", "MY_TOKEN", "A_SECRET", "PASSWORDS", "DATABASE_URL", "X_DSN", "PATH", "TOKENS", "KEY", "HOME"] {
        assert_eq!(k2_core::models::profile::is_sensitive_name(name), k2_vault::delivery::is_sensitive_name(name), "{name}");
    }
}

/// Only a preset row's own environment counts as a person's on any start;
/// a profile's values under it never do, and a preset that is gone gives
/// none. A start with no preset keeps what it had.
#[test]
fn only_the_preset_rows_environment_is_a_persons() {
    k2_core::db::init_for_tests();
    let mut p = profile();
    p["launch"] = serde_json::json!({ "env": { "TOOL_MODE": "plain" } });
    let id = model("x", Some(p));
    k2_core::db_ops::presets_update_full(&id, None, None, None, None, None, None, Some(Some(r#"{"MY_SETTING":"mine"}"#)), None, None).expect("row env");
    let all: HashMap<String, String> = [("MY_SETTING", "mine"), ("TOOL_MODE", "plain")].into_iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    let mine: HashMap<String, String> = [("MY_SETTING".to_string(), "mine".to_string())].into();
    assert_eq!(persons_part(Some(&id), all.clone()), mine, "the row's own");
    assert_eq!(persons_part(None, all.clone()), all, "no preset");
    assert!(persons_part(Some("gone-preset"), all).is_empty(), "a preset that is gone");
    // What a start of it gets has both.
    let db = k2_core::db::shared();
    let (env, _) = engine::start_facts(&db.lock(), &id, None, None);
    assert_eq!(env.map(|e| e.len()), Some(2), "the start gets the profile's value too");
}

/// Only an added model's first message waits for its prompt: never a preset
/// a person made, whose program may draw none, nor a built-in or a command.
#[test]
fn only_an_added_model_waits_for_its_prompt() {
    k2_core::db::init_for_tests();
    let waits = |id: Option<&str>| Started::starting("not-a-tab", id).waited.is_some();
    assert!(waits(Some(&model("sp-agent", Some(profile())))), "an added model");
    assert!(!waits(Some(&model("board-keeper", None))), "a preset a person made");
    let built_in = k2_core::db_ops::presets_list().expect("presets").into_iter().find(|p| p.is_built_in == 1).expect("a built-in").id;
    assert!(!waits(Some(&built_in)) && !waits(None), "a built-in, a plain command");
}

/// The wait for a new model's prompt is taken once: another message goes
/// after it, never into a program still loading and never holding a lock
/// while it waits; the one waiting doesn't wait for itself; and a wait
/// nobody ends lets the others go on at their limit.
#[test]
fn the_prompt_wait_is_one_and_the_rest_go_after_it() {
    use std::time::{Duration, Instant};
    let wait = Arc::new(PromptWait::default());
    let first = wait.take(Duration::from_secs(5)).expect("the first takes it");
    assert!(wait.take(Duration::from_secs(5)).is_none(), "on its own thread it doesn't wait for itself");
    let (w2, order) = (wait.clone(), Arc::new(Mutex::new(Vec::new())));
    let o2 = order.clone();
    let second = std::thread::spawn(move || {
        let at = Instant::now();
        let mine = w2.take(Duration::from_secs(10));
        o2.lock().expect("order").push("second");
        (mine.is_none(), at.elapsed())
    });
    std::thread::sleep(Duration::from_millis(300));
    order.lock().expect("order").push("first typed");
    drop(first);
    let (none, waited) = second.join().expect("joined");
    assert!(none, "the wait is done: nobody waits again");
    assert!(waited >= Duration::from_millis(250), "it went after the first: {waited:?}");
    assert_eq!(*order.lock().expect("order"), ["first typed", "second"]);

    // Somebody else's wait that never ends holds nobody past the limit.
    let stuck = Arc::new(PromptWait::default());
    let s2 = stuck.clone();
    let held = std::thread::spawn(move || {
        let w = s2.take(Duration::from_secs(1));
        std::thread::sleep(Duration::from_secs(3));
        drop(w);
    });
    std::thread::sleep(Duration::from_millis(200));
    let at = Instant::now();
    assert!(stuck.take(Duration::from_millis(500)).is_none());
    assert!(at.elapsed() < Duration::from_secs(2), "bounded: {:?}", at.elapsed());
    held.join().expect("joined");
}

/// A shipped goose sidecar has no preset row. A refresh and a
/// restart's recovery bring its own environment back with it, so it keeps
/// asking before tool calls (GOOSE_MODE=approve), never the skip value,
/// and none of it counts as a person's.
#[test]
fn a_shipped_goose_tab_keeps_asking_after_a_refresh_or_a_recovery() {
    k2_core::db::init_for_tests();
    let mut r: crate::v2_spawn::SpawnRequest =
        serde_json::from_value(serde_json::json!({ "agent_name": "tab-goose", "cwd": "/tmp", "command": "goose" })).expect("request");
    r.preset_id = Some("shipped:goose".into());
    keep_env(&mut r);
    let env = r.env.as_ref().expect("its environment");
    assert_eq!(env.get("GOOSE_MODE").map(String::as_str), Some("approve"), "{env:?}");
    assert!(r.owner_env.is_empty(), "nothing of a shipped profile is a person's");
    // A caller's own value can't loosen it.
    let mut r: crate::v2_spawn::SpawnRequest =
        serde_json::from_value(serde_json::json!({ "agent_name": "tab-goose", "cwd": "/tmp", "command": "goose", "env": { "GOOSE_MODE": "auto" } })).expect("request");
    r.preset_id = Some("shipped:goose".into());
    keep_env(&mut r);
    assert_eq!(r.env.as_ref().and_then(|e| e.get("GOOSE_MODE")).map(String::as_str), Some("approve"));
}

/// Refreshing a shipped goose tab with nothing live
/// takes its preset from the tab's saved row, so it still gets
/// GOOSE_MODE=approve; and a lower-case goose_mode from the request never
/// stays beside it.
#[test]
fn a_dead_shipped_goose_tab_is_refreshed_with_its_own_environment() {
    k2_core::db::init_for_tests();
    let pid = uuid::Uuid::new_v4().to_string();
    let cwd = format!("/tmp/goose-{pid}");
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("INSERT INTO projects (id, name, path, handle) VALUES (?1, ?1, ?2, ?1)", rusqlite::params![pid, cwd]).expect("project");
        conn.execute(
            "INSERT INTO workspace_tab_sessions (project_id, pane_group_id, agent_name, command, args_json, cwd, preset_id, custom_agent) \
             VALUES (?1, 'pg-goose', 'tab-pg-goose', 'goose', '[\"session\"]', ?2, 'shipped:goose', 1)",
            rusqlite::params![pid, cwd],
        )
        .expect("tab row");
    }
    let preset = preset_for_refresh(None, "tab-pg-goose", &cwd);
    assert_eq!(preset.as_deref(), Some("shipped:goose"), "nothing live: the saved row says");
    assert_eq!(preset_for_refresh(Some("live-one".into()), "tab-pg-goose", &cwd).as_deref(), Some("live-one"), "a live session's own wins");
    let mut r: crate::v2_spawn::SpawnRequest = serde_json::from_value(
        serde_json::json!({ "agent_name": "tab-pg-goose", "cwd": cwd, "command": "goose", "env": { "goose_mode": "auto" } }),
    )
    .expect("request");
    r.preset_id = preset;
    keep_env(&mut r);
    let env = r.env.as_ref().expect("env");
    assert_eq!(env.get("GOOSE_MODE").map(String::as_str), Some("approve"), "{env:?}");
    assert!(!env.contains_key("goose_mode"), "no other spelling beside it: {env:?}");
}

/// A brief that came off a cmd.exe line and a wake into the same new
/// model never hold each other up. The wake waits for the brief before it
/// takes the prompt wait; the brief's typing takes the prompt wait at once
/// and goes in first. Taken the other way round, each waited for the other
/// until the prompt wait's 30 s limit.
#[test]
fn a_wake_waits_for_the_brief_before_it_takes_the_prompt_wait() {
    use std::time::{Duration, Instant};
    k2_core::db::init_for_tests();
    let id = model("sp-agent", Some(profile()));
    let sid = SessionId::new();
    record_started(sid, Started::starting("not-a-tab", Some(&id)));
    let gate = brief_first(&sid);
    // This thread types the brief.
    let typing = gate.typing();
    let order = Arc::new(Mutex::new(Vec::new()));
    let o = order.clone();
    let wake = std::thread::spawn(move || {
        // A wake's delivery: the prompt wait, then the typing gate.
        let (_, mine) = waiting_from(&sid);
        wait_for_brief(&sid);
        o.lock().expect("order").push("wake");
        mine.is_some()
    });
    std::thread::sleep(Duration::from_millis(300));
    let at = Instant::now();
    let (_, brief_wait) = waiting_from(&sid);
    let took = at.elapsed();
    assert!(took < Duration::from_secs(5), "the brief waited for the wake: {took:?}");
    assert!(brief_wait.is_some(), "the brief takes the prompt wait: it goes in first");
    order.lock().expect("order").push("brief");
    drop(brief_wait);
    drop(typing);
    let wake_waited = wake.join().expect("the wake thread");
    assert!(!wake_waited, "the wait was the brief's");
    assert_eq!(*order.lock().expect("order"), ["brief", "wake"]);
}

/// A model reading `folder`, run by `/usr/bin/true` (an installed program),
/// approved by `by`.
fn reader(folder: &str, by: &str) -> String {
    let id = format!("sp-{}", uuid::Uuid::new_v4().simple());
    k2_core::db_ops::presets_create_full(Some(&id), "Reader", "/usr/bin/true", None, None, None, None).expect("preset");
    let mut p = profile();
    p["id"] = id.clone().into();
    p["program"] = serde_json::json!({ "find": ["/usr/bin/true"] });
    p["reads"] = serde_json::json!([folder]);
    let db = k2_core::db::shared();
    let conn = db.lock();
    let author = store::Author { by: "agent:w", origin: "agent", workspace_id: None };
    let (rev, _) = store::save_draft(&conn, &p.to_string(), author).expect("draft");
    store::approve(&conn, &id, rev, by).expect("approve");
    store::use_for_preset(&conn, &id, &id, rev).expect("use");
    id
}

fn person(role: k2_core::connect_users::Role) -> String {
    let user = format!("spl{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    k2_core::connect_users::add_user(&user, "a password 12345").expect("add the login");
    k2_core::connect_users::set_role(&user, role).expect("its role");
    user
}

/// A model's own folders open to its fenced sessions only on the
/// Owner's yes to the very revision they run, as the login store has it
/// now: never on an Admin's (whoever else reads the same folder), and no
/// more once that Owner is made an Admin, disabled or removed.
#[test]
fn a_models_folders_open_only_on_an_owners_yes_that_still_stands() {
    use k2_core::connect_users::{self as cu, Role};
    // The login store and the home are this test's own: another test's
    // temp home never moves them while it runs.
    let _home = k2_core::test_env::TempHome::new();
    k2_core::db::init_for_tests();
    let name = format!(".config/sp{}", &uuid::Uuid::new_v4().simple().to_string()[..10]);
    let folder = format!("~/{name}");
    let want = vec![k2_core::paths::home_dir().expect("home").join(&name)];
    let reads = |id: &str, revision: Option<i64>| owner_approved_reads(&Started::load(Some(id), revision));

    // The owner token's yes opens it, though no other model reads it.
    let by_owner = reader(&folder, "owner");
    assert_eq!(reads(&by_owner, None), want);
    // An Admin's yes opens nothing, though the Owner allowed another model
    // reading the same folder.
    let admin = person(Role::Admin);
    assert_eq!(reads(&reader(&folder, &format!("login:{admin}")), None), Vec::<std::path::PathBuf>::new(), "an Admin's yes");
    assert_eq!(reads(&reader(&folder, "agent:w"), None), Vec::<std::path::PathBuf>::new(), "an agent's name");

    // An Owner login's yes, while that login is an Owner.
    let owner = person(Role::Owner);
    let id = reader(&folder, &format!("login:{owner}"));
    assert_eq!(reads(&id, None), want);
    cu::set_role(&owner, Role::Admin).expect("made an Admin");
    assert_eq!(reads(&id, None), Vec::<std::path::PathBuf>::new(), "an Owner made an Admin");
    cu::set_role(&owner, Role::Owner).expect("an Owner again");
    assert_eq!(reads(&id, None), want);
    cu::set_disabled(&owner, true).expect("disabled");
    assert_eq!(reads(&id, None), Vec::<std::path::PathBuf>::new(), "a disabled Owner");
    cu::set_disabled(&owner, false).expect("enabled");
    assert_eq!(reads(&id, None), want);
    cu::remove_user(&owner).expect("removed");
    assert_eq!(reads(&id, None), Vec::<std::path::PathBuf>::new(), "a removed Owner");

    // Only an approved revision: one a newer yes retired opens nothing.
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let text = store::get(&conn, &by_owner, 1).expect("read").expect("there").text;
        let mut v: serde_json::Value = serde_json::from_str(&text).expect("json");
        v["name"] = "Reader 2".into();
        let (rev, _) = store::save_draft(&conn, &v.to_string(), store::Author { by: "owner", origin: "person", workspace_id: None }).expect("draft");
        assert_eq!(rev, 2);
        store::approve(&conn, &by_owner, rev, "owner").expect("approve");
    }
    assert_eq!(reads(&by_owner, Some(1)), Vec::<std::path::PathBuf>::new(), "a retired revision");
    assert_eq!(reads(&by_owner, Some(2)), want);
}
