//! The model profile: one small JSON file that says how K2 starts, talks to
//! and listens to a custom model (`format: 1`).
//!
//! Data only: names, flags, key lists, time limits, folders, and the names
//! of adapters K2 ships (`"use": "flag@1"`). Nothing in it decides anything,
//! and nothing in it is run by the daemon.
//!
//! - **A wrong file is refused whole,** with every problem found, where it
//!   is and the closest known field ([`parse`]).
//! - **Each part stands alone.** A part whose adapter this K2 doesn't have
//!   ([`Part::Newer`]) costs that feature, never the model.
//! - **What runs has its own hash** ([`Checked::runs_hash`]): the command,
//!   its arguments and environment, the folders it reads, what a person is
//!   asked to copy. A name, an icon or a wait is not in it.
//! - The lines a person copies into a tool's own settings are never in the
//!   file: it says which file, which layout and which events ([`Setup`]),
//!   and K2 writes the lines.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use crate::brand::PRODUCT_NAME;
use crate::inject_flow::{InjectKey, InjectStep};
use crate::workspace::provider_resume::MAX_DECLARED_SETTLE_MS;

/// The one format this K2 reads.
pub const FORMAT: u64 = 1;
/// The largest file.
pub const MAX_BYTES: usize = 64 * 1024;

/// One thing wrong with a profile: where (`launch.env.HOME`), and what.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Problem {
    pub at: String,
    pub what: String,
}

/// A part that names an adapter this K2 doesn't have.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct NewerPart {
    pub part: String,
    pub adapter: String,
}

/// One part of a profile, once its adapter is looked up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part<T> {
    Here(T),
    /// Needs a newer K2: the adapter's name.
    Newer(String),
}

impl<T> Part<T> {
    pub fn here(&self) -> Option<&T> {
        match self {
            Part::Here(t) => Some(t),
            Part::Newer(_) => None,
        }
    }
}

/// How the first message is given at start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FirstMessage {
    /// `last-argument@1`
    LastArgument,
    /// `flag@1`
    Flag(String),
    /// `typed@1`: once it is ready, as any message.
    Typed,
}

/// How the model is told who it is and how to answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Brief {
    /// `flag@1`
    Flag(String),
    /// `message-line@1`: a line on each Thread message, until it has
    /// answered there once.
    MessageLine,
}

/// When the model may be typed into.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ready {
    /// `bracketed-paste@1`
    BracketedPaste,
    /// `settle@1`
    Settle(u64),
}

/// What an event of the model's means to K2.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Means {
    Start,
    Done,
    Waiting,
    Failed,
}

/// One row of an event map: every field equals its word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventRow {
    pub when: BTreeMap<String, String>,
    pub means: Means,
}

/// How the model reports its own turns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Turns {
    /// `hook@1` with `"names": "claude"`: Claude's event names.
    HookClaudeNames,
    /// `hook@1` with a map of its own names.
    HookMap { name_field: String, map: Vec<EventRow> },
    /// `title@1`: the terminal title.
    Title,
}

/// Where the id of a conversation comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConversationId {
    /// `we-choose@1`: K2 makes it and passes it with this flag.
    WeChoose { flag: String },
    /// `hook-field@1`: a field of the model's own events.
    HookField { field: String },
    /// `command-prints@1`: the program, with these arguments, prints it.
    CommandPrints { args: Vec<String> },
    /// `file-pattern@1`: the newest file's name, inside a folder in `reads`.
    FilePattern { pattern: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conversation {
    pub id: Part<ConversationId>,
    /// The arguments that reopen it, with `{id}` once.
    pub resume: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopKey {
    Esc,
    /// Esc, and Esc again at once: the first only asks.
    EscTwice,
    CtrlC,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Versions {
    pub flag: String,
    /// A fixed list, or empty when `list_args` (or nothing) gives one.
    pub list: Vec<String>,
    /// The program with these arguments prints one version a line.
    pub list_args: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignIn {
    /// The command a person runs to sign in.
    pub show: Vec<String>,
    /// The program with these arguments says whether it is signed in.
    pub check_args: Vec<String>,
    /// The exit codes that mean signed in.
    pub signed_in: Vec<i64>,
}

/// The facts behind the lines a person adds to the model's own settings so
/// it reports to K2. K2 writes the lines from them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Setup {
    pub file: String,
    /// The file's layout, by the name of the writer K2 ships.
    pub layout: Part<SetupLayout>,
    pub events: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetupLayout {
    /// `claude-settings@1`: `{"hooks": {"<event>": […]}}`.
    ClaudeSettings,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Launch {
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    /// Environment names this server fills from its vault.
    pub needs_secrets: Vec<String>,
    pub skip_approvals: Vec<String>,
    /// Environment that makes the program skip its own approvals
    /// (`GOOSE_MODE=auto`): given, like [`Launch::skip_approvals`], only to
    /// a start that may skip approvals, never otherwise.
    pub skip_approvals_env: BTreeMap<String, String>,
    pub first_message: Option<Part<FirstMessage>>,
}

/// A profile this K2 can use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub icon: Option<String>,
    pub docs: Option<String>,
    pub install: Option<String>,
    /// The program's names, first choice first.
    pub find: Vec<String>,
    /// The sha256 (hex) the program's file must have at every start: a small
    /// script a person read and allowed as it was. `find` is then one full
    /// path.
    pub sha256: Option<String>,
    /// The pinned program needs the files beside it (a package's), so it
    /// starts where it is, checked against [`Profile::sha256`], instead of
    /// as the daemon's private copy.
    pub in_place: bool,
    pub version_args: Vec<String>,
    pub launch: Launch,
    pub brief: Option<Part<Brief>>,
    pub ready: Option<Part<Ready>>,
    /// The keys that send a message; empty = the program's default. `None`:
    /// it takes no messages (a terminal only).
    pub message: Option<Part<Vec<InjectStep>>>,
    pub turns: Vec<Part<Turns>>,
    pub conversation: Option<Conversation>,
    /// The key that stops a turn without quitting the program.
    pub stop: Option<Part<StopKey>>,
    pub versions: Option<Versions>,
    pub sign_in: Option<SignIn>,
    pub reads: Vec<String>,
    pub setup: Vec<Setup>,
}

impl Profile {
    /// The whole command line a preset of this profile runs.
    pub fn command_words(&self) -> Vec<String> {
        let mut words = vec![self.find[0].clone()];
        words.extend(self.launch.args.iter().cloned());
        words.extend(self.launch.skip_approvals.iter().cloned());
        words
    }

    /// The source the model reports its own turns by, if it names one this
    /// K2 has: `hook`. `None`: its turns are read from the screen, its title
    /// and K2's own deliveries.
    pub fn turn_source(&self) -> Option<&'static str> {
        self.turns.iter().find_map(|t| match t.here()? {
            Turns::HookClaudeNames | Turns::HookMap { .. } => Some("hook"),
            Turns::Title => None,
        })
    }
}

/// A checked profile with the exact file it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checked {
    pub profile: Profile,
    /// The parts that need a newer K2.
    pub newer: Vec<NewerPart>,
    /// sha256 (hex) over what runs, the same for the same meaning whatever
    /// the file's spacing and key order.
    pub runs_hash: String,
}

/// The parts of the file [`Checked::runs_hash`] covers.
const RUNS: &[&str] = &["program", "launch", "brief", "conversation", "versions", "signIn", "reads", "setup", "acp"];

const FIELDS: &[&str] = &[
    "format", "id", "name", "icon", "about", "program", "launch", "brief", "ready", "message", "turns", "conversation", "stop", "versions",
    "signIn", "reads", "setup", "acp",
];

/// Read and check a profile file. `Err`: every problem found, in file order.
pub fn parse(text: &str) -> Result<Checked, Vec<Problem>> {
    let one = |what: String| Err(vec![Problem { at: String::new(), what }]);
    if text.len() > MAX_BYTES {
        return one(format!("the file is {} bytes; the most is {MAX_BYTES}", text.len()));
    }
    let value: Value = match serde_json::from_str(text) {
        Ok(v) => v,
        Err(e) => return one(format!("not valid JSON at line {}, column {}", e.line(), e.column())),
    };
    let Some(root) = value.as_object() else {
        return one("the file must be one JSON object".into());
    };
    match root.get("format") {
        Some(Value::Number(n)) if n.as_u64() == Some(FORMAT) => {}
        Some(Value::Number(n)) if n.as_u64().is_some_and(|n| n > FORMAT) => {
            return one(format!("the file is format {n}; this {PRODUCT_NAME} reads format {FORMAT}, so it needs a newer {PRODUCT_NAME}"));
        }
        _ => return one(format!("\"format\" must be {FORMAT}")),
    }
    let mut c = Check::default();
    let profile = c.profile(root);
    c.strings("", &value);
    match profile {
        Some(profile) if c.problems.is_empty() => {
            Ok(Checked { newer: c.newer, runs_hash: runs_hash(root), profile })
        }
        _ => Err(c.problems),
    }
}

fn runs_hash(root: &Map<String, Value>) -> String {
    use sha2::{Digest, Sha256};
    let mut runs: BTreeMap<&str, Value> = RUNS.iter().filter_map(|k| root.get(*k).map(|v| (*k, v.clone()))).collect();
    if let Some(install) = root.get("about").and_then(|a| a.get("install")) {
        runs.insert("install", install.clone());
    }
    let mut text = String::new();
    for (k, v) in &runs {
        text.push_str(k);
        text.push('=');
        canonical(v, &mut text);
        text.push('\n');
    }
    Sha256::digest(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// JSON with every object's keys sorted, whatever map serde_json was built
/// with.
fn canonical(v: &Value, out: &mut String) {
    match v {
        Value::Object(m) => {
            let sorted: BTreeMap<&String, &Value> = m.iter().collect();
            out.push('{');
            for (i, (k, v)) in sorted.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&Value::String(k.clone()).to_string());
                out.push(':');
                canonical(v, out);
            }
            out.push('}');
        }
        Value::Array(a) => {
            out.push('[');
            for (i, v) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                canonical(v, out);
            }
            out.push(']');
        }
        other => out.push_str(&other.to_string()),
    }
}

// ── the walk ─────────────────────────────────────────────────────────

#[derive(Default)]
struct Check {
    problems: Vec<Problem>,
    newer: Vec<NewerPart>,
}

type Obj = Map<String, Value>;

impl Check {
    fn bad(&mut self, at: &str, what: impl Into<String>) {
        self.problems.push(Problem { at: at.to_string(), what: what.into() });
    }

    /// Every field of `o` is one of `known`.
    fn fields(&mut self, at: &str, o: &Obj, known: &[&str]) {
        for k in o.keys() {
            if known.contains(&k.as_str()) {
                continue;
            }
            let here = join(at, k);
            if k == "k5Only" {
                self.bad(&here, format!("only the models {PRODUCT_NAME} ships may say this; remove it"));
                continue;
            }
            match closest(k, known) {
                Some(near) => self.bad(&here, format!("there is no field \"{k}\" here; did you mean \"{near}\"?")),
                None => self.bad(&here, format!("there is no field \"{k}\" here; known: {}", known.join(", "))),
            }
        }
    }

    fn object<'a>(&mut self, at: &str, v: &'a Value) -> Option<&'a Obj> {
        let o = v.as_object();
        if o.is_none() {
            self.bad(at, "must be an object");
        }
        o
    }

    fn text(&mut self, at: &str, v: Option<&Value>) -> Option<String> {
        match v {
            Some(Value::String(s)) if !s.trim().is_empty() => Some(s.clone()),
            Some(Value::String(_)) => {
                self.bad(at, "must not be empty");
                None
            }
            Some(_) => {
                self.bad(at, "must be text");
                None
            }
            None => {
                self.bad(at, "is missing");
                None
            }
        }
    }

    fn opt_text(&mut self, at: &str, o: &Obj, key: &str) -> Option<String> {
        o.get(key)?;
        self.text(&join(at, key), o.get(key))
    }

    /// A list of words; missing is empty.
    fn words(&mut self, at: &str, o: &Obj, key: &str) -> Vec<String> {
        let here = join(at, key);
        match o.get(key) {
            None => Vec::new(),
            Some(Value::Array(a)) => a
                .iter()
                .enumerate()
                .filter_map(|(i, v)| self.text(&format!("{here}[{i}]"), Some(v)))
                .collect(),
            Some(_) => {
                self.bad(&here, "must be a list of words");
                Vec::new()
            }
        }
    }

    fn flag(&mut self, at: &str, o: &Obj, key: &str) -> Option<String> {
        let here = join(at, key);
        let f = self.text(&here, o.get(key))?;
        if !f.starts_with('-') || f.contains(char::is_whitespace) {
            self.bad(&here, "must be one flag, like \"--model\"");
            return None;
        }
        Some(f)
    }

    /// `"use": "<adapter>@<version>"`: the adapter when it is one of
    /// `known` at version 1; `Err(name)` for one this K2 doesn't have.
    fn adapter(&mut self, at: &str, o: &Obj, known: &[&'static str]) -> Option<Result<&'static str, String>> {
        let here = join(at, "use");
        let name = self.text(&here, o.get("use"))?;
        let valid = name.split_once('@').is_some_and(|(n, v)| {
            !n.is_empty() && n.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') && v.parse::<u32>().is_ok_and(|v| v > 0)
        });
        if !valid {
            self.bad(&here, "must name an adapter and its version, like \"flag@1\"");
            return None;
        }
        match known.iter().find(|k| name == format!("{k}@1")) {
            Some(k) => Some(Ok(*k)),
            None => {
                self.newer.push(NewerPart { part: at.to_string(), adapter: name.clone() });
                Some(Err(name))
            }
        }
    }

    fn profile(&mut self, root: &Obj) -> Option<Profile> {
        self.fields("", root, FIELDS);
        let id = self.text("id", root.get("id"));
        if let Some(id) = &id {
            if let Err(e) = crate::db_ops::validate_custom_preset_id(id) {
                self.bad("id", e.replace("preset id ", ""));
            }
        }
        let name = self.text("name", root.get("name"));
        if name.as_ref().is_some_and(|n| n.chars().count() > 80) {
            self.bad("name", "must be at most 80 characters");
        }
        let icon = self.opt_text("", root, "icon");
        if icon.as_ref().is_some_and(|i| i.chars().count() > 16) {
            self.bad("icon", "must be one emoji");
        }
        let (mut docs, mut install) = (None, None);
        if let Some(about) = root.get("about").and_then(|v| self.object("about", v)) {
            self.fields("about", about, &["docs", "install"]);
            docs = self.opt_text("about", about, "docs");
            if docs.as_ref().is_some_and(|d| !d.starts_with("https://")) {
                self.bad("about.docs", "must be an https:// address");
            }
            install = self.opt_text("about", about, "install");
        }
        let (find, sha256, version_args) = self.program(root);
        let in_place = root.get("program").and_then(|p| p.get("inPlace")).and_then(serde_json::Value::as_bool).unwrap_or(false);
        if in_place && sha256.is_none() {
            self.bad("program.inPlace", "goes with program.sha256");
        }
        let launch = self.launch(root);
        let brief = self.brief(root);
        let ready = self.ready(root);
        let message = self.message(root);
        let turns = self.turns(root);
        let reads = self.reads(root);
        let conversation = self.conversation(root, &reads);
        let stop = self.stop(root);
        let versions = self.versions(root);
        let sign_in = self.sign_in(root);
        let setup = self.setup(root);
        if let Some(acp) = root.get("acp") {
            if self.object("acp", acp).is_some() {
                self.newer.push(NewerPart { part: "acp".into(), adapter: "acp".into() });
            }
        }
        Some(Profile {
            id: id?,
            name: name?,
            icon,
            docs,
            install,
            find: find?,
            sha256,
            in_place,
            version_args,
            launch,
            brief,
            ready,
            message,
            turns,
            conversation,
            stop,
            versions,
            sign_in,
            reads,
            setup,
        })
    }

    fn program(&mut self, root: &Obj) -> (Option<Vec<String>>, Option<String>, Vec<String>) {
        let Some(v) = root.get("program") else {
            self.bad("program", "is missing");
            return (None, None, Vec::new());
        };
        let Some(p) = self.object("program", v) else { return (None, None, Vec::new()) };
        self.fields("program", p, &["find", "sha256", "inPlace", "versionArgs"]);
        if p.get("inPlace").is_some_and(|v| !v.is_boolean()) {
            self.bad("program.inPlace", "is true or false");
        }
        let find = self.words("program", p, "find");
        if find.is_empty() {
            self.bad("program.find", "must name the program, like [\"qwen\"]");
            return (None, None, Vec::new());
        }
        for (i, f) in find.iter().enumerate() {
            if f.contains(char::is_whitespace) || f.contains(['"', '\'']) || f.starts_with('-') {
                self.bad(&format!("program.find[{i}]"), "must be one program name or path, with its arguments in launch.args");
            }
        }
        let sha256 = self.opt_text("program", p, "sha256");
        if let Some(sha) = &sha256 {
            if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
                self.bad("program.sha256", "must be the file's sha256: 64 digits and letters a to f");
            }
            if find.len() != 1 || !std::path::Path::new(&find[0]).is_absolute() {
                self.bad("program.sha256", "goes with one full path in program.find");
            }
        }
        (Some(find), sha256, self.words("program", p, "versionArgs"))
    }

    fn launch(&mut self, root: &Obj) -> Launch {
        let Some(l) = root.get("launch").and_then(|v| self.object("launch", v)) else { return Launch::default() };
        self.fields("launch", l, &["args", "env", "needsSecrets", "skipApprovals", "skipApprovalsEnv", "firstMessage"]);
        let env = self.env_map(l, "env");
        let skip_approvals_env = self.env_map(l, "skipApprovalsEnv");
        let needs_secrets = self.words("launch", l, "needsSecrets");
        for (i, n) in needs_secrets.iter().enumerate() {
            let at = format!("launch.needsSecrets[{i}]");
            self.env_name(&at, n);
            self.server_name(&at, n);
        }
        let first_message = l.get("firstMessage").and_then(|v| self.object("launch.firstMessage", v)).and_then(|o| {
            let at = "launch.firstMessage";
            match self.adapter(at, o, &["last-argument", "flag", "typed"])? {
                Err(newer) => Some(Part::Newer(newer)),
                Ok("flag") => {
                    self.fields(at, o, &["use", "flag"]);
                    Some(Part::Here(FirstMessage::Flag(self.flag(at, o, "flag")?)))
                }
                Ok(plain) => {
                    self.fields(at, o, &["use"]);
                    Some(Part::Here(if plain == "typed" { FirstMessage::Typed } else { FirstMessage::LastArgument }))
                }
            }
        });
        let (args, skip_approvals) = (self.words("launch", l, "args"), self.words("launch", l, "skipApprovals"));
        for (key, words) in [("args", &args), ("skipApprovals", &skip_approvals)] {
            for (i, w) in words.iter().enumerate() {
                // A saved command line has no escapes (`store::command_line`).
                if w.contains('"') && w.contains('\'') {
                    self.bad(&format!("launch.{key}[{i}]"), "can't hold both kinds of quote");
                }
            }
        }
        Launch { args, env, needs_secrets, skip_approvals, skip_approvals_env, first_message }
    }

    /// `launch.<key>`: environment names and their text values, by the same
    /// rules as `launch.env`.
    fn env_map(&mut self, l: &Obj, key: &str) -> BTreeMap<String, String> {
        let mut env = BTreeMap::new();
        let at = join("launch", key);
        let Some(e) = l.get(key).and_then(|v| self.object(&at, v)) else { return env };
        for (k, v) in e {
            let here = join(&at, k);
            self.env_name(&here, k);
            match v {
                Value::String(v) => {
                    if !is_local_endpoint(k, v) {
                        self.server_name(&here, k);
                    }
                    self.env_value(&here, k, v);
                    env.insert(k.clone(), v.clone());
                }
                _ => self.bad(&here, "must be text"),
            }
        }
        env
    }

    /// `K2_*`, `K5_*` and `K2SO_*` are a session's own badge: K2 sets them.
    fn env_name(&mut self, at: &str, name: &str) {
        let mut chars = name.chars();
        let plain = chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !plain {
            self.bad(at, "must be an environment name: letters, digits and _");
        } else if is_badge_name(name) {
            self.bad(at, format!("{PRODUCT_NAME} sets this one itself, for each session"));
        }
    }

    /// What a start counts as a person's on this server, and what changes
    /// how a program runs or where it signs in, is the preset's, not a
    /// profile's: a profile can come from anywhere ([`is_server_name`]).
    fn server_name(&mut self, at: &str, name: &str) {
        if is_server_name(name) {
            self.bad(at, "is this server's to set: set it in the preset's own environment");
        }
    }

    fn env_value(&mut self, at: &str, name: &str, value: &str) {
        if value.trim_start().starts_with("k2v://") {
            self.bad(at, "names a vault secret: name it in launch.needsSecrets instead, and the preset's own environment says where it comes from");
            return;
        }
        if is_sensitive_name(name) && !value.trim().is_empty() && !NO_KEY.contains(&value) {
            self.bad(at, "looks like a secret; name it in launch.needsSecrets instead, and this server fills it from its vault");
        }
        if in_product_home(value) {
            self.bad(at, format!("points into {PRODUCT_NAME}'s own folder, where other workspaces' sign-ins are"));
        }
    }

    fn brief(&mut self, root: &Obj) -> Option<Part<Brief>> {
        let o = self.object("brief", root.get("brief")?)?;
        Some(match self.adapter("brief", o, &["flag", "message-line"])? {
            Err(newer) => Part::Newer(newer),
            Ok("flag") => {
                self.fields("brief", o, &["use", "flag"]);
                Part::Here(Brief::Flag(self.flag("brief", o, "flag")?))
            }
            Ok(_) => {
                self.fields("brief", o, &["use"]);
                Part::Here(Brief::MessageLine)
            }
        })
    }

    fn ready(&mut self, root: &Obj) -> Option<Part<Ready>> {
        let o = self.object("ready", root.get("ready")?)?;
        Some(match self.adapter("ready", o, &["bracketed-paste", "settle"])? {
            Err(newer) => Part::Newer(newer),
            Ok("settle") => {
                self.fields("ready", o, &["use", "ms"]);
                match o.get("ms").and_then(Value::as_u64) {
                    Some(ms) if (1..=MAX_DECLARED_SETTLE_MS).contains(&ms) => Part::Here(Ready::Settle(ms)),
                    _ => {
                        self.bad("ready.ms", format!("must be 1 to {MAX_DECLARED_SETTLE_MS} milliseconds"));
                        return None;
                    }
                }
            }
            Ok(_) => {
                self.fields("ready", o, &["use"]);
                Part::Here(Ready::BracketedPaste)
            }
        })
    }

    fn steps<'a>(&mut self, at: &str, o: &'a Obj) -> Option<Vec<(&'a str, u64)>> {
        let here = join(at, "steps");
        let Some(a) = o.get("steps")?.as_array() else {
            self.bad(&here, "must be a list like [[\"paste\", 150], [\"return\", 250]]");
            return None;
        };
        let mut out = Vec::new();
        for (i, s) in a.iter().enumerate() {
            match s.as_array().map(Vec::as_slice) {
                Some([Value::String(k), Value::Number(ms)]) if ms.as_u64().is_some() => out.push((k.as_str(), ms.as_u64()?)),
                _ => {
                    self.bad(&format!("{here}[{i}]"), "must be a key and a wait in milliseconds, like [\"return\", 250]");
                    return None;
                }
            }
        }
        Some(out)
    }

    fn message(&mut self, root: &Obj) -> Option<Part<Vec<InjectStep>>> {
        let o = self.object("message", root.get("message")?)?;
        if let Err(newer) = self.adapter("message", o, &["keys"])? {
            return Some(Part::Newer(newer));
        }
        self.fields("message", o, &["use", "steps"]);
        if !o.contains_key("steps") {
            return Some(Part::Here(Vec::new()));
        }
        let steps = self.steps("message", o)?;
        // The one checker of message keys reads the saved form.
        let saved: Vec<Value> = steps.iter().map(|(k, ms)| serde_json::json!({ "key": k, "waitMs": ms })).collect();
        match crate::inject_flow::validate_inject_flow_json(&Value::Array(saved).to_string()) {
            Ok(flow) => Some(Part::Here(flow)),
            Err(e) => {
                self.bad("message.steps", e.replace("inject_flow ", ""));
                None
            }
        }
    }

    fn stop(&mut self, root: &Obj) -> Option<Part<StopKey>> {
        let o = self.object("stop", root.get("stop")?)?;
        if let Err(newer) = self.adapter("stop", o, &["keys"])? {
            return Some(Part::Newer(newer));
        }
        self.fields("stop", o, &["use", "steps"]);
        let key = match self.steps("stop", o).unwrap_or_default().as_slice() {
            [("esc", _)] => StopKey::Esc,
            [("esc", _), ("esc", _)] => StopKey::EscTwice,
            [("ctrl-c", _)] => StopKey::CtrlC,
            _ => {
                self.bad("stop.steps", "must be esc, esc twice or ctrl-c, like [[\"esc\", 0]]");
                return None;
            }
        };
        Some(Part::Here(key))
    }

    fn turns(&mut self, root: &Obj) -> Vec<Part<Turns>> {
        let Some(v) = root.get("turns") else { return Vec::new() };
        let Some(list) = v.as_array() else {
            self.bad("turns", "must be a list");
            return Vec::new();
        };
        list.iter().enumerate().filter_map(|(i, v)| self.turn(&format!("turns[{i}]"), v)).collect()
    }

    fn turn(&mut self, at: &str, v: &Value) -> Option<Part<Turns>> {
        let o = self.object(at, v)?;
        match self.adapter(at, o, &["hook", "title"])? {
            Err(newer) => return Some(Part::Newer(newer)),
            Ok("title") => {
                self.fields(at, o, &["use"]);
                return Some(Part::Here(Turns::Title));
            }
            Ok(_) => self.fields(at, o, &["use", "names", "nameField", "map"]),
        }
        match (o.get("names"), o.get("map")) {
            (Some(Value::String(n)), None) if n == "claude" => Some(Part::Here(Turns::HookClaudeNames)),
            (Some(_), None) => {
                self.bad(&join(at, "names"), "must be \"claude\"; for other names give a map");
                None
            }
            (None, Some(Value::Array(rows))) if !rows.is_empty() => {
                let name_field = self.opt_text(at, o, "nameField").unwrap_or_else(|| "hook_event_name".into());
                let map: Vec<EventRow> = rows.iter().enumerate().filter_map(|(i, r)| self.event_row(&format!("{at}.map[{i}]"), &name_field, r)).collect();
                Some(Part::Here(Turns::HookMap { name_field, map }))
            }
            _ => {
                self.bad(at, "needs \"names\": \"claude\", or a \"map\" of the model's own events, not both");
                None
            }
        }
    }

    fn event_row(&mut self, at: &str, name_field: &str, v: &Value) -> Option<EventRow> {
        let o = self.object(at, v)?;
        self.fields(at, o, &["when", "means"]);
        let when_at = join(at, "when");
        let when_obj = match o.get("when") {
            Some(w) => self.object(&when_at, w)?,
            None => {
                self.bad(&when_at, "is missing");
                return None;
            }
        };
        let mut when = BTreeMap::new();
        for (k, v) in when_obj {
            when.insert(k.clone(), self.text(&join(&when_at, k), Some(v))?);
        }
        if !when.contains_key(name_field) {
            self.bad(&when_at, format!("must name the event, in \"{name_field}\""));
        }
        let means = match self.text(&join(at, "means"), o.get("means"))?.as_str() {
            "start" => Means::Start,
            "done" => Means::Done,
            "waiting" => Means::Waiting,
            "failed" => Means::Failed,
            _ => {
                self.bad(&join(at, "means"), "must be start, done, waiting or failed");
                return None;
            }
        };
        Some(EventRow { when, means })
    }

    fn conversation(&mut self, root: &Obj, reads: &[String]) -> Option<Conversation> {
        let o = self.object("conversation", root.get("conversation")?)?;
        self.fields("conversation", o, &["id", "resume"]);
        let at = "conversation.id";
        let id_obj = match o.get("id") {
            Some(v) => self.object(at, v)?,
            None => {
                self.bad(at, "is missing");
                return None;
            }
        };
        let id = match self.adapter(at, id_obj, &["we-choose", "hook-field", "command-prints", "file-pattern"])? {
            Err(newer) => Part::Newer(newer),
            Ok("we-choose") => {
                self.fields(at, id_obj, &["use", "flag"]);
                Part::Here(ConversationId::WeChoose { flag: self.flag(at, id_obj, "flag")? })
            }
            Ok("hook-field") => {
                self.fields(at, id_obj, &["use", "field"]);
                Part::Here(ConversationId::HookField { field: self.text(&join(at, "field"), id_obj.get("field"))? })
            }
            Ok("command-prints") => {
                self.fields(at, id_obj, &["use", "args"]);
                Part::Here(ConversationId::CommandPrints { args: self.words(at, id_obj, "args") })
            }
            Ok(_) => {
                self.fields(at, id_obj, &["use", "pattern"]);
                let here = join(at, "pattern");
                let pattern = self.text(&here, id_obj.get("pattern"))?;
                if climbs(&pattern) || !reads.iter().any(|r| pattern.starts_with(&format!("{r}/"))) {
                    self.bad(&here, "must be inside one of the folders in \"reads\"");
                }
                Part::Here(ConversationId::FilePattern { pattern })
            }
        };
        let resume = self.words("conversation", o, "resume");
        if resume.iter().map(|a| a.matches("{id}").count()).sum::<usize>() != 1 {
            self.bad("conversation.resume", "must hold {id} once, like [\"--resume\", \"{id}\"]");
        }
        Some(Conversation { id, resume })
    }

    fn versions(&mut self, root: &Obj) -> Option<Versions> {
        let o = self.object("versions", root.get("versions")?)?;
        self.fields("versions", o, &["flag", "list", "listArgs"]);
        let (list, list_args) = (self.words("versions", o, "list"), self.words("versions", o, "listArgs"));
        if !list.is_empty() && !list_args.is_empty() {
            self.bad("versions", "give a \"list\" or the arguments that print one, not both");
        }
        Some(Versions { flag: self.flag("versions", o, "flag")?, list, list_args })
    }

    fn sign_in(&mut self, root: &Obj) -> Option<SignIn> {
        let o = self.object("signIn", root.get("signIn")?)?;
        self.fields("signIn", o, &["show", "check"]);
        let show = self.words("signIn", o, "show");
        let (mut check_args, mut signed_in) = (Vec::new(), Vec::new());
        if let Some(c) = o.get("check").and_then(|v| self.object("signIn.check", v)) {
            self.fields("signIn.check", c, &["args", "signedIn"]);
            check_args = self.words("signIn.check", c, "args");
            signed_in = match c.get("signedIn").and_then(Value::as_array) {
                Some(a) if !a.is_empty() && a.iter().all(|v| v.as_i64().is_some_and(|n| (0..=255).contains(&n))) => a.iter().filter_map(Value::as_i64).collect(),
                _ => {
                    self.bad("signIn.check.signedIn", "must be the exit codes that mean signed in, like [0]");
                    Vec::new()
                }
            };
        }
        if show.is_empty() && check_args.is_empty() {
            self.bad("signIn", "needs \"show\" (the command to sign in) or \"check\"");
        }
        Some(SignIn { show, check_args, signed_in })
    }

    /// A model's own settings folder only: `~/.tool`, `~/.config/tool` or
    /// `~/.local/share/tool`.
    fn reads(&mut self, root: &Obj) -> Vec<String> {
        let reads = self.words("", root, "reads");
        for (i, r) in reads.iter().enumerate() {
            let at = format!("reads[{i}]");
            if !is_tool_folder(r) {
                self.bad(&at, "must be the model's own folder: ~/.name, ~/.config/name or ~/.local/share/name");
            } else if in_product_home(r) || is_closed_path(r) {
                self.bad(&at, "is never opened to a model");
            }
        }
        reads
    }

    fn setup(&mut self, root: &Obj) -> Vec<Setup> {
        let Some(v) = root.get("setup") else { return Vec::new() };
        let Some(list) = v.as_array() else {
            self.bad("setup", "must be a list");
            return Vec::new();
        };
        let mut out = Vec::new();
        for (i, v) in list.iter().enumerate() {
            let at = format!("setup[{i}]");
            let Some(o) = self.object(&at, v) else { continue };
            for raw in ["add", "lines", "command"] {
                if o.contains_key(raw) {
                    self.bad(&join(&at, raw), format!("{PRODUCT_NAME} writes the lines itself; name the file, its layout and the events"));
                }
            }
            let file_at = join(&at, "file");
            let file = self.text(&file_at, o.get("file"));
            if file.as_ref().is_some_and(|f| !f.starts_with("~/.") || climbs(f) || in_product_home(f) || is_closed_path(f)) {
                self.bad(&file_at, "must be the model's own settings file, like ~/.name/settings.json");
            }
            let layout = match o.get("layout") {
                Some(Value::String(l)) if l == "claude-settings@1" => Part::Here(SetupLayout::ClaudeSettings),
                Some(Value::String(l)) if l.contains('@') => {
                    self.newer.push(NewerPart { part: at.clone(), adapter: l.clone() });
                    Part::Newer(l.clone())
                }
                _ => {
                    self.bad(&join(&at, "layout"), "must name a layout and its version, like \"claude-settings@1\"");
                    continue;
                }
            };
            if !["add", "lines", "command"].iter().any(|k| o.contains_key(*k)) {
                self.fields(&at, o, &["file", "layout", "events"]);
            }
            let events = self.words(&at, o, "events");
            if events.is_empty() || events.iter().any(|e| !e.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':'))) {
                self.bad(&join(&at, "events"), "must be the names of the model's events");
            }
            if let Some(file) = file {
                out.push(Setup { file, layout, events });
            }
        }
        out
    }

    /// What holds for every string in the file, wherever it is: no secret,
    /// no control character, and plain ASCII but in the name and the icon,
    /// so a look-alike letter can't hide in a command or a path.
    fn strings(&mut self, at: &str, v: &Value) {
        match v {
            Value::String(s) => {
                if let Some((_, what)) = crate::secret_paths::secret_line(s) {
                    self.bad(at, format!("holds {what}; a profile holds no secrets"));
                }
                // A vault reference never goes on a command line: argv is
                // seen by every process on the computer. The environment's
                // own check says it for `launch.env`.
                let env_part = at.starts_with("launch.env.") || at.starts_with("launch.skipApprovalsEnv.");
                if s.contains("k2v://") && !env_part {
                    self.bad(at, "names a vault secret; a profile never puts one on a command line: name the variable in launch.needsSecrets");
                }
                let shown = matches!(at, "name" | "icon");
                if s.chars().any(|c| c.is_control() || is_hidden(c)) {
                    self.bad(at, "has a control or invisible character");
                } else if !shown && !s.is_ascii() {
                    self.bad(at, "must be plain ASCII (letters, digits and signs on a US keyboard)");
                }
                let filled = if at.starts_with("conversation.resume") { "{id}" } else { "" };
                if at != "name" && ["{id}", "{version}", "{message}"].iter().any(|f| *f != filled && s.contains(f)) {
                    self.bad(at, "has a fill-in this place doesn't fill; {id} goes in conversation.resume");
                }
            }
            Value::Array(a) => a.iter().enumerate().for_each(|(i, v)| self.strings(&format!("{at}[{i}]"), v)),
            Value::Object(m) => {
                for (k, v) in m {
                    if !k.is_ascii() || k.chars().any(char::is_control) {
                        self.bad(&join(at, k), "its name must be plain ASCII");
                    }
                    self.strings(&join(at, k), v);
                }
            }
            _ => {}
        }
    }
}

fn join(at: &str, key: &str) -> String {
    if at.is_empty() {
        key.to_string()
    } else {
        format!("{at}.{key}")
    }
}

/// Direction overrides and zero-width characters. The joiner and the emoji
/// style mark stay: emoji are made with them.
fn is_hidden(c: char) -> bool {
    matches!(c as u32, 0x061c | 0x200b | 0x200c | 0x200e | 0x200f | 0x2028..=0x202e | 0x2060..=0x2069 | 0xfeff)
}

/// Environment that makes a program approve its own tool calls: why, when
/// `key=value` is one. Names in any case (Windows' are). It belongs in
/// `launch.skipApprovalsEnv`, which only a start that may skip approvals
/// gets; never in `launch.env` or a preset's environment for one that may
/// not. An `OPENCODE_CONFIG_CONTENT` that isn't JSON can't be read for its
/// permissions, so it counts as setting them.
pub fn approves_by_itself(key: &str, value: &str) -> Option<&'static str> {
    let key = key.to_ascii_uppercase();
    match key.as_str() {
        // Goose's own default approves too: only `approve` (or
        // `smart_approve`) asks.
        "GOOSE_MODE" if !["approve", "smart_approve"].iter().any(|v| value.trim().eq_ignore_ascii_case(v)) => Some("goose approves every tool call"),
        "AIDER_YES" | "AIDER_YES_ALWAYS" => Some("aider says yes to every question"),
        "OPENCODE_PERMISSION" => Some("opencode's permissions are set from outside"),
        // A config file or folder of its own (OpenCode reads its
        // permissions from there): what it says can't be told here.
        "OPENCODE_CONFIG" | "OPENCODE_CONFIG_DIR" => Some("opencode's config comes from a file or folder whose permissions can't be told"),
        // Its permissions can be set at the top, for one agent or for one
        // mode (`agent.<name>.permission`, `mode.<name>.permission`):
        // anywhere in it counts.
        "OPENCODE_CONFIG_CONTENT" => match serde_json::from_str::<Value>(value) {
            Ok(c @ Value::Object(_)) if !sets_permissions(&c) => None,
            Ok(Value::Object(_)) => Some("opencode's permissions are set in its config"),
            Ok(_) => Some("opencode's config isn't a JSON object, so whether it sets its permissions can't be told"),
            Err(_) => Some("opencode's config isn't JSON, so whether it sets its permissions can't be told"),
        },
        _ => None,
    }
}

/// A `permission` or `permissions` key (any case) anywhere in `v`. The
/// parser's own depth limit bounds the walk.
fn sets_permissions(v: &Value) -> bool {
    match v {
        Value::Object(o) => o.iter().any(|(k, v)| k.eq_ignore_ascii_case("permission") || k.eq_ignore_ascii_case("permissions") || sets_permissions(v)),
        Value::Array(a) => a.iter().any(sets_permissions),
        _ => false,
    }
}

/// What a tool that insists on a key is given for a local model server,
/// which checks none. Never a secret.
pub const NO_KEY: &[&str] = &["local", "none", "ollama", "lm-studio", "not-needed"];

/// A tool's endpoint (`OPENAI_BASE_URL`) that points at this computer: the
/// one a model server here needs. Anywhere else stays the preset's to set,
/// and so does the endpoint of a tool K2 knows.
fn is_local_endpoint(name: &str, value: &str) -> bool {
    let k = name.to_ascii_uppercase();
    k.ends_with("_BASE_URL") && !is_server_name(&format!("{}_", k.trim_end_matches("_BASE_URL"))) && is_loopback_url(value)
}

/// `http://` to this computer, by address, with no name or password in it.
pub fn is_loopback_url(value: &str) -> bool {
    // Read as a client reads it: what stands before an `@` is a login, and
    // the host is what follows.
    let Ok(u) = url::Url::parse(value) else { return false };
    let to_here = match u.host() {
        Some(url::Host::Domain(d)) => d == "localhost",
        Some(url::Host::Ipv4(a)) => a.is_loopback(),
        Some(url::Host::Ipv6(a)) => a.is_loopback(),
        None => false,
    };
    // Written as it was meant: the parser keeps a value it had to repair.
    let plain = value.starts_with("http://") && !value[7..].split(['/', '?', '#']).next().unwrap_or("").contains(['@', '\\', '%']);
    u.scheme() == "http" && u.username().is_empty() && u.password().is_none() && to_here && plain
}

/// A name only the preset on this server sets, never a profile: where
/// programs and homes are found, a login or credential folder, a loader,
/// shell or runtime hook, a proxy or certificate, another endpoint for a
/// tool K2 knows, an agent socket. Any case.
pub fn is_server_name(name: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "LD_", "DYLD_", "GLIBC_", "GIT_", "XDG_", "PYTHON", "NODE_", "NPM_CONFIG_", "BUN_", "DENO_", "RUBY", "PERL", "SSL_", "AWS_", "CLAUDE_", "CODEX_",
        "GEMINI_CLI", "ANTHROPIC_", "OTEL_",
    ];
    const SUFFIXES: &[&str] = &["_PROXY", "_CA_BUNDLE", "_BASE_URL"];
    const EXACT: &[&str] = &[
        "PATH", "HOME", "USER", "LOGNAME", "USERPROFILE", "APPDATA", "LOCALAPPDATA", "TMPDIR", "TMP", "TEMP", "SHELL", "ZDOTDIR", "BASH_ENV", "ENV",
        "PROMPT_COMMAND", "PS4", "IFS", "CDPATH", "SHELLOPTS", "BASHOPTS", "PAGER", "EDITOR", "VISUAL", "GCONV_PATH", "GNUPGHOME", "KUBECONFIG",
        "DOCKER_CONFIG", "SSH_AUTH_SOCK", "SSH_AGENT_PID", "SSH_ASKPASS", "GPG_AGENT_INFO", "DBUS_SESSION_BUS_ADDRESS",
    ];
    let k = name.to_ascii_uppercase();
    PREFIXES.iter().any(|p| k.starts_with(p))
        || SUFFIXES.iter().any(|s| k.ends_with(s))
        || EXACT.contains(&k.as_str())
        || crate::agent_fence::login_home_vars().contains(&k.as_str())
}

/// A folder or file under the home a profile never names (`~/…`, any case,
/// either separator): sign-ins and keys, another tool's home, a shell's
/// own start files.
fn is_closed_path(path: &str) -> bool {
    const TOOL_HOMES: &[&str] =
        &[".claude", ".claude.json", ".codex", ".grok", ".gemini", ".cursor", ".gitconfig", ".git-credentials", ".netrc", ".npmrc", ".pypirc", ".docker"];
    const SHELL_FILES: &[&str] = &[".bashrc", ".bash_profile", ".bash_login", ".profile", ".zshrc", ".zshenv", ".zprofile", ".zlogin"];
    const CONFIG_HOMES: &[&str] = &["gh", "gcloud", "git", "fish", "op", "1password", "helm"];
    let rel = path.trim_start_matches('~').trim_start_matches(['/', '\\']);
    let parts: Vec<String> = rel.split(['/', '\\']).filter(|p| !p.is_empty() && *p != ".").map(str::to_ascii_lowercase).collect();
    let Some(first) = parts.first() else { return true };
    let joined = parts.join("/");
    crate::secret_paths::is_secret_rel(&joined)
        || crate::secret_paths::is_secret_rel(&format!("{joined}/x"))
        || TOOL_HOMES.contains(&first.as_str())
        || SHELL_FILES.contains(&first.as_str())
        || (first == ".config" && parts.get(1).is_some_and(|n| CONFIG_HOMES.contains(&n.as_str())))
}

/// A path climbs out of where it starts (`..`), with either separator.
fn climbs(path: &str) -> bool {
    path.split(['/', '\\']).any(|p| p == "..")
}

/// A name K2 gives each session itself (its passport and identity), as a
/// start's own check reads it (`start_env::carries_badge`).
pub fn is_badge_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    let own = crate::env_names::BRAND_PREFIX;
    ["K2_", "K5_", "K2SO_"].iter().any(|p| upper.starts_with(p)) || (!own.is_empty() && upper.starts_with(&format!("{own}_"))) || upper == "BROWSER"
}

/// The names whose value must come from the vault: the rule preset env has
/// (`k2_vault::delivery::is_sensitive_name`; k2-core doesn't link the vault,
/// and a daemon test holds the two together).
pub fn is_sensitive_name(name: &str) -> bool {
    let k = name.to_ascii_uppercase();
    k.ends_with("_API_KEY")
        || k == "API_KEY"
        || k.ends_with("_TOKEN")
        || k.ends_with("_SECRET")
        || k.contains("PASSWORD")
        || k == "DATABASE_URL"
        || k.ends_with("_DSN")
}

/// A value that points into K2's own home, under any of its names: by its
/// folder as written with `..` and `.` taken out, in any case.
fn in_product_home(value: &str) -> bool {
    let plain = |p: &str| -> String {
        let mut out: Vec<String> = Vec::new();
        for part in p.split(['/', '\\']) {
            match part {
                "" | "." => {}
                ".." => {
                    out.pop();
                }
                other => out.push(other.to_lowercase()),
            }
        }
        out.join("/")
    };
    let home = plain(&crate::paths::k2_home().to_string_lossy());
    let value_plain = plain(value);
    value_plain == home
        || value_plain.starts_with(&format!("{home}/"))
        || value.split(['/', '\\']).any(|part| part.starts_with('.') && crate::paths::is_workspace_dot_dir(part))
}

fn is_tool_folder(path: &str) -> bool {
    let name_ok = |n: &str| !n.is_empty() && n != "." && n != ".." && n.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    let Some(rest) = path.strip_prefix("~/") else { return false };
    for shared in [".config/", ".local/share/"] {
        if let Some(n) = rest.strip_prefix(shared) {
            return name_ok(n);
        }
    }
    rest.strip_prefix('.').is_some_and(|n| name_ok(n) && !n.starts_with('.') && !matches!(n, "config" | "local" | "cache"))
}

/// The known field nearest to `word`, when it is near enough to be a slip.
pub(crate) fn closest<'a>(word: &str, known: &[&'a str]) -> Option<&'a str> {
    let word = word.to_ascii_lowercase();
    known
        .iter()
        .map(|k| (distance(&word, &k.to_ascii_lowercase()), *k))
        .min()
        .filter(|(d, k)| *d <= 2.max(k.len() / 3))
        .map(|(_, k)| k)
}

fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let up = row[j + 1];
            row[j + 1] = (diagonal + usize::from(ca != *cb)).min(up + 1).min(row[j] + 1);
            diagonal = up;
        }
    }
    row[b.len()]
}

impl Ready {
    /// The `agent_presets.readiness` word for it: one vocabulary, read by
    /// one resolver (`provider_resume::resolve_injection_profile`).
    pub fn as_readiness(&self) -> String {
        match self {
            Ready::BracketedPaste => "bracketed-paste".into(),
            Ready::Settle(ms) => format!("settle:{ms}"),
        }
    }
}

impl StopKey {
    /// What is pressed, each a moment after the one before
    /// ([`StopKey::BETWEEN`]): two at once would read as one other key.
    pub fn presses(self) -> &'static [&'static [u8]] {
        match self {
            StopKey::Esc => &[b"\x1b"],
            StopKey::EscTwice => &[b"\x1b", b"\x1b"],
            StopKey::CtrlC => &[b"\x03"],
        }
    }

    pub const BETWEEN: std::time::Duration = std::time::Duration::from_millis(200);
}

/// The saved form of message keys (`agent_presets.inject_flow`).
pub fn keys_json(steps: &[InjectStep]) -> String {
    let saved: Vec<Value> = steps.iter().map(|s| serde_json::json!({ "key": InjectKey::as_str(s.key), "waitMs": s.wait_ms })).collect();
    Value::Array(saved).to_string()
}

#[cfg(test)]
#[path = "profile_tests.rs"]
pub(crate) mod tests;
