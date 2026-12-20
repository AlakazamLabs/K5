//! Model servers on this computer: Ollama, LM Studio, llama.cpp's server,
//! vLLM, and anything else that speaks the OpenAI API. What each says about
//! its models, read into one shape, and whether a model is fit to work as an
//! agent ([`fit`]).
//!
//! Nothing here opens a connection: [`look`] asks a [`Fetch`], which the
//! daemon gives (short time limits, this computer and its own network only).

use serde_json::{json, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Ollama,
    LmStudio,
    LlamaCpp,
    Vllm,
    /// Speaks the OpenAI API and says no more.
    Other,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Ollama => "Ollama",
            Kind::LmStudio => "LM Studio",
            Kind::LlamaCpp => "llama.cpp",
            Kind::Vllm => "vLLM",
            Kind::Other => "a model server",
        }
    }

    /// `--server <word>`.
    pub fn parse(word: &str) -> Option<Kind> {
        match word.to_ascii_lowercase().replace([' ', '-', '_', '.'], "").as_str() {
            "ollama" => Some(Kind::Ollama),
            "lmstudio" => Some(Kind::LmStudio),
            "llamacpp" | "llamaserver" => Some(Kind::LlamaCpp),
            "vllm" => Some(Kind::Vllm),
            _ => None,
        }
    }

    /// Where it listens unless told otherwise.
    pub fn usual_port(self) -> Option<u16> {
        match self {
            Kind::Ollama => Some(11434),
            Kind::LmStudio => Some(1234),
            Kind::LlamaCpp => Some(8080),
            Kind::Vllm => Some(8000),
            Kind::Other => None,
        }
    }
}

pub const KINDS: [Kind; 4] = [Kind::Ollama, Kind::LmStudio, Kind::LlamaCpp, Kind::Vllm];

/// One model as its server describes it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Model {
    pub name: String,
    /// It can call tools. `None`: the server doesn't say.
    pub tools: Option<bool>,
    /// The context it gives a request as it is set up now, in tokens.
    pub context: Option<u64>,
    /// The most it was made for.
    pub context_max: Option<u64>,
    /// What it takes in memory, where its server says enough.
    pub size: Option<Size>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Size {
    /// The model itself, in bytes.
    pub weights: u64,
    /// What each token of context takes on top.
    pub per_token: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Server {
    pub kind: Kind,
    /// `http://127.0.0.1:11434`, with no `/v1` and no `/` at the end.
    pub url: String,
    pub version: Option<String>,
    pub models: Vec<Model>,
    /// The memory an LLM can take on its computer, in bytes. `None`: it runs
    /// on another one, or nobody knows.
    pub memory: Option<u64>,
}

/// How [`look`] reaches a server. `Err`: no answer, or no JSON.
pub trait Fetch {
    fn get(&self, url: &str) -> Result<Value, String>;
    /// The answer whatever its status: a refusal is an answer here.
    fn post(&self, url: &str, body: &Value) -> Result<Value, String>;
}

/// What a program's own instructions and tools are taken to be when nobody
/// has measured them, in tokens.
pub const USUAL_OWN: u64 = 12_000;
/// What is left for the work itself, at the very least.
const WORK: u64 = 4_000;

/// The context a program needs to work at all: its own instructions and
/// tools (`own` tokens), what K2 and the agent's folder add (`added`), and a
/// little for the work. Less, and the start is dropped without a word: the
/// instructions stand there.
pub fn least(own: u64, added: u64) -> u64 {
    (own + added + WORK).div_ceil(1024) * 1024
}

/// The context below which it works, but forgets a longer task.
pub const GOOD_CONTEXT: u64 = 32_768;
/// What Ollama gives a request on a computer with little graphics memory,
/// unless the model or the server sets more.
pub const OLLAMA_USUAL_CONTEXT: u64 = 4_096;

/// Whether a model can do an agent's work.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case", tag = "fit", content = "why")]
pub enum Fit {
    Good,
    /// It works, with this to know.
    Limited(String),
    /// Too weak: say so, don't let the person find out.
    TooWeak(String),
    /// The server doesn't say enough; a test tells.
    Unknown(String),
}

impl Fit {
    /// In a list: a word and the first sentence of why. What to do about it
    /// is said once, below ([`raise_context`]).
    pub fn short(&self) -> String {
        let first = |w: &str| w.split(". ").next().unwrap_or(w).split("; ").next().unwrap_or(w).to_string();
        match self {
            Fit::Good => "can run commands".into(),
            Fit::Limited(w) => format!("usable: {}", first(w)),
            Fit::TooWeak(w) => format!("too weak: {}", first(w)),
            Fit::Unknown(w) => format!("not known: {w}"),
        }
    }

    pub fn too_weak(&self) -> Option<&str> {
        match self {
            Fit::TooWeak(why) => Some(why),
            _ => None,
        }
    }
}

/// Is `m` on `server` fit for the work of a program that needs `least`
/// tokens ([`least`])? Tools first: without them it can't
/// run a command, so it can't work and can't answer in a Thread.
pub fn fit(server: &Server, m: &Model, least: u64) -> Fit {
    if m.tools == Some(false) {
        return Fit::TooWeak(match server.kind {
            Kind::LlamaCpp => "its server says it can't use tools, so it can't run a command or answer in a Thread. Start llama-server with --jinja, or pick a model made for tools".into(),
            _ => "it can't use tools, so it can't run a command or answer in a Thread. Pick a model whose page says \"tools\"".into(),
        });
    }
    let raise = raise_context(server, m, least);
    match m.context {
        Some(c) if c < least => {
            if m.context_max.is_some_and(|max| max < least) {
                return Fit::TooWeak(format!("it was made for {} tokens at most, and the instructions alone need {least}. Pick a larger one", m.context_max.unwrap_or(c)));
            }
            Fit::TooWeak(format!("as it is set up now it holds only {c} tokens, and the instructions alone need {least}. Give it more: {raise}"))
        }
        Some(c) if c < GOOD_CONTEXT && c >= room(server, m, least) => {
            Fit::Limited(format!("it holds {c} tokens, the most that fits here: enough for short tasks, but it forgets the start of a long one"))
        }
        Some(c) if c < GOOD_CONTEXT => Fit::Limited(format!("it holds {c} tokens: enough for short tasks, but it forgets the start of a long one. Give it more: {raise}")),
        _ if m.tools.is_none() => Fit::Unknown("its server doesn't say whether it can use tools; the test tells".into()),
        Some(_) => Fit::Good,
        None => Fit::Unknown("its server doesn't say how much it can hold; the test tells".into()),
    }
}

/// What `m` takes while it runs with a context of `tokens`, in bytes: the
/// model, its notes on the context, and what the server itself needs.
pub fn needs(m: &Model, tokens: u64) -> Option<u64> {
    let s = m.size?;
    Some(s.weights + s.per_token * tokens + 600_000_000)
}

/// The context to give `m` for a program that needs `least`: as much as fits
/// in its computer's memory, up to [`GOOD_CONTEXT`] and never under `least`,
/// with which it couldn't work at all ([`memory_words`] says when even that
/// doesn't fit), nor over what it was made for.
pub fn room(server: &Server, m: &Model, least: u64) -> u64 {
    let fits = |c: &u64| match (server.memory, needs(m, *c)) {
        (Some(have), Some(need)) => need <= have,
        _ => true,
    };
    let most = m.context_max.unwrap_or(u64::MAX);
    [GOOD_CONTEXT, GOOD_CONTEXT / 4 * 3, GOOD_CONTEXT / 2].into_iter().filter(|c| *c >= least && *c <= most).find(fits).unwrap_or(least).min(most)
}

/// "about 8 GB of memory while it runs", and when that is more than its
/// computer has for it, that too.
pub fn memory_words(server: &Server, m: &Model, least: u64) -> Option<String> {
    let need = needs(m, room(server, m, least))?;
    let gb = need.div_ceil(1_000_000_000);
    let over = server.memory.is_some_and(|have| need > have);
    Some(format!("it takes about {gb} GB of memory while it runs{}", if over { ", more than this computer has for it: expect it to be slow, or pick a smaller LLM" } else { "" }))
}

/// `m` as a program that asks for more room itself gets it
/// ([`super::shipped::Shipped::raises_context`]).
pub fn raised(server: &Server, m: &Model, least: u64) -> Model {
    Model { context: Some(m.context.unwrap_or(0).max(room(server, m, least))), ..m.clone() }
}

/// The name as people type it: Ollama adds `:latest` to one without a tag.
pub fn short_name(m: &Model) -> &str {
    m.name.strip_suffix(":latest").unwrap_or(&m.name)
}

/// What `m` is called once [`raise_context`] has run: Ollama's is a new one
/// beside it, every other server loads the same one again.
pub fn raised_name(server: &Server, m: &Model) -> String {
    if server.kind != Kind::Ollama {
        return m.name.clone();
    }
    let last = m.name.rsplit('/').next().unwrap_or(&m.name);
    format!("{}-agent", last.trim_end_matches(":latest").replace(':', "-"))
}

/// The line that gives `m` a larger context on its server.
pub fn raise_line(server: &Server, m: &Model, least: u64) -> String {
    let want = room(server, m, least);
    match server.kind {
        Kind::Ollama => format!("printf 'FROM {}\\nPARAMETER num_ctx {want}\\n' > Modelfile && ollama create {} -f Modelfile", m.name, raised_name(server, m)),
        Kind::LmStudio => format!("lms load {} --context-length {want}", m.name),
        Kind::LlamaCpp => format!("start llama-server with --ctx-size {want}"),
        Kind::Vllm => format!("start vLLM with --max-model-len {want}"),
        Kind::Other => format!("start its server with a context of {want} tokens"),
    }
}

/// [`raise_line`], and what to know about it.
pub fn raise_context(server: &Server, m: &Model, least: u64) -> String {
    let then = if server.kind == Kind::Ollama { format!(", then use {}", raised_name(server, m)) } else { String::new() };
    format!("{}{then} (it needs more memory)", raise_line(server, m, least))
}

/// What answers at `url`, and its models. `None`: nothing that serves
/// models.
pub fn look(fetch: &dyn Fetch, url: &str) -> Option<Server> {
    let url = url.trim_end_matches('/').trim_end_matches("/v1").trim_end_matches('/');
    ollama(fetch, url).or_else(|| lm_studio(fetch, url)).or_else(|| llama_cpp(fetch, url)).or_else(|| openai(fetch, url))
}

/// The most LLMs read from one server.
pub const MAX_MODELS: usize = 100;

/// How long one server is asked about its LLMs, all told.
pub const LOOK_LIMIT: std::time::Duration = std::time::Duration::from_secs(15);

/// A name an LLM may have: what servers use (letters, digits and
/// `._:/@+-`), and nothing a shell would read as more than a word. A
/// server's answer is somebody else's text, and these names are put in
/// lines people and agents run.
pub fn fair_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 200
        && !name.starts_with('-')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'/' | b'@' | b'+' | b'-'))
}

/// An LLM's name in a server's answer, when it is a [`fair_name`].
fn name_of(v: &Value, key: &str) -> Option<String> {
    text(v, key).filter(|n| fair_name(n))
}

fn text(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string)
}

fn list<'a>(v: &'a Value, key: &str) -> Option<&'a Vec<Value>> {
    v.get(key).and_then(Value::as_array)
}

fn ollama(fetch: &dyn Fetch, url: &str) -> Option<Server> {
    let version = text(&fetch.get(&format!("{url}/api/version")).ok()?, "version")?;
    let tags = fetch.get(&format!("{url}/api/tags")).ok()?;
    let loaded = fetch.get(&format!("{url}/api/ps")).unwrap_or(Value::Null);
    let until = std::time::Instant::now() + LOOK_LIMIT;
    let models = list(&tags, "models")?
        .iter()
        .filter_map(|m| Some((m, name_of(m, "name")?)))
        .take(MAX_MODELS)
        .filter_map(|(m, name)| {
            // Past the limit, what the list says is all that is known.
            let about = match std::time::Instant::now() < until {
                true => fetch.post(&format!("{url}/api/show"), &json!({ "model": name })).unwrap_or(Value::Null),
                false => Value::Null,
            };
            let can: Option<Vec<&str>> = list(&about, "capabilities").map(|c| c.iter().filter_map(Value::as_str).collect());
            // One that only makes embeddings is nobody's chat model.
            if can.as_ref().is_some_and(|c| !c.contains(&"completion")) {
                return None;
            }
            let context_max = about
                .get("model_info")
                .and_then(Value::as_object)
                .and_then(|i| i.iter().find(|(k, _)| k.ends_with(".context_length")).and_then(|(_, v)| v.as_u64()));
            let size = m.get("size").and_then(Value::as_u64).zip(per_token(&about["model_info"])).map(|(weights, per_token)| Size { weights, per_token });
            let set = text(&about, "parameters").and_then(|p| p.lines().find_map(|l| l.trim().strip_prefix("num_ctx")?.trim().parse::<u64>().ok()));
            let running = list(&loaded, "models").and_then(|l| l.iter().find(|m| m["name"] == name.as_str())?.get("context_length")?.as_u64());
            let usual = context_max.map_or(OLLAMA_USUAL_CONTEXT, |m| m.min(OLLAMA_USUAL_CONTEXT));
            Some(Model { tools: can.map(|c| c.contains(&"tools")), context: set.or(running).or(Some(usual)), context_max, size, name })
        })
        .collect();
    Some(Server { kind: Kind::Ollama, url: url.into(), version: Some(version), models, memory: None })
}

/// What one token of context takes: a key and a value for every layer, two
/// bytes a number, as Ollama keeps them unless it is told otherwise.
fn per_token(info: &Value) -> Option<u64> {
    let of = |end: &str| info.as_object()?.iter().find(|(k, _)| k.ends_with(end)).and_then(|(_, v)| v.as_u64());
    let heads = of(".attention.head_count")?;
    let one = of(".embedding_length")?.checked_div(heads)?;
    let (key, value) = (of(".attention.key_length").unwrap_or(one), of(".attention.value_length").unwrap_or(one));
    Some(of(".block_count")? * of(".attention.head_count_kv").unwrap_or(heads) * (key + value) * 2)
}

fn lm_studio(fetch: &dyn Fetch, url: &str) -> Option<Server> {
    let v = fetch.get(&format!("{url}/api/v0/models")).ok()?;
    let models = list(&v, "data")?
        .iter()
        .filter(|m| m["type"] != "embeddings")
        .filter_map(|m| {
            Some(Model {
                name: name_of(m, "id")?,
                tools: list(m, "capabilities").map(|c| c.iter().any(|x| x == "tool_use")),
                context: m.get("loaded_context_length").and_then(Value::as_u64),
                context_max: m.get("max_context_length").and_then(Value::as_u64),
                size: None,
            })
        })
        .take(MAX_MODELS)
        .collect();
    Some(Server { kind: Kind::LmStudio, url: url.into(), version: None, models, memory: None })
}

fn llama_cpp(fetch: &dyn Fetch, url: &str) -> Option<Server> {
    let props = fetch.get(&format!("{url}/props")).ok()?;
    let context = props.pointer("/default_generation_settings/n_ctx").and_then(Value::as_u64)?;
    let caps = props.get("chat_template_caps");
    let tools = caps.and_then(|c| ["supports_tool_calls", "supports_tools"].iter().find_map(|k| c.get(*k)?.as_bool()));
    let rows = fetch.get(&format!("{url}/v1/models")).unwrap_or(Value::Null);
    let models = list(&rows, "data")
        .into_iter()
        .flatten()
        .filter_map(|m| {
            Some(Model { name: name_of(m, "id")?, tools, context: Some(context), context_max: m.pointer("/meta/n_ctx_train").and_then(Value::as_u64), size: None })
        })
        .take(MAX_MODELS)
        .collect();
    Some(Server { kind: Kind::LlamaCpp, url: url.into(), version: text(&props, "build_info"), models, memory: None })
}

fn openai(fetch: &dyn Fetch, url: &str) -> Option<Server> {
    let rows = fetch.get(&format!("{url}/v1/models")).ok()?;
    let data = list(&rows, "data")?;
    let vllm = data.iter().any(|m| m["owned_by"] == "vllm");
    let models = data
        .iter()
        .filter_map(|m| {
            let context = m.get("max_model_len").and_then(Value::as_u64);
            Some(Model { name: name_of(m, "id")?, tools: None, context, context_max: None, size: None })
        })
        .take(MAX_MODELS)
        .collect();
    let version = vllm.then(|| fetch.get(&format!("{url}/version")).ok().and_then(|v| text(&v, "version"))).flatten();
    Some(Server { kind: if vllm { Kind::Vllm } else { Kind::Other }, url: url.into(), version, models, memory: None })
}

/// What a model did when it was asked to call one tool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tried {
    Called,
    /// It answered with words.
    Spoke,
    /// Its server refused the request: why.
    Refused(String),
    /// No usable answer: why.
    NoAnswer(String),
}

/// Ask `model` once to call a small tool: the only sure way to know.
pub fn try_tools(fetch: &dyn Fetch, url: &str, model: &str) -> Tried {
    let body = json!({
        "model": model,
        "messages": [{ "role": "user", "content": "Call the tool named say with the text ok. Do nothing else." }],
        "tools": [{ "type": "function", "function": {
            "name": "say", "description": "Says a text.",
            "parameters": { "type": "object", "properties": { "text": { "type": "string" } }, "required": ["text"] } } }],
        "max_tokens": 1024,
        "stream": false,
    });
    let v = match fetch.post(&format!("{url}/v1/chat/completions"), &body) {
        Ok(v) => v,
        Err(e) => return Tried::NoAnswer(e),
    };
    if let Some(e) = v.get("error") {
        let why = e.get("message").and_then(Value::as_str).or_else(|| e.as_str()).unwrap_or("no reason given");
        return Tried::Refused(why.chars().take(300).collect());
    }
    // vLLM's own refusals have no `error` around them.
    if v["object"] == "error" {
        return Tried::Refused(text(&v, "message").unwrap_or_default().chars().take(300).collect());
    }
    match v.pointer("/choices/0/message") {
        Some(m) if list(m, "tool_calls").is_some_and(|t| !t.is_empty()) => Tried::Called,
        Some(_) => Tried::Spoke,
        None => Tried::NoAnswer("its answer has no message in it".into()),
    }
}

/// What to do about a model that didn't call its tool.
pub fn tools_advice(kind: Kind, tried: &Tried) -> Option<String> {
    match (tried, kind) {
        (Tried::Called, _) => None,
        (Tried::Refused(_), Kind::Vllm) => Some("start vLLM with --enable-auto-tool-choice and the --tool-call-parser its model's page names".into()),
        (Tried::Refused(_) | Tried::Spoke, Kind::LlamaCpp) => Some("start llama-server with --jinja, or pick a model made for tools".into()),
        (Tried::Refused(_) | Tried::Spoke, _) => Some("pick a model made for tools".into()),
        (Tried::NoAnswer(_), _) => Some("try again once the model is loaded; a large one on a computer with no graphics card can take minutes".into()),
    }
}

#[cfg(test)]
#[path = "local_tests.rs"]
mod tests;
