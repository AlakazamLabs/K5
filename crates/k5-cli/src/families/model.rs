//! `k5 model list|find|draft|test|add|remove|show` (0.47.7): the AI models
//! on this server, as the shell CLI's `cmd_model` hands them over
//! (`cli/src/model.sh`).
//!
//! The daemon reads the words and writes the text (`model_words`,
//! `model_routes`), so there is one reader for both command lines:
//! `POST /cli/models/run {args, cwd, file?}` → `{ok, text, exit?, wait?, …}`
//! or `{error{code, hint}, exit}`. `--from <path>` (a path with a `/`, or
//! ending in `.json`) is read here and its text sent. `wait` is a test that
//! still runs: it is asked again with `_wait` and those words, and each new
//! part is printed as it comes.
//!
//! `preset find|draft|test` (the old name) runs the same.
//!
//! The shell CLI answers these forms itself ([`run`] returns `None`): `-h`,
//! `--help`, a word that is not UTF-8, a port curl won't take, and a folder
//! that is not UTF-8.

use super::{curl_port, get, hook_sock, s, without_nuls};
use crate::daemon::{self, Settings};
use crate::exit::Exit;
use crate::out::json::{self, Options, Text, Value};
use crate::out::pylib::{json as pyjson, path as pypath};
use crate::out::{self, py};
use crate::passport;
use crate::prelude::{self, Closing};
use crate::python;
use crate::transport::{Client, Error};
use std::ffi::OsString;
use std::io::Read as _;
use std::path::Path;

/// The router arm's words: this family's row of [`crate::route::TABLE`].
pub const WORDS: &[&str] = &["model"];
/// The binary answers every form; [`run`] hands the ones it names to
/// the shell.
pub const OWNER: crate::route::Owner = crate::route::Owner::Native;
/// No verb rows: every form is [`OWNER`]'s.
pub const VERBS: &[crate::route::Verb] = &[];

/// The tool's name in the shell's tool policy.
pub const TOOL: &str = "models";
/// The one route.
pub const ROUTE: &str = "/cli/models/run";
/// The commands `preset`, the old name, takes as well.
pub const UNDER_PRESET: &[&str] = &["find", "draft", "test"];
/// The largest file `--from` reads.
const MAX_FILE: u64 = 65536;

/// The flags of `draft` that take a value, as the daemon reads them
/// (`model_words`): the word after one is its value, whatever it says.
const DRAFT_VALUES: &[&str] = &["--from", "--llm", "--command", "--server"];

/// The path `draft --from` names, when it is one and not a program's name:
/// read as the daemon reads the words, so a value of another flag, or
/// `--from` on another command, never reads a file.
pub fn file_word<'a>(words: &[&'a str]) -> Option<&'a str> {
    let mut rest = words.iter().copied().skip_while(|w| *w == "--json");
    if rest.next() != Some("draft") {
        return None;
    }
    let mut from = None;
    while let Some(w) = rest.next() {
        let (flag, inline) = match w.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f, Some(v)),
            _ => (w, None),
        };
        if DRAFT_VALUES.contains(&flag) {
            let v = inline.or_else(|| rest.next());
            if flag == "--from" {
                from = v;
            }
        }
    }
    from.filter(|v| v.contains('/') || v.ends_with(".json"))
}

fn read_file(word: &str, home: Option<&str>) -> Result<String, String> {
    let path = pypath::expanduser(word, home).unwrap_or_else(|| word.to_string());
    let mut raw = Vec::new();
    std::fs::File::open(Path::new(&path))
        .and_then(|f| f.take(MAX_FILE + 1).read_to_end(&mut raw))
        .map_err(|e| pyjson::c_words(&e))?;
    if raw.len() as u64 > MAX_FILE {
        return Err("it is larger than 64 KB".into());
    }
    String::from_utf8(raw).map_err(|_| "it is not text".into())
}

/// The request body, as `_model_body` writes it.
pub fn body(words: &[&str], cwd: &str, file: Option<&str>) -> String {
    let args = Value::Array(words.iter().map(|w| s(w)).collect());
    let mut pairs = vec![(Text::from("args"), args), (Text::from("cwd"), s(cwd))];
    if let Some(f) = file {
        pairs.push((Text::from("file"), s(f)));
    }
    dumps(&Value::Object(pairs))
}

fn dumps(v: &Value) -> String {
    json::to_string(v, &Options::default()).expect("json.dumps with ensure_ascii writes any value json.loads gave")
}

/// What one answer came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Came {
    /// Over, with this code.
    Done(Exit),
    /// A test still runs: ask again with these words after `_wait`.
    Again(Vec<String>),
}

/// The lines for stdout and stderr, and what comes next: `_model_print`.
pub fn read_answer(raw: &str, status: u16, as_json: bool) -> (String, String, Came) {
    let fail = |code: &str, hint: &str, exit: Exit, whole: Option<&str>| {
        let line = match (as_json, whole) {
            (true, Some(w)) => w.to_string(),
            (true, None) => dumps(&Value::Object(vec![(
                Text::from("error"),
                Value::Object(vec![(Text::from("code"), s(code)), (Text::from("hint"), s(hint))]),
            )])),
            (false, _) => format!("Error ({code}): {hint}"),
        };
        (String::new(), line + "\n", Came::Done(exit))
    };
    if status == 0 {
        return fail("daemon_unreachable", concat!("no answer from the ", k2_client::product_name!(), " daemon"), Exit::Error, None);
    }
    let Ok(Value::Object(d)) = pyjson::loads(raw) else {
        return fail("daemon_error", &format!("this server answered HTTP {status}; is it older than this command?"), Exit::Error, None);
    };
    let code_of = |d: &[(Text, Value)]| match get(d, "exit") {
        Some(Value::Int(n)) => n.parse::<i32>().ok().map(Exit::from_curl),
        _ => None,
    };
    let err = get(&d, "error").filter(|e| py::truthy(e));
    if err.is_some() || !(200..300).contains(&status) {
        let or = |v: Option<&Value>| v.filter(|v| py::truthy(v)).map(py::str_of);
        let (code, hint) = match err {
            Some(Value::Object(e)) => (or(get(e, "code")).unwrap_or_else(|| "error".into()), or(get(e, "hint")).or_else(|| or(get(e, "message"))).unwrap_or_default()),
            Some(other) => ("error".into(), py::str_of(other)),
            None => ("error".into(), format!("HTTP {status}")),
        };
        let hint = if status == 404 && get(&d, "exit").is_none() {
            concat!("this server is older than this command: it has no ", k2_client::cli_name!(), " model").to_string()
        } else {
            hint
        };
        let exit = code_of(&d).unwrap_or(if matches!(status, 401 | 403) { Exit::Refused } else { Exit::Error });
        return fail(&code, &hint, exit, Some(raw));
    }
    let wait: Option<Vec<String>> = match get(&d, "wait") {
        Some(Value::Array(w)) if !w.is_empty() => Some(w.iter().map(py::str_of).collect()),
        _ => None,
    };
    let text = match get(&d, "text") {
        _ if as_json && wait.is_none() => raw.to_string() + "\n",
        _ if as_json => String::new(),
        Some(t) if py::truthy(t) => py::str_of(t) + "\n",
        _ => String::new(),
    };
    let next = wait.map_or_else(|| Came::Done(code_of(&d).unwrap_or(Exit::Ok)), Came::Again);
    (text, String::new(), next)
}

/// `k5 model ...`: `args` is the whole command line after `argv[0]`.
/// `None`: the shell CLI answers it (see the module's notes).
pub fn run(args: &[OsString]) -> Option<Exit> {
    let hook_sock = hook_sock();
    if hook_sock.is_some() && prelude::codex_env(std::env::vars_os().map(|(name, _)| name)) {
        return None;
    }
    let words: Vec<&str> = args.iter().skip(1).map(|a| a.to_str()).collect::<Option<_>>()?;
    if crate::dashdash::wants_help(&words) || words.first() == Some(&"help") {
        return None;
    }
    if !python::family_native(python::here()) {
        return None;
    }
    let home = std::env::var_os("HOME")?;
    let cwd = std::env::current_dir().ok()?.to_str()?.to_string();
    for name in k2_client::env_names::PROJECT_PATH {
        if let Some(v) = std::env::var_os(name) {
            v.to_str()?;
        }
    }
    let settings = match daemon::current() {
        Ok(s) => s,
        Err(e) => {
            out::stderr_line(&format!("Error: {e}"));
            return Some(Exit::Error);
        }
    };
    if prelude::gate(&settings).is_none() && settings.port_text.as_deref().and_then(curl_port).is_none() {
        return None;
    }
    Some(run_with(args, &words, &cwd, home.to_str(), hook_sock.as_deref(), settings))
}

fn run_with(args: &[OsString], words: &[&str], cwd: &str, home: Option<&str>, hook_sock: Option<&Path>, mut settings: Settings) -> Exit {
    if let Some(gate) = prelude::gate(&settings) {
        return gate.stop();
    }
    let would_refuse = passport::current(args).would_refuse();
    if let Some(stop) = prelude::id_tool(&settings, hook_sock, would_refuse, TOOL) {
        return stop;
    }
    let file = match file_word(words).map(|w| read_file(w, home).map_err(|e| (w, e))).transpose() {
        Ok(f) => f,
        Err((w, e)) => {
            out::stderr_line(&format!("Error (usage): {w}: {e}"));
            return Exit::Usage;
        }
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
    let as_json = words.contains(&"--json");
    let mut closing = Closing::default();
    let mut payload = body(words, cwd, file.as_deref());
    let (mut looking, mut lost) = (false, 0);
    let exit = loop {
        let (raw, status) = match send(&mut client, &mut closing, &payload, looking) {
            Ok(r) => r,
            Err(exit) => break exit,
        };
        // One lost look is not the end of the test, which goes on without it.
        if looking && status == 0 && lost < LOST_LOOKS {
            lost += 1;
            std::thread::sleep(std::time::Duration::from_secs(1));
            continue;
        }
        lost = 0;
        let (stdout, stderr, next) = read_answer(&raw, status, as_json);
        if !stdout.is_empty() {
            if let Err(e) = out::stdout(&stdout) {
                break out::after_stdout_error(&e);
            }
        }
        if !stderr.is_empty() {
            out::stderr_line(stderr.trim_end_matches('\n'));
        }
        match next {
            Came::Done(exit) => break exit,
            Came::Again(more) => {
                let mut again = vec!["_wait"];
                again.extend(more.iter().map(String::as_str));
                payload = body(&again, cwd, None);
                looking = true;
            }
        }
    };
    closing.flush(&mut client, exit);
    exit
}

/// How many looks in a row at a running test may go unanswered.
const LOST_LOOKS: u32 = 5;

/// `cli_send_json POST`: the body (NULs dropped) and the status, 0 for no
/// answer. `Err`: a line that ended the command, already printed.
fn send(client: &mut Client, closing: &mut Closing, payload: &str, looking: bool) -> Result<(String, u16), Exit> {
    let passport = client.passport().is_some();
    match client.send_json(true, ROUTE, payload) {
        Ok(r) => {
            closing.answer(&r, passport);
            Ok((String::from_utf8_lossy(&without_nuls(&r.body)).into_owned(), r.status))
        }
        // A look changes nothing, so it can be asked again.
        Err(Error::MaybeApplied { .. }) if looking => Ok((String::new(), 0)),
        Err(e @ (Error::MaybeApplied { .. } | Error::NoOwnerInSession { .. })) => {
            out::stderr_line(&e.to_string());
            Err(Exit::Error)
        }
        Err(_) => Ok((String::new(), 0)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_read_and_a_name_is_not() {
        assert_eq!(file_word(&["draft", "q", "--from", "qwen-code"]), None);
        assert_eq!(file_word(&["draft", "q", "--from", "./q"]), Some("./q"));
        assert_eq!(file_word(&["draft", "q", "--from=q.json", "x=1"]), Some("q.json"));
        assert_eq!(file_word(&["draft", "q", "--from"]), None);
        assert_eq!(file_word(&["--json", "draft", "q", "--from", "a/b"]), Some("a/b"));
    }

    /// Read as the daemon reads the words: `--from` is draft's, and the
    /// word after a flag that takes a value is that value, never a file.
    #[test]
    fn only_drafts_from_names_a_file() {
        assert_eq!(file_word(&["add", "m", "--why", "--from=/etc/passwd"]), None, "a reason, not a file");
        assert_eq!(file_word(&["add", "m", "--from", "/etc/passwd"]), None, "add takes no --from");
        assert_eq!(file_word(&["show", "m", "--from=x.json"]), None);
        assert_eq!(file_word(&["draft", "q", "--command", "--from=/etc/passwd"]), None, "the command's words");
        assert_eq!(file_word(&["draft", "q", "--llm", "--from", "/etc/passwd"]), None, "--from is the LLM's name here; /etc/passwd an extra word");
        assert_eq!(file_word(&["draft", "q", "--from", "--from", "/etc/passwd"]), None, "the first --from's value is the word --from");
        assert_eq!(file_word(&["draft", "q", "--from", "a.json", "--from=b/c"]), Some("b/c"), "the last one, as the daemon keeps it");
    }

    #[test]
    fn the_body_is_the_words_as_typed() {
        assert_eq!(body(&["draft", "q", "args=\"a b\""], "/w", None), r#"{"args": ["draft", "q", "args=\"a b\""], "cwd": "/w"}"#);
        assert_eq!(body(&["list"], "/w", Some("{}")), r#"{"args": ["list"], "cwd": "/w", "file": "{}"}"#);
    }

    #[test]
    fn an_answer_is_its_text_its_code_or_one_more_question() {
        let a = |raw: &str, status, json| read_answer(raw, status, json);
        assert_eq!(a(r#"{"ok":true,"text":"two\nlines"}"#, 200, false), ("two\nlines\n".into(), String::new(), Came::Done(Exit::Ok)));
        assert_eq!(a(r#"{"ok":true,"text":"no","exit":1}"#, 200, false).2, Came::Done(Exit::Error));
        let more = a(r#"{"ok":true,"text":"Works","wait":["r1","3"]}"#, 200, false);
        assert_eq!(more, ("Works\n".into(), String::new(), Came::Again(vec!["r1".into(), "3".into()])));
        assert_eq!(a(r#"{"ok":true,"text":"Works","wait":["r1","3"]}"#, 200, true).0, "", "with --json only the end is printed");
        let no = a(r#"{"error":{"code":"usage","hint":"type this"},"exit":2}"#, 400, false);
        assert_eq!(no, (String::new(), "Error (usage): type this\n".into(), Came::Done(Exit::Usage)));
        assert_eq!(a(r#"{"error":"no"}"#, 403, false).2, Came::Done(Exit::Refused));
        assert!(a(r#"{"error":"not_found"}"#, 404, false).1.contains("older than this command"));
        assert!(a("", 0, false).1.contains("no answer"));
        assert!(a("<html>", 502, false).1.contains("HTTP 502"));
    }
}
