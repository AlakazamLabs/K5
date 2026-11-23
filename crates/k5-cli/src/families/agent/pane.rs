//! `k5 llm pane [<provider> [on|off]] [--json]` and
//! `k5 agent pane <workspace> [on|off|inherit] [--json]`, the agent pane's
//! switches (Beta, S8a), as the shell CLI's `cmd_llm_pane` and
//! `cmd_agent_pane` answer them (`cli/src/pane.sh`).
//!
//! What runs, in the shell's order:
//!
//! 1. The settings ([`crate::daemon`]), a re-minted passport taken at once,
//!    and the two gates ([`crate::prelude`]).
//! 2. Both are `id` tools (`llm` is `llm-accounts`; `agent pane` is
//!    `agent-harness`, [`crate::tools`]), so with `HOOK_SOCK` set: the
//!    stale-passport or require-passport lines, exit 3
//!    ([`crate::prelude::id_tool`]).
//! 3. The words ([`parse`]): `--json` anywhere; any other flag, an empty
//!    word, a word too many, a value that isn't one the verb takes, or
//!    `agent pane` with no workspace is the usage line
//!    (`{"error":"usage","hint":"usage: k2 <verb's usage>"}`) on stderr,
//!    exit 2, with nothing sent.
//! 4. One `cli_request` (a read) or `cli_request_post` (a set) over TCP,
//!    on the left of a pipe into the shell's Python
//!    ([`crate::families::request_piped_tcp`], [`crate::families::request_post_piped_tcp`]):
//!    `GET /cli/pane/support [provider=<p>]`,
//!    `POST /cli/pane/provider provider=<p>&pane=<v>`,
//!    `GET /cli/pane/workspace workspace=<ws>`,
//!    `POST /cli/pane/workspace workspace=<ws>&pane=<v>`.
//! 5. The Python (`_pane_read`, [`reader`]): it never raises. An answer it
//!    can't read (not UTF-8, not JSON, not an object, not the shape the
//!    form needs) is [`UNUSABLE`], exit 1. An error is
//!    `{"error":<code>,"hint":<hint>}` on stderr: `not_found` and
//!    `ambiguous_workspace` exit 4, `usage` 2, a refusal 3 ([`REFUSALS`]),
//!    anything else 1. `--json` prints the answer as it came. Else the
//!    lines: `grok: off (not supported yet)`; a set's `saved` or
//!    `nothing changed (already so)` first; a workspace's
//!    `sales: off (inherit: the grok default)`.
//! 6. The EXIT trap's lines, with the pipeline's code (`set -o pipefail`).
//!
//! The shell answers these itself ([`run`] returns `None`): `-h`,
//! `--help` ([`crate::front`]) and the word `help` anywhere, a `--`, a
//! word that is not UTF-8, `HOOK_SOCK` set with a `CODEX_` variable
//! exported, a port that is set but is no port curl takes, and a `python3`
//! the binary can't tell. Every other form of `llm` and `agent` is the
//! shell's (the route table's verb rows send only `pane` here).
//!
//! What Python prints with `encode("utf-8", "replace")` is what this
//! prints: half of a surrogate pair in a name is `?`.

use crate::families::{curl_port, get, pipefail, request_piped_tcp, request_post_piped_tcp, Shown};
use crate::daemon::{self, Settings};
use crate::exit::Exit;
use crate::out::json::{self, Options, Text, Value};
use crate::out;
use crate::passport;
use crate::prelude::{self, Closing};
use crate::python;
use crate::transport::encode::quote;
use std::ffi::OsString;
use std::path::Path;

/// The support list and one provider's row.
pub const SUPPORT: &str = "/cli/pane/support";
/// The server's switch.
pub const PROVIDER: &str = "/cli/pane/provider";
/// A workspace's override.
pub const WORKSPACE: &str = "/cli/pane/workspace";
/// The Python's line for an answer it can't read: exit 1.
pub const UNUSABLE: &str = "Error: the daemon gave no usable answer\n";
/// The codes that are a refusal: exit 3.
pub const REFUSALS: [&str; 10] = [
    "pane_unsupported",
    "pane_needs_person",
    "pane_needs_owner_or_admin",
    "not_connected",
    "admin_only",
    "wrong_credential",
    "invalid_token",
    "role_required",
    "forbidden",
    "owner_only",
];

/// Which verb.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Noun {
    /// `llm pane`.
    Llm,
    /// `agent pane`.
    Agent,
}

impl Noun {
    /// The first word.
    pub fn of(word: &str) -> Option<Noun> {
        match word {
            "llm" => Some(Noun::Llm),
            "agent" => Some(Noun::Agent),
            _ => None,
        }
    }

    /// The tool `_cli_tool_id_for_verb` names for `<noun> pane`.
    pub fn tool(self) -> &'static str {
        crate::tools::tool_id(self.word(), "pane")
    }

    fn word(self) -> &'static str {
        match self {
            Noun::Llm => "llm",
            Noun::Agent => "agent",
        }
    }

    /// The usage after the command's name.
    pub fn usage(self) -> &'static str {
        match self {
            Noun::Llm => "llm pane [<provider> [on|off]] [--json]",
            Noun::Agent => "agent pane <workspace> [on|off|inherit] [--json]",
        }
    }

    /// `_pane_usage_error`'s line.
    pub fn usage_line(self) -> String {
        format!(
            "{{\"error\":\"usage\",\"hint\":\"usage: {} {}\"}}\n",
            k2_client::cli_name!(),
            self.usage()
        )
    }
}

/// What the words ask for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Form {
    /// `llm pane`: every provider.
    List,
    /// `llm pane <provider>`.
    One(String),
    /// `llm pane <provider> on|off`.
    SetProvider(String, &'static str),
    /// `agent pane <workspace>`.
    Show(String),
    /// `agent pane <workspace> on|off|inherit`.
    SetWorkspace(String, &'static str),
}

/// The words after `pane`: the form and `--json`, or the usage line
/// (`Err`). `None`: the shell's (help, `--`).
pub fn parse(noun: Noun, words: &[&str]) -> Option<Result<(Form, bool), ()>> {
    if words.iter().any(|w| matches!(*w, "-h" | "--help" | "help" | "--")) {
        return None;
    }
    let mut json = false;
    let mut positional: Vec<&str> = Vec::new();
    for w in words {
        match *w {
            "--json" => json = true,
            w if w.starts_with('-') => return Some(Err(())),
            w if w.is_empty() && positional.is_empty() => return Some(Err(())),
            w => positional.push(w),
        }
    }
    let value = |v: &str, takes: &[&'static str]| takes.iter().copied().find(|t| *t == v);
    let form = match (noun, positional.as_slice()) {
        (Noun::Llm, []) => Form::List,
        (Noun::Llm, [p]) => Form::One(p.to_string()),
        (Noun::Llm, [p, v]) => match value(v, &["on", "off"]) {
            Some(v) => Form::SetProvider(p.to_string(), v),
            None => return Some(Err(())),
        },
        (Noun::Agent, [ws]) => Form::Show(ws.to_string()),
        (Noun::Agent, [ws, v]) => match value(v, &["on", "off", "inherit"]) {
            Some(v) => Form::SetWorkspace(ws.to_string(), v),
            None => return Some(Err(())),
        },
        _ => return Some(Err(())),
    };
    Some(Ok((form, json)))
}

/// `k5 llm pane ...` and `k5 agent pane ...`: `args` is the whole command
/// line after `argv[0]`. `None`: the shell CLI answers it (see the
/// module's notes).
pub fn run(args: &[OsString]) -> Option<Exit> {
    let hook_sock = crate::families::hook_sock();
    if hook_sock.is_some() && prelude::codex_env(std::env::vars_os().map(|(name, _)| name)) {
        return None;
    }
    let words: Vec<&str> = args
        .iter()
        .map(|a| a.to_str())
        .collect::<Option<_>>()?;
    let noun = Noun::of(words.first()?)?;
    if words.get(1) != Some(&"pane") {
        return None;
    }
    let ask = parse(noun, &words[2..])?;
    if !python::family_native(python::here()) {
        return None;
    }
    let settings = match daemon::current() {
        Ok(s) => s,
        Err(e) => {
            out::stderr_line(&format!("Error: {e}"));
            return Some(Exit::Error);
        }
    };
    if prelude::gate(&settings).is_none() {
        // A port curl won't take is the shell's.
        settings.port_text.as_deref().and_then(curl_port)?;
    }
    Some(run_with(args, noun, ask, hook_sock.as_deref(), settings))
}

fn run_with(
    args: &[OsString],
    noun: Noun,
    ask: Result<(Form, bool), ()>,
    hook_sock: Option<&Path>,
    mut settings: Settings,
) -> Exit {
    if let Some(gate) = prelude::gate(&settings) {
        return gate.stop();
    }
    let would_refuse = passport::current(args).would_refuse();
    if let Some(stop) = prelude::id_tool(&settings, hook_sock, would_refuse, noun.tool()) {
        return stop;
    }
    let Ok((form, as_json)) = ask else {
        let _ = out::write_flushed(&mut std::io::stderr().lock(), noun.usage_line().as_bytes());
        return Exit::Usage;
    };
    // `run` hands a port curl won't take to the shell.
    settings.port = settings.port_text.as_deref().and_then(curl_port);
    let mut client = match settings.client(would_refuse) {
        Ok(c) => c,
        Err(e) => {
            out::stderr_line(&format!("Error: {e}"));
            return Exit::Error;
        }
    };
    let mut closing = Closing::default();
    let (read, piped) = match &form {
        Form::List => (Read::List, request_piped_tcp(&mut client, &mut closing, SUPPORT, &[])),
        Form::One(p) => {
            let q = format!("provider={}", quote(p));
            (Read::One, request_piped_tcp(&mut client, &mut closing, SUPPORT, &[q.as_str()]))
        }
        Form::SetProvider(p, v) => {
            let q = format!("provider={}", quote(p));
            let pane = format!("pane={v}");
            (
                Read::Provider,
                request_post_piped_tcp(&mut client, &mut closing, PROVIDER, &[q.as_str(), pane.as_str()]),
            )
        }
        Form::Show(ws) => {
            let q = format!("workspace={}", quote(ws));
            (Read::Workspace, request_piped_tcp(&mut client, &mut closing, WORKSPACE, &[q.as_str()]))
        }
        Form::SetWorkspace(ws, v) => {
            let q = format!("workspace={}", quote(ws));
            let pane = format!("pane={v}");
            (
                Read::WorkspaceSet,
                request_post_piped_tcp(&mut client, &mut closing, WORKSPACE, &[q.as_str(), pane.as_str()]),
            )
        }
    };
    let exit = pipefail(piped.exit, reader(&piped.body, read, as_json).print());
    closing.flush(&mut client, exit);
    exit
}

/// `_pane_read`'s form (its first argument).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Read {
    List,
    One,
    Provider,
    Workspace,
    WorkspaceSet,
}

/// What Python's `encode("utf-8", "replace")` writes of a text: half of a
/// surrogate pair is `?`.
fn lossy(t: &Text) -> String {
    match t.as_str() {
        Some(s) => s.to_string(),
        None => t
            .code_points()
            .into_iter()
            .map(|c| char::from_u32(c).unwrap_or('?'))
            .collect(),
    }
}

/// `text(v)`: the value when it is a string.
fn text(v: Option<&Value>) -> Option<&Text> {
    match v {
        Some(Value::Str(t)) => Some(t),
        _ => None,
    }
}

/// `v is True`.
fn is_true(v: Option<&Value>) -> bool {
    matches!(v, Some(Value::Bool(true)))
}

/// Python's truth of a string: not empty.
fn nonempty(t: &Text) -> bool {
    !t.code_points().is_empty()
}

fn unusable() -> Shown {
    Shown::err(UNUSABLE, Exit::Error)
}

/// The shell's `_pane_read` on the answer it reads (see the module's notes).
pub fn reader(body: &[u8], read: Read, as_json: bool) -> Shown {
    let Ok(raw) = std::str::from_utf8(body) else {
        return unusable();
    };
    let Ok(Value::Object(d)) = json::parse(raw) else {
        return unusable();
    };
    if let Some(e) = get(&d, "error").filter(|e| **e != Value::Null) {
        let (code, hint) = match e {
            Value::Object(e) => (text(get(e, "code")), text(get(e, "hint"))),
            other => (
                text(Some(other)),
                text(get(&d, "hint")).or_else(|| text(get(&d, "message"))),
            ),
        };
        let code = code.cloned().unwrap_or_else(|| Text::from("error"));
        let hint = hint.cloned().unwrap_or_else(|| Text::from(""));
        let exit = match code.as_str() {
            Some("not_found" | "ambiguous_workspace") => Exit::NotFound,
            Some("usage") => Exit::Usage,
            Some(c) if REFUSALS.contains(&c) => Exit::Refused,
            _ => Exit::Error,
        };
        let line = Value::Object(vec![
            (Text::from("error"), Value::Str(code)),
            (Text::from("hint"), Value::Str(hint)),
        ]);
        let opts = Options {
            compact: true,
            ..Options::default()
        };
        let line = json::to_string(&line, &opts).unwrap_or_default();
        return Shown::err(format!("{line}\n"), exit);
    }
    if as_json {
        let mut s = raw.to_string();
        if !s.ends_with('\n') {
            s.push('\n');
        }
        return Shown::out(s);
    }
    let mut stdout = String::new();
    match read {
        Read::List => {
            let Some(Value::Array(rows)) = get(&d, "providers") else {
                return unusable();
            };
            for p in rows {
                if let Some(line) = row(p) {
                    stdout.push_str(&line);
                    stdout.push('\n');
                }
            }
        }
        Read::One | Read::Provider => {
            let whole = Value::Object(d.clone());
            let Some(line) = row(&whole) else {
                return unusable();
            };
            if read == Read::Provider {
                let name = text(get(&d, "provider")).map(lossy).unwrap_or_default();
                stdout.push_str(&saved(&d, &name));
            }
            stdout.push_str(&line);
            stdout.push('\n');
        }
        Read::Workspace | Read::WorkspaceSet => {
            let Some(ws) = text(get(&d, "workspace")).map(lossy) else {
                return unusable();
            };
            let provider = text(get(&d, "provider")).filter(|t| nonempty(t)).map(lossy);
            let source = text(get(&d, "source")).and_then(Text::as_str);
            let why = match (source, &provider) {
                (Some("workspace"), _) => "this workspace".to_string(),
                (Some("provider"), Some(p)) => format!("inherit: the {p} default"),
                (Some("provider"), None) => "inherit".to_string(),
                (_, p) => {
                    let mut why = format!(
                        "not supported yet for {}",
                        p.as_deref().unwrap_or("this workspace's agent")
                    );
                    if let Some(Value::Bool(o)) = get(&d, "override") {
                        why.push_str(if *o { "; this workspace says on" } else { "; this workspace says off" });
                    }
                    why
                }
            };
            if read == Read::WorkspaceSet {
                stdout.push_str(&saved(&d, &ws));
            }
            let on = if is_true(get(&d, "effective")) { "on" } else { "off" };
            stdout.push_str(&format!("{ws}: {on} ({why})\n"));
        }
    }
    Shown::out(stdout)
}

/// `row(p)`: one provider's line, or `None` when `p` isn't an object with a
/// string `provider`.
fn row(p: &Value) -> Option<String> {
    let Value::Object(p) = p else {
        return None;
    };
    let name = lossy(text(get(p, "provider"))?);
    let mut line = format!("{name}: {}", if is_true(get(p, "pane")) { "on" } else { "off" });
    let note = text(get(p, "note")).filter(|t| nonempty(t));
    if !is_true(get(p, "supported")) {
        line.push_str(" (not supported yet)");
    } else if let Some(note) = note {
        line.push_str(&format!(" ({})", lossy(note)));
    }
    Some(line)
}

/// `saved(name)`: a set's first line.
fn saved(d: &[(Text, Value)], name: &str) -> String {
    let what = if is_true(get(d, "changed")) { "saved" } else { "nothing changed (already so)" };
    format!("{name}: {what}\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(body: &str, read: Read) -> Shown {
        reader(body.as_bytes(), read, false)
    }

    #[test]
    fn the_words() {
        let ok = |n, w: &[&str], f: Form, j| assert_eq!(parse(n, w), Some(Ok((f, j))), "{w:?}");
        ok(Noun::Llm, &[], Form::List, false);
        ok(Noun::Llm, &["--json"], Form::List, true);
        ok(Noun::Llm, &["grok"], Form::One("grok".into()), false);
        ok(Noun::Llm, &["grok", "--json", "off"], Form::SetProvider("grok".into(), "off"), true);
        ok(Noun::Agent, &["sales"], Form::Show("sales".into()), false);
        ok(Noun::Agent, &["sales", "inherit"], Form::SetWorkspace("sales".into(), "inherit"), false);
        for (n, w) in [
            (Noun::Llm, &["grok", "maybe"][..]),
            (Noun::Llm, &["grok", "on", "x"]),
            (Noun::Llm, &["--yes"]),
            (Noun::Llm, &[""]),
            (Noun::Llm, &["grok", "inherit"]),
            (Noun::Agent, &[]),
            (Noun::Agent, &["--json"]),
            (Noun::Agent, &["sales", "maybe"]),
            (Noun::Agent, &[""]),
            (Noun::Llm, &["grok", ""]),
            (Noun::Agent, &["sales", ""]),
            (Noun::Llm, &["grok", "on", ""]),
        ] {
            assert_eq!(parse(n, w), Some(Err(())), "{w:?}");
        }
        for w in [&["-h"][..], &["--help"], &["help"], &["grok", "help"], &["--", "x"]] {
            assert_eq!(parse(Noun::Llm, w), None, "{w:?}");
        }
    }

    #[test]
    fn the_usage_lines_and_tools() {
        let cli = k2_client::brand::CLI_NAME;
        assert_eq!(
            Noun::Llm.usage_line(),
            format!("{{\"error\":\"usage\",\"hint\":\"usage: {cli} llm pane [<provider> [on|off]] [--json]\"}}\n")
        );
        assert_eq!(Noun::Llm.tool(), "llm-accounts");
        assert_eq!(Noun::Agent.tool(), "agent-harness");
    }

    #[test]
    fn the_lines() {
        let list = r#"{"providers":[{"provider":"grok","pane":false,"supported":false,"note":null},{"provider":"claude","pane":true,"supported":true},3,{"provider":1},{"provider":"codex","pane":1,"supported":true,"note":"old"}]}"#;
        assert_eq!(
            shown(list, Read::List).stdout,
            "grok: off (not supported yet)\nclaude: on\ncodex: off (old)\n"
        );
        let set = r#"{"provider":"grok","pane":false,"supported":false,"changed":false}"#;
        assert_eq!(
            shown(set, Read::Provider).stdout,
            "grok: nothing changed (already so)\ngrok: off (not supported yet)\n"
        );
        let ws = r#"{"workspace":"sales","override":true,"effective":false,"source":"unsupported","provider":"grok"}"#;
        assert_eq!(
            shown(ws, Read::WorkspaceSet).stdout,
            "sales: nothing changed (already so)\nsales: off (not supported yet for grok; this workspace says on)\n"
        );
        let ws = r#"{"workspace":"s\ud800","effective":true,"source":"provider","provider":""}"#;
        assert_eq!(shown(ws, Read::Workspace).stdout, "s?: on (inherit)\n");
    }

    #[test]
    fn errors_and_what_cant_be_read() {
        let e = shown(r#"{"error":{"code":"not_found","hint":"providers: é"}}"#, Read::One);
        assert_eq!((e.stderr.as_str(), e.exit), ("{\"error\":\"not_found\",\"hint\":\"providers: \\u00e9\"}\n", Exit::NotFound));
        let e = shown(r#"{"error":"role_required","message":"needs admin"}"#, Read::List);
        assert_eq!((e.stderr.as_str(), e.exit), ("{\"error\":\"role_required\",\"hint\":\"needs admin\"}\n", Exit::Refused));
        let e = shown(r#"{"error":"POST required"}"#, Read::Provider);
        assert_eq!((e.stderr.as_str(), e.exit), ("{\"error\":\"POST required\",\"hint\":\"\"}\n", Exit::Error));
        let e = shown(r#"{"error":{"hint":3}}"#, Read::One);
        assert_eq!(e.stderr, "{\"error\":\"error\",\"hint\":\"\"}\n");
        for bad in ["", "nope", "[]", r#"{"providers":{}}"#, "\u{feff}{}"] {
            let e = shown(bad, Read::List);
            assert_eq!((e.stderr.as_str(), e.exit), (UNUSABLE, Exit::Error), "{bad:?}");
        }
        assert_eq!(reader(b"{\"a\":\xff}", Read::List, true).stderr, UNUSABLE);
        assert_eq!(shown(r#"{"provider":2}"#, Read::One).stderr, UNUSABLE);
        assert_eq!(shown(r#"{"error":null,"workspace":"w"}"#, Read::Workspace).stdout, "w: off (not supported yet for this workspace's agent)\n");
        assert_eq!(reader(br#"{"x":1}"#, Read::One, true).stdout, "{\"x\":1}\n", "--json: as it came");
    }
}
