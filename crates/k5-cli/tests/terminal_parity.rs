//! `k5-cli terminal spawn|write|read|engine` against the shell CLI's
//! `cli/k2 terminal ...` on the parity rig ([`common::parity`]): the same
//! requests, stdout, stderr and exit code.
//!
//! - No verb or an unknown one; each verb's usage line.
//! - The `sessions-spawn` tool's session rule (no passport: exit 3).
//! - `spawn`: its words, every answer shape, a refusal (exit 3 and the
//!   closing line), no body, no answer.
//! - `write`: a session id, a name or an address (the server resolves it),
//!   a name with `--agent` (its path, its sessions, a v2 one, the agent's),
//!   the session's socket first, no live session, an agent name the shell's
//!   Python can't read, no answer to the lookup.
//! - `read` of an id: the lines, an answer the Python can't read (asked
//!   again), `--lines`, no answer. Of a name or an address: `k5 read`'s
//!   request and answers, the session's socket first.
//! - `write`'s `--agent` with no value (one line, exit 2) and its bare
//!   `--` before the message.
//! - `engine [on|off]`: the switch read and set, every answer shape, a
//!   refusal, a bad word, no answer.
//! - Help on a line: the shell's (each verb's usage, nothing sent; after
//!   `write`'s `--` it is the message).

#![cfg(unix)]

mod common;

use common::parity::*;
use common::stub::Reply;

const VERB: &str = "terminal";
const UUID: &str = "0123abcd-0000-4000-8000-abcdef012345";

fn check(rig: &Rig, cases: Vec<Case>) {
    for c in cases {
        rig.check(&c);
    }
}

fn waited(c: Case) -> Case {
    Case {
        compare: Compare::Waited,
        ..c
    }
}

fn shell(c: Case) -> Case {
    Case {
        compare: Compare::Shell,
        ..c
    }
}

#[test]
fn usage_and_session() {
    let rig = Rig::new(VERB, "usage");
    check(
        &rig,
        vec![
            case("no verb", &[], &[], vec![], owner_and_port, 1, 0),
            case(
                "an unknown verb",
                &["list"],
                &[],
                vec![],
                owner_and_port,
                1,
                0,
            ),
            case(
                "spawn with no command",
                &["spawn", "--title", "t", "--x"],
                &[],
                vec![],
                owner_and_port,
                1,
                0,
            ),
            case(
                "write with no message",
                &["write", "ws"],
                &[],
                vec![],
                owner_and_port,
                1,
                0,
            ),
            case(
                "write with nothing",
                &["write"],
                &[],
                vec![],
                owner_and_port,
                1,
                0,
            ),
            case(
                "read with nothing",
                &["read"],
                &[],
                vec![],
                owner_and_port,
                1,
                0,
            ),
            case(
                "no passport in a session",
                &["read", "x"],
                &[("K2_HOOK_SOCK", "{nosock}"), ("K2_PORT", PORT)],
                vec![],
                owner_and_port,
                3,
                0,
            ),
            case(
                "no daemon: the gate",
                &["read", "x"],
                &[],
                vec![],
                nothing,
                1,
                0,
            ),
        ],
    );
}

#[test]
fn spawn() {
    let rig = Rig::new(VERB, "spawn");
    check(
        &rig,
        vec![
            // covers: terminal spawn
            case(
                "every word",
                &[
                    "spawn",
                    "--command",
                    "make test é",
                    "--title",
                    "Tests",
                    "--agent",
                    "qa",
                    "--cwd",
                    "/srv/x y",
                    "--wait",
                    "--sandbox",
                    "--extra",
                    "--no-sandbox",
                ],
                &[],
                vec![ok(r#"{"ok":true,"id":"t1"}"#)],
                owner_and_port,
                0,
                1,
            ),
            case(
                "the command as the title",
                &["spawn", "--command", "ls"],
                &[],
                vec![ok("[1]\n\n")],
                owner_and_port,
                0,
                1,
            ),
            case(
                "an answer that is not JSON",
                &["spawn", "--command", "ls"],
                &[],
                vec![ok("spawned")],
                owner_and_port,
                0,
                1,
            ),
            case(
                "an error",
                &["spawn", "--command", "ls"],
                &[],
                vec![Reply::Answer(
                    400,
                    r#"{"error":{"code":"bad","hint":"no such agent"}}"#.into(),
                )],
                owner_and_port,
                1,
                1,
            ),
            case(
                "a refusal",
                &["spawn", "--command", "ls"],
                &[],
                vec![Reply::Answer(403, PERMISSION_ASK.into())],
                owner_and_port,
                3,
                1,
            ),
            case(
                "no body",
                &["spawn", "--command", "ls"],
                &[],
                vec![ok("\n")],
                owner_and_port,
                1,
                1,
            ),
            waited(case(
                "no answer",
                &["spawn", "--command", "ls"],
                &[],
                vec![Reply::Close],
                owner_and_port,
                1,
                1,
            )),
        ],
    );
    let port = dead_port();
    rig.check(&case(
        "no daemon",
        &["spawn", "--command", "ls"],
        &[("K2_PORT", port.as_str())],
        vec![],
        owner_only,
        1,
        0,
    ));
}

#[test]
fn write() {
    let rig = Rig::new(VERB, "write");
    let resolved = ok(r#"{"path":"/srv/acme"}"#);
    let sessions = ok(&format!(
        r#"[{{"sessionId":"old","agentName":"qa"}},{{"sessionId":"{UUID}","isV2":true,"agentName":"lead"}},{{"sessionId":"s3","isV2":true,"agentName":"qa"}}]"#
    ));
    check(
        &rig,
        vec![
            case(
                "a session id",
                &["write", UUID, "hello", "there"],
                &[],
                vec![ok(r#"{"ok":true}"#)],
                owner_and_port,
                0,
                1,
            ),
            // covers: terminal write
            // A name without --agent goes to the server as it is.
            case(
                "a workspace",
                &["write", "acme", "hi é"],
                &[],
                vec![ok(r#"{"success":true}"#)],
                owner_and_port,
                0,
                1,
            ),
            case(
                "a sidecar's address, -- before the message",
                &["write", "acme/2", "--", "--why", "x"],
                &[],
                vec![ok("{}")],
                owner_and_port,
                0,
                1,
            ),
            shell(case(
                "a name and a reason",
                &["write", "acme", "--why", "its task", "hi"],
                &[],
                vec![ok("{}")],
                owner_and_port,
                0,
                1,
            )),
            case(
                "a workspace and its agent",
                &["write", "acme", "--agent", "qa", "hi"],
                &[],
                vec![resolved.clone(), sessions.clone(), ok("")],
                owner_and_port,
                0,
                3,
            ),
            case(
                "an agent that is not there: the first v2",
                &["write", "acme", "--agent", "zed", "hi"],
                &[],
                vec![resolved.clone(), sessions.clone(), ok("{}")],
                owner_and_port,
                0,
                3,
            ),
            // `--agent` with no word after it: one line, exit 2, nothing
            // sent (it was the message once).
            case(
                "--agent as the last word: it takes a value",
                &["write", "acme", "--agent"],
                &[],
                vec![],
                owner_and_port,
                2,
                0,
            ),
            case(
                "--agent as the last word after a session id",
                &["write", UUID, "--agent"],
                &[],
                vec![],
                owner_and_port,
                2,
                0,
            ),
            case(
                "--agent as the last word in a session with no passport",
                &["write", UUID, "--agent"],
                &[("K2_HOOK_SOCK", "{nosock}"), ("K2_PORT", PORT)],
                vec![],
                owner_and_port,
                3,
                0,
            ),
            // One bare `--` before the message is dropped; the rest is
            // the message as typed.
            case(
                "-- before a message that starts with a dash",
                &["write", UUID, "--", "-text", "--"],
                &[],
                vec![ok(r#"{"ok":true}"#)],
                owner_and_port,
                0,
                1,
            ),
            case(
                "--agent, then -- and the message",
                &["write", "acme", "--agent", "qa", "--", "--", "hi"],
                &[],
                vec![resolved.clone(), sessions.clone(), ok("{}")],
                owner_and_port,
                0,
                3,
            ),
            case(
                "-- and no message: the usage",
                &["write", UUID, "--"],
                &[],
                vec![],
                owner_and_port,
                1,
                0,
            ),
            case(
                "no path: the name as it is",
                &["write", "acme", "--agent", "qa", "hi"],
                &[],
                vec![ok("not json"), ok(r#"[{"sessionId":7}]"#), ok("{}")],
                owner_and_port,
                0,
                3,
            ),
            case(
                "no live session",
                &["write", "acme", "--agent", "qa", "hi"],
                &[],
                vec![resolved.clone(), ok("[]")],
                owner_and_port,
                1,
                2,
            ),
            case(
                "sessions that are not objects",
                &["write", "acme", "--agent", "qa", "hi"],
                &[],
                vec![resolved.clone(), ok("[1]")],
                owner_and_port,
                1,
                2,
            ),
            // The name reaches the shell's Python in argv: data, matched
            // exactly as it is.
            case(
                "an agent name with a quote: no match, the first v2",
                &["write", "acme", "--agent", "qa'", "hi"],
                &[],
                vec![resolved.clone(), sessions.clone(), ok(r#"{"ok":true}"#)],
                owner_and_port,
                0,
                3,
            ),
            case(
                "an agent named with quotes and a backslash: its session",
                &["write", "acme", "--agent", "it's \"q\"\\'''", "hi"],
                &[],
                vec![
                    resolved.clone(),
                    ok(&format!(
                        r#"[{{"sessionId":"{UUID}","isV2":true,"agentName":"lead"}},{{"sessionId":"s9","isV2":true,"agentName":"it's \"q\"\\'''"}}]"#
                    )),
                    ok(r#"{"ok":true}"#),
                ],
                owner_and_port,
                0,
                3,
            ),
            case(
                "an agent name with an escape",
                &["write", "acme", "--agent", "q\\x61", "hi"],
                &[],
                vec![resolved.clone(), sessions.clone(), ok("{}")],
                owner_and_port,
                0,
                3,
            ),
            case(
                "the last call fails",
                &["write", UUID, "hi"],
                &[],
                vec![Reply::Answer(404, r#"{"error":"no session"}"#.into())],
                owner_and_port,
                1,
                1,
            ),
            case(
                "a workspace with nobody there",
                &["write", "acme", "hi"],
                &[],
                vec![Reply::Answer(400, r#"{"error":"no live session for workspace 'acme'"}"#.into())],
                owner_and_port,
                1,
                1,
            ),
            waited(case(
                "no answer to the write",
                &["write", UUID, "hi"],
                &[],
                vec![Reply::Close],
                owner_and_port,
                1,
                1,
            )),
        ],
    );
    // macOS's bash 3.2 runs the lookup's reader on the empty input and
    // goes on to ask for the workspace's sessions (a second request), so
    // this row holds on Linux only, as read's does.
    if cfg!(target_os = "linux") {
        check(
            &rig,
            vec![case(
                "no answer to the lookup: nothing shown",
                &["write", "acme", "--agent", "qa", "hi"],
                &[],
                vec![Reply::Close],
                owner_and_port,
                141,
                1,
            )],
        );
    }
}

#[test]
fn read() {
    let rig = Rig::new(VERB, "read");
    let mut v = vec![
        // covers: terminal read
        case(
            "the lines",
            &["read", UUID],
            &[],
            vec![ok(r#"{"lines":["one","two é",3,null]}"#)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "a read over the cap: the lines, then the note on stderr",
            &["read", UUID, "--lines", "90000"],
            &[],
            vec![ok(
                r#"{"lines":["one"],"capped":{"asked":90000,"max":5000},"note":"lines capped at 5000 (asked 90000) é"}"#,
            )],
            owner_and_port,
            0,
            1,
        ),
        case(
            "a note that isn't a string is not printed",
            &["read", UUID],
            &[],
            vec![ok(r#"{"lines":["one"],"note":5}"#)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "--lines, a word skipped",
            &["read", UUID, "--x", "--lines", "5"],
            &[],
            vec![ok(r#"{"lines":"ab"}"#)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "no lines",
            &["read", UUID],
            &[],
            vec![Reply::Answer(404, r#"{"error":"no terminal"}"#.into())],
            owner_and_port,
            0,
            1,
        ),
        case(
            "an answer the Python can't read: asked again",
            &["read", UUID],
            &[],
            vec![ok("raw text\n"), ok("raw text\n")],
            owner_and_port,
            0,
            2,
        ),
        case(
            "a list: asked again",
            &["read", UUID],
            &[],
            vec![ok("[1]"), ok("[2]")],
            owner_and_port,
            0,
            2,
        ),
    ];
    // bash 3.2 runs the reader on the empty input and asks again.
    if cfg!(target_os = "linux") {
        v.push(waited(case(
            "no answer: the line, then SIGPIPE",
            &["read", UUID],
            &[],
            vec![Reply::Close],
            owner_and_port,
            141,
            1,
        )));
    }
    check(&rig, v);
}

/// In a session a write goes to the session's own socket first, by an id
/// and by a name; over TCP only when the socket doesn't serve it, with the
/// passport. One that may have run is never sent again.
#[test]
fn write_in_a_session() {
    let rig = Rig::new(VERB, "write-cell");
    let in_session = |c: Case| Case { env: with_passport(&[("K2_HOOK_SOCK", "{sock}")]), ..c };
    let not_served = Reply::Answer(404, r#"{"error":"route not served on cell socket"}"#.into());
    for c in [
        in_session(case("a name", &["write", "bee/2", "hi"], &[], vec![ok("{}\n")], owner_and_port, 0, 1)),
        in_session(case("an id", &["write", UUID, "hi"], &[], vec![ok("{}")], owner_and_port, 0, 1)),
        in_session(case("not served there: TCP with the passport", &["write", "bee", "hi"], &[], vec![not_served, ok("{}")], owner_and_port, 0, 2)),
        waited(in_session(case("no answer there: said, not sent again", &["write", "bee", "hi"], &[], vec![Reply::Close], owner_and_port, 1, 1))),
    ] {
        rig.check(&c);
        let (_, sent) = rig.binary(&c, false);
        assert!(sent[0].starts_with("[uds]\nPOST /cli/terminal/write?"), "{}: {}", c.name, sent[0]);
        assert!(sent.iter().all(|r| !r.contains(OWNER)), "{}: {sent:?}", c.name);
    }
}

/// `read` of a name or an address: `k5 read`'s request and answers (the
/// same code, see read_parity.rs), with this command's name in its lines.
#[test]
fn read_by_name() {
    let rig = Rig::new(VERB, "read-name");
    let lines = r#"{"lines":["one","two é"]}"#;
    let capped = r#"{"lines":["one"],"note":"lines capped at 5000 (asked 90000)"}"#;
    let refused = r#"{"error":{"code":"not_connected","hint":"connect first"}}"#;
    let v = vec![
        case("a name", &["read", "bee"], &[], vec![ok(lines)], owner_and_port, 0, 1),
        case("a sidecar's address", &["read", "bee/2"], &[], vec![ok(lines)], owner_and_port, 0, 1),
        case("--lines and --agent", &["read", "bee ws", "--lines", "5", "--agent", "rev é"], &[], vec![ok(lines)], owner_and_port, 0, 1),
        case("--session after a name", &["read", "bee", "--session", "s 1"], &[], vec![ok(lines)], owner_and_port, 0, 1),
        case("a word nearly an id is a name", &["read", "0123abcd-0000-4000-8000-abcdef01234"], &[], vec![ok(lines)], owner_and_port, 0, 1),
        case("an id and an agent, asked as an id", &["read", concat!("0123abcd-0000-4000-8000-abcdef012345", ":rev")], &[], vec![ok(lines)], owner_and_port, 0, 1),
        case("an id in capitals, asked as an id", &["read", "0123ABCD-0000-4000-8000-ABCDEF012345"], &[], vec![ok(lines)], owner_and_port, 0, 1),
        case("over the cap: the note names this command", &["read", "bee", "--lines", "90000"], &[], vec![ok(capped)], owner_and_port, 0, 1),
        case("not connected: exit 3", &["read", "bee"], &[], vec![Reply::Answer(403, refused.into())], owner_and_port, 3, 1),
        case("not JSON: exit 1, asked once", &["read", "bee"], &[], vec![ok("raw text\n")], owner_and_port, 1, 1),
        case("--lines with no value", &["read", "bee", "--lines"], &[], vec![], owner_and_port, 2, 0),
        case("--token-stdin and --token", &["read", "bee", "--token-stdin", "--token", "t"], &[], vec![], owner_and_port, 2, 0),
        case("--token-stdin, nothing on stdin", &["read", "bee", "--token-stdin"], &[], vec![], owner_and_port, 2, 0),
        shell(case("another server, no token for it", &["read", "bee@box.example"], &[], vec![], owner_and_port, 1, 0)),
    ];
    check(&rig, v);
}

/// In a session a name goes to the session's own socket first, with its
/// passport; the owner token never goes, not even after "not served". With
/// no passport nothing is sent.
#[test]
fn read_by_name_in_a_session() {
    let rig = Rig::new(VERB, "read-cell");
    let lines = r#"{"lines":["one"]}"#;
    let in_session = |c: Case| Case { env: with_passport(&[("K2_HOOK_SOCK", "{sock}")]), ..c };
    let not_served = Reply::Answer(404, r#"{"error":"route not served on cell socket"}"#.into());
    for c in [
        in_session(case("the session's socket", &["read", "bee/2"], &[], vec![ok(lines)], owner_and_port, 0, 1)),
        in_session(case("not served there: TCP with the passport", &["read", "bee"], &[], vec![not_served, ok(lines)], owner_and_port, 0, 2)),
    ] {
        rig.check(&c);
        let (_, sent) = rig.binary(&c, false);
        assert!(sent[0].starts_with("[uds]\nGET /cli/terminal/read?workspace=bee"), "{}: {}", c.name, sent[0]);
        assert!(sent.iter().all(|r| !r.contains(OWNER)), "{}: {sent:?}", c.name);
    }
    rig.check(&case("no passport: exit 3, nothing sent", &["read", "bee"], &[("K2_HOOK_SOCK", "{sock}")], vec![], owner_and_port, 3, 0));
}

/// Help on a line: the front hands it to the shell. `spawn` and `read`
/// print their usage, exit 0, and send nothing (`_wants_help`). `write`
/// takes a `--help` after `--` as the message and sends it: that row is
/// the family's own.
#[test]
fn help_on_a_line_is_the_shell_s() {
    let rig = Rig::new(VERB, "help");
    check(
        &rig,
        vec![
            shell(case(
                "write <id> --help: the usage, nothing sent",
                &["write", UUID, "--help"],
                &[],
                vec![],
                owner_and_port,
                0,
                0,
            )),
            shell(case(
                "write <id> -h -- hi: the usage, nothing sent",
                &["write", UUID, "-h", "--", "hi"],
                &[],
                vec![],
                owner_and_port,
                0,
                0,
            )),
            // After `--` it is the message, sent as typed: the family's
            // (the help scan stops at `--`, as `_wants_help` does).
            case(
                "write <id> -- --help: sent as the message",
                &["write", UUID, "--", "--help"],
                &[],
                vec![ok("{}")],
                owner_and_port,
                0,
                1,
            ),
            shell(case(
                "spawn --command x -h: the usage, nothing sent",
                &["spawn", "--command", "x", "-h"],
                &[],
                vec![],
                owner_and_port,
                0,
                0,
            )),
            shell(case(
                "read <name> --help: the usage, nothing sent",
                &["read", "bee", "--help"],
                &[],
                vec![],
                owner_and_port,
                0,
                0,
            )),
            shell(case(
                "--help",
                &["--help"],
                &[],
                vec![],
                owner_and_port,
                1,
                0,
            )),
        ],
    );
}

/// `engine [on|off]`: the switch read and set, each
/// answer shape, a refusal, a bad word, help, no answer.
#[test]
fn engine() {
    let rig = Rig::new(VERB, "engine");
    let on = r#"{"on":true,"canChange":true,"note":"n"}"#;
    let off = r#"{"on":false,"canChange":false,"note":"n"}"#;
    check(
        &rig,
        vec![
            // covers: terminal engine
            case("the switch, on", &["engine"], &[], vec![ok(on)], owner_and_port, 0, 1),
            case("the switch, off", &["engine"], &[], vec![ok(off)], owner_and_port, 0, 1),
            case("an empty word reads it", &["engine", ""], &[], vec![ok(off)], owner_and_port, 0, 1),
            case(
                "a server that keeps its workspace terminals on the current engine says so",
                &["engine"],
                &[],
                vec![ok(r#"{"on":true,"canChange":true,"note":"n","identityNote":"On this server, terminals in a workspace keep the current engine for now: it gives each agent its own identity."}"#)],
                owner_and_port,
                0,
                1,
            ),
            case(
                "no identity line for null or an empty one",
                &["engine"],
                &[],
                vec![ok(r#"{"on":false,"canChange":true,"note":"n","identityNote":null}"#)],
                owner_and_port,
                0,
                1,
            ),
            case("or a word that isn't one", &["engine"], &[], vec![ok(r#"{"on":false,"identityNote":""}"#)], owner_and_port, 0, 1),
            // native: terminal engine on
            case(
                "on",
                &["engine", "on"],
                &[],
                vec![ok(r#"{"on":true,"canChange":true,"note":"n","changed":true}"#)],
                owner_and_port,
                0,
                1,
            ),
            // native: terminal engine off
            case(
                "off, words after it ignored",
                &["engine", "off", "now"],
                &[],
                vec![ok(r#"{"on":false,"canChange":true,"note":"n","changed":false}"#)],
                owner_and_port,
                0,
                1,
            ),
            case(
                "on as a string is off",
                &["engine"],
                &[],
                vec![ok(r#"{"on":"true"}"#)],
                owner_and_port,
                0,
                1,
            ),
            case(
                "refused",
                &["engine", "on"],
                &[],
                vec![Reply::Answer(
                    403,
                    r#"{"error":"Only the owner or an admin of this server can change the terminal engine.","code":"owner_or_admin_only"}"#.into(),
                )],
                owner_and_port,
                1,
                1,
            ),
            case(
                "a refusal that teaches",
                &["engine", "off"],
                &[],
                vec![Reply::Answer(403, PERMISSION_ASK.into())],
                owner_and_port,
                3,
                1,
            ),
            case(
                "this build: not in it",
                &["engine"],
                &[],
                vec![ok(r#"{"on":false,"available":false,"canChange":false,"note":"n"}"#)],
                owner_and_port,
                0,
                1,
            ),
            case(
                "this build: a change is refused",
                &["engine", "on"],
                &[],
                vec![Reply::Answer(
                    409,
                    r#"{"error":"The new terminal engine isn't in this build yet: every terminal starts on the engine it always had.","code":"not_in_this_build"}"#.into(),
                )],
                owner_and_port,
                1,
                1,
            ),
            case("not JSON", &["engine"], &[], vec![ok("nope\n\n")], owner_and_port, 1, 1),
            case("JSON that is not an object", &["engine"], &[], vec![ok("[1]")], owner_and_port, 1, 1),
            case("an empty answer", &["engine"], &[], vec![ok("")], owner_and_port, 1, 1),
            case("a bad word", &["engine", "yes"], &[], vec![], owner_and_port, 2, 0),
            shell(case("--help: the usage, nothing sent", &["engine", "--help"], &[], vec![], owner_and_port, 0, 0)),
            case(
                "no passport in a session",
                &["engine"],
                &[("K2_HOOK_SOCK", "{nosock}"), ("K2_PORT", PORT)],
                vec![],
                owner_and_port,
                3,
                0,
            ),
            waited(case("no answer", &["engine", "on"], &[], vec![Reply::Close], owner_and_port, 1, 1)),
        ],
    );
    let port = dead_port();
    rig.check(&case("no daemon", &["engine"], &[("K2_PORT", port.as_str())], vec![], owner_only, 1, 0));
}
