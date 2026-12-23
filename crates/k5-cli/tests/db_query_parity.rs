//! `k5-cli db query` against the shell CLI's `cli/k2 db query`, on the
//! parity rig: the same request, stdout, stderr and exit code for what it
//! sends, the daemon's refusals and the usage errors.

#![cfg(unix)]

mod common;

use common::parity::*;
use common::stub::Reply;

const ROWS: &str = r#"{"ok":true,"text":" n\n---\n é\n(1 row)\n","notes":["customers has access rules: you see the rows they allow."],"exit":0}"#;

fn answer(status: u16, body: &str) -> Reply {
    Reply::Answer(status, body.to_string())
}

fn sent(name: &'static str, args: &'static [&'static str]) -> Case {
    case(
        name,
        args,
        &[],
        vec![answer(200, ROWS)],
        owner_and_port,
        0,
        1,
    )
}

fn usage(name: &'static str, args: &'static [&'static str]) -> Case {
    case(name, args, &[], vec![], owner_and_port, 2, 0)
}

fn refused(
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
        vec![answer(status, body)],
        owner_and_port,
        code,
        1,
    )
}

const WORDS: &str = r#"{"ok":false,"error":{"code":"sql_error","hint":"no such é","line":2,"text":"Error: no such é\nNothing was changed.","exit":1}}"#;
const WRITE: &str = r#"{"ok":false,"error":{"code":"needs_write","hint":"this would change data","text":"Error: this would change data","exit":2}}"#;

#[test]
fn a_query_answers_as_the_shell_does() {
    let rig = Rig::new("db", "query");
    let mut cases = vec![
        // covers: db query
        sent("a statement", &["query", "SELECT 'é' AS n"]),
        sent(
            "values",
            &[
                "query",
                "SELECT $1, $2, $3",
                "--param",
                "Bob's \"x\" \\ $y",
                "--param-null",
                "--param=-5",
                "--db",
                "jobs",
                "--limit",
                "007",
                "--timeout=200",
            ],
        ),
        // covers: db query --json
        sent("--json", &["query", "SELECT 1", "--json"]),
        // A value is never read as a flag, the workspace's neither.
        sent(
            "a value that looks like a workspace",
            &[
                "query",
                "SELECT $1",
                "--param",
                "--workspace=elsewhere",
                "--json",
            ],
        ),
        sent(
            "a value that is --project",
            &["query", "SELECT $1, $2", "--param", "--project", "--param", "x"],
        ),
        sent(
            "the workspace before the command",
            &["--workspace", "/tmp", "query", "SELECT $1", "--param", "--help"],
        ),
        // --csv is the census's text form.
        // covers: db query
        sent(
            "--csv --test --actor",
            &[
                "query", "--csv", "--test", "--actor", "migrator", "SELECT 1",
            ],
        ),
        sent(
            "--write --dry-run",
            &["query", "--write", "--dry-run", "UPDATE t SET a = 1"],
        ),
        sent("--analyze", &["query", "--analyze", "-- why\nSELECT 1"]),
        refused(
            "the exit the daemon says",
            &["query", "SELECT 1", "--csv"],
            200,
            r#"{"ok":true,"text":"a\n","notes":["cut"],"exit":1}"#,
            1,
        ),
        refused("an error in words", &["query", "SELECT 1"], 400, WORDS, 1),
        refused(
            "an error as json",
            &["query", "SELECT 1", "--json"],
            400,
            WORDS,
            1,
        ),
        refused(
            "it needs --write",
            &["query", "DELETE FROM t"],
            400,
            WRITE,
            2,
        ),
        refused(
            "a usage error of the daemon's",
            &["query", "SELECT 1; SELECT 2"],
            400,
            r#"{"ok":false,"error":{"code":"usage","hint":"that is 2 statements"}}"#,
            2,
        ),
        refused(
            "not allowed",
            &["query", "SELECT 1"],
            403,
            r#"{"ok":false,"error":{"code":"forbidden","hint":"not yours"}}"#,
            3,
        ),
        refused(
            "no such database",
            &["query", "SELECT 1", "--db", "x"],
            404,
            r#"{"ok":false,"error":{"code":"not_found","hint":"no database"}}"#,
            1,
        ),
        refused("no JSON", &["query", "SELECT 1"], 502, "bad gateway", 1),
        refused("an empty answer", &["query", "SELECT 1"], 500, "", 1),
        refused(
            "an error that is a word",
            &["query", "SELECT 1"],
            500,
            r#"{"error":"worker join"}"#,
            1,
        ),
        usage("nothing", &["query"]),
        usage("two words", &["query", "SELECT", "1"]),
        usage("SQL and a file", &["query", "SELECT 1", "--file", "x"]),
        usage("a dash", &["query", "-"]),
        usage("an unknown flag", &["query", "SELECT 1", "--bogus"]),
        usage("json and csv", &["query", "SELECT 1", "--json", "--csv"]),
        usage(
            "--limit in words",
            &["query", "SELECT 1", "--limit", "many"],
        ),
        usage("--param at the end", &["query", "SELECT 1", "--param"]),
        usage(
            "--db with no name",
            &["query", "SELECT 1", "--db", "--json"],
        ),
        usage("stdin twice", &["query", "--file", "-", "--param-file=-"]),
        usage("no such file", &["query", "--file", "/nothing/here.sql"]),
    ];
    let mut stdin = sent("the SQL on stdin", &["query", "--file", "-", "--write"]);
    stdin.stdin = Some("INSERT INTO t VALUES ('é');\n".as_bytes());
    cases.push(stdin);
    let mut value = sent(
        "a value on stdin",
        &["query", "SELECT $1", "--param-file", "-"],
    );
    value.stdin = Some(b"two\nlines\r\n");
    cases.push(value);
    let mut odd = usage("stdin that isn't text", &["query", "--file", "-"]);
    odd.stdin = Some(&[0xff, 0xfe]);
    cases.push(odd);
    for c in &cases {
        rig.check(c);
    }
}

/// Its help is its own page, and a value may look like a help flag.
#[test]
fn its_help_is_its_own_page() {
    let rig = Rig::new("db", "query-help");
    for args in [
        &["query", "--help"] as &'static [&'static str],
        &["query", "SELECT 1", "-h"],
        &["query", "help"],
    ] {
        rig.check(&case("help", args, &[], vec![], owner_and_port, 0, 0));
    }
    rig.check(&sent(
        "a value that is --help",
        &["query", "SELECT $1", "--param", "--help"],
    ));
}
