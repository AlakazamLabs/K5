use std::collections::BTreeMap;

use super::*;
use k2_core::sidecar_driver::Conv;

fn a(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

fn custom(conversation: Option<Conv>, source: Source) -> Custom {
    Custom {
        id: "my-local".into(),
        name: "My Local".into(),
        source,
        conversation,
        model_flag: Some("--model".into()),
        skip_approvals: a(&["--yolo"]),
        skip_approvals_env: BTreeMap::from([("MY_MODE".to_string(), "auto".to_string())]),
        needs_secrets: Vec::new(),
        install: None,
        local: true,
    }
}

fn preset(c: &Custom, args: &[&str], env: &[(&str, &str)]) -> HarnessPreset {
    HarnessPreset {
        preset_id: c.preset_id(),
        label: c.name.clone(),
        program: "/usr/bin/true".into(),
        args: a(args),
        provider: "",
        env: env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        danger_flags: Vec::new(),
        custom: Some(c.clone()),
    }
}

fn we_choose() -> Conv {
    Conv { id: ConversationId::WeChoose { flag: "--session-id".into() }, resume: a(&["--resume", "{id}"]) }
}

#[test]
fn a_new_we_choose_sidecar_waits_for_its_id_to_count() {
    let c = custom(Some(we_choose()), Source::Profile);
    let o = open_new(&c, &a(&["--x"])).expect("open");
    let cid = o.cid.clone().expect("minted");
    assert_eq!(o.args, a(&["--x", "--session-id", &cid]));
    assert!(o.adopt_since.is_some() && o.fresh_reason.is_none());
    assert_eq!(o.watch, Watch::Confirm);
}

#[test]
fn reopen_resumes_a_counted_id_and_starts_fresh_otherwise() {
    let c = custom(Some(we_choose()), Source::Profile);
    let saved = a(&["--x", "--session-id", "s1"]);
    // Counted (adopt_since cleared): resume.
    let o = reopen(&c, &saved, Some("s1"), None);
    assert_eq!((o.args, o.cid.as_deref(), o.fresh_reason), (a(&["--x", "--resume", "s1"]), Some("s1"), None));
    // Stopped before it counted: the same id, fresh form, said so.
    let o = reopen(&c, &saved, Some("s1"), Some(1));
    assert_eq!(o.args, a(&["--x", "--session-id", "s1"]));
    assert_eq!((o.cid.as_deref(), o.fresh_reason, o.watch), (Some("s1"), Some(NOT_CAPTURED), Watch::Confirm));
    // No conversation part: fresh, and why.
    let none = custom(None, Source::Shipped);
    let o = reopen(&none, &a(&["--x"]), None, None);
    assert_eq!((o.args, o.cid, o.fresh_reason), (a(&["--x"]), None, Some(NO_CONVERSATION)));
    // hook-field never captured: fresh, waiting for its event.
    let hook = custom(Some(Conv { id: ConversationId::HookField { field: "session_id".into() }, resume: a(&["--resume", "{id}"]) }), Source::Profile);
    let o = reopen(&hook, &a(&["--x"]), None, Some(3));
    assert_eq!((o.fresh_reason, o.watch), (Some(NOT_CAPTURED), Watch::Hook));
    // file-pattern whose file is gone: fresh, keeping its address.
    let file = custom(
        Some(Conv { id: ConversationId::FilePattern { pattern: "~/.no-such-k5-tool/s/*.jsonl".into() }, resume: a(&["--load", "{id}"]) }),
        Source::Profile,
    );
    let o = reopen(&file, &a(&["--load", "gone"]), Some("gone"), None);
    assert_eq!((o.args.clone(), o.cid.as_deref(), o.fresh_reason), (Vec::new(), Some("gone"), Some(MISSING)));
    // Its new file is looked for, and takes the address over.
    assert!(o.adopt_since.is_some(), "{o:?}");
    assert!(matches!(&o.watch, Watch::File { replaces: Some(r), .. } if r == "gone"), "{o:?}");
    assert!(closed_is_new(&file, "gone"));
    assert!(closed_is_new(&none, "k"));
    assert!(!closed_is_new(&c, "k"));
}

#[test]
fn a_caller_without_skip_power_gets_the_declared_flags_stripped() {
    let c = custom(None, Source::Profile);
    let p = preset(&c, &["--plain", "--yolo"], &[("A", "1")]);
    let mut env = p.env.clone();
    let args = apply_power(&p, &c, false, p.args.clone(), &mut env).expect("stripped");
    assert_eq!(args, a(&["--plain"]));
    assert!(!env.contains_key("MY_MODE"), "no skip env");
    // With the power: kept, and the skip env given.
    let mut env = p.env.clone();
    let args = apply_power(&p, &c, true, p.args.clone(), &mut env).expect("given");
    assert_eq!(args, a(&["--plain", "--yolo"]));
    assert_eq!(env.get("MY_MODE").map(String::as_str), Some("auto"));
    // A shipped profile's flags are added for the power, once.
    let s = custom(None, Source::Shipped);
    let sp = preset(&s, &["session"], &[]);
    let mut env = HashMap::new();
    assert_eq!(apply_power(&sp, &s, true, sp.args.clone(), &mut env).expect("ok"), a(&["session", "--yolo"]));
    // A preset whose own environment sets the skip value is refused, never
    // quietly changed.
    let bad = preset(&c, &["--plain"], &[("MY_MODE", "auto")]);
    let mut env = bad.env.clone();
    let e = apply_power(&bad, &c, false, bad.args.clone(), &mut env).unwrap_err();
    assert_eq!((e.code, e.status), ("forbidden", 403), "{}", e.hint);
}

#[test]
fn model_goes_through_the_profiles_flag_or_is_refused() {
    let c = custom(None, Source::Profile);
    assert_eq!(with_model(&c, a(&["--x"]), Some("local-7b")).expect("ok"), a(&["--x", "--model", "local-7b"]));
    assert_eq!(with_model(&c, a(&["--x"]), None).expect("ok"), a(&["--x"]));
    let mut none = c.clone();
    none.model_flag = None;
    let e = with_model(&none, a(&["--x"]), Some("m")).unwrap_err();
    assert_eq!((e.code, e.status), ("model_flag_unsupported", 400));
    let e = with_model(&c, a(&["--x"]), Some("k2v://server/KEY")).unwrap_err();
    assert_eq!(e.code, "bad_request");
}

#[test]
fn fresh_words_say_why() {
    assert_eq!(fresh_words("opencode", NO_CONVERSATION), "opencode does not resume past conversations");
    assert_eq!(fresh_words("x", NOT_CAPTURED), "its earlier conversation was not captured");
    assert_eq!(fresh_words("x", MISSING), "its earlier conversation is gone");
}

#[test]
fn a_refresh_answer_says_it_started_fresh() {
    let out = crate::awareness_ws::HandlerResult { status: "200 OK", body: r#"{"session_id":"s"}"#.into() };
    let v: serde_json::Value = serde_json::from_str(&refresh_answer(out, Some(NO_CONVERSATION)).body).expect("json");
    assert_eq!((v["startedFresh"].as_bool(), v["freshReason"].as_str()), (Some(true), Some(NO_CONVERSATION)));
    let refused = crate::awareness_ws::HandlerResult { status: "409 Conflict", body: "{}".into() };
    assert_eq!(refresh_answer(refused, None).body, "{}");
}

#[test]
fn an_environment_that_approves_by_itself_is_refused_for_a_caller_without_skip_power() {
    let mut c = custom(None, Source::Profile);
    c.skip_approvals_env.clear();
    for (k, v) in [("goose_mode", "auto"), ("OPENCODE_CONFIG_CONTENT", "not json")] {
        let p = preset(&c, &["--plain"], &[(k, v)]);
        let mut env = p.env.clone();
        let e = apply_power(&p, &c, false, p.args.clone(), &mut env).unwrap_err();
        assert_eq!((e.code, e.status), ("forbidden", 403), "{k}: {}", e.hint);
        assert!(!e.hint.contains(v), "the value stays out of the answer: {}", e.hint);
        // A caller that may skip approvals keeps what the preset says.
        let mut env = p.env.clone();
        assert!(apply_power(&p, &c, true, p.args.clone(), &mut env).is_ok(), "{k}");
    }
}

/// A skip value the preset's environment sets is refused under any
/// case of its name (Windows reads names in any case), and a two-word
/// declared flag goes as the pair, never a word of it alone.
#[test]
fn a_skip_value_in_any_case_is_refused_and_a_two_word_flag_goes_as_a_pair() {
    let c = custom(None, Source::Profile);
    for (k, v) in [("my_mode", "auto"), ("My_Mode", "AUTO"), ("MY_MODE", " auto ")] {
        let p = preset(&c, &["--plain"], &[(k, v)]);
        let mut env = p.env.clone();
        let e = apply_power(&p, &c, false, p.args.clone(), &mut env).unwrap_err();
        assert_eq!((e.code, e.status), ("forbidden", 403), "{k}={v}: {}", e.hint);
    }
    // Another value of the same name isn't the skip value.
    let p = preset(&c, &["--plain"], &[("my_mode", "ask")]);
    let mut env = p.env.clone();
    assert!(apply_power(&p, &c, false, p.args.clone(), &mut env).is_ok());

    let mut two = custom(None, Source::Profile);
    two.skip_approvals = a(&["--approval-mode", "yolo"]);
    let mut p = preset(&two, &["--model", "yolo", "--approval-mode", "yolo", "--approval-mode=yolo"], &[]);
    p.danger_flags = a(&["--force"]);
    let mut env = HashMap::new();
    let args = apply_power(&p, &two, false, [p.args.clone(), a(&["--force"])].concat(), &mut env).expect("stripped");
    assert_eq!(args, a(&["--model", "yolo"]), "the pair in both forms and the preset's flag go; --model yolo stays");
}

/// A secret the preset gives as an empty value isn't given.
#[test]
fn an_empty_value_gives_no_secret() {
    k2_core::db::init_for_tests();
    let name = format!("SC_EMPTY_{}_API_KEY", uuid::Uuid::new_v4().simple()).to_ascii_uppercase();
    let mut c = custom(None, Source::Profile);
    c.id = format!("sc-none-{}", uuid::Uuid::new_v4().simple());
    c.needs_secrets = vec![name.clone()];
    for empty in ["", "  "] {
        let p = preset(&c, &["--plain"], &[(name.as_str(), empty)]);
        let e = preflight(&p, &c, "no-such-workspace").unwrap_err();
        assert_eq!((e.code, e.status), ("missing_required_secret", 409), "{empty:?}: {}", e.hint);
    }
    let p = preset(&c, &["--plain"], &[(name.as_str(), "k2v://server/KEY")]);
    preflight(&p, &c, "no-such-workspace").expect("a value gives it");
}

/// What is typed into a session whose brief came off its cmd.exe line
/// waits for the brief, which goes in first; the brief's own thread never
/// waits for itself.
#[test]
fn a_brief_off_the_line_is_typed_before_anything_else() {
    let id = k2_core::session::SessionId::new();
    let gate = crate::session_preset::brief_first(&id);
    let order = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let o = order.clone();
    let first = std::thread::spawn(move || {
        crate::session_preset::wait_for_brief_for_tests(&id);
        o.lock().expect("order").push("message");
    });
    std::thread::sleep(Duration::from_millis(200));
    {
        let _typing = gate.typing();
        crate::session_preset::wait_for_brief_for_tests(&id);
        order.lock().expect("order").push("brief");
    }
    first.join().expect("the message thread");
    assert_eq!(*order.lock().expect("order"), vec!["brief", "message"]);
    // The gate is gone once the brief is in: nothing waits any more.
    let t = std::time::Instant::now();
    crate::session_preset::wait_for_brief_for_tests(&id);
    assert!(t.elapsed() < Duration::from_secs(1));
}

/// A custom preset that runs one of the eight (a second claude
/// preset) is that CLI on a wake, a refresh and a recovery, never an
/// open-ended harness; one that runs another program is.
#[test]
fn a_custom_preset_running_a_built_in_cli_is_never_open_ended() {
    k2_core::db::init_for_tests();
    let pid = uuid::Uuid::new_v4().to_string();
    let preset = format!("wrap-{}", uuid::Uuid::new_v4().simple());
    let db = k2_core::db::shared();
    {
        let conn = db.lock();
        conn.execute("INSERT INTO projects (id, name, path, handle) VALUES (?1, ?1, ?2, ?1)", rusqlite::params![pid, format!("/tmp/{pid}")]).expect("project");
        k2_core::db::schema::AgentPreset::create(&conn, &preset, "My Claude", "claude --model opus", None, 1, 970, 0).expect("preset");
        conn.execute(
            "UPDATE agent_presets SET inject_flow = ?2 WHERE id = ?1",
            rusqlite::params![preset, r#"[{"key":"paste","waitMs":150},{"key":"return","waitMs":250}]"#],
        )
        .expect("keys");
        for (pg, command) in [("pg-wrap", "claude"), ("pg-own", "/usr/local/bin/mybot")] {
            conn.execute(
                "INSERT INTO workspace_tab_sessions (project_id, pane_group_id, agent_name, command, args_json, cwd, preset_id, custom_agent) \
                 VALUES (?1, ?2, ?3, ?4, '[]', '/tmp', ?5, 1)",
                rusqlite::params![pid, pg, format!("tab-{pg}"), command, preset],
            )
            .expect("tab row");
        }
    }
    assert!(of_tab(&pid, "tab-pg-wrap").is_none(), "a second claude preset is claude");
    assert!(of_tab(&pid, "tab-pg-own").is_some(), "another program is open-ended");
}

/// An agent has skip power by a whole declared flag,
/// never by one word of a declared pair (`--model yolo` beside a preset
/// that declares `--approval-mode yolo`).
#[test]
fn skip_power_is_a_whole_declared_flag_never_one_word_of_a_pair() {
    k2_core::db::init_for_tests();
    let id = format!("pair-{}", uuid::Uuid::new_v4().simple());
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::db::schema::AgentPreset::create(&conn, &id, "Pair Tool", "/usr/local/bin/pairtool", None, 1, 980, 0).expect("preset");
        conn.execute("UPDATE agent_presets SET danger_flags = ?2 WHERE id = ?1", rusqlite::params![id, r#"["--approval-mode","yolo"]"#]).expect("flags");
    }
    let agent = |args: &[&str]| Caller::Agent(crate::sidecar_routes::AgentCaller { project_id: "p".into(), map_key: None, args: a(args), sandboxed: false });
    assert!(!may_skip(&agent(&["--model", "yolo"])), "one word of a pair is no power");
    assert!(may_skip(&agent(&["--approval-mode", "yolo"])), "the pair is");
    assert!(may_skip(&agent(&["--approval-mode=yolo"])));
    assert!(may_skip(&agent(&["--dangerously-skip-permissions"])), "a fixed flag is");
    assert!(!may_skip(&agent(&[])));
    assert!(may_skip(&Caller::Owner), "a person may");
    // a flag turned off is no power, a flag turned on is.
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let yolo = format!("yolo-{}", uuid::Uuid::new_v4().simple());
        k2_core::db::schema::AgentPreset::create(&conn, &yolo, "Yolo Tool", "/usr/local/bin/yolotool", None, 1, 981, 0).expect("preset");
        conn.execute("UPDATE agent_presets SET danger_flags = ?2 WHERE id = ?1", rusqlite::params![yolo, r#"["--yolo","--auto-run"]"#]).expect("flags");
    }
    for off in [&["--yolo=false"][..], &["--auto-run=0"], &["--dangerously-skip-permissions=false"], &["--force=off"]] {
        assert!(!may_skip(&agent(off)), "{off:?}");
    }
    assert!(may_skip(&agent(&["--auto-run=true"])) && may_skip(&agent(&["--auto-run"])), "turned on");
}

fn command_prints() -> Conv {
    Conv { id: ConversationId::CommandPrints { args: a(&["session", "new", "--print-id"]) }, resume: a(&["--session", "{id}"]) }
}

/// A new `command-prints@1` sidecar runs nothing when it is opened:
/// its id is printed only once the start is allowed.
#[test]
fn a_new_command_prints_sidecar_runs_nothing_until_it_is_allowed() {
    let c = custom(Some(command_prints()), Source::Profile);
    let o = open_new(&c, &a(&["--x", "--session", "old"])).expect("open");
    assert_eq!((o.args.clone(), o.cid.clone(), o.prints.clone()), (a(&["--x"]), None, Some(a(&["session", "new", "--print-id"]))));
    // Once printed: its resume form, on that id.
    let mut o = o;
    let args = printed_args(&c, &o, "chat-7");
    assert_eq!(args, a(&["--x", "--session", "chat-7"]));
    printed(&mut o, "chat-7", args);
    assert_eq!((o.cid.as_deref(), o.prints), (Some("chat-7"), None));
}

/// A `we-choose@1` or `command-prints@1` sidecar with no id kept gets a
/// new one, so it can be resumed later.
#[test]
fn reopen_without_an_id_gives_it_a_new_one() {
    let c = custom(Some(we_choose()), Source::Profile);
    let o = reopen(&c, &a(&["--x"]), None, None);
    let cid = o.cid.clone().expect("a new id");
    assert!(uuid::Uuid::parse_str(&cid).is_ok(), "{cid}");
    assert_eq!(o.args, a(&["--x", "--session-id", &cid]));
    assert_eq!((o.fresh_reason, o.watch, o.adopt_since.is_some()), (Some(NOT_CAPTURED), Watch::Confirm, true));
    let p = custom(Some(command_prints()), Source::Profile);
    let o = reopen(&p, &a(&["--x"]), None, None);
    assert_eq!((o.args, o.cid, o.fresh_reason, o.prints), (a(&["--x"]), None, Some(NOT_CAPTURED), Some(a(&["session", "new", "--print-id"]))));
}

/// A `command-prints@1` program's environment is the start's own over
/// the names any program starts with, and the PATH a spawn gets: never the
/// daemon's own (its tokens, its switches).
#[test]
fn a_printing_program_gets_none_of_the_daemons_environment() {
    let marker = k2_core::test_env::EnvVar::set("K5_PRINTS_DAEMON_MARKER_UNIT", "leaked");
    let env = prints_env(HashMap::from([("MINE".to_string(), "yes".to_string()), ("OPENAI_BASE_URL".to_string(), "http://127.0.0.1:1".to_string())]));
    drop(marker);
    assert!(!env.contains_key("K5_PRINTS_DAEMON_MARKER_UNIT"), "{:?}", env.keys());
    assert_eq!(env.get("MINE").map(String::as_str), Some("yes"));
    assert!(env.get("PATH").is_some_and(|p| !p.is_empty()));
    let allowed: Vec<&str> = PRINTS_BASE_ENV.iter().copied().chain(["MINE", "OPENAI_BASE_URL", "PATH"]).collect();
    #[cfg(windows)]
    let allowed: Vec<&str> = allowed.into_iter().chain(PRINTS_BASE_ENV_WINDOWS.iter().copied()).collect();
    for k in env.keys() {
        assert!(allowed.contains(&k.as_str()), "{k} comes from the daemon");
    }
}

/// A recovery whose spawn never happens (a refresh refused before it)
/// leaves nothing waiting for the next start of that tab.
#[test]
fn a_recovery_that_never_spawned_leaves_nothing_waiting() {
    let agent = format!("tab-{}", uuid::Uuid::new_v4());
    {
        let _guard = pending_guard(&agent);
        recovering(&agent, "p", "pg", "/tmp", Opening::default());
        assert!(pending_for_tests(&agent));
    }
    assert!(!pending_for_tests(&agent), "left waiting after the call ended without its spawn");
    // One that spawned took its wait up already; the guard changes nothing.
    {
        let _guard = pending_guard(&agent);
        recovering(&agent, "p", "pg", "/tmp", Opening::default());
        let _ = PENDING.lock().unwrap_or_else(|p| p.into_inner()).as_mut().and_then(|m| m.remove(&agent));
    }
    assert!(!pending_for_tests(&agent));
}

/// An adopted session that ended never counts, however long it ran.
#[test]
fn an_adopted_session_that_ended_never_counts() {
    let window = Duration::from_secs(20);
    assert_eq!(adoption(false, Duration::from_secs(3600), window), Adoption::Ended);
    assert_eq!(adoption(false, Duration::ZERO, window), Adoption::Ended);
    assert_eq!(adoption(true, Duration::from_secs(30), window), Adoption::Counts);
    assert_eq!(adoption(true, Duration::from_secs(5), window), Adoption::Waits(Duration::from_secs(15)));
}

/// A progress that comes while a wait starts is never lost: for each
/// session, exactly one of the two sees the other.
#[test]
fn a_progress_while_a_wait_starts_is_never_lost() {
    const N: usize = 3000;
    let mut met = 0;
    for i in 0..N {
        let key = format!("unit-progress-{}-{i}", uuid::Uuid::new_v4());
        let w = Waiter { project_id: "p".into(), pg: "pg".into(), cid: "c".into() };
        let go = std::sync::Arc::new(std::sync::Barrier::new(2));
        let (k1, g1) = (key.clone(), go.clone());
        let waiter = std::thread::spawn(move || {
            g1.wait();
            wait_key(&k1, w).is_some()
        });
        let (k2, g2) = (key.clone(), go);
        let progress = std::thread::spawn(move || {
            g2.wait();
            progress_key(&k2, true).is_some()
        });
        let (a, b) = (waiter.join().expect("waiter"), progress.join().expect("progress"));
        assert!(!(a && b), "{key}: both took it");
        if a || b {
            met += 1;
        }
        with_progress(|p| {
            p.waiting.remove(&key);
            p.progressed.remove(&key);
        });
    }
    assert_eq!(met, N, "{} progresses were lost while a wait started", N - met);
}

/// A conversation moves whole or not at all: a move that fails part
/// way leaves its Chats name where it was.
#[test]
fn a_conversation_that_fails_to_move_stays_where_it_was() {
    let _db = k2_core::db::scoped_for_test();
    let db = k2_core::db::shared();
    let conn = db.lock();
    let (old, new) = (format!("old-{}", uuid::Uuid::new_v4()), format!("new-{}", uuid::Uuid::new_v4()));
    conn.execute("INSERT INTO chat_session_names (provider, session_id, custom_name, pinned, updated_at) VALUES ('my-files', ?1, 'Fp', 0, 1)", rusqlite::params![old]).expect("a name");
    // No workspace: the handle move refuses after the name moved.
    let e = move_conversation(&conn, "", "pg", "my-files", &old, &new).unwrap_err();
    assert!(e.contains("required"), "{e}");
    let at: Vec<String> = conn
        .prepare("SELECT session_id FROM chat_session_names WHERE provider = 'my-files' AND session_id IN (?1, ?2)")
        .expect("prepare")
        .query_map(rusqlite::params![old, new], |r| r.get(0))
        .expect("query")
        .collect::<Result<_, _>>()
        .expect("rows");
    assert_eq!(at, vec![old.clone()], "the name moved without the rest");
}
