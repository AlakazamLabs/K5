//! What `k2 model …` was typed with ([`read`]). Both command lines hand
//! their words over as they are, so there is one reader, and one set of
//! answers to a word it doesn't know.

use k2_core::{cli_name, product_name};

/// One command, read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cmd {
    List,
    Find { server: Option<String> },
    Draft(Draft),
    Discard { id: String },
    Test { id: String, minutes: u64 },
    /// The command line asking how a test goes (`run`, the lines it has).
    Wait { run: String, seen: usize },
    Add { id: String, why: String, to: Vec<String>, anyway: bool },
    Remove { id: String, why: String, to: Vec<String> },
    Show { id: String, file: bool },
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Draft {
    pub id: String,
    pub from: Option<String>,
    pub llm: Option<String>,
    pub server: Option<String>,
    pub command: Option<String>,
    pub settings: Vec<(String, String)>,
    pub anyway: bool,
}

/// A test's usual and longest time.
pub const MINUTES: u64 = 5;
pub const MOST_MINUTES: u64 = 20;

const VERBS: &[&str] = &["list", "find", "draft", "test", "add", "remove", "show"];

/// The words people try first, and the one that does it.
fn meant(verb: &str) -> Option<&'static str> {
    Some(match verb {
        "ls" | "models" => "list",
        "scan" | "search" | "discover" | "detect" | "available" => "find",
        "new" | "create" | "edit" | "set" | "change" | "update" | "import" | "validate" | "check" => "draft",
        "try" | "run" => "test",
        "submit" | "propose" | "request" | "approve" | "install" | "register" => "add",
        "delete" | "rm" | "uninstall" => "remove",
        "status" | "diff" | "get" | "info" | "export" => "show",
        _ => return None,
    })
}

struct Words<'a> {
    left: std::slice::Iter<'a, String>,
    verb: &'a str,
}

impl<'a> Words<'a> {
    /// The value of a flag: the next word, or what follows its `=`.
    fn value(&mut self, flag: &str, inline: Option<&str>, what: &str) -> Result<String, String> {
        let v = match inline {
            Some(v) => v.to_string(),
            None => self.left.next().cloned().unwrap_or_default(),
        };
        if v.trim().is_empty() {
            return Err(format!("{flag} takes {what}"));
        }
        Ok(v)
    }

    fn unknown(&self, word: &str) -> String {
        format!("{} model {} doesn't take {word}; see {} model --help", cli_name!(), self.verb, cli_name!())
    }
}

/// `ready=…`: a setting, when it looks like one.
fn setting(word: &str) -> Option<(String, String)> {
    let (k, v) = word.split_once('=')?;
    let named = k.strip_prefix("env.").unwrap_or(k);
    let ok = !named.is_empty() && !k.starts_with('-') && named.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
    ok.then(|| (k.to_string(), v.to_string()))
}

/// Read the words after `model`. `Err`: what to type instead.
pub fn read(args: &[String]) -> Result<Cmd, String> {
    let (verb, rest) = match args.iter().position(|a| a != "--json") {
        None => ("list", &[][..]),
        Some(i) => (args[i].as_str(), &args[i + 1..]),
    };
    if verb == "_wait" {
        let [run, seen] = rest else { return Err("a test is followed by its run and the lines seen".into()) };
        return Ok(Cmd::Wait { run: run.clone(), seen: seen.parse().map_err(|_| "the lines seen must be a number")? });
    }
    if !VERBS.contains(&verb) {
        let hint = meant(verb).map(|m| format!("it is {} model {m}. ", cli_name!())).unwrap_or_default();
        return Err(format!("there is no \"{} model {verb}\": {hint}The commands: {}", cli_name!(), VERBS.join(", ")));
    }
    let mut w = Words { left: rest.iter(), verb };
    let (mut d, mut ids) = (Draft::default(), Vec::<String>::new());
    let (mut why, mut to, mut minutes, mut file, mut discard) = (String::new(), Vec::new(), MINUTES, false, false);
    while let Some(word) = w.left.next() {
        let (flag, inline) = match word.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f, Some(v)),
            _ => (word.as_str(), None),
        };
        match (verb, flag) {
            (_, "--json") => {}
            ("draft", "--from") => d.from = Some(w.value(flag, inline, "a program find lists, or a file")?),
            ("draft", "--llm") => d.llm = Some(w.value(flag, inline, "the LLM's name, as find shows it")?),
            ("draft", "--command") => d.command = Some(w.value(flag, inline, "your program and its arguments, in quotes")?),
            ("draft" | "find", "--server") => d.server = Some(w.value(flag, inline, "ollama, lmstudio, llama.cpp, vllm or http://host:port")?),
            ("draft" | "add", "--anyway") => d.anyway = true,
            ("draft", "--discard") => discard = true,
            ("show", "--file") => file = true,
            ("add" | "remove", "--why") => why = w.value(flag, inline, "the reason, in quotes")?,
            ("add" | "remove", "--to") => to.push(w.value(flag, inline, "a login")?),
            ("test", "--minutes") => {
                let v = w.value(flag, inline, "a number of minutes")?;
                minutes = v.parse().ok().filter(|m| (1..=MOST_MINUTES).contains(m)).ok_or(format!("--minutes takes 1 to {MOST_MINUTES}"))?;
            }
            (_, f) if f.starts_with('-') && f.len() > 1 => return Err(w.unknown(f)),
            ("draft", _) if setting(word).is_some() => d.settings.extend(setting(word)),
            _ => ids.push(word.clone()),
        }
    }
    if matches!(verb, "list" | "find") {
        return match ids.first() {
            Some(extra) => Err(w.unknown(extra)),
            None if verb == "list" => Ok(Cmd::List),
            None => Ok(Cmd::Find { server: d.server }),
        };
    }
    let id = match ids.as_slice() {
        [one] => one.clone(),
        [] => {
            return Err(format!(
                "{} model {verb} takes the model's id first, like: {} model {verb} qwen-local{}",
                cli_name!(),
                cli_name!(),
                if verb == "draft" { " --from qwen-code --llm qwen3:8b" } else { "" }
            ))
        }
        [_, extra, ..] => return Err(format!("{} (a value with spaces goes in quotes)", w.unknown(extra))),
    };
    Ok(match verb {
        "draft" if discard => {
            if d != (Draft { ..Draft::default() }) {
                return Err("--discard throws the whole draft away, so it goes alone".into());
            }
            Cmd::Discard { id }
        }
        "draft" => {
            if d.from.is_some() && d.command.is_some() {
                return Err("--command is for your own program, instead of --from: give one of them".into());
            }
            if d.command.is_some() && d.llm.is_some() {
                return Err(format!("{} doesn't know how your own program is told its LLM: put it in the --command instead of --llm", product_name!()));
            }
            Cmd::Draft(Draft { id, ..d })
        }
        "test" => Cmd::Test { id, minutes },
        "show" => Cmd::Show { id, file },
        "add" => Cmd::Add { id, why, to, anyway: d.anyway },
        _ => Cmd::Remove { id, why, to },
    })
}

#[cfg(test)]
#[path = "model_words_tests.rs"]
mod tests;
