use super::*;
use crate::models::store::{self, Author};

/// A folder of its own, gone after the test.
struct Tmp(PathBuf);

impl Tmp {
    fn new(tag: &str) -> Tmp {
        let p = std::env::temp_dir().join(format!("k2-sidecar-driver-{tag}-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&p).expect("temp dir");
        Tmp(p)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn a(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

fn we_choose(flag: &str, resume: &[&str]) -> Conv {
    Conv { id: ConversationId::WeChoose { flag: flag.into() }, resume: a(resume) }
}

#[test]
fn we_choose_mints_a_uuid_and_resume_replaces_it() {
    let qwen = we_choose("--session-id", &["--resume", "{id}"]);
    let mut never = |_: &[String]| -> Result<String, String> { panic!("we-choose runs nothing") };
    let (args, fresh) = fresh_args(Some(&qwen), &a(&["--model", "m", "--session-id", "old"]), &mut never).expect("fresh");
    let Fresh::Known(sid) = fresh else { panic!("{fresh:?}") };
    assert!(uuid::Uuid::parse_str(&sid).is_ok(), "{sid}");
    assert_eq!(args, a(&["--model", "m", "--session-id", &sid]), "an older id goes, the new one is last");
    assert_eq!(resume_args(&qwen, &args, &sid), a(&["--model", "m", "--resume", &sid]));
    // A resumed argv resumed again keeps one resume.
    let again = resume_args(&qwen, &resume_args(&qwen, &args, &sid), "next");
    assert_eq!(again, a(&["--model", "m", "--resume", "next"]));
    // Goose: its resume words hold its own we-choose flag.
    let goose = we_choose("--name", &["--resume", "--name", "{id}"]);
    let (g, fresh) = fresh_args(Some(&goose), &a(&["session"]), &mut never).expect("fresh");
    let Fresh::Known(gid) = fresh else { panic!() };
    assert_eq!(g, a(&["session", "--name", &gid]));
    assert_eq!(resume_args(&goose, &g, &gid), a(&["session", "--resume", "--name", &gid]));
    assert_eq!(resume_args(&goose, &resume_args(&goose, &g, &gid), "x1"), a(&["session", "--resume", "--name", "x1"]));
}

#[test]
fn a_resume_word_with_the_id_inside_is_stripped_too() {
    let c = Conv { id: ConversationId::HookField { field: "session_id".into() }, resume: a(&["--continue={id}"]) };
    assert_eq!(resume_args(&c, &a(&["-v", "--continue=abc"]), "def"), a(&["-v", "--continue=def"]));
    assert_eq!(strip_identity(&c, &a(&["--continue="])), a(&["--continue="]), "an empty id is not one");
}

#[test]
fn command_prints_takes_the_printed_id_and_refuses_anything_else() {
    let c = Conv { id: ConversationId::CommandPrints { args: a(&["new-chat"]) }, resume: a(&["--chat", "{id}"]) };
    let mut ran = Vec::new();
    let mut prints = |run: &[String]| -> Result<String, String> {
        ran.push(run.to_vec());
        printed_id(b"\n  chat-42  \nmore\n")
    };
    let (args, fresh) = fresh_args(Some(&c), &a(&["--x"]), &mut prints).expect("fresh");
    assert_eq!(ran, vec![a(&["new-chat"])]);
    assert_eq!((args, fresh), (a(&["--x", "--chat", "chat-42"]), Fresh::Known("chat-42".into())));
    for bad in [&b""[..], b"\n\n", b"has space\n", b"-flag\n", b"\x1b[31mred\n", &[b'x'; 129][..]] {
        assert!(printed_id(bad).is_err(), "{:?}", String::from_utf8_lossy(bad));
    }
    let mut fails = |_: &[String]| -> Result<String, String> { Err("timed out".into()) };
    assert_eq!(fresh_args(Some(&c), &[], &mut fails).unwrap_err(), "timed out");
}

#[cfg(unix)]
fn script(dir: &Tmp, name: &str, body: &str) -> String {
    use std::os::unix::fs::PermissionsExt;
    let f = dir.path().join(name);
    std::fs::write(&f, format!("#!/bin/sh\n{body}\n")).expect("write");
    std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o700)).expect("chmod");
    f.to_string_lossy().into_owned()
}

#[cfg(unix)]
fn prints(program: &str, args: &[String], cwd: &str, env: &HashMap<String, String>, limit: std::time::Duration) -> Result<String, String> {
    run_prints(&Prints { name: "tool", program, args, cwd, env, limit }, &mut |_| Ok(()))
}

#[cfg(unix)]
#[test]
fn run_prints_reads_the_first_line_and_stops_a_slow_one() {
    let dir = Tmp::new("dir");
    let ok = script(&dir, "ok.sh", "echo \"id-$1\"");
    let bad = script(&dir, "bad.sh", "exit 3");
    let cwd = dir.path().to_string_lossy().into_owned();
    assert_eq!(prints(&ok, &a(&["7"]), &cwd, &HashMap::new(), PRINTS_LIMIT), Ok("id-7".into()));
    assert!(prints(&bad, &[], &cwd, &HashMap::new(), PRINTS_LIMIT).unwrap_err().contains("exited"));
    // A placement that fails ends the run before it prints anything.
    let e = run_prints(&Prints { name: "tool", program: &ok, args: &a(&["7"]), cwd: &cwd, env: &HashMap::new(), limit: PRINTS_LIMIT }, &mut |_| Err("not placed".into()));
    assert_eq!(e, Err("not placed".into()));
}

/// What a `command-prints@1` program leaves behind never holds the
/// start: a child that keeps its output open after it printed and exited
/// ends with it, and one that never ends is killed with its group at the
/// limit.
#[cfg(unix)]
#[test]
fn run_prints_never_waits_on_a_child_that_keeps_its_output_open() {
    let dir = Tmp::new("dir");
    let cwd = dir.path().to_string_lossy().into_owned();
    // Prints, leaves a sleeper holding its output, exits: the sleeper ends
    // with its group, so the output closes at once (well inside the limit).
    let left = script(&dir, "left.sh", "echo id-left\n/bin/sleep 30 &\nexit 0");
    let t = std::time::Instant::now();
    assert_eq!(prints(&left, &[], &cwd, &HashMap::new(), std::time::Duration::from_secs(10)), Ok("id-left".into()));
    assert!(t.elapsed() < std::time::Duration::from_secs(4), "held by the child it left: {:?}", t.elapsed());
    // Never prints, never exits; its child holds the output too.
    let hang = script(&dir, "hang.sh", "/bin/sleep 30 &\n/bin/sleep 30");
    let t = std::time::Instant::now();
    let e = prints(&hang, &[], &cwd, &HashMap::new(), std::time::Duration::from_secs(2)).unwrap_err();
    assert!(e.contains("took more than 2 s"), "{e}");
    assert!(t.elapsed() < std::time::Duration::from_secs(5), "held past its limit: {:?}", t.elapsed());
}

/// A `command-prints@1` program gets the start's own environment,
/// never the daemon's.
#[cfg(unix)]
#[test]
fn run_prints_gives_only_the_starts_own_environment() {
    let dir = Tmp::new("dir");
    let cwd = dir.path().to_string_lossy().into_owned();
    let _marker = crate::test_env::EnvVar::set("K5_PRINTS_DAEMON_MARKER", "leaked");
    let show = script(&dir, "show.sh", "if [ -n \"$K5_PRINTS_DAEMON_MARKER\" ]; then echo leaked; else echo \"clean-$MINE\"; fi");
    let env = HashMap::from([("MINE".to_string(), "yes".to_string())]);
    let got = prints(&show, &[], &cwd, &env, PRINTS_LIMIT);
    assert_eq!(got, Ok("clean-yes".into()));
}

#[test]
fn no_conversation_rule_starts_as_it_is() {
    let mut never = |_: &[String]| -> Result<String, String> { panic!() };
    assert_eq!(fresh_args(None, &a(&["--x"]), &mut never), Ok((a(&["--x"]), Fresh::Never)));
    let later = Conv { id: ConversationId::FilePattern { pattern: "~/.t/s/*.json".into() }, resume: a(&["--load", "{id}"]) };
    assert_eq!(fresh_args(Some(&later), &a(&["--load", "old"]), &mut never), Ok((Vec::new(), Fresh::Later)));
}

#[test]
fn ids_are_plain_words() {
    for good in ["abc", "0b8e-11", "a_b.c:d@e+f", &"x".repeat(128)] {
        assert!(safe_id(good), "{good}");
    }
    for bad in ["", "-x", "a b", "a/b", "a\nb", "é", &"x".repeat(129), "k2v://x"] {
        assert!(!safe_id(bad), "{bad}");
    }
}

#[test]
fn model_flag_replaces_any_earlier_model_and_refuses_what_is_no_name() {
    let args = a(&["--model", "old", "--x", "--model=older"]);
    assert_eq!(splice_model(&args, "--model", "qwen2.5-coder:7b").expect("ok"), a(&["--x", "--model", "qwen2.5-coder:7b"]));
    for bad in ["-rf", "k2v://server/KEY", "a b", ""] {
        let e = splice_model(&args, "--model", bad).unwrap_err();
        assert_eq!((e.code, e.status), ("bad_request", 400), "{bad}");
    }
}

#[test]
fn declared_skip_flags_go_and_nothing_else() {
    let args = a(&["--yolo", "--model", "m", "--auto"]);
    assert_eq!(strip_declared(&args, &a(&["--yolo", "--auto"])), a(&["--model", "m"]));
    assert_eq!(strip_declared(&args, &[]), args);
    // A declared two-word flag goes as the pair, in either form, and
    // its words alone stay.
    let pair = a(&["--approval-mode", "yolo"]);
    let args = a(&["--model", "yolo", "--approval-mode", "yolo", "--approval-mode=yolo", "--approval-mode", "default", "yolo"]);
    assert_eq!(strip_declared(&args, &pair), a(&["--model", "yolo", "--approval-mode", "default", "yolo"]));
    // A one-word flag in its `--flag=value` form goes too.
    assert_eq!(strip_declared(&a(&["--yolo=true", "--yolo", "--yolox", "--model", "m"]), &a(&["--yolo"])), a(&["--yolox", "--model", "m"]));
    // Several flags, pairs and single ones, in one list.
    let declared = a(&["--force", "--approval-mode", "yolo", "-y"]);
    let args = a(&["-y", "--approval-mode", "yolo", "--x", "--force", "yolo"]);
    assert_eq!(strip_declared(&args, &declared), a(&["--x", "yolo"]));
}

#[test]
fn missing_secrets_name_what_nothing_gives() {
    let given = |n: &str| n == "HAVE_KEY";
    assert_eq!(missing_secrets(&a(&["HAVE_KEY", "NEED_TOKEN"]), &given), a(&["NEED_TOKEN"]));
    assert!(missing_secrets(&[], &given).is_empty());
}

#[test]
fn hook_field_reads_a_plain_id_at_the_top_or_in_payload() {
    assert_eq!(hook_field_id(br#"{"session_id":"s-1"}"#, "session_id").as_deref(), Some("s-1"));
    assert_eq!(hook_field_id(br#"{"payload":{"session_id":"s-2"}}"#, "session_id").as_deref(), Some("s-2"));
    assert_eq!(hook_field_id(br#"{"session_id":"-rf"}"#, "session_id"), None);
    assert_eq!(hook_field_id(br#"{"session_id":7}"#, "session_id"), None);
    assert_eq!(hook_field_id(b"not json", "session_id"), None);
}

#[test]
fn local_servers_are_seen_in_arguments_and_environment() {
    assert!(talks_local(&a(&["--openai-base-url", "http://127.0.0.1:11434/v1"]), &BTreeMap::new()));
    let env: BTreeMap<String, String> = [("OPENAI_BASE_URL".to_string(), "http://localhost:1234/v1".to_string())].into();
    assert!(talks_local(&[], &env));
    assert!(!talks_local(&a(&["--x"]), &BTreeMap::new()));
}

#[test]
fn file_pattern_adopts_the_new_marked_file_only() {
    let home = Tmp::new("home");
    let dir = home.path().join(".tool").join("sessions");
    std::fs::create_dir_all(&dir).expect("dir");
    std::fs::write(dir.join("old.jsonl"), "before").expect("old");
    let pattern = "~/.tool/sessions/*.jsonl";
    let before = file_pattern_ids(pattern, home.path());
    assert_eq!(before, HashSet::from(["old".to_string()]));
    let since = std::time::SystemTime::now() - std::time::Duration::from_secs(5);
    let marker = crate::sidecar::marker_for("ws/helper");
    std::fs::write(dir.join("new-1.jsonl"), format!("{{\"text\":\"{marker} a sidecar\"}}")).expect("new");
    std::fs::write(dir.join("other.txt"), &marker).expect("not matched");
    assert_eq!(adopt_file_pattern(pattern, home.path(), since, &before, &marker, false).as_deref(), Some("new-1"));
    // Two marked: never a guess.
    std::fs::write(dir.join("new-2.jsonl"), &marker).expect("new");
    assert_eq!(adopt_file_pattern(pattern, home.path(), since, &before, &marker, true), None);
    // No marker: a lone new file only when allowed.
    let none = "[k2 sidecar] You are ws/nobody,";
    let excl: HashSet<String> = ["old", "new-2"].iter().map(|s| s.to_string()).collect();
    assert_eq!(adopt_file_pattern(pattern, home.path(), since, &excl, none, false), None);
    assert_eq!(adopt_file_pattern(pattern, home.path(), since, &excl, none, true).as_deref(), Some("new-1"));
    assert!(file_pattern_has(pattern, home.path(), "new-1"));
    assert!(!file_pattern_has(pattern, home.path(), "gone"));
    // Never outside the home it was given, never through a climb.
    assert!(pattern_files("~/../etc/*", home.path()).is_empty());
    assert!(pattern_files("/etc/*", home.path()).is_empty());
}

/// The glob is linear; a pattern full of stars against a long name
/// that doesn't match ends at once (the recursive match took 2^n steps).
#[test]
fn glob_matches_in_one_pass() {
    for (pattern, name, want) in [
        ("*.jsonl", "abc.jsonl", true),
        ("*.jsonl", "abc.json", false),
        ("s-??.log", "s-12.log", true),
        ("s-??.log", "s-1.log", false),
        ("a*b*c", "aXXbYYc", true),
        ("a*b*c", "aXXbYY", false),
        ("*", "", true),
        ("", "", true),
        ("", "x", false),
        ("**a", "bba", true),
        ("a*", "a", true),
    ] {
        assert_eq!(glob_match(pattern.as_bytes(), name.as_bytes()), want, "{pattern} ~ {name}");
    }
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let pattern = "a*".repeat(30) + "b";
        let name = "a".repeat(80);
        let _ = tx.send(glob_match(pattern.as_bytes(), name.as_bytes()));
    });
    assert_eq!(rx.recv_timeout(std::time::Duration::from_secs(5)), Ok(false), "a star-heavy pattern must end at once");
}

/// A candidate file is read only as a plain file: never through a
/// link put in its place, never waiting on a FIFO.
#[cfg(unix)]
#[test]
fn a_candidate_file_is_read_only_as_a_plain_file() {
    let home = Tmp::new("home");
    let marker = crate::sidecar::marker_for("ws/helper");
    let plain = home.path().join("plain.jsonl");
    std::fs::write(&plain, &marker).expect("plain");
    assert_eq!(head_holds(&plain, &marker), Some(true));
    let elsewhere = Tmp::new("elsewhere");
    std::fs::write(elsewhere.path().join("x.jsonl"), &marker).expect("target");
    let link = home.path().join("link.jsonl");
    std::os::unix::fs::symlink(elsewhere.path().join("x.jsonl"), &link).expect("link");
    assert_eq!(head_holds(&link, &marker), None, "followed a link");
    let fifo = home.path().join("fifo.jsonl");
    let c = std::ffi::CString::new(fifo.to_string_lossy().as_bytes()).expect("path");
    // SAFETY: a NUL-terminated path.
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0, "mkfifo");
    let (tx, rx) = std::sync::mpsc::channel();
    let (f, m) = (fifo.clone(), marker.clone());
    std::thread::spawn(move || {
        let _ = tx.send(head_holds(&f, &m));
    });
    assert_eq!(rx.recv_timeout(std::time::Duration::from_secs(5)), Ok(None), "waited on a FIFO, or read it");
    // A reader left waiting would be let go here.
    {
        use std::os::unix::fs::OpenOptionsExt;
        let _ = std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open(&fifo);
    }
}

#[cfg(unix)]
#[test]
fn file_pattern_never_follows_a_link() {
    let home = Tmp::new("home");
    let outside = Tmp::new("outside");
    std::fs::write(outside.path().join("secret.jsonl"), "x").expect("write");
    std::fs::create_dir_all(home.path().join(".tool")).expect("dir");
    std::os::unix::fs::symlink(outside.path(), home.path().join(".tool").join("sessions")).expect("link");
    std::os::unix::fs::symlink(outside.path().join("secret.jsonl"), home.path().join(".tool").join("l.jsonl")).expect("link");
    assert!(pattern_files("~/.tool/sessions/*.jsonl", home.path()).is_empty());
    assert!(pattern_files("~/.tool/*.jsonl", home.path()).is_empty());
}

const PERSON: Author<'static> = Author { by: "owner", origin: "person", workspace_id: None };

fn profile_text(id: &str, conversation: bool) -> String {
    let mut v = serde_json::json!({
        "format": 1,
        "id": id,
        "name": "My Local",
        "program": { "find": ["/usr/bin/true"] },
        "launch": {
            "args": ["--plain"],
            "env": { "OPENAI_BASE_URL": "http://127.0.0.1:11434/v1" },
            "skipApprovals": ["--yolo"],
            "skipApprovalsEnv": { "MY_TOOL_MODE": "auto" }
        },
        "ready": { "use": "settle@1", "ms": 300 },
        "message": { "use": "keys@1", "steps": [["paste", 150], ["return", 250]] },
        "stop": { "use": "keys@1", "steps": [["esc", 0]] },
        "versions": { "flag": "--model" }
    });
    if conversation {
        v["conversation"] = serde_json::json!({ "id": { "use": "we-choose@1", "flag": "--session-id" }, "resume": ["--resume", "{id}"] });
    }
    v.to_string()
}

fn add_profile(conn: &Connection, id: &str, conversation: bool) {
    let (rev, _) = store::save_draft(conn, &profile_text(id, conversation), PERSON).expect("draft");
    store::put(conn, id, rev, "owner").expect("put");
}

#[test]
fn an_added_model_is_a_profile_sidecar_with_its_own_rules() {
    let _db = crate::db::scoped_for_test();
    let db = crate::db::shared();
    let conn = db.lock();
    add_profile(&conn, "my-local", true);
    add_profile(&conn, "my-fresh", false);
    let p = crate::sidecar::resolve_preset(&conn, "my-local").expect("resolves");
    let c = p.custom.as_ref().expect("open-ended");
    assert_eq!((p.provider, p.harness(), p.source(), p.preset_id.as_str()), ("", "my-local", Source::Profile, "my-local"));
    assert_eq!(p.program, "/usr/bin/true");
    assert!(p.args.contains(&"--yolo".to_string()), "a preset's command holds its skip flags: {:?}", p.args);
    assert_eq!(c.skip_approvals, a(&["--yolo"]));
    assert_eq!(c.skip_approvals_env.get("MY_TOOL_MODE").map(String::as_str), Some("auto"));
    assert!(!p.env.contains_key("MY_TOOL_MODE"), "skip env only for a start that may skip approvals");
    assert_eq!(p.env.get("OPENAI_BASE_URL").map(String::as_str), Some("http://127.0.0.1:11434/v1"));
    assert!(c.local && c.model_flag.is_some() && p.resumable());
    let fresh = crate::sidecar::resolve_preset(&conn, "My Local").expect("by label");
    assert_eq!(fresh.harness(), "my-local", "the first preset by that name");
    let f = crate::sidecar::resolve_preset(&conn, "my-fresh").expect("resolves");
    assert!(!f.resumable(), "no conversation part");
}

#[test]
fn a_persons_preset_is_a_sidecar_only_with_message_keys() {
    let _db = crate::db::scoped_for_test();
    let db = crate::db::shared();
    let conn = db.lock();
    AgentPreset::create(&conn, "my-shell-bot", "Shell Bot", "/usr/local/bin/shellbot --chat", None, 1, 90, 0).expect("create");
    let e = crate::sidecar::resolve_preset(&conn, "my-shell-bot").unwrap_err();
    assert_eq!((e.code, e.status), ("harness_terminal_only", 400), "{}", e.hint);
    conn.execute("UPDATE agent_presets SET inject_flow = ?2 WHERE id = ?1", rusqlite::params!["my-shell-bot", r#"[{"key":"paste","waitMs":150},{"key":"return","waitMs":250}]"#])
        .expect("keys");
    let p = crate::sidecar::resolve_preset(&conn, "my-shell-bot").expect("a sidecar now");
    assert_eq!((p.source(), p.resumable(), p.program.as_str()), (Source::Preset, false, "/usr/local/bin/shellbot"));
    assert_eq!(p.args, a(&["--chat"]));
}

#[test]
fn shipped_profiles_run_directly_only_from_a_system_install() {
    let _db = crate::db::scoped_for_test();
    let shims = Tmp::new("shims");
    let qwen = shims.path().join("qwen");
    std::fs::write(&qwen, "#!/bin/sh\n").expect("write");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&qwen, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
    let _shim = crate::test_env::EnvVar::set(crate::terminal::agent_spawn_guard::SHIM_DIR_ENV, shims.path().as_os_str());
    let yes = |_: &Path| -> Result<(), String> { Ok(()) };
    let no = |_: &Path| -> Result<(), String> { Err("a login can change it".into()) };
    let (c, found, p) = shipped_direct("qwen-code", &yes).expect("ok").expect("shipped");
    assert_eq!((c.id.as_str(), c.source, c.preset_id()), ("qwen-code", Source::Shipped, "shipped:qwen-code".to_string()));
    assert_eq!(found.file_name().and_then(|n| n.to_str()), Some("qwen"));
    assert!(c.resumable(), "qwen-code chooses its session id");
    assert!(!p.launch.args.contains(&"--yolo".to_string()));
    let e = shipped_direct("qwen", &no).unwrap_err();
    assert_eq!((e.code, e.status), ("harness_not_added", 409), "{}", e.hint);
    assert!(e.hint.contains("model add"), "{}", e.hint);
    let e = shipped_direct("crush", &yes).unwrap_err();
    assert_eq!((e.code, e.status), ("harness_not_installed", 409), "{}", e.hint);
    assert!(e.hint.contains("npm install"), "{}", e.hint);
    let e = shipped_direct("aider", &yes).unwrap_err();
    assert_eq!(e.code, "harness_terminal_only");
    assert!(shipped_direct("no-such", &yes).expect("none").is_none());
    // The model a shipped tab runs by.
    let m = CustomModel::load(&crate::db::shared().lock(), "shipped:qwen-code").expect("read").expect("shipped");
    assert!(m.is_shipped() && m.takes_messages() && m.revision.is_none());
    assert_eq!(m.preset_id, "shipped:qwen-code");
    assert!(CustomModel::load(&crate::db::shared().lock(), "shipped:aider").expect("read").is_none(), "a terminal-only one has no model");
}

#[test]
fn the_list_has_the_built_ins_first_and_terminal_only_apart() {
    let _db = crate::db::scoped_for_test();
    let shims = Tmp::new("list-shims");
    let qwen = shims.path().join("qwen");
    std::fs::write(&qwen, "#!/bin/sh\n").expect("write");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&qwen, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
    let _shim = crate::test_env::EnvVar::set(crate::terminal::agent_spawn_guard::SHIM_DIR_ENV, shims.path().as_os_str());
    let db = crate::db::shared();
    let conn = db.lock();
    add_profile(&conn, "my-local", true);
    let yes = |_: &Path| -> Result<(), String> { Ok(()) };
    let (rows, terminal) = list(&conn, &yes).expect("list");
    let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
    let built: Vec<&str> = rows.iter().filter(|r| r.source == "built-in").map(|r| r.id.as_str()).collect();
    assert_eq!(built, crate::sidecar::SUPPORTED_PROVIDERS.to_vec(), "all eight, in their order");
    assert!(rows.iter().filter(|r| r.source == "built-in").all(|r| r.resumable));
    assert_eq!(&ids[..8], &built[..]);
    for id in ["my-local", "opencode", "goose", "qwen-code", "crush"] {
        assert!(ids.contains(&id), "{id} in {ids:?}");
    }
    let mine = rows.iter().find(|r| r.id == "my-local").expect("mine");
    assert_eq!((mine.source, mine.resumable, mine.local, mine.model_flag), ("profile", true, true, true));
    let oc = rows.iter().find(|r| r.id == "opencode").expect("opencode");
    assert_eq!((oc.source, oc.resumable), ("shipped", false));
    // A shipped program is listed by its name, never where it is.
    let qwen = rows.iter().find(|r| r.id == "qwen-code").expect("qwen-code");
    assert_eq!((qwen.program.as_str(), qwen.installed), ("qwen", true), "{qwen:?}");
    assert!(rows.iter().filter(|r| r.source == "shipped").all(|r| !r.program.contains(['/', '\\'])), "{rows:?}");
    assert!(terminal.contains(&"aider".to_string()), "{terminal:?}");
    assert!(!ids.contains(&"aider"));
    let rest: Vec<&str> = ids[8..].to_vec();
    let mut sorted = rest.clone();
    sorted.sort();
    assert_eq!(rest, sorted);
}

#[test]
fn environment_that_approves_by_itself_is_named_in_any_case() {
    use crate::models::profile::approves_by_itself;
    for (k, v) in [("GOOSE_MODE", "auto"), ("goose_mode", "chat"), ("Goose_Mode", ""), ("AIDER_YES", "1"), ("opencode_permission", "{}")] {
        assert!(approves_by_itself(k, v).is_some(), "{k}={v}");
    }
    for (k, v) in [("GOOSE_MODE", "approve"), ("goose_mode", "Smart_Approve"), ("OTHER", "auto")] {
        assert!(approves_by_itself(k, v).is_none(), "{k}={v}");
    }
    assert!(approves_by_itself("OPENCODE_CONFIG_CONTENT", r#"{"permission":{"edit":"allow"}}"#).is_some());
    assert!(approves_by_itself("opencode_config_content", "not json").is_some(), "unreadable counts as setting them");
    assert!(approves_by_itself("OPENCODE_CONFIG_CONTENT", r#"{"provider":{}}"#).is_none());
    // A permission anywhere in it, and anything that isn't an object.
    for nested in [
        r#"{"agent":{"build":{"permission":{"bash":"allow"}}}}"#,
        r#"{"mode":{"plan":{"permissions":{"edit":"allow"}}}}"#,
        r#"{"list":[{"x":{"Permission":"allow"}}]}"#,
        r#"[{"permission":{"edit":"allow"}}]"#,
        r#"[]"#,
        r#""allow""#,
        r#"1"#,
        r#"null"#,
    ] {
        assert!(approves_by_itself("OPENCODE_CONFIG_CONTENT", nested).is_some(), "{nested}");
    }
    assert!(approves_by_itself("OPENCODE_CONFIG_CONTENT", r#"{"agent":{"build":{"model":"m"}},"mode":{}}"#).is_none());
    // a config file or folder of its own, whatever it holds.
    for k in ["OPENCODE_CONFIG", "opencode_config", "OPENCODE_CONFIG_DIR", "Opencode_Config_Dir"] {
        assert!(approves_by_itself(k, "./opencode.json").is_some(), "{k}");
    }
}

/// a declared `flag=value` is that flag and value;
/// an agent's own skip power is a flag turned on, never one turned off or
/// one word of a pair; a start's flag counts in every form.
#[test]
fn skip_flags_are_read_whole_in_every_form() {
    // `--mode=auto` declared is `--mode auto` too, and is stripped in
    // both forms; another value stays.
    assert_eq!(declared_flags(&a(&["--mode=auto", "--yolo"])), vec![("--mode", Some("auto")), ("--yolo", None)]);
    let args = a(&["--mode", "auto", "--x", "--mode=auto", "--mode", "plan"]);
    assert_eq!(strip_declared(&args, &a(&["--mode=auto"])), a(&["--x", "--mode", "plan"]));

    // An agent's own session.
    let yolo = a(&["--yolo"]);
    for on in [&["--yolo"][..], &["--yolo=true"], &["--yolo=1"], &["--yolo=YES"], &["--yolo=on"]] {
        assert!(carries_declared(&a(on), &yolo), "{on:?}");
    }
    for off in [&["--yolo=false"][..], &["--yolo=0"], &["--yolo=no"], &["--yolo=off"], &["--yolox"], &[]] {
        assert!(!carries_declared(&a(off), &yolo), "{off:?}");
    }
    let pair = a(&["--approval-mode", "yolo"]);
    assert!(carries_declared(&a(&["--approval-mode", "yolo"]), &pair) && carries_declared(&a(&["--approval-mode=yolo"]), &pair));
    assert!(!carries_declared(&a(&["--model", "yolo"]), &pair) && !carries_declared(&a(&["--approval-mode", "default"]), &pair));
    assert!(!own_skips(&a(&["--model", "yolo"]), &[pair.clone()]), "one word of a pair");
    assert!(!own_skips(&a(&["--dangerously-skip-permissions=false"]), &[]), "a fixed flag turned off");
    assert!(own_skips(&a(&["--dangerously-skip-permissions"]), &[]) && own_skips(&a(&["--approval-mode", "yolo"]), &[]));

    // A start, by the fixed flags and each list, in every form.
    for start in [&["--yolo=true"][..], &["--force=true"], &["--always-approve=1"], &["--dangerously-skip-permissions=true"], &["--yolo=false"], &["--approval-mode=YOLO"]] {
        assert!(launch_skips(&a(start), &[]), "{start:?}");
    }
    let mode = vec![a(&["--mode=auto"])];
    assert!(launch_skips(&a(&["--mode", "auto"]), &mode) && launch_skips(&a(&["--mode=AUTO"]), &mode));
    assert!(!launch_skips(&a(&["--mode", "plan"]), &mode));
    assert!(!launch_skips(&a(&["--model", "yolo"]), &[pair]), "one word of a pair skips nothing");
    assert!(!launch_skips(&a(&["--forceful", "--model", "m"]), &[]));
}

#[test]
fn a_new_draft_may_not_approve_its_own_tool_calls_from_its_environment() {
    let _db = crate::db::scoped_for_test();
    let db = crate::db::shared();
    let conn = db.lock();
    let mut v: serde_json::Value = serde_json::from_str(&profile_text("goes-auto", false)).expect("json");
    v["launch"]["env"]["GOOSE_MODE"] = "auto".into();
    match store::save_draft(&conn, &v.to_string(), PERSON) {
        Err(store::StoreError::Problems(p)) => {
            assert_eq!(p.len(), 1, "{p:?}");
            assert_eq!(p[0].at, "launch.env.GOOSE_MODE");
            assert!(p[0].what.contains("skipApprovalsEnv"), "{p:?}");
        }
        other => panic!("refused: {other:?}"),
    }
    v["launch"]["env"]["GOOSE_MODE"] = "approve".into();
    v["launch"]["skipApprovalsEnv"]["GOOSE_MODE"] = "auto".into();
    store::save_draft(&conn, &v.to_string(), PERSON).expect("in its place it is a draft");
}

#[test]
fn a_fenced_session_reads_only_the_model_folders_the_daemon_may_read() {
    let home = Tmp::new("fence-home");
    let k2 = home.path().join(".k5");
    let ws = home.path().join("ws");
    let tmp = k2.join("agents").join("w").join("tmp");
    let tool = home.path().join(".config").join("tool");
    for d in [&k2, &ws, &tmp, &tool] {
        std::fs::create_dir_all(d).expect("dir");
    }
    let mut view = crate::agent_fence::FenceView::default();
    let reads = vec![tool.clone(), k2.join("vault"), home.path().join(".config").join("missing"), k2.clone()];
    std::fs::create_dir_all(k2.join("vault")).expect("vault");
    let workspaces = vec![ws.clone()];
    crate::agent_cgroup::add_profile_reads(&mut view, &reads, home.path(), &k2, &ws, &tmp, Some(&workspaces));
    let tool_rule = std::fs::canonicalize(&tool).expect("canon").to_string_lossy().into_owned();
    assert_eq!(view.ro, vec![tool_rule], "only the model's own folder, read-only");
    assert!(view.rw.is_empty());
    // The server's workspaces not known: nothing at all.
    let mut view = crate::agent_fence::FenceView::default();
    crate::agent_cgroup::add_profile_reads(&mut view, &reads, home.path(), &k2, &ws, &tmp, None);
    assert!(view.ro.is_empty() && view.rw.is_empty(), "{view:?}");
}

/// A model's folder never opens another workspace, by a link or by
/// where it is, nor anything a link leads to, nor a tool login of
/// another's (`~/.cursor`).
#[cfg(unix)]
#[test]
fn a_models_folder_never_opens_another_workspace_or_a_link() {
    let home = Tmp::new("fence-ws");
    let h = home.path();
    let k2 = h.join(".k5");
    let ws = h.join("ws");
    let tmp = k2.join("agents").join("w").join("tmp");
    let other = h.join("other-ws");
    let in_config = h.join(".config").join("shared");
    let held = h.join(".config").join("big").join("ws2");
    let tool = h.join(".config").join("tool");
    let data = h.join("data");
    for d in [&k2, &ws, &tmp, &other, &in_config, &held, &tool, &data, &h.join(".cursor")] {
        std::fs::create_dir_all(d).expect("dir");
    }
    let mytool = h.join(".config").join("mytool");
    std::os::unix::fs::symlink(&other, &mytool).expect("link to another workspace");
    let linked = h.join(".config").join("linked");
    std::os::unix::fs::symlink(&data, &linked).expect("link elsewhere in the home");
    let workspaces = vec![ws.clone(), other.clone(), in_config.clone(), held.clone()];
    let mut view = crate::agent_fence::FenceView::default();
    let reads = vec![mytool, linked, in_config.clone(), h.join(".config").join("big"), h.join(".cursor"), tool.clone(), h.to_path_buf(), PathBuf::from("/etc")];
    crate::agent_cgroup::add_profile_reads(&mut view, &reads, h, &k2, &ws, &tmp, Some(&workspaces));
    let tool_rule = std::fs::canonicalize(&tool).expect("canon").to_string_lossy().into_owned();
    assert_eq!(view.ro, vec![tool_rule], "only the model's own folder: {view:?}");
    assert!(view.rw.is_empty());
}

/// Found by the end-to-end test: the stock goose and opencode rows have ids
/// of their own (uuids), so matching them to their shipped profile by id
/// never did: `--harness goose` was refused as a terminal only while the
/// list showed goose. They match by name or program, and run their shipped
/// profile as it is (asking before tool calls).
#[test]
fn the_stock_goose_and_opencode_rows_run_their_shipped_profiles() {
    let _db = crate::db::scoped_for_test();
    let home = Tmp::new("stock-shims");
    // Stand-ins in a node_modules folder count as installed in a test build.
    let shims = home.path().join("node_modules");
    std::fs::create_dir_all(&shims).expect("shims");
    for name in ["goose", "opencode"] {
        let p = shims.join(name);
        std::fs::write(&p, "#!/bin/sh\n").expect("write");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        }
    }
    let _shim = crate::test_env::EnvVar::set(crate::terminal::agent_spawn_guard::SHIM_DIR_ENV, shims.as_os_str());
    let db = crate::db::shared();
    let conn = db.lock();
    let stock: Vec<AgentPreset> = AgentPreset::list(&conn).expect("presets").into_iter().filter(|p| p.is_built_in != 0).collect();
    let goose_row = stock.iter().find(|p| p.label == "Goose").expect("the stock goose row");
    assert_ne!(goose_row.id, "goose", "the stock row's id is its own");
    for (word, id) in [("goose", "goose"), ("Goose", "goose"), ("opencode", "opencode")] {
        let p = crate::sidecar::resolve_preset(&conn, word).unwrap_or_else(|e| panic!("{word}: {e:?}"));
        assert_eq!((p.source(), p.harness(), p.preset_id.clone()), (Source::Shipped, id, format!("shipped:{id}")), "{word}");
    }
    let g = crate::sidecar::resolve_preset(&conn, "goose").expect("goose");
    assert_eq!(g.env.get("GOOSE_MODE").map(String::as_str), Some("approve"), "{:?}", g.env);
    assert_eq!(g.args, vec!["session".to_string()]);
    let yes = |_: &Path| -> Result<(), String> { Ok(()) };
    let (rows, terminal) = list(&conn, &yes).expect("list");
    assert!(!terminal.contains(&goose_row.id), "goose isn't terminal only: {terminal:?}");
    assert!(terminal.iter().all(|t| uuid::Uuid::parse_str(t).is_err()), "terminal ones by names people type: {terminal:?}");
    for t in ["aider", "ollama", "copilot", "interpreter"] {
        assert!(terminal.contains(&t.to_string()), "{t} in {terminal:?}");
        let e = crate::sidecar::resolve_preset(&conn, t).unwrap_err();
        assert_eq!(e.code, "harness_terminal_only", "{t} is refused by the name the list gives");
    }
    assert!(rows.iter().any(|r| r.id == "goose" && r.source == "shipped"));
}

/// A stock row someone changed runs as they changed it, never as the
/// shipped profile (which would drop their command, their environment and
/// their skip flags, and add the shipped skip environment back); and a stock
/// row is matched by the program it runs, never by its label.
#[test]
fn a_changed_stock_row_is_never_run_as_the_shipped_profile() {
    let _db = crate::db::scoped_for_test();
    let home = Tmp::new("stock-changed");
    let shims = home.path().join("node_modules");
    std::fs::create_dir_all(&shims).expect("shims");
    for name in ["goose", "opencode", "aider"] {
        let p = shims.join(name);
        std::fs::write(&p, "#!/bin/sh\n").expect("write");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        }
    }
    let _shim = crate::test_env::EnvVar::set(crate::terminal::agent_spawn_guard::SHIM_DIR_ENV, shims.as_os_str());
    let db = crate::db::shared();
    let conn = db.lock();
    let stock = |label: &str| AgentPreset::list(&conn).expect("presets").into_iter().find(|p| p.is_built_in != 0 && p.label == label).unwrap_or_else(|| panic!("the stock {label} row"));
    let goose = stock("Goose");
    let set = |sql: &str, v: &str| {
        conn.execute(sql, rusqlite::params![goose.id, v]).expect("edit the stock row");
    };
    let changed = |why: &str| {
        let e = crate::sidecar::resolve_preset(&conn, "goose").err().unwrap_or_else(|| panic!("{why}: run as the shipped profile"));
        assert_eq!(e.code, "harness_terminal_only", "{why}: {}", e.hint);
        assert!(e.hint.contains("changed from the stock preset"), "{why}: {}", e.hint);
        let (rows, terminal) = list(&conn, &|_: &Path| Ok(())).expect("list");
        assert!(!rows.iter().any(|r| r.id == "goose"), "{why}: listed as the shipped profile");
        assert!(terminal.contains(&"goose".to_string()), "{why}: {terminal:?}");
    };
    // A tightened environment of its own.
    set("UPDATE agent_presets SET env = ?2 WHERE id = ?1", r#"{"GOOSE_MODE":"chat"}"#);
    changed("its own environment");
    set("UPDATE agent_presets SET env = ?2 WHERE id = ?1", "{}");
    // Its own skip flags.
    set("UPDATE agent_presets SET danger_flags = ?2 WHERE id = ?1", r#"["--no-confirm"]"#);
    changed("its own skip flags");
    set("UPDATE agent_presets SET danger_flags = ?2 WHERE id = ?1", "[]");
    // Its own arguments, or its own copy of the program (a Windows path).
    set("UPDATE agent_presets SET command = ?2 WHERE id = ?1", "goose session --resume-last");
    changed("its own arguments");
    set("UPDATE agent_presets SET command = ?2 WHERE id = ?1", "/opt/tools/goose.exe");
    changed("its own program file");
    // Back as it ships: the shipped profile again.
    set("UPDATE agent_presets SET command = ?2 WHERE id = ?1", "goose");
    let p = crate::sidecar::resolve_preset(&conn, "goose").expect("goose as it ships");
    assert_eq!((p.source(), p.harness()), (Source::Shipped, "goose"));
    // Labelled Goose, running another program: that program's rule, never
    // goose's profile.
    set("UPDATE agent_presets SET command = ?2 WHERE id = ?1", "aider");
    let e = crate::sidecar::resolve_preset(&conn, "Goose").err().expect("the label never picks the profile");
    assert_eq!(e.code, "harness_terminal_only", "{}", e.hint);
    assert!(e.hint.contains("aider") && !e.hint.contains("changed from the stock"), "{}", e.hint);
}

/// A `we-choose@1` id kept as not counting yet goes when its chat or
/// its workspace is gone for good, and only then.
#[test]
fn ids_that_never_counted_go_with_their_chat_or_workspace() {
    let _db = crate::db::scoped_for_test();
    let dir = Tmp::new("prune-ws");
    let db = crate::db::shared();
    let conn = db.lock();
    let path = dir.path().to_string_lossy().into_owned();
    conn.execute("INSERT INTO projects (id, name, path, handle) VALUES ('p-keep', 'keep', ?1, 'keep')", rusqlite::params![path]).expect("a workspace");
    conn.execute("INSERT INTO workspaces (id, project_id, name) VALUES ('w-keep', 'p-keep', 'main')", []).expect("its row");
    let name = |cid: &str| {
        conn.execute("INSERT INTO chat_session_names (provider, session_id, custom_name, pinned, updated_at) VALUES ('my-local', ?1, 'X', 0, 1)", rusqlite::params![cid]).expect("a name");
    };
    name("c-kept");
    name("c-gone-ws");
    mark_unconfirmed(&conn, "c-kept", 7, "p-keep").expect("mark");
    mark_unconfirmed(&conn, "c-gone-ws", 7, "p-gone").expect("mark");
    mark_unconfirmed(&conn, "c-no-chat", 7, "p-keep").expect("mark");
    assert_eq!(unconfirmed_since(&conn, "c-kept"), Some(7));
    prune_unconfirmed(&conn).expect("prune");
    assert_eq!(unconfirmed_since(&conn, "c-kept"), Some(7), "a chat that is still there keeps it");
    assert_eq!(unconfirmed_since(&conn, "c-gone-ws"), None, "its workspace is gone");
    assert_eq!(unconfirmed_since(&conn, "c-no-chat"), None, "its chat is gone");
    // The workspace removed for good: its ids go with it.
    drop(conn);
    crate::workspace::lifecycle::remove_workspace_db_only(&path).expect("remove the workspace");
    let conn = db.lock();
    assert_eq!(unconfirmed_since(&conn, "c-kept"), None, "left after its workspace was removed");
}
