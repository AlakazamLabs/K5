//! The `k5-agent run` command line: the daemon writes it with `to_argv`,
//! the pane reads it with `from_argv`, and nothing else rides on it.

use k5_agent_link::{LaunchArgs, LaunchArgsError};

fn args(harness: &str, session: &str, headless: bool) -> LaunchArgs {
    LaunchArgs {
        harness: harness.into(),
        session: session.into(),
        headless,
    }
}

#[test]
fn to_argv_has_the_one_fixed_form() {
    assert_eq!(
        args("grok", "sess-a1", false).to_argv(),
        ["run", "--harness", "grok", "--session", "sess-a1"]
    );
    assert_eq!(
        args("agy", "sess-b2", true).to_argv(),
        [
            "run",
            "--harness",
            "agy",
            "--session",
            "sess-b2",
            "--headless"
        ]
    );
}

#[test]
fn round_trips_through_argv() {
    for a in [args("grok", "sess-a1", false), args("agy", "sess-b2", true)] {
        let argv = a.to_argv();
        let back = LaunchArgs::from_argv(&argv).expect("to_argv output parses");
        assert_eq!(back, a, "{argv:?}");
    }
}

#[test]
fn flags_may_come_in_any_order() {
    let parsed = LaunchArgs::from_argv(&[
        "run",
        "--headless",
        "--session",
        "sess-c3",
        "--harness",
        "claude",
    ])
    .expect("parses");
    assert_eq!(parsed, args("claude", "sess-c3", true));
}

fn refused(argv: &[&str], want: LaunchArgsError) {
    let got = LaunchArgs::from_argv(argv);
    assert_eq!(got, Err(want), "{argv:?}");
}

#[test]
fn an_unknown_flag_is_refused() {
    let base = ["run", "--harness", "grok", "--session", "sess-a1"];
    for extra in [
        "--prompt",
        "--token",
        "--model",
        "-p",
        "hello",
        "--harness=grok",
    ] {
        let mut argv = base.to_vec();
        argv.push(extra);
        refused(&argv, LaunchArgsError::UnknownArgument(extra.to_owned()));
    }
    // Vendor arguments after `--` are refused too: the daemon hands them
    // over in the LaunchSpec, never on argv.
    let mut argv = base.to_vec();
    argv.extend(["--", "grok", "agent", "stdio"]);
    refused(&argv, LaunchArgsError::UnknownArgument("--".to_owned()));
}

#[test]
fn malformed_command_lines_are_refused() {
    refused(&[], LaunchArgsError::NotRun);
    refused(
        &["start", "--harness", "grok", "--session", "s"],
        LaunchArgsError::NotRun,
    );
    refused(
        &["run", "--session", "s"],
        LaunchArgsError::Missing("--harness"),
    );
    refused(
        &["run", "--harness", "grok"],
        LaunchArgsError::Missing("--session"),
    );
    refused(
        &["run", "--harness", "grok", "--session"],
        LaunchArgsError::MissingValue("--session"),
    );
    refused(
        &["run", "--harness", "--session", "s"],
        LaunchArgsError::MissingValue("--harness"),
    );
    refused(
        &["run", "--harness", "", "--session", "s"],
        LaunchArgsError::MissingValue("--harness"),
    );
    refused(
        &["run", "--harness", "a", "--harness", "b", "--session", "s"],
        LaunchArgsError::Repeated("--harness"),
    );
    refused(
        &[
            "run",
            "--harness",
            "a",
            "--session",
            "s",
            "--headless",
            "--headless",
        ],
        LaunchArgsError::Repeated("--headless"),
    );
}

/// S5b: a vendor session id is one plain token, a letter or digit first, at
/// most 256 characters, and a UUID for the harnesses whose ids are UUIDs. A
/// flag, shell or launcher metacharacters, an over-long id and a non-UUID
/// for grok are each refused.
#[test]
fn a_vendor_session_id_is_one_plain_token_and_a_uuid_where_the_vendor_uses_them() {
    use k5_agent_link::vendor_session_id_ok as ok;
    let uuid = "0b9f3c2e-6a4d-4e1f-9c8b-7a6d5e4f3a2b";
    for h in ["grok", "claude", "codex", "agy", "stub"] {
        assert!(ok(h, uuid), "{h}: a UUID");
        assert!(ok(h, &uuid.to_uppercase()), "{h}: upper-case hex");
    }
    for id in ["ses_01J9.x:y-z", "a", &"a".repeat(256)] {
        assert!(ok("stub", id), "{id}: plain for a vendor whose ids aren't UUIDs");
        for h in ["grok", "claude", "codex", "agy"] {
            assert!(!ok(h, id), "{h}: {id} is not a UUID");
        }
    }
    let mut bad: Vec<String> = ["", "-", "-rf", "--resume", "_x", ".x", ":x", " x", "x y", "x\n"].iter().map(|s| s.to_string()).collect();
    for c in ["&", "|", "<", ">", "^", "%", "\"", "'", "`", "$", ";", "(", ")", "*", "?", "\\", "/", "!", "=", ","] {
        bad.push(format!("x{c}y"));
        bad.push(format!("{uuid}{c}"));
    }
    bad.push("a".repeat(257));
    bad.push(format!("-{}", &uuid[1..]));
    bad.push(format!("{{{uuid}}}"));
    for id in &bad {
        for h in ["grok", "claude", "codex", "agy", "stub"] {
            assert!(!ok(h, id), "{h}: {id:?} refused");
        }
    }
    // Plain tokens, but not a hyphenated UUID: only a vendor whose ids
    // aren't UUIDs takes them.
    for id in [uuid.replace('-', ""), format!("urn:uuid:{uuid}"), "0b9f3c2e-6a4d-4e1f-9c8b-7a6d5e4f3a2g".into(), format!("{uuid}0")] {
        for h in ["grok", "claude", "codex", "agy"] {
            assert!(!ok(h, &id), "{h}: {id:?} is not a UUID");
        }
        assert!(ok("stub", &id), "stub: {id:?} is a plain token");
    }
}
