//! Where a run goes, and where the owner token in the K2 home goes: the
//! shell's `BEGIN_CLI_OWNER_TOKEN_HOST` block (`cli/src/cli-tools-policy.sh`),
//! which says the rules. In short:
//!
//! - a token given with the command: the address as it was named, nothing
//!   changed, asked or tried elsewhere;
//! - no token: this computer is `http://127.0.0.1` (or `localhost`) at the port
//!   K2 published in its home, or its own name, which goes there once the
//!   server there has answered as K2. Any other address gets none from the K2
//!   home unless a person allowed it;
//! - a session's passport at the address K2 gave the session: as always, the
//!   server's new port after a restart too. At another: as a given token.
//!
//! [`crate::daemon::settings_with`] never has the owner token, [`apply`] puts
//! it in. [`settled`] runs once, when the settings are first read or just
//! before the first line or request ([`crate::prelude::plain_http::run`]), as
//! the shell settles it before its connection gate.

use crate::daemon::Settings;
use crate::exit::Exit;
use crate::transport::Auth;
use k2_client::{cli_name, product_name};
use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

/// The owner token's files, in the order the shell reads them.
pub const FILES: [&str; 2] = ["heartbeat.token", "daemon.token"];
/// The allowed addresses, one `scheme://host:port` a line.
pub const HOSTS_FILE: &str = "owner-token-hosts";

/// `_k2_read_owner_token [FILE…]`: the only reader of [`FILES`], and private:
/// another module has [`token`], which gives none before the address is
/// settled. A file that can't be read has no token.
fn read(home: &Path, files: &[&str]) -> Option<String> {
    files.iter().find_map(|f| {
        let b = std::fs::read(home.join(f)).ok()?;
        let b: Vec<u8> = b.into_iter().filter(|c| *c != 0).collect();
        let t = String::from_utf8_lossy(&b).trim_end_matches('\n').to_string();
        (!t.is_empty()).then_some(t)
    })
}

/// [`read`] with all white space out (`tr -d '[:space:]'`).
fn read_stripped(home: &Path, files: &[&str]) -> String {
    read(home, files)
        .unwrap_or_default()
        .chars()
        .filter(|c| !matches!(c, ' ' | '\t' | '\n' | '\r' | '\u{b}' | '\u{c}'))
        .collect()
}

/// The owner token of `files` for this run's address, white space out; empty
/// when it doesn't go there (or there is none).
pub fn token(s: &Settings, files: &[&str]) -> String {
    if s.no_owner_fallback || !(s.owner_from_disk || hear_quietly()) {
        return String::new();
    }
    read_stripped(&s.home, files)
}

/// An address, read once for the question, the list of allowed ones and the
/// request. All in lower case.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Address {
    pub tls: bool,
    /// The name or address, no brackets.
    pub name: String,
    /// Its port; empty: none named and none published.
    pub port: String,
}

impl Address {
    /// `_k2_address TEXT [PORT]`: `[http://|https://]<name or
    /// address>[:<port>][/…]`, in letters, digits, dots, hyphens, underscores,
    /// colons and the brackets of an IPv6 address; no scheme is http. With `port`
    /// (`K2_PORT`, maybe empty) `text` is `K2_HOST`'s: `port` counts when
    /// `text` has none of its own, and no path may follow. No port at all: the
    /// scheme's own, and none for a bare `127.0.0.1` or `localhost` (no server
    /// here yet). `None`: any other text.
    pub fn parse(text: &str, port: Option<&str>) -> Option<Address> {
        // One scheme, and it is one of those two.
        let (tls, named, u) = match text.split_once("://") {
            Some((s, u)) if s.eq_ignore_ascii_case("https") => (true, true, u),
            Some((s, u)) if s.eq_ignore_ascii_case("http") => (false, true, u),
            Some(_) => return None,
            None => (false, false, text),
        };
        let (u, path) = u.find('/').map_or((u, ""), |i| u.split_at(i));
        if u.contains("://") || path.starts_with("//") {
            return None;
        }
        let plain = |c: char| c.is_ascii_alphanumeric() || "/._~%+=,-".contains(c);
        if !(path.is_empty() || path == "/" || (port.is_none() && path.chars().all(plain))) {
            return None;
        }
        if u.is_empty() || !u.chars().all(|c| c.is_ascii_alphanumeric() || "._:-[]".contains(c)) {
            return None;
        }
        let u = u.to_ascii_lowercase();
        let (name, own) = if let Some(r) = u.strip_prefix('[') {
            match r.strip_suffix(']') {
                Some(n) => (n, None),
                None => r.rsplit_once("]:").map(|(n, p)| (n, Some(p)))?,
            }
        } else if u.matches(':').count() == 1 {
            u.split_once(':').map(|(n, p)| (n, Some(p)))?
        } else {
            (u.as_str(), None)
        };
        let v6 = name.contains(':');
        if name.is_empty()
            || name.starts_with('-')
            || name.contains(['[', ']'])
            || (v6 && !name.chars().all(|c| c.is_ascii_hexdigit() || c == ':' || c == '.'))
            || (!v6 && u.starts_with('['))
        {
            return None;
        }
        let port = match (own, port) {
            (Some(p), _) => p,
            (None, Some(p)) if !p.is_empty() || (!named && matches!(name, "127.0.0.1" | "localhost")) => p,
            (None, _) => if tls { "443" } else { "80" },
        };
        if (own.is_some() || !port.is_empty()) && crate::port::parse(port.as_bytes()).is_none() {
            return None;
        }
        Some(Address { tls, name: name.to_string(), port: port.to_string() })
    }

    fn shown(&self) -> String {
        if self.name.contains(':') { format!("[{}]", self.name) } else { self.name.clone() }
    }

    /// `scheme://host:port`, as a person allows it.
    pub fn key(&self) -> String {
        format!("{}://{}:{}", if self.tls { "https" } else { "http" }, self.shown(), self.port)
    }

    /// The host as `K2_HOST` takes it.
    pub fn host(&self) -> String {
        if self.tls { format!("https://{}", self.shown()) } else { self.shown() }
    }
}

/// `_k2_not_an_address WHAT`. The text itself isn't shown.
pub fn not_an_address(what: &str) -> String {
    format!(
        concat!("Error: {} isn't an address ", product_name!(), " takes: http:// or https://, then a name or an IP address and an optional port, in letters, digits, dots, hyphens, underscores and colons."),
        what
    )
}

/// What an address is (`_k2_owner_place`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// This computer: `http://127.0.0.1` or `localhost` at the port K2
    /// published.
    Here,
    /// This computer's own name.
    Name,
    /// One a person allowed (never in an agent's session).
    Allowed,
    Other,
}

/// `_k2_owner_place`. No name but `localhost` is looked up.
pub fn place(at: &Address, home: &Path, session: bool) -> Place {
    let published = || crate::daemon::published(home).contains(&at.port);
    if !at.tls && matches!(at.name.as_str(), "127.0.0.1" | "localhost") {
        // No port: nothing can be sent yet, and the one found later is K2's.
        if (at.port.is_empty() || published()) && (at.name == "127.0.0.1" || localhost_is_loopback()) {
            return Place::Here;
        }
    } else if is_own_label(&at.name, home) && (matches!(at.port.as_str(), "80" | "443") || published()) {
        // The front's port, or the server's own.
        return Place::Name;
    }
    if !session && allowed(home, &at.key()) {
        return Place::Allowed;
    }
    Place::Other
}

/// `_k2_localhost_is_loopback`: every address the name has here is one. Looked
/// up, never connected to.
fn localhost_is_loopback() -> bool {
    use std::net::ToSocketAddrs;
    let Ok(all) = ("localhost", 0u16).to_socket_addrs() else { return false };
    let all: Vec<_> = all.collect();
    !all.is_empty() && all.iter().all(|a| a.ip().is_loopback())
}

/// `_K2_CURL_TRIES`: how often a refused connection is tried.
const TRIES: u32 = 4;

/// `_k2_answers_as_k2 PORT [TRIES]`: the server at `http://127.0.0.1:<port>`
/// answers `/boot-status` as K2 does, a server that is still starting too
/// (its phase says so). Asked without a token. A refused connection is tried
/// again as the shell's `_k2_curl` tries it, `tries` times, a second apart.
fn answers_as_k2(port: &str, tries: u32) -> bool {
    let Ok(p) = port.parse::<u16>() else { return false };
    let at = std::net::SocketAddr::from(([127, 0, 0, 1], p));
    for n in 0..tries {
        if n > 0 {
            std::thread::sleep(Duration::from_secs(1));
        }
        match std::net::TcpStream::connect_timeout(&at, Duration::from_secs(1)) {
            Ok(s) => return says_k2(s, port),
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => {}
            Err(_) => return false,
        }
    }
    false
}

/// `GET /boot-status` on `s`, read for at most 5 s: status 200, a phase K2
/// has, and its protocol's number.
fn says_k2(mut s: std::net::TcpStream, port: &str) -> bool {
    use std::io::Read;
    let end = std::time::Instant::now() + Duration::from_secs(5);
    let ask = format!("GET /boot-status HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: */*\r\nConnection: close\r\n\r\n");
    if s.set_write_timeout(Some(Duration::from_secs(5))).is_err() || s.write_all(ask.as_bytes()).is_err() {
        return false;
    }
    let (mut got, mut part) = (Vec::new(), [0u8; 8192]);
    loop {
        let left = end.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() || got.len() > 1 << 20 || s.set_read_timeout(Some(left)).is_err() {
            return false;
        }
        match s.read(&mut part) {
            Ok(0) | Err(_) => return is_k2s_answer(&got),
            Ok(n) => got.extend_from_slice(&part[..n]),
        }
        if is_k2s_answer(&got) {
            return true;
        }
    }
}

fn is_k2s_answer(got: &[u8]) -> bool {
    let text = String::from_utf8_lossy(got);
    let Some((head, body)) = text.split_once("\r\n\r\n") else { return false };
    let ok = head.starts_with("HTTP/1.") && head.split_whitespace().nth(1) == Some("200") && body.starts_with('{');
    let phase = ["starting", "migrating", "ready", "error"].iter().any(|p| body.contains(&format!("\"phase\":\"{p}\"")));
    let protocol = body.split("\"protocol\":").skip(1).any(|r| r.starts_with(|c: char| c.is_ascii_digit()));
    ok && phase && protocol
}

/// `_k2_is_own_label NAME`: `<a "subdomain" of tunnel.json>` under one of the
/// zones a server's name may be under
/// ([`k2_client::hosts::BOX_NAME_ZONE_SUFFIXES`]), or a name of this server in
/// `tunnel-names.json`, the list the daemon keeps for the tunnel token it has
/// now.
fn is_own_label(name: &str, home: &Path) -> bool {
    let Ok(text) = std::fs::read(home.join("tunnel.json")).map(|b| String::from_utf8_lossy(&b).into_owned()) else {
        return false;
    };
    let under = |label: &str| k2_client::hosts::BOX_NAME_ZONE_SUFFIXES.iter().any(|z| name.strip_suffix(z).is_some_and(|l| l.eq_ignore_ascii_case(label)));
    labels(&text).any(under) || listed_names(home, &text).iter().any(|n| n.eq_ignore_ascii_case(name))
}

/// The names in `tunnel-names.json`, when it was fetched with the token
/// `tunnel` (`tunnel.json`'s text) has.
fn listed_names(home: &Path, tunnel: &str) -> Vec<String> {
    use crate::out::json::{parse, Value};
    use sha2::{Digest, Sha256};
    let get = |v: &Value, key: &str| match v {
        Value::Object(pairs) => pairs.iter().rfind(|(k, _)| k.as_str() == Some(key)).map(|(_, v)| v.clone()),
        _ => None,
    };
    let text = |v: Option<Value>| match v {
        Some(Value::Str(t)) => t.as_str().map(str::to_string),
        _ => None,
    };
    let file = home.join("tunnel-names.json");
    let Some(list) = file.is_file().then(|| std::fs::read_to_string(&file).ok()).flatten().and_then(|t| parse(&t).ok()) else {
        return Vec::new();
    };
    let token = parse(tunnel).ok().and_then(|t| text(get(&t, "token"))).unwrap_or_default();
    let print: String = Sha256::digest(token.trim().as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
    if token.trim().is_empty() || text(get(&list, "owner")) != Some(print) {
        return Vec::new();
    }
    match get(&list, "names") {
        Some(Value::Array(names)) => names.iter().filter_map(|e| text(get(e, "fqdn"))).collect(),
        _ => Vec::new(),
    }
}

/// Every `"subdomain": "<label>"` of the text.
fn labels(text: &str) -> impl Iterator<Item = &str> {
    let ok = |c: char| c.is_ascii_alphanumeric() || c == '-';
    text.match_indices("\"subdomain\"").filter_map(move |(at, w)| {
        let rest = text[at + w.len()..].trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
        let (l, _) = rest.split_once('"')?;
        (!l.is_empty() && l.chars().all(ok)).then_some(l)
    })
}

fn hosts_file(home: &Path) -> PathBuf {
    home.join(HOSTS_FILE)
}

/// `_k2_owner_host_allowed KEY`: a link or anything but a file allows none.
pub fn allowed(home: &Path, key: &str) -> bool {
    let f = hosts_file(home);
    std::fs::symlink_metadata(&f).is_ok_and(|m| m.is_file()) && std::fs::read_to_string(&f).is_ok_and(|t| t.lines().any(|l| !l.is_empty() && l.trim_end_matches('\r') == key))
}

/// `_k2_owner_hosts_write add KEY`.
fn allow(home: &Path, key: &str) -> std::io::Result<()> {
    write_hosts(home, key, true)
}

/// `_k2_owner_hosts_write add|remove KEY`: the file with `key` in it once, or
/// not.
fn write_hosts(home: &Path, key: &str, add: bool) -> std::io::Result<()> {
    if key.is_empty() || !key.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "._:/-[]".contains(c)) {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    // A container or a new computer, with no server here yet.
    if !home.is_dir() {
        let mut make = std::fs::DirBuilder::new();
        make.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut make, 0o700);
        make.create(home)?;
    }
    let f = hosts_file(home);
    let old = match std::fs::symlink_metadata(&f) {
        Ok(m) if m.is_file() => std::fs::read_to_string(&f)?,
        Ok(_) => return Err(std::io::ErrorKind::InvalidInput.into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        // Can't be read: an error, never empty.
        Err(e) => return Err(e),
    };
    let mut text: String = old.lines().filter(|l| *l != key).map(|l| format!("{l}\n")).collect();
    if add {
        text.push_str(key);
        text.push('\n');
    }
    let tmp = home.join(format!("{HOSTS_FILE}.{}.{}", std::process::id(), crate::families::board::random_hex(8)));
    let mut open = std::fs::OpenOptions::new();
    // A new file, never one that is there.
    open.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
    let wrote = open.open(&tmp).and_then(|mut t| t.write_all(text.as_bytes())).and_then(|()| std::fs::rename(&tmp, &f));
    if wrote.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    wrote
}

/// The first line for an address the token doesn't go to.
pub fn no_token_line(key: &str) -> String {
    format!("Error: no token for {key}, so nothing was sent. Set K2_HOOK_TOKEN to one from that server; for this computer, use 127.0.0.1 and no K2_PORT.")
}

/// The second, for a person.
pub fn allow_line(key: &str) -> String {
    format!(concat!("If it's the same server as this computer's, under another address: ", cli_name!(), " daemon allow-host {}"), key)
}

/// The question.
pub fn question(key: &str) -> String {
    format!(concat!("Send this computer's ", product_name!(), " key to {}? Only if it's the same server. [y/N] "), key)
}

/// The line when this computer's server doesn't answer.
pub fn not_running_line(key: &str) -> String {
    format!(
        concat!("Error: ", product_name!(), " isn't running on this computer ({} is this computer), so nothing was sent. Start it: ", cli_name!(), " daemon start"),
        key
    )
}

/// Whether the run has the owner token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Key {
    /// The address takes it, when there is one and no token was given.
    Load,
    /// A given token, or none on this computer.
    No,
    /// This address gets none, and the run goes on: it prints help, needs no
    /// server, or is a `daemon` form.
    Withheld(String),
    /// This computer under its own name, and its server hasn't been heard yet:
    /// no token until it answers as K2 ([`hear`]).
    Unheard(String),
}

/// Where this run's requests and the owner token go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settled {
    pub host: String,
    /// Empty: none.
    pub port: String,
    pub key: Key,
    /// The address isn't this computer's.
    pub elsewhere: bool,
    /// A refused connection is never tried at another port: the address is
    /// used as it was named.
    pub port_fixed: bool,
}

/// Why a run goes nowhere as it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    /// `K2_HOST` is no address.
    NotAnAddress,
    /// The token may go to this key only if a person says so; then the run is
    /// the one in here.
    Ask(String, Settled),
}

/// What [`settle`] is told about the run.
pub struct Run<'a> {
    /// As [`crate::daemon::settings_with`] reads them.
    pub settings: &'a Settings,
    /// The first word of the command.
    pub verb: &'a str,
    /// The command needs the server (the shell's connection gate applies).
    pub gated: bool,
    /// The line only prints help.
    pub offline: bool,
}

/// `[ -s heartbeat.token ] || [ -s daemon.token ]`, when this run may use it.
fn is_there(s: &Settings) -> bool {
    !s.no_owner_fallback && FILES.iter().any(|f| std::fs::metadata(s.home.join(f)).is_ok_and(|m| m.len() > 0))
}

/// `_k2_settle_owner_token VERB GATED OFFLINE`, up to what asks, sends or ends
/// the run.
pub fn settle(run: &Run) -> Result<Settled, Stop> {
    let s = run.settings;
    let given = matches!(s.auth, Auth::Passport { .. });
    let port = s.port_text.clone().unwrap_or_default();
    let Some(at) = Address::parse(&s.host, Some(&port)) else {
        // A port that is none has its own refusal (the prelude's, exit 2),
        // which the command comes to without the token.
        return match Address::parse(&s.host, Some("")) {
            Some(_) => Ok(Settled { host: s.host.clone(), port, key: Key::Withheld(s.host.clone()), elsewhere: false, port_fixed: true }),
            None => Err(Stop::NotAnAddress),
        };
    };
    let place = place(&at, &s.home, s.session || given);
    let published = || crate::daemon::published_port(&s.home);
    let named = |key: Key, elsewhere: bool| Settled { host: at.host(), port: at.port.clone(), key, elsewhere, port_fixed: elsewhere };
    if given {
        if !s.own_address {
            return Ok(Settled { port_fixed: true, ..named(Key::No, place != Place::Here) });
        }
        // A session that still has the port from before a restart takes the
        // published one, where the owner token an Open tool may need goes. Not
        // while K2 still answers at its own.
        let moved = if place == Place::Other && is_there(s) && !answers_as_k2(&at.port, 1) { published() } else { None };
        let here = named(Key::No, false);
        return Ok(Settled { port: moved.unwrap_or_else(|| here.port.clone()), ..here });
    }
    let host = crate::daemon::DEFAULT_HOST.to_string();
    match place {
        Place::Here => Ok(Settled { host, ..named(Key::Load, false) }),
        // No token here to send: as it was named.
        Place::Name if !is_there(s) => Ok(named(Key::No, false)),
        Place::Name => Ok(Settled { host, port: published().unwrap_or_default(), ..named(Key::Unheard(at.key()), false) }),
        _ if !is_there(s) => Ok(named(Key::No, true)),
        Place::Allowed => Ok(named(Key::Load, true)),
        Place::Other if !run.gated || run.offline || run.verb == "daemon" => Ok(named(Key::Withheld(at.key()), true)),
        Place::Other => Err(Stop::Ask(at.key(), named(Key::Load, true))),
    }
}

fn say(line: &str) {
    let mut err = std::io::stderr().lock();
    let _ = err.write_all(line.as_bytes());
    let _ = err.flush();
}

/// `_k2_owner_token_may_go`: allowed already, or a person at the terminal
/// says so now. Else the lines, and false.
fn may_go(home: &Path, key: &str, session: bool) -> bool {
    if !session {
        if allowed(home, key) {
            return true;
        }
        if crate::prompt::stdin_is_tty() && crate::prompt::stderr_is_tty() {
            say(&question(key));
            let answer = crate::prompt::read_line_in_prelude();
            if is_yes(answer.expose()) {
                if allow(home, key).is_err() {
                    say(&format!(
                        concat!("warning: the answer could not be kept in {}, so ", product_name!(), " asks again next time.\n"),
                        hosts_file(home).display()
                    ));
                }
                return true;
            }
        }
    }
    say(&format!("{}\n", no_token_line(key)));
    if !session {
        say(&format!("{}\n", allow_line(key)));
    }
    false
}

/// The question's yes. A Windows console ends a line with `\r\n`.
fn is_yes(answer: &[u8]) -> bool {
    matches!(answer.strip_suffix(b"\r").unwrap_or(answer), b"y" | b"Y" | b"yes" | b"Yes" | b"YES")
}

static ONCE: OnceLock<Settled> = OnceLock::new();
static HEARD: OnceLock<bool> = OnceLock::new();

/// The run goes without the owner token so far, for its address's sake
/// ([`Key::Withheld`], [`Key::Unheard`]): `_K2_OWNER_WITHHELD`,
/// `_K2_OWNER_UNHEARD`.
pub fn withheld() -> Option<&'static str> {
    match ONCE.get() {
        Some(Settled { key: Key::Withheld(k) | Key::Unheard(k), .. }) => Some(k),
        _ => None,
    }
}

/// `K2_HOST` or `K2_PORT` names another server (`_K2_ELSEWHERE`).
pub fn elsewhere() -> bool {
    ONCE.get().is_some_and(|t| t.elsewhere)
}

/// `_k2_hear_this_computer` without a client: under its own name
/// ([`Key::Unheard`]) this computer's server must answer as K2 before anything
/// is sent there. Asked once. False, with the line, when it doesn't.
pub fn heard() -> bool {
    let Some(Settled { key: Key::Unheard(name), port, .. }) = ONCE.get() else { return true };
    if !*HEARD.get_or_init(|| answers_as_k2(port, TRIES)) {
        say(&format!("{}\n", not_running_line(name)));
        return false;
    }
    true
}

/// The run has the owner token of this computer.
pub fn has_owner_token() -> bool {
    matches!(ONCE.get(), Some(Settled { key: Key::Load, .. })) || hear_quietly()
}

/// This computer's server answered as K2, where that was asked.
fn hear_quietly() -> bool {
    HEARD.get() == Some(&true)
}

/// `_k2_hear_this_computer`, before a `daemon` form sends anything: under its
/// own name ([`Key::Unheard`]) this computer has the owner token once its server
/// answers as K2, and so has `client`. Asked once. False, with the line, when
/// it doesn't answer so.
pub fn hear(s: &Settings, client: &mut crate::transport::Client) -> bool {
    if !heard() {
        return false;
    }
    if client.auth == Auth::None {
        if let Some(t) = read(&s.home, &FILES) {
            client.auth = Auth::Owner(t);
            client.owner_from_disk = true;
        }
    }
    true
}

/// This run's answer, found once, from the settings as they are set. Ends the
/// command (exit 1) when the token may not go where it points, the address is
/// none, or this computer's server doesn't answer.
pub fn settled(s: &Settings) -> &'static Settled {
    ONCE.get_or_init(|| {
        let args: Vec<OsString> = std::env::args_os().skip(1).collect();
        let offline = crate::passport::is_offline(&args);
        let text: Vec<std::borrow::Cow<'_, str>> = args.iter().map(|a| a.to_string_lossy()).collect();
        let words: Vec<&str> = text.iter().map(|w| w.as_ref()).collect();
        let verb = words.first().copied().unwrap_or_default();
        // `postal send` and `route` skip that gate and still send.
        let gated = !crate::front_gate::conn_gate_skipped(&words) || matches!(words[..], ["postal", "send" | "route", ..]);
        let end = |line: &str| -> ! {
            say(&format!("{line}\n"));
            std::process::exit(Exit::Error.code())
        };
        match settle(&Run { settings: s, verb, gated, offline }) {
            Ok(Settled { key: Key::Unheard(name), port, host, elsewhere, port_fixed }) if verb != "daemon" => {
                let must = gated && !offline;
                let key = if answers_as_k2(&port, if must { TRIES } else { 1 }) {
                    Key::Load
                } else if must {
                    end(&not_running_line(&name))
                } else {
                    Key::Unheard(name)
                };
                Settled { key, port, host, elsewhere, port_fixed }
            }
            Ok(t) => t,
            Err(Stop::NotAnAddress) if offline => nowhere(s),
            Err(Stop::NotAnAddress) => end(&not_an_address("K2_HOST")),
            Err(Stop::Ask(key, t)) => {
                if !may_go(&s.home, &key, s.session) {
                    std::process::exit(Exit::Error.code());
                }
                t
            }
        }
    })
}

/// A help line whose `K2_HOST` is no address: a name no server has.
fn nowhere(s: &Settings) -> Settled {
    let port = s.port_text.clone().unwrap_or_default();
    Settled {
        key: Key::Withheld(format!("http://address.invalid:{port}")),
        host: "address.invalid".into(),
        port,
        elsewhere: true,
        port_fixed: true,
    }
}

/// The daemon is at an IPv6 address over https: the shell's to send
/// (`K2_HOST`, `K2_PORT` as they are set).
pub fn for_the_shell(host: &str, port: &str) -> bool {
    Address::parse(host, Some(port)).is_some_and(|a| a.tls && a.name.contains(':'))
}

/// The settings with [`settled`] in them: where the requests go, and the
/// owner token when the address takes it.
pub fn apply(s: Settings) -> Settings {
    let t = settled(&s).clone();
    with(s, t)
}

/// [`apply`] for settings that aren't this process's (a page's, a test's):
/// nothing is asked and nothing ends; an address that needs a yes gets no
/// token.
pub fn quiet(s: Settings) -> Settings {
    match settle(&Run { settings: &s, verb: "", gated: false, offline: true }) {
        Ok(t) => with(s, t),
        Err(_) => s,
    }
}

fn with(mut s: Settings, t: Settled) -> Settings {
    s.host = t.host;
    s.port_fixed = t.port_fixed;
    if s.port_text.as_deref().unwrap_or_default() != t.port {
        s.port = t.port.parse().ok();
        s.port_text = (!t.port.is_empty()).then_some(t.port);
    }
    if t.key == Key::Load && !s.no_owner_fallback && s.auth == Auth::None {
        if let Some(t) = read(&s.home, &FILES) {
            s.auth = Auth::Owner(t);
            s.owner_from_disk = true;
        }
    }
    s
}

/// `_k2_owner_token_for_url URL [FILE…]`: the owner token for a command that
/// names its own address, and where it goes (`url`, or
/// `http://127.0.0.1:<port>` for this computer). `None`, the lines said: it
/// doesn't go there. An empty token: there is none on this computer.
pub fn token_for_url(s: &Settings, url: &str, files: &[&str]) -> Option<(String, String)> {
    let Some(at) = Address::parse(url, None) else {
        say(&format!("{}\n", not_an_address("this")));
        return None;
    };
    let mut base = url.strip_suffix('/').unwrap_or(url).to_string();
    if !is_there(s) {
        return Some((String::new(), base));
    }
    let session = s.session || matches!(s.auth, Auth::Passport { .. });
    match place(&at, &s.home, session) {
        Place::Here => base = format!("http://127.0.0.1:{}", at.port),
        Place::Name => {
            let port = crate::daemon::published_port(&s.home).unwrap_or_default();
            if !answers_as_k2(&port, TRIES) {
                say(&format!("{}\n", not_running_line(&at.key())));
                return None;
            }
            base = format!("http://127.0.0.1:{port}");
        }
        Place::Allowed => {}
        Place::Other => {
            if !may_go(&s.home, &at.key(), session) {
                return None;
            }
        }
    }
    Some((read_stripped(&s.home, files), base))
}

/// `cmd_daemon_allow_host`: `daemon allow-host [<address>] [--remove
/// <address>]`.
pub fn allow_host(s: &Settings, words: &[String]) -> Exit {
    let usage = |line: String| {
        crate::out::stderr_line(&line);
        Exit::Usage
    };
    let say = |line: String| match crate::out::stdout_line(&line) {
        Ok(()) => Exit::Ok,
        Err(e) => crate::out::after_stdout_error(&e),
    };
    let (mut url, mut remove) = ("", false);
    for w in words {
        match w.as_str() {
            "--remove" => remove = true,
            f if f.starts_with('-') => return usage(format!("daemon allow-host: unknown argument: {f}")),
            _ if !url.is_empty() => return usage("daemon allow-host: one address at a time".into()),
            u => url = u,
        }
    }
    let file = hosts_file(&s.home);
    if url.is_empty() {
        if remove {
            return usage("daemon allow-host: --remove needs an address".into());
        }
        // Only lines that can be an address, whatever is in the file.
        let plain = |l: &&str| {
            l.strip_prefix("https://").or_else(|| l.strip_prefix("http://")).is_some_and(|r| {
                !r.is_empty() && r.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "._:-[]".contains(c))
            })
        };
        let list = std::fs::symlink_metadata(&file).ok().filter(|m| m.is_file()).and_then(|_| std::fs::read(&file).ok()).map(|b| {
            String::from_utf8_lossy(&b).lines().map(|l| l.trim_end_matches('\r')).filter(plain).map(|l| format!("{l}\n")).collect::<String>()
        });
        return match list.filter(|t| !t.is_empty()) {
            Some(t) => match crate::out::stdout(&t) {
                Ok(()) => Exit::Ok,
                Err(e) => crate::out::after_stdout_error(&e),
            },
            None => say("No address is allowed: this computer's key stays on this computer.".into()),
        };
    }
    if s.session || matches!(s.auth, Auth::Passport { .. }) {
        crate::out::stderr_line("Error: which addresses get this computer's key is a person's choice, not an agent's session's.");
        return Exit::Refused;
    }
    let Some(at) = Address::parse(url, None).map(|a| a.key()) else {
        return usage(not_an_address("this"));
    };
    if file.is_file() && std::fs::File::open(&file).is_err() {
        crate::out::stderr_line(&format!("Error: couldn't read {}, so nothing was changed", file.display()));
        return Exit::Error;
    }
    if remove && !allowed(&s.home, &at) {
        return say(format!("Not allowed before: {}", at));
    }
    if write_hosts(&s.home, &at, !remove).is_err() {
        crate::out::stderr_line(&format!("Error: couldn't write {}", file.display()));
        return Exit::Error;
    }
    say(if remove { format!("Removed: {}", at) } else { format!("Allowed: this computer's key may go to {}", at) })
}

#[cfg(test)]
#[path = "owner_host_tests.rs"]
mod tests;
