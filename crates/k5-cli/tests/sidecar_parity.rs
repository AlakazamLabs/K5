//! `k5-cli sidecar` against the shell CLI's `cli/k2 sidecar`, on the
//! parity rig ([`common::parity`]): the same requests, stdout, stderr and
//! exit code for every form.
//!
//! - The help: `sidecar` alone, `help`, `--help`, `-h` anywhere, with no
//!   daemon set up, behind the virtual desktop's guard, and in a session
//!   with no passport. Help never acts: each verb that changes something
//!   with `-h` or `--help` first, in the middle or last sends nothing.
//! - The words: each verb's usage lines, an unknown verb or flag, and
//!   a value flag as the last word (the rows named `a value flag last:`).
//! - Every verb, with `--json` and without: the bodies and queries
//!   (unicode, a brief from a file and from stdin), many rows (an answer
//!   above 256 KiB), the readers' odd answers (not JSON, a field of
//!   another type).
//! - `land` and `retire --discard`: the review first, `--yes`, no
//!   terminal to ask on, nothing to land, a refused review.
//! - Open-ended sidecars: `harnesses` (the table, the default, the
//!   terminal-only tools), `new`'s notes for a harness that can't resume
//!   and for a fresh start (each reason), `list --json` rows with
//!   `source` and `resumable`, and each harness refusal.
//! - Refusals (400, 401, 403 with a permission card, 404, 500 with no
//!   body or not JSON), the owner from disk, a passport over TCP, a live
//!   cell socket (a GET goes on to TCP after no answer there, a POST only
//!   after "not served"), no answer and no daemon.
//!
//! The rows named `a value flag last:` were a bash bug the binary copied
//! (a `shift 2` failing under `set -e`: exit 1, nothing said). Bash's
//! `_need_value` fixed it: both print "Error: <flag> takes a value" and
//! exit 2.

#![cfg(unix)]

mod common;

use common::parity::*;
use common::stub::Reply;

const VERB: &str = "sidecar";

fn with(env: Vec<(&'static str, String)>, c: Case) -> Case {
    Case { env, ..c }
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

fn traceback(c: Case) -> Case {
    Case {
        compare: Compare::Traceback,
        ..c
    }
}

fn stdin(bytes: &'static [u8], c: Case) -> Case {
    Case {
        stdin: Some(bytes),
        ..c
    }
}

/// A list with one sidecar that resumes its conversation (`restart`).
const RESTART_LIST: &str = r#"{"workspace":"acme","sidecars":[{"address":"acme/alice","handle":"alice","name":"alice","harness":"claude","resumable":true}]}"#;

/// A roster with one chat (`rename`), and the chat's rename.
const ROSTER: &str = r#"{"ok":true,"workspace":{"handle":"acme","path":"/srv/acme","id":"w"},"sessions":[{"role":"chat","address":"acme/18","handle":"18","cli":"claude","conversationId":"c-18","paneGroupId":"p-18"}]}"#;
const RENAMED: &str = r#"{"success":true,"conversationId":"c-18","address":"acme/studio","previousAddress":"acme/18"}"#;

fn list() -> String {
    r#"{"workspace":"acme é","live":1,"cap":4,"agentsCanManage":true,"sidecars":[
        {"address":"acme/alice","name":"alice with a very long name indeed","harness":"claude","state":"live","createdBy":"agent acme/main","lastSeenAt":1763600000,
         "taskState":"working","worktree":{"branch":"sc/alice","ahead":3,"dirty":true}},
        {"address":"acme/n日本","name":null,"harness":null,"state":"asleep","lastSeenAt":0},
        {"address":"acme/f","name":"f","harness":"codex","state":"asleep","lastSeenAt":1763600000.7,"worktree":{"branch":null}}],
        "worktrees":{"open":1,"cap":2}}"#
        .to_string()
}

/// Thousands of rows, above 256 KiB.
fn many(n: usize) -> String {
    let rows: Vec<String> = (0..n)
        .map(|i| {
            format!(
                r#"{{"address":"ws/sc-{i}","name":"name {i} {}","harness":"claude","state":"{}","createdBy":"app","lastSeenAt":{}}}"#,
                "x".repeat(i % 30),
                if i % 2 == 0 { "live" } else { "asleep" },
                1_763_000_000 + i * 60
            )
        })
        .collect();
    let body = format!(
        r#"{{"workspace":"ws","live":{},"cap":5000,"sidecars":[{}]}}"#,
        n / 2,
        rows.join(",")
    );
    assert!(body.len() > 256 * 1024, "{} bytes", body.len());
    body
}

fn review(blocked: &str) -> String {
    format!(
        r#"{{"address":"acme/alice","branch":"sc/alice","dir":"/w/alice","taskState":"done","onto":"main","ontoHead":"aaaaaaaaaaaa1111",
            "tip":"bbbbbbbbbbbb2222","commits":[{{"sha":"bbbbbbbbbbbb2222","subject":"fix é"}},{{"sha":"cccccccccccc","subject":"merge","merge":true}}],
            "files":[{{"status":"M","path":"src/a.rs"}}],"dirty":["notes.md"],"mainDirty":["x","y"],"mainBranch":"dev","blocked":{blocked}}}"#
    )
}

fn brief_file(r: &Rig) {
    owner_and_port(r);
    std::fs::write(r.proj.join("brief.md"), "Look at the logs é.\n").expect("write the brief");
    std::fs::write(r.proj.join("bad.md"), b"\xff\xfe").expect("write the bad brief");
}

#[test]
fn sidecar_help_and_words() {
    let rig = Rig::new(VERB, "words");
    let mut v = Vec::new();
    for (name, args) in [
        ("the help: sidecar alone", &[][..]),
        ("help", &["help"]),
        ("--help", &["--help"]),
        ("-h after a verb", &["list", "-h"]),
        ("-h after harnesses", &["harnesses", "-h"]),
        ("--help after an unknown verb", &["nosuch", "--help"]),
        (
            "--help as a flag's value",
            &["new", "a", "--harness", "--help"],
        ),
    ] {
        v.push(case(name, args, &[], vec![], owner_and_port, 0, 0));
    }
    v.push(case(
        "the help with no daemon set up",
        &["new", "--help"],
        &[],
        vec![],
        nothing,
        0,
        0,
    ));
    v.push(case(
        "the help behind the virtual desktop's guard",
        &[],
        &[("K2_NO_OWNER_FALLBACK", "1")],
        vec![],
        port_only,
        3,
        0,
    ));
    v.push(case(
        "--help passes the guard",
        &["--help"],
        &[("K2_NO_OWNER_FALLBACK", "1")],
        vec![],
        port_only,
        0,
        0,
    ));
    v.push(case(
        "the help in a session with no passport",
        &["help"],
        &[("K2_HOOK_SOCK", "{sock}")],
        vec![],
        owner_and_port,
        3,
        0,
    ));
    for (name, args) in [
        ("an unknown verb", &["nosuch"][..]),
        ("new with no name", &["new", "--harness", "h"]),
        ("new with no harness", &["new", "a"]),
        ("new with two names", &["new", "a", "b", "--harness", "h"]),
        (
            "new, --worktree takes the name",
            &["new", "a", "--worktree", "b", "--harness", "h"],
        ),
        (
            "new, an unknown flag",
            &["new", "a", "--harness", "h", "--bogus"],
        ),
        ("new, - alone is a flag", &["new", "-", "--harness", "h"]),
        (
            "new, --base without --worktree",
            &["new", "a", "--harness", "h", "--base", "main"],
        ),
        (
            "new, --brief and --brief-text",
            &[
                "new",
                "a",
                "--harness",
                "h",
                "--brief",
                "brief.md",
                "--brief-text",
                "x",
            ],
        ),
        (
            "new, no brief file",
            &["new", "a", "--harness", "h", "--brief", "nope.md"],
        ),
        (
            "new, a folder for a brief",
            &["new", "a", "--harness", "h", "--brief", "."],
        ),
        (
            "new, a brief that is not UTF-8",
            &["new", "a", "--harness", "h", "--brief", "bad.md"],
        ),
        ("list, a word it doesn't take", &["list", "x"]),
        ("ls --all", &["ls", "--all"]),
        (
            "harnesses, a word it doesn't take",
            &["harnesses", "claude"],
        ),
        ("harnesses, a flag it doesn't take", &["harnesses", "--all"]),
        ("stop with no name", &["stop", "--json"]),
        ("stop with two names", &["stop", "a", "b"]),
        ("stop, an unknown flag", &["stop", "a", "--all"]),
        ("archive with nothing", &["archive"]),
        (
            "archive with a name and --all-stopped",
            &["archive", "a", "--all-stopped"],
        ),
        ("archive, an unknown flag", &["archive", "-x"]),
        ("access with nothing", &["access"]),
        ("access, a verb it doesn't have", &["access", "maybe"]),
        ("access status --json", &["access", "status", "--json"]),
        ("interrupt with no name", &["interrupt"]),
        ("review with two names", &["review", "a", "b"]),
        ("land, an unknown flag", &["land", "a", "--force"]),
        ("retire, an unknown short flag", &["retire", "a", "-n"]),
    ] {
        v.push(case(name, args, &[], vec![], brief_file, 2, 0));
    }
    // A value flag as the last word: the shell's `_need_value` line,
    // "Error: <flag> takes a value", exit 2, on both.
    for (name, args) in [
        (
            "a value flag last: new --harness last",
            &["new", "a", "--harness"][..],
        ),
        (
            "a value flag last: new --brief-text last",
            &["new", "a", "--harness", "h", "--brief-text"],
        ),
        (
            "a value flag last: new --workspace last",
            &["new", "--workspace"],
        ),
        (
            "a value flag last: list --workspace last",
            &["list", "--workspace"],
        ),
        (
            "a value flag last: harnesses --workspace last",
            &["harnesses", "--workspace"],
        ),
        (
            "a value flag last: stop --workspace last",
            &["stop", "a", "--workspace"],
        ),
        (
            "a value flag last: archive --workspace last",
            &["archive", "--workspace"],
        ),
        (
            "a value flag last: access on --workspace last",
            &["access", "on", "--workspace"],
        ),
        (
            "a value flag last: land --workspace last",
            &["land", "a", "--workspace"],
        ),
    ] {
        v.push(case(name, args, &[], vec![], owner_and_port, 2, 0));
    }
    v.push(case(
        "a usage error with no daemon set up: the gate first",
        &["new"],
        &[],
        vec![],
        nothing,
        1,
        0,
    ));
    v.push(case(
        "the guard",
        &["list"],
        &[("K2_NO_OWNER_FALLBACK", "1")],
        vec![],
        port_only,
        3,
        0,
    ));
    v.push(case(
        "a session with no passport",
        &["list"],
        &[("K2_HOOK_SOCK", "{sock}")],
        vec![],
        owner_and_port,
        3,
        0,
    ));
    for c in v {
        rig.check(&c);
    }
}

/// `restart` is the shell's: the binary hands the whole line to bash, so
/// both sides' requests are the shell's ([`Compare::Shell`]). The list, the
/// stop, then the wake through the msg path; a viewed sidecar's refusal
/// and no wake; no such sidecar and nothing stopped.
#[test]
fn sidecar_restart_is_handed_to_the_shell() {
    let rig = Rig::new(VERB, "restart");
    let v = vec![
        // covers: sidecar restart
        shell(case(
            "restart: the list, the stop, then the wake through the msg path",
            &["restart", "alice"],
            &[],
            vec![
                ok(RESTART_LIST),
                ok(r#"{"address":"acme/alice","stopped":true}"#),
                ok(r#"{"ok":true}"#),
                ok(r#"{"ok":true}"#),
                ok(r#"{"ok":true}"#),
                ok(r#"{"success":true,"woke":true,"state":"accepted"}"#),
            ],
            owner_and_port,
            0,
            6,
        )),
        // covers: sidecar restart --json
        shell(case(
            "restart --json",
            &["restart", "alice", "--json"],
            &[],
            vec![
                ok(RESTART_LIST),
                ok(r#"{"address":"acme/alice","stopped":true}"#),
                ok(r#"{"ok":true}"#),
                ok(r#"{"ok":true}"#),
                ok(r#"{"ok":true}"#),
                ok(r#"{"success":true,"woke":true,"state":"accepted"}"#),
            ],
            owner_and_port,
            0,
            6,
        )),
        shell(case(
            "restart, viewed: the stop's refusal and no wake",
            &["restart", "alice"],
            &[],
            vec![
                ok(RESTART_LIST),
                Reply::Answer(409, r#"{"error":{"code":"sidecar_viewed","hint":"someone is viewing it"}}"#.into()),
            ],
            owner_and_port,
            1,
            2,
        )),
        shell(case(
            "restart, no such sidecar: nothing stopped",
            &["restart", "bob"],
            &[],
            vec![ok(RESTART_LIST)],
            owner_and_port,
            4,
            1,
        )),
    ];
    // The two that reach the wake send a new send key each run.
    for (k, c) in v.into_iter().enumerate() {
        if k < 2 {
            handed_with_a_new_key(&rig, &c);
        } else {
            rig.check(&c);
        }
    }
}

/// A `restart` that reaches the wake, run on both sides: the binary hands
/// the line to bash, so both sides' requests are the shell's, and the
/// wake's message carries a new send key each run (a UUID), masked as
/// `msg`'s parity masks it (`msg_parity.rs`, `masked`). Everything else
/// is compared as it is: the requests, the exit, stdout and stderr.
fn handed_with_a_new_key(rig: &Rig, c: &Case) {
    let name = c.name;
    let mask = |text: &str, port: u16| -> String {
        let mut t = text.replace(&port.to_string(), "{port}");
        while let Some(at) = t.find("idempotency_key=") {
            let start = at + "idempotency_key=".len();
            let end = t[start..]
                .find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '-'))
                .map_or(t.len(), |e| start + e);
            let key = t[start..end].to_string();
            let uuid = key.len() == 36 && key.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-');
            assert!(uuid, "{name}: a new key is a UUID: {t}");
            t.replace_range(at..end, "idem=<key>");
        }
        t
    };
    let mut seen: Vec<(Out, Vec<String>)> = Vec::new();
    for bash in [true, false] {
        let side = if bash { Side::Bash } else { Side::Rust };
        rig.prepare(side, c);
        let out = rig.run(bash, c);
        assert_eq!(rig.stub_of(side).left(), 0, "{name}: {side:?} left answers unused: {out:?}");
        let port = rig.stub_of(side).port;
        let log: Vec<String> = rig
            .read(side, false, name)
            .iter()
            .map(|r| mask(&normalise(r, false, rig.noun(), name), port))
            .collect();
        seen.push((out, log));
    }
    let (b, bl) = &seen[0];
    let (r, rl) = &seen[1];
    assert_eq!(b.code, Some(c.code), "{name}: bash's exit: {b:?}");
    assert_eq!(bl.len(), c.requests, "{name}: bash's requests: {bl:#?}");
    assert_eq!(rl, bl, "{name}: the requests");
    assert_eq!((r.code, r.signal), (b.code, b.signal), "{name}: the exit\n{r:?}\n{b:?}");
    assert_eq!(r.stdout, b.stdout, "{name}: stdout");
    assert_eq!(r.stderr, b.stderr, "{name}: stderr");
}

#[test]
fn sidecar_verbs_answer_as_the_shell_does() {
    let rig = Rig::new(VERB, "verbs");
    let opened = r#"{"address":"acme/alice","harness":"claude","resumed":false,"brief":{"path":"/w/.k2/brief.md","bytes":20},"worktree":{"dir":"/w/alice","branch":"sc/alice","base":"main","baseSha":"0123456789abcdef"}}"#;
    let v = vec![
        // covers: sidecar new
        case(
            "new, every flag",
            &[
                "new",
                "alice é",
                "--harness",
                "claude",
                "--model",
                "opus",
                "--workspace",
                "acme w",
                "--worktree",
                "--base",
                "main",
                "--brief-text",
                "do \"this\" ☃",
            ],
            &[],
            vec![ok(opened)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "new --worktree <name>, resumed",
            &["new", "--worktree", "alice", "--harness", "claude"],
            &[],
            vec![ok(
                r#"{"address":"acme/alice","harness":"claude","resumed":true}"#,
            )],
            owner_and_port,
            0,
            1,
        ),
        case(
            "new, a brief from a file",
            &["new", "a", "--harness", "h", "--brief", "brief.md"],
            &[],
            vec![ok(
                r#"{"address":"acme/a","harness":"h","brief":{"path":"/b","bytes":20}}"#,
            )],
            brief_file,
            0,
            1,
        ),
        stdin(
            b"from stdin\n\xe2\x98\x83 \x00 end",
            case(
                "new, a brief on stdin",
                &["new", "a", "--harness", "h", "--brief", "-"],
                &[],
                vec![ok(r#"{"address":"acme/a","harness":"h"}"#)],
                owner_and_port,
                0,
                1,
            ),
        ),
        stdin(
            b"\xff",
            case(
                "new, a brief on stdin that is not UTF-8",
                &["new", "a", "--harness", "h", "--brief", "-"],
                &[],
                vec![],
                owner_and_port,
                2,
                0,
            ),
        ),
        case(
            "new, words after -- are dropped",
            &["new", "a", "--harness", "h", "--", "--bogus"],
            &[],
            vec![ok(r#"{"address":"acme/a","harness":"h"}"#)],
            owner_and_port,
            0,
            1,
        ),
        // covers: sidecar new --json
        case(
            "new --json",
            &["new", "a", "--harness", "h", "--json"],
            &[],
            vec![ok(opened)],
            owner_and_port,
            0,
            1,
        ),
        // covers: sidecar list
        case(
            "list",
            &["list"],
            &[],
            vec![ok(&list())],
            owner_and_port,
            0,
            1,
        ),
        case(
            "ls --workspace",
            &["ls", "--workspace", "w é&x+y"],
            &[],
            vec![ok(r#"{"workspace":"w","sidecars":[]}"#)],
            owner_and_port,
            0,
            1,
        ),
        // covers: sidecar list --json
        case(
            "list --json: the body as it came",
            &["list", "--json"],
            &[],
            vec![ok("{\"sidecars\":[]}\n\n")],
            owner_and_port,
            0,
            1,
        ),
        case(
            "list, thousands of rows",
            &["list"],
            &[("TZ", "UTC")],
            vec![ok(&many(3000))],
            owner_and_port,
            0,
            1,
        ),
        case(
            "list --json, thousands of rows",
            &["list", "--json"],
            &[],
            vec![ok(&many(3000))],
            owner_and_port,
            0,
            1,
        ),
        // covers: sidecar stop
        case(
            "stop",
            &["stop", "alice", "--force"],
            &[],
            vec![ok(r#"{"address":"acme/alice","stopped":true}"#)],
            owner_and_port,
            0,
            1,
        ),
        // covers: sidecar stop --json
        case(
            "stop --json, already asleep",
            &["stop", "alice", "--json", "--workspace", "w"],
            &[],
            vec![ok(r#"{"address":"acme/alice","stopped":false}"#)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "stop, already asleep",
            &["stop", "alice"],
            &[],
            vec![ok(r#"{"address":"acme/alice","stopped":false}"#)],
            owner_and_port,
            0,
            1,
        ),
        // covers: sidecar rename
        shell(case(
            "rename: the roster, then the chat's rename",
            &["rename", "18", "Studio"],
            &[],
            vec![ok(ROSTER), ok(RENAMED)],
            owner_and_port,
            0,
            2,
        )),
        // covers: sidecar rename --json
        shell(case(
            "rename --json",
            &["rename", "18", "Studio", "--json"],
            &[],
            vec![ok(ROSTER), ok(RENAMED)],
            owner_and_port,
            0,
            2,
        )),
        shell(case(
            "rename, a number as the new name: nothing sent",
            &["rename", "18", "7"],
            &[],
            vec![ok(ROSTER)],
            owner_and_port,
            2,
            1,
        )),
        // covers: sidecar archive
        case(
            "archive one",
            &["archive", "alice"],
            &[],
            vec![ok(r#"{"address":"acme/alice"}"#)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "archive --all-stopped",
            &["archive", "--all-stopped"],
            &[],
            vec![ok(
                r#"{"count":2,"archived":["acme/a","acme/b"],"skipped":[{"address":"acme/c","hint":"it is live"}]}"#,
            )],
            owner_and_port,
            0,
            1,
        ),
        case(
            "archive --all-stopped, none",
            &["archive", "--all-stopped"],
            &[],
            vec![ok(r#"{"count":0}"#)],
            owner_and_port,
            0,
            1,
        ),
        // covers: sidecar archive --json
        case(
            "archive --json",
            &["archive", "--all-stopped", "--json"],
            &[],
            vec![ok(r#"{"count":1,"archived":["acme/a"]}"#)],
            owner_and_port,
            0,
            1,
        ),
        // covers: sidecar access
        case(
            "access on",
            &["access", "on", "--workspace", "acme"],
            &[],
            vec![ok(r#"{"workspace":"acme","agentsCanManage":true}"#)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "access off",
            &["access", "off"],
            &[],
            vec![ok(r#"{"workspace":"acme","agentsCanManage":false}"#)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "access status",
            &["access", "status"],
            &[],
            vec![ok(&list())],
            owner_and_port,
            0,
            1,
        ),
        case(
            "interrupt",
            &["interrupt", "alice"],
            &[],
            vec![ok(
                r#"{"address":"acme/alice","interrupted":true,"key":"Escape"}"#,
            )],
            owner_and_port,
            0,
            1,
        ),
        case(
            "interrupt, asleep",
            &["interrupt", "alice", "--json"],
            &[],
            vec![ok(r#"{"address":"acme/alice"}"#)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "review",
            &["review", "alice", "--workspace", "acme é"],
            &[],
            vec![ok(&review(r#""main_has_uncommitted_changes""#))],
            owner_and_port,
            0,
            1,
        ),
        case(
            "review, ready",
            &["review", "alice"],
            &[],
            vec![ok(&review("null"))],
            owner_and_port,
            0,
            1,
        ),
        case(
            "review, retired",
            &["review", "alice"],
            &[],
            vec![ok(r#"{"address":"a","retiredAt":5,"retiredHow":"landed"}"#)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "review, a reason it doesn't know",
            &["review", "alice"],
            &[],
            vec![ok(&review(r#""odd""#))],
            owner_and_port,
            0,
            1,
        ),
        traceback(case(
            "list, not JSON",
            &["list"],
            &[],
            vec![ok("<html>")],
            owner_and_port,
            1,
            1,
        )),
        traceback(case(
            "list, a name that is a number",
            &["list"],
            &[],
            vec![ok(r#"{"sidecars":[{"address":"a","name":5}]}"#)],
            owner_and_port,
            1,
            1,
        )),
        traceback(case(
            "new, an answer with no address",
            &["new", "a", "--harness", "h"],
            &[],
            vec![ok(r#"{"harness":"h"}"#)],
            owner_and_port,
            1,
            1,
        )),
        traceback(case(
            "review, a reason that is a list",
            &["review", "a"],
            &[],
            vec![ok(r#"{"address":"a","blocked":["x"]}"#)],
            owner_and_port,
            1,
            1,
        )),
    ];
    for c in v {
        rig.check(&c);
    }
}

fn harnesses() -> String {
    r#"{"ok":true,"harnesses":[
        {"id":"claude","name":"Claude Code","source":"built-in","program":"claude","installed":true,"resumable":true,"local":false,"modelFlag":true,"default":true},
        {"id":"opencode","name":"OpenCode","source":"shipped","program":"opencode","installed":false,"resumable":false,"local":false,"modelFlag":true,"default":false},
        {"id":"qwen-local","name":"Qwen Code on a local model é in Ollama","source":"profile","program":"qwen","installed":true,"resumable":true,"local":true,"modelFlag":true,"default":false},
        {"id":"my-preset","name":null,"source":"preset","program":"/opt/bin/agent","installed":true,"resumable":false,"local":false,"modelFlag":false}],
        "terminalOnly":["aider","bash"]}"#
        .to_string()
}

/// A started-fresh answer for `oc` whose brief is `brief` (JSON).
fn fresh_with(brief: &str) -> String {
    format!(
        r#"{{"address":"acme/oc","harness":"opencode","source":"shipped","resumed":false,"resumable":false,"startedFresh":true,"freshReason":"conversation_missing","brief":{brief}}}"#
    )
}

/// A sidecar that started fresh says its brief was re-sent only when one
/// was: both CLIs, word for word.
#[test]
fn started_fresh_says_brief_re_sent_only_when_one_went() {
    let rig = Rig::new(VERB, "resent");
    let gone = "started fresh acme/oc (opencode) \u{2014} its earlier conversation is gone";
    for (brief, said) in [
        (
            r#"{"path":"/w/.k2/sidecars/oc/BRIEF.md","bytes":12}"#,
            format!("{gone}; brief re-sent."),
        ),
        ("null", format!("{gone}.")),
        ("{}", format!("{gone}.")),
    ] {
        let body = fresh_with(brief);
        let replies = vec![ok(&body)];
        let c = case(
            "started fresh",
            &["new", "oc", "--harness", "opencode"],
            &[],
            replies,
            owner_and_port,
            0,
            1,
        );
        rig.prepare(Side::Bash, &c);
        let bash = rig.run(true, &c);
        let bash_sent = rig.read(Side::Bash, false, c.name).len();
        let (binary, binary_sent) = rig.binary(&c, false);
        for (side, out, sent) in [
            ("bash", &bash, bash_sent),
            ("binary", &binary, binary_sent.len()),
        ] {
            assert_eq!(
                (out.code, sent),
                (Some(0), 1),
                "brief {brief}: {side}: {out:?}"
            );
            assert_eq!(
                out.stderr.lines().last(),
                Some(said.as_str()),
                "brief {brief}: {side}'s last line: {out:?}"
            );
        }
    }
}

fn refused(code: &str, hint: &str) -> String {
    format!(r#"{{"ok":false,"error":{{"code":"{code}","hint":"{hint}"}}}}"#)
}

/// Open-ended sidecars: any harness K5 has, its notes and its refusals.
#[test]
fn sidecar_open_ended_harnesses() {
    let rig = Rig::new(VERB, "open");
    let fresh = |reason: &str| {
        format!(
            r#"{{"address":"acme/oc","harness":"opencode","source":"shipped","resumed":false,"resumable":false,"startedFresh":true,"freshReason":{reason},"brief":{{"path":"/w/.k2/sidecars/oc/BRIEF.md","bytes":12}}}}"#
        )
    };
    let mut v = vec![
        // covers: sidecar harnesses
        case(
            "harnesses",
            &["harnesses"],
            &[],
            vec![ok(&harnesses())],
            owner_and_port,
            0,
            1,
        ),
        case(
            "harnesses --workspace, none",
            &["harnesses", "--workspace", "acme é&x"],
            &[],
            vec![ok(r#"{"ok":true,"harnesses":[],"terminalOnly":[]}"#)],
            owner_and_port,
            0,
            1,
        ),
        // covers: sidecar harnesses --json
        case(
            "harnesses --json: the body as it came",
            &["harnesses", "--json"],
            &[],
            vec![ok(&harnesses())],
            owner_and_port,
            0,
            1,
        ),
        case(
            "new, a harness that can't resume: the note",
            &["new", "oc", "--harness", "opencode"],
            &[],
            vec![ok(
                r#"{"address":"acme/oc","harness":"opencode","source":"shipped","resumed":false,"resumable":false,"startedFresh":false,"freshReason":null}"#,
            )],
            owner_and_port,
            0,
            1,
        ),
        case(
            "new, a harness that resumes: no note",
            &[
                "new",
                "q",
                "--harness",
                "qwen-local",
                "--model",
                "qwen3-coder",
            ],
            &[],
            vec![ok(
                r#"{"address":"acme/q","harness":"qwen-local","source":"profile","resumed":true,"resumable":true,"startedFresh":false,"freshReason":null}"#,
            )],
            owner_and_port,
            0,
            1,
        ),
        case(
            "new --json, started fresh: the body as it came",
            &["new", "oc", "--harness", "opencode", "--json"],
            &[],
            vec![ok(&fresh(r#""profile_no_conversation""#))],
            owner_and_port,
            0,
            1,
        ),
        // covers: sidecar list --json
        case(
            "list --json, rows with source and resumable",
            &["list", "--json"],
            &[],
            vec![ok(
                r#"{"workspace":"acme","live":1,"cap":8,"sidecars":[{"address":"acme/oc","name":"oc","harness":"opencode","source":"shipped","resumable":false,"state":"live"}]}"#,
            )],
            owner_and_port,
            0,
            1,
        ),
        case(
            "list, rows with source and resumable",
            &["list"],
            &[("TZ", "UTC")],
            vec![ok(
                r#"{"workspace":"acme","live":0,"cap":8,"sidecars":[{"address":"acme/oc","name":"oc","harness":"opencode","source":"shipped","resumable":false,"state":"asleep","lastSeenAt":1763600000}]}"#,
            )],
            owner_and_port,
            0,
            1,
        ),
        traceback(case(
            "harnesses, a name that is a number",
            &["harnesses"],
            &[],
            vec![ok(r#"{"harnesses":[{"id":"a","name":5}]}"#)],
            owner_and_port,
            1,
            1,
        )),
        traceback(case(
            "harnesses, terminal-only names that are not text",
            &["harnesses"],
            &[],
            vec![ok(r#"{"harnesses":[],"terminalOnly":[1]}"#)],
            owner_and_port,
            1,
            1,
        )),
        traceback(case(
            "new, a fresh reason that is a list",
            &["new", "oc", "--harness", "opencode"],
            &[],
            vec![ok(
                r#"{"address":"acme/oc","harness":"opencode","startedFresh":true,"freshReason":["x"]}"#,
            )],
            owner_and_port,
            1,
            1,
        )),
    ];
    for (name, reason) in [
        (
            "new, started fresh: no conversation part",
            r#""profile_no_conversation""#,
        ),
        (
            "new, started fresh: not captured",
            r#""conversation_not_captured""#,
        ),
        ("new, started fresh: gone", r#""conversation_missing""#),
        ("new, started fresh: a reason it doesn't know", r#""odd""#),
        ("new, started fresh: no reason", "null"),
    ] {
        v.push(case(
            name,
            &["new", "oc", "--harness", "opencode"],
            &[],
            vec![ok(&fresh(reason))],
            owner_and_port,
            0,
            1,
        ));
    }
    for (name, brief) in [
        ("new, started fresh, no brief: none re-sent", "null"),
        ("new, started fresh, an empty brief: none re-sent", "{}"),
    ] {
        v.push(case(
            name,
            &["new", "oc", "--harness", "opencode"],
            &[],
            vec![ok(&fresh_with(brief))],
            owner_and_port,
            0,
            1,
        ));
    }
    // Each harness refusal: its `code: hint` line and its exit.
    for (name, status, code, hint, exit) in [
        (
            "harness_unknown",
            400,
            "harness_unknown",
            "no harness nope here; k5 sidecar harnesses lists them, k5 model list the models",
            2,
        ),
        (
            "harness_terminal_only",
            400,
            "harness_terminal_only",
            "aider only works in a terminal tab; open it from the + menu",
            2,
        ),
        (
            "harness_not_installed",
            409,
            "harness_not_installed",
            "opencode is not installed: npm i -g opencode-ai",
            1,
        ),
        (
            "harness_not_added",
            409,
            "harness_not_added",
            "qwen-code is not added here: k5 model draft qwen-code, then k5 model add qwen-code",
            1,
        ),
        (
            "model_script_changed",
            409,
            "model_script_changed",
            "the program changed since it was approved; ask for it again",
            1,
        ),
        (
            "missing_required_secret",
            409,
            "missing_required_secret",
            "missing OPENAI_API_KEY: k5 preset set my-preset --env OPENAI_API_KEY=k2v://...",
            1,
        ),
        (
            "model_flag_unsupported",
            400,
            "model_flag_unsupported",
            "my-preset takes no --model",
            2,
        ),
    ] {
        let label: &'static str = Box::leak(format!("refused: {name}").into_boxed_str());
        v.push(case(
            label,
            &["new", "a", "--harness", "h", "--model", "m"],
            &[],
            vec![Reply::Answer(status, refused(code, hint))],
            owner_and_port,
            exit,
            1,
        ));
    }
    v.push(case(
        "refused --json: nothing on stdout",
        &["new", "a", "--harness", "aider", "--json"],
        &[],
        vec![Reply::Answer(
            400,
            refused(
                "harness_terminal_only",
                "aider only works in a terminal tab",
            ),
        )],
        owner_and_port,
        2,
        1,
    ));
    v.push(case(
        "harnesses, refused",
        &["harnesses"],
        &[],
        vec![Reply::Answer(403, PERMISSION_ASK.into())],
        owner_and_port,
        3,
        1,
    ));
    for c in v {
        rig.check(&c);
    }
}

#[test]
fn sidecar_land_and_retire() {
    let rig = Rig::new(VERB, "land");
    let landed = r#"{"address":"acme/alice","count":1,"onto":"main","from":"aaaaaaaaaaaaaaa","to":"bbbbbbbbbbbbbbbbb","retired":{"branchDeleted":true}}"#;
    let v = vec![
        case(
            "land --yes: the review, then the land",
            &["land", "alice", "--yes"],
            &[],
            vec![ok(&review("null")), ok(landed)],
            owner_and_port,
            0,
            2,
        ),
        case(
            "land -y --keep --json: the review on stderr",
            &["land", "alice", "-y", "--keep", "--json"],
            &[],
            vec![ok(&review("null")), ok(landed)],
            owner_and_port,
            0,
            2,
        ),
        case(
            "land --yes, not retired",
            &["land", "alice", "--yes"],
            &[],
            vec![
                ok(r#"{"address":"a","onto":"main"}"#),
                ok(
                    r#"{"address":"a","count":2,"retireError":{"code":"busy","hint":"it is live"}}"#,
                ),
            ],
            owner_and_port,
            0,
            2,
        ),
        case(
            "land with no terminal to ask on",
            &["land", "alice"],
            &[],
            vec![ok(&review("null"))],
            owner_and_port,
            2,
            1,
        ),
        case(
            "land, nothing to land",
            &["land", "alice", "--yes"],
            &[],
            vec![ok(&review(r#""already_landed""#))],
            owner_and_port,
            1,
            1,
        ),
        case(
            "land, a refused review",
            &["land", "alice", "--yes"],
            &[],
            vec![Reply::Answer(
                404,
                r#"{"error":{"code":"no_such_sidecar","hint":"none"}}"#.into(),
            )],
            owner_and_port,
            4,
            1,
        ),
        case(
            "retire",
            &["retire", "alice", "--keep-branch"],
            &[],
            vec![ok(r#"{"address":"acme/alice","how":"landed"}"#)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "retire --discard --yes: the review on stderr",
            &["retire", "alice", "--discard", "--yes"],
            &[],
            vec![
                ok(&review("null")),
                ok(
                    r#"{"address":"acme/alice","how":"discarded","branchDeleted":true,"discardedCommits":[{"sha":"aaaaaaaaaaaaaa"},{"sha":"bbbbbbbbbbbbbbbbb"}]}"#,
                ),
            ],
            owner_and_port,
            0,
            2,
        ),
        case(
            "retire --discard with no terminal to ask on",
            &["retire", "alice", "--discard"],
            &[],
            vec![ok(&review("null"))],
            owner_and_port,
            2,
            1,
        ),
    ];
    for c in v {
        rig.check(&c);
    }
}

#[test]
fn sidecar_refusals() {
    let rig = Rig::new(VERB, "refuse");
    let v = vec![
        case(
            "403 with a permission card: the closing line",
            &["new", "a", "--harness", "h"],
            &[],
            vec![Reply::Answer(403, PERMISSION_ASK.into())],
            owner_and_port,
            3,
            1,
        ),
        case(
            "401 is 1",
            &["list"],
            &[],
            vec![Reply::Answer(401, REFUSED.into())],
            owner_and_port,
            1,
            1,
        ),
        case(
            "400, --json prints nothing",
            &["stop", "a", "--json"],
            &[],
            vec![Reply::Answer(
                400,
                r#"{"error":{"code":"bad_name","hint":"say a name"}}"#.into(),
            )],
            owner_and_port,
            2,
            1,
        ),
        case(
            "404",
            &["access", "status"],
            &[],
            vec![Reply::Answer(
                404,
                r#"{"error":{"code":"not_found"}}"#.into(),
            )],
            owner_and_port,
            4,
            1,
        ),
        case(
            "500, no body",
            &["archive", "a"],
            &[],
            vec![Reply::Answer(500, String::new())],
            owner_and_port,
            1,
            1,
        ),
        case(
            "500, not JSON",
            &["interrupt", "a"],
            &[],
            vec![Reply::Answer(500, format!("boom é\r\n{}", "x".repeat(400)))],
            owner_and_port,
            1,
            1,
        ),
        case(
            "403, an error that is a list",
            &["list"],
            &[],
            vec![Reply::Answer(403, r#"{"error":["a",1]}"#.into())],
            owner_and_port,
            3,
            1,
        ),
    ];
    for c in v {
        rig.check(&c);
    }
}

#[test]
fn sidecar_with_a_passport() {
    let rig = Rig::new(VERB, "pass");
    let cell = |extra: &[(&'static str, &str)]| {
        let mut e = with_passport(&[("K2_HOOK_SOCK", "{sock}")]);
        e.extend(extra.iter().map(|(k, v)| (*k, v.to_string())));
        e
    };
    let not_served = || Reply::Answer(404, r#"{"error":"route not served on cell socket"}"#.into());
    let v = vec![
        with(
            with_passport(&[]),
            case(
                "a host session: the passport over TCP",
                &["list"],
                &[],
                vec![ok(&list())],
                port_only,
                0,
                1,
            ),
        ),
        with(
            with_passport(&[]),
            // The refusal names no live passport, so the EXIT trap asks
            // whoami about it (`_permission_note_flush`).
            case(
                "a refused passport",
                &["stop", "a"],
                &[],
                vec![Reply::Answer(403, REFUSED.into())],
                port_only,
                3,
                2,
            ),
        ),
        with(
            cell(&[]),
            case(
                "the cell socket: a GET",
                &["review", "a"],
                &[],
                vec![ok(&review("null"))],
                port_only,
                0,
                1,
            ),
        ),
        with(
            cell(&[]),
            case(
                "the cell socket: a POST",
                &["stop", "a"],
                &[],
                vec![ok(r#"{"address":"a","stopped":true}"#)],
                port_only,
                0,
                1,
            ),
        ),
        with(
            cell(&[]),
            case(
                "not served there: a POST goes on to TCP",
                &["access", "on"],
                &[],
                vec![
                    not_served(),
                    ok(r#"{"workspace":"w","agentsCanManage":true}"#),
                ],
                port_only,
                0,
                2,
            ),
        ),
        with(
            cell(&[]),
            case(
                "no answer there: a GET goes on to TCP",
                &["list"],
                &[],
                vec![Reply::Close, ok(&list())],
                port_only,
                0,
                2,
            ),
        ),
        waited(with(
            cell(&[]),
            case(
                "no answer there: a POST is never sent again",
                &["new", "a", "--harness", "h"],
                &[],
                vec![Reply::Close],
                port_only,
                1,
                1,
            ),
        )),
        with(
            cell(&[]),
            case(
                "a refusal there is the answer",
                &["retire", "a"],
                &[],
                vec![Reply::Answer(403, PERMISSION_ASK.into())],
                port_only,
                3,
                1,
            ),
        ),
        with(
            with_passport(&[("K2_HOOK_SOCK", "{deadsock}")]),
            case(
                "a socket file nothing listens on: a POST goes on to TCP",
                &["interrupt", "a"],
                &[],
                vec![ok(r#"{"address":"a"}"#)],
                port_only,
                0,
                1,
            ),
        ),
    ];
    for c in v {
        rig.check(&c);
    }
}

#[test]
fn sidecar_with_no_answer() {
    let rig = Rig::new(VERB, "none");
    let port = dead_port();
    let v = vec![
        case(
            "an empty reply",
            &["list"],
            &[],
            vec![Reply::Close],
            owner_and_port,
            1,
            1,
        ),
        case(
            "a reset",
            &["stop", "a"],
            &[],
            vec![Reply::Reset],
            owner_and_port,
            1,
            1,
        ),
        case(
            "not HTTP",
            &["review", "a"],
            &[],
            vec![Reply::Raw(GARBAGE.to_vec())],
            owner_and_port,
            1,
            1,
        ),
        case(
            "nothing listens: a GET",
            &["list"],
            &[("K2_PORT", port.as_str())],
            vec![],
            owner_only,
            1,
            0,
        ),
        case(
            "nothing listens: a POST",
            &["archive", "a"],
            &[("K2_PORT", port.as_str())],
            vec![],
            owner_only,
            1,
            0,
        ),
    ];
    for c in v {
        rig.check(&c);
    }
}

/// Help never acts: each verb that changes something, with `-h` or
/// `--help` first, in the middle or last, prints the help and sends
/// nothing (`cmd_sidecar` looks at every word first).
#[test]
fn sidecar_help_never_acts() {
    let rig = Rig::new(VERB, "helpacts");
    let mut v = Vec::new();
    for words in [
        &["new", "a", "--harness", "h"][..],
        &["stop", "a", "--force"],
        &["archive", "--all-stopped"],
        &["access", "on"],
        &["interrupt", "a"],
        &["land", "a", "--yes"],
        &["retire", "a", "--discard", "--yes"],
    ] {
        for (flag, at) in [("-h", 1), ("--help", 2), ("-h", words.len())] {
            let mut line = words.to_vec();
            line.insert(at.min(line.len()), flag);
            let args: &'static [&'static str] = Box::leak(line.into_boxed_slice());
            let name: &'static str =
                Box::leak(format!("{} {flag} at {at}", words[0]).into_boxed_str());
            v.push(case(name, args, &[], vec![], owner_and_port, 0, 0));
        }
    }
    for c in v {
        rig.check(&c);
    }
}

/// The lines name the command by the brand's name (in a build with
/// `K2_BRAND_DIR=brand/xy` they say `xy`), never a typed `k2` or `k5`.
#[test]
fn the_lines_say_the_brand_s_name() {
    let rig = Rig::new(VERB, "brand");
    let cli = k2_client::brand::CLI_NAME;
    for (args, want) in [
        (
            &["list", "x"][..],
            format!("usage: {cli} sidecar list [--workspace <ws>] [--json]\n"),
        ),
        (
            &["stop", "a", "--bad"],
            format!("usage: unknown flag '--bad' ({cli} sidecar --help)\n"),
        ),
        (
            &["stop"],
            format!("usage: {cli} sidecar stop <name> [--workspace <ws>] [--force] [--json]\n"),
        ),
    ] {
        let c = case("brand", args, &[], vec![], owner_and_port, 2, 0);
        let (out, log) = rig.binary(&c, false);
        assert_eq!(out.stderr, want, "{args:?}");
        assert_eq!(out.code, Some(2), "{args:?}");
        assert!(log.is_empty(), "{args:?}");
    }
}
