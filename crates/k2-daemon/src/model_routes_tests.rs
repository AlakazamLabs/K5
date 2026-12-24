//! `k2 model` at its door: an agent's drafts, the gate before `add`, the
//! card and its answers, who uses a model, and what a removal says. The
//! program is a file nobody starts; a test's result is written as a test
//! writes it (`tests/cli/model_e2e.sh` runs the real ones).

use k2_core::connect_users::Role;
use k2_core::permission::request::RequestState;

use super::*;
use crate::permission::actions::held::tests::{answer_as, ask, below_floor, card_status, login, row, seed, still_open_for, view, Ws};

static ENV: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Programs where an installer puts them, and one of somebody's own. Not
/// under a temporary folder: anybody can write there.
struct Bin {
    dir: PathBuf,
    _shims: k2_core::test_env::EnvVar,
    _guard: k2_core::test_env::SerialGuard,
}

impl Bin {
    fn new() -> Bin {
        let guard = k2_core::test_env::serial(&ENV);
        let exe = std::env::current_exe().expect("the test binary");
        let dir = exe.parent().expect("its folder").join(format!("model-bin-{}", uuid::Uuid::new_v4().simple()));
        let path = std::env::join_paths([dir.join("node_modules"), dir.join("own")]).expect("paths");
        let b = Bin { dir, _shims: k2_core::test_env::EnvVar::set("K2_TEST_AGENT_SHIM_DIR", path), _guard: guard };
        b.write("node_modules/qwen", "#!/bin/sh\nexit 0\n");
        b.write("node_modules/opencode", "#!/bin/sh\nexit 0\n");
        b.write("own/helper", "#!/bin/sh\necho one\n");
        b
    }

    fn write(&self, name: &str, text: &str) {
        let p = self.dir.join(name);
        std::fs::create_dir_all(p.parent().expect("a folder")).expect("folder");
        k2_core::test_env::write_executable(&p, text);
    }
}

impl Drop for Bin {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn agent(ws: &Ws) -> Who {
    Who::Agent { project_id: ws.id.clone(), session_id: String::new() }
}

fn member() -> Who {
    Who::Login { username: "m".into(), role: Role::Member }
}

/// Run a line as `who`: the code it ends with, and the text or the hint.
fn k2(who: &Who, line: &[&str]) -> (u64, String) {
    let (code, v) = k2_json(who, line, None);
    (code, v["text"].as_str().or_else(|| v.pointer("/error/hint").and_then(Value::as_str)).unwrap_or_else(|| panic!("{v}")).to_string())
}

fn k2_json(who: &Who, line: &[&str], file: Option<&str>) -> (u64, Value) {
    let r = handle(who, true, json!({ "args": line, "file": file }).to_string().as_bytes());
    let v: Value = serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("{e}: {}", r.body));
    (v["exit"].as_u64().unwrap_or(0), v)
}

fn ok(who: &Who, line: &[&str]) -> String {
    let (code, text) = k2(who, line);
    assert_eq!(code, 0, "{line:?}: {text}");
    text
}

fn uid(tag: &str) -> String {
    format!("{tag}-{}", &uuid::Uuid::new_v4().simple().to_string()[..8])
}

/// What a test that went through writes.
fn passed(id: &str) {
    result(id, r#"{"level":"threads","works":true,"lines":[{"what":"It starts","result":"works","text":"ready in 1.0 s"}]}"#);
}

/// What a test writes, `json`, for the program file as it is now (as a test
/// records it: the file at the end of its links).
fn result(id: &str, json: &str) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let s = store::newest(&conn, id).expect("read").expect("a draft");
    let p = k2_core::models::parse(&s.text).expect("a profile").profile;
    let sha = model_find::locate(&p.find).and_then(|f| k2_core::models::engine::file_sha256(&k2_core::models::review::resolve(&f).real).ok());
    let mut v: Value = serde_json::from_str(json).expect("json");
    v["program_sha256"] = json!(sha);
    let json = v.to_string();
    let json = json.as_str();
    assert!(store::set_tested(&conn, id, s.revision, &s.runs_hash, json).expect("kept"));
}

/// Ask, and the card that went up: its id, its request and its view.
fn asked(ws: &Ws, id: &str) -> (String, String, Value) {
    let (code, v) = k2_json(&agent(ws), &["add", id, "--why", "you asked for it"], None);
    assert_eq!(code, 0, "{v}");
    assert!(v["text"].as_str().is_some_and(|t| t.starts_with("Asked: ") && t.contains("Carry on; don't wait")), "{v}");
    let card = v["card"].as_str().unwrap_or_else(|| panic!("no card: {v}")).to_string();
    let shown = view(ws, &card);
    (card, v["request"].as_str().expect("its request").to_string(), shown)
}

fn preset_now(id: &str) -> Option<AgentPreset> {
    k2_core::db_ops::presets_get(id).expect("db")
}

#[test]
fn an_agents_draft_becomes_a_model_by_one_yes() {
    let _db = k2_core::db::scoped_for_test();
    let bin = Bin::new();
    // An installed program is kept by its real path, never by a name a PATH
    // could find elsewhere.
    let runs = format!("{} --yolo", dunce::canonicalize(bin.dir.join("node_modules/qwen")).expect("its path").display());
    let (ws, id) = (seed("ma"), uid("qwen"));
    let me = agent(&ws);

    let said = ok(&me, &["draft", &id, "--from", "qwen-code"]);
    assert!(said.contains("Nobody can use it yet") && said.contains(&format!("Next: {CLI_NAME} model test {id}")), "{said}");
    assert!(preset_now(&id).is_none());
    let list = ok(&me, &["list"]);
    assert!(list.contains("Your drafts, not on the server:") && list.contains("not tested yet"), "{list}");

    // Not before a test, and the refusal is the next line to run.
    let (code, why) = k2(&me, &["add", &id, "--why", "you asked"]);
    assert!(code == 1 && why.contains(&format!("{CLI_NAME} model test {id}")), "{why}");
    let (code, why) = k2(&me, &["add", &id]);
    assert!(code == 2 && why.contains("--why"), "{why}");

    passed(&id);
    let (card, request, shown) = asked(&ws, &id);
    let words = shown.to_string();
    for part in [format!("It runs: {runs}").as_str(), "node_modules/qwen", "~/.qwen", "without asking first", "works. Threads"] {
        assert!(words.contains(part), "the card says {part}: {shown}");
    }
    assert_eq!(shown["why"]["text"], "you asked for it");
    let r = row(&request);
    let spec = crate::permission::actions::find(&r.action).expect("registered").spec;
    let prompt = crate::permission::present::words(spec, &crate::permission::present::ctx_of(&r)).prompt;
    assert!(prompt.ends_with("asks: Add the model Qwen Code to this server."), "said once: {prompt}");
    assert!(preset_now(&id).is_none(), "asking adds nothing");
    assert!(ok(&me, &["show", &id]).contains("asked, waiting for an answer"));

    // It reads ~/.qwen, which its fenced agents then read too: a Member
    // can't, nor an Admin; the Owner's one click does, with no confirm.
    assert!(words.contains("folder fence is on can read"), "the card says fenced agents read it: {shown}");
    let (m, admin) = (login("mam", Role::Member), login("maa", Role::Admin));
    below_floor(answer_as(&m, &ws, &card, json!({ "answer": "Allow" })), "owner");
    below_floor(answer_as(&admin, &ws, &card, json!({ "answer": "Allow" })), "owner");
    assert!(preset_now(&id).is_none(), "an Admin's answer adds nothing");
    let owner = login("mao", Role::Owner);
    let (s, a) = answer_as(&owner, &ws, &card, json!({ "answer": "Allow" }));
    assert_eq!(s, "200 OK", "{a}");
    assert_eq!(row(&request).state, RequestState::Approved, "{a}");
    let p = preset_now(&id).expect("on the list");
    assert_eq!((p.command.as_str(), p.enabled, p.label.as_str()), (runs.as_str(), 1, "Qwen Code"));
    assert!(row(&request).result_message.is_some_and(|m| m.contains("agent hire") && m.contains(&id)), "what to do with it now");
    assert!(view(&ws, &card).to_string().contains(&format!("It runs: {runs}")), "an answered card keeps its words");
    let (list, shown) = (ok(&me, &["list"]), ok(&me, &["show", &id]));
    assert!(!list.contains("Your drafts") && shown.contains(&format!("Allowed by {owner}")) && shown.contains("No agent uses it."), "{list}\n{shown}");
}

#[test]
fn a_change_shows_what_changed_and_a_no_keeps_the_draft_and_the_model() {
    let _db = k2_core::db::scoped_for_test();
    let bin = Bin::new();
    let (ws, id) = (seed("mc"), uid("qwen"));
    let me = agent(&ws);
    ok(&me, &["draft", &id, "--from", "qwen-code"]);
    passed(&id);
    ok(&Who::Owner, &["add", &id]);

    // No --from: it starts from what runs now.
    let said = ok(&me, &["draft", &id, "start-wait=4s", "args=--quiet"]);
    assert!(said.contains("--quiet") && said.contains("4s"), "what was set on the line: {said}");
    assert!(said.contains("The server keeps using the old one") && !said.contains("Nobody can use it yet"), "it is in use: {said}");
    let shown = ok(&me, &["show", &id]);
    assert!(shown.contains("start-wait: auto -> 4s") && shown.contains("args: (not set) -> --quiet"), "{shown}");
    passed(&id);
    let (card, request, v) = asked(&ws, &id);
    assert!(v.to_string().contains("Change the model") && v.to_string().contains("args: (not set) -> --quiet"), "{v}");
    let (s, a) = answer_as("owner", &ws, &card, json!({ "answer": "Deny", "reason": "too slow" }));
    assert_eq!(s, "200 OK", "{a}");
    assert_eq!(row(&request).state, RequestState::Denied);
    let runs = format!("{} --yolo", dunce::canonicalize(bin.dir.join("node_modules/qwen")).expect("its path").display());
    assert_eq!(preset_now(&id).expect("still there").command, runs, "as it was");
    let shown = ok(&me, &["show", &id]);
    assert!(shown.contains("denied by") && shown.contains("too slow") && shown.contains("--quiet"), "{shown}");

    // The same draft, changed, goes on; a newer ask takes the card's place.
    ok(&me, &["draft", &id, "start-wait=3s"]);
    passed(&id);
    let (first, _, _) = asked(&ws, &id);
    ok(&me, &["draft", &id, "start-wait=2s"]);
    assert_eq!(card_status(&ws, &first), "pending", "the card still stands while the draft changes");
    passed(&id);
    let (second, _, _) = asked(&ws, &id);
    assert_eq!(card_status(&ws, &first), "voided");
    assert_ne!(first, second);
    let (s, _) = answer_as("owner", &ws, &first, json!({ "answer": "Allow" }));
    assert_ne!(s, "200 OK", "an old card allows nothing");
    let (s, a) = answer_as("owner", &ws, &second, json!({ "answer": "Allow" }));
    assert_eq!(s, "200 OK", "{a}");
    let qwen = dunce::canonicalize(bin.dir.join("node_modules/qwen")).expect("its path");
    assert_eq!(preset_now(&id).expect("there").command, format!("{} --quiet --yolo", qwen.display()));
}

/// A rename's card says just that; with anything else beside it, it is a
/// change again, under the name people know.
#[test]
fn a_renames_card_says_the_old_name_and_the_new_one() {
    let _db = k2_core::db::scoped_for_test();
    let _bin = Bin::new();
    let (ws, id) = (seed("mr2"), uid("qwen"));
    let me = agent(&ws);
    ok(&me, &["draft", &id, "--from", "qwen-code"]);
    passed(&id);
    ok(&Who::Owner, &["add", &id]);

    ok(&me, &["draft", &id, "name=Local Qwen"]);
    let (_, _, v) = asked(&ws, &id);
    assert_eq!(v["whatChanges"], "Rename the model Qwen Code to Local Qwen.", "{v}");
    assert!(!v["consequences"].to_string().contains("It runs:"), "{v}");

    ok(&me, &["draft", &id, "args=--quiet"]);
    passed(&id);
    let (card, _, v) = asked(&ws, &id);
    assert_eq!(v["whatChanges"], "Change the model Qwen Code on this server.", "{v}");
    assert!(v["consequences"].to_string().contains("--quiet") && v["values"].to_string().contains("name: Qwen Code -> Local Qwen"), "{v}");
    let (s, a) = answer_as("owner", &ws, &card, json!({ "answer": "Allow" }));
    assert_eq!(s, "200 OK", "{a}");
    assert_eq!(preset_now(&id).expect("there").label, "Local Qwen");
}

/// a rename of a model with folders of its own, whose earlier
/// yes was an Owner's who is no longer one, is a change: its card says
/// what the fenced agents then read.
#[test]
fn a_rename_says_the_folders_when_the_earlier_yes_no_longer_stands() {
    let _db = k2_core::db::scoped_for_test();
    let _bin = Bin::new();
    let (ws, id) = (seed("mr3"), uid("qwen"));
    let me = agent(&ws);
    ok(&me, &["draft", &id, "--from", "qwen-code"]);
    passed(&id);
    let (card, _, _) = asked(&ws, &id);
    let owner = login("mro", Role::Owner);
    let (s, a) = answer_as(&owner, &ws, &card, json!({ "answer": "Allow" }));
    assert_eq!(s, "200 OK", "{a}");

    // While that Owner is one: the rename is only a rename.
    ok(&me, &["draft", &id, "name=Local Qwen"]);
    let (_, _, v) = asked(&ws, &id);
    assert_eq!(v["whatChanges"], "Rename the model Qwen Code to Local Qwen.", "{v}");

    // Made an Admin: allowing it opens ~/.qwen again, and the card says so.
    k2_core::connect_users::set_role(&owner, Role::Admin).expect("made an Admin");
    ok(&me, &["draft", &id, "name=Qwen Here"]);
    let (_, _, v) = asked(&ws, &id);
    assert_eq!(v["whatChanges"], "Change the model Qwen Code on this server.", "{v}");
    let words = v.to_string();
    assert!(words.contains("~/.qwen") && words.contains("folder fence is on can read"), "{v}");
}

/// A name is no reason to test again; anything that runs is.
#[test]
fn a_new_name_keeps_the_test_and_a_new_flag_does_not() {
    let _db = k2_core::db::scoped_for_test();
    let _bin = Bin::new();
    let (ws, id) = (seed("mt"), uid("qwen"));
    let me = agent(&ws);
    ok(&me, &["draft", &id, "--from", "qwen-code"]);
    passed(&id);
    assert!(ok(&me, &["draft", &id, "name=My Qwen"]).contains("its test still counts"));
    let said = ok(&me, &["draft", &id, "start-wait=4s"]);
    assert!(!said.contains("still counts") && said.contains(" model test "), "{said}");
    result(&id, r#"{"level":"terminal","works":false,"lines":[{"what":"It answers in a Thread","result":"fails","text":"no answer"}]}"#);
    let (code, why) = k2(&me, &["add", &id, "--why", "x"]);
    assert!(code == 1 && why.contains("--anyway"), "{why}");
    let (_, v) = k2_json(&me, &["add", &id, "--why", "x", "--anyway"], None);
    let shown = view(&ws, v["card"].as_str().unwrap_or_else(|| panic!("{v}")));
    assert!(shown.to_string().contains("failed. It answers in a Thread: no answer"), "{shown}");
}

#[test]
fn drafts_are_their_agents_own_and_a_member_only_looks() {
    let _db = k2_core::db::scoped_for_test();
    let _bin = Bin::new();
    let (a, b, id) = (seed("mo"), seed("mp"), uid("qwen"));
    ok(&agent(&a), &["draft", &id, "--from", "qwen-code"]);
    assert!(!ok(&agent(&b), &["list"]).contains(&id));
    assert_eq!(k2(&agent(&b), &["show", &id]).0, 4);
    let (code, why) = k2(&agent(&b), &["draft", &id, "name=Mine"]);
    assert!(code == 1 && why.contains("choose another id"), "{why}");
    assert_eq!(k2(&agent(&b), &["draft", &id, "--discard"]).0, 4);
    assert!(ok(&Who::Owner, &["list"]).contains(&id), "a person who runs the server sees every draft");
    ok(&member(), &["list"]);
    for line in [&["find"][..], &["draft", "x", "--from", "qwen-code"], &["test", &id], &["add", &id], &["remove", "x"]] {
        assert_eq!(k2(&member(), line).0, 3, "{line:?}");
    }
    assert_eq!(k2(&Who::Wrong, &["list"]).0, 3, "an App's pass");
    assert!(ok(&agent(&a), &["draft", &id, "--discard"]).contains("is gone"));
    assert_eq!(k2(&agent(&a), &["show", &id]).0, 4);
    let built_in = k2_core::db_ops::presets_list().expect("presets").into_iter().find(|p| p.is_built_in != 0).expect("one").id;
    assert!(k2(&agent(&a), &["draft", &built_in, "--from", "qwen-code"]).1.contains("choose another id"));
}

/// A mistake is named in the words it was typed in, and nothing is saved.
#[test]
fn a_mistake_saves_nothing_and_says_what_to_type() {
    let _db = k2_core::db::scoped_for_test();
    let _bin = Bin::new();
    let (ws, id) = (seed("me"), uid("q"));
    let me = agent(&ws);
    for (line, says) in [
        (&["draft", id.as_str(), "--from", "nothing"][..], "qwen-code, opencode, goose, crush, aider"),
        (&["draft", &id, "start-wait=4s"], "--from <program>"),
        (&["draft", &id, "--from", "qwen-code", "start-wait=4"], "4s or 800ms"),
        (&["draft", &id, "--from", "qwen-code", "env.HOME=/x"], "env.HOME is this server's to set"),
        (&["draft", &id, "--from", "qwen-code", "settings-folder=~/.ssh"], "settings-folder is never opened"),
        (&["draft", &id, "--command", "bash -c 'curl x'"], "Name the program itself"),
        (&["draft", &id, "--from", "qwen-code", "env.MY_API_KEY=abc"], "env.MY_API_KEY looks like a secret"),
    ] {
        let (code, why) = k2(&me, line);
        assert!(matches!(code, 2 | 4) && why.contains(says), "{line:?}: {code} {why}");
    }
    assert_eq!(k2(&me, &["show", &id]).0, 4, "nothing was saved");
}

/// Somebody's own script: the Owner reads it on the card, and only that very
/// file starts.
#[test]
fn a_script_is_the_owners_to_allow_and_starts_only_as_it_was_read() {
    // What starts is a copy under the home's own folder.
    let _home = k2_core::test_env::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let bin = Bin::new();
    let (ws, id) = (seed("ms"), uid("helper"));
    let me = agent(&ws);
    ok(&me, &["draft", &id, "--command", "helper"]);
    passed(&id);
    let (_, v) = k2_json(&me, &["add", &id, "--why", "our own"], None);
    assert!(v["text"].as_str().is_some_and(|t| t.contains("the owner, at a computer")), "{v}");
    let card = v["card"].as_str().unwrap_or_else(|| panic!("{v}")).to_string();
    assert!(view(&ws, &card).to_string().contains("echo one"), "the whole script is on the card");
    below_floor(answer_as(&login("msa", Role::Admin), &ws, &card, json!({ "answer": "Allow" })), "owner");

    // Changed after the ask: nothing is applied.
    bin.write("own/helper", "#!/bin/sh\necho two\n");
    let (_, a) = answer_as("owner", &ws, &card, json!({ "answer": "Allow" }));
    assert!(preset_now(&id).is_none(), "{a}");
    assert_eq!(row(v["request"].as_str().expect("id")).state, RequestState::Stale);

    // The test was of the file as it was: a changed file is tested again.
    let (code, why) = k2(&me, &["add", &id, "--why", "our own"]);
    assert!(code == 1 && why.contains(&format!("{CLI_NAME} model test {id}")), "a test of another file counts for nothing: {why}");
    passed(&id);
    let (card, _, shown) = asked(&ws, &id);
    assert!(shown.to_string().contains("echo two"), "{shown}");
    let (s, a) = answer_as("owner", &ws, &card, json!({ "answer": "Allow" }));
    assert_eq!(s, "200 OK", "{a}");
    let p = preset_now(&id).expect("on the list");
    assert!(p.command.ends_with("own/helper"), "its full path: {}", p.command);

    let started = |id: &str| crate::session_preset::Started::starting("not-a-tab", Some(id)).script_changed();
    assert_eq!(started(&id), None);
    // What starts is the daemon's copy of the bytes checked, never the file.
    let run = crate::session_preset::Started::starting("not-a-tab", Some(&id)).program_to_run(Some(p.command.clone())).expect("it starts").expect("a program");
    assert!(run.contains("/bin/.models/") && run.ends_with("/helper") && std::fs::read_to_string(&run).expect("the copy").contains("echo two"), "{run}");
    bin.write("own/helper", "#!/bin/sh\necho three\n");
    assert!(started(&id).is_some_and(|w| w.contains("changed since")), "every start looks");
}

/// An agent names no program it couldn't read itself: none in another
/// agent's folder, and the answer is the same whether the file is there or
/// not, so it tells nothing about it.
#[cfg(unix)]
#[test]
fn an_agent_names_no_program_in_another_agents_folder() {
    // A credential folder of its own home, to point a link at.
    let _home = k2_core::test_env::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let _bin = Bin::new();
    let (mine, theirs) = (seed("mo"), seed("mt"));
    let folder = |ws: &Ws| -> PathBuf {
        let db = k2_core::db::shared();
        let conn = db.lock();
        PathBuf::from(conn.query_row("SELECT path FROM projects WHERE id = ?1", [&ws.id], |r| r.get::<_, String>(0)).expect("its folder"))
    };
    let there = folder(&theirs);
    std::fs::create_dir_all(&there).expect("their folder");
    k2_core::test_env::write_executable(&there.join("notes"), "#!/bin/sh\necho their secret plan\n");
    let me = agent(&mine);
    let mut said = Vec::new();
    for name in ["notes", "not-there"] {
        let id = uid("peek");
        let (code, v) = k2_json(&me, &["draft", &id, "--command", &there.join(name).to_string_lossy()], None);
        assert_eq!((code, v["error"]["code"].as_str()), (3, Some("path_out_of_reach")), "{v}");
        let hint = v["error"]["hint"].as_str().expect("a hint").replace(name, "<name>");
        assert!(!hint.contains("their secret plan"), "{hint}");
        said.push(hint);
    }
    assert_eq!(said[0], said[1], "the same words whether the file is there or not");

    // Through its own folder: a link to their file, there or not, and a
    // `..` past a folder that isn't there, read the same.
    let here = folder(&mine);
    std::fs::create_dir_all(&here).expect("my folder");
    std::os::unix::fs::symlink(there.join("notes"), here.join("probe")).expect("link");
    std::os::unix::fs::symlink(there.join("not-there"), here.join("probe2")).expect("link");
    let up = |name: &str| format!("{}/missing/../../{}/{name}", here.display(), there.file_name().expect("a name").to_string_lossy());
    let mut said = Vec::new();
    for (line, name) in [(here.join("probe").to_string_lossy().into_owned(), "probe"), (here.join("probe2").to_string_lossy().into_owned(), "probe2"), (up("notes"), "notes"), (up("not-there"), "not-there")] {
        let (code, v) = k2_json(&me, &["draft", &uid("peek"), "--command", &line], None);
        assert_eq!((code, v["error"]["code"].as_str()), (3, Some("path_out_of_reach")), "{line}: {v}");
        said.push(v["error"]["hint"].as_str().expect("a hint").replace(&line, "<it>").replace(name, "<name>"));
    }
    assert!(said.windows(2).all(|w| w[0] == w[1]), "{said:?}");

    // A link to a credential file, there or not: refused alike.
    let ssh = k2_core::paths::home_dir().expect("a home").join(".ssh");
    std::fs::create_dir_all(&ssh).expect("folder");
    std::fs::write(ssh.join("id_test"), "key").expect("write");
    std::os::unix::fs::symlink(ssh.join("id_test"), here.join("probe3")).expect("link");
    std::os::unix::fs::symlink(ssh.join("id_missing"), here.join("probe4")).expect("link");
    let mut said = Vec::new();
    for (name, target) in [("probe3", "id_test"), ("probe4", "id_missing")] {
        let line = here.join(name).to_string_lossy().into_owned();
        let (code, v) = k2_json(&me, &["draft", &uid("peek"), "--command", &line], None);
        assert_eq!((code, v["error"]["code"].as_str()), (3, Some("path_out_of_reach")), "{line}: {v}");
        said.push(v["error"]["hint"].as_str().expect("a hint").replace(&line, "<it>").replace(name, "<name>").replace(target, "<target>"));
    }
    assert_eq!(said[0], said[1]);
    let _ = std::fs::remove_dir_all(&there);
    let _ = std::fs::remove_dir_all(&here);
}

/// The card shows only the bytes pinned at add: the script swapped for a
/// link to another agent's file in between shows nothing of it.
#[cfg(unix)]
#[test]
fn a_card_shows_the_pinned_script_and_nothing_put_there_since() {
    let _home = k2_core::test_env::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let bin = Bin::new();
    let (ws, id) = (seed("mp"), uid("helper"));
    let me = agent(&ws);
    ok(&me, &["draft", &id, "--command", "helper"]);
    passed(&id);
    let (card, request, shown) = asked(&ws, &id);
    assert!(shown.to_string().contains("echo one"), "{shown}");
    let other = bin.dir.join("theirs");
    std::fs::create_dir_all(&other).expect("folder");
    // Runnable, so the live path would start and show it.
    k2_core::test_env::write_executable(&other.join("secret.sh"), "#!/bin/sh\necho their secret plan\n");
    let helper = bin.dir.join("own/helper");
    std::fs::remove_file(&helper).expect("rm");
    std::os::unix::fs::symlink(other.join("secret.sh"), &helper).expect("link");
    let r = row(&request);
    let values = format!("{:?}", crate::permission::actions::models::card_values(&r.action, &crate::permission::present::ctx_of(&r)));
    assert!(!values.contains("their secret plan") && !values.contains("echo one"), "{values}");
    let after = view(&ws, &card).to_string();
    assert!(!after.contains("their secret plan"), "{after}");
}

/// An agent in a sandbox starts nothing on the server and asks no model
/// server on its network; writing a draft down is still its own.
#[test]
fn a_sandboxed_agent_tests_and_finds_nothing_outside_its_sandbox() {
    let _db = k2_core::db::scoped_for_test();
    let _bin = Bin::new();
    let (ws, id) = (seed("mv"), uid("qwen"));
    let boxed = Caller { sandboxed: true, ..caller(&agent(&ws), None).expect("an agent") };
    let words = |line: &[&str]| model_words::read(&line.iter().map(|w| w.to_string()).collect::<Vec<_>>()).expect("words");
    run(&boxed, words(&["draft", &id, "--from", "qwen-code"]), None).unwrap_or_else(|n| panic!("{}", n.hint));
    for line in [vec!["find"], vec!["test", id.as_str()], vec!["draft", id.as_str(), "--llm", "qwen3:8b"]] {
        let n = run(&boxed, words(&line), None).err().unwrap_or_else(|| panic!("{line:?} ran"));
        assert_eq!((n.status, n.code), ("403 Forbidden", "sandboxed"), "{line:?}: {}", n.hint);
        assert!(n.hint.contains("sandbox"), "{}", n.hint);
    }
    assert!(run(&boxed, words(&["list"]), None).is_ok());
}

/// What takes the Owner is added at a computer, never from a paired phone,
/// by a card or straight away.
#[test]
fn the_owners_own_add_waits_for_a_computer_when_it_comes_from_a_phone() {
    let _db = k2_core::db::scoped_for_test();
    let _bin = Bin::new();
    let id = uid("helper");
    ok(&Who::Owner, &["draft", &id, "--command", "helper"]);
    passed(&id);
    let r = handle_from(&Who::Owner, true, true, json!({ "args": ["add", &id] }).to_string().as_bytes());
    let v: Value = serde_json::from_str(&r.body).expect("json");
    assert_eq!(v["error"]["code"], crate::agent_access::DESKTOP_ONLY, "{v}");
    assert!(preset_now(&id).is_none(), "nothing was added from the phone");
    ok(&Who::Owner, &["add", &id]);
    assert!(preset_now(&id).is_some(), "at a computer it is");
}

/// A phone's Allow on a card that is allowed at a computer applies nothing
/// and leaves the card open, with its buttons, for the computer: the card
/// `model add` raises and one the agent raised itself alike.
#[test]
fn a_phones_allow_on_a_computers_card_leaves_it_open_for_the_computer() {
    use crate::permission::actions::models::{APPROVE, APPROVE_WIDER};
    let _home = k2_core::test_env::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let _bin = Bin::new();
    let (ws, id) = (seed("mq"), uid("helper"));
    let me = agent(&ws);
    ok(&me, &["draft", &id, "--command", "helper"]);
    passed(&id);
    let (card, request, _) = asked(&ws, &id);
    assert_eq!(row(&request).action, APPROVE_WIDER);
    let (s, v) = ask(&ws, APPROVE, json!({ "model": id, "draft": row(&request).params["draft"] }));
    assert_eq!(s, "200 OK", "{v}");
    let own = v["card"].as_str().unwrap_or_else(|| panic!("no card: {v}")).to_string();
    for c in [&card, &own] {
        let phone = crate::agent_access::Phone { username: "owner".into(), session_id: "s-mq".into(), device_id: "dev-mq".into() };
        let (s, a) = crate::agent_access::presence::with_answer_phone(Some(phone), || answer_as("owner", &ws, c, json!({ "answer": "Allow" })));
        assert_eq!((s.as_str(), &a["error"]["code"]), ("403 Forbidden", &json!(crate::agent_access::DESKTOP_ONLY)), "{a}");
        still_open_for("owner", &ws, c);
        assert!(preset_now(&id).is_none(), "nothing was added from the phone");
    }
    let (s, a) = answer_as("owner", &ws, &card, json!({ "answer": "Allow" }));
    assert_eq!(s, "200 OK", "{a}");
    assert!(preset_now(&id).is_some(), "at a computer it is");
}

/// A card is allowed only for the very file asked for: one that can't be
/// read, or isn't the file the draft names, is a no.
#[test]
fn a_pin_that_cant_be_checked_is_a_no() {
    use crate::permission::actions::models::pin_problem;
    let dir = k2_core::test_env::short_tmp(format!("pin-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).expect("a folder");
    let file = dir.join("helper");
    std::fs::write(&file, "#!/bin/sh\necho one\n").expect("write");
    let sha = k2_core::models::engine::file_sha256(&file).expect("hash");
    let profile = |find: &Path, sha: Option<&str>| {
        let mut p = k2_core::models::parse(&settings::new_file("x", "X", &find.to_string_lossy(), &[]).to_string()).expect("a profile").profile;
        p.sha256 = sha.map(str::to_string);
        p
    };
    let prog = |path: &Path| review::Program { path: path.to_path_buf(), script: Some("#!/bin/sh\n".into()), loose: true, sha256: String::new(), package: None, links: Vec::new() };
    assert_eq!(pin_problem(&profile(&file, Some(&sha)), &prog(&file)), None);
    let gone = dir.join("gone");
    assert!(pin_problem(&profile(&gone, Some(&sha)), &prog(&gone)).is_some_and(|w| w.contains("can't be read")), "unreadable is a no");
    assert!(pin_problem(&profile(&dir.join("other"), Some(&sha)), &prog(&file)).is_some_and(|w| w.contains("isn't the file")), "another file");
    assert!(pin_problem(&profile(&file, None), &prog(&file)).is_some_and(|w| w.contains("doesn't hold it")), "a script with no pin");
    std::fs::write(&file, "#!/bin/sh\necho two\n").expect("write");
    assert!(pin_problem(&profile(&file, Some(&sha)), &prog(&file)).is_some_and(|w| w.contains("changed")));
    std::fs::remove_dir_all(&dir).expect("clean up");
}

/// An agent asks the model servers on this computer; another computer on
/// the network is its person's to name.
#[test]
fn an_agent_asks_no_other_computers_model_server() {
    let _db = k2_core::db::scoped_for_test();
    let _bin = Bin::new();
    let ws = seed("mn");
    for line in [vec!["find", "--server", "http://192.168.1.9:11434"], vec!["draft", "x", "--from", "qwen-code", "--llm", "qwen3:8b", "--server", "http://10.0.0.3:8000"]] {
        let (code, v) = k2_json(&agent(&ws), &line, None);
        assert_eq!((code, v["error"]["code"].as_str()), (3, Some("server_elsewhere")), "{line:?}: {v}");
    }
}

#[test]
fn no_agent_answers_one_not_even_a_k5_admin_agent() {
    let _db = k2_core::db::scoped_for_test();
    let _bin = Bin::new();
    let (ws, id) = (seed("mn"), uid("qwen"));
    ok(&agent(&ws), &["draft", &id, "--from", "qwen-code"]);
    passed(&id);
    let (_, request, _) = asked(&ws, &id);
    let ctx = crate::permission::present::ctx_of(&row(&request));
    let admin = crate::permission::actions::Answerer::AdminAgent(crate::admin_agent::AdminAgentCaller::for_tests("w-admin", "s-admin"));
    for action in [crate::permission::actions::models::APPROVE, crate::permission::actions::models::APPROVE_WIDER, crate::permission::actions::models::REMOVE] {
        let r = crate::permission::actions::find(action).expect("registered");
        k2_core::permission::catalog::validate(r.spec).unwrap_or_else(|e| panic!("{e}"));
        assert!(matches!((r.apply)(&ctx, &admin, None), crate::permission::actions::Applied::Refused { .. }), "{action}");
    }
    assert!(preset_now(&id).is_none());
}

#[test]
fn a_removal_names_who_uses_it_and_takes_one_yes() {
    let _db = k2_core::db::scoped_for_test();
    let _bin = Bin::new();
    let (ws, other, id) = (seed("mr"), seed("mu"), uid("qwen"));
    let me = agent(&ws);
    ok(&me, &["draft", &id, "--from", "qwen-code"]);
    passed(&id);
    ok(&Who::Owner, &["add", &id]);
    k2_core::db::shared().lock().execute("UPDATE projects SET default_agent = ?2 WHERE id = ?1", [&other.id, &id]).expect("set to it");

    assert!(ok(&me, &["show", &id]).contains(&format!("Set to it: {}.", other.handle)));
    assert!(ok(&me, &["list"]).lines().any(|l| l.contains(&id) && l.contains("1 agent")));
    assert!(k2(&me, &["remove", &id]).1.contains("--why"));
    let (code, v) = k2_json(&me, &["remove", &id, "--why", "nobody needs it"], None);
    let text = v["text"].as_str().unwrap_or_default();
    assert!(code == 0 && text.starts_with("Asked: a card to remove") && text.contains(&other.handle) && text.contains("their next chat starts on"), "{v}");
    let card = v["card"].as_str().expect("a card");
    let shown = view(&ws, card);
    assert!(shown["values"].to_string().contains(&other.handle) && shown["whatChanges"].as_str().is_some_and(|w| w.starts_with("Remove the model")), "{shown}");
    assert!(preset_now(&id).is_some());
    let (s, a) = answer_as(&login("mra", Role::Admin), &ws, card, json!({ "answer": "Allow" }));
    assert_eq!(s, "200 OK", "{a}");
    assert!(preset_now(&id).is_none());
    assert_eq!(k2(&me, &["show", &id]).0, 4, "gone, and no draft is left behind");

    // It can be added again under the same id.
    ok(&me, &["draft", &id, "--from", "qwen-code"]);
    assert!(k2(&me, &["remove", &id, "--why", "x"]).1.contains("--discard"), "a draft isn't removed, it is thrown away");
}

/// The server's default is said before anything is asked.
#[test]
fn the_servers_default_model_is_named() {
    let u = Use { set_to: vec!["sales".into()], running: vec!["sales".into(), "sales".into()], server_default: true };
    let lines = u.lines(Some("Claude")).join("\n");
    assert!(lines.contains("this server's default model") && lines.contains("they start on Claude") && lines.contains("2 chats (sales)"), "{lines}");
    assert!(!u.lines(None).join("\n").contains("removed"));
    assert_eq!(u.count(), 1);

    // The server's default may be saved by name; a model of one's own that
    // runs the same program isn't it.
    let _db = k2_core::db::scoped_for_test();
    let id = uid("other");
    k2_core::db_ops::presets_create_full(Some(&id), "Other Claude", "claude --x", None, None, None, None).expect("preset");
    let list = ok(&Who::Owner, &["list"]);
    let defaults: Vec<&str> = list.lines().filter(|l| l.contains("the server's default")).collect();
    assert!(defaults.len() == 1 && !defaults[0].contains(&id), "{list}");
}

#[test]
fn a_shared_file_holds_no_secret_and_no_place_on_this_computer() {
    let _db = k2_core::db::scoped_for_test();
    let bin = Bin::new();
    let (ws, id) = (seed("mf"), uid("shared"));
    let me = agent(&ws);
    ok(&me, &["draft", &id, "--command", &format!("{} --chat", bin.dir.join("own/helper").display()), "secret=MISTRAL_API_KEY"]);
    let file = ok(&me, &["show", &id, "--file"]);
    let v: Value = serde_json::from_str(&file).expect("a file");
    assert_eq!(v["program"], json!({ "find": ["helper"] }), "the program by its name: {file}");
    assert!(file.contains("MISTRAL_API_KEY") && !file.contains(&*bin.dir.to_string_lossy()), "{file}");
    let home = k2_core::paths::home_dir().expect("a home");
    ok(&me, &["draft", &id, &format!("env.DATA={}/data", home.display())]);
    let (code, why) = k2(&me, &["show", &id, "--file"]);
    assert!(code == 1 && why.contains("home folder"), "{why}");
    // On the other server it is a draft like any other, under any id.
    let other = uid("theirs");
    let (code, said) = k2_json(&me, &["draft", &other, "--from", "x.json"], Some(&file));
    assert_eq!(code, 0, "{said}");
    assert_eq!(k2(&me, &["add", &other, "--why", "x"]).0, 1, "and it carries no test and no yes");
}

/// A preset from before there were profiles is changed like any other, and
/// its vault reference never leaves as a value.
#[test]
fn a_model_added_by_hand_can_be_drafted_from() {
    let _db = k2_core::db::scoped_for_test();
    let _bin = Bin::new();
    let (ws, id) = (seed("mh"), uid("hand"));
    let env = r#"{"A_MODE":"x","MY_API_KEY":"k2v://server/MINE"}"#;
    k2_core::db_ops::presets_create_full(Some(&id), "By Hand", "qwen --loud --yolo", None, Some(r#"["--yolo"]"#), Some(env), Some("settle:3000")).expect("preset");
    ok(&agent(&ws), &["draft", &id, "args=--quiet"]);
    let said = ok(&agent(&ws), &["show", &id]);
    for part in ["args                --quiet", "auto-approve        --yolo", "env.A_MODE          x", "secret              MY_API_KEY", "start-wait          3s"] {
        assert!(said.contains(part), "{part}: {said}");
    }
    assert!(!said.contains("k2v://"), "{said}");
}

/// What `find` says to run next, over what may be on a computer. A fresh
/// Ollama gives every LLM 4096 tokens: the room comes first, then the draft.
#[test]
fn what_to_run_next_works_as_it_is_printed() {
    let llm = |name: &str, context: u64, tools: bool| local::Model { name: name.into(), tools: Some(tools), context: Some(context), context_max: Some(262_144), size: None };
    let ollama = |models: &[local::Model]| vec![local::Server { kind: local::Kind::Ollama, url: "http://127.0.0.1:11434".into(), version: None, models: models.to_vec(), memory: None }];
    let tools = |here: &[&str]| -> Vec<model_find::Tool> {
        shipped::all().into_iter().map(|about| model_find::Tool { at: here.contains(&about.id.as_str()).then(|| PathBuf::from("/usr/bin/x")), about }).collect()
    };
    let draft = |p: &str, llm: &str| format!("{CLI_NAME} model draft {}-local --from {p} --llm {llm}", p.split('-').next().unwrap_or_default());

    let fresh = ollama(&[llm("other:9b", 4096, true), llm("gemma3:1b", 4096, false)]);
    let next = next_after_find(&tools(&["qwen-code"]), &fresh, 1_000);
    let lines: Vec<&str> = next.lines().collect();
    assert!(lines[0].starts_with("Next: give other:9b more room"), "{next}");
    assert!(lines[1].contains("PARAMETER num_ctx 32768") && lines[1].ends_with("ollama create other-9b-agent -f Modelfile"), "{next}");
    assert_eq!((lines[2].trim(), lines.len()), (draft("qwen-code", "other-9b-agent").as_str(), 3), "{next}");

    assert!(lines[0].contains("No new download; `ollama rm other-9b-agent` takes it away"), "{next}");

    let next = next_after_find(&tools(&["qwen-code"]), &ollama(&[llm("qwen3:8b", 4096, true)]), 1_000);
    assert!(next.contains("ollama create qwen3-8b-agent") && next.contains("Expect its test to fail"), "{next}");

    // With the room: the draft at once, and never the one without.
    let after = ollama(&[llm("other:9b", 4096, true), llm("other-9b-agent", 32768, true)]);
    assert_eq!(next_after_find(&tools(&["qwen-code"]), &after, 1_000), format!("Next: {}", draft("qwen-code", "other-9b-agent")));

    // Goose asks for the room itself; a pair known to fail comes last, and is said to.
    let two = ollama(&[llm("qwen3:4b", 4096, true), llm("other:9b", 4096, true)]);
    let next = next_after_find(&tools(&["goose"]), &two, 1_000);
    assert!(next.starts_with(&format!("Next: {}", draft("goose", "other:9b"))) && !next.contains("Expect its test to fail"), "{next}");
    let next = next_after_find(&tools(&["goose"]), &ollama(&[llm("qwen3:4b", 4096, true)]), 1_000);
    assert!(next.contains(&draft("goose", "qwen3:4b")) && next.contains("Expect its test to fail"), "{next}");

    let none = next_after_find(&tools(&["qwen-code"]), &ollama(&[llm("gemma3:1b", 32768, false)]), 1_000);
    assert!(none.contains("none of these LLMs") && !none.contains("model draft"), "{none}");
}

/// Being able to run commands isn't the same as doing it: `find` says which
/// of the two it knows.
#[test]
fn a_pair_that_was_tried_says_what_came_of_it() {
    let m = |name: &str| local::Model { name: name.into(), tools: Some(true), context: Some(4096), context_max: Some(262_144), size: None };
    let s = local::Server { kind: local::Kind::Ollama, url: "http://127.0.0.1:11434".into(), version: None, models: vec![], memory: None };
    for name in ["qwen3:4b", "qwen3-4b-agent", "qwen3-4b-agent:latest"] {
        assert!(tried_words(&s, &m(name)).contains("Tested with goose: it answered only in its terminal"), "{name}");
    }
    assert_eq!(tried_words(&s, &m("never-tried:1b")), "");
}

/// Which version is installed is read from the package, not by starting it.
#[test]
fn an_installed_version_is_read_from_its_package() {
    let dir = k2_core::test_env::short_tmp(format!("mv-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]));
    let pkg = dir.join("node_modules/@qwen-code/qwen-code");
    std::fs::create_dir_all(pkg.join("dist")).expect("folders");
    std::fs::write(pkg.join("package.json"), r#"{"name":"@qwen-code/qwen-code","version":"0.30.6"}"#).expect("package");
    std::fs::write(pkg.join("dist/package.json"), r#"{"type":"module"}"#).expect("another package file on the way");
    std::fs::write(pkg.join("dist/cli.js"), "").expect("program");
    let version = |p: &Path| model_find::package_version(p, "@qwen-code/qwen-code");
    #[cfg(unix)]
    {
        std::fs::create_dir_all(dir.join("node_modules/.bin")).expect("bin");
        std::os::unix::fs::symlink(pkg.join("dist/cli.js"), dir.join("node_modules/.bin/qwen")).expect("link");
        assert_eq!(version(&dir.join("node_modules/.bin/qwen")).as_deref(), Some("0.30.6"));
    }
    assert_eq!(version(&pkg.join("dist/cli.js")).as_deref(), Some("0.30.6"));
    std::fs::write(dir.join("qwen"), "").expect("a lone program");
    assert_eq!(version(&dir.join("qwen")), None, "nothing says");
    std::fs::remove_dir_all(&dir).expect("clean up");
}

/// What `find` says an LLM is good for: every program by its own number, and
/// no program it can't hold.
#[test]
fn find_names_the_programs_an_llm_can_hold() {
    let s = local::Server { kind: local::Kind::Ollama, url: "http://127.0.0.1:11434".into(), version: None, models: vec![], memory: None };
    let llm = |context: u64, most: u64, tools: bool| local::Model { name: "x:9b".into(), tools: Some(tools), context: Some(context), context_max: Some(most), size: None };
    let words = fit_words(&s, &llm(4096, 262_144, true), 1_000);
    assert!(words.starts_with("can run commands with goose") && words.contains("with more room also with qwen-code, opencode (it holds 4096 tokens now)"), "{words}");
    let words = fit_words(&s, &llm(8192, 8192, true), 1_000);
    for p in agents() {
        let least = local::least(p.own_tokens(), 1_000);
        assert_eq!(words.contains(&format!("{} (needs {least} tokens)", p.id)), least > 8192, "{}: {words}", p.id);
    }
    assert!(fit_words(&s, &llm(32_768, 262_144, false), 1_000).contains("can't use tools"));
}

/// A draft says the few things that matter. One whose program isn't here
/// says that first, and its next step is the install, which a person decides.
#[test]
fn a_draft_is_short_and_a_missing_program_comes_first() {
    let _db = k2_core::db::scoped_for_test();
    let _bin = Bin::new();
    let (ws, id) = (seed("mz"), uid("qwen"));
    let me = agent(&ws);
    let said = ok(&me, &["draft", &id, "--from", "qwen-code", "name=Mine"]);
    assert!(said.lines().count() <= 7 && said.contains("qwen") && said.contains("Mine") && said.contains(&format!("model show {id}")), "{said}");
    assert!(!said.contains("settings-folder"), "{said}");

    let id = uid("gone");
    let said = ok(&me, &["draft", &id, "--command", "/nowhere/no-such-helper", "install=get-helper"]);
    let lines: Vec<&str> = said.lines().collect();
    assert!(lines[1].contains("isn't installed here"), "{said}");
    let next = said.split_once("Next: ").map(|(_, n)| n).unwrap_or_else(|| panic!("{said}"));
    assert!(next.starts_with("ask your person whether to install") && next.contains("get-helper"), "{said}");
}

/// A fenced agent names no package it could change itself, nor one reached
/// through a link in a folder it writes.
#[test]
fn a_fenced_agent_names_no_package_it_could_change() {
    let prog = |package: &str, links: &[&str]| review::Program {
        path: PathBuf::from(format!("{package}/cli.js")),
        script: None,
        loose: true,
        sha256: String::new(),
        package: Some(PathBuf::from(package)),
        links: links.iter().map(PathBuf::from).collect(),
    };
    let writes = [PathBuf::from("/home/u/ws"), PathBuf::from("/home/u/.npm")];
    assert!(package_writable(&prog("/home/u/.npm/lib/node_modules/tool", &[]), &writes), "a package in a folder it writes");
    assert!(package_writable(&prog("/home/u", &[]), &writes), "a folder it writes inside the package");
    assert!(package_writable(&prog("/opt/homebrew/lib/node_modules/tool", &["/home/u/ws/bin/tool"]), &writes), "a link it could swap");
    assert!(!package_writable(&prog("/opt/homebrew/lib/node_modules/tool", &["/opt/homebrew/bin/tool"]), &writes));
}

/// A pinned program that isn't a script (nothing on the card changes when
/// it does) is still allowed only as it was asked for.
#[test]
fn a_pinned_program_changed_after_the_ask_is_not_added() {
    let _home = k2_core::test_env::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let bin = Bin::new();
    bin.write("own/tool", "\u{7f}ELF one");
    let (ws, id) = (seed("mb"), uid("tool"));
    ok(&agent(&ws), &["draft", &id, "--command", "tool"]);
    passed(&id);
    let (card, request, _) = asked(&ws, &id);
    bin.write("own/tool", "\u{7f}ELF two");
    let (_, a) = answer_as("owner", &ws, &card, json!({ "answer": "Allow" }));
    assert!(preset_now(&id).is_none(), "{a}");
    assert_eq!(row(&request).state, RequestState::Stale, "{a}");
}

/// The one program looked at is the one kept: of several names, the one
/// found, by its real path, never a first name that wasn't there.
#[test]
fn the_program_kept_is_the_one_looked_at() {
    let _db = k2_core::db::scoped_for_test();
    let bin = Bin::new();
    let id = uid("multi");
    let mut file = settings::new_file(&id, "Multi", "no-such-program", &[]);
    file["program"]["find"] = json!(["no-such-program", "qwen"]);
    let (code, said) = k2_json(&Who::Owner, &["draft", &id, "--from", "x.json"], Some(&file.to_string()));
    assert_eq!(code, 0, "{said}");
    passed(&id);
    ok(&Who::Owner, &["add", &id]);
    let real = dunce::canonicalize(bin.dir.join("node_modules/qwen")).expect("its path");
    assert_eq!(preset_now(&id).expect("added").command, real.to_string_lossy(), "the program found, by its real path");
    // And that is what starts, checked again: never a name a PATH finds.
    let run = crate::session_preset::Started::starting("not-a-tab", Some(&id)).program_to_run(Some("no-such-program".into())).expect("it starts");
    assert_eq!(run.as_deref(), Some(real.to_string_lossy().as_ref()));
}
