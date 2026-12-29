//! What holds the admin agent's typing: not when, but where, and into what.

use super::super::theirs::{whose, Whose};
use super::*;

fn refused(o: &Office, address: &str, text: &str, submit: bool) -> (u16, String) {
    let (s, v) = o.write_unread(address, text, submit);
    assert_ne!(s, 200, "{v}");
    (s, code_of(&v).to_string())
}

fn is(status: u16, code: &str) -> (u16, String) {
    (status, code.to_string())
}

fn menu(question: &str) -> Value {
    let rule = "─".repeat(100);
    json!({ "rows": [rule, " Bash command", format!(" {question}"), " Do you want to proceed?", " @1 1. Yes", " @2 2. No", "", " tab to amend · esc to cancel"], "takes": "digits" })
}

/// It works in a terminal that waits for nobody, too: no question, no "needs
/// you". Bite: ask for one.
#[test]
fn it_types_where_nobody_waits() {
    let o = office();
    let t = o.bee(json!([]));
    t.shows("? for shortcuts");
    assert_eq!(o.write(&o.handle(), "go on, please", true).0, 200);
    t.wait("its text", || t.log().iter().any(|e| e["ev"] == "sent" && e["text"] == "go on, please"));
}

/// Nothing goes into a terminal it hasn't read, or read long ago. Bite: leave
/// out either.
#[test]
fn only_into_a_terminal_it_read() {
    let o = office();
    let t = o.bee(json!([yes_no()]));
    t.shows("Do you want to proceed?");
    assert_eq!(refused(&o, &o.handle(), "1", false), is(409, "read_first"));
    let (side, addr) = o.sidecar(json!([yes_no()]));
    side.shows("Do you want to proceed?");
    assert_eq!(o.read(&o.handle()).0, 200);
    assert_eq!(refused(&o, &addr, "1", false), is(409, "read_first"), "another terminal of the same agent");
    super::super::hands::age_reads_for_tests();
    assert_eq!(refused(&o, &o.handle(), "1", false), is(409, "read_first"), "too long ago");
    assert_eq!((t.keys(), side.keys()), (String::new(), String::new()));
    assert!(o.records().iter().all(|r| r.outcome != "applied"));
}

/// Another question than the one it read, one that came since and one that is
/// gone: read again. Bite: compare only the terminal.
#[test]
fn what_is_asked_has_to_be_what_it_read() {
    let o = office();
    let t = o.bee(json!([menu("rm -rf build"), menu("git push")]));
    t.shows("rm -rf build");
    assert_eq!(o.write(&o.handle(), "1", false).0, 200);
    t.shows("git push");
    assert_eq!(refused(&o, &o.handle(), "1", false), is(409, "read_first"), "the next question");
    assert_eq!(o.write(&o.handle(), "2", false).0, 200);
    t.shows("? for shortcuts");
    assert_eq!(refused(&o, &o.handle(), "1", false), is(409, "read_first"), "it is gone");
    assert_eq!(o.read(&o.handle()).0, 200);
    std::fs::write(t.dir.join("scenes"), json!({ "n": 2, "scenes": [menu("rm -rf dist")] }).to_string()).expect("scenes");
    t.shows("rm -rf dist");
    assert_eq!(refused(&o, &o.handle(), "1", false), is(409, "read_first"), "none was there when it read");
    assert_eq!(t.keys(), "3132");
}

/// One write is one answer: a second key that takes a choice would answer what
/// nobody read. Bite: let any keys through.
#[test]
fn one_write_answers_one_question() {
    let o = office();
    let t = o.bee(json!([menu("rm -rf build"), menu("git push")]));
    t.shows("rm -rf build");
    for keys in ["\r\r", "1\r1\r", "\x1b[B\r\r", "yes\r1", "\x1b\x1b", "\x1b[200~x\x1b[201~\r"] {
        assert_eq!(o.read(&o.handle()).0, 200);
        assert_eq!(refused(&o, &o.handle(), keys, false), is(400, "one_answer"), "{keys:?}");
    }
    assert_eq!(refused(&o, &o.handle(), "\x1b[B\r", true), is(400, "one_answer"), "and an Enter after that");
    assert_eq!(t.keys(), "");
    // Words at a question are pasted: their first letter picks nothing.
    assert_eq!(o.write(&o.handle(), "1 is fine", false).0, 200);
    assert_eq!(t.keys(), "1b5b3230307e312069732066696e651b5b3230317e");
}

/// The next question comes between a text and its Enter: the Enter stays out,
/// and the record says so. Bite: send it anyway, or leave `<enter>` in the row.
#[test]
fn no_enter_into_a_question_that_came_meanwhile() {
    let o = office();
    let t = o.bee(json!([menu("rm -rf build"), menu("git push")]));
    t.shows("rm -rf build");
    let (s, v) = o.write(&o.handle(), "1", true);
    assert_eq!((s, code_of(&v)), (409, "typed_without_enter"), "{v}");
    assert_eq!(t.keys(), "31");
    assert!(o.records()[0].detail.as_deref().is_some_and(|d| d.contains("\"typed\":\"1\"")), "{:?}", o.records());
}

/// A key that closed the question needs no Enter: it is done, and the row says
/// what went in. Words whose question went away meanwhile get none either, but
/// aren't done. Bite: send the Enter, or call the first one a failure.
#[test]
fn no_enter_after_the_question_is_gone() {
    let o = office();
    let t = o.bee(json!([menu("rm -rf build")]));
    t.shows("rm -rf build");
    let (s, v) = o.write(&o.handle(), "1", true);
    assert_eq!((s, &v["success"], &v["enter"]), (200, &json!(true), &json!(false)), "{v}");
    assert_eq!(t.keys(), "31");
    assert!(o.records()[0].detail.as_deref().is_some_and(|d| d.contains("\"typed\":\"1\"")), "{:?}", o.records());

    std::fs::write(t.dir.join("scenes"), json!({ "n": 2, "scenes": [menu("rm -rf dist")] }).to_string()).expect("scenes");
    t.shows("rm -rf dist");
    let dir = t.dir.clone();
    let closes = std::thread::spawn(move || {
        let until = Instant::now() + Duration::from_secs(10);
        while Instant::now() < until && std::fs::read_to_string(dir.join("log")).unwrap_or_default().matches("\"key\"").count() < 2 {
            std::thread::sleep(Duration::from_millis(5));
        }
        std::fs::write(dir.join("scenes"), json!({ "n": 3, "scenes": [] }).to_string()).expect("scenes");
    });
    let (s, v) = o.write(&o.handle(), "yes, please", true);
    closes.join().expect("the question goes away");
    assert_eq!((s, code_of(&v)), (409, "typed_without_enter"), "{v}");
    assert!(!t.keys().ends_with("0d"), "{}", t.keys());
}

/// A command that Claude held back: no text and no Enter, by its hook's word or
/// by the screen's; an Esc closes it. Bite: leave out either sign, or let `1`
/// in.
#[test]
fn a_command_claude_held_back_is_a_persons() {
    let o = office();
    let warned = {
        let mut m = menu("rm -rf *");
        m["rows"].as_array_mut().expect("rows").insert(3, json!(" │ Dangerous rm operation on working directory or its ancestor:"));
        m
    };
    for (scene, hook) in [(warned, false), (menu("rm -rf *"), true)] {
        let t = o.bee(json!([scene]));
        t.shows("rm -rf *");
        t.asks("rm -rf *", None);
        if hook {
            let body = json!({ "hook_event_name": "PermissionRequest", "tool_name": "Bash", "permission_mode": "bypassPermissions", "tool_input": { "command": "rm -rf *" } });
            super::super::theirs::on_hook(&t.sid(), "PermissionRequest", body.to_string().as_bytes(), 1);
        }
        for (text, submit) in [("1", false), ("2", false), ("\r", false), ("\x1b[B\r", false), ("no, keep it", true)] {
            assert_eq!(o.read(&o.handle()).0, 200);
            assert_eq!(refused(&o, &o.handle(), text, submit), is(403, "held_back"), "{text:?}");
        }
        assert_eq!(t.keys(), "");
        let said = o.watched();
        assert!(said.len() == 1 && said[0].contains("this one is your person's"), "{said:?}");
        assert_eq!(o.write(&o.handle(), "\x1b", false).0, 200, "an Esc is no yes");
        assert_eq!(t.keys(), "1b");
    }
}

/// What its hook said counts where nobody can read the screen, and for every
/// tool that asks although it was started to ask nothing. Bite: look for a
/// question on the screen first; or listen for commands only.
#[test]
fn a_held_back_question_nobody_can_read_is_a_persons() {
    let unreadable: Vec<String> = (0..40).map(|i| format!("  part {i} of a very long command \\")).collect();
    assert_eq!(whose("claude", &unreadable, None, true), Whose::HeldBack);
    assert_eq!(whose("claude", &unreadable, None, false), Whose::Anybodys);
    for (tool, mode, held) in [("Bash", "bypassPermissions", true), ("Write", "bypassPermissions", true), ("Edit", "bypassPermissions", true), ("Write", "default", false)] {
        let o = office();
        let t = o.bee(json!([yes_no()]));
        t.shows("Do you want to proceed?");
        let body = json!({ "hook_event_name": "PermissionRequest", "tool_name": tool, "permission_mode": mode, "tool_input": {} });
        super::super::theirs::on_hook(&t.sid(), "PermissionRequest", body.to_string().as_bytes(), chrono::Utc::now().timestamp_millis());
        // Its row hears of it after that: the word is still there.
        assert!(!super::super::theirs::held_back(&t.sid()), "nothing is asked yet");
        t.asks("x", None);
        assert_eq!(super::super::theirs::held_back(&t.sid()), held, "{tool} {mode}");
    }
}

/// Passwords, sign-ins, terms, payments; and what only talks of them. Bite:
/// drop a line of the lists.
#[test]
fn what_is_a_persons_and_what_only_sounds_like_it() {
    let rows = |s: &str| s.lines().map(str::to_string).collect::<Vec<_>>();
    let of = |harness: &str, s: &str| whose(harness, &rows(s), None, false);
    for s in ["[sudo] password for me:", "Password: ", "Enter passphrase for key '/home/me/.ssh/id':", "  │ Verification code: ▌ │", "Paste your API key:", "Enter PIN:"] {
        assert!(matches!(of("codex", &format!("$ make\n{s}")), Whose::Persons(_)), "{s}");
    }
    for s in ["The password was changed.", "tests/password_reset.rs: ok", "Spinning up:", "3 keys pressed:"] {
        assert_eq!(of("codex", &format!("$ make\n{s}")), Whose::Anybodys, "{s}");
    }
    let rule = "─".repeat(80);
    let asks = |what: &str| format!("{rule}\n Question\n {what}\n ❯ 1. Yes\n   2. No\n\n Enter to select · Esc to cancel");
    assert!(matches!(of("claude", &asks("Pay now with your credit card?")), Whose::Persons(_)));
    assert_eq!(of("claude", &asks("Run the tests in payments/?")), Whose::Anybodys);
    assert_eq!(of("claude", &asks("Start with --dangerously-skip-permissions?")), Whose::Anybodys);
    assert_eq!(of("claude", &asks("Dangerous rm operation")), Whose::HeldBack);
    // The agent's own box, whatever stands in it.
    assert_eq!(of("claude", &format!("{rule}\n❯\u{a0}change the login password\n{rule}\n  ? for shortcuts")), Whose::Anybodys);
}

/// Every first question the CLIs ask: trust in the agent's own folder is the
/// one it may answer, and only by that exact path. Bite: compare the folder's
/// name, or its parent.
#[test]
fn trust_only_in_the_agents_own_folder() {
    macro_rules! shot {
        ($n:literal) => {
            include_str!(concat!("../../../../k2-core/src/activity/fixtures/start-prompts/", $n, ".txt"))
        };
    }
    let own = "/home/alice/demo";
    for (h, s) in [("codex", shot!("codex-0.177.3-folder-trust")), ("claude", shot!("claude-2.1.356-folder-trust-subfolder")), ("agy", shot!("agy-1.6.1-folder-trust"))] {
        let rows: Vec<String> = s.lines().map(str::to_string).collect();
        assert_eq!(whose(h, &rows, Some(own), false), Whose::Anybodys, "{h}");
        for other in ["/home/alice", "/home/alice/demo/sub", "/home/alice/demo2", "/home/bob/demo", "demo", ""] {
            assert!(matches!(whose(h, &rows, Some(other), false), Whose::Persons(_)), "{h}: {other:?}");
        }
        assert!(matches!(whose(h, &rows, None, false), Whose::Persons(_)), "{h}");
    }
    // More than that folder is asked for: the same screen in Claude's words.
    let own_repository = shot!("claude-2.1.356-folder-trust-subfolder");
    for (question, yes) in [("Trust this repository and your home folder?", "Yes, I trust this repository and my home folder"), ("Trust every worktree listed in this folder, now or later?", "Yes, trust every listed worktree")] {
        let s = own_repository.replace("Trust this repository?", question).replace("Yes, I trust this repository", yes);
        let rows: Vec<String> = s.lines().map(str::to_string).collect();
        assert!(k2_core::activity::start_prompt::read("claude", &rows).is_some(), "{s}");
        assert!(matches!(whose("claude", &rows, Some(own), false), Whose::Persons(_)), "{s}");
    }
    // Gemini names no path, only the folder's last word.
    let gemini: Vec<String> = shot!("gemini-0.70.0-folder-trust").lines().map(str::to_string).collect();
    assert!(matches!(whose("gemini", &gemini, Some(own), false), Whose::Persons(_)));
    for (h, s) in [("claude", shot!("claude-2.1.353-sign-in")), ("codex", shot!("codex-0.177.3-sign-in")), ("grok", shot!("grok-1.0.116-sign-in")), ("claude", shot!("claude-2.1.353-api-key")), ("claude", shot!("claude-2.1.353-bypass")), ("agy", shot!("agy-1.6.1-terms")), ("grok", shot!("grok-1.0.122-folder-trust"))] {
        let rows: Vec<String> = s.lines().map(str::to_string).collect();
        assert!(matches!(whose(h, &rows, Some(own), false), Whose::Persons(_)), "{h}:\n{s}");
    }
}

/// A person began to write and went away: their words stay as they are. Bite:
/// drop the draft.
#[test]
fn nobodys_half_written_text_is_touched() {
    let o = office();
    let t = o.bee(json!([]));
    t.shows("? for shortcuts");
    t.live.write(b"please look at").expect("typed");
    crate::activity_store::note_client_input(&t.sid(), b"please look at");
    t.shows("please look at");
    watch::clock::set(Some(watch::now_ms() + 60_000));
    assert_eq!(o.read(&o.handle()).0, 200);
    assert_eq!(refused(&o, &o.handle(), "go on", true), is(409, "a_persons_draft"));
    // Their turn began: the box is free again.
    t.hook(json!({ "hook_event_name": "UserPromptSubmit", "session_id": "c", "prompt_id": "p1", "prompt": "please look at it" }));
    assert_eq!(o.write(&o.handle(), " it", true).0, 200);
    watch::clock::set(None);
}

/// The same question ten minutes later: one reminder, never another; a new one
/// is told as new. Bite: remind on every look, or never.
#[test]
fn one_reminder_when_nothing_came_of_it() {
    let o = office();
    let t = o.bee(json!([yes_no()]));
    t.shows("Do you want to proceed?");
    t.asks("rm -rf build", None);
    let first = o.watched();
    assert!(first.len() == 1 && first[0].contains("needs you") && !first[0].contains("still"), "{first:?}");
    let from = watch::now_ms();
    let at = |ms: i64| {
        watch::clock::set(Some(from + ms));
        o.watched()
    };
    assert!(at(book::REMIND_MS - 1_000).is_empty());
    let again = at(book::REMIND_MS + 1_000);
    assert!(again.len() == 1 && again[0].contains("still needs you"), "{again:?}");
    for ms in [31_000, book::REMIND_MS, 60 * book::REMIND_MS] {
        assert!(at(book::REMIND_MS + 1_000 + ms).is_empty(), "never again: {ms}");
    }
    watch::clock::set(None);
}

// ── calls for help ───────────────────────────────────────────────────

/// `k5 msg <to> "…"` as agent `from`'s passport sends it.
fn msg(from: &str, to: &str, text: &str, command: &str) -> (u16, Value) {
    let p: std::collections::HashMap<String, String> = [
        ("workspace", to),
        ("text", text),
        ("command", command),
        ("project_id", from),
        (crate::caller_workspace::PRINCIPAL_BOUND_KEY, "1"),
    ]
    .into_iter()
    .filter(|(_, v)| !v.is_empty())
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    let r = crate::workspace_routes::handle_workspace_msg(&p);
    (r.status[..3].parse().expect("status"), serde_json::from_str(&r.body).unwrap_or(Value::Null))
}

/// Session `sid` is workspace `ws`'s main chat, as a chat's own start writes it.
fn main_chat(ws: &str, sid: &str) {
    let db = k2_core::db::shared();
    db.lock()
        .execute(
            "INSERT INTO workspace_sessions (id, project_id, session_id, harness, owner, status, created_at, active_terminal_id) VALUES (?1, ?1, ?2, 'claude', 'user', 'running', unixepoch(), ?2)",
            rusqlite::params![ws, sid],
        )
        .expect("its chat's row");
}

/// Between the admin agent and an agent it looks after, both ways, with no
/// connection of theirs; nobody else, no command, and not once the switch is
/// off. Bite: open it for any two agents; or leave out the switch.
#[test]
fn a_call_for_help_needs_no_connection() {
    let o = office();
    super::super::calls::forget_for_tests();
    let kes = crate::caller_who::ws_handle(&o.kes);
    let (cee, _) = seed(&o._e, "cee");
    let bee = o.bee(json!([]));
    bee.shows("? for shortcuts");
    main_chat(&o.kes, &o._me.sid());
    main_chat(&o.bee, &bee.sid());
    let arrives = |(s, v): (u16, Value), way: &str| assert!(s == 200 && v["success"] == true, "{way}: {s} {v}");
    arrives(msg(&o.bee, &kes, "cee looks stuck", ""), "to the admin agent");
    arrives(msg(&o.kes, &o.handle(), "it was a question", ""), "and back");
    bee.wait("its message", || bee.log().iter().any(|e| e["ev"] == "sent" && e["text"].as_str().is_some_and(|t| t.contains("it was a question"))));
    let cee_handle = crate::caller_who::ws_handle(&cee);
    assert_eq!(msg(&o.bee, &cee_handle, "hello", "").0, 403, "two others: a connection, as before");
    assert_eq!(msg(&o.bee, &kes, "now", "/clear").0, 403, "no command");
    answers(&o.kes, false);
    assert_eq!(msg(&o.bee, &kes, "and now?", "").0, 403, "its switch is off");
    assert_eq!(msg(&o.kes, &o.handle(), "and now?", "").0, 403);
    // One that waited meanwhile: asked again where it is typed.
    assert!(!crate::typing_rights::for_workspace(Some(&o.bee), || crate::typing_rights::may_type(&o.bee, &o._me.live.0).is_ok()));
    answers(&o.kes, true);
    assert!(crate::typing_rights::for_workspace(Some(&o.bee), || crate::typing_rights::may_type(&o.bee, &o._me.live.0).is_ok()));
}

/// One agent can't flood it, and that holds nobody else back. Bite: count all
/// agents together, or none.
#[test]
fn one_agent_sends_only_so_many_calls() {
    let o = office();
    super::super::calls::forget_for_tests();
    let kes = crate::caller_who::ws_handle(&o.kes);
    let (cee, _) = seed(&o._e, "cee");
    for _ in 0..super::super::calls::CALLS {
        assert!(super::super::calls::may_send(&o.bee, &o.kes, &kes, "").is_some_and(|r| r.is_ok()));
    }
    assert_eq!(msg(&o.bee, &kes, "again", "").0, 429);
    assert!(super::super::calls::may_send(&cee, &o.kes, &kes, "").is_some_and(|r| r.is_ok()), "another agent");
    assert!((0..20).all(|_| super::super::calls::may_send(&o.kes, &o.bee, &o.handle(), "").is_some_and(|r| r.is_ok())), "it answers as often as it has to");
}

/// A Member's agent isn't its to look after: no way there, none from there.
#[test]
fn a_members_agent_has_no_such_way() {
    let o = office();
    let _member = login("memb", k2_core::connect_users::Role::Member);
    hire("user:memb", &o.bee);
    assert!(!super::super::calls::open(&o.bee, &o.kes) && !super::super::calls::open(&o.kes, &o.bee));
}
