//! A profile in the words people and agents use (`start-wait=4s`): one list
//! of settings that changes a file ([`apply`]), shows one ([`list`]) and
//! compares two ([`changes`]). The file's own field names never reach a
//! person: a problem in it is told by its setting ([`named`]).

use serde_json::{json, Map, Value};

use super::profile::{Brief, ConversationId, FirstMessage, Part, Problem, Profile, Ready, StopKey};
use crate::inject_flow::InjectKey;

/// Every setting: its name, the part of the file it is, and whether it
/// changes what runs (a person is shown those first).
pub const SETTINGS: &[(&str, &str, bool)] = &[
    ("program", "program.find", true),
    ("args", "launch.args", true),
    ("auto-approve", "launch.skipApprovals", true),
    ("env", "launch.env", true),
    ("secret", "launch.needsSecrets", true),
    ("settings-folder", "reads", true),
    ("instructions-flag", "brief", true),
    ("first-message-flag", "launch.firstMessage", true),
    ("llm-flag", "versions", true),
    ("chat-id-flag", "conversation.id", true),
    ("reopen", "conversation.resume", true),
    ("sign-in", "signIn", true),
    ("install", "about.install", true),
    ("start-wait", "ready", false),
    ("send-keys", "message", false),
    ("stop-key", "stop", false),
    ("name", "name", false),
    ("icon", "icon", false),
    ("docs", "about.docs", false),
];

/// Does a change of this setting change what runs?
pub fn runs(name: &str) -> bool {
    let name = name.split('.').next().unwrap_or(name);
    SETTINGS.iter().any(|(n, _, runs)| *n == name && *runs)
}

/// The smallest file: a program of one's own, which takes messages.
pub fn new_file(id: &str, name: &str, program: &str, args: &[String]) -> Value {
    json!({
        "format": 1, "id": id, "name": name,
        "program": { "find": [program] },
        "launch": { "args": args },
        "ready": { "use": "settle@1", "ms": 2000 },
        "message": { "use": "keys@1", "steps": [["paste", 150], ["return", 250]] },
        "stop": { "use": "keys@1", "steps": [["ctrl-c", 0]] },
    })
}

/// Words as a shell splits them (quotes, no escapes), as every saved
/// command line is read.
pub fn words(line: &str) -> Vec<String> {
    let (first, mut rest) = crate::workspace::agent_resolve::parse_command_string(line);
    if first.is_empty() && rest.is_empty() {
        return Vec::new();
    }
    rest.insert(0, first);
    rest
}

fn object<'a>(root: &'a mut Value, key: &str) -> &'a mut Map<String, Value> {
    let slot = &mut root[key];
    if !slot.is_object() {
        *slot = json!({});
    }
    slot.as_object_mut().expect("made an object above")
}

fn put(root: &mut Value, part: &str, v: Option<Value>) {
    let (outer, inner) = match part.split_once('.') {
        Some((o, i)) => (object(root, o), i),
        None => (root.as_object_mut().expect("a profile file is an object"), part),
    };
    match v {
        Some(v) => drop(outer.insert(inner.to_string(), v)),
        None => drop(outer.remove(inner)),
    }
    if let Some((o, _)) = part.split_once('.') {
        if root[o].as_object().is_some_and(Map::is_empty) {
            root.as_object_mut().expect("a profile file is an object").remove(o);
        }
    }
}

/// A length of time: `4s`, `1.5s`, `800ms`. A bare number is refused: it
/// doesn't say which.
fn millis(v: &str) -> Result<u64, String> {
    let bad = || "start-wait takes a time with its unit, like 4s or 800ms, or auto".to_string();
    if let Some(ms) = v.strip_suffix("ms") {
        return ms.trim().parse().map_err(|_| bad());
    }
    let secs: f64 = v.strip_suffix('s').ok_or_else(bad)?.trim().parse().map_err(|_| bad())?;
    if !(0.0..=3600.0).contains(&secs) {
        return Err(bad());
    }
    Ok((secs * 1000.0).round() as u64)
}

/// Change one setting of the file `root`. An empty value takes it away.
pub fn apply(root: &mut Value, name: &str, value: &str) -> Result<(), String> {
    let value = value.trim();
    let gone = value.is_empty();
    if let Some(var) = name.strip_prefix("env.") {
        if var.is_empty() {
            return Err("env takes the variable's name: env.NAME=value".into());
        }
        let env = object(root, "launch").entry("env").or_insert_with(|| json!({}));
        let Some(env) = env.as_object_mut() else { return Err("this draft's env isn't a list of variables".into()) };
        match gone {
            true => drop(env.remove(var)),
            false => drop(env.insert(var.to_string(), json!(value))),
        }
        return Ok(());
    }
    let Some((_, part, _)) = SETTINGS.iter().find(|(n, _, _)| *n == name) else {
        let names: Vec<&str> = SETTINGS.iter().map(|(n, _, _)| *n).collect();
        let near = super::profile::closest(name, &names).map(|n| format!("did you mean {n}? ")).unwrap_or_default();
        return Err(format!("there is no setting \"{name}\"; {near}The settings: {}", names.join(", ").replace("env,", "env.NAME,")));
    };
    let v = match (name, gone) {
        ("env", _) => return Err("env takes the variable's name: env.NAME=value".into()),
        ("program" | "name", true) => return Err(format!("{name} can't be empty")),
        (_, true) => None,
        ("program", _) => {
            object(root, "program").remove("sha256");
            object(root, "program").remove("inPlace");
            Some(json!([value]))
        }
        ("args" | "auto-approve" | "reopen", _) => Some(json!(words(value))),
        ("secret" | "settings-folder", _) => Some(json!(value.split([',', ' ']).filter(|s| !s.is_empty()).collect::<Vec<_>>())),
        ("start-wait", _) if value == "auto" => Some(json!({ "use": "bracketed-paste@1" })),
        ("start-wait", _) => Some(json!({ "use": "settle@1", "ms": millis(value)? })),
        ("send-keys", _) => {
            let steps: Result<Vec<Value>, String> = value
                .split_whitespace()
                .map(|k| match k {
                    "paste" => Ok(json!(["paste", 150])),
                    "return" | "enter" => Ok(json!(["return", 250])),
                    "esc" | "space" => Ok(json!([k, 50])),
                    _ => Err(format!("send-keys takes paste, return, esc and space, like \"paste return\"; not {k}")),
                })
                .collect();
            Some(json!({ "use": "keys@1", "steps": steps? }))
        }
        ("stop-key", _) => Some(json!({ "use": "keys@1", "steps": value.to_ascii_lowercase().split_whitespace().map(|k| json!([k, 0])).collect::<Vec<_>>() })),
        ("instructions-flag", _) => Some(json!({ "use": "flag@1", "flag": value })),
        ("first-message-flag", _) if value == "last" => Some(json!({ "use": "last-argument@1" })),
        ("first-message-flag", _) => Some(json!({ "use": "flag@1", "flag": value })),
        ("llm-flag", _) => Some(json!({ "flag": value })),
        ("chat-id-flag", _) => Some(json!({ "use": "we-choose@1", "flag": value })),
        ("sign-in", _) => Some(json!({ "show": words(value) })),
        _ => Some(json!(value)),
    };
    put(root, part, v);
    Ok(())
}

fn line(w: &[String]) -> String {
    super::store::command_line(w)
}

fn newer<T>(p: &Part<T>, here: impl Fn(&T) -> String) -> String {
    match p {
        Part::Here(t) => here(t),
        Part::Newer(n) => format!("{n} (needs a newer {})", crate::brand::PRODUCT_NAME),
    }
}

/// A profile's settings, in [`SETTINGS`]' order, as `apply` takes them.
/// Only those that are set. A part no setting names (the model's own events)
/// is shown as `(…)`.
pub fn list(p: &Profile) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut add = |k: &str, v: Option<String>| out.extend(v.filter(|v| !v.is_empty()).map(|v| (k.to_string(), v)));
    add("program", Some(p.find.join(" or ")));
    add("args", Some(line(&p.launch.args)));
    add("auto-approve", Some(line(&p.launch.skip_approvals)));
    for (k, v) in &p.launch.env {
        add(&format!("env.{k}"), Some(v.clone()));
    }
    add("secret", Some(p.launch.needs_secrets.join(" ")));
    add("settings-folder", Some(p.reads.join(" ")));
    add(
        "instructions-flag",
        p.brief.as_ref().map(|b| {
            newer(b, |b| match b {
                Brief::Flag(f) => f.clone(),
                Brief::MessageLine => String::new(),
            })
        }),
    );
    add(
        "first-message-flag",
        p.launch.first_message.as_ref().map(|f| {
            newer(f, |f| match f {
                FirstMessage::Flag(f) => f.clone(),
                FirstMessage::LastArgument => "last".into(),
                FirstMessage::Typed => String::new(),
            })
        }),
    );
    add("llm-flag", p.versions.as_ref().map(|v| v.flag.clone()));
    if let Some(c) = &p.conversation {
        add(
            "chat-id-flag",
            Some(newer(&c.id, |i| match i {
                ConversationId::WeChoose { flag } => flag.clone(),
                ConversationId::HookField { field } => format!("(from its events: {field})"),
                ConversationId::CommandPrints { args } => format!("(printed by: {})", line(args)),
                ConversationId::FilePattern { pattern } => format!("(the newest of {pattern})"),
            })),
        );
        add("reopen", Some(line(&c.resume)));
    }
    add("sign-in", p.sign_in.as_ref().map(|s| line(&s.show)));
    add("install", p.install.clone());
    add(
        "start-wait",
        p.ready.as_ref().map(|r| {
            newer(r, |r| match r {
                Ready::BracketedPaste => "auto".into(),
                Ready::Settle(ms) if ms % 1000 == 0 => format!("{}s", ms / 1000),
                Ready::Settle(ms) => format!("{ms}ms"),
            })
        }),
    );
    add(
        "send-keys",
        p.message.as_ref().map(|m| {
            newer(m, |steps| match steps.is_empty() {
                true => "paste return return".into(),
                false => steps.iter().map(|s| InjectKey::as_str(s.key)).collect::<Vec<_>>().join(" "),
            })
        }),
    );
    add(
        "stop-key",
        p.stop.as_ref().map(|s| {
            newer(s, |s| match s {
                StopKey::Esc => "esc".into(),
                StopKey::EscTwice => "esc esc".into(),
                StopKey::CtrlC => "ctrl-c".into(),
            })
        }),
    );
    add("name", Some(p.name.clone()));
    add("icon", p.icon.clone());
    add("docs", p.docs.clone());
    out
}

/// One setting that differs. `None`: not set on that side.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Change {
    pub setting: String,
    pub was: Option<String>,
    pub now: Option<String>,
    /// It changes what runs.
    pub runs: bool,
}

/// What differs between two profiles, what runs first.
pub fn changes(was: &Profile, now: &Profile) -> Vec<Change> {
    let (a, b) = (list(was), list(now));
    let find = |l: &[(String, String)], k: &str| l.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
    let mut names: Vec<&String> = b.iter().map(|(k, _)| k).collect();
    names.extend(a.iter().map(|(k, _)| k).filter(|k| !b.iter().any(|(n, _)| n == *k)));
    let mut out: Vec<Change> = names
        .into_iter()
        .map(|k| Change { setting: k.clone(), was: find(&a, k), now: find(&b, k), runs: runs(k) })
        .filter(|c| c.was != c.now)
        .collect();
    out.sort_by_key(|c| !c.runs);
    out
}

/// A problem in the file, by the setting it is about.
pub fn named(p: &Problem) -> String {
    let at = p.at.split('[').next().unwrap_or(&p.at);
    if let Some(var) = p.at.strip_prefix("launch.env.") {
        return format!("env.{var} {}", p.what);
    }
    let hit = SETTINGS.iter().find(|(_, part, _)| at == *part || at.strip_prefix(part).is_some_and(|r| r.starts_with('.')));
    match hit {
        Some((name, _, _)) => format!("{name} {}", p.what),
        None if p.at.is_empty() => p.what.clone(),
        None => format!("{} {}", p.at, p.what),
    }
}

#[cfg(test)]
#[path = "settings_tests.rs"]
mod tests;
