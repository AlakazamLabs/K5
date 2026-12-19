//! `k5-cli db role …`, `db history`, `db run --role` and the doctor's role
//! findings against the shell CLI's `cli/k2 db`, on the parity rig: the same
//! request, stdout, stderr and exit code for each step, its usage errors and
//! the daemon's refusals with their own exit.

#![cfg(unix)]

mod common;

use common::parity::*;
use common::stub::Reply;

const DONE: &str = r#"{"ok":true,"db":"jobs","step":"st_1","operation":"role.add","role":"loader","dryRun":false,"changes":["+ role jobs__loader: can log in"],"changeCount":1,"lines":["loader in jobs: a login for this database only.","Its real name is jobs__loader. é","What changed in the database's catalog:","  + role jobs__loader: can log in"]}"#;

const CONNECTION: &str = r#"{"ok":true,"db":"jobs","role":"loader","dsn":"postgres://jobs__loader:pw@127.0.0.1:5432/jobs","host":"127.0.0.1","port":5432,"user":"jobs__loader","password":"pw"}"#;

fn answer(status: u16, body: &str) -> Reply {
    Reply::Answer(status, body.to_string())
}

fn sent(name: &'static str, args: &'static [&'static str]) -> Case {
    case(
        name,
        args,
        &[],
        vec![answer(200, DONE)],
        owner_and_port,
        0,
        1,
    )
}

fn usage(name: &'static str, args: &'static [&'static str]) -> Case {
    case(name, args, &[], vec![], owner_and_port, 2, 0)
}

fn refused(name: &'static str, status: u16, body: &str, code: i32) -> Case {
    case(
        name,
        &["role", "add", "x"],
        &[],
        vec![answer(status, body)],
        owner_and_port,
        code,
        1,
    )
}

#[test]
fn each_role_step_answers_as_the_shell_does() {
    let rig = Rig::new("db", "role");
    let cases = vec![
        // covers: db role add
        sent("add", &["role", "add", "marker"]),
        sent(
            "add, everything",
            &[
                "role",
                "add",
                "loader",
                "--login",
                "--bypass-rls",
                "--vault",
                "L_URL",
                "--connections",
                "007",
                "--exact-name",
                "app_loader",
                "--db",
                "jobs",
                "--dry-run",
            ],
        ),
        sent(
            "add --owner --test",
            &["role", "add", "--owner", "owner", "--test"],
        ),
        // covers: db role add --json
        sent(
            "add --json",
            &["role", "add", "marker", "--json", "--db=jobs"],
        ),
        // covers: db role set
        sent(
            "set",
            &[
                "role",
                "set",
                "x",
                "--login",
                "--bypass-rls",
                "off",
                "--set-principal",
                "on",
            ],
        ),
        sent("set --no-login", &["role", "set", "x", "--no-login"]),
        sent(
            "set, limits",
            &[
                "role",
                "set",
                "app:my-shop",
                "--timeout",
                "statement=30s",
                "--timeout",
                "lock=off",
                "--timeout",
                "statement=1min",
            ],
        ),
        sent(
            "add, tables",
            &["role", "add", "reporting", "--login", "--read", "all"],
        ),
        sent(
            "set, tables",
            &[
                "role",
                "set",
                "x",
                "--write",
                "orders,order_lines",
                "--write",
                "app.items",
                "--no-access",
                "invoices",
            ],
        ),
        case(
            "dsn --ref --role",
            &["dsn", "--ref", "--role", "loader", "--db", "jobs"],
            &[],
            vec![answer(
                200,
                r#"{"ok":true,"ref":"k2v://ws/a/LOADER_DATABASE_URL","name":"LOADER_DATABASE_URL"}"#,
            )],
            owner_and_port,
            0,
            1,
        ),
        // covers: db role password
        sent("password", &["role", "password", "loader"]),
        // covers: db role join
        sent("join", &["role", "join", "agent", "marker"]),
        sent(
            "join, options",
            &[
                "role",
                "join",
                "app:shop",
                "marker",
                "--no-inherit",
                "--no-set",
            ],
        ),
        // covers: db role leave
        sent(
            "leave",
            &["role", "leave", "app:shop", "pg_monitor"],
        ),
        // covers: db role drop
        sent(
            "drop",
            &["role", "drop", "loader", "--yes", "--drop-policies"],
        ),
        // covers: db role set --json
        sent("set --json", &["role", "set", "x", "--login", "--json"]),
        // covers: db role password --json
        sent("password --json", &["role", "password", "x", "--json"]),
        // covers: db role join --json
        sent(
            "join --json",
            &["role", "join", "agent", "x", "--json"],
        ),
        // covers: db role leave --json
        sent(
            "leave --json",
            &["role", "leave", "agent", "x", "--json"],
        ),
        // covers: db role drop --json
        sent("drop --json", &["role", "drop", "x", "--yes", "--json"]),
        // covers: db role list
        sent("list", &["role", "list"]),
        sent("list --check", &["role", "list", "--check", "--db", "jobs"]),
        // covers: db role list --json
        sent(
            "list --platform --json",
            &["role", "list", "--platform", "--test", "--json"],
        ),
        // covers: db history
        sent("history", &["history", "--db", "jobs"]),
        // covers: db history --json
        sent("history --test --json", &["history", "--test", "--json"]),
        case(
            "no lines",
            &["role", "list"],
            &[],
            vec![answer(200, r#"{"ok":true}"#)],
            owner_and_port,
            0,
            1,
        ),
        // Usage: nothing sent.
        case(
            "no step: the page",
            &["role"],
            &[],
            vec![],
            owner_and_port,
            0,
            0,
        ),
        case(
            "a step's --help: the same page",
            &["role", "set", "x", "--help"],
            &[],
            vec![],
            owner_and_port,
            0,
            0,
        ),
        usage("an unknown step", &["role", "make", "x"]),
        usage("no name", &["role", "add"]),
        usage("two names", &["role", "add", "x", "y"]),
        usage(
            "a flag of another step",
            &["role", "password", "x", "--login"],
        ),
        usage(
            "--bypass-rls with no word",
            &["role", "set", "x", "--bypass-rls"],
        ),
        usage(
            "--bypass-rls with another word",
            &["role", "set", "x", "--bypass-rls", "maybe"],
        ),
        usage(
            "--connections, no number",
            &["role", "add", "x", "--connections", "lots"],
        ),
        usage(
            "--timeout, no which",
            &["role", "set", "x", "--timeout", "30s"],
        ),
        usage("--timeout at the end", &["role", "set", "x", "--timeout"]),
        usage("join no group", &["role", "join", "x"]),
        usage("a third word", &["role", "join", "x", "y", "z"]),
        usage("a role's login needs --ref", &["dsn", "--role", "x"]),
        usage("no name beside it", &["dsn", "--ref", "--role", "x", "--as", "Y"]),
        usage("leave no group", &["role", "leave", "x"]),
        usage("list takes no name", &["role", "list", "x"]),
        usage("list --dry-run", &["role", "list", "--dry-run"]),
        usage("--db with nothing", &["role", "add", "x", "--db"]),
        usage("history, a word", &["history", "x"]),
        // The daemon's refusals: their own exit.
        refused(
            "the switch is off",
            403,
            r#"{"ok":false,"error":{"code":"db_switch_off","hint":"off","exit":3},"permission":{"tail":"permission request db.agent-access level=write --why \"<why>\""}}"#,
            3,
        ),
        refused(
            "a name it can't have",
            400,
            r#"{"ok":false,"error":{"code":"bad_role_name","hint":"h é","exit":2}}"#,
            2,
        ),
        refused(
            "not free",
            409,
            r#"{"ok":false,"error":{"code":"name_not_free","hint":"h","exit":3}}"#,
            3,
        ),
        refused(
            "busy",
            409,
            r#"{"ok":false,"error":{"code":"db_busy","hint":"h","exit":1}}"#,
            1,
        ),
        refused(
            "an exit that is none",
            409,
            r#"{"ok":false,"error":{"code":"x","hint":"h","exit":"3"}}"#,
            1,
        ),
        refused("an old daemon", 404, "not found", 1),
    ];
    for c in cases {
        rig.check(&c);
    }
}

#[test]
fn doctor_names_what_the_roles_could_reach() {
    let rig = Rig::new("db", "role-doctor");
    rig.check(&case(
        "doctor with findings",
        &["doctor"],
        &[],
        vec![answer(200, r#"{"ok":true,"gucsOk":true,"roleFindings":[{"code":"cluster_open","text":"bulk could enter é"},{"text":null}]}"#)],
        owner_and_port,
        0,
        1,
    ));
}

#[test]
fn a_switch_says_which_logins_to_turn_on() {
    let rig = Rig::new("db", "role-switch");
    rig.check(&case(
        "switch --yes",
        &["cluster", "switch", "jobs", "--to", "old", "--yes"],
        &[],
        vec![answer(
            200,
            r#"{"ok":true,"switched":true,"db":"jobs","from":"17/a","to":"17/old","kind":"restore","moment":"t","loginsSet":["a"],"roleLogins":["loader"],"roleLoginsNext":["k5 db role password loader --db jobs"],"rollback":"r"}"#,
        )],
        owner_and_port,
        0,
        1,
    ));
}

/// The command gets the login's URL in its environment; `db_parity.rs`
/// checks the same for `run` without `--role`.
#[test]
fn run_as_one_of_the_databases_logins() {
    use std::os::unix::fs::PermissionsExt;
    let mut rig = Rig::new("db", "role-run");
    let shim = rig.dir.join("shim");
    std::fs::create_dir_all(&shim).unwrap();
    let kid = shim.join("dbkid");
    std::fs::write(
        &kid,
        "#!/bin/sh\nprintf 'args:%s\\nurl:%s\\nother:%s\\n' \"$*\" \"${DATABASE_URL-unset}\" \"${PG_URL-unset}\"\nexit 7\n",
    )
    .unwrap();
    std::fs::set_permissions(&kid, std::fs::Permissions::from_mode(0o755)).unwrap();
    rig.path_first = Some(shim);
    let run = |name, args, replies: Vec<Reply>, code| {
        let n = replies.len();
        case(name, args, &[], replies, owner_and_port, code, n)
    };
    for c in [
        run(
            "run --role",
            &[
                "run", "--role", "loader", "--db", "jobs", "--", "dbkid", "a b",
            ],
            vec![answer(200, CONNECTION)],
            7,
        ),
        run(
            "run --role --test --as",
            &[
                "run", "--role", "loader", "--test", "--as", "PG_URL", "--", "dbkid",
            ],
            vec![answer(200, CONNECTION)],
            7,
        ),
        run(
            "run --role, refused",
            &["run", "--role", "marker", "--", "dbkid"],
            vec![answer(
                409,
                r#"{"ok":false,"error":{"code":"no_login","hint":"marker can't log in","exit":3}}"#,
            )],
            3,
        ),
        run(
            "run --role --actor",
            &["run", "--role", "x", "--actor", "migrator", "--", "dbkid"],
            vec![],
            2,
        ),
        run(
            "run --passfile alone",
            &["run", "--passfile", "--", "dbkid"],
            vec![],
            2,
        ),
    ] {
        rig.check(&c);
    }
}
