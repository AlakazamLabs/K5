use super::super::profile::tests::QWEN;
use super::super::store::{self, Author};
use super::*;

fn uid(tag: &str) -> String {
    format!("{tag}-{}", uuid::Uuid::new_v4().simple())
}

/// A custom preset that runs `profile` (`None`: the row alone).
fn preset(conn: &Connection, command: &str, profile: Option<&str>) -> String {
    let id = uid("model");
    AgentPreset::create(conn, &id, "My Model", command, None, 1, 900, 0).expect("preset");
    if let Some(text) = profile {
        let text = text.replace("\"id\": \"qwen-code\"", &format!("\"id\": \"{id}\""));
        let (rev, _) = store::save_draft(conn, &text, Author { by: "owner", origin: "person", workspace_id: None }).expect("draft");
        store::approve(conn, &id, rev, "owner").expect("approve");
        store::use_for_preset(conn, &id, &id, rev).expect("use");
    }
    id
}

fn load(conn: &Connection, id: &str) -> CustomModel {
    CustomModel::load(conn, id).expect("read").expect("a custom model")
}

#[test]
fn a_profile_gives_a_start_its_parts() {
    let db = crate::db::init_for_tests();
    let conn = db.lock();
    let m = load(&conn, &preset(&conn, "x", Some(QWEN)));
    let args = vec!["--quiet".to_string(), "--yolo".to_string()];
    assert_eq!(m.with_first_message(&args, " hi ").expect("on the command line"), ["--quiet", "--yolo", "--prompt-interactive", "hi"]);
    let mut with_brief = args.clone();
    assert!(m.add_brief(&mut with_brief, "who you are"));
    assert_eq!(with_brief, ["--quiet", "--yolo", "--append-system-prompt", "who you are"]);
    assert!(!m.told_by_message_line(), "the brief says how to answer");
    assert_eq!(m.readiness().as_deref(), Some("bracketed-paste"));
    assert_eq!(m.message_keys(Some("qwen")).iter().map(|s| s.wait_ms).collect::<Vec<_>>(), [150, 250]);
    assert_eq!(m.stop_key(), Some(StopKey::Esc));
    assert_eq!(m.turn_source(), Some("hook"));
    assert_eq!(m.env.get("QWEN_HOME_URL").map(String::as_str), Some("http://localhost:1234"));
}

#[test]
fn this_servers_own_settings_stand_over_the_profiles() {
    let db = crate::db::init_for_tests();
    let conn = db.lock();
    let id = preset(&conn, "x", Some(QWEN));
    let keys = r#"[{"key":"paste","waitMs":1},{"key":"return","waitMs":2}]"#;
    AgentPreset::update_metadata(&conn, &id, None, Some(Some(r#"{"QWEN_HOME_URL":"http://mine","MORE":"1"}"#)), Some(Some("settle:900")), Some(Some(keys)))
        .expect("a person's settings");
    let m = load(&conn, &id);
    assert_eq!(m.env.get("QWEN_HOME_URL").map(String::as_str), Some("http://mine"));
    assert_eq!(m.env.get("MORE").map(String::as_str), Some("1"));
    assert_eq!(m.readiness().as_deref(), Some("settle:900"));
    assert_eq!(m.message_keys(Some("qwen")).iter().map(|s| s.wait_ms).collect::<Vec<_>>(), [1, 2]);
}

#[test]
fn a_level_is_what_its_parts_give_and_a_test_proved() {
    let db = crate::db::init_for_tests();
    let conn = db.lock();
    let id = preset(&conn, "x", Some(QWEN));
    let m = load(&conn, &id);
    assert_eq!((m.level, m.could_be), (Level::Threads, Level::Full), "untested: no more than Threads is promised");
    for (proved, want) in [("terminal", Level::Terminal), ("threads_and_status", Level::ThreadsAndStatus), ("full", Level::Full)] {
        conn.execute("UPDATE model_profiles SET tested = ?2 WHERE id = ?1", params![id, format!(r#"{{"level":"{proved}"}}"#)]).expect("a test record");
        assert_eq!(load(&conn, &id).level, want);
    }
    let terminal = r#"{"format":1,"id": "qwen-code","name":"T","program":{"find":["t"]}}"#;
    let m = load(&conn, &preset(&conn, "x", Some(terminal)));
    assert_eq!((m.level, m.takes_messages()), (Level::Terminal, false), "no message part");
    let labels: Vec<&str> = [Level::Terminal, Level::Threads, Level::ThreadsAndStatus, Level::Full].map(Level::label).into();
    assert_eq!(labels, ["Terminal only", "Threads", "Threads and status", "Full"]);
}

#[test]
fn a_preset_without_a_profile_keeps_its_columns_and_gets_a_made_up_level() {
    let db = crate::db::init_for_tests();
    let conn = db.lock();
    let id = preset(&conn, "my-viewer --x", None);
    let m = load(&conn, &id);
    assert_eq!((m.level, m.revision, m.told_by_message_line()), (Level::Terminal, None, false), "a command nobody called an agent");
    assert_eq!((m.with_first_message(&[], "hi"), m.turn_source(), m.stop_key()), (None, None, None));
    AgentPreset::update_metadata(&conn, &id, None, None, Some(Some("settle:100")), None).expect("told how to write to it");
    let m = load(&conn, &id);
    assert_eq!((m.level, m.told_by_message_line()), (Level::Threads, false), "its input gets no extra line");
    assert_eq!(m.message_keys(Some("my-viewer")), crate::inject_flow::default_inject_flow());

    let chosen = preset(&conn, "keeper", None);
    conn.execute("INSERT INTO projects (id, name, path, default_agent) VALUES (?1, 'w', ?1, ?2)", params![uid("ws"), chosen]).expect("a workspace");
    assert_eq!(load(&conn, &chosen).level, Level::Threads, "a workspace's own agent");
}

#[test]
fn a_known_cli_keeps_its_own_start_under_a_custom_preset() {
    let db = crate::db::init_for_tests();
    let conn = db.lock();
    let m = load(&conn, &preset(&conn, "x", Some(&QWEN.replace("[\"qwen\"]", "[\"claude\"]"))));
    let mut args = vec!["--x".to_string()];
    assert!(!m.add_brief(&mut args, "b"));
    assert_eq!((m.with_first_message(&args, "hi"), m.turn_source(), m.stop_key()), (None, None, None));
    assert!(!m.told_by_message_line());
    assert_eq!(args, ["--x"]);
    assert!(m.env.contains_key("QWEN_HOME_URL"), "its environment is still the preset's");
}

#[test]
fn a_profile_that_cant_be_used_leaves_a_plain_terminal_and_says_why() {
    let db = crate::db::init_for_tests();
    let conn = db.lock();
    let id = preset(&conn, "x", Some(QWEN));
    conn.execute("UPDATE agent_presets SET profile_revision = 7 WHERE id = ?1", params![id]).expect("point at nothing");
    let m = load(&conn, &id);
    assert_eq!((m.level, m.takes_messages()), (Level::Terminal, false));
    assert!(m.broken.as_deref().is_some_and(|w| w.contains("isn't on this server")), "{:?}", m.broken);
}

#[test]
fn a_built_in_is_never_a_custom_model() {
    let db = crate::db::init_for_tests();
    let conn = db.lock();
    let mut st = conn.prepare("SELECT id, env, readiness FROM agent_presets WHERE is_built_in = 1").expect("built-ins");
    let rows: Vec<(String, Option<String>, Option<String>)> = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).expect("rows").flatten().collect();
    assert!(rows.len() >= 14, "{}", rows.len());
    for (id, _, readiness) in rows {
        assert_eq!(CustomModel::load(&conn, &id).expect("read"), None, "{id}");
        assert_eq!(start_facts(&conn, &id, None, readiness.clone()), (None, readiness), "{id}: its start facts are its row's");
    }
}

#[test]
fn a_session_keeps_the_revision_it_started_with() {
    let db = crate::db::init_for_tests();
    let conn = db.lock();
    let id = preset(&conn, "x", Some(QWEN));
    let next = QWEN.replace("\"id\": \"qwen-code\"", &format!("\"id\": \"{id}\"")).replace("[\"esc\", 0]", "[\"ctrl-c\", 0]");
    let (rev, _) = store::save_draft(&conn, &next, Author { by: "owner", origin: "person", workspace_id: None }).expect("draft");
    store::approve(&conn, &id, rev, "owner").expect("approve");
    store::use_for_preset(&conn, &id, &id, rev).expect("use");
    assert_eq!(load(&conn, &id).stop_key(), Some(StopKey::CtrlC));
    let older = CustomModel::load_at(&conn, &id, Some(1)).expect("read").expect("still known");
    assert_eq!((older.stop_key(), older.revision), (Some(StopKey::Esc), Some(1)));
}

/// A script a person read starts only as it was read.
#[test]
fn a_script_that_changed_since_it_was_allowed_does_not_start() {
    // What starts is a copy under the home's own folder.
    let _home = crate::test_env::TempHome::new();
    let dir = crate::test_env::short_tmp(format!("scr-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).expect("folder");
    let file = dir.join("agent.sh");
    std::fs::write(&file, "#!/bin/sh\necho one\n").expect("write");
    let mut v = crate::models::settings::new_file("s", "S", &file.to_string_lossy(), &[]);
    let model = |v: &serde_json::Value| CustomModel::of_profile(crate::models::parse(&v.to_string()).expect("good").profile);
    assert_eq!(model(&v).script_changed(), None, "a tool nobody pinned updates itself");
    v["program"]["sha256"] = file_sha256(&file).expect("hash").into();
    assert_eq!(model(&v).script_changed(), None);
    std::fs::write(&file, "#!/bin/sh\necho two\n").expect("write");
    assert!(model(&v).script_changed().is_some_and(|w| w.contains("changed since S was allowed")));
    std::fs::remove_dir_all(&dir).expect("gone");
    assert!(model(&v).script_changed().is_some_and(|w| w.contains("can't be read")));
}

/// A pinned program starts as a copy of the bytes that were checked, in a
/// folder only its user reaches: a file changed after the check never runs.
#[cfg(unix)]
#[test]
fn a_pinned_program_starts_as_a_private_copy_of_what_was_checked() {
    use std::os::unix::fs::PermissionsExt;
    let root = crate::test_env::short_tmp(format!("pin-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&root).expect("a folder");
    let (src, store) = (root.join("helper"), root.join("store"));
    std::fs::write(&src, "#!/bin/sh\necho allowed\n").expect("write");
    let want = file_sha256(&src).expect("hash");
    let copy = pinned_copy(&src, &want, &store).expect("a copy");
    assert_ne!(copy, src, "what starts is not the file anybody can change");
    assert_eq!(copy.file_name(), src.file_name(), "it keeps its name");
    assert_eq!(std::fs::read_to_string(&copy).expect("read"), "#!/bin/sh\necho allowed\n");
    assert_eq!(std::fs::metadata(&copy).expect("meta").permissions().mode() & 0o777, 0o700);
    assert_eq!(std::fs::metadata(copy.parent().expect("dir")).expect("meta").permissions().mode() & 0o777, 0o700);
    // A copy someone spoiled is made again from the checked bytes.
    std::fs::write(&copy, "#!/bin/sh\necho spoiled\n").expect("spoil");
    let again = pinned_copy(&src, &want, &store).expect("a copy");
    assert_eq!(std::fs::read_to_string(&again).expect("read"), "#!/bin/sh\necho allowed\n");
    // The file changed: nothing starts.
    std::fs::write(&src, "#!/bin/sh\necho swapped\n").expect("swap");
    assert!(matches!(pinned_copy(&src, &want, &store), Err(Pin::Changed)));
    assert!(matches!(pinned_copy(&src, "../../etc", &store), Err(Pin::Changed)), "a pin is a hash, never a path");
    std::fs::remove_dir_all(&root).expect("clean up");
}

/// A package's program, pinned, starts where it is (it needs the files
/// beside it), and only as it was allowed.
#[cfg(unix)]
#[test]
fn a_pinned_package_program_starts_where_it_is() {
    let _home = crate::test_env::TempHome::new();
    let dir = crate::test_env::short_tmp(format!("pkg-{}", uuid::Uuid::new_v4().simple()));
    let file = dir.join("node_modules/tool/cli.js");
    std::fs::create_dir_all(file.parent().expect("folder")).expect("folder");
    std::fs::write(&file, "#!/usr/bin/env node\n").expect("write");
    let mut v = crate::models::settings::new_file("p", "P", &file.to_string_lossy(), &[]);
    v["program"]["sha256"] = file_sha256(&file).expect("hash").into();
    v["program"]["inPlace"] = true.into();
    let model = |v: &serde_json::Value| CustomModel::of_profile(crate::models::parse(&v.to_string()).expect("good").profile);
    assert_eq!(model(&v).pinned_program(), Ok(Some(file.clone())), "where it is, not a copy");
    std::fs::write(&file, "#!/usr/bin/env node\nchanged\n").expect("write");
    assert!(model(&v).pinned_program().is_err_and(|w| w.contains("changed since P was allowed")));
    let mut bad = v.clone();
    bad["program"].as_object_mut().expect("program").remove("sha256");
    assert!(crate::models::parse(&bad.to_string()).is_err(), "inPlace goes with a pin");
    std::fs::remove_dir_all(&dir).expect("gone");
}

/// A model whose program isn't pinned starts by its full path, and only
/// while that is still an installed program: never a bare name a PATH could
/// find somewhere else.
#[cfg(unix)]
#[test]
fn an_unpinned_model_starts_only_an_installed_program_by_its_path() {
    let model = |find: &str| {
        let v = crate::models::settings::new_file("i", "I", find, &[]);
        CustomModel::of_profile(crate::models::parse(&v.to_string()).expect("good").profile)
    };
    assert_eq!(model("/usr/bin/true").installed_program(), Ok(Some(std::path::PathBuf::from("/usr/bin/true"))));
    assert!(model("true").installed_program().is_err_and(|w| w.contains("full path")), "a bare name");
    let dir = crate::test_env::short_tmp(format!("inst-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).expect("folder");
    std::fs::write(dir.join("tool"), "\u{7f}ELF").expect("write");
    assert!(model(&dir.join("tool").to_string_lossy()).installed_program().is_err(), "a file the user can change");
    std::fs::remove_dir_all(&dir).expect("gone");
}

/// The pin is read as the card is: a link put in the script's place is
/// refused, not followed, and a FIFO doesn't stall a start.
#[cfg(unix)]
#[test]
fn a_pin_reads_only_the_file_itself() {
    let dir = crate::test_env::short_tmp(format!("pin2-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).expect("folder");
    let (src, hidden, store) = (dir.join("s.sh"), dir.join("hidden.sh"), dir.join("store"));
    std::fs::write(&src, "#!/bin/sh\necho one\n").expect("write");
    let want = file_sha256(&src).expect("hash");
    std::fs::rename(&src, &hidden).expect("mv");
    std::os::unix::fs::symlink(&hidden, &src).expect("link");
    assert!(file_sha256(&src).is_err(), "the pin doesn't follow a link");
    assert!(matches!(pinned_copy(&src, &want, &store), Err(Pin::Unreadable(_))));
    std::fs::remove_file(&src).expect("rm");
    let c = std::ffi::CString::new(src.to_string_lossy().as_bytes()).expect("path");
    // SAFETY: a NUL-terminated path.
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    let at = std::time::Instant::now();
    assert!(file_sha256(&src).is_err() && at.elapsed() < std::time::Duration::from_secs(2));
    std::fs::remove_dir_all(&dir).expect("gone");
}

