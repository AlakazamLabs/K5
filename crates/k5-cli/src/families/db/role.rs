//! `k5 db role add|set|password|grant|revoke|drop|list` and `k5 db
//! history`, as `_db_role` and `_db_history` read them
//! (`cli/src/db-store.sh`): the words into the fields the daemon takes, one
//! call, and the lines it answers. Names and choices only; the daemon
//! builds every statement.

use super::py::{obj, Ask, Verb};
use super::{db_value, unexpected, usage, Form, Words};
use crate::families::s;
use crate::out::json::Value;
use k2_client::cli_name;

const ROUTE: &str = "/cli/db/role";
const STEPS: &str = concat!(
    cli_name!(),
    " db role add|set|password|join|leave|drop|list (",
    cli_name!(),
    " db role --help)"
);

/// One field of the request, as the shell's `_db_role_json` types it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Field {
    Text(String),
    Flag(bool),
    Number(u32),
    /// Time limits, in order; `None` takes one away.
    Limits(Vec<(String, Option<String>)>),
}

impl Field {
    pub fn value(&self) -> Value {
        match self {
            Field::Text(t) => s(t),
            Field::Flag(b) => Value::Bool(*b),
            Field::Number(n) => Value::Int(n.to_string()),
            Field::Limits(l) => obj(l
                .iter()
                .map(|(k, v)| (k.as_str(), v.as_deref().map_or(Value::Null, s)))
                .collect()),
        }
    }
}

fn word(v: &str) -> Field {
    Field::Text(v.to_string())
}

fn set(flag: &mut bool) {
    *flag = true;
}

fn on_off<'a>(a: &mut Words<'a>) -> Result<bool, Form> {
    let on = match a.at(1) {
        "on" => true,
        "off" => false,
        _ => return Err(usage(format!("{} takes on or off", a.at(0)))),
    };
    a.shift(2);
    Ok(on)
}

/// `[[ "$2" =~ ^[0-9]{1,4}$ ]]`, as Python's `int` then prints it.
fn number(v: &str) -> Option<Field> {
    let ok = !v.is_empty() && v.len() <= 4 && v.bytes().all(|b| b.is_ascii_digit());
    ok.then(|| v.parse().ok()).flatten().map(Field::Number)
}

/// `^[a-z-]+=[0-9a-z]+$`: the limit and its value.
fn limit(v: &str) -> Option<(&str, &str)> {
    let (k, t) = v.split_once('=')?;
    let ok = !k.is_empty()
        && k.bytes().all(|b| b.is_ascii_lowercase() || b == b'-')
        && !t.is_empty()
        && t.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
    ok.then_some((k, t))
}

/// `role`'s words after the verb.
pub fn parse(a: &mut Words) -> Result<Form, Form> {
    let step = a.at(0);
    match step {
        "add" | "set" | "password" | "join" | "leave" | "drop" | "list" => {}
        "" => return Err(usage(STEPS)),
        _ => {
            return Err(usage(format!(
                "there is no role step '{step}': add, set, password, join, leave, drop or list"
            )))
        }
    }
    a.shift(1);
    let (mut json, mut db, mut name, mut group) = (false, "", "", "");
    let (mut read, mut write, mut none) = (String::new(), String::new(), String::new());
    let (mut test, mut dry, mut check, mut platform) = (false, false, false, false);
    let (mut owner, mut no_inherit, mut no_set, mut yes, mut policies) =
        (false, false, false, false, false);
    let (mut login, mut bypass, mut principal) = (None, None, None);
    let (mut exact, mut vault, mut connections) = ("", "", None);
    let mut limits: Vec<(String, Option<String>)> = Vec::new();
    while let Some(w) = a.first() {
        match (step, w) {
            (_, "--json") => set(&mut json),
            (_, "--db") => {
                db = db_value(a)?;
                continue;
            }
            _ if w.starts_with("--db=") => db = &w["--db=".len()..],
            (_, "--test") => set(&mut test),
            ("list", "--check") => set(&mut check),
            ("list", "--platform") => set(&mut platform),
            ("list", _) => return Err(unexpected(w)),
            (_, "--dry-run") => set(&mut dry),
            ("add", "--owner") => set(&mut owner),
            ("add" | "set", "--login") => login = Some(true),
            ("set", "--no-login") => login = Some(false),
            ("add", "--bypass-rls") => bypass = Some(true),
            ("set", "--bypass-rls") => {
                bypass = Some(on_off(a)?);
                continue;
            }
            ("set", "--set-principal") => {
                principal = Some(on_off(a)?);
                continue;
            }
            ("add", "--exact-name") => {
                exact = a.value()?;
                continue;
            }
            ("add" | "set", "--vault") => {
                vault = a.value()?;
                continue;
            }
            ("add" | "set", "--connections") => {
                connections = Some(
                    number(a.value()?)
                        .ok_or_else(|| usage("--connections takes a number, 1 to 20"))?,
                );
                continue;
            }
            ("set", "--timeout") => {
                let (k, v) = limit(a.value()?).ok_or_else(|| {
                    usage("--timeout takes which=time, such as statement=30s (off takes it away)")
                })?;
                let v = (v != "off").then(|| v.to_string());
                match limits.iter_mut().find(|(have, _)| have == k) {
                    Some(x) => x.1 = v,
                    None => limits.push((k.to_string(), v)),
                }
                continue;
            }
            ("add" | "set", "--read" | "--write" | "--no-access") => {
                let more = a.value()?;
                let to = match w {
                    "--read" => &mut read,
                    "--write" => &mut write,
                    _ => &mut none,
                };
                if !to.is_empty() {
                    to.push(',');
                }
                to.push_str(more);
                continue;
            }
            ("join", "--no-inherit") => set(&mut no_inherit),
            ("join", "--no-set") => set(&mut no_set),
            ("drop", "--yes") => set(&mut yes),
            ("drop", "--drop-policies") => set(&mut policies),
            _ if w.starts_with('-') => return Err(unexpected(w)),
            ("join" | "leave", _) if !name.is_empty() && group.is_empty() => group = w,
            _ => {
                if !name.is_empty() {
                    return Err(usage(format!("unexpected extra argument '{w}'")));
                }
                name = w;
            }
        }
        a.shift(1);
    }
    let mut fields: Vec<(&'static str, Field)> = Vec::new();
    if !db.is_empty() {
        fields.push(("db", word(db)));
    }
    if step == "list" {
        for (on, k) in [(test, "test"), (check, "check"), (platform, "platform")] {
            if on {
                fields.push((k, word("1")));
            }
        }
        return Ok(form(Verb::RoleGet, "/cli/db/roles", fields, json));
    }
    if name.is_empty() || (matches!(step, "join" | "leave") && group.is_empty()) {
        return Err(usage(match step {
            "join" | "leave" => format!(
                concat!(cli_name!(), " db role {} <role>|agent|app:<app> <group>"),
                step
            ),
            _ => format!(concat!(cli_name!(), " db role {} <name>"), step),
        }));
    }
    let yes_no = |v: Option<bool>| v.map(Field::Flag);
    let text = |v: &str| (!v.is_empty()).then(|| word(v));
    let when = |on: bool, v: bool| on.then_some(Field::Flag(v));
    let rest: [(&'static str, Option<Field>); 20] = [
        ("test", when(test, true)),
        ("dryRun", when(dry, true)),
        ("op", text(step)),
        ("name", text(name)),
        ("owner", when(owner, true)),
        ("login", yes_no(login)),
        ("bypassRls", yes_no(bypass)),
        ("setPrincipal", yes_no(principal)),
        ("exactName", text(exact)),
        ("vault", text(vault)),
        ("connections", connections),
        (
            "timeouts",
            (!limits.is_empty()).then_some(Field::Limits(limits)),
        ),
        ("read", text(&read)),
        ("write", text(&write)),
        ("noAccess", text(&none)),
        ("group", text(group)),
        ("inherit", when(no_inherit, false)),
        ("set", when(no_set, false)),
        ("yes", when(yes, true)),
        ("dropPolicies", when(policies, true)),
    ];
    fields.extend(rest.into_iter().filter_map(|(k, v)| Some((k, v?))));
    Ok(form(Verb::RolePost, ROUTE, fields, json))
}

fn form(verb: Verb, route: &'static str, fields: Vec<(&'static str, Field)>, json: bool) -> Form {
    let mut k = Ask::new(verb);
    k.route = route;
    k.fields = fields;
    k.json = json;
    Form::Py(Box::new(k))
}

/// `history`'s words.
pub fn history(a: &mut Words) -> Result<Form, Form> {
    let (mut json, mut test, mut db) = (false, false, "");
    while let Some(w) = a.first() {
        match w {
            "--json" => json = true,
            "--db" => {
                db = db_value(a)?;
                continue;
            }
            _ if w.starts_with("--db=") => db = &w["--db=".len()..],
            "--test" => test = true,
            _ => return Err(unexpected(w)),
        }
        a.shift(1);
    }
    let mut fields = Vec::new();
    if !db.is_empty() {
        fields.push(("db", word(db)));
    }
    if test {
        fields.push(("test", word("1")));
    }
    Ok(form(Verb::RoleGet, "/cli/db/history", fields, json))
}

/// `run --role <name>`'s call.
pub fn connection(db: &str, test: bool, name: &str) -> Ask {
    let mut k = Ask::new(Verb::RolePost);
    k.route = "/cli/db/role/connection";
    if !db.is_empty() {
        k.fields.push(("db", word(db)));
    }
    if test {
        k.fields.push(("test", Field::Flag(true)));
    }
    k.fields.push(("name", word(name)));
    k
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(words: &[&str]) -> String {
        match parse(&mut Words::new(words)) {
            Ok(Form::Py(k)) => super::super::py::dumps(&obj(k
                .fields
                .iter()
                .map(|(n, f)| (*n, f.value()))
                .collect())),
            Ok(other) => format!("{other:?}"),
            Err(Form::Usage(h)) => format!("usage: {h}"),
            Err(other) => format!("{other:?}"),
        }
    }

    #[test]
    fn the_words_become_names_and_choices() {
        assert_eq!(
            body(&[
                "add",
                "loader",
                "--login",
                "--bypass-rls",
                "--connections",
                "5",
                "--db",
                "jobs"
            ]),
            r#"{"db":"jobs","op":"add","name":"loader","login":true,"bypassRls":true,"connections":5}"#
        );
        assert_eq!(
            body(&[
                "set",
                "app:shop",
                "--timeout",
                "statement=30s",
                "--timeout",
                "lock=off"
            ]),
            r#"{"op":"set","name":"app:shop","timeouts":{"statement":"30s","lock":null}}"#
        );
        assert_eq!(
            body(&[
                "join",
                "agent",
                "marker",
                "--no-inherit",
                "--dry-run"
            ]),
            r#"{"dryRun":true,"op":"join","name":"agent","group":"marker","inherit":false}"#
        );
        assert_eq!(
            body(&[
                "set",
                "x",
                "--read",
                "all",
                "--write",
                "orders",
                "--write",
                "app.items,lines",
                "--no-access",
                "invoices"
            ]),
            r#"{"op":"set","name":"x","read":"all","write":"orders,app.items,lines","noAccess":"invoices"}"#
        );
        assert_eq!(
            body(&["drop", "loader", "--yes", "--drop-policies"]),
            r#"{"op":"drop","name":"loader","yes":true,"dropPolicies":true}"#
        );
        assert_eq!(body(&["list", "--check"]), r#"{"check":"1"}"#);
    }

    #[test]
    fn a_word_that_fits_no_step_is_refused() {
        for bad in [
            &[][..],
            &["make", "x"],
            &["add"],
            &["add", "x", "y"],
            &["add", "x", "--no-login"],
            &["set", "x", "--bypass-rls"],
            &["set", "x", "--timeout", "30s"],
            &["add", "x", "--connections", "many"],
            &["join", "x"],
            &["leave", "x", "y", "z"],
            &["password", "x", "--read", "all"],
            &["list", "x"],
            &["password", "x", "--login"],
        ] {
            assert!(body(bad).starts_with("usage: "), "{bad:?}: {}", body(bad));
        }
    }
}
