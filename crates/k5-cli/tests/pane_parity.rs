//! `k5-cli llm pane` and `k5-cli agent pane` against the shell CLI's
//! `cli/k2 llm pane` and `cli/k2 agent pane`, on the parity rig
//! ([`common::parity`]): the same requests, stdout, stderr and exit code.
//!
//! - The reads: every provider, one, a workspace (each source), and
//!   `--json`; the sets: saved, nothing changed, inherit.
//! - The errors: not found (exit 4), the plain sentence for a provider the
//!   pane can't run yet (exit 3), a person-only refusal from an agent's
//!   passport (exit 3), a flat error with a message, an answer that isn't
//!   JSON, isn't an object or isn't the form's shape (exit 1).
//! - The words: the usage line (exit 2, nothing sent) for a flag, a word
//!   too many, a bad value, and `agent pane` with no workspace.
//! - The passport over TCP, the require-passport and stale lines in a
//!   session, the gates; sent once (a POST), migrating, an older daemon's
//!   405.
//! - What the binary hands to the shell: the word `help`, a `--`, a port
//!   that is no port; and the help pages.

#![cfg(unix)]

mod common;

use common::parity::*;
use common::stub::Reply;

const LIST: &str = r#"{"providers":[{"provider":"grok","pane":false,"supported":false,"note":null},{"provider":"agy","pane":false,"supported":false,"note":null},{"provider":"claude","pane":true,"supported":true,"note":null},{"provider":"codex","pane":false,"supported":true,"note":"older than the pane needs é"}],"presets":{"p1":"grok","p2":null}}"#;
const ONE: &str = r#"{"provider":"grok","pane":false,"supported":false,"note":null}"#;
const UNSUPPORTED: &str = r#"{"error":{"code":"pane_unsupported","hint":"The K2 agent pane isn't available for grok yet."}}"#;
const NOT_FOUND: &str = r#"{"error":{"code":"not_found","hint":"providers: grok, agy, claude, codex (k2 llm pane)"}}"#;
const NEEDS_PERSON: &str = r#"{"error":{"code":"pane_needs_person","hint":"a person's choice"}}"#;
const WS: &str = r#"{"workspace":"alice-agent","override":null,"effective":false,"source":"provider","provider":"grok","provider_supported":true}"#;

fn with(env: Vec<(&'static str, String)>, c: Case) -> Case {
    Case { env, ..c }
}

fn shell(c: Case) -> Case {
    Case {
        compare: Compare::Shell,
        ..c
    }
}

#[test]
fn llm_pane_answers_as_the_shell_does() {
    let rig = Rig::new("llm", "pane");
    let h = with_passport;
    let v = vec![
        case("every provider", &["pane"], &[], vec![ok(LIST)], owner_and_port, 0, 1),
        case("--json: the body as it came", &["pane", "--json"], &[], vec![ok(LIST)], owner_and_port, 0, 1),
        case("one provider", &["pane", "grok"], &[], vec![ok(ONE)], owner_and_port, 0, 1),
        case("one provider, escaped", &["pane", "a b/é&c"], &[], vec![ok(ONE)], owner_and_port, 0, 1),
        case(
            "an unknown provider: the daemon's list, exit 4",
            &["pane", "cursor"],
            &[],
            vec![Reply::Answer(404, NOT_FOUND.into())],
            owner_and_port,
            4,
            1,
        ),
        case(
            "on for a provider the pane can't run yet: exit 3",
            &["pane", "grok", "on"],
            &[],
            vec![Reply::Answer(409, UNSUPPORTED.into())],
            owner_and_port,
            3,
            1,
        ),
        case(
            "off: nothing changed",
            &["pane", "grok", "off"],
            &[],
            vec![ok(r#"{"provider":"grok","pane":false,"supported":false,"note":null,"changed":false}"#)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "on: saved",
            &["pane", "claude", "on"],
            &[],
            vec![ok(r#"{"provider":"claude","pane":true,"supported":true,"note":null,"changed":true}"#)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "a set with --json",
            &["pane", "--json", "claude", "off"],
            &[],
            vec![ok(r#"{"provider":"claude","pane":false,"supported":true,"note":null,"changed":true}"#)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "a flat error with a message",
            &["pane"],
            &[],
            vec![Reply::Answer(403, r#"{"error":"role_required","required":"member","message":"needs a member login"}"#.into())],
            owner_and_port,
            3,
            1,
        ),
        case("an error that is no refusal", &["pane"], &[], vec![ok(r#"{"error":"boom"}"#)], owner_and_port, 1, 1),
        case("an error of an odd shape", &["pane"], &[], vec![ok(r#"{"error":{"code":7,"hint":["x"]}}"#)], owner_and_port, 1, 1),
        case("not JSON", &["pane"], &[], vec![ok("<html>x</html>\n")], owner_and_port, 1, 1),
        case("not an object", &["pane"], &[], vec![ok("[1]")], owner_and_port, 1, 1),
        case("no list", &["pane"], &[], vec![ok(r#"{"providers":{}}"#)], owner_and_port, 1, 1),
        case(
            "rows of odd shapes are left out",
            &["pane"],
            &[],
            vec![ok(r#"{"providers":[3,{"provider":1},{"provider":"x\ud800","pane":1,"supported":true,"note":""}]}"#)],
            owner_and_port,
            0,
            1,
        ),
        case("one provider of no shape", &["pane", "grok"], &[], vec![ok(r#"{"provider":5}"#)], owner_and_port, 1, 1),
        case("an empty 200", &["pane", "grok", "off"], &[], vec![ok("")], owner_and_port, 1, 1),
        case(
            "migrating, then the answer",
            &["pane", "grok", "off"],
            &[],
            vec![Reply::Answer(503, r#"{"state":"migrating"}"#.into()), ok(ONE)],
            owner_and_port,
            0,
            2,
        ),
        case(
            "an older daemon's 405: the same call as a GET",
            &["pane", "grok", "off"],
            &[],
            vec![Reply::Answer(405, "method not allowed for this route".into()), ok(ONE)],
            owner_and_port,
            0,
            2,
        ),
        // The words: the usage line, nothing sent.
        case("a value it doesn't take", &["pane", "grok", "maybe"], &[], vec![], owner_and_port, 2, 0),
        case("inherit is the workspace's", &["pane", "grok", "inherit"], &[], vec![], owner_and_port, 2, 0),
        case("a word too many", &["pane", "grok", "on", "x"], &[], vec![], owner_and_port, 2, 0),
        case("a flag it doesn't take", &["pane", "--yes"], &[], vec![], owner_and_port, 2, 0),
        case("an empty word", &["pane", ""], &[], vec![], owner_and_port, 2, 0),
        case("an empty second word", &["pane", "grok", ""], &[], vec![], owner_and_port, 2, 0),
        case("an empty third word", &["pane", "grok", "on", ""], &[], vec![], owner_and_port, 2, 0),
        case(
            "a shell tab on the provider switch: exit 3",
            &["pane", "grok", "off"],
            &[],
            vec![Reply::Answer(403, r#"{"error":{"code":"pane_needs_owner_or_admin","hint":"server-wide"}}"#.into())],
            owner_and_port,
            3,
            1,
        ),
        // A passport, a session, the gates.
        with(
            h(&[]),
            case("a passport over TCP", &["pane", "grok", "on"], &[], vec![ok(NEEDS_PERSON)], port_only, 3, 1),
        ),
        case(
            "HOOK_SOCK set and no passport: the require-passport lines",
            &["pane", "grok", "on"],
            &[("K2_HOOK_SOCK", "{sock}")],
            vec![],
            owner_and_port,
            3,
            0,
        ),
        with(
            h(&[("K2_HOOK_SOCK", "{nosock}")]),
            case(
                "HOOK_SOCK gone and the passport refused: the stale lines",
                &["pane"],
                &[],
                vec![Reply::Answer(403, REFUSED.into())],
                port_only,
                3,
                1,
            ),
        ),
        with(
            h(&[("K2_HOOK_SOCK", "{sock}")]),
            case("a passport with a live socket: still TCP", &["pane"], &[], vec![ok(LIST)], port_only, 0, 1),
        ),
        case("no port", &["pane"], &[], vec![], owner_only, 1, 0),
        case("no token", &["pane", "grok"], &[], vec![], port_only, 1, 0),
    ];
    for c in v {
        rig.check(&c);
    }
}

#[test]
fn agent_pane_answers_as_the_shell_does() {
    let rig = Rig::new("agent", "pane");
    let h = with_passport;
    let v = vec![
        case("inherit: the provider's", &["pane", "alice-agent"], &[], vec![ok(WS)], owner_and_port, 0, 1),
        case("--json", &["pane", "alice-agent", "--json"], &[], vec![ok(WS)], owner_and_port, 0, 1),
        case(
            "this workspace",
            &["pane", "alice-agent"],
            &[],
            vec![ok(r#"{"workspace":"alice-agent","override":true,"effective":true,"source":"workspace","provider":"grok","provider_supported":true}"#)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "not supported, and the workspace's word",
            &["pane", "alice-agent"],
            &[],
            vec![ok(r#"{"workspace":"alice-agent","override":false,"effective":false,"source":"unsupported","provider":"grok","provider_supported":false}"#)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "none of the four",
            &["pane", "bob"],
            &[],
            vec![ok(r#"{"workspace":"bob","override":null,"effective":false,"source":"unsupported","provider":null,"provider_supported":false}"#)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "inherit: saved, the name escaped",
            &["pane", "alice agent/é", "inherit"],
            &[],
            vec![ok(r#"{"workspace":"alice-agent","override":null,"effective":false,"source":"unsupported","provider":"grok","provider_supported":false,"changed":true}"#)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "off: nothing changed",
            &["pane", "alice-agent", "off"],
            &[],
            vec![ok(r#"{"workspace":"alice-agent","override":false,"effective":false,"source":"workspace","provider":"grok","provider_supported":true,"changed":false}"#)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "on while unsupported: exit 3",
            &["pane", "alice-agent", "on"],
            &[],
            vec![Reply::Answer(409, UNSUPPORTED.into())],
            owner_and_port,
            3,
            1,
        ),
        case(
            "an unknown workspace: exit 4",
            &["pane", "nope"],
            &[],
            vec![Reply::Answer(404, r#"{"error":{"code":"not_found","hint":"workspace not found: nope (k2 agent list)"}}"#.into())],
            owner_and_port,
            4,
            1,
        ),
        case(
            "an ambiguous workspace: exit 4",
            &["pane", "a"],
            &[],
            vec![Reply::Answer(400, r#"{"error":{"code":"ambiguous_workspace","hint":"'a' matches more than one"}}"#.into())],
            owner_and_port,
            4,
            1,
        ),
        case("no workspace in the answer", &["pane", "alice-agent"], &[], vec![ok(r#"{"effective":true}"#)], owner_and_port, 1, 1),
        case("not JSON", &["pane", "alice-agent"], &[], vec![ok("nope")], owner_and_port, 1, 1),
        // The words.
        case("no workspace", &["pane"], &[], vec![], owner_and_port, 2, 0),
        case("only --json", &["pane", "--json"], &[], vec![], owner_and_port, 2, 0),
        case("a value it doesn't take", &["pane", "alice-agent", "maybe"], &[], vec![], owner_and_port, 2, 0),
        case("a word too many", &["pane", "alice-agent", "on", "x"], &[], vec![], owner_and_port, 2, 0),
        case("an empty second word", &["pane", "alice-agent", ""], &[], vec![], owner_and_port, 2, 0),
        case(
            "a workspace whose terminals the caller may not open: exit 3",
            &["pane", "bob"],
            &[],
            vec![Reply::Answer(403, r#"{"ok":false,"error":{"code":"not_connected","hint":"'bob' is not a local connection"}}"#.into())],
            owner_and_port,
            3,
            1,
        ),
        // An agent's terminal: the passport, refused by the daemon.
        with(
            h(&[]),
            case("a passport over TCP", &["pane", "alice-agent", "on"], &[], vec![Reply::Answer(403, NEEDS_PERSON.into())], port_only, 3, 1),
        ),
        case(
            "HOOK_SOCK set and no passport: the require-passport lines",
            &["pane", "alice-agent", "on"],
            &[("K2_HOOK_SOCK", "{sock}")],
            vec![],
            owner_and_port,
            3,
            0,
        ),
        case("no port", &["pane", "alice-agent"], &[], vec![], owner_only, 1, 0),
    ];
    for c in v {
        rig.check(&c);
    }
}

/// What the binary hands to the shell, before it prints or sends anything,
/// and the help pages it prints itself: nothing is sent.
#[test]
fn the_pane_verbs_hand_these_to_the_shell() {
    for verb in ["llm", "agent"] {
        let rig = Rig::new(verb, "paneshell");
        let v = vec![
            shell(case("the word help", &["pane", "help"], &[], vec![], owner_and_port, 0, 0)),
            shell(case("help after a word", &["pane", "x", "help"], &[], vec![], owner_and_port, 2, 0)),
            shell(case("a --", &["pane", "--", "x"], &[], vec![], owner_and_port, 2, 0)),
            shell(case("a port that is no port", &["pane", "x"], &[("K2_PORT", "41o0")], vec![], owner_only, 2, 0)),
            case("-h", &["pane", "-h"], &[], vec![], owner_and_port, 0, 0),
            case("--help", &["pane", "--help"], &[], vec![], owner_and_port, 0, 0),
            shell(case("--help after a word", &["pane", "x", "--help"], &[], vec![], owner_and_port, 0, 0)),
        ];
        for c in v {
            rig.check(&c);
        }
    }
}
