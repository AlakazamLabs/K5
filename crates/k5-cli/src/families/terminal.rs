//! `k5 terminal spawn|write|read|engine`, as the shell CLI's `terminal)`
//! arm and `cmd_terminal_spawn` and `cmd_terminal_engine`
//! (`cli/src/commands-core.sh`), `cmd_terminal_write` and
//! `cmd_terminal_read` (`cli/src/daemon-install.sh`) answer them.
//!
//! What runs, in the shell's order:
//!
//! 1. The settings and the two gates ([`crate::prelude`]); `terminal` is
//!    the `sessions-spawn` tool, an `id` tool, so in a session
//!    ([`crate::prelude::id_tool`]) a gone socket with a refused passport
//!    and no passport at all each stop it (exit 3).
//! 2. No verb, or one the arm doesn't know: three usage lines, exit 1.
//! 3. `spawn`: its words (an unknown one is skipped); no `--command` is
//!    its usage line, exit 1. Then `resp=$(cli_request_post
//!    /cli/terminal/spawn …) || true`; an empty answer is `Error: terminal
//!    spawn returned no body`, exit 1; then `cli_print_or_fail "$resp"`
//!    (with no route named: only a daemon's error stops it) and
//!    `Terminal spawned: <title or command>`.
//! 4. `write <id|workspace> [--agent <name>] [--] <message…>`: a leading
//!    `--agent` with no word after it is `Error: --agent takes a value`,
//!    exit 2, after the session checks and with nothing sent; one bare
//!    `--` before the message is dropped. A session id
//!    (any line of the word a UUID) goes as it is; a name or an address
//!    without `--agent` goes as `workspace=`, and the server resolves it, as
//!    for `read`; with `--agent`,
//!    `resolve_write_session_id`: `/cli/workspace/resolve` for the path,
//!    `/cli/sessions/list-for-workspace` for its sessions (a v2 one first,
//!    the agent's when named), each read by the shell's Python with its
//!    errors thrown away. No session is one line, exit 1. Then
//!    `cli_send cli_request_post /cli/terminal/write` (the session's cell
//!    socket first) and `cli_print_or_fail`: a refusal is an error line,
//!    exit 1 (3 for a permission's). Handed to the shell: `--keys`,
//!    `--no-submit` or `--why` anywhere before a leading `--`.
//! 5. `read`: anything but a terminal's id ([`is_terminal_id`]) is
//!    [`super::read`]'s, which answers `k5 read` too. `read <id> [--lines N]`:
//!    `cli_request /cli/terminal/read` on the left
//!    of a pipe into the shell's Python, which prints `lines`; when that
//!    Python fails, the same request again, printed as it came.
//! 6. `engine [on|off]`: no word is `resp="$(cli_request
//!    /cli/terminal/engine)" || exit 1`, `on`/`off` the same with
//!    `cli_request_post /cli/terminal/engine/set on=true|false`; another
//!    word is its usage line, exit 2, nothing sent. Then `cli_print_or_fail
//!    "$resp" <the route asked> >/dev/null` (its error line, naming that
//!    route, and exit; the body itself never shown) and the Python's lines: [`ENGINE_NOT_IN_BUILD`]
//!    alone for `"available": false`, else `New terminal engine: on|off`
//!    (on only for `"on": true`) and [`ENGINE_NOTE`].
//! 7. The EXIT trap's lines ([`crate::prelude::Closing`]).
//!
//! A request with no answer: the transport's line and exit 1 where the
//! shell's main process made it (`spawn`, `write`'s last call, `read`'s
//! second); on the left of a pipe (`read`'s first) the line, then death by
//! SIGPIPE; inside `write`'s `$(… 2>/dev/null | python3 …)` nothing is
//! shown and the command dies of SIGPIPE ([`super::end_in_pipe`]).
//!
//! Handed to the shell, before anything is printed or sent: a word that is
//! not UTF-8, `-h` or `--help` before any bare `--` (the front's: each
//! verb prints its
//! usage and sends nothing), `HOOK_SOCK` set with a `CODEX_`
//! variable exported, a port curl won't take, a `python3` the binary
//! can't tell.
//!
//! A value-taking word with nothing after it (`spawn --title`, also
//! `--command`, `--agent` and `--cwd`; `read <id> --lines`) is
//! [`out::need_value`]'s line and exit 2 after the session checks,
//! nothing sent: the shell's
//! `_need_value` line, the same.
//!
//! `resolve_write_session_id` hands `--agent`'s value to its Python in
//! argv (`agent = sys.argv[1]`): the name is data, matched exactly as it
//! is, whatever quotes or backslashes it holds.

use super::workspace::print_or_fail;
use super::{curl_port, end_in_pipe, request_piped_tcp, without_nuls, Shown};
use crate::daemon::{self, Settings};
use crate::exit::Exit;
use crate::out::json::{self, Value};
use crate::out::{self, py};
use crate::passport;
use crate::prelude::{self, Closing};
use crate::python;
use crate::transport::encode::quote;
use crate::transport::{Call, Channel, Client, Error};
use k2_client::{cli_name, product_name};
use std::ffi::OsString;

/// The router arm's words: this family's row of [`crate::route::TABLE`].
pub const WORDS: &[&str] = &["terminal"];
/// Every form is the family's; a line with `-h` or `--help` before a bare
/// `--` is the front's (a help page, or the shell's).
pub const OWNER: crate::route::Owner = crate::route::Owner::Native;
/// No verb rows: every form is [`OWNER`]'s.
pub const VERBS: &[crate::route::Verb] = &[];

pub const TOOL: &str = "sessions-spawn";
pub const SPAWN: &str = "/cli/terminal/spawn";
pub const WRITE: &str = "/cli/terminal/write";
pub const READ: &str = "/cli/terminal/read";
pub const RESOLVE: &str = "/cli/workspace/resolve";
pub const SESSIONS: &str = "/cli/sessions/list-for-workspace";
/// The engine switch's read, and its change (POST only).
pub const ENGINE: &str = "/cli/terminal/engine";
pub const ENGINE_SET: &str = "/cli/terminal/engine/set";
/// The second line `engine` prints: the daemon's and the app's words.
pub const ENGINE_NOTE: &str = concat!("New terminals use the new engine; running ones keep theirs. ", product_name!(), " Agent sessions keep the current engine for now.");
/// `engine`'s one line from a build where kessel-term isn't wired in.
pub const ENGINE_NOT_IN_BUILD: &str = "New terminal engine: not in this build";

/// The arm's lines for no verb or an unknown one.
pub const USAGE: [&str; 3] = [
    concat!("Usage: ", cli_name!(), " terminal <spawn|write|read> ..."),
    "  read <workspace|agent/sidecar|id> [--lines N]",
    "  write <id|workspace> [--agent <name>] \"message\"",
];
pub const SPAWN_USAGE: &str = concat!(
    "Usage: ",
    cli_name!(),
    " terminal spawn --command \"...\" [--title \"...\"] [--agent <name>] [--wait] [--sandbox|--no-sandbox]"
);
pub const WRITE_USAGE: &str = concat!(
    "Usage: ",
    cli_name!(),
    " terminal write <terminal-id|workspace|agent/sidecar> [--agent <name>] [--keys <keys>] [--no-submit] [--why \"…\"] [--] \"message\""
);
pub const ENGINE_USAGE: &str = concat!("Usage: ", cli_name!(), " terminal engine [on|off]");

/// What the words ask for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    /// No verb or an unknown one.
    Usage,
    /// `read` of anything but a terminal's id: [`super::read`]'s.
    ReadNamed,
    Spawn {
        command: String,
        title: String,
        agent: String,
        cwd: String,
        wait: bool,
        sandbox: Option<bool>,
    },
    Write {
        target: String,
        agent: String,
        message: String,
    },
    Read {
        id: String,
        lines: String,
    },
    /// `engine`: `None` reads the switch, `Some(on)` sets it.
    Engine(Option<bool>),
    /// `engine` with a word that is neither `on` nor `off`.
    EngineUsage,
    /// A value-taking word with nothing after it (the word as typed).
    NeedsValue(String),
    /// `write <target> --agent` with no word after it.
    AgentNoValue,
}

/// `cmd_terminal_write`'s line for `--agent` with no word after it.
pub const AGENT_NO_VALUE: &str = "Error: --agent takes a value";

/// The words after `terminal`.
pub fn parse(words: &[&str]) -> Option<Ask> {
    let verb = words.first().copied().unwrap_or("");
    let rest = words.get(1..).unwrap_or_default();
    match verb {
        "spawn" => {
            let (mut command, mut title, mut agent, mut cwd) =
                (String::new(), String::new(), String::new(), String::new());
            let (mut wait, mut sandbox) = (false, None);
            let mut i = 0;
            while let Some(&w) = rest.get(i) {
                match w {
                    "--title" | "--command" | "--agent" | "--cwd" => {
                        let Some(v) = rest.get(i + 1) else {
                            return Some(Ask::NeedsValue(w.to_string()));
                        };
                        let v = (*v).to_string();
                        match w {
                            "--title" => title = v,
                            "--command" => command = v,
                            "--agent" => agent = v,
                            _ => cwd = v,
                        }
                        i += 1;
                    }
                    "--wait" => wait = true,
                    "--sandbox" => sandbox = Some(true),
                    "--no-sandbox" => sandbox = Some(false),
                    _ => {}
                }
                i += 1;
            }
            Some(Ask::Spawn {
                command,
                title,
                agent,
                cwd,
                wait,
                sandbox,
            })
        }
        "write" => {
            let target = rest.first().copied().unwrap_or("").to_string();
            let mut more = rest.get(1..).unwrap_or_default();
            let mut agent = String::new();
            // A leading `--agent` takes the next word, whatever it is;
            // with none it is a usage error. Then one bare `--` before
            // the message is dropped.
            if more.first() == Some(&"--agent") {
                let Some(v) = more.get(1) else {
                    return Some(Ask::AgentNoValue);
                };
                agent = (*v).to_string();
                more = &more[2..];
            }
            // Keys, no Enter or a reason before or after the message: the
            // shell's.
            let flagged = more.first() != Some(&"--") && more.iter().any(|w| matches!(*w, "--keys" | "--no-submit" | "--why"));
            if flagged {
                return None;
            }
            if more.first() == Some(&"--") {
                more = &more[1..];
            }
            Some(Ask::Write {
                target,
                agent,
                message: more.join(" "),
            })
        }
        "read" => {
            let id = rest.first().copied().unwrap_or("").to_string();
            if !is_terminal_id(&id) {
                return Some(Ask::ReadNamed);
            }
            let mut lines = "50".to_string();
            let more = rest.get(1..).unwrap_or_default();
            let mut i = 0;
            while let Some(&w) = more.get(i) {
                if w == "--lines" {
                    let Some(v) = more.get(i + 1) else {
                        return Some(Ask::NeedsValue(w.to_string()));
                    };
                    lines = (*v).to_string();
                    i += 1;
                }
                i += 1;
            }
            Some(Ask::Read { id, lines })
        }
        // `case "${1:-}"`: an empty word is no word.
        "engine" => Some(match rest.first().copied() {
            None | Some("") => Ask::Engine(None),
            Some("on") => Ask::Engine(Some(true)),
            Some("off") => Ask::Engine(Some(false)),
            Some(_) => Ask::EngineUsage,
        }),
        _ => Some(Ask::Usage),
    }
}

/// `k5 terminal ...`: `args` is the whole command line after `argv[0]`.
/// `None`: the shell CLI answers it (see the module's notes).
pub fn run(args: &[OsString]) -> Option<Exit> {
    let hook_sock = super::hook_sock();
    if hook_sock.is_some() && prelude::codex_env(std::env::vars_os().map(|(name, _)| name)) {
        return None;
    }
    let words: Vec<&str> = args
        .iter()
        .skip(1)
        .map(|a| a.to_str())
        .collect::<Option<_>>()?;
    // `_wants_help "$@"` stops at a bare `--`: after it `write` sends the
    // words as the message.
    if crate::dashdash::wants_help(&words) {
        return None;
    }
    let ask = parse(&words)?;
    if ask == Ask::ReadNamed {
        return super::read::run_as(&super::read::TERMINAL, args);
    }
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
    if let Some(gate) = prelude::gate(&settings) {
        return Some(gate.stop());
    }
    curl_port(settings.port_text.as_deref()?)?;
    let would_refuse = passport::current(args).would_refuse();
    if let Some(stop) = prelude::id_tool(&settings, hook_sock.as_deref(), would_refuse, TOOL) {
        return Some(stop);
    }
    Some(run_ask(ask, settings, would_refuse))
}

fn run_ask(ask: Ask, mut settings: Settings, would_refuse: bool) -> Exit {
    if ask == Ask::Usage {
        for l in USAGE {
            out::stderr_line(l);
        }
        return Exit::Error;
    }
    if let Ask::NeedsValue(flag) = &ask {
        return out::stop_need_value(flag);
    }
    if ask == Ask::AgentNoValue {
        out::stderr_line(AGENT_NO_VALUE);
        return Exit::Usage;
    }
    if ask == Ask::EngineUsage {
        out::stderr_line(ENGINE_USAGE);
        return Exit::Usage;
    }
    settings.port = settings.port_text.as_deref().and_then(curl_port);
    let mut client = match settings.client(would_refuse) {
        Ok(c) => c,
        Err(e) => {
            out::stderr_line(&format!("Error: {e}"));
            return Exit::Error;
        }
    };
    let mut closing = Closing::default();
    let exit = match ask {
        Ask::Usage | Ask::ReadNamed | Ask::NeedsValue(_) | Ask::AgentNoValue | Ask::EngineUsage => Exit::Error,
        Ask::Spawn {
            command,
            title,
            agent,
            cwd,
            wait,
            sandbox,
        } => {
            if command.is_empty() {
                out::stderr_line(SPAWN_USAGE);
                return Exit::Error;
            }
            let mut params = format!("command={}", quote(&command));
            for (k, v) in [("title", &title), ("agent", &agent), ("cwd", &cwd)] {
                if !v.is_empty() {
                    params.push_str(&format!("&{k}={}", quote(v)));
                }
            }
            if wait {
                params.push_str("&wait=1");
            }
            if let Some(s) = sandbox {
                params.push_str(&format!("&sandbox={s}"));
            }
            spawn(
                &mut client,
                &mut closing,
                &params,
                if title.is_empty() { &command } else { &title },
            )
        }
        Ask::Write {
            target,
            agent,
            message,
        } => {
            if target.is_empty() || message.is_empty() {
                out::stderr_line(WRITE_USAGE);
                return Exit::Error;
            }
            write(&mut client, &mut closing, &target, &agent, &message)
        }
        Ask::Read { id, lines } => {
            read(&mut client, &mut closing, &id, &lines)
        }
        Ask::Engine(on) => engine(&mut client, &mut closing, on),
    };
    closing.flush(&mut client, exit);
    exit
}

fn spawn(client: &mut Client, closing: &mut Closing, params: &str, shown: &str) -> Exit {
    let passport = client.passport().is_some();
    let resp = match client.call(Channel::Tcp, SPAWN, Call::RequestPost(&[params])) {
        Ok(r) => {
            closing.answer(&r, passport);
            super::connections::held(&r.body)
        }
        Err(Error::NoAnswer(n)) => {
            out::stderr_line(&n.to_string());
            return Exit::Error;
        }
        Err(_) => Vec::new(),
    };
    if resp.is_empty() {
        out::stderr_line("Error: terminal spawn returned no body");
        return Exit::Error;
    }
    let exit = shown_or_failed(&resp);
    if exit != Exit::Ok {
        return exit;
    }
    Shown::out(format!("Terminal spawned: {shown}\n")).print()
}

/// `cli_print_or_fail "$resp"`: with no route named, an answer that is
/// not JSON, or not an object, prints as it came.
fn shown_or_failed(resp: &[u8]) -> Exit {
    if let Ok(Value::Object(_)) = json::parse(&String::from_utf8_lossy(resp)) {
        return print_or_fail(resp, "");
    }
    let mut bytes = resp.to_vec();
    bytes.push(b'\n');
    match out::write_flushed(&mut std::io::stdout().lock(), &bytes) {
        Ok(()) => Exit::Ok,
        Err(e) => out::after_stdout_error(&e),
    }
}

/// `engine`'s lines for the answer: [`ENGINE_NOT_IN_BUILD`] alone for
/// `d.get("available") is False`, else on only for `d.get("on") is True`
/// and [`ENGINE_NOTE`], then the server's `identityNote` when it is a
/// string that isn't empty.
pub fn engine_lines(resp: &[u8]) -> String {
    let pairs = match json::parse(&String::from_utf8_lossy(resp)) {
        Ok(Value::Object(pairs)) => pairs,
        _ => Vec::new(),
    };
    if super::get(&pairs, "available") == Some(&Value::Bool(false)) {
        return format!("{ENGINE_NOT_IN_BUILD}\n");
    }
    let on = super::get(&pairs, "on") == Some(&Value::Bool(true));
    let mut lines = format!("New terminal engine: {}\n{ENGINE_NOTE}\n", if on { "on" } else { "off" });
    // The server's word that its workspace terminals keep the current engine.
    if let Some(Value::Str(t)) = super::get(&pairs, "identityNote") {
        if let Some(n) = t.as_str().filter(|n| !n.is_empty()) {
            lines.push_str(n);
            lines.push('\n');
        }
    }
    lines
}

/// `cmd_terminal_engine`: the read or the change (`|| exit 1` when the
/// request fails), then `cli_print_or_fail` with its output thrown away,
/// then the two lines.
fn engine(client: &mut Client, closing: &mut Closing, on: Option<bool>) -> Exit {
    let passport = client.passport().is_some();
    let (endpoint, call) = match on {
        None => (ENGINE, Call::Request(&[])),
        Some(true) => (ENGINE_SET, Call::RequestPost(&["on=true"])),
        Some(false) => (ENGINE_SET, Call::RequestPost(&["on=false"])),
    };
    let resp = match client.call(Channel::Tcp, endpoint, call) {
        Ok(r) => {
            closing.answer(&r, passport);
            // `resp="$(…)"`: NULs and trailing newlines go.
            let mut body = without_nuls(&r.body);
            while body.last() == Some(&b'\n') {
                body.pop();
            }
            body
        }
        Err(Error::NoAnswer(n)) => {
            out::stderr_line(&n.to_string());
            return Exit::Error;
        }
        Err(_) => return Exit::Error,
    };
    if let super::workspace::Verdict::Error(err) = super::workspace::verdict(&resp, endpoint) {
        out::stderr_line(&format!("Error: {err}"));
        return super::workspace::refused_or(&resp, Exit::Error);
    }
    Shown::out(engine_lines(&resp)).print()
}

/// `printf '%s' "$target" | grep -qiE '^<uuid>$'`: a line of it is a UUID.
pub fn is_uuid(target: &str) -> bool {
    target.split('\n').any(|l| {
        let parts: Vec<&str> = l.split('-').collect();
        parts.len() == 5
            && [8, 4, 4, 4, 12]
                .iter()
                .zip(&parts)
                .all(|(n, p)| p.len() == *n && p.bytes().all(|b| b.is_ascii_hexdigit()))
    })
}

/// `_is_terminal_id`: a session id (8-4-4-4-12 hex digits), or one with an
/// agent after a single colon.
pub fn is_terminal_id(word: &str) -> bool {
    let Some((id, rest)) = word.split_at_checked(36) else { return false };
    !id.contains('\n') && is_uuid(id) && (rest.is_empty() || rest.strip_prefix(':').is_some_and(|a| !a.is_empty() && !a.starts_with(':')))
}

/// `$(cli_request … 2>/dev/null | python3 …)`: the answer's body as the
/// Python reads it, or the death the shell's no-answer path makes there
/// (nothing shown, SIGPIPE).
fn quiet_get(client: &mut Client, closing: &mut Closing, endpoint: &str, arg: &str) -> Vec<u8> {
    let passport = client.passport().is_some();
    match client.call(Channel::Tcp, endpoint, Call::Request(&[arg])) {
        Ok(r) => {
            closing.answer(&r, passport);
            without_nuls(&r.body)
        }
        Err(Error::NoAnswer(_)) => end_in_pipe(),
        Err(_) => Vec::new(),
    }
}

/// `print(x)` captured by `$(…)`: trailing newlines dropped.
fn captured(text: String) -> String {
    text.trim_end_matches('\n').to_string()
}

/// The first Python's `print(json.load(sys.stdin).get("path",""))`, or
/// nothing when it raised.
fn resolved_path(body: &[u8]) -> String {
    let text = String::from_utf8_lossy(body);
    match json::parse(&text) {
        Ok(Value::Object(pairs)) => match super::get(&pairs, "path") {
            Some(v) => captured(format!("{}\n", py::str_of(v))),
            None => String::new(),
        },
        _ => String::new(),
    }
}

/// The second Python: the session id of the first session in the pool
/// (a v2 one first, the agent's when one matches), or nothing when it
/// raised or found none.
fn session_id(body: &[u8], agent: &str) -> String {
    let text = String::from_utf8_lossy(body);
    let rows = match json::parse(&text) {
        Ok(Value::Array(rows)) => rows,
        _ => Vec::new(),
    };
    let field = |r: &Value, k: &str| -> Option<Value> {
        match r {
            Value::Object(p) => Some(super::get(p, k).cloned().unwrap_or(Value::Null)),
            _ => None,
        }
    };
    let mut v2 = Vec::new();
    for r in &rows {
        // `r.get` on what is not a dict raises: no id.
        let Some(is) = field(r, "isV2") else {
            return String::new();
        };
        if py::truthy(&is) {
            v2.push(r.clone());
        }
    }
    let mut pool = if v2.is_empty() { rows } else { v2 };
    if !agent.is_empty() {
        let want = super::s(agent);
        let mut matched = Vec::new();
        for r in &pool {
            let Some(a) = field(r, "agentName") else {
                return String::new();
            };
            if super::feedback::ask::py_eq(&a, &want) {
                matched.push(r.clone());
            }
        }
        if !matched.is_empty() {
            pool = matched;
        }
    }
    match pool.first() {
        None => captured("\n".into()),
        Some(r) => match r {
            Value::Object(p) => {
                let v = super::get(p, "sessionId").cloned().unwrap_or(super::s(""));
                captured(format!("{}\n", py::str_of(&v)))
            }
            _ => String::new(),
        },
    }
}

fn write(
    client: &mut Client,
    closing: &mut Closing,
    target: &str,
    agent: &str,
    message: &str,
) -> Exit {
    let to = if is_uuid(target) {
        format!("id={}", quote(target))
    } else if agent.is_empty() {
        format!("workspace={}", quote(target))
    } else {
        let body = quiet_get(client, closing, RESOLVE, &format!("q={}", quote(target)));
        let mut path = resolved_path(&body);
        if path.is_empty() {
            path = target.to_string();
        }
        let body = quiet_get(client, closing, SESSIONS, &format!("path={}", quote(&path)));
        let sid = session_id(&body, agent);
        if sid.is_empty() {
            out::stderr_line(&format!(
                "Error: no live session for workspace '{target}' agent '{agent}' \u{2014} it may be asleep (check '{} sessions live {target}')",
                k2_client::brand::CLI_NAME
            ));
            return Exit::Error;
        }
        format!("id={}", quote(&sid))
    };
    let q = format!("{to}&message={}", quote(message));
    let passport = client.passport().is_some();
    match client.send(WRITE, Call::RequestPost(&[q.as_str()])) {
        Ok(r) => {
            closing.answer(&r, passport);
            // `cli_print_or_fail "$resp"`: an answer that says the text
            // didn't go in is an error line and exit 1.
            shown_or_failed(&super::connections::held(&super::piped_body(&r)))
        }
        Err(e @ (Error::NoAnswer(_) | Error::MaybeApplied { .. } | Error::NoOwnerInSession { .. })) => {
            out::stderr_line(&e.to_string());
            Exit::Error
        }
        Err(e) => Exit::from_curl(e.curl_code()),
    }
}

/// A call whose answer the shell prints as it came (`printf '%s' "$out"`:
/// NULs dropped), its exit curl's.
fn printed(client: &mut Client, closing: &mut Closing, endpoint: &str, call: Call<'_>) -> Exit {
    let passport = client.passport().is_some();
    match client.call(Channel::Tcp, endpoint, call) {
        Ok(r) => {
            closing.answer(&r, passport);
            match out::write_flushed(&mut std::io::stdout().lock(), &without_nuls(&r.body)) {
                Ok(()) => Exit::Ok,
                Err(e) => out::after_stdout_error(&e),
            }
        }
        Err(Error::NoAnswer(n)) => {
            out::stderr_line(&n.to_string());
            Exit::Error
        }
        Err(e) => Exit::from_curl(e.curl_code()),
    }
}

/// `read`'s Python on what the call printed: the lines (and a capped
/// read's note on stderr), or `None` when it raised (it printed nothing
/// before).
fn read_lines(body: &[u8]) -> Option<Shown> {
    let text = String::from_utf8_lossy(body);
    let Ok(Value::Object(pairs)) = json::parse(&text) else {
        return None;
    };
    let lines = super::get(&pairs, "lines")
        .cloned()
        .unwrap_or(Value::Array(Vec::new()));
    let items = super::py_iter(&lines, 0).ok()?;
    let mut out = String::new();
    for l in items {
        out.push_str(&py::str_of(&l));
        out.push('\n');
    }
    let mut shown = Shown::out(out);
    // A `lines=` over the server's cap: its note, on stderr (fd 3) after
    // the lines.
    if let Some(note @ Value::Str(_)) = super::get(&pairs, "note") {
        shown.stderr = format!("{READ_NOTE}{}\n", py::str_of(note));
    }
    Some(shown)
}

/// What `read`'s Python puts before the server's note.
pub const READ_NOTE: &str = concat!(cli_name!(), " terminal read: ");

fn read(client: &mut Client, closing: &mut Closing, id: &str, lines: &str) -> Exit {
    let q = format!("id={}&lines={lines}", quote(id));
    let piped = request_piped_tcp(client, closing, READ, &[q.as_str()]);
    if let Some(lines) = read_lines(&piped.body) {
        let shown = lines.print();
        if shown != Exit::Ok {
            return shown;
        }
        return piped.exit;
    }
    printed(client, closing, READ, Call::Request(&[q.as_str()]))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A capped read: the lines, then the server's note on stderr.
    #[test]
    fn a_capped_read_s_note() {
        let shown = read_lines(br#"{"lines":["a"],"capped":{"asked":9000,"max":5000},"note":"n"}"#)
            .unwrap();
        assert_eq!(shown.stdout, "a\n");
        assert_eq!(shown.stderr, format!("{READ_NOTE}n\n"));
        assert_eq!(shown.exit, Exit::Ok);
        assert_eq!(
            read_lines(br#"{"lines":["a"],"note":1}"#).unwrap().stderr,
            ""
        );
        assert!(read_lines(br#"{"lines":3,"note":"n"}"#).is_none());
    }

    #[test]
    fn the_words() {
        assert_eq!(parse(&[]), Some(Ask::Usage));
        assert_eq!(parse(&["nope"]), Some(Ask::Usage));
        for flag in ["--title", "--command", "--agent", "--cwd"] {
            assert_eq!(
                parse(&["spawn", "--wait", flag]),
                Some(Ask::NeedsValue(flag.into()))
            );
        }
        assert_eq!(
            parse(&["read", ID, "--lines"]),
            Some(Ask::NeedsValue("--lines".into()))
        );
        const ID: &str = "123e4567-e89b-12d3-a456-426614174000";
        assert_eq!(parse(&["read", ID, "--x"]), Some(Ask::Read { id: ID.into(), lines: "50".into() }));
        for named in [&["read"][..], &["read", "bee"], &["read", "bee/2", "--lines"], &["read", "bee", "--session", ID]] {
            assert_eq!(parse(named), Some(Ask::ReadNamed), "{named:?}");
        }
        assert_eq!(parse(&["write", "ws", "--agent"]), Some(Ask::AgentNoValue));
        assert_eq!(
            parse(&["write", "ws", "--agent", "--", "hi"]),
            Some(Ask::Write {
                target: "ws".into(),
                agent: "--".into(),
                message: "hi".into()
            })
        );
        assert_eq!(
            parse(&["write", ID, "--", "-text", "--"]),
            Some(Ask::Write {
                target: ID.into(),
                agent: String::new(),
                message: "-text --".into()
            })
        );
        assert_eq!(
            parse(&["write", "ws", "--agent", "a", "--", "--", "x"]),
            Some(Ask::Write {
                target: "ws".into(),
                agent: "a".into(),
                message: "-- x".into()
            })
        );
        assert_eq!(
            parse(&["write", ID, "--"]),
            Some(Ask::Write {
                target: ID.into(),
                agent: String::new(),
                message: String::new()
            })
        );
        assert_eq!(
            parse(&["write", "ws", "--agent", "a", "hi", "there"]),
            Some(Ask::Write {
                target: "ws".into(),
                agent: "a".into(),
                message: "hi there".into()
            })
        );
        for shells in [
            &["write", ID, "--keys", "down,enter"][..],
            &["write", "bee/2", "--why", "its task", "1"],
            &["write", "ws", "--agent", "a", "--no-submit", "1"],
            &["write", ID, "--why", "its task", "yes"],
            &["write", ID, "1", "--why", "its task"],
        ] {
            assert_eq!(parse(shells), None, "{shells:?}: the shell's");
        }
        assert_eq!(
            parse(&["write", "bee/2", "1"]),
            Some(Ask::Write { target: "bee/2".into(), agent: String::new(), message: "1".into() })
        );
        assert_eq!(
            parse(&["write", ID, "--", "--why", "x"]),
            Some(Ask::Write { target: ID.into(), agent: String::new(), message: "--why x".into() })
        );
    }

    /// `cmd_terminal_write`'s `--agent` and `--` lines, as [`parse`]
    /// reads them.
    #[test]
    fn the_shell_s_write_lines() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../cli/src/daemon-install.sh");
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        let body = text
            .split_once("cmd_terminal_write() {\n")
            .expect("cmd_terminal_write")
            .1;
        let body = &body[..body.find("\n}\n").expect("its end")];
        for shell in [
            r#"if [ "${1:-}" = "--agent" ]; then"#,
            r#"[ $# -ge 2 ] || { echo "Error: --agent takes a value" >&2; exit 2; }"#,
            r#"agent="$2"; shift 2"#,
            r#"--) if [ ${#words[@]} -eq 0 ]; then shift; words=("$@"); break; fi; words+=("$1"); shift ;;"#,
            r#"local message="${words[*]-}""#,
        ] {
            assert!(
                body.contains(shell),
                "cmd_terminal_write no longer has {shell:?}"
            );
        }
        assert!(body.contains(&format!("echo \"{AGENT_NO_VALUE}\" >&2; exit 2;")));
    }

    #[test]
    fn the_engine_words_and_lines() {
        assert_eq!(parse(&["engine"]), Some(Ask::Engine(None)));
        assert_eq!(parse(&["engine", ""]), Some(Ask::Engine(None)));
        assert_eq!(parse(&["engine", "on"]), Some(Ask::Engine(Some(true))));
        assert_eq!(parse(&["engine", "off", "more"]), Some(Ask::Engine(Some(false))));
        assert_eq!(parse(&["engine", "yes"]), Some(Ask::EngineUsage));
        assert_eq!(parse(&["engine", "ON"]), Some(Ask::EngineUsage));
        assert_eq!(
            engine_lines(br#"{"on":true,"canChange":true}"#),
            format!("New terminal engine: on\n{ENGINE_NOTE}\n")
        );
        for off in [&br#"{"on":false}"#[..], br#"{"on":"true"}"#, br#"{"on":1}"#, b"{}", br#"{"available":0}"#] {
            assert_eq!(engine_lines(off), format!("New terminal engine: off\n{ENGINE_NOTE}\n"));
        }
        assert_eq!(engine_lines(br#"{"on":true,"available":false}"#), format!("{ENGINE_NOT_IN_BUILD}\n"));
        assert_eq!(engine_lines(br#"{"on":true,"available":true}"#), format!("New terminal engine: on\n{ENGINE_NOTE}\n"));
        assert_eq!(
            engine_lines(br#"{"on":true,"available":true,"identityNote":"Kept here."}"#),
            format!("New terminal engine: on\n{ENGINE_NOTE}\nKept here.\n")
        );
        for none in [&br#"{"on":false,"identityNote":null}"#[..], br#"{"on":false,"identityNote":""}"#, br#"{"on":false,"identityNote":1}"#] {
            assert_eq!(engine_lines(none), format!("New terminal engine: off\n{ENGINE_NOTE}\n"));
        }
    }

    /// `cmd_terminal_engine`'s lines, as this module says them.
    #[test]
    fn the_shell_s_engine_lines() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../cli/src/commands-core.sh");
        let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        let body = text.split_once("cmd_terminal_engine() {\n").expect("cmd_terminal_engine").1;
        let body = &body[..body.find("\n}\n").expect("its end")];
        for shell in [
            r#"local usage="Usage: k2 terminal engine [on|off]""#,
            r#"case "${1:-}" in"#,
            r#"local resp endpoint=/cli/terminal/engine"#,
            r#""") resp="$(cli_request "$endpoint")" || exit 1 ;;"#,
            r#"on) endpoint=/cli/terminal/engine/set; resp="$(cli_request_post "$endpoint" "on=true")" || exit 1 ;;"#,
            r#"off) endpoint=/cli/terminal/engine/set; resp="$(cli_request_post "$endpoint" "on=false")" || exit 1 ;;"#,
            r#"*) echo "$usage" >&2; exit 2 ;;"#,
            r#"cli_print_or_fail "$resp" "$endpoint" >/dev/null"#,
            r#"print("New terminal engine: %s" % ("on" if d.get("on") is True else "off"))"#,
        ] {
            assert!(body.contains(shell), "cmd_terminal_engine no longer has {shell:?}");
        }
        // The shell's words name K2; its build writes the brand's name.
        assert!(body.contains(&format!("print(\"{}\")", ENGINE_NOTE.replace(product_name!(), "K2"))), "the note");
        assert!(body.contains("n = d.get(\"identityNote\")\nif isinstance(n, str) and n:\n    print(n)'"), "the server's identity note");
        assert!(body.contains(r#"if d.get("available") is False:"#), "the build check");
        assert!(body.contains(&format!("print(\"{ENGINE_NOT_IN_BUILD}\")")), "the build's line");
        assert!(ENGINE_USAGE.ends_with(" terminal engine [on|off]"));
    }

    /// What `read` takes as an id; every other word is a name.
    #[test]
    fn a_terminal_s_id() {
        const ID: &str = "0123abcd-0000-4000-8000-ABCDEF012345";
        for id in [ID.to_string(), format!("{ID}:rev"), format!("{ID}:a:b")] {
            assert!(is_terminal_id(&id), "{id}");
        }
        for name in ["", "bee", "bee/2", &ID[1..], &format!("{ID}0"), &format!("{ID}:"), &format!("{ID}::box.example"), &format!("{ID}@box.example"), &format!("{ID}/2"), &format!("x\n{ID}"), &format!("{ID}\n"), &"é".repeat(18), &format!("{}é", &ID[..35])] {
            assert!(!is_terminal_id(name), "{name:?}");
        }
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../cli/src/daemon-install.sh");
        let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        assert!(text.contains("[[ \"$1\" =~ ^$hex{8}-$hex{4}-$hex{4}-$hex{4}-$hex{12}(:[^:].*)?$ ]]"), "_is_terminal_id's rule");
    }

    #[test]
    fn a_uuid_on_any_line() {
        assert!(is_uuid("0123abcd-0000-4000-8000-ABCDEF012345"));
        assert!(is_uuid("x\n0123abcd-0000-4000-8000-abcdef012345"));
        assert!(!is_uuid("0123abcd-0000-4000-8000-abcdef01234"));
        assert!(!is_uuid("qa"));
    }
}
