//! Which published service made this owner-token call? (0.46.0 grace)
//!
//! Every published `--cmd` service leads its own session (`setsid`), so
//! everything it starts shares its session id. For a loopback request that
//! carries the owner token, the daemon finds the client socket in
//! `/proc/net/tcp{,6}` (its local address and port are the request's peer,
//! its remote ones the daemon's), then the process holding that socket inode
//! among the processes whose session is a live service's. The hit is counted per
//! (service, route) in `app_owner_token_uses`, and refused when the service
//! runs in clean mode (how an App runs, opted into early).
//!
//! **Its database address (0.47.7).** Since 0.46.11 `GET /cli/db/dsn` leaves
//! the password out, for the people and agents whose terminal would show it.
//! A service that asks for its own workspace's address at its start is
//! neither: attributed here, it gets the whole one
//! ([`whole_dsn_for_a_service`]), and so from `POST /cli/db/create`, which
//! answers with it too ([`whole_create_for_a_service`]). So those two routes
//! are always looked up anew, and they wait for a service that is just being
//! started, or taken up again at the daemon's start.
//!
//! **One answer per connection.** A connection's other end is one process
//! for as long as it lives, so the other routes reuse the answer its first
//! call found ([`conn_scope`]), never another connection's.
//!
//! **Linux only.** On macOS nothing is attributed (Apps run walled on
//! Linux only); the warnings there rely on the code scan.
//! **Honest limit:** a child that calls `setsid` itself leaves the
//! service's session and isn't attributed; the scan still names any
//! `daemon.token` read in its code.

use std::cell::RefCell;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use k2_core::brand::{CLI_NAME, PRODUCT_NAME};

tokio::task_local! {
    /// This connection's service, once a call on it was looked up.
    static CONN: RefCell<Option<Option<Service>>>;
}

/// Run one TCP connection with its own answer slot (the dispatcher's loop).
/// Not an `async fn` (see `slow_request::scope`).
pub fn conn_scope<F: std::future::Future>(f: F) -> impl std::future::Future<Output = F::Output> {
    CONN.scope(RefCell::new(None), f)
}

/// A workspace database's address: its answer differs for a service.
pub const DSN_ROUTE: &str = "/cli/db/dsn";
/// Makes the workspace's database, or says the one there is, with its
/// address (since 0.46.10 without the password): the same for a service.
pub const CREATE_ROUTE: &str = "/cli/db/create";

/// Does `path` answer with a database's address?
fn gives_an_address(path: &str) -> bool {
    matches!(path, DSN_ROUTE | CREATE_ROUTE)
}

/// Is this a counted service's call, and `asked` the workspace it was
/// published from? Reads the database.
fn asks_for_its_own(verdict: &Verdict, asked: Option<&str>) -> bool {
    let Verdict::Counted { project_id, .. } = verdict else { return false };
    crate::caller_workspace::resolve_caller_workspace(None, asked).is_ok_and(|w| w.workspace_uuid == *project_id)
}
/// How long a call for an address waits for a service being started to be
/// known by its pid (a database write away from its spawn).
const START_WAIT: Duration = Duration::from_secs(3);

/// A live `--cmd` service.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Service {
    id: String,
    /// The workspace it was published from.
    project_id: String,
}

/// What a call can reuse of its connection's answer: nothing for one that
/// asks for an address.
fn reuse(path: &str, kept: Option<Option<Service>>) -> Option<Option<Service>> {
    kept.filter(|_| !gives_an_address(path))
}

/// What the dispatcher does with an owner-token call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Not from a published service (or not attributable): carry on.
    NotAnApp,
    /// From service `id` of workspace `project_id`: counted; carry on
    /// (0.46.0 removes nothing).
    Counted { service_id: String, project_id: String },
    /// From a clean-mode service: refuse.
    Refuse { service_id: String, name: String },
    /// Not known yet: the daemon is still taking up the services that
    /// outlived the last one. Ask again.
    TryAgain,
}

/// The live `--cmd` services by session id (= the child's pid).
fn live_cmd_sessions() -> HashMap<i32, Service> {
    let children = crate::publish_runtime::live_children();
    if children.is_empty() {
        return HashMap::new();
    }
    let db = k2_core::db::shared();
    let conn = db.lock();
    let mut out = HashMap::new();
    for (project, name, pid) in children {
        if let Ok(Some(row)) = k2_core::published_services::get_by_project_name(&conn, &project, &name) {
            if row.kind != "skin" && row.cmd != k2_core::published_services::CMD_APP_SENTINEL {
                out.insert(pid, Service { id: row.id, project_id: project });
            }
        }
    }
    out
}

/// Owner-token tracing on this box, for status and the CLI: `"on"` on
/// Linux; elsewhere it says it isn't available (Linux
/// only for now; never silence on a Mac).
pub const fn availability() -> &'static str {
    if cfg!(target_os = "linux") {
        "on"
    } else if cfg!(target_os = "macos") {
        "not available on macOS"
    } else {
        "not available on this OS (Linux only)"
    }
}

/// Said next to [`availability`] when tracing is off: what still works.
pub const UNAVAILABLE_NOTE: &str = "owner-token calls are traced on Linux only for now; \
the code scan still names any read of ~/.k2/daemon.token; clean mode still cleans the environment but can't refuse \
owner-token calls it can't trace";

/// Cheap, non-blocking: could this call come from a published service at
/// all? (Linux, a connection from this computer, at least one live child.) The dispatcher skips
/// the blocking lookup otherwise.
pub fn worth_checking(peer: SocketAddr) -> bool {
    cfg!(target_os = "linux")
        && peer.ip().to_canonical().is_loopback()
        && (crate::publish_runtime::starts().0 > 0 || !crate::publish_runtime::live_children().is_empty())
}

/// [`owner_token_call`] off the request's own thread, with what this
/// connection found before.
pub async fn judge(peer: SocketAddr, local: SocketAddr, path: &str) -> Verdict {
    let kept = reuse(path, CONN.try_with(|c| c.borrow().clone()).ok().flatten());
    let path = path.to_string();
    let (verdict, keep) = crate::rt::spawn_blocking(move || attribute(peer, local, &path, kept)).await.unwrap_or((Verdict::TryAgain, None));
    if let Some(found) = keep {
        let _ = CONN.try_with(|c| *c.borrow_mut() = Some(found));
    }
    verdict
}

/// The answer to a call nobody can attribute yet.
pub fn try_again_body() -> String {
    serde_json::json!({
        "error": {
            "code": "try_again",
            "hint": format!("{PRODUCT_NAME} is taking up its published services after its start: ask again in a moment"),
        }
    })
    .to_string()
}

/// A published service asks, with the owner token, for the address its own
/// workspace has (its database, or one shared with it): answer as with
/// `reveal`, password included. Another workspace's, a test database's and
/// the migrator's stay as they are for everyone, and so does a request that
/// names `reveal` itself, whatever it says. Reads the database: call from a
/// blocking task.
pub fn whole_dsn_for_a_service(verdict: &Verdict, path: &str, params: &mut HashMap<String, String>) {
    if path != DSN_ROUTE || params.contains_key("reveal") || crate::sql_routes::query_requests_test_or_migrator(params) {
        return;
    }
    let asked = params.get("project").or_else(|| params.get("project_path")).cloned();
    if asks_for_its_own(verdict, asked.as_deref()) {
        params.insert("reveal".to_string(), "1".to_string());
    }
}

/// [`whole_dsn_for_a_service`] for `POST /cli/db/create`, whose answer has
/// the address of the database it made or found: whether it has the
/// password. The daemon hands this to the create itself
/// (`create_with_the_whole_address`); the body is never asked. A test
/// database's answer has none for anyone, and a body that names `reveal`
/// gets the answer everyone gets.
pub fn whole_create_for_a_service(verdict: &Verdict, path: &str, body: &[u8]) -> bool {
    if path != CREATE_ROUTE || !matches!(verdict, Verdict::Counted { .. }) || crate::sql_routes::body_requests_test(body) {
        return false;
    }
    let Ok(serde_json::Value::Object(said)) = serde_json::from_slice::<serde_json::Value>(body) else { return false };
    !said.contains_key("reveal") && asks_for_its_own(verdict, said.get("project").and_then(|p| p.as_str()))
}

/// What [`service_now`] found, and whether it is final: no start was under
/// way, or the one it waited for ended.
struct Found {
    service: Option<Service>,
    settled: bool,
}

/// The service behind a call, looked up now. While a service is being
/// started its pid may not be known yet, so a call nobody matches looks again
/// when a start ends, for at most `wait`. Holds nothing while it waits.
/// `None` while the daemon is still taking up the services that outlived the
/// last one.
fn service_now(peer: SocketAddr, local: SocketAddr, wait: Duration) -> Option<Found> {
    let until = Instant::now() + wait;
    loop {
        // Read before the lookup: a start that ended in between is in it.
        let (starting, ended) = crate::publish_runtime::starts();
        let sessions = live_cmd_sessions();
        let service = if sessions.is_empty() { None } else { os::find_service(peer, local, &sessions) };
        if service.is_some() || starting == 0 {
            return Some(Found { service, settled: true });
        }
        if Instant::now() >= until {
            return (!crate::publish_runtime::boot_reattach_pending()).then_some(Found { service, settled: false });
        }
        crate::publish_runtime::wait_for_a_start_to_end(ended, until);
    }
}

/// Attribute (and count) an owner-token call that arrived on `local` from
/// `peer`. Blocking (reads `/proc`): call from a blocking task.
pub fn owner_token_call(peer: SocketAddr, local: SocketAddr, path: &str) -> Verdict {
    attribute(peer, local, path, None).0
}

/// [`owner_token_call`] with what the call's connection found before
/// (`kept`), and what it may keep for its next calls.
fn attribute(peer: SocketAddr, local: SocketAddr, path: &str, kept: Option<Option<Service>>) -> (Verdict, Option<Option<Service>>) {
    attribute_within(peer, local, path, kept, START_WAIT)
}

fn attribute_within(peer: SocketAddr, local: SocketAddr, path: &str, kept: Option<Option<Service>>, wait: Duration) -> (Verdict, Option<Option<Service>>) {
    if !peer.ip().to_canonical().is_loopback() {
        return (Verdict::NotAnApp, None);
    }
    let (service, keep) = match kept {
        Some(v) => (v, None),
        None => match service_now(peer, local, wait) {
            None => return (Verdict::TryAgain, None),
            Some(Found { service, settled }) => {
                let keep = settled.then(|| service.clone());
                (service, keep)
            }
        },
    };
    if service.is_none() && gives_an_address(path) {
        unrecognised_inside_a_service(peer, local, path);
    }
    let Some(Service { id: service_id, project_id }) = service else { return (Verdict::NotAnApp, keep) };
    let clean = crate::vault::publish_env::is_clean_mode(&service_id);
    record(&service_id, path, clean);
    if clean {
        let name = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            k2_core::published_services::get_by_id(&conn, &service_id).ok().flatten().map(|r| r.name).unwrap_or_default()
        };
        return (Verdict::Refuse { service_id, name }, keep);
    }
    (Verdict::Counted { service_id, project_id }, keep)
}

/// Of the `--cmd` services K5 records as running (`recorded`: id, the pid
/// their row holds), the one a caller of `session`, with these processes
/// above it (`lineage`: itself first), is inside.
fn recorded_service_of(session: i32, lineage: &[i32], recorded: &[(String, i32)]) -> Option<String> {
    recorded.iter().find(|(_, pid)| *pid > 0 && (*pid == session || lineage.contains(pid))).map(|(id, _)| id.clone())
}

/// A call for a database address that no live service was found for, from a
/// process inside a service K5 records as running: the log says so, with the
/// caller's pid and session, the service and the starts under way, never
/// the address. Which service, if any. Reads `/proc` and the database:
/// call from a blocking task.
fn unrecognised_inside_a_service(peer: SocketAddr, local: SocketAddr, path: &str) -> Option<String> {
    let (pid, session, lineage) = os::caller_lineage(peer, local)?;
    let recorded: Vec<(String, i32)> = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::published_services::list_desired_running(&conn)
            .unwrap_or_default()
            .into_iter()
            .filter(|r| r.kind != "skin" && r.cmd != k2_core::published_services::CMD_APP_SENTINEL)
            .filter_map(|r| Some((r.id, i32::try_from(r.pid?).ok()?)))
            .collect()
    };
    let service_id = recorded_service_of(session, &lineage, &recorded)?;
    static SAID: std::sync::Mutex<Option<HashMap<String, Said>>> = std::sync::Mutex::new(None);
    let more = {
        let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
        may_say(said.get_or_insert_with(HashMap::new), &service_id, Instant::now())
    };
    if let Some(more) = more {
        let (starting, ended) = crate::publish_runtime::starts();
        k2_core::log_debug!(
            "[apps] a call on {} from pid {pid} (session {session}) inside published service {service_id} was not known as the service's: {starting} start(s) under way, {ended} ended{}",
            k2_core::app_grace::token_uses::clean_route(path),
            if more > 0 { format!("; {more} more such call(s) in the minute before") } else { String::new() }
        );
    }
    Some(service_id)
}

/// How often [`unrecognised_inside_a_service`] says so: once a minute per
/// service at most, with how many it didn't say in between.
const SAY_EVERY: Duration = Duration::from_secs(60);

/// A service's last line, and the calls since that weren't said.
struct Said {
    at: Instant,
    held: u64,
}

/// Should the line for `service` be said `now`? `Some(held)` with the calls
/// that weren't said since its last line; `None` within a minute of it.
fn may_say(said: &mut HashMap<String, Said>, service: &str, now: Instant) -> Option<u64> {
    match said.get_mut(service) {
        Some(s) if now.saturating_duration_since(s.at) < SAY_EVERY => {
            s.held += 1;
            None
        }
        Some(s) => {
            let held = s.held;
            *s = Said { at: now, held: 0 };
            Some(held)
        }
        None => {
            said.insert(service.to_string(), Said { at: now, held: 0 });
            Some(0)
        }
    }
}

fn record(service_id: &str, path: &str, refused: bool) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    if let Err(e) = k2_core::app_grace::token_uses::record(&conn, service_id, path, refused, k2_core::deploy::now()) {
        k2_core::log_debug!("[apps] owner-token use for {service_id}: {e}");
    }
    k2_core::log_debug!(
        "[apps] owner token used by published service {service_id} on {}{}",
        k2_core::app_grace::token_uses::clean_route(path),
        if refused { " (refused: clean mode)" } else { "" }
    );
}

/// The refusal body for a clean-mode service.
pub fn refusal_body(service_id: &str, name: &str) -> String {
    serde_json::json!({
        "error": {
            "code": "owner_token_from_app",
            "hint": format!(
                "{name} runs in clean mode (how an App runs): Apps can't use the owner token. \
                 Use the App key {PRODUCT_NAME} granted it ($K2_SECRETS_DIR/K2_APP_KEY) on /v1/apps/$K2_APP_ID/…, \
                 or turn clean mode off: {CLI_NAME} app clean-mode {name} off"
            ),
            "app": service_id,
        }
    })
    .to_string()
}

/// Also the agent walls' `/proc` fallback (`agent_walls_owner_token`).
#[cfg(target_os = "linux")]
pub(crate) use os::client_inode;

#[cfg(target_os = "linux")]
mod os {
    use std::collections::HashMap;
    use std::net::{IpAddr, SocketAddr};

    use super::Service;

    /// An address as IPv4 where it is one: a socket of the IPv6 family
    /// writes `127.0.0.1` as `::ffff:127.0.0.1`.
    fn plain(a: SocketAddr) -> SocketAddr {
        SocketAddr::new(a.ip().to_canonical(), a.port())
    }

    /// An address of `/proc/net/tcp{,6}`: 32-bit words in the machine's byte
    /// order, in hex, and the port.
    fn table_addr(s: &str) -> Option<SocketAddr> {
        let (ip, port) = s.split_once(':')?;
        let port = u16::from_str_radix(port, 16).ok()?;
        let word = |n: usize| u32::from_str_radix(ip.get(n * 8..n * 8 + 8)?, 16).ok().map(u32::to_ne_bytes);
        let ip = match ip.len() {
            8 => IpAddr::from(word(0)?),
            32 => {
                let mut b = [0u8; 16];
                for n in 0..4 {
                    b[n * 4..n * 4 + 4].copy_from_slice(&word(n)?);
                }
                IpAddr::from(b)
            }
            _ => return None,
        };
        Some(plain(SocketAddr::new(ip, port)))
    }

    /// The inode of the client end of a TCP connection on this computer: the
    /// row from `peer` to `local`, address and port. A row without a socket
    /// (`TIME_WAIT`, an inode of 0) is an earlier connection's: passed over.
    pub(crate) fn client_inode(table: &str, peer: SocketAddr, local: SocketAddr) -> Option<u64> {
        let ends = (Some(plain(peer)), Some(plain(local)));
        table.lines().skip(1).find_map(|line| {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() < 10 || f[3] == "06" || (table_addr(f[1]), table_addr(f[2])) != ends {
                return None;
            }
            f[9].parse().ok().filter(|i| *i != 0)
        })
    }

    fn session_of(pid: &str) -> Option<i32> {
        let s = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        // After the `(comm)` field: state ppid pgrp session …
        let rest = &s[s.rfind(')')? + 1..];
        rest.split_whitespace().nth(3)?.parse().ok()
    }

    fn holds_inode(pid: &str, needle: &str) -> bool {
        let Ok(rd) = std::fs::read_dir(format!("/proc/{pid}/fd")) else { return false };
        rd.flatten().any(|e| std::fs::read_link(e.path()).is_ok_and(|l| l.as_os_str() == needle))
    }

    fn parent_of(pid: &str) -> Option<i32> {
        let s = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        // After the `(comm)` field: state ppid …
        s[s.rfind(')')? + 1..].split_whitespace().nth(1)?.parse().ok()
    }

    /// The process holding the client end of the connection from `peer` to
    /// `local`: its pid, its session, and it with the processes above it
    /// (at most 64).
    pub(super) fn caller_lineage(peer: SocketAddr, local: SocketAddr) -> Option<(i32, i32, Vec<i32>)> {
        let inode = ["/proc/net/tcp", "/proc/net/tcp6"]
            .iter()
            .filter_map(|p| std::fs::read_to_string(p).ok())
            .find_map(|t| client_inode(&t, peer, local))?;
        let needle = format!("socket:[{inode}]");
        let holder = std::fs::read_dir("/proc").ok()?.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).find(|pid| pid.bytes().all(|b| b.is_ascii_digit()) && holds_inode(pid, &needle))?;
        let session = session_of(&holder)?;
        let mut lineage: Vec<i32> = vec![holder.parse().ok()?];
        while lineage.len() < 64 {
            match parent_of(&lineage[lineage.len() - 1].to_string()) {
                Some(p) if p > 1 => lineage.push(p),
                _ => break,
            }
        }
        Some((lineage[0], session, lineage))
    }

    pub(super) fn find_service(peer: SocketAddr, local: SocketAddr, sessions: &HashMap<i32, Service>) -> Option<Service> {
        let inode = ["/proc/net/tcp", "/proc/net/tcp6"]
            .iter()
            .filter_map(|p| std::fs::read_to_string(p).ok())
            .find_map(|t| client_inode(&t, peer, local))?;
        let needle = format!("socket:[{inode}]");
        let rd = std::fs::read_dir("/proc").ok()?;
        for e in rd.flatten() {
            let name = e.file_name();
            let pid = name.to_string_lossy();
            if !pid.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            let Some(sid) = session_of(&pid) else { continue };
            let Some(service) = sessions.get(&sid) else { continue };
            if holds_inode(&pid, &needle) {
                return Some(service.clone());
            }
        }
        None
    }
}

#[cfg(not(target_os = "linux"))]
mod os {
    use std::collections::HashMap;
    use std::net::SocketAddr;

    use super::Service;

    pub(super) fn find_service(_peer: SocketAddr, _local: SocketAddr, _sessions: &HashMap<i32, Service>) -> Option<Service> {
        None
    }

    pub(super) fn caller_lineage(_peer: SocketAddr, _local: SocketAddr) -> Option<(i32, i32, Vec<i32>)> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The starts under way are the process's, and `cargo test` runs the
    /// tests of one process side by side. A test that sets one, or needs that
    /// there is none, holds this: one such test at a time. Dropped, it ends a
    /// boot the test left under way.
    struct OwnStarts(#[allow(dead_code)] std::sync::MutexGuard<'static, ()>);

    impl OwnStarts {
        fn hold() -> Self {
            static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
            Self(ONE.lock().unwrap_or_else(|e| e.into_inner()))
        }
    }

    impl Drop for OwnStarts {
        fn drop(&mut self) {
            crate::publish_runtime::boot_reattach_ends();
        }
    }

    #[test]
    fn nothing_is_attributed_without_live_services_or_off_loopback() {
        let lan: SocketAddr = "192.168.1.9:50000".parse().unwrap();
        let local: SocketAddr = "127.0.0.1:4000".parse().unwrap();
        assert_eq!(owner_token_call(lan, local, "/cli/thread"), Verdict::NotAnApp);
    }

    #[test]
    fn tracing_is_linux_only_and_a_mac_says_so() {
        // Linux only for now; never silence elsewhere.
        if cfg!(target_os = "linux") {
            assert_eq!(availability(), "on");
        } else if cfg!(target_os = "macos") {
            assert_eq!(availability(), "not available on macOS");
            let peer: SocketAddr = "127.0.0.1:50000".parse().unwrap();
            assert!(!worth_checking(peer), "nothing is traced on a Mac");
        } else {
            assert!(availability().starts_with("not available"), "{}", availability());
        }
        assert!(UNAVAILABLE_NOTE.contains("Linux only"), "{UNAVAILABLE_NOTE}");
    }

    #[test]
    fn refusal_names_the_app_key_and_the_way_back() {
        let b = refusal_body("svc-1", "jobs");
        let v: serde_json::Value = serde_json::from_str(&b).unwrap();
        assert_eq!(v["error"]["code"], "owner_token_from_app");
        let hint = v["error"]["hint"].as_str().unwrap();
        assert!(hint.contains("K2_APP_KEY") && hint.contains(&format!("{CLI_NAME} app clean-mode jobs off")), "{hint}");
    }

    fn service(id: &str) -> Service {
        Service { id: id.into(), project_id: "ws-of-it".into() }
    }

    /// Only a counted service's call for its own workspace's address gets
    /// `reveal`, and never over what the request says itself.
    #[test]
    fn only_a_counted_service_gets_its_own_workspaces_whole_address() {
        let _db = k2_core::db::scoped_for_test();
        {
            let h = k2_core::db::shared();
            let conn = h.lock();
            for ws in ["ws-of-it", "ws-other"] {
                conn.execute("INSERT INTO projects (id, name, path) VALUES (?1, ?1, '/tmp/' || ?1)", [ws]).unwrap();
            }
        }
        let counted = Verdict::Counted { service_id: "svc".into(), project_id: "ws-of-it".into() };
        let refused = Verdict::Refuse { service_id: "svc".into(), name: "jobs".into() };
        let reveal = |v: &Verdict, path: &str, said: &[(&str, &str)]| {
            let mut p: HashMap<String, String> = said.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
            whole_dsn_for_a_service(v, path, &mut p);
            p.remove("reveal")
        };
        for own in ["ws-of-it", "/tmp/ws-of-it"] {
            assert_eq!(reveal(&counted, DSN_ROUTE, &[("project", own)]).as_deref(), Some("1"), "{own}");
            assert_eq!(reveal(&counted, DSN_ROUTE, &[("project", own), ("db", "shared")]).as_deref(), Some("1"), "{own}: a named one");
        }
        for said in ["0", "false", "", "1"] {
            assert_eq!(reveal(&counted, DSN_ROUTE, &[("project", "ws-of-it"), ("reveal", said)]).as_deref(), Some(said), "the request's own word stands");
        }
        for as_for_everyone in [
            &[("project", "ws-other")][..],
            &[("project", "no-such-workspace")],
            &[],
            &[("project", "ws-of-it"), ("test", "1")],
            &[("project", "ws-of-it"), ("test", "1"), ("actor", "migrator")],
            &[("project", "ws-of-it"), ("actor", "migrator")],
        ] {
            assert_eq!(reveal(&counted, DSN_ROUTE, as_for_everyone), None, "{as_for_everyone:?}");
        }
        assert_eq!(reveal(&Verdict::NotAnApp, DSN_ROUTE, &[("project", "ws-of-it")]), None);
        assert_eq!(reveal(&refused, DSN_ROUTE, &[("project", "ws-of-it")]), None);
        assert_eq!(reveal(&counted, "/cli/db/list", &[("project", "ws-of-it")]), None);

        // The create: the same rule, over its body.
        let create = |v: &Verdict, path: &str, body: &str| whole_create_for_a_service(v, path, body.as_bytes());
        assert!(create(&counted, CREATE_ROUTE, r#"{"project":"ws-of-it"}"#));
        assert!(create(&counted, CREATE_ROUTE, r#"{"project":"/tmp/ws-of-it","client_id":"main","test":false}"#));
        for (v, path, body) in [
            (&counted, CREATE_ROUTE, r#"{"project":"ws-other"}"#),
            (&counted, CREATE_ROUTE, r#"{"client_id":"main"}"#),
            (&counted, CREATE_ROUTE, r#"{"project":"ws-of-it","test":true}"#),
            (&counted, CREATE_ROUTE, r#"not json"#),
            (&counted, CREATE_ROUTE, r#"["ws-of-it"]"#),
            (&counted, "/cli/db/drop", r#"{"project":"ws-of-it"}"#),
            (&Verdict::NotAnApp, CREATE_ROUTE, r#"{"project":"ws-of-it"}"#),
            (&refused, CREATE_ROUTE, r#"{"project":"ws-of-it"}"#),
            (&counted, CREATE_ROUTE, r#"{"project":"ws-of-it","reveal":false}"#),
            (&counted, CREATE_ROUTE, r#"{"project":"ws-of-it","reveal":true}"#),
            (&counted, CREATE_ROUTE, r#"{"project":"ws-other","reveal":true}"#),
            (&Verdict::NotAnApp, CREATE_ROUTE, r#"{"project":"ws-of-it","reveal":true}"#),
        ] {
            assert!(!create(v, path, body), "{path} {body}: the answer everyone gets");
        }
    }

    /// A connection's later calls reuse what its first one found; a call for
    /// an address is looked up anew.
    #[test]
    fn the_database_address_is_never_judged_from_an_earlier_answer() {
        let _starts = OwnStarts::hold();
        let _db = k2_core::db::scoped_for_test();
        // Port 1: no test process listens or connects there.
        let (peer, local): (SocketAddr, SocketAddr) = ("127.0.0.1:1".parse().unwrap(), "127.0.0.1:4000".parse().unwrap());
        let kept = || Some(Some(service("svc-cached")));
        let judged = |path: &str| attribute(peer, local, path, reuse(path, kept())).0;
        assert_eq!(judged("/cli/app/keys"), Verdict::Counted { service_id: "svc-cached".into(), project_id: "ws-of-it".into() });
        assert_eq!((judged(DSN_ROUTE), judged(CREATE_ROUTE)), (Verdict::NotAnApp, Verdict::NotAnApp));
    }

    /// Each connection has its own answer slot, and there is none outside one.
    #[tokio::test]
    async fn each_connection_keeps_its_own_answer() {
        let one = conn_scope(async {
            CONN.with(|c| *c.borrow_mut() = Some(Some(service("svc-one"))));
            CONN.with(|c| c.borrow().clone())
        })
        .await;
        let other = conn_scope(async { CONN.with(|c| c.borrow().clone()) }).await;
        assert_eq!((one, other), (Some(Some(service("svc-one"))), None));
        assert!(CONN.try_with(|_| ()).is_err(), "no slot outside a connection");
    }

    /// One answer off a connection: status, head and body (by its
    /// Content-Length).
    #[cfg(target_os = "linux")]
    fn read_answer(s: &mut std::net::TcpStream) -> (u16, String, String) {
        use std::io::Read;
        let mut raw = Vec::new();
        let mut b = [0u8; 1];
        while !raw.ends_with(b"\r\n\r\n") {
            assert_eq!(s.read(&mut b).expect("read the answer's head"), 1, "closed before a whole head: {:?}", String::from_utf8_lossy(&raw));
            raw.push(b[0]);
        }
        let head = String::from_utf8_lossy(&raw).to_ascii_lowercase();
        let status = head.split_whitespace().nth(1).and_then(|c| c.parse().ok()).expect("a status line");
        let len: usize = head.lines().find_map(|l| l.strip_prefix("content-length:")).map(|v| v.trim().parse().expect("a length")).expect("a Content-Length");
        let mut body = vec![0u8; len];
        s.read_exact(&mut body).expect("read the body");
        (status, head, String::from_utf8_lossy(&body).to_string())
    }

    /// While the daemon takes up its services, a call hears try_again, its
    /// body read: a small one's connection answers the next request, a big
    /// one's is told it closes.
    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn try_again_reads_the_request_and_says_whether_its_connection_goes_on() {
        use std::io::Write;
        const OWNER: &str = "boot-gate-owner-token-7d3e1a9c5b";
        let _home = k2_core::test_env::TempHome::new();
        k2_core::db::init_for_tests();
        let d = crate::test_harness::start(OWNER).await;
        tokio::task::block_in_place(|| {
            let post = |body: &str| format!("POST /cli/db/create?token={OWNER} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len());
            let connect = || {
                let s = std::net::TcpStream::connect(("127.0.0.1", d.port)).expect("connect");
                s.set_read_timeout(Some(Duration::from_secs(30))).expect("timeout");
                s
            };
            let _starts = OwnStarts::hold();
            crate::publish_runtime::boot_reattach_begins();
            let mut small = connect();
            small.write_all(post(r#"{"project":"no-such-workspace"}"#).as_bytes()).expect("write");
            let first = read_answer(&mut small);
            let mut big = connect();
            let filler = "x".repeat(20 * 1024);
            big.write_all(post(&format!(r#"{{"project":"no-such-workspace","pad":"{filler}"}}"#)).as_bytes()).expect("write");
            let refused_big = read_answer(&mut big);
            crate::publish_runtime::boot_reattach_ends();
            small.write_all(format!("GET /cli/projects/list?token={OWNER} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").as_bytes()).expect("write");
            let next = read_answer(&mut small);
            assert_eq!((first.0, first.2.contains("try_again")), (503, true), "{}", first.2);
            assert!(!first.1.contains("connection: close"), "the small one's connection goes on: {}", first.1);
            assert_eq!(next.0, 200, "the next request on it: {}", next.2);
            assert_eq!((refused_big.0, refused_big.2.contains("try_again")), (503, true), "{}", refused_big.2);
            assert!(refused_big.1.contains("connection: close"), "the big one is told it closes: {}", refused_big.1);
        });
    }

    /// A call nobody matches is kept for its connection only once no start
    /// is under way; while the daemon takes up the services that outlived
    /// the last one, it hears try_again.
    #[test]
    fn an_unsettled_answer_is_not_kept_and_a_call_during_the_boot_hears_try_again() {
        let _starts = OwnStarts::hold();
        let (peer, local): (SocketAddr, SocketAddr) = ("127.0.0.1:1".parse().unwrap(), "127.0.0.1:4000".parse().unwrap());
        let short = Duration::from_millis(100);
        assert_eq!(attribute_within(peer, local, "/cli/app/keys", None, short), (Verdict::NotAnApp, Some(None)), "nothing under way");
        let starting = crate::publish_runtime::StartInFlight::begin();
        let during_a_start = attribute_within(peer, local, "/cli/app/keys", None, short);
        drop(starting);
        assert_eq!(during_a_start, (Verdict::NotAnApp, None), "a start under way: not kept");
        crate::publish_runtime::boot_reattach_begins();
        let at_boot = [DSN_ROUTE, CREATE_ROUTE, "/cli/app/keys"].map(|p| attribute_within(peer, local, p, None, short));
        crate::publish_runtime::boot_reattach_ends();
        let after = attribute_within(peer, local, DSN_ROUTE, None, short);
        assert_eq!(at_boot.map(|v| v.0), [Verdict::TryAgain, Verdict::TryAgain, Verdict::TryAgain]);
        assert_eq!(after.0, Verdict::NotAnApp, "once they are taken up");
    }

    /// A service that asks for its address before its start is recorded is
    /// waited for; a caller who is none is answered once the start is over.
    #[test]
    fn a_caller_is_inside_the_recorded_service_whose_session_or_process_is_above_it() {
        let recorded = vec![("svc-a".to_string(), 100), ("svc-b".to_string(), 200), ("no-pid".to_string(), 0)];
        assert_eq!(recorded_service_of(100, &[150, 120, 1], &recorded).as_deref(), Some("svc-a"), "its session");
        assert_eq!(recorded_service_of(300, &[310, 200, 1], &recorded).as_deref(), Some("svc-b"), "a process above it");
        assert_eq!(recorded_service_of(200, &[200], &recorded).as_deref(), Some("svc-b"), "the service itself");
        assert_eq!(recorded_service_of(400, &[410, 400, 1], &recorded), None, "no service of ours");
        assert_eq!(recorded_service_of(0, &[0], &recorded), None, "a row without a pid is nobody's");
        assert_eq!(recorded_service_of(100, &[150], &[]), None, "nothing recorded");
    }

    #[test]
    fn the_line_is_said_once_a_minute_per_service_with_how_many_it_held() {
        let mut said = HashMap::new();
        let t0 = Instant::now();
        assert_eq!(may_say(&mut said, "a", t0), Some(0), "the first");
        assert_eq!(may_say(&mut said, "a", t0 + Duration::from_secs(1)), None);
        assert_eq!(may_say(&mut said, "a", t0 + Duration::from_secs(59)), None);
        assert_eq!(may_say(&mut said, "b", t0 + Duration::from_secs(2)), Some(0), "another service has its own minute");
        assert_eq!(may_say(&mut said, "a", t0 + Duration::from_secs(60)), Some(2), "a minute on, with the two it held");
        assert_eq!(may_say(&mut said, "a", t0 + Duration::from_secs(61)), None);
        assert_eq!(may_say(&mut said, "a", t0 + Duration::from_secs(130)), Some(1));
    }

    /// A process in the session of a service the database records as running,
    /// with no live entry for it: its call for an address is named as that
    /// service's in the log; a process in a session of its own isn't.
    #[cfg(target_os = "linux")]
    #[test]
    fn an_address_call_from_inside_a_recorded_service_that_isnt_known_is_named() {
        use std::os::unix::process::CommandExt;
        let _db = k2_core::db::scoped_for_test();
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let local = l.local_addr().unwrap();
        let dial = format!("import socket,time\ns=socket.create_connection(('127.0.0.1',{}))\ntime.sleep(30)\n", local.port());
        let spawn = || {
            let mut cmd = std::process::Command::new("python3");
            cmd.arg("-c").arg(&dial);
            unsafe {
                cmd.pre_exec(|| {
                    libc::setsid();
                    Ok(())
                });
            }
            cmd.spawn().expect("python3 on the Linux test box")
        };
        let mut child = spawn();
        let (_conn, peer) = l.accept().unwrap();
        let row = {
            let h = k2_core::db::shared();
            let conn = h.lock();
            conn.execute("INSERT INTO projects (id, name, path) VALUES ('ws-trap', 'ws-trap', '/tmp/ws-trap')", []).unwrap();
            let row = k2_core::published_services::insert(&conn, "ws-trap", "trapped", "x", "/tmp", 47_003, "local", "running", "cmd", "").unwrap();
            k2_core::published_services::set_runtime(&conn, "ws-trap", "trapped", Some(i64::from(child.id())), None, Some(k2_core::deploy::now())).unwrap();
            row
        };
        let named = unrecognised_inside_a_service(peer, local, DSN_ROUTE);
        let mut stranger = spawn();
        let (_conn2, other) = l.accept().unwrap();
        let outside = unrecognised_inside_a_service(other, local, DSN_ROUTE);
        for c in [&mut child, &mut stranger] {
            let _ = c.kill();
            let _ = c.wait();
        }
        assert_eq!(named, Some(row.id), "the service whose session the caller is in");
        assert_eq!(outside, None, "a session of its own");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_service_that_asks_while_it_is_being_started_is_found() {
        use std::os::unix::process::CommandExt;
        let _starts = OwnStarts::hold();
        let _db = k2_core::db::scoped_for_test();
        let row = {
            let h = k2_core::db::shared();
            let conn = h.lock();
            conn.execute("INSERT INTO projects (id, name, path) VALUES ('ws-start', 'ws-start', '/tmp/ws-start')", []).unwrap();
            k2_core::published_services::insert(&conn, "ws-start", "early", "x", "/tmp", 47_002, "local", "stopped", "cmd", "").unwrap()
        };
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let local = l.local_addr().unwrap();
        let dial = format!("import socket,time\ns=socket.create_connection(('127.0.0.1',{}))\ntime.sleep(30)\n", local.port());
        let spawn = || {
            let mut cmd = std::process::Command::new("python3");
            cmd.arg("-c").arg(&dial);
            unsafe {
                cmd.pre_exec(|| {
                    libc::setsid();
                    Ok(())
                });
            }
            cmd.spawn().expect("python3 on the Linux test box")
        };
        let starting = crate::publish_runtime::StartInFlight::begin();
        let mut child = spawn();
        let (_conn, peer) = l.accept().unwrap();
        assert!(worth_checking(peer), "a first service being started is worth a look");
        let pid = child.id() as i32;
        let recorded = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(400));
            crate::publish_runtime::test_live_child("ws-start", "early", pid);
            drop(starting);
        });
        let asked = owner_token_call(peer, local, DSN_ROUTE);
        recorded.join().unwrap();
        let mut stranger = spawn();
        let (_conn2, other) = l.accept().unwrap();
        let outside = owner_token_call(other, local, DSN_ROUTE);
        for c in [&mut child, &mut stranger] {
            let _ = c.kill();
            let _ = c.wait();
        }
        crate::publish_runtime::test_forget_live_child("ws-start", "early");
        assert_eq!(asked, Verdict::Counted { service_id: row.id, project_id: "ws-start".into() });
        assert_eq!(outside, Verdict::NotAnApp, "its own session, no service");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn proc_net_tcp_rows_find_the_client_end() {
        let table = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n\
   0: 0100007F:0FA0 0100007F:C350 01 00000000:00000000 00:00000000 00000000  1000        0 11111 1 0 20 4 30 10 -1\n\
   1: 0100007F:C350 0100007F:0FA0 01 00000000:00000000 00:00000000 00000000  1000        0 22222 1 0 20 4 30 10 -1\n";
        // 0x0FA0 = 4000 (daemon), 0xC350 = 50000 (client).
        let at = |s: &str| s.parse::<SocketAddr>().unwrap();
        let daemon = at("127.0.0.1:4000");
        assert_eq!(os::client_inode(table, at("127.0.0.1:50000"), daemon), Some(22222));
        assert_eq!(os::client_inode(table, at("127.0.0.1:50001"), daemon), None);
        assert_eq!(os::client_inode(table, at("127.0.0.2:50000"), daemon), None, "the same port on another address");
        assert_eq!(os::client_inode(table, at("127.0.0.1:50000"), at("127.0.0.2:4000")), None);
        assert_eq!(os::client_inode(table, at("[::1]:50000"), at("[::1]:4000")), None, "the other family");
    }

    /// Both families, and rows of connections that are over: they come first
    /// in the table and hide nothing.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_row_is_its_whole_address_and_a_dead_one_is_passed_over() {
        let at = |s: &str| s.parse::<SocketAddr>().unwrap();
        let row = |from: &str, to: &str, state: &str, inode: u64| format!("   0: {from} {to} {state} 00000000:00000000 00:00000000 00000000  1000        0 {inode} 1 0 20 4 30 10 -1\n");
        let head = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n";
        let (c, d) = ("0100007F:C350", "0100007F:0FA0");
        let v4 = [head.into(), row(c, d, "06", 0), row(c, d, "01", 0), row("0200007F:C350", d, "01", 7), row(c, d, "01", 8)].concat();
        assert_eq!(os::client_inode(&v4, at("127.0.0.1:50000"), at("127.0.0.1:4000")), Some(8));
        assert_eq!(os::client_inode(&v4, at("127.0.0.2:50000"), at("127.0.0.1:4000")), Some(7));
        let (one, mapped) = ("00000000000000000000000001000000", "0000000000000000FFFF00000100007F");
        let v6 = [head.into(), row(&format!("{one}:C350"), &format!("{one}:0FA0"), "01", 9), row(&format!("{mapped}:C350"), &format!("{mapped}:0FA0"), "01", 10)].concat();
        assert_eq!(os::client_inode(&v6, at("[::1]:50000"), at("[::1]:4000")), Some(9));
        assert_eq!(os::client_inode(&v6, at("127.0.0.1:50000"), at("127.0.0.1:4000")), Some(10), "IPv4 on a socket of the IPv6 family");
        assert_eq!(os::client_inode(&v6, at("[::ffff:127.0.0.1]:50000"), at("127.0.0.1:4000")), Some(10));
    }

    /// The same port from two addresses at once, each by its own process:
    /// only the service's is the service.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_service_is_not_whoever_shares_its_port() {
        use std::os::unix::process::CommandExt;
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let local = l.local_addr().unwrap();
        let dial = |from: &str, port: u16| {
            let mut cmd = std::process::Command::new("python3");
            cmd.arg("-c").arg(format!("import socket,time\ns=socket.create_connection(('127.0.0.1',{}),source_address=('{from}',{port}))\ntime.sleep(30)\n", local.port()));
            unsafe {
                cmd.pre_exec(|| {
                    libc::setsid();
                    Ok(())
                });
            }
            cmd.spawn().expect("python3 on the Linux test box")
        };
        let mut svc = dial("127.0.0.1", 0);
        let (_a, peer) = l.accept().unwrap();
        let mut other = dial("127.0.0.2", peer.port());
        let (_b, stranger) = l.accept().unwrap();
        let sessions: HashMap<i32, Service> = [(svc.id() as i32, service("svc-linux"))].into_iter().collect();
        let (own, not) = (os::find_service(peer, local, &sessions), os::find_service(stranger, local, &sessions));
        for c in [&mut svc, &mut other] {
            let _ = c.kill();
            let _ = c.wait();
        }
        assert_eq!(stranger.port(), peer.port());
        assert_eq!((own, not), (Some(service("svc-linux")), None));
    }

    /// A pid in the live map stands for the process it was when it was
    /// recorded.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_recorded_pid_is_the_process_it_was() {
        let _db = k2_core::db::scoped_for_test();
        {
            let h = k2_core::db::shared();
            let conn = h.lock();
            conn.execute("INSERT INTO projects (id, name, path) VALUES ('ws-born', 'ws-born', '/tmp/ws-born')", []).unwrap();
            k2_core::published_services::insert(&conn, "ws-born", "born", "x", "/tmp", 47_003, "local", "stopped", "cmd", "").unwrap();
        }
        let me = std::process::id() as i32;
        let born = crate::publish_runtime::born(me);
        assert!(born.is_some_and(|b| b > 0), "{born:?}");
        let seen = |born: Option<u64>| {
            crate::publish_runtime::test_live_child_born("ws-born", "born", me, born);
            let seen = live_cmd_sessions().contains_key(&me);
            crate::publish_runtime::test_forget_live_child("ws-born", "born");
            seen
        };
        assert!(seen(born), "the same process");
        assert!(!seen(born.map(|b| b + 1)), "another one with its pid");
        assert!(!seen(None), "a birth that can't be told: not this process");
    }

    /// Linux: a real child in its own session connects to a real listener;
    /// the attribution finds the child's service through /proc.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_child_in_a_service_session_is_found() {
        use std::io::Read;
        use std::os::unix::process::CommandExt;
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let mut cmd = std::process::Command::new("python3");
        cmd.arg("-c").arg(format!(
            "import socket,time\ns=socket.create_connection(('127.0.0.1',{port}))\ntime.sleep(5)\n"
        ));
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
        let mut child = cmd.spawn().expect("python3 on the Linux test box");
        let (mut conn, peer) = l.accept().unwrap();
        let sessions: HashMap<i32, Service> = [(child.id() as i32, service("svc-linux"))].into_iter().collect();
        let local = l.local_addr().unwrap();
        let found = os::find_service(peer, local, &sessions);
        let other: HashMap<i32, Service> = [(1, service("init"))].into_iter().collect();
        let not_found = os::find_service(peer, local, &other);
        let _ = child.kill();
        let _ = child.wait();
        let mut b = [0u8; 1];
        let _ = conn.read(&mut b);
        assert_eq!(found, Some(service("svc-linux")));
        assert_eq!(not_found, None, "another session is not this service");
    }
}
