//! The `k5-agent run` command line: the daemon writes it with `to_argv`,
//! the pane reads it with `from_argv`, and nothing else rides on it.

use k5_agent_proto::{LaunchArgs, LaunchArgsError};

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
