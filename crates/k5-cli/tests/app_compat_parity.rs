//! `k5-cli app compat` and `app identity` against the shell CLI's
//! (`cli/src/app-compat.sh`), on the parity rig ([`common::parity`]):
//! the same requests, stdout, stderr and exit code.
//!
//! - `compat on|off|sync-users|set|status`: the layer's view (with and
//!   without settings), off, the users synced, issuers, warnings and a
//!   note; `--json`; `--db` and `--db=`; any setting and value for `set`.
//! - `identity issuer add|rm`, `issuers` (a list above 256 KiB) and
//!   `unlink`; `--json`; a `--jwks` that isn't https.
//! - The usage lines (one JSON line, exit 1) and the pages with no verb.
//! - A refusal (3), a 400 (`_app_db_fail`, 1), a 404 (3), a held 202 (the
//!   shell's refusal line, 3), no daemon (3).
//! - Python's raise on an answer that isn't the shape.
//! - Help never acts.

#![cfg(unix)]

mod common;

use common::parity::*;
use common::stub::Reply;

const VERB: &str = "app";

fn traceback(c: Case) -> Case {
    Case {
        compare: Compare::Traceback,
        ..c
    }
}

fn shell(c: Case) -> Case {
    Case {
        compare: Compare::Shell,
        ..c
    }
}

/// One answer with `status`, and the exit it ends with.
fn one(
    name: &'static str,
    args: &'static [&'static str],
    status: u16,
    body: &str,
    code: i32,
) -> Case {
    case(
        name,
        args,
        &[],
        vec![Reply::Answer(status, body.to_string())],
        owner_and_port,
        code,
        1,
    )
}

fn stop(name: &'static str, args: &'static [&'static str], code: i32) -> Case {
    case(name, args, &[], vec![], owner_and_port, code, 0)
}

const ON: &str = r#"{"ok":true,"app":"acme","compat":{"app":"acme","database":"acme_main","authenticator":"acme_auth","anon":true,"serviceKeyPublic":false,"sub":"uuid","unknownEmail":"refuse","schemas":["public","api é"],"origins":["https://a.example","https://b.example"],"limits":{"maxRows":1000,"maxAnswerMib":64}},"users":{"inserted":3,"updated":1,"deleted":0},"issuers":[{"key":"firebase","issuer":"https://securetoken.example/acme","audience":"acme","keys":{"fetched":true}},{"key":"auth0","issuer":"https://acme.example/","audience":"api","keys":{}}],"warnings":["the anon role reads public é"],"note":"restart the App"}"#;

const REMOVING: &str = r#"{"ok":true,"app":"acme","on":true,"removing":{"says":"waiting for a lock on public.memberships that session 7 (acme, active) holds","seconds":4}}"#;

const OFF: &str = r#"{"ok":true,"app":"acme","on":false}"#;

const REFUSED: &str = r#"{"error":{"code":"owner_only","hint":"Only the owner."}}"#;

#[test]
fn compat_answers_as_the_shell_does() {
    let rig = Rig::new(VERB, "compat");
    let v = vec![
        // covers: app compat
        one(
            "on",
            &["compat", "on", "acme", "--db", "acme_main"],
            200,
            ON,
            0,
        ),
        // covers: app compat
        one(
            "on --db=, an empty word before the App",
            &["compat", "on", "", "acme", "--db=acme_main", "extra"],
            200,
            r#"{"compat":{"app":"acme","schemas":[],"origins":[],"limits":{}}}"#,
            0,
        ),
        // covers: app compat --json
        one(
            "on --json",
            &["compat", "on", "acme", "--db", "acme_main", "--json"],
            200,
            ON,
            0,
        ),
        // covers: app compat
        one("off", &["compat", "off", "acme"], 200, OFF, 0),
        // covers: app compat --json
        one(
            "off --json",
            &["compat", "off", "--json", "acme"],
            200,
            OFF,
            0,
        ),
        // covers: app compat
        one(
            "sync-users",
            &["compat", "sync-users", "acme"],
            200,
            r#"{"users":{"inserted":0,"updated":2,"deleted":1}}"#,
            0,
        ),
        // covers: app compat
        one(
            "set: any setting and value",
            &["compat", "set", "acme", "session-bearer-public", "on é"],
            200,
            r#"{"compat":{"app":"acme","database":"d","authenticator":"a","anon":false,"serviceKeyPublic":true,"sub":"email","unknownEmail":"create","schemas":"ab","origins":null,"limits":{"maxRows":2.5}},"warnings":[],"note":""}"#,
            0,
        ),
        // covers: app compat
        one(
            "set: an empty value is left out",
            &["compat", "set", "acme", "anon", ""],
            200,
            r#"{"note":"nothing changed"}"#,
            0,
        ),
        // covers: app compat
        one("status", &["compat", "status", "acme é&x"], 200, ON, 0),
        // covers: app compat
        one("status: off", &["compat", "status", "acme"], 200, OFF, 0),
        // covers: app compat
        one(
            "status: off, settings kept",
            &["compat", "status", "acme"],
            200,
            r#"{"ok":true,"app":"acme","on":false,"kept":{"database":"d"},"note":"kept for the next on: é"}"#,
            0,
        ),
        // covers: app compat
        one(
            "off --forget",
            &["compat", "off", "acme", "--forget"],
            200,
            r#"{"ok":true,"app":"acme","kept":false,"note":"gone"}"#,
            0,
        ),
        // covers: app compat
        one(
            "on --remove-unknown",
            &["compat", "on", "acme", "--db", "d", "--remove-unknown", "3"],
            200,
            ON,
            0,
        ),
        // covers: app compat
        one(
            "status --unknown",
            &["compat", "status", "acme", "--unknown", "--db", "acme main"],
            200,
            r#"{"ok":true,"app":"acme","database":"acme main","unknown":2,"people":[{"id":"d-1","email":"ann@example.com","created":"2026-01-02","lastSignIn":"2026-03-04"},{"id":"d-2","email":null,"created":null,"lastSignIn":null}],"note":"2 people é"}"#,
            0,
        ),
        one(
            "status --unknown, nobody",
            &["compat", "status", "acme", "--unknown"],
            200,
            r#"{"ok":true,"people":[],"note":"everyone is known"}"#,
            0,
        ),
        // What it waits for, asked every 3 s and said once, on stderr.
        case(
            "sync-users --remove-unknown, a long one",
            &["compat", "sync-users", "acme", "--remove-unknown", "2"],
            &[],
            vec![
                Reply::Late(
                    std::time::Duration::from_secs(8),
                    200,
                    r#"{"users":{"inserted":0,"updated":0,"deleted":2},"note":"2 people deleted"}"#.into(),
                ),
                Reply::Answer(200, REMOVING.into()),
                Reply::Answer(200, REMOVING.into()),
            ],
            owner_and_port,
            0,
            3,
        ),
        // No answer: the removal goes on there, and both say how to see it.
        case(
            "sync-users --remove-unknown, no answer",
            &["compat", "sync-users", "acme", "--remove-unknown", "2"],
            &[],
            vec![Reply::Close],
            owner_and_port,
            3,
            1,
        ),
        Case {
            env: with_passport(&[("K2_HOOK_SOCK", "{sock}")]),
            compare: Compare::Waited,
            ..case(
                "sync-users --remove-unknown, no answer on the cell socket",
                &["compat", "sync-users", "acme", "--remove-unknown", "2"],
                &[],
                vec![Reply::Close],
                port_only,
                1,
                1,
            )
        },
        // covers: app compat
        one(
            "sync-users --remove-unknown=",
            &["compat", "sync-users", "acme", "--remove-unknown=2"],
            200,
            r#"{"users":{"inserted":0,"updated":0,"deleted":2},"warnings":["w"]}"#,
            0,
        ),
        // covers: app compat --json
        one(
            "status --json",
            &["compat", "status", "acme", "--json", "--db", "x"],
            200,
            ON,
            0,
        ),
        one(
            "on: a refusal",
            &["compat", "on", "acme", "--db", "d"],
            403,
            REFUSED,
            3,
        ),
        one(
            "on --json: a refusal",
            &["compat", "on", "acme", "--db", "d", "--json"],
            403,
            REFUSED,
            3,
        ),
        one(
            "on: while people are removed",
            &["compat", "on", "acme", "--db", "d"],
            423,
            r#"{"ok":false,"error":{"code":"removal_running","hint":"a removal of people is running in d: try again when it is done"}}"#,
            3,
        ),
        one(
            "status: a refusal",
            &["compat", "status", "acme"],
            403,
            REFUSED,
            3,
        ),
        one(
            "on: a 400",
            &["compat", "on", "acme", "--db", "nosuch"],
            400,
            r#"{"error":{"code":"db_not_found","hint":"no database nosuch é"}}"#,
            1,
        ),
        one(
            "set: a 404",
            &["compat", "set", "acme", "x", "y"],
            404,
            r#"{"error":{"code":"app_not_found","hint":"no App"}}"#,
            3,
        ),
        one(
            "on: held (the shell's refusal line)",
            &["compat", "on", "acme", "--db", "d"],
            202,
            r#"{"status":"held","request":{"id":"w1"},"hint":"held for the owner"}"#,
            3,
        ),
        traceback(one(
            "on: an answer that is a list",
            &["compat", "on", "acme", "--db", "d"],
            200,
            "[1]",
            1,
        )),
        traceback(one(
            "status: schemas with a number",
            &["compat", "status", "acme"],
            200,
            r#"{"compat":{"app":"acme","schemas":["a",1]}}"#,
            1,
        )),
        traceback(one(
            "status: compat that is a list",
            &["compat", "status", "acme"],
            200,
            r#"{"compat":[1]}"#,
            1,
        )),
        traceback(one(
            "status: limits that is a string",
            &["compat", "status", "acme"],
            200,
            r#"{"compat":{"app":"acme","limits":"x"}}"#,
            1,
        )),
        traceback(one(
            "status: issuers that is a number",
            &["compat", "status", "acme"],
            200,
            r#"{"issuers":7}"#,
            1,
        )),
        traceback(one(
            "status: not JSON",
            &["compat", "status", "acme"],
            200,
            "nope",
            1,
        )),
    ];
    for c in v {
        rig.check(&c);
    }
}

#[test]
fn identity_answers_as_the_shell_does() {
    let rig = Rig::new(VERB, "ident");
    let issuers = r#"{"app":"acme","issuers":[{"key":"firebase","issuer":"https://securetoken.example/acme","audience":"acme","keys":{"fetched":true}},{"key":"k2","issuer":"i","audience":null}]}"#;
    let v = vec![
        // covers: app identity
        one(
            "issuer add",
            &[
                "identity",
                "issuer",
                "add",
                "acme",
                "--key",
                "firebase",
                "--issuer",
                "https://securetoken.example/acme",
                "--audience",
                "acme",
                "--jwks",
                "https://keys.example/jwks.json",
            ],
            200,
            issuers,
            0,
        ),
        // covers: app identity --json
        one(
            "issuer add --json",
            &[
                "identity",
                "issuer",
                "add",
                "--json",
                "acme",
                "--key",
                "k",
                "--issuer",
                "i",
                "--audience",
                "a",
                "--jwks",
                "https://j",
            ],
            200,
            issuers,
            0,
        ),
        // covers: app identity
        one(
            "issuer rm",
            &["identity", "issuer", "rm", "acme", "firebase"],
            200,
            r#"{"app":"acme","issuers":[],"note":"removed é"}"#,
            0,
        ),
        // covers: app identity
        one(
            "issuers",
            &["identity", "issuers", "acme é", "extra"],
            200,
            issuers,
            0,
        ),
        // covers: app identity --json
        one(
            "issuers --json",
            &["identity", "issuers", "acme", "--json"],
            200,
            issuers,
            0,
        ),
        // covers: app identity
        one(
            "unlink",
            &["identity", "unlink", "acme", "zoe@example.com"],
            200,
            r#"{"user":"zoe@example.com","cleared":2}"#,
            0,
        ),
        // covers: app identity --json
        one(
            "unlink --json",
            &["identity", "unlink", "acme", "zoe", "--json"],
            200,
            r#"{"user":"zoe","cleared":0}"#,
            0,
        ),
        one(
            "unlink: a refusal",
            &["identity", "unlink", "acme", "zoe"],
            403,
            REFUSED,
            3,
        ),
        one(
            "unlink: a 400",
            &["identity", "unlink", "acme", "zoe"],
            400,
            r#"{"error":{"code":"bad_user","hint":"h"}}"#,
            1,
        ),
        one(
            "issuers: a 404",
            &["identity", "issuers", "acme"],
            404,
            r#"{"error":{"code":"app_not_found","hint":"no App"}}"#,
            3,
        ),
        traceback(one(
            "unlink: an answer that is a list",
            &["identity", "unlink", "acme", "zoe"],
            200,
            "[]",
            1,
        )),
        traceback(one(
            "issuers: an issuer that is a string",
            &["identity", "issuers", "acme"],
            200,
            r#"{"issuers":["x"]}"#,
            1,
        )),
        traceback(one(
            "issuers: keys that is a list",
            &["identity", "issuers", "acme"],
            200,
            r#"{"issuers":[{"key":"k","keys":[1]}]}"#,
            1,
        )),
    ];
    for c in v {
        rig.check(&c);
    }
}

/// One answer above 256 KiB: thousands of issuers.
#[test]
fn identity_issuers_a_large_list() {
    let rig = Rig::new(VERB, "identbig");
    let rows: Vec<String> = (0..3000)
        .map(|n| {
            format!(
                r#"{{"key":"issuer-{n}","issuer":"https://tokens.example/project-{n}","audience":"audience-{n} é","keys":{{"fetched":{}}}}}"#,
                n % 2 == 0
            )
        })
        .collect();
    let body = format!(r#"{{"app":"acme","issuers":[{}]}}"#, rows.join(","));
    assert!(body.len() > 256 * 1024, "{}", body.len());
    for args in [
        &["identity", "issuers", "acme"][..],
        &["identity", "issuers", "acme", "--json"],
    ] {
        rig.check(&case(
            "a large list",
            args,
            &[],
            vec![ok(&body)],
            owner_and_port,
            0,
            1,
        ));
    }
}

#[test]
fn usage_answers_as_the_shell_does() {
    let rig = Rig::new(VERB, "compatuse");
    let v = vec![
        stop("compat: the page", &["compat"], 0),
        stop("compat: an empty verb, the page", &["compat", ""], 0),
        stop("compat: an unknown verb", &["compat", "bogus"], 1),
        stop("compat --json: not a verb", &["compat", "--json"], 1),
        stop("compat on: no App", &["compat", "on"], 1),
        stop("compat on: no database", &["compat", "on", "acme"], 1),
        stop(
            "compat on: an empty --db=",
            &["compat", "on", "acme", "--db="],
            1,
        ),
        stop("compat on: --db last", &["compat", "on", "acme", "--db"], 1),
        stop(
            "compat on: an empty --db",
            &["compat", "on", "acme", "--db", ""],
            1,
        ),
        stop(
            "compat off: an unknown flag",
            &["compat", "off", "acme", "--bogus é"],
            1,
        ),
        stop(
            "compat on: --forget",
            &["compat", "on", "acme", "--db", "d", "--forget"],
            1,
        ),
        stop(
            "compat off: --remove-unknown",
            &["compat", "off", "acme", "--remove-unknown", "3"],
            1,
        ),
        stop(
            "compat on: --remove-unknown, not a number",
            &["compat", "on", "acme", "--db", "d", "--remove-unknown=all"],
            1,
        ),
        stop(
            "compat sync-users: --remove-unknown= with nothing",
            &["compat", "sync-users", "acme", "--remove-unknown="],
            1,
        ),
        stop(
            "compat on: --unknown",
            &["compat", "on", "acme", "--db", "d", "--unknown"],
            1,
        ),
        stop(
            "compat on: --remove-unknown last",
            &["compat", "on", "acme", "--db", "d", "--remove-unknown"],
            1,
        ),
        stop(
            "compat set: one word",
            &["compat", "set", "acme", "anon"],
            1,
        ),
        stop(
            "compat set: three words",
            &["compat", "set", "acme", "a", "b", "c"],
            1,
        ),
        stop("compat status: no App", &["compat", "status", "--json"], 1),
        stop("identity: the page", &["identity"], 0),
        stop("identity: an unknown verb", &["identity", "bogus"], 1),
        stop("identity --json: not a verb", &["identity", "--json"], 1),
        stop("identity issuer: no verb", &["identity", "issuer"], 1),
        stop(
            "identity issuer: an unknown verb",
            &["identity", "issuer", "list", "acme"],
            1,
        ),
        stop("identity issuers: no App", &["identity", "issuers"], 1),
        stop(
            "identity issuer add: no --jwks",
            &[
                "identity",
                "issuer",
                "add",
                "acme",
                "--key",
                "k",
                "--issuer",
                "i",
                "--audience",
                "a",
            ],
            1,
        ),
        stop(
            "identity issuer add: a --jwks that isn't https",
            &[
                "identity",
                "issuer",
                "add",
                "acme",
                "--key",
                "k",
                "--issuer",
                "i",
                "--audience",
                "a",
                "--jwks",
                "http://127.0.0.1:9/jwks.json",
            ],
            1,
        ),
        stop(
            "identity issuer add: --key last",
            &["identity", "issuer", "add", "acme", "--key"],
            1,
        ),
        stop(
            "identity issuer add: an empty --audience",
            &["identity", "issuer", "add", "acme", "--audience", ""],
            1,
        ),
        stop(
            "identity issuer add: --key= is an unknown flag",
            &["identity", "issuer", "add", "acme", "--key=k"],
            1,
        ),
        stop(
            "identity issuer rm: no issuer",
            &["identity", "issuer", "rm", "acme"],
            1,
        ),
        stop(
            "identity issuer rm: two issuers",
            &["identity", "issuer", "rm", "acme", "a", "b"],
            1,
        ),
        stop(
            "identity unlink: no user",
            &["identity", "unlink", "acme"],
            1,
        ),
        stop("identity unlink: no App", &["identity", "unlink"], 1),
    ];
    for c in v {
        rig.check(&c);
    }
}

#[test]
fn help_never_acts() {
    let rig = Rig::new(VERB, "compathelp");
    for args in [
        &["compat", "on", "acme", "--db", "d", "-h"][..],
        &["compat", "off", "--help", "acme"],
        &["compat", "set", "acme", "anon", "on", "-h"],
        &["compat", "sync-users", "acme", "--help"],
        &["compat", "status", "-h"],
        &["identity", "issuer", "--help"],
        &["identity", "issuer", "-h"],
        &[
            "identity",
            "issuer",
            "add",
            "acme",
            "--key",
            "k",
            "--issuer",
            "i",
            "--audience",
            "a",
            "--jwks",
            "https://j",
            "-h",
        ],
        &["identity", "issuer", "rm", "acme", "k", "--help"],
        &["identity", "unlink", "-h", "acme", "zoe"],
        &["identity", "issuers", "acme", "--help"],
    ] {
        rig.check(&shell(stop("help never acts", args, 0)));
    }
    // A bash bug, copied: the shell's loops take `-h` as a value flag's
    // value, so these lines are sent. The binary hands every line with -h
    // or --help to the shell, so both sides send them. They flip once the
    // shell reads help there first.
    rig.check(&shell(one(
        "help as --db's value: the shell sends it",
        &["compat", "on", "acme", "--db", "-h"],
        200,
        ON,
        0,
    )));
    rig.check(&shell(one(
        "help as --key's value: the shell sends it",
        &[
            "identity",
            "issuer",
            "add",
            "acme",
            "--key",
            "-h",
            "--issuer",
            "i",
            "--audience",
            "a",
            "--jwks",
            "https://j",
        ],
        200,
        ON,
        0,
    )));
}

#[test]
fn no_daemon() {
    let rig = Rig::new(VERB, "compatdead");
    let dead = dead_port();
    for args in [
        &["compat", "on", "acme", "--db", "d"][..],
        &["compat", "status", "acme"],
        &["identity", "unlink", "acme", "zoe"],
    ] {
        rig.check(&case(
            "no daemon",
            args,
            &[("K2_PORT", dead.as_str())],
            vec![],
            owner_only,
            3,
            0,
        ));
    }
}

/// Ctrl-C while the server removes people: both sides end at once, and say
/// that it goes on there.
#[test]
fn a_removal_stopped_here_goes_on_there_and_both_say_so() {
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    let rig = Rig::new(VERB, "compat-stop");
    let words = [
        "app",
        "compat",
        "sync-users",
        "acme",
        "--remove-unknown",
        "2",
    ];
    for (side, signal) in [
        (Side::Bash, libc::SIGINT),
        (Side::Rust, libc::SIGINT),
        (Side::Bash, libc::SIGTERM),
        (Side::Rust, libc::SIGTERM),
    ] {
        let c = case(
            "a removal, stopped",
            &["compat", "sync-users", "acme", "--remove-unknown", "2"],
            &[],
            vec![Reply::Late(Duration::from_secs(60), 200, "{}".into())],
            owner_and_port,
            0,
            1,
        );
        rig.prepare(side, &c);
        let mut cmd = Command::new(rig.bin);
        if side == Side::Bash {
            cmd = Command::new("bash");
            cmd.arg(shell_cli());
        }
        cmd.env_clear();
        if side == Side::Bash {
            cmd.env("K5_CLI_VIA", "rust");
        }
        cmd.env("PATH", std::env::var_os("PATH").expect("PATH"))
            .env("HOME", &rig.home)
            .current_dir(&rig.proj)
            .args(words)
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let child = cmd.spawn().expect("run a side");
        let group = i32::try_from(child.id()).expect("a pid");
        let began = Instant::now();
        while rig.stub().log().is_empty() {
            assert!(began.elapsed() < Duration::from_secs(60), "{side:?}: nothing was asked");
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(300));
        let sent = Instant::now();
        // SAFETY: a plain kill of the group the child leads, as a terminal does.
        unsafe { libc::killpg(group, signal) };
        let out = child.wait_with_output().expect("its end");
        rig.read(side, side != Side::Bash, "a removal, stopped");
        let err = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(sent.elapsed() < Duration::from_secs(10), "{side:?} {signal}: it went on for {:?}", sent.elapsed());
        assert!(!out.status.success(), "{side:?} {signal}: {:?}", out.status);
        assert_eq!(err.matches("goes on with it").count(), 1, "{side:?} {signal}: {err}");
        assert!(err.contains("app compat status acme"), "{side:?} {signal}: {err}");
    }
}
