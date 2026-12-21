//! `k5-cli model` against the shell CLI's `cli/k2`, on the parity
//! rig ([`common::parity`]): the same requests, stdout, stderr and exit
//! code. The daemon reads the words, so what is held here is that both hand
//! them over alike and print what comes back alike: text, `--json`, a test
//! that is followed, every kind of refusal, `--from <file>`, the old name
//! `preset`, and help that never acts.

#![cfg(unix)]

mod common;

use common::parity::*;
use common::stub::Reply;

const VERB: &str = "model";

const LIST: &str = r#"{"models":[],"ok":true,"text":"On this server, ready to use:\n  claude  Claude  Full  2 agents"}"#;
const ASKED: &str = r#"{"asked":true,"card":"c1","ok":true,"text":"Asked: a card to add qwen-local is on your person's Thread (helper)."}"#;
const STARTED: &str = r#"{"ok":true,"text":"Testing qwen-local.","wait":["r1","0"]}"#;
const MORE: &str = r#"{"ok":true,"text":"Works   It starts","wait":["r1","1"]}"#;
const NOTHING_NEW: &str = r#"{"ok":true,"text":"","wait":["r1","1"]}"#;
const DONE: &str = r#"{"exit":0,"ok":true,"text":"Result: it works.","works":true}"#;
const FAILED: &str = r#"{"exit":1,"ok":true,"text":"Result: it doesn't work yet.","works":false}"#;
const USAGE: &str = r#"{"error":{"code":"usage","hint":"k2 model test takes the model's id first"},"exit":2,"ok":false}"#;
const MISSING: &str = r#"{"error":{"code":"not_found","hint":"there is no model called x"},"exit":4,"ok":false}"#;
const REFUSED: &str = r#"{"ok":false,"error":{"code":"owner_only","hint":"this one takes the server's owner"},"exit":3,"permission":{"requestable":false,"hint":"A person does it."}}"#;

fn with(env: Vec<(&'static str, String)>, c: Case) -> Case {
    Case { env, ..c }
}

fn compared(compare: Compare, c: Case) -> Case {
    Case { compare, ..c }
}

fn leak(args: &[&'static str]) -> &'static [&'static str] {
    Box::leak(args.to_vec().into_boxed_slice())
}

#[test]
fn model_prints_what_the_daemon_says() {
    let rig = Rig::new(VERB, "said");
    let cases = [
        // covers: model
        ("the bare noun", &[][..], vec![ok(LIST)], 0),
        ("list", &["list"], vec![ok(LIST)], 0),
        // covers: model --json
        ("list --json", &["list", "--json"], vec![ok(LIST)], 0),
        ("add, asked", &["add", "qwen-local", "--why", "you asked: \"it\" \u{2026}"], vec![ok(ASKED)], 0),
        ("settings with quotes and spaces", &["draft", "q", "args=--a \"b c\"", "send-keys=paste return"], vec![ok(LIST)], 0),
        ("a word it doesn't know", &["frobnicate"], vec![Reply::Answer(400, USAGE.into())], 2),
        ("no such model", &["show", "x"], vec![Reply::Answer(404, MISSING.into())], 4),
        ("no such model, as JSON", &["show", "x", "--json"], vec![Reply::Answer(404, MISSING.into())], 4),
        ("not yours to do", &["add", "x"], vec![Reply::Answer(403, REFUSED.into())], 3),
        ("an older server", &["find"], vec![Reply::Answer(404, r#"{"error":"not_found"}"#.into())], 1),
        ("an older server, as JSON", &["find", "--json"], vec![Reply::Answer(404, r#"{"error":"not_found"}"#.into())], 1),
        ("no JSON", &["list"], vec![Reply::Answer(502, "<html>".into())], 1),
        ("no JSON, with --json", &["list", "--json"], vec![Reply::Answer(502, "<html>".into())], 1),
        ("a list", &["list"], vec![ok("[1]")], 1),
    ];
    for (name, args, replies, exit) in cases {
        let n = replies.len();
        rig.check(&case(name, leak(args), &[], replies, owner_and_port, exit, n));
    }
}

/// A test is asked again with `_wait` until it is over, and each part is
/// printed as it comes; with `--json` only the end is.
#[test]
fn a_test_is_followed_to_its_end() {
    let rig = Rig::new(VERB, "followed");
    let steps = |last: &str| vec![ok(STARTED), ok(MORE), ok(NOTHING_NEW), ok(last)];
    rig.check(&case("works", &["test", "qwen-local"], &[], steps(DONE), owner_and_port, 0, 4));
    rig.check(&case("fails", &["test", "qwen-local", "--minutes", "1"], &[], steps(FAILED), owner_and_port, 1, 4));
    rig.check(&case("as JSON", &["test", "qwen-local", "--json"], &[], steps(FAILED), owner_and_port, 1, 4));
    rig.check(&case("refused on the way", &["test", "qwen-local"], &[], vec![ok(STARTED), Reply::Answer(404, MISSING.into())], owner_and_port, 4, 2));
}

/// A look that gets no answer is asked again: the test goes on without it.
/// Five in a row end it. The first request is never sent twice.
#[test]
fn a_lost_look_is_asked_again() {
    let rig = Rig::new(VERB, "lost");
    rig.check(&case("one lost", &["test", "qwen-local"], &[], vec![ok(STARTED), Reply::Close, ok(MORE), ok(DONE)], owner_and_port, 0, 4));
    let gone = || (0..6).map(|_| Reply::Close);
    rig.check(&case("gone", &["test", "qwen-local"], &[], std::iter::once(ok(STARTED)).chain(gone()).collect(), owner_and_port, 1, 7));
    rig.check(&case("the first one", &["test", "qwen-local"], &[], vec![Reply::Close], owner_and_port, 1, 1));
}

/// `--from` with a path reads the file here; a name goes as it is.
#[test]
fn a_file_is_read_and_a_name_is_not() {
    let rig = Rig::new(VERB, "file");
    rig.check(&case("a name", &["draft", "q", "--from", "qwen-code"], &[], vec![ok(LIST)], owner_and_port, 0, 1));
    rig.check(&case("no such file", &["draft", "q", "--from", "/nowhere/q.json"], &[], vec![], owner_and_port, 2, 0));
    rig.check(&case("a folder", &["draft", "q", "--from=/"], &[], vec![], owner_and_port, 2, 0));
    let dir = std::env::temp_dir().join(format!("model-parity-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a folder");
    let file = |name: &str, bytes: &[u8]| -> &'static str {
        let p = dir.join(name);
        std::fs::write(&p, bytes).expect("write");
        Box::leak(p.to_string_lossy().into_owned().into_boxed_str())
    };
    let good = file("q.json", "{\"format\": 1, \"name\": \"\u{e9}\"}\n".as_bytes());
    rig.check(&case("a file", leak(&["draft", "q", "--from", good]), &[], vec![ok(LIST)], owner_and_port, 0, 1));
    rig.check(&case("not text", leak(&["draft", "q", "--from", file("b.json", b"\xff\xfe")]), &[], vec![], owner_and_port, 2, 0));
    rig.check(&case("too large", leak(&["draft", "q", "--from", file("l.json", &[b' '; 65537])]), &[], vec![], owner_and_port, 2, 0));
    std::fs::remove_dir_all(&dir).expect("clean up");
}

/// The old name takes the new commands, and sends the same.
#[test]
fn preset_takes_the_new_commands() {
    let rig = Rig::new("preset", "old-name");
    rig.check(&case("find", &["find"], &[], vec![ok(LIST)], owner_and_port, 0, 1));
    rig.check(&case("draft", &["draft", "q", "name=Q"], &[], vec![ok(LIST)], owner_and_port, 0, 1));
}

/// In a session it is the session's passport that goes, never the owner's
/// token from disk; with none, nothing is sent.
#[test]
fn a_session_acts_as_itself() {
    let rig = Rig::new(VERB, "session");
    rig.check(&with(with_passport(&[]), case("a passport", &["list"], &[], vec![ok(LIST)], port_only, 0, 1)));
    rig.check(&with(
        vec![("K2_HOOK_SOCK", "/nonexistent/cell.sock".to_string())],
        case("no passport", &["add", "q"], &[], vec![], owner_and_port, 3, 0),
    ));
}

#[test]
fn model_help_never_acts() {
    let rig = Rig::new(VERB, "help");
    for args in [&["-h"][..], &["--help"]] {
        rig.check(&case("the help page", leak(args), &[], vec![], owner_and_port, 0, 0));
    }
    for args in [&["help"][..], &["draft", "q", "--help"], &["add", "q", "-h"]] {
        rig.check(&compared(Compare::Shell, case("help on the line", leak(args), &[], vec![], owner_and_port, 0, 0)));
    }
}
