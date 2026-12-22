//! The programs K2 ships a ready-made profile for, and how each is pointed
//! at a model server on this computer. One JSON file each (`shipped/`): the
//! profile as any other, and the few lines that differ for a local LLM.
//!
//! `checked` says which version of the program was really run with it. The
//! programs themselves are never part of K2; a person or an agent installs
//! them.

use serde_json::{json, Value};

use super::local::{self, Kind, Model, Server};

/// A program K2 knows how to drive.
#[derive(Debug, Clone, PartialEq)]
pub struct Shipped {
    pub id: String,
    pub name: String,
    /// The names its program is looked up by.
    pub find: Vec<String>,
    pub install: String,
    pub licence: String,
    /// What to know before picking it.
    pub note: Option<String>,
    /// It can run commands by itself, so it can answer in a Thread.
    pub agent: bool,
    file: Value,
}

const FILES: &[&str] = &[
    include_str!("shipped/qwen-code.json"),
    include_str!("shipped/opencode.json"),
    include_str!("shipped/goose.json"),
    include_str!("shipped/crush.json"),
    include_str!("shipped/aider.json"),
];

fn read(text: &str) -> Shipped {
    let file: Value = serde_json::from_str(text).expect("a shipped profile is JSON (held by a test)");
    let say = |p: &str| file.pointer(p).and_then(Value::as_str).unwrap_or_default().to_string();
    Shipped {
        id: say("/profile/id"),
        name: say("/profile/name"),
        find: file.pointer("/profile/program/find").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect(),
        install: say("/profile/about/install"),
        licence: say("/licence"),
        note: file.get("note").and_then(Value::as_str).map(str::to_string),
        agent: file.get("agent").and_then(Value::as_bool).unwrap_or(true),
        file,
    }
}

/// The preset id a tab records for a shipped profile run as it is, with no
/// preset of its own (open-ended sidecars). No preset id can hold
/// a ':' (`db_ops::validate_custom_preset_id`), so it never names a preset.
pub const DIRECT_PREFIX: &str = "shipped:";

/// [`DIRECT_PREFIX`] and the shipped profile's id.
pub fn direct_id(id: &str) -> String {
    format!("{DIRECT_PREFIX}{id}")
}

/// The shipped profile's id in a [`direct_id`].
pub fn direct_of(preset_id: &str) -> Option<&str> {
    preset_id.strip_prefix(DIRECT_PREFIX).filter(|id| !id.is_empty())
}

/// All of them, the first choice first.
pub fn all() -> Vec<Shipped> {
    FILES.iter().map(|t| read(t)).collect()
}

/// One by its id, its name or its program, in any case.
pub fn find(word: &str) -> Option<Shipped> {
    let same = |s: &str| s.eq_ignore_ascii_case(word.trim());
    all().into_iter().find(|s| same(&s.id) || same(&s.name) || s.find.iter().any(|f| same(f)))
}

/// Arguments that only a program from some version on takes: an older one
/// wouldn't start with them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Since {
    /// The package whose own file says which version is installed.
    pub package: String,
    pub version: String,
    pub args: Vec<String>,
}

/// Is version `have` at least `want`? Compared by their numbers, up to the
/// first thing that isn't one. `None`: `have` isn't a version.
pub fn at_least(have: &str, want: &str) -> Option<bool> {
    let parts = |v: &str| -> Option<[u64; 3]> {
        let core = v.trim().trim_start_matches('v').split(['-', '+']).next()?;
        let mut n = core.split('.').map(|p| p.parse::<u64>().ok());
        Some([n.next()??, n.next().unwrap_or(Some(0))?, n.next().unwrap_or(Some(0))?])
    };
    Some(parts(have)? >= parts(want)?)
}

/// Put `{url}`, `{llm}` and `{context}` into every text of `v`.
fn fill(v: &Value, url: &str, llm: &str, context: &str) -> Value {
    match v {
        Value::String(s) => json!(s.replace("{url}", url).replace("{llm}", llm).replace("{context}", context)),
        Value::Array(a) => a.iter().map(|v| fill(v, url, llm, context)).collect(),
        // A key may hold the LLM's name too (OpenCode's list of models).
        Value::Object(m) => m.iter().map(|(k, v)| (k.replace("{llm}", llm), fill(v, url, llm, context))).collect(),
        other => other.clone(),
    }
}

impl Shipped {
    /// Its profile as `id`, with the program's own way to its own models.
    pub fn file(&self, id: &str) -> Value {
        let mut p = self.file["profile"].clone();
        p["id"] = json!(id);
        p
    }

    /// Can it use a model server of this computer?
    pub fn takes_local(&self) -> bool {
        self.file["local"].is_object()
    }

    fn how(&self, kind: Kind) -> Option<&Value> {
        let how = self.file.get("local")?;
        let how = match kind {
            Kind::Ollama if how["ollama"].is_object() => &how["ollama"],
            _ => &how["openai"],
        };
        how.is_object().then_some(how)
    }

    /// What came of it when the LLM `m` was really tried with this program,
    /// by the same test a draft gets: `None`, nobody has.
    pub fn tried(&self, server: &Server, m: &Model) -> Option<bool> {
        let holds = |list: &str| {
            let names = self.file["tried"][list].as_array().into_iter().flatten().filter_map(Value::as_str);
            names.into_iter().any(|n| n == local::short_name(m) || local::raised_name(server, &Model { name: n.into(), ..m.clone() }) == local::short_name(m))
        };
        if holds("works") {
            return Some(true);
        }
        holds("fails").then_some(false)
    }

    /// Some local LLM passed the test with this program.
    pub fn has_passed(&self) -> bool {
        self.file["tried"]["works"].as_array().is_some_and(|w| !w.is_empty())
    }

    /// The tokens its own instructions and tools take: the characters of its
    /// first request, measured with the real program, at 3.2 a token.
    pub fn own_tokens(&self) -> u64 {
        self.file.get("ownTokens").and_then(Value::as_u64).unwrap_or(local::USUAL_OWN)
    }

    /// It asks a server of this kind for the room it needs, so the server's
    /// own setting doesn't hold it back.
    pub fn raises_context(&self, kind: Kind) -> bool {
        self.how(kind).is_some_and(|h| h["raisesContext"] == true)
    }

    /// What it takes for a local LLM from some version on.
    pub fn since(&self, kind: Kind) -> Option<Since> {
        let s = self.how(kind)?.get("since")?;
        let text = |k: &str| s[k].as_str().map(str::to_string);
        let args = s["args"].as_array()?.iter().filter_map(Value::as_str).map(str::to_string).collect();
        Some(Since { package: text("package")?, version: text("version")?, args })
    }

    /// Its profile as `id`, using the LLM `m` of `server`. `None`: it can't
    /// be pointed at a server from its command line.
    pub fn local(&self, id: &str, server: &Server, m: &Model, least: u64) -> Option<Value> {
        let how = self.how(server.kind)?;
        let llm = local::short_name(m);
        let context = if self.raises_context(server.kind) { local::raised(server, m, least).context } else { m.context };
        let context = context.map(|c| c.to_string()).unwrap_or_default();
        let mut p = self.file(id);
        p["name"] = json!(format!("{} ({llm})", self.name));
        let mut args: Vec<Value> = p.pointer("/launch/args").and_then(Value::as_array).cloned().unwrap_or_default();
        args.extend(how["args"].as_array().cloned().unwrap_or_default());
        p["launch"]["args"] = fill(&json!(args), &server.url, llm, &context);
        let mut env = p.pointer("/launch/env").and_then(Value::as_object).cloned().unwrap_or_default();
        for (k, v) in how["env"].as_object().into_iter().flatten() {
            // The server doesn't say how much it holds: the program asks.
            if context.is_empty() && v.as_str().is_some_and(|s| s.contains("{context}")) {
                continue;
            }
            // A variable that holds a whole config file is written as JSON
            // here and handed over as text.
            let v = fill(v, &server.url, llm, &context);
            env.insert(k.clone(), if v.is_string() { v } else { json!(v.to_string()) });
        }
        if !env.is_empty() {
            p["launch"]["env"] = Value::Object(env);
        }
        // It signs in to nobody, and needs no key.
        if let Some(root) = p.as_object_mut() {
            root.remove("signIn");
        }
        if let Some(l) = p["launch"].as_object_mut() {
            l.remove("needsSecrets");
        }
        Some(p)
    }
}

#[cfg(test)]
#[path = "shipped_tests.rs"]
mod tests;
