use super::*;

fn a_run(owner: &str) -> (String, String, String) {
    let id = uuid::Uuid::new_v4().simple().to_string();
    let (token, addr) = (format!("{PREFIX}{}", uuid::Uuid::new_v4().simple()), format!("test-{}", &id[..6]));
    let run = Run { owner: owner.into(), model: "m".into(), token: token.clone(), addr: addr.clone(), lines: vec!["Works".into()], said: vec![], done: None, ended: None };
    runs().get_or_insert_with(HashMap::new).insert(id.clone(), run);
    (id, token, addr)
}

fn status(r: &CliResponse) -> &str {
    &r.status[..3]
}

/// What runs inside a test can say its answer, and nothing else on this
/// server hears it.
#[test]
fn a_tests_passport_opens_nothing() {
    // The passports and the sign-ins it must not be are files of the home.
    let _home = k2_core::test_env::TempHome::new();
    let (id, token, addr) = a_run("ws");
    let bearer = Some(token.as_str());
    assert!(takes("", bearer) && takes(&format!("token={token}"), None));
    assert!(!takes("", Some("sid.secret")) && !takes("", None));
    assert!(crate::session_token::validate_hook(&token).is_none(), "it is no session's passport");
    assert_eq!(crate::caller_who::who_from_tcp("", bearer, "owner"), crate::caller_who::Who::Invalid);

    let post = |path: &str, body: &str| answer(path, true, "", bearer, body.as_bytes());
    assert_eq!(status(&post("/cli/thread/post", &format!("addr={addr}&text=42&from=x"))), "200");
    assert_eq!(with_run(&id, |r| r.said.clone()), Some(vec!["42".to_string()]));
    for (path, body) in [
        ("/cli/thread/post", "addr=somebody&text=hi"),
        ("/cli/workspace/msg", "workspace=other&text=hi"),
        ("/cli/vault/get", "{}"),
        ("/cli/models/run", r#"{"args":["list"]}"#),
        ("/cli/presets/create", "{}"),
        ("/cli/hook/event", "{}"),
    ] {
        assert_eq!(status(&post(path, body)), "403", "{path}");
    }
    assert_eq!(status(&answer("/cli/settings/get", false, "", bearer, b"")), "403");
    assert_eq!(with_run(&id, |r| r.said.len()), Some(1));
    assert_eq!(status(&answer("/cli/thread/post", true, "", Some("model-test.made-up"), format!("addr={addr}&text=x").as_bytes())), "403");

    with_run(&id, |r| r.done = Some(Tested { level: Level::Threads, works: true, at: 0, lines: vec![], program_sha256: None, chat_only: false }));
    assert_eq!(status(&post("/cli/thread/post", &format!("addr={addr}&text=late"))), "403", "when the test is over, so is its token");
}

#[test]
fn a_test_is_followed_by_who_started_it() {
    let (id, ..) = a_run("ws-a");
    assert_eq!(follow(&id, "ws-a", 0, Duration::ZERO).map(|f| f.0), Some(vec!["Works".to_string()]));
    assert_eq!(follow(&id, "ws-a", 1, Duration::ZERO).map(|f| f.0.len()), Some(0));
    assert!(follow(&id, "ws-b", 0, Duration::ZERO).is_none());
    assert!(follow("nothing", "ws-a", 0, Duration::ZERO).is_none());
}

#[test]
fn the_model_server_is_read_from_the_command() {
    use k2_core::models::{local, shipped};
    let server = local::Server { kind: local::Kind::Ollama, url: "http://127.0.0.1:11434".into(), version: None, models: vec![], memory: None };
    let llm = local::Model { name: "qwen3:8b".into(), tools: Some(true), context: Some(40960), context_max: None, size: None };
    for s in shipped::all().iter().filter(|s| s.takes_local()) {
        let file = s.local("x", &server, &llm, 16_384).expect("local").to_string();
        let p = k2_core::models::parse(&file).expect("good").profile;
        assert_eq!(endpoint(&p), Some(("http://127.0.0.1:11434".into(), "qwen3:8b".into())), "{}", s.id);
        let own = k2_core::models::parse(&s.file("x").to_string()).expect("good").profile;
        assert_eq!(endpoint(&own), None, "{} with its own LLM", s.id);
    }
}

#[test]
fn a_question_before_a_command_is_told_from_an_answer() {
    let rows = |s: &str| s.lines().map(str::to_string).collect::<Vec<_>>();
    assert!(asks_before_running(&rows("Allow this command to run?\n 1. Yes, allow once\n 2. No")));
    assert!(asks_before_running(&rows("run this command: k5 thread\n [y/n]")));
    assert!(!asks_before_running(&rows("> What is 17 plus 25?\n42\n> ")));
}

#[test]
fn an_answer_on_the_screen_is_not_an_unsent_message() {
    let rows = |r: &[&str]| r.iter().map(|r| r.to_string()).collect::<Vec<_>>();
    let typed = "> [from a-person] [thread:test-42c50a] What is 17 plus 25? Answer with the number.";
    assert!(lies_unsent(&rows(&["A tool", typed, ""])), "only typed");
    assert!(lies_unsent(&rows(&[typed, "1,420 tokens, 42% of its room"])), "a count is no answer");
    assert!(!lies_unsent(&rows(&["A tool", typed, "42", ">"])), "it answered in its terminal");
    assert!(shows_answer(&rows(&["The answer is **42**."])));
    assert!(!shows_answer(&rows(&[typed, "1,420 tokens"])), "an address and a token count are no answer");
    assert!(!lies_unsent(&rows(&[typed, "Allow this command to run?", "  1. Yes, allow once", "  2. No"])), "it asks");
}

/// A test gets the key its own workspace was given, under the name the
/// program reads it by. Another workspace's is never used, and a missing one
/// is named.
#[test]
fn a_test_gets_its_own_workspaces_key_and_never_anothers() {
    use k2_vault::{Actor, Delivery, Kind, Namespace, PutRequest, Scope, SecretBytes, SecretStore};
    let _home = k2_core::test_env::TempHome::new();
    let vault = crate::vault::ensure_test_vault();
    let name = format!("KEY_{}", uuid::Uuid::new_v4().simple().to_string()[..10].to_ascii_uppercase());
    let (mine, theirs) = (uuid::Uuid::new_v4().to_string(), uuid::Uuid::new_v4().to_string());
    let save = |ws: &str, name: &str, value: &str| {
        let mut r = PutRequest::new(Namespace::User, Scope::workspace(ws), name, Kind::ApiKey);
        r.default_delivery = Some(Delivery::Env);
        r.delivery_ceiling = Some(Delivery::Env);
        vault.put(r, SecretBytes::from_slice(value.as_bytes()), &Actor::Owner).expect("put");
    };
    let sid = || uuid::Uuid::new_v4().to_string();
    let names = vec![name.clone()];

    save(&theirs, &name, "k2test-theirs");
    assert_eq!(keys_for(&mine, &sid(), &names), Err(name.clone()), "another workspace's key isn't this one's");
    assert_eq!(keys_for("", &sid(), &names), Err(name.clone()), "no workspace, no key");

    save(&mine, &name, "k2test-mine");
    save(&mine, &format!("{name}_OTHER"), "k2test-other");
    let got = keys_for(&mine, &sid(), &names).expect("its own");
    assert_eq!(got, HashMap::from([(name.clone(), "k2test-mine".to_string())]), "that one and nothing else");
    assert_eq!(keys_for(&mine, &sid(), &[]), Ok(HashMap::new()));
}

#[test]
fn a_key_is_kept_off_the_screen_and_a_refused_one_is_told() {
    let keys = vec!["sk-or-v1-0123456789abcdef".to_string()];
    for row in ["key sk-or-v1-0123456789abcdef here", "Incorrect API key provided: sk-o****cdef.", "(sk-o...cdef)"] {
        let shown = hide(row, &keys);
        assert!(shown.contains("[key]") && !shown.contains("sk-o") && !shown.contains("cdef"), "{row}: {shown}");
    }
    assert_eq!(hide("plain words ... and dots", &keys), "plain words ... and dots");

    let rows = |r: &str| vec!["A tool".to_string(), r.to_string()];
    for r in ["[API Error: 401 User not found.]", "Incorrect API key provided", "HTTP 401: Unauthorized"] {
        assert!(key_refused(&rows(r)), "{r}");
    }
    for r in ["> [from a-person] [thread:test-401abc] What is 17 plus 25?", "401 tokens used", "Connection refused"] {
        assert!(!key_refused(&rows(r)), "{r}");
    }
}

/// A key runs on from one row of the screen to the next, and what it said
/// in a Thread is its own text: neither shows a key.
#[test]
fn a_key_is_kept_off_a_wrapped_screen_and_off_what_it_said() {
    let key = "sk-or-v1-0123456789abcdef".to_string();
    let keys = vec![key.clone()];
    let rows = vec!["Using key sk-or-v1-01234".to_string(), "56789abcdef for this run".to_string(), "next".to_string()];
    let shown = hide_rows(&rows, &keys).join("\n");
    assert!(!shown.contains("01234") && !shown.contains("56789abcdef") && shown.contains("[key]") && shown.contains("for this run"), "{shown}");

    let s = Subject { id: "x".into(), revision: 1, runs_hash: String::new(), profile: k2_core::models::parse(&k2_core::models::settings::new_file("x", "X", "qwen", &[]).to_string()).expect("a profile").profile };
    let mut t = Test::new("no-such-run", &s, Place { workspace_id: String::new(), folder: "/".into() }, Duration::from_secs(1));
    t.keys = keys;
    t.works("It answers in a Thread", format!("after 2 s, but it said {key:?} to 17 plus 25"));
    t.fails("It answers", format!("it ran thread with {key}"), Some(format!("unset {key}")));
    let kept = serde_json::to_string(&t.tested()).expect("json");
    assert!(!kept.contains("0123456789") && kept.contains("[key]"), "{kept}");
}

/// What a test started ends with it, however it left the tree: a process
/// that carries the test's address in its environment is ended too.
#[cfg(unix)]
#[test]
fn what_a_test_started_ends_even_when_it_left_the_tree() {
    let addr = format!("test-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
    // The shell starts a sleep in the background and leaves: the sleep's
    // parent is no longer anything of the test's.
    let out = std::process::Command::new("sh").args(["-c", "sleep 60 >/dev/null 2>&1 & echo $!"]).env(MARK, &addr).output().expect("sh");
    let pid: i32 = String::from_utf8_lossy(&out.stdout).trim().parse().expect("a pid");
    // SAFETY: asks after one process, sends nothing.
    let alive = |p: i32| unsafe { libc::kill(p, 0) } == 0 && !std::fs::read_to_string(format!("/proc/{p}/stat")).is_ok_and(|s| s.contains(") Z "));
    let at = std::time::Instant::now();
    while crate::vault::server_refs::process_env_has(pid as i64, MARK, addr.as_bytes()) != Some(true) && at.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(alive(pid), "it outlived its shell");
    end_marked(&addr);
    let at = std::time::Instant::now();
    while alive(pid) && at.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!alive(pid), "ended by its mark");
}

/// Nothing starts for a retired agent, a test of its model neither: the
/// refusal is the one every other start gives.
#[test]
fn a_retired_agents_test_does_not_start() {
    use k2_core::agent_retirement as ar;
    let _home = k2_core::test_env::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let id = uuid::Uuid::new_v4().to_string();
    let folder = format!("/tmp/pc-mt-{id}");
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("INSERT INTO projects (id, name, path, handle) VALUES (?1, 'gone', ?2, ?1)", rusqlite::params![id, folder]).expect("a workspace");
        let r = ar::Retirement { project_id: id.clone(), retired_at: 1, retired_by: "owner-token".into(), door: "owner-token".into(), note: "ask ops".into(), successor: String::new() };
        ar::set(&conn, &r, &[]).expect("retired");
    }
    let s = Subject { id: "x".into(), revision: 1, runs_hash: String::new(), profile: k2_core::models::parse(&k2_core::models::settings::new_file("x", "X", "qwen", &[]).to_string()).expect("a profile").profile };
    let mut t = Test::new("no-such-run", &s, Place { workspace_id: id, folder }, Duration::from_secs(1));
    let why = t.spawn(Vec::new()).expect_err("refused");
    assert!(why.contains("ask ops") && t.live.is_none(), "{why}");
}

/// A draft whose LLM can't hold what it is told is named before the test,
/// with both numbers; one that can, or that asks for the room itself, isn't.
#[test]
fn an_llm_too_small_for_what_it_is_told_is_named() {
    let dir = k2_core::test_env::short_tmp(format!("ts-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]));
    std::fs::create_dir_all(&dir).expect("a folder");
    let folder = dir.to_string_lossy().into_owned();
    let server = local::Server { kind: local::Kind::Ollama, url: "http://127.0.0.1:11434".into(), version: None, models: vec![], memory: None };
    let llm = |context: Option<u64>| local::Model { name: "x:9b".into(), tools: Some(true), context, context_max: Some(262_144), size: None };
    let why = |program: &str, context: Option<u64>| {
        let s = k2_core::models::shipped::find(program).expect("shipped");
        let p = k2_core::models::parse(&s.local("x", &server, &llm(context), 16_384).expect("local").to_string()).expect("a profile").profile;
        too_small(&p, &server, &llm(context), &folder)
    };
    let own = k2_core::models::shipped::find("qwen-code").expect("shipped").own_tokens();
    let need = local::least(own, crate::model_routes::added_tokens(Some(&folder)));
    assert!(why("qwen-code", Some(need - 1)).is_some_and(|w| w.contains(&(need - 1).to_string()) && w.contains(&need.to_string())));
    assert_eq!(why("qwen-code", Some(need)), None);
    assert_eq!(why("qwen-code", None), None, "nobody knows: nothing is claimed");
    assert_eq!(why("goose", Some(4096)), None, "it asks for the room itself");
    // The agent's own AGENTS.md counts.
    std::fs::write(dir.join("AGENTS.md"), "x".repeat(30_000)).expect("AGENTS.md");
    assert!(why("qwen-code", Some(need)).is_some());
    std::fs::remove_dir_all(&dir).expect("clean up");
}

/// A process that forgot its environment and left its parent is still in
/// the terminal's session, and ends with the test: on macOS too, where a
/// system program's environment can't be read.
#[cfg(unix)]
#[test]
fn what_a_test_started_ends_even_when_it_forgot_its_mark() {
    use std::os::unix::process::CommandExt;
    let mut cmd = std::process::Command::new("/bin/sh");
    cmd.args(["-c", "env -i /bin/sleep 60 >/dev/null 2>&1 & echo $!"]);
    // SAFETY: setsid only, between fork and exec, as a terminal's start does.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let child = cmd.stdout(std::process::Stdio::piped()).spawn().expect("sh");
    let leader = child.id() as i32;
    let out = child.wait_with_output().expect("its output");
    let pid: i32 = String::from_utf8_lossy(&out.stdout).trim().parse().expect("a pid");
    // SAFETY: asks after one process, sends nothing.
    let alive = |p: i32| unsafe { libc::kill(p, 0) } == 0 && !std::fs::read_to_string(format!("/proc/{p}/stat")).is_ok_and(|s| s.contains(") Z "));
    assert!(alive(pid), "it outlived its shell");
    let found = in_session(leader);
    assert!(found.contains(&pid), "in the session: {found:?}");
    end_pids(leader, &found);
    let at = std::time::Instant::now();
    while alive(pid) && at.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!alive(pid), "ended by its session");
}
