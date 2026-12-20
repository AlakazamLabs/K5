//! What could be added as a model on this computer: the programs K2 has a
//! profile for, and the model servers here with their LLMs.
//!
//! K2 asks only this computer and its own network, with a short limit, a
//! small answer and no redirect, and gives back names and sizes, never an
//! answer as it came. No program is started.

use std::collections::HashMap;
use std::io::Read;
use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::path::PathBuf;
use std::time::Duration;

use k2_core::models::local::{self, Fetch, Fit, Kind, Model, Server};
use k2_core::models::shipped::{self, Shipped};
use serde_json::Value;

/// The most of an answer that is read.
const MAX_ANSWER: u64 = 4 * 1024 * 1024;

/// A program of the shipped list, and where it is here.
pub(crate) struct Tool {
    pub about: Shipped,
    pub at: Option<PathBuf>,
}

/// Where a program is, as an agent's session would find it.
pub(crate) fn locate(find: &[String]) -> Option<PathBuf> {
    find.iter().find_map(|f| k2_core::terminal::daemon_pty::preflight_program(f, &HashMap::new()).ok())
}

/// The version of the installed npm package `package` the program at `path`
/// belongs to, from the package's own file. The program isn't started.
pub(crate) fn package_version(path: &std::path::Path, package: &str) -> Option<String> {
    let real = std::fs::canonicalize(path).ok()?;
    real.ancestors().skip(1).take(8).find_map(|dir| {
        let file = std::fs::File::open(dir.join("package.json")).ok()?;
        let about: Value = serde_json::from_reader(file.take(MAX_ANSWER)).ok()?;
        (about["name"] == package).then(|| about["version"].as_str().map(str::to_string)).flatten()
    })
}

pub(crate) fn tools() -> Vec<Tool> {
    shipped::all().into_iter().map(|about| Tool { at: locate(&about.find), about }).collect()
}

/// One server by address, over HTTP. The address is looked up once, so what
/// was checked is what is asked.
pub(crate) struct Http {
    client: reqwest::blocking::Client,
}

/// This computer or its own network. Never a cloud's metadata address.
fn near(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => a.is_loopback() || a.is_private() || (a.octets()[0] == 100 && (64..128).contains(&a.octets()[1])),
        IpAddr::V6(a) => match a.to_ipv4_mapped() {
            Some(v4) => near(IpAddr::V4(v4)),
            None => a.is_loopback() || (a.segments()[0] & 0xfe00) == 0xfc00,
        },
    }
}

impl Http {
    /// `url`: `http://host:port`, with or without `/v1`.
    pub fn to(url: &str, limit: Duration) -> Result<Http, String> {
        let parsed = url::Url::parse(url).map_err(|_| format!("{url} isn't an address like http://127.0.0.1:11434"))?;
        if !matches!(parsed.scheme(), "http" | "https") || !parsed.username().is_empty() || parsed.password().is_some() {
            return Err(format!("{url} isn't an address like http://127.0.0.1:11434"));
        }
        let (Some(host), Some(port)) = (parsed.host_str(), parsed.port_or_known_default()) else {
            return Err(format!("{url} isn't an address like http://127.0.0.1:11434"));
        };
        let name = host.trim_matches(['[', ']']);
        let found: Vec<SocketAddr> = (name, port).to_socket_addrs().map_err(|_| format!("there is no computer called {name} on this network"))?.collect();
        if found.is_empty() || !found.iter().all(|a| near(a.ip())) {
            return Err(format!("{name} isn't this computer or on its own network, so it isn't asked"));
        }
        let client = reqwest::blocking::Client::builder()
            .resolve_to_addrs(name, &found)
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .connect_timeout(Duration::from_secs(2))
            .timeout(limit)
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Http { client })
    }
}

fn answer(r: reqwest::Result<reqwest::blocking::Response>, any_status: bool) -> Result<Value, String> {
    let r = r.map_err(|e| if e.is_timeout() { "it didn't answer in time".to_string() } else { "it can't be reached".to_string() })?;
    if !any_status && !r.status().is_success() {
        return Err(format!("HTTP {}", r.status().as_u16()));
    }
    let mut body = Vec::new();
    r.take(MAX_ANSWER).read_to_end(&mut body).map_err(|e| e.to_string())?;
    serde_json::from_slice(&body).map_err(|_| "its answer isn't JSON".to_string())
}

impl Fetch for Http {
    fn get(&self, url: &str) -> Result<Value, String> {
        answer(self.client.get(url).send(), false)
    }
    fn post(&self, url: &str, body: &Value) -> Result<Value, String> {
        answer(self.client.post(url).header("content-type", "application/json").body(body.to_string()).send(), true)
    }
}

/// The servers to ask: the one named (a kind, at its usual address, or an
/// address), else every kind at its usual one.
fn addresses(which: Option<&str>) -> Result<Vec<String>, String> {
    let usual = |k: Kind| k.usual_port().map(|p| format!("http://127.0.0.1:{p}"));
    match which.map(str::trim) {
        None => {
            let mut all: Vec<_> = local::KINDS.into_iter().filter_map(usual).collect();
            // Where the server's own person moved Ollama to, instead of its
            // usual place.
            if let Some(h) = std::env::var("OLLAMA_HOST").ok().filter(|h| !h.trim().is_empty()) {
                let url = if h.contains("://") { h } else { format!("http://{}", h.replace("0.0.0.0", "127.0.0.1")) };
                all.retain(|u| Some(u) != usual(Kind::Ollama).as_ref());
                all.insert(0, url);
            }
            Ok(all)
        }
        Some(w) if w.contains("://") => Ok(vec![w.to_string()]),
        Some(w) => match Kind::parse(w) {
            Some(k) => Ok(usual(k).into_iter().collect()),
            None => Err(format!("--server takes ollama, lmstudio, llama.cpp, vllm or an address like http://127.0.0.1:11434; not {w}")),
        },
    }
}

/// The most looks for model servers at a time, from everybody.
const MOST_LOOKS: usize = 2;

static LOOKING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// One of the [`MOST_LOOKS`]; given back when dropped.
struct Look;

impl Look {
    fn take() -> Option<Look> {
        use std::sync::atomic::Ordering::SeqCst;
        let mut n = LOOKING.load(SeqCst);
        loop {
            if n >= MOST_LOOKS {
                return None;
            }
            match LOOKING.compare_exchange(n, n + 1, SeqCst, SeqCst) {
                Ok(_) => return Some(Look),
                Err(now) => n = now,
            }
        }
    }
}

impl Drop for Look {
    fn drop(&mut self) {
        LOOKING.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// The model servers that answer. `Err`: the one named can't be asked.
pub(crate) fn servers(which: Option<&str>) -> Result<Vec<Server>, String> {
    let _look = Look::take().ok_or_else(|| "model servers are being looked at already: try again in a few seconds".to_string())?;
    let asked = addresses(which)?;
    let named = which.is_some();
    let looks: Vec<_> = asked
        .into_iter()
        .map(|url| {
            std::thread::spawn(move || {
                let http = Http::to(&url, Duration::from_secs(5))?;
                match local::look(&http, &url) {
                    Some(s) => Ok(Some(Server { memory: is_here(&url).then(memory_for_llms).flatten(), ..s })),
                    None if named => Err(format!("no model server answers at {url}. Is it running?")),
                    None => Ok(None),
                }
            })
        })
        .collect();
    let mut out: Vec<Server> = Vec::new();
    for l in looks {
        match l.join().map_err(|_| "looking for model servers failed".to_string())? {
            Ok(Some(s)) if !out.iter().any(|o| o.url == s.url) => out.push(s),
            Ok(_) => {}
            Err(e) if named => return Err(e),
            Err(e) => k2_core::log_debug!("[models] find: {e}"),
        }
    }
    Ok(out)
}

/// Does the server at `url` run on this computer?
fn is_here(url: &str) -> bool {
    k2_core::models::profile::is_loopback_url(url)
}

/// The memory an LLM can take on this computer: the largest graphics card's
/// where the system says it (AMD), else six tenths of the memory, so that
/// the rest of the computer goes on working. An NVIDIA card's isn't known
/// without starting a program: the words say how much an LLM takes.
fn memory_for_llms() -> Option<u64> {
    let cards = std::fs::read_dir("/sys/class/drm").into_iter().flatten().flatten();
    let card = cards.filter_map(|c| std::fs::read_to_string(c.path().join("device/mem_info_vram_total")).ok()?.trim().parse::<u64>().ok()).max();
    let all = k2_core::disk_guard::box_mem().0;
    // A card inside the processor shares the computer's memory.
    card.filter(|v| *v >= 4_000_000_000).map(|v| v / 10 * 9).or(all.map(|a| a / 10 * 6))
}

/// Every LLM that can work as an agent's, the surest first.
pub(crate) fn good(servers: &[Server], least: u64) -> Vec<(&Server, &Model)> {
    let all = || servers.iter().flat_map(|s| s.models.iter().map(move |m| (s, m)));
    let of = |want: fn(&Fit) -> bool| all().filter(|(s, m)| want(&local::fit(s, m, least))).collect::<Vec<_>>();
    let best = of(|f| matches!(f, Fit::Good));
    if !best.is_empty() {
        return best;
    }
    of(|f| matches!(f, Fit::Limited(_) | Fit::Unknown(_)))
}

/// `name` is this LLM, as people type it (Ollama's `:latest` left out).
pub(crate) fn is_llm(m: &Model, name: &str) -> bool {
    m.name == name || local::short_name(m) == name
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_this_computer_and_its_own_network_are_asked() {
        for ok in ["http://127.0.0.1:11434", "http://localhost:1/v1", "http://192.168.1.9:8000", "http://10.0.0.3", "http://[::1]:8080"] {
            assert!(Http::to(ok, Duration::from_secs(1)).is_ok(), "{ok}");
        }
        for no in ["http://169.254.169.254/latest", "http://8.8.8.8", "ftp://127.0.0.1", "http://a:b@127.0.0.1", "127.0.0.1:1", "http://[fe80::1]"] {
            assert!(Http::to(no, Duration::from_secs(1)).is_err(), "{no}");
        }
        assert!(!near("::ffff:169.254.169.254".parse().expect("ip")), "an IPv4 address in IPv6 clothes");
    }

    /// At most a few looks at a time, from everybody: the rest are told to
    /// try again, and a look that ends gives its place back.
    #[test]
    fn only_a_few_looks_run_at_once() {
        let held: Vec<Look> = std::iter::from_fn(Look::take).take(MOST_LOOKS + 3).collect();
        assert_eq!(held.len(), MOST_LOOKS);
        let refused = servers(Some("ollama")).expect_err("one look too many");
        assert!(refused.contains("try again"), "{refused}");
        drop(held);
        let again = Look::take();
        assert!(again.is_some(), "a place given back");
    }

    #[test]
    fn a_server_is_named_by_kind_or_address() {
        assert_eq!(addresses(Some("LM Studio")).expect("kind"), ["http://127.0.0.1:1234"]);
        assert_eq!(addresses(Some("http://10.0.0.3:9")).expect("address"), ["http://10.0.0.3:9"]);
        assert!(addresses(Some("nope")).expect_err("neither").contains("llama.cpp"));
    }
}
