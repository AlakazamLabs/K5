//! A Claude login that is gone: which transcript lines say so, and when it is
//! over. What the desk does with it (the Thread line, the push) is
//! `overlay_routes` `login_expired_notice_tests`.

use super::*;
use serde_json::json;

const CONV: &str = "conv";
const EXPIRED_TEXT: &str = "Login expired \u{b7} Please run /login";

fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn write(dir: &Path, lines: &[Value]) -> PathBuf {
    let path = dir.join(format!("{CONV}.jsonl"));
    std::fs::write(&path, lines.iter().map(|l| format!("{l}\n")).collect::<String>()).expect("transcript");
    path
}

fn error() -> Value {
    line_for_tests(CONV, EXPIRED_TEXT, true, 2_000)
}

fn normal(text: &str) -> Value {
    line_for_tests(CONV, text, false, 1_000)
}

fn last_of(path: &Path) -> Option<Answer> {
    last_answer(path).expect("a readable transcript").1
}

#[test]
fn only_claudes_own_error_on_the_main_thread_says_it() {
    let scratch = crate::test_support::Scratch::new();
    let read = |last: Value| last_of(&write(scratch.path(), &[normal("hello"), last]));
    let with = |k: &str, to: Value| {
        let mut v = error();
        v[k] = to;
        v
    };
    // The record as Claude Code writes it.
    assert_eq!(read(error()), Some(Answer::Failed(Gone::Expired, 2_000)));

    for (text, gone) in ERRORS {
        assert_eq!(read(line_for_tests(CONV, text, true, 2_000)), Some(Answer::Failed(*gone, 2_000)), "{text}");
    }

    // The same words where an agent or a person says them.
    let said = line_for_tests(CONV, EXPIRED_TEXT, false, 2_000);
    assert_eq!(read(said), Some(Answer::Normal(2_000)), "an agent's own answer");
    let result = json!([{ "type": "tool_result", "content": [{ "type": "text", "text": EXPIRED_TEXT }] }]);
    let mut tool = with("type", json!("user"));
    tool["message"]["content"] = result;
    for (what, last) in [
        ("a person's message", with("type", json!("user"))),
        ("a tool result", tool),
        ("a side conversation", with("isSidechain", json!(true))),
        ("a subagent", with("agentId", json!("a1"))),
        ("another conversation", with("sessionId", json!("else"))),
        ("another API error", line_for_tests(CONV, "API Error: Overloaded", true, 2_000)),
        ("more than the exact text", line_for_tests(CONV, &format!("{EXPIRED_TEXT} now"), true, 2_000)),
        ("a line with no time", with("timestamp", Value::Null)),
    ] {
        assert_eq!(read(last), Some(Answer::Normal(1_000)), "{what} is passed over");
    }
}

#[test]
fn a_long_transcript_is_read_at_its_end_only() {
    use std::io::{Seek, SeekFrom, Write};
    let scratch = crate::test_support::Scratch::new();
    let path = write(scratch.path(), &[error()]);
    let mut f = std::fs::File::options().write(true).open(&path).expect("open");
    f.set_len(300 * 1024 * 1024).expect("a sparse 300 MB");
    f.seek(SeekFrom::End(0)).expect("end");
    f.write_all(b"\n{\"type\":\"user\"}\n").expect("append");
    assert_eq!(last_of(&path), None, "the start is out of reach");
    writeln!(f, "{}", error()).expect("append");
    assert_eq!(last_of(&path), Some(Answer::Failed(Gone::Expired, 2_000)));
    assert!(last_answer(&scratch.path().join("gone.jsonl")).is_err());
}

/// The hint comes with the error and goes with the next normal answer, not
/// with the next message, and with the session's transcript.
#[test]
fn it_ends_with_the_next_normal_answer() {
    let scratch = crate::test_support::Scratch::new();
    reset_for_tests();
    let sid = uuid::Uuid::new_v4().to_string();
    let file = scratch.path().join(format!("{CONV}.jsonl"));
    let see = |line: &Value| {
        crate::test_support::append_line(&file, line);
        look(&sid, Some(&file), 0, None);
        hint(&sid)
    };
    assert_eq!(see(&normal("hello")), None);
    let told = see(&error());
    assert_eq!(told.as_deref(), Some("delivered, but its login has expired, so it can't answer"));
    let user = json!({ "type": "user", "sessionId": CONV, "message": { "content": "are you there?" } });
    assert!(see(&user).is_some(), "the next message doesn't end it");
    let back = line_for_tests(CONV, "I am back", false, 3_000);
    assert_eq!(see(&back), None);
    assert!(see(&error()).is_some());
    #[cfg(unix)]
    {
        let link = scratch.path().join("link").join(format!("{CONV}.jsonl"));
        std::fs::create_dir_all(link.parent().expect("folder")).expect("folder");
        std::os::unix::fs::symlink(&file, &link).expect("link");
        look(&sid, Some(&link), 0, None);
        assert_eq!(hint(&sid), None, "a link is no transcript");
        assert!(see(&error()).is_some());
    }
    look(&sid, None, 0, None);
    assert_eq!(hint(&sid), None, "no transcript, no claim");
}

/// Noticing touches nothing but memory: what is to be done goes to the desk,
/// and a normal answer isn't even said while nobody was told.
#[test]
fn a_look_only_notices() {
    let scratch = crate::test_support::Scratch::new();
    reset_for_tests();
    let sid = uuid::Uuid::new_v4().to_string();
    let file = scratch.path().join(format!("{CONV}.jsonl"));
    let see = |line: &Value| {
        crate::test_support::append_line(&file, line);
        look(&sid, Some(&file), 0, Some("p"));
    };
    see(&normal("hello"));
    see(&normal("hello again"));
    assert_eq!(take_words(), vec![], "no agent is out: nothing to say");
    let word = |answer| Word { session: sid.clone(), project: Some("p".into()), answer };
    see(&error());
    look(&sid, Some(&file), 0, Some("p"));
    assert_eq!(take_words(), vec![word(Answer::Failed(Gone::Expired, 2_000))], "an unchanged file is read once");
    see(&line_for_tests(CONV, "I am back", false, 3_000));
    assert_eq!(take_words(), vec![word(Answer::Normal(3_000))]);
    look(&sid, None, 0, None);
}

/// A full box: the hint stands, and the next look says it again though the
/// file is the same.
#[test]
fn a_full_box_only_delays_the_word() {
    reset_for_tests();
    let scratch = crate::test_support::Scratch::new();
    let sid = uuid::Uuid::new_v4().to_string();
    let file = write(scratch.path(), &[error()]);
    FULL.with(|f| f.store(true, Ordering::SeqCst));
    look(&sid, Some(&file), 0, None);
    assert_eq!(take_words(), vec![]);
    assert!(hint(&sid).is_some());
    FULL.with(|f| f.store(false, Ordering::SeqCst));
    look(&sid, Some(&file), 0, None);
    assert_eq!(take_words().len(), 1);
    look(&sid, Some(&file), 0, None);
    assert_eq!(take_words(), vec![], "once is enough");
    look(&sid, None, 0, None);
}

/// A word the desk panics on doesn't end the desk.
#[test]
fn the_desk_goes_on_after_a_panic() {
    let word = |session: &str| Word { session: session.into(), project: None, answer: Answer::Normal(1) };
    let mut heard = Vec::new();
    serve(vec![word("a"), word("b"), word("c")], |w| {
        assert_ne!(w.session, "b", "a word it can't take");
        heard.push(w.session.clone());
    });
    assert_eq!(heard, vec!["a".to_string(), "c".to_string()]);
}

/// The follower: an error from before this run of the session says nothing,
/// one of a session kept over a restart does.
#[test]
fn an_error_from_before_the_session_started_says_nothing() {
    reset_for_tests();
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let home = std::env::var_os("HOME").map(PathBuf::from).expect("HOME");
    let cwd = home.join("ws");
    std::fs::create_dir_all(&cwd).expect("workspace");
    let cwd = dunce::canonicalize(&cwd).expect("canonical").to_string_lossy().into_owned();
    let dir = home.join(".claude/projects").join(k2_core::chat_history::claude_project_hash(&cwd));
    std::fs::create_dir_all(&dir).expect("project dir");
    let run = |conv: &str, kept: bool, at: i64| {
        let mut line = line_for_tests(conv, EXPIRED_TEXT, true, at);
        line["cwd"] = json!(cwd);
        std::fs::write(dir.join(format!("{conv}.jsonl")), format!("{line}\n")).expect("transcript");
        let sid = uuid::Uuid::new_v4().to_string();
        if kept {
            crate::activity_transcript::note_kept(&sid);
        }
        crate::activity_store::register(crate::activity_store::SessionFacts {
            session_id: sid.clone(),
            agent_name: format!("tab-{conv}"),
            cwd: Some(cwd.clone()),
            program: Some("claude".into()),
        });
        crate::activity_transcript::note_conversation(&sid, conv);
        crate::activity_transcript::poll_all_once(now());
        let said = hint(&sid).is_some();
        crate::activity_store::unregister(&sid);
        assert_eq!(hint(&sid), None, "gone with the session");
        said
    };
    let yesterday = now() - 24 * 60 * 60 * 1000;
    assert!(!run("conv-reopened", false, yesterday));
    assert!(run("conv-kept", true, yesterday));
    assert!(run("conv-new", false, now()));
}
