//! `k5-cli compute secrets` (`keys`) against the shell CLI's `cli/k2`, on
//! the parity rig ([`common::parity`]): the same requests, stdout, stderr
//! and exit code. The k5 binary hands these verbs to the shell
//! ([`Compare::Shell`]): each case proves it does, with the shell's own
//! answer.

#![cfg(unix)]

mod common;

use common::parity::*;
use common::stub::Reply;

const VERB: &str = "compute";

fn shell(c: Case) -> Case {
    Case {
        compare: Compare::Shell,
        ..c
    }
}

fn one(name: &'static str, args: &'static [&'static str], body: &'static str) -> Case {
    shell(case(name, args, &[], vec![ok(body)], owner_and_port, 0, 1))
}

fn words(name: &'static str, args: &'static [&'static str], code: i32) -> Case {
    shell(case(name, args, &[], vec![], owner_and_port, code, 0))
}

const LIST: &str = r#"{"ok":true,"workspace":"web","shares":[{"secret":"API_ID","scope":"ws:web","env":"API_ID","on":"node","node":"rig1","nodeState":"active","owner":"host.example","by":"owner","at":"2027-01-01T10:00:00Z","expiresAt":null,"grantId":"g1"},{"secret":"API_ID","scope":"ws:web","env":"API_ID","on":"all","node":"*","nodeState":null,"owner":null,"by":"connect:ada","at":"2027-01-01T10:00:00Z","expiresAt":"2027-02-01T00:00:00Z","grantId":"g2"}]}"#;
const NONE: &str = r#"{"ok":true,"workspace":"web","shares":[]}"#;
const ASKED: &str = r#"{"id":"pr_0123456789ab","status":"pending","action":"vault.grant-compute","text":"Let web's compute jobs get 2 secrets on 1 machine, 2 shares (list 0a1b2c3d), each named below.","approvers":"owner","workspace":"web"}"#;
const OPEN: &str = r#"{"id":"pr_0123456789ab","status":"already_pending"}"#;
const THERE: &str = r#"{"ok":true,"workspace":"web","made":0,"there":["API_ID on rig1"]}"#;
const REMOVED: &str = r#"{"ok":true,"workspace":"web","removed":[{"secret":"API_ID","node":"rig1"}],"running":[{"job":"j1","short":"j1","node":"rig1","env":"API_ID","state":"running"}]}"#;

const PLAN: &str = r#"{"ok":true,"workspace":"web","size":"1 secret on 1 machine, 1 share","code":"0a1b2c3d","list":["API_ID (vault ws:web): rig1"],"owners":null,"there":[],"confirm":"compute-secrets-add","confirmBy":"login","plan":"csp_1"}"#;
const START: &str = r#"{"methods":["connect-password"],"expiresIn":60,"confirmText":"x","server":"web.example","login":"ada"}"#;
const SEVERAL: &str = r#"{"methods":["owner-login-password"],"expiresIn":60,"confirmText":"x","server":"web.example","login":null,"ownerLogins":2}"#;
const TOKEN: &str = r#"{"token":"k2vc_1","expiresIn":60}"#;
const MADE: &str = r#"{"ok":true,"workspace":"web","made":1,"list":["API_ID (vault ws:web): rig1"]}"#;

/// The route isn't on this server yet.
fn old(name: &'static str, args: &'static [&'static str], body: &'static str) -> Case {
    shell(case(name, args, &[], vec![Reply::Answer(404, body.to_string())], owner_and_port, 3, 1))
}

#[test]
fn compute_secrets() {
    let rig = Rig::new(VERB, "secrets");
    let v = vec![
        // covers: compute secrets
        one("bare", &["secrets"], LIST),
        one("list, none", &["secrets", "list", "--node", "rig1"], NONE),
        one("the alias", &["keys"], NONE),
        // covers: compute secrets --json
        one("list --json", &["secrets", "list", "--json"], LIST),
        words("list, a stray word", &["secrets", "list", "rig1"], 2),
        // covers: compute secrets add
        one("asked on a card", &["secrets", "add", "API_ID,API_PW@rig1", "--why", "the release job"], ASKED),
        one("asked already", &["secrets", "add", "API_ID@rig1", "--why", "x"], OPEN),
        one("there already", &["secrets", "add", "API_ID@rig1", "KEY=VAR@rig2"], THERE),
        // covers: compute secrets add --json
        one("asked, --json", &["secrets", "add", "API_ID@rig1", "--why", "x", "--json"], ASKED),
        // An owner's login: its own server asks, in the same session.
        Case {
            stdin: Some(b"the-password\n".as_slice()),
            ..shell(case("a login confirms where the list was made", &["secrets", "add", "API_ID@rig1"], &[], vec![ok(PLAN), ok(START), ok(TOKEN), ok(MADE)], owner_and_port, 0, 4))
        },
        Case {
            stdin: Some(b"ada\nthe-password\n".as_slice()),
            ..shell(case("several owner logins there", &["secrets", "add", "API_ID@rig1"], &[], vec![ok(PLAN), ok(SEVERAL), ok(TOKEN), ok(MADE)], owner_and_port, 0, 4))
        },
        old("an older server", &["secrets", "add", "API_ID@rig1"], r#"{"error":"route not found"}"#),
        old("an older server, a login", &["secrets"], r#"{"error":"route_unclassified","message":"x"}"#),
        words("add takes no --node", &["secrets", "add", "API_ID@rig1", "--node", "rig1"], 2),
        words("list takes no --why", &["secrets", "--why", "x"], 2),
        words("add, nothing named", &["secrets", "add"], 2),
        words("add, unknown flag", &["secrets", "add", "A@rig1", "--nope"], 2),
        // covers: compute secrets remove
        one("remove", &["secrets", "remove", "API_ID@rig1"], REMOVED),
        // covers: compute secrets remove --json
        one("remove --json", &["secrets", "remove", "API_ID@rig1", "--json"], REMOVED),
        words("remove, nothing named", &["secrets", "rm"], 2),
        // covers: compute secrets change
        words("change, no name", &["secrets", "change"], 2),
        words("unknown verb", &["secrets", "nope"], 2),
    ];
    for c in v {
        rig.check(&c);
    }
}
