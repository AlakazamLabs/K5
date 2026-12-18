//! A family's help in a session with `HOOK_SOCK` set: `cli/k2` and the
//! binary, run as people run them against one logging stub daemon
//! ([`common::parity`]), must send the same requests and print the same
//! bytes with the same exit. The shell runs its session checks first
//! (`_cli_check_session_passport`, `_cli_apply_auth_for_verb`); the
//! binary runs the same checks ([`k5_cli::pages::session_checks`]) and
//! prints the page, or the check's lines, itself.
//!
//! Help forms skip the `/cli/whoami` stale-passport network probe (a help
//! page never needs to know whether the passport is still valid), while
//! keeping local checks (missing passport, shared Codex server) and keeping
//! the `/cli/whoami` stale-passport probe on non-help commands.

#![cfg(unix)]

mod common;

use common::parity::{
    case, dead_port, nothing, owner_and_port, with_passport, Case, Compare, Rig, REFUSED,
};
use common::stub::Reply;
use std::time::Instant;

fn with(env: Vec<(&'static str, String)>, c: Case) -> Case {
    Case { env, ..c }
}

#[test]
fn a_family_s_help_with_hook_sock() {
    let rig = Rig::new("mail", "help");
    let sock = |s: &'static str| with_passport(&[("K2_HOOK_SOCK", s)]);
    let base = |name, replies, code, requests| {
        case(
            name,
            &["send", "--help"],
            &[],
            replies,
            nothing,
            code,
            requests,
        )
    };
    let cases = vec![
        with(
            sock("{sock}"),
            base(
                "a passport and its live socket: the page, nothing sent",
                vec![],
                0,
                0,
            ),
        ),
        with(
            sock("{deadsock}"),
            base(
                "a socket file nothing listens on is still a socket: the page",
                vec![],
                0,
                0,
            ),
        ),
        with(
            sock("{nosock}"),
            base(
                "the socket gone: no /cli/whoami probe, the page",
                vec![],
                0,
                0,
            ),
        ),
        with(
            vec![
                ("K2_PORT", dead_port()),
                ("K2_HOOK_TOKEN", common::parity::PASSPORT.to_string()),
                ("K2_HOOK_SOCK", "{nosock}".to_string()),
            ],
            base(
                "the socket gone and nothing on the port: no probe, the page",
                vec![],
                0,
                0,
            ),
        ),
        with(
            vec![
                ("K2_HOST", "10.255.255.1".to_string()),
                ("K2_PORT", "19999".to_string()),
                ("K2_PLAIN_HTTP_OK", "1".to_string()),
                ("K2_HOOK_TOKEN", common::parity::PASSPORT.to_string()),
                ("K2_HOOK_SOCK", "{nosock}".to_string()),
            ],
            base(
                "the socket gone and unroutable K2_HOST: no probe, the page",
                vec![],
                0,
                0,
            ),
        ),
        with(
            vec![("K2_HOOK_SOCK", "{nosock}".to_string())],
            Case {
                setup: owner_and_port,
                ..base("no passport: an id tool is refused, exit 3", vec![], 3, 0)
            },
        ),
        with(
            sock("{sock}")
                .into_iter()
                .chain([("CODEX_THREAD_ID", "t1".to_string())])
                .collect(),
            Case {
                compare: Compare::Shell,
                ..base(
                    "a CODEX_ setting: the shell looks for a shared Codex server",
                    vec![],
                    0,
                    0,
                )
            },
        ),
        with(
            vec![
                ("K2_PORT", "04100".to_string()),
                ("K2_HOOK_TOKEN", common::parity::PASSPORT.to_string()),
                ("K2_HOOK_SOCK", "{nosock}".to_string()),
            ],
            Case {
                compare: Compare::Shell,
                ..base(
                    "a port with a leading zero: refused before the probe",
                    vec![],
                    2,
                    0,
                )
            },
        ),
    ];
    for c in &cases {
        let t0 = Instant::now();
        rig.check(c);
        if c.name.contains("unroutable") {
            assert!(
                t0.elapsed() < std::time::Duration::from_secs(2),
                "{}: took {:?}, expected fast no-network return",
                c.name,
                t0.elapsed()
            );
        }
    }
}

#[test]
fn help_forms_skip_whoami_while_non_help_keeps_stale_check() {
    let sock = with_passport(&[("K2_HOOK_SOCK", "{nosock}")]);
    // Pure help forms across msg, heartbeat, chat, hostchat, respond, and
    // daemon install: 0 requests (the stub has no queued replies, so any
    // unexpected request fails loudly).
    for (verb, args, compare) in [
        ("msg", &["--help"][..], Compare::Exact),
        ("msg", &["-h"], Compare::Exact),
        ("heartbeat", &["help"], Compare::Exact),
        ("chat", &["help"], Compare::Exact),
        ("hostchat", &["media", "--help"], Compare::Exact),
        ("respond", &["--final", "-h"], Compare::Shell),
        ("daemon", &["install", "--bin-dir", "-h"], Compare::Shell),
    ] {
        let rig = Rig::new(verb, "no-whoami");
        let c = with(
            sock.clone(),
            Case {
                compare,
                ..case(
                    "help form skips whoami probe",
                    args,
                    &[],
                    vec![],
                    nothing,
                    0,
                    0,
                )
            },
        );
        rig.check(&c);
    }
    // Non-help forms (including -- --help, bare chat, live `thread help`, and
    // `respond <word> -h`) MUST still send the /cli/whoami stale-passport check
    // and exit 3.
    for (verb, args, compare) in [
        ("msg", &["--", "--help"][..], Compare::Exact),
        ("msg", &["acme", "--", "--help"], Compare::Exact),
        ("chat", &[], Compare::Exact),
        ("thread", &["help"], Compare::Exact),
        ("respond", &["hello", "-h"], Compare::Shell),
        ("respond", &["--final", "run", "-h"], Compare::Shell),
    ] {
        let rig = Rig::new(verb, "keeps-stale");
        let c = with(
            sock.clone(),
            Case {
                compare,
                ..case(
                    "non-help still runs stale-passport probe",
                    args,
                    &[],
                    vec![Reply::Answer(401, REFUSED.to_string())],
                    nothing,
                    3,
                    1,
                )
            },
        );
        rig.check(&c);
    }
}

#[test]
fn the_tool_is_the_first_two_words() {
    let rig = Rig::new("agent", "help");
    let no_passport = vec![("K2_HOOK_SOCK", "{nosock}".to_string())];
    for (name, args, code) in [
        ("agent --help is no tool: the page", &["--help"][..], 0),
        (
            "agent harness --help is an id tool: refused without a passport",
            &["harness", "--help"],
            3,
        ),
        ("agent hire --help is open", &["hire", "--help"], 0),
    ] {
        let c = with(
            no_passport.clone(),
            Case {
                setup: owner_and_port,
                ..case(name, args, &[], vec![], nothing, code, 0)
            },
        );
        rig.check(&c);
    }
}
