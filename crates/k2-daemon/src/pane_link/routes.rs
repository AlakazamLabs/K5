//! The four `/pane/*` routes on the session socket (§3.3). Paths and bodies
//! are the link contract's (`k5_agent_link`).
//!
//! Every request, in this order:
//! 1. An unknown `/pane/*` path is 404. (`cell_server` has already refused
//!    a peer uid outside the cell's allowed set and bounded the read.)
//! 2. **The peer check** ([`super::auth::peer_is_pane`]) must pass: the
//!    caller is the PTY child recorded at spawn, read from memory
//!    (`sessions::pty_cache`), never the store. Until it passes, every
//!    refusal (no pane session, a child not recorded yet, another process)
//!    is **the same bytes**: 503 `not_ready` with `retry_after_ms`,
//!    and costs no database access. Then the session's row is read; a
//!    store that could not be read is a 503 too.
//! 3. **A request carrying the hook token** (any `Authorization` header or
//!    `token=` query key, percent-decoded) is refused (403 `claim_spent`).
//!    A repeated `X-K2-Pane-Link` header, or a repeated poll query key, is
//!    400.
//! 4. **The credential.** `POST /pane/hello` redeems the claim and binds
//!    the secret from its body. Every other request (and a hello that is
//!    not a POST) presents the bound secret in `X-K2-Pane-Link`; no secret
//!    bound yet, a wrong one, or a dead session: 403 `claim_spent`.
//! 5. **The method**, case-sensitive: hello, events and ack are `POST`
//!    only, commands `GET` only (405).
//! 6. **The run**: a request from a pane run other than the one that last
//!    said hello is 409 `stale_pane`.
//!
//! The request head (which holds the secret) is read for its headers only
//! and never logged.
//!
//! **Statuses the pane acts on.** 503 `not_ready`: retry after
//! `retry_after_ms`. A store the daemon could not read or write answers
//! 503 too, never a refusal: a hiccup (most likely across a daemon restart,
//! which a pane outlives) must not end a pane for good. 403, 409 and 413
//! are final for that request. 400, 404 and 405 are the pane's own fault. 500
//! is a daemon fault the pane cannot wait out (a stored launch that does
//! not parse): it reports it and does not retry.
//!
//! An authenticated request of any kind refreshes the pane's last-seen
//! time (the pane-death clock), so a pane leaving raw mode with a
//! `raw_closed` event is not judged by a poll from before raw mode.

use std::time::{Duration, Instant};

use k2_core::agent_hooks::owner::ProcessTable;
use k2_core::log_debug;
use k2_core::pane::commands::{self, AckRecorded};
use k2_core::pane::sessions::{self, PaneSession, PaneState, RedeemRefusal, Redeemed, Role, TurnChange};
use k5_agent_link::{
    AckRequest, CommandsResponse, EventsRequest, EventsResponse, Gap, HelloRequest, HelloResponse, LinkError, LinkErrorKind,
    LinkItem, Numbered, PaneRunId, Rejected, SessionSettings, CONTRACT_VERSION, LINK_SECRET_HEADER, MAX_BATCH_BYTES,
    MAX_BATCH_LEN, POLL_WAIT_SECS, ROUTE_ACK, ROUTE_COMMANDS, ROUTE_EVENTS, ROUTE_HELLO,
};
use k5_agent_proto::Event;
use tokio::io::AsyncWriteExt;
use tokio::net::UnixStream;

use super::auth::{self, PeerVerdict, NOT_READY_RETRY_MS};
use super::death;
use super::pane_items;
use super::sink::{self, HandOverInfo, HelloInfo, PaneSessionRef};
use crate::pane_gate::{self, Direction, GateSession};

/// The biggest hello or ack body read (the claim, the secret, ids and a
/// reason).
const MAX_SMALL_BODY: usize = 1024 * 1024;

/// How often a held poll checks whether its pane hung up.
const HANGUP_CHECK: Duration = Duration::from_millis(250);

/// The routes, for the branch in `cell_server` and for tests that must
/// cover each one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    Hello,
    Events,
    Commands,
    Ack,
}

impl Route {
    /// The route a path names.
    pub fn of(path: &str) -> Option<Route> {
        // One list, so no path is named twice.
        Route::ALL.into_iter().find(|r| r.path() == path)
    }

    /// Every route, from the contract's constants.
    pub const ALL: [Route; 4] = [Route::Hello, Route::Events, Route::Commands, Route::Ack];

    /// The route's path.
    pub fn path(self) -> &'static str {
        match self {
            Route::Hello => ROUTE_HELLO,
            Route::Events => ROUTE_EVENTS,
            Route::Commands => ROUTE_COMMANDS,
            Route::Ack => ROUTE_ACK,
        }
    }

    /// The one method the route answers.
    pub fn method(self) -> &'static str {
        match self {
            Route::Commands => "GET",
            Route::Hello | Route::Events | Route::Ack => "POST",
        }
    }
}

/// One answer: status line, JSON body.
struct Reply {
    status: &'static str,
    body: String,
}

impl Reply {
    fn ok<T: serde::Serialize>(value: &T) -> Reply {
        Reply { status: "200 OK", body: serde_json::to_string(value).unwrap_or_else(|_| "{}".into()) }
    }

    fn no_content() -> Reply {
        Reply { status: "204 No Content", body: String::new() }
    }

    fn link(status: &'static str, kind: LinkErrorKind, message: &str) -> Reply {
        let e = LinkError {
            error_kind: kind,
            message: message.to_owned(),
            retry_after_ms: (kind == LinkErrorKind::NotReady).then_some(NOT_READY_RETRY_MS),
        };
        Reply { status, body: serde_json::to_string(&e).unwrap_or_default() }
    }

    fn refused(message: &str) -> Reply {
        Reply::link("403 Forbidden", LinkErrorKind::ClaimSpent, message)
    }

    fn not_ready(message: &str) -> Reply {
        Reply::link("503 Service Unavailable", LinkErrorKind::NotReady, message)
    }

    fn ended() -> Reply {
        Reply::link("403 Forbidden", LinkErrorKind::Ended, "this pane session has ended")
    }

    fn stale() -> Reply {
        Reply::link("409 Conflict", LinkErrorKind::StalePane, "a newer pane process has said hello for this session")
    }

    fn too_large(message: &str) -> Reply {
        Reply::link("413 Payload Too Large", LinkErrorKind::TooLarge, message)
    }

    /// A malformed request: no link error kind fits, so a plain error. The
    /// text never quotes the request.
    fn bad(message: &str) -> Reply {
        Reply { status: "400 Bad Request", body: serde_json::json!({ "error": message }).to_string() }
    }

    fn status(status: &'static str, message: &str) -> Reply {
        Reply { status, body: serde_json::json!({ "error": message }).to_string() }
    }
}

/// Write one answer and half-close. False when the answer could not be
/// written (the pane is gone): a commands reply then unmarks what it held.
async fn write(stream: &mut UnixStream, reply: Reply) -> bool {
    let resp = format!(
        "HTTP/1.1 {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{}\r\n{}",
        reply.status,
        reply.body.len(),
        k2_core::frame_policy::CONNECT_HEADER_LINES,
        reply.body
    );
    let written = tokio::time::timeout(WRITE_TIMEOUT, async {
        stream.write_all(resp.as_bytes()).await.is_ok() && stream.flush().await.is_ok()
    })
    .await
    .unwrap_or(false);
    let _ = tokio::time::timeout(WRITE_TIMEOUT, stream.shutdown()).await;
    written
}

/// What a serde error is, without its message (which quotes the input).
fn serde_category(e: &serde_json::Error) -> &'static str {
    match e.classify() {
        serde_json::error::Category::Io => "unreadable",
        serde_json::error::Category::Syntax => "not JSON",
        serde_json::error::Category::Data => "not the route's body",
        serde_json::error::Category::Eof => "cut short",
    }
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    tokio::task::spawn_blocking(f).await.ok()
}

/// How many times each session's row was read by this module (a test hook:
/// a caller that is not the pane must never cause one).
fn store_reads() -> &'static std::sync::Mutex<std::collections::HashMap<String, usize>> {
    static READS: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, usize>>> =
        std::sync::OnceLock::new();
    READS.get_or_init(Default::default)
}

/// How many times `session_id`'s row has been read by a `/pane/*` request
/// in this process. For tests.
#[doc(hidden)]
pub fn store_reads_for_tests(session_id: &str) -> usize {
    store_reads().lock().unwrap_or_else(|e| e.into_inner()).get(session_id).copied().unwrap_or(0)
}

/// The session's row: `Ok(None)` when it has none (not a pane session),
/// `Err` when the store could not be read (answered 503, never a refusal).
fn load(session_id: &str) -> Result<Option<PaneSession>, ()> {
    *store_reads().lock().unwrap_or_else(|e| e.into_inner()).entry(session_id.to_owned()).or_default() += 1;
    let db = k2_core::db::try_shared().ok_or(())?;
    let conn = db.lock();
    sessions::get(&conn, session_id).map_err(|_| ())
}

fn store_busy() -> Reply {
    Reply::not_ready("the daemon could not reach its pane store; retry")
}

/// Serve one `/pane/*` request that arrived on `session_id`'s socket. The
/// caller (`cell_server::handle_conn`) has read the request and checked the
/// caller has not hung up; nothing else has looked at it.
pub(crate) async fn serve(
    stream: &mut UnixStream,
    session_id: &str,
    method: &str,
    path: &str,
    query: &str,
    head: &str,
    body: Vec<u8>,
) {
    let peer_pid = crate::session_token::socket_peer_pid(std::os::unix::io::AsRawFd::as_raw_fd(stream));
    let reply = match Route::of(path) {
        None => Reply::status("404 Not Found", "no such pane route"),
        Some(route) => {
            serve_route(stream, session_id, route, method, query, head, body, peer_pid, &k2_core::proc_ancestry::LiveProcessTable)
                .await
        }
    };
    if reply.status != ANSWERED {
        write(stream, reply).await;
    }
}

/// The one answer every caller gets until the peer check has passed, so a
/// stranger can't tell what is here: a session that is not a pane session,
/// a store the daemon could not read, a PTY child not recorded yet and a
/// caller that is not the PTY child all get these same bytes, so nothing
/// about the session leaks to a process that is not its pane. It is "not
/// ready, retry": the pane itself, early, retries until its child is
/// recorded.
fn not_yet() -> Reply {
    Reply::not_ready("not ready; retry")
}

/// [`not_yet`], written: for a caller refused before any `/pane/*` handler
/// runs (`cell_server`'s peer-uid belt).
pub(crate) async fn refuse_before_peer_check(stream: &mut UnixStream) {
    write(stream, not_yet()).await;
}

/// The longest one answer may take to write.
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);

/// How many times `name` appears in the request head.
fn header_count(head: &str, name: &str) -> usize {
    head.lines()
        .skip(1)
        .filter(|l| l.split_once(':').is_some_and(|(n, _)| n.trim().eq_ignore_ascii_case(name)))
        .count()
}

/// The handler already wrote its answer (a commands reply), or the pane
/// hung up while its poll was held: nothing more to write.
const ANSWERED: &str = "answered";

fn answered() -> Reply {
    Reply { status: ANSWERED, body: String::new() }
}

#[allow(clippy::too_many_arguments)]
async fn serve_route(
    stream: &mut UnixStream,
    session_id: &str,
    route: Route,
    method: &str,
    query: &str,
    head: &str,
    body: Vec<u8>,
    peer_pid: Option<u32>,
    table: &(dyn ProcessTable + Sync),
) -> Reply {
    // Until the peer check passes, every refusal is the same bytes: a stranger learns nothing.
    // The check reads only memory (the recorded child, cached) and the
    // process table: a process that is not the pane, however often it
    // retries, never takes the store's lock or a blocking thread. The
    // log line may say why; the answer never does.
    // The session's known children (current, a run taking over, a run
    // handed over from); the one with the caller's pid is checked.
    let children = sessions::pty_cache::children(session_id);
    let recorded = children
        .iter()
        .copied()
        .find(|k| peer_pid.is_some_and(|p| i64::from(p) == i64::from(k.pid)))
        .or_else(|| children.first().copied());
    match auth::peer_is_pane(recorded, peer_pid, table) {
        PeerVerdict::Pane => {}
        PeerVerdict::NotReady => return not_yet(),
        PeerVerdict::Refused(why) => {
            log_debug!(
                "[pane-link] session={session_id}: {} refused for pid {}: {why}",
                route.path(),
                peer_pid.map_or_else(|| "unknown".to_owned(), |p| p.to_string())
            );
            return not_yet();
        }
    }
    let Some(child) = recorded else { return not_yet() };
    let sid = session_id.to_owned();
    let row = match blocking(move || load(&sid)).await {
        Some(Ok(Some(row))) => row,
        Some(Ok(None)) => return not_yet(),
        Some(Err(())) | None => return store_busy(),
    };
    // Which run the caller is; none (re-minted since the cache was read):
    // the answer a caller gets before the check.
    let Some(role) = row.role_of(child) else { return not_yet() };

    // The peer is the pane: from here the answers may differ.
    if auth::carries_hook_token(head, query) {
        log_debug!("[pane-link] session={session_id}: {} refused: the hook token is not the pane's credential", route.path());
        return Reply::refused("the session's hook token is not accepted on /pane/*");
    }
    if header_count(head, LINK_SECRET_HEADER) > 1 {
        return Reply::bad("the link header is repeated");
    }
    // A dead session's pane is told so: the one answer that ends its agent.
    if row.state == PaneState::Dead {
        return Reply::ended();
    }
    // A run that was handed over from: it ends its own child.
    if role == Role::Previous {
        return Reply::stale();
    }
    // Methods are case-sensitive: only `POST` is a POST.
    let is_post = method == "POST";
    if route == Route::Hello && is_post {
        return hello(session_id, row, role, body).await;
    }

    // Every other request presents the bound secret of its run.
    let presented = crate::routes::http::extract_header(head, LINK_SECRET_HEADER).unwrap_or("").trim();
    if presented.is_empty() || !row.secret_matches_for(role, presented) {
        log_debug!("[pane-link] session={session_id}: {} refused: no valid link credential", route.path());
        return Reply::refused("no valid pane-link credential; say hello first");
    }
    let gate = GateSession { socket_session: session_id, credential_session: &row.session_id };
    if pane_gate::check(gate, Direction::EventOut, 0).is_err() {
        return Reply::refused("another session's credential");
    }
    // Authenticated: the pane is alive (see the module notes), and a
    // stalled session is live again.
    death::note_seen(session_id);
    if role == Role::Current && row.state == PaneState::Stalled {
        let sid = session_id.to_owned();
        let run = row.pane_run_id.clone();
        blocking(move || {
            let revived = k2_core::db::try_shared()
                .is_some_and(|db| sessions::revive(&db.lock(), &sid, k2_core::pane::now_ms()).unwrap_or(false));
            if revived {
                log_debug!("[pane-link] session={sid}: the stalled link is live again");
                let session = PaneSessionRef { session_id: &sid, pane_run_id: run.as_deref() };
                sink::each("on_resumed", &sid, |s| s.on_resumed(&session));
            }
        })
        .await;
    }
    if method != route.method() {
        return Reply::status("405 Method Not Allowed", &format!("{} required", route.method()));
    }
    match route {
        Route::Hello => unreachable_hello(),
        Route::Events => events(session_id, row, role, body).await,
        Route::Ack if role == Role::Next => Reply::status("404 Not Found", "a run taking over has no commands yet"),
        Route::Ack => ack(session_id, row, body).await,
        Route::Commands => commands_poll(stream, session_id, row, role, query).await,
    }
}

fn unreachable_hello() -> Reply {
    // A hello that is a POST is served above; a GET was refused by method.
    Reply::status("405 Method Not Allowed", "POST required")
}

async fn hello(session_id: &str, row: PaneSession, role: Role, body: Vec<u8>) -> Reply {
    if body.len() > MAX_SMALL_BODY {
        return Reply::too_large("hello body over its limit");
    }
    let req: HelloRequest = match serde_json::from_slice(&body) {
        Ok(r) => r,
        Err(e) => return Reply::bad(&format!("hello body: {}", serde_category(&e))),
    };
    if row.state == PaneState::Dead {
        return Reply::ended();
    }
    let launch = match row.launch_spec_for(role) {
        None => return Reply::not_ready("the daemon has not stored this session's launch yet; retry"),
        Some(Ok(launch)) => launch,
        Some(Err(_)) => {
            log_debug!("[pane-link] session={session_id}: the stored launch does not parse; the pane cannot start");
            return Reply::status("500 Internal Server Error", "the stored launch does not parse; this pane cannot start");
        }
    };
    // Contract 2 (S8b): a launch that carries the identity brief, or a
    // sign-in line kept apart from a protocol line carrying it, needs a pane
    // that speaks 2. An older pane would start its agent without the brief
    // or print it, so it is refused loudly and the session ends: never
    // clamped, and nothing is redeemed or started.
    let needs = launch.needs_contract();
    if req.contract_version < needs && role == Role::Next {
        // A run taking over that is too old: only its takeover
        // ends; the current run is left alone. It is told `ended`, and its
        // agent was never started (the launch comes with hello).
        log_debug!(
            "[pane-link] session={session_id}: {} for the run taking over (the launch needs contract {needs}, the pane speaks {}); cancelling the takeover",
            sessions::reason::PANE_TOO_OLD,
            req.contract_version
        );
        let sid = session_id.to_owned();
        let child = row.next_pty;
        let cancelled = blocking(move || {
            child.is_some_and(|k| {
                death::cancel_takeover_if(&sid, sessions::CancelIf::NextChild(k), sessions::reason::PANE_TOO_OLD)
            })
        })
        .await;
        if cancelled.is_none() {
            log_debug!(
                "[pane-link] session={session_id}: could not cancel the takeover ({}): its thread did not run",
                sessions::reason::PANE_TOO_OLD
            );
        }
        return Reply::link(
            "403 Forbidden",
            LinkErrorKind::Ended,
            &format!(
                "{}: this launch needs contract {needs} and this pane speaks {}; update the pane",
                sessions::reason::PANE_TOO_OLD,
                req.contract_version
            ),
        );
    }
    if req.contract_version < needs {
        log_debug!(
            "[pane-link] session={session_id}: {} (the launch needs contract {needs}, the pane speaks {}); ending the session",
            sessions::reason::PANE_TOO_OLD,
            req.contract_version
        );
        let sid = session_id.to_owned();
        // `end_session` logs its own failure; a blocking thread that never
        // ran is logged here. The pane is answered `ended` either way.
        if blocking(move || death::end_session(&sid, sessions::reason::PANE_TOO_OLD)).await.is_none() {
            log_debug!(
                "[pane-link] session={session_id}: could not end the pane session ({}): its thread did not run",
                sessions::reason::PANE_TOO_OLD
            );
        }
        return Reply::link(
            "403 Forbidden",
            LinkErrorKind::Ended,
            &format!(
                "{}: this launch needs contract {needs} and this pane speaks {}; update the pane",
                sessions::reason::PANE_TOO_OLD,
                req.contract_version
            ),
        );
    }
    let spoken = req.contract_version.clamp(1, CONTRACT_VERSION);
    let sid = session_id.to_owned();
    let claim = req.claim.clone();
    let secret = req.link_secret.clone();
    let run = req.pane_run_id.clone();
    let outcome = blocking(move || {
        let db = k2_core::db::try_shared()?;
        let conn = db.lock();
        // What the reply and `on_hello` need is read in the redemption's
        // own transaction.
        sessions::redeem_hello(&conn, &sid, role, claim.as_deref(), &secret, &run, spoken, k2_core::pane::now_ms()).ok()
    })
    .await
    .flatten();
    let Some(sessions::HelloRedeemed { redeemed: outcome, last_stored_seq, next_command_seq: cursor }) = outcome else {
        return store_busy();
    };
    match outcome {
        Redeemed::Bound { first } => {
            death::note_seen(session_id);
            // A pane that died or re-minted while raw left the session
            // clearing on resize; this hello says how it stands now. On a
            // blocking thread (the Term lock is not the async thread's to
            // wait on), with no store guard held.
            {
                let sid = session_id.to_owned();
                let keep = row.state != PaneState::Raw;
                let _ = blocking(move || keep_screen(&sid, keep)).await;
            }
            log_debug!(
                "[pane-link] session={session_id}: hello from run {} (contract {}, {}{})",
                req.pane_run_id,
                req.contract_version,
                if first { "secret bound, claim void" } else { "again" },
                if role == Role::Next { "; taking over once its agent is ready" } else { "" }
            );
            let info = HelloInfo {
                contract_version: req.contract_version,
                pane_version: req.pane_version.clone(),
                pane_run_id: req.pane_run_id.as_str().to_owned(),
                last_event_seq: req.last_event_seq,
                first,
                taking_over: role == Role::Next,
            };
            let sid = session_id.to_owned();
            let run = req.pane_run_id.as_str().to_owned();
            blocking(move || {
                let session = PaneSessionRef { session_id: &sid, pane_run_id: Some(&run) };
                sink::each("on_hello", &sid, |s| s.on_hello(&session, &info));
            })
            .await;
            Reply::ok(&HelloResponse {
                contract_version: spoken,
                restart_requested: req.contract_version < CONTRACT_VERSION,
                last_stored_seq,
                next_command_seq: cursor,
                // The daemon keeps no trace.
                settings: SessionSettings { trace_enabled: false },
                launch,
            })
        }
        Redeemed::Refused(RedeemRefusal::SecretMismatch) => {
            // Loud: someone redeemed with a different secret. The session is
            // failed (the store did it in the redemption's transaction).
            log_debug!(
                "[pane-link] session={session_id}: ALARM a hello presented a different link secret than the one bound; \
                 the session is failed (claim_spent)"
            );
            let sid = session_id.to_owned();
            blocking(move || death::tell_dead(&sid, None, sessions::reason::CLAIM_SPENT)).await;
            Reply::ended()
        }
        Redeemed::Refused(RedeemRefusal::TakeoverCancelled) => {
            log_debug!(
                "[pane-link] session={session_id}: the run taking over presented a different secret; takeover cancelled"
            );
            let sid = session_id.to_owned();
            let run = row.pane_run_id.clone();
            blocking(move || {
                let session = PaneSessionRef { session_id: &sid, pane_run_id: run.as_deref() };
                sink::each("on_takeover_cancelled", &sid, |s| s.on_takeover_cancelled(&session));
            })
            .await;
            Reply::refused("this run's takeover was cancelled")
        }
        Redeemed::Refused(why) => {
            log_debug!("[pane-link] session={session_id}: hello refused ({why:?})");
            match why {
                RedeemRefusal::Dead | RedeemRefusal::NoSession => Reply::ended(),
                RedeemRefusal::BadSecret => Reply::refused("the link secret is not 64 hex characters"),
                _ => Reply::refused("the start-up claim is missing, wrong or already used"),
            }
        }
    }
}

/// `run` is the run the caller's role says it is.
fn run_matches(row: &PaneSession, role: Role, run: &PaneRunId) -> bool {
    match role {
        Role::Current => row.is_current_run(run),
        Role::Next => row.next_run_id.as_deref() == Some(run.as_str()),
        Role::Previous => false,
    }
}

/// A takeover took place: one log line (ids only), every sink (S6a traces
/// it), and every held poll woken (the new run's is served now, the old
/// run's answers 409 and the old pane ends its child).
fn hand_over(session_id: &str, hand: &sessions::HandOver) {
    let pid = |k: Option<k2_core::agent_hooks::owner::ProcKey>| k.map_or_else(|| "unknown".to_owned(), |k| k.pid.to_string());
    log_debug!(
        "[pane-link] session={session_id}: hand-over from run {} (pid {}) to run {} (pid {}); the old run is stale",
        hand.old_run_id.as_deref().unwrap_or("?"),
        pid(hand.old_pty),
        hand.new_run_id.as_deref().unwrap_or("?"),
        pid(hand.new_pty)
    );
    let info = HandOverInfo {
        old_run_id: hand.old_run_id.clone(),
        old_pid: hand.old_pty.map(|k| k.pid),
        new_run_id: hand.new_run_id.clone(),
        new_pid: hand.new_pty.map(|k| k.pid),
    };
    let session = PaneSessionRef { session_id, pane_run_id: hand.new_run_id.as_deref() };
    sink::each("on_hand_over", session_id, |s| s.on_hand_over(&session, &info));
    k2_core::pane::notify::wake(session_id);
}

/// S2a: an agent pane's printed screen survives a resize, except while the
/// vendor's own app has the PTY (raw mode clears, as full-screen apps
/// expect). Flipped here, on the pane's `raw_open` / `raw_closed` and on
/// hello, in memory through the live session map (an event, never a store
/// lookup per resize), and only behind the peer check and the secret.
/// `set_keep_screen_on_resize` takes the lock `resize()` holds. A pane that
/// dies or re-mints while raw leaves the session clearing until a new hello
/// says otherwise.
///
/// **Lock order:** never called with the store's guard held, nor on the
/// async thread: store, then session map, then Term must never be held
/// together.
pub(crate) fn keep_screen(session_id: &str, keep: bool) {
    let Some(id) = k2_core::session::SessionId::parse(session_id) else { return };
    if let Some(s) = crate::v2_session_map::lookup_by_session_id(&id) {
        s.set_keep_screen_on_resize(keep);
    }
}

/// What one events batch did, for the log line (no content).
#[derive(Default)]
struct BatchCounts {
    stored: usize,
    replayed: usize,
    rejected: usize,
    kinds: std::collections::BTreeMap<&'static str, usize>,
}

fn event_kind(event: &Event) -> &'static str {
    match event {
        Event::Session(_) => "session",
        Event::TurnStarted(_) => "turn_started",
        Event::TurnEnded(_) => "turn_ended",
        Event::Item(_) => "item",
        Event::SessionItem(_) => "session_item",
        Event::ItemDelta(_) => "item_delta",
        Event::ApprovalAsked(_) => "approval_asked",
        Event::ApprovalClosed(_) => "approval_closed",
        Event::RawOpen(_) => "raw_open",
        Event::RawClosed => "raw_closed",
        Event::Error(_) => "error",
        _ => "other",
    }
}

async fn events(session_id: &str, row: PaneSession, role: Role, body: Vec<u8>) -> Reply {
    if body.len() > MAX_BATCH_BYTES + k5_agent_link::BATCH_ENVELOPE_BYTES {
        return Reply::too_large("events batch over its byte limit");
    }
    let req: EventsRequest<serde_json::Value> = match serde_json::from_slice(&body) {
        Ok(r) => r,
        Err(e) => return Reply::bad(&format!("events body: {}", serde_category(&e))),
    };
    if !run_matches(&row, role, &req.pane_run_id) {
        return Reply::stale();
    }
    if req.events.len() > MAX_BATCH_LEN {
        return Reply::too_large("events batch over its element limit");
    }
    let sid = session_id.to_owned();
    let bytes = body.len();
    let result = blocking(move || handle_batch(&sid, &row, role, req.events)).await;
    match result {
        Some(Ok((reply, counts))) => {
            if role == Role::Current {
                death::note_events_stored(session_id);
            }
            let kinds: Vec<String> = counts.kinds.iter().map(|(k, n)| format!("{k}={n}")).collect();
            log_debug!(
                "[pane-link] session={session_id}: events stored={} replayed={} rejected={} through={} bytes={bytes} kinds=[{}]",
                counts.stored,
                counts.replayed,
                counts.rejected,
                reply.stored_through,
                kinds.join(",")
            );
            Reply::ok(&reply)
        }
        Some(Err(r)) => r,
        None => store_busy(),
    }
}

/// Tests: [`handle_batch`] for a row already read; the status line of the
/// answer when it refused.
#[cfg(test)]
pub(super) fn handle_batch_status_for_tests(
    session_id: &str,
    row: &PaneSession,
    role: Role,
    elements: Vec<serde_json::Value>,
) -> Result<u64, &'static str> {
    handle_batch(session_id, row, role, elements).map(|(r, _)| r.stored_through).map_err(|r| r.status)
}

/// A sink call that a run taking over holds until its hand-over is told.
// Nearly every held call is an event and a gap is rare (as in `LinkItem`).
#[allow(clippy::large_enum_variant)]
enum Held {
    Event(Numbered<Event>),
    Gap(u64, Gap),
}

/// Hand held calls to the sinks, in order. Never under the store's lock.
fn tell_held(session_id: &str, session: &PaneSessionRef<'_>, held: Vec<Held>) {
    for h in held {
        match h {
            Held::Event(event) => sink::each("on_event", session_id, |s| s.on_event(session, &event)),
            Held::Gap(seq, gap) => sink::each("on_gap", session_id, |s| s.on_gap(session, seq, &gap)),
        }
    }
}
/// S5b: the batch's newest `session` event's vendor id is written back
/// here, under the store's lock the batch holds, after the run is known
/// current and before the event is stored. A write-back that fails answers
/// 503 with nothing of the batch recorded (its numbers not advanced), so
/// the pane sends the same batch again and the write-back runs again; a
/// refusal is not a failure.
fn write_back_first(conn: &rusqlite::Connection, session_id: &str, session_event: &Option<Option<String>>) -> Result<(), Reply> {
    let Some(Some(vendor)) = session_event else { return Ok(()) };
    crate::pane_activity::write_back_vendor_id_in(conn, session_id, vendor).map_err(|_| store_busy())
}

/// PRD §6.3a: the harness's own work outside a turn (an item, a delta or
/// an approval that names no turn) keeps a pane session working. The
/// handshake, raw and error events do not (a re-hello re-sends `session`),
/// nor do the turn events themselves.
fn outside_a_turn(event: &Event) -> bool {
    match event {
        Event::SessionItem(_) => true,
        Event::ItemDelta(d) => d.turn_id.is_none(),
        Event::ApprovalAsked(a) => a.turn_id.is_none(),
        _ => false,
    }
}

/// Decode, gate and hand on one batch; record what was handled. Runs on
/// the blocking pool (the database and the sinks are synchronous).
///
/// A run taking over (`Role::Next`) reaches the sinks only after the
/// batch is handled: when the batch hands the session over, after the
/// hand-over is told, so the old run's open turn is settled before the new
/// run's events are read.
fn handle_batch(
    session_id: &str,
    row: &PaneSession,
    role: Role,
    elements: Vec<serde_json::Value>,
) -> Result<(EventsResponse, BatchCounts), Reply> {
    let mut counts = BatchCounts::default();
    let mut rejected: Vec<Rejected> = Vec::new();
    // A run taking over numbers from its own base, far past the current
    // run's (TAKEOVER_SEQ_GAP).
    let base = match role {
        Role::Next => row.next_last_event_seq.unwrap_or(row.last_event_seq),
        Role::Current | Role::Previous => row.last_event_seq,
    };
    let mut through = base;
    let mut prev = base;
    let mut last_at: Option<i64> = None;
    let mut turn = TurnChange::Keep;
    // §6.3a's events outside a turn: walked in order from the stored turn,
    // so only an event with no turn open counts (never one before the
    // batch's `turn_ended`), and a turn that starts clears the mark.
    let mut in_turn = row.turn_in_flight.is_some();
    let mut out_of_turn = sessions::OutOfTurn::default();
    // A batch of nothing but re-announcements (a re-hello's
    // snapshot: the session, the turn already in flight, open requests)
    // carries a noted spell's mark forward; any item or other event is new
    // work, and starts a new spell.
    let mut only_re_announced = true;
    // A real turn start has a new id: the turn in flight started again, or
    // the session announced again, is what only a snapshot sends.
    let mut announced_session = false;
    // `Some(Some(for))`: raw, with what the vendor's app runs for (S4a: the
    // raw CLI, sign-in, or unknown from a pane below contract 3);
    // `Some(None)`: live again.
    let mut raw: Option<Option<sessions::RawFor>> = None;
    // The newest `session` event: its vendor session id, when it named one.
    let mut session_event: Option<Option<String>> = None;
    // The newest `session` event came before the newest raw change in this
    // batch (their numbers' order decides which of the two writes
    // `agent_ready_at` last).
    let mut session_before_raw = false;
    let mut held: Vec<Held> = Vec::new();
    let run_id = match role {
        Role::Next => row.next_run_id.as_deref(),
        Role::Current | Role::Previous => row.pane_run_id.as_deref(),
    };
    let session = PaneSessionRef { session_id, pane_run_id: run_id };
    let gate = GateSession { socket_session: session_id, credential_session: &row.session_id };

    // Before the sinks see anything:
    // - a run taking over: the high-water mark takes the batch's highest
    //   number, whatever then happens to the takeover;
    // - the current run: still current, or this is a late batch from a run
    //   handed over from, refused as stale.
    {
        let db = k2_core::db::try_shared().ok_or_else(store_busy)?;
        let conn = db.lock();
        match role {
            Role::Next => {
                let top = elements.iter().filter_map(|e| e.get("seq").and_then(serde_json::Value::as_u64)).max();
                if let Some(top) = top.filter(|t| *t > base) {
                    sessions::raise_takeover_seq_high(&conn, session_id, top).map_err(|e| {
                        log_debug!("[pane-link] session={session_id}: could not raise the takeover's high-water mark: {e}");
                        store_busy()
                    })?;
                }
            }
            Role::Current | Role::Previous => {
                let current = sessions::get(&conn, session_id).map_err(|_| store_busy())?.and_then(|r| r.pane_run_id);
                if current.as_deref() != row.pane_run_id.as_deref() {
                    return Err(Reply::stale());
                }
            }
        }
    }

    for (index, element) in elements.into_iter().enumerate() {
        let seq = element.get("seq").and_then(serde_json::Value::as_u64);
        if let Some(s) = seq {
            if s <= base {
                // Already handled (a replay after a restart): harmless.
                counts.replayed += 1;
                continue;
            }
        }
        let size = serde_json::to_vec(&element).map(|v| v.len()).unwrap_or(usize::MAX);
        if let Err(refusal) = pane_gate::check(gate, Direction::EventOut, size) {
            let Some(s) = seq else {
                return Err(Reply::bad(&format!("element {index}: {} and no readable seq", refusal.as_str())));
            };
            rejected.push(Rejected { seq: s, reason: format!("element {index}: {}", refusal.as_str()) });
            through = through.max(s);
            prev = prev.max(s);
            continue;
        }
        let decoded = k5_agent_link::decode_batch::<Numbered<LinkItem>>(vec![element]).pop();
        let numbered = match decoded {
            Some(Ok(n)) => n,
            Some(Err(e)) => {
                let Some(s) = e.seq else {
                    return Err(Reply::bad(&format!("element {index} has no readable seq")));
                };
                // decode_batch numbers within its one-element batch; the
                // reason carries this batch's index instead.
                let category = e.reason.split_once(": ").map_or("unreadable", |(_, c)| c).to_owned();
                rejected.push(Rejected { seq: s, reason: format!("element {index}: {category}") });
                through = through.max(s);
                prev = prev.max(s);
                continue;
            }
            None => continue,
        };
        if numbered.seq <= prev {
            rejected.push(Rejected { seq: numbered.seq, reason: format!("element {index}: numbers must rise") });
            continue;
        }
        prev = numbered.seq;
        through = through.max(numbered.seq);
        match numbered.body {
            LinkItem::Event(event) => {
                let at_ms = numbered.at_ms.min(i64::MAX as u64) as i64;
                match &event {
                    Event::TurnStarted(t) => {
                        turn = TurnChange::Started(t.turn_id.clone());
                        in_turn = true;
                        out_of_turn.turn_started();
                    }
                    Event::TurnEnded(_) => {
                        turn = TurnChange::Ended;
                        in_turn = false;
                    }
                    Event::RawOpen(r) => {
                        raw = Some(Some(sessions::RawFor::of_event(r.purpose, row.contract_version)));
                        session_before_raw = session_event.is_some();
                    }
                    Event::RawClosed => {
                        raw = Some(None);
                        session_before_raw = session_event.is_some();
                    }
                    Event::Session(info) => {
                        // A later report with no vendor id never drops the
                        // one a report before it named.
                        session_event = Some(info.vendor_session_id.clone().or_else(|| session_event.clone().flatten()));
                        session_before_raw = false;
                    }
                    _ => {}
                }
                if !in_turn && outside_a_turn(&event) {
                    out_of_turn.event(at_ms);
                }
                let stored_turn = row.turn_in_flight.as_deref();
                match &event {
                    Event::Session(_) => announced_session = true,
                    Event::TurnStarted(t) if stored_turn == Some(t.turn_id.as_str()) => announced_session = true,
                    Event::ApprovalAsked(_) => {}
                    _ => only_re_announced = false,
                }
                last_at = Some(last_at.unwrap_or(0).max(at_ms));
                *counts.kinds.entry(event_kind(&event)).or_default() += 1;
                counts.stored += 1;
                let event = Numbered { seq: numbered.seq, at_ms: numbered.at_ms, body: event };
                if role == Role::Next {
                    held.push(Held::Event(event));
                } else {
                    sink::each("on_event", session_id, |s| s.on_event(&session, &event));
                }
            }
            LinkItem::Gap(gap) => {
                if gap.from_seq <= gap.to_seq && numbered.seq > gap.to_seq {
                    *counts.kinds.entry("gap").or_default() += 1;
                    counts.stored += 1;
                    if role == Role::Next {
                        held.push(Held::Gap(numbered.seq, gap));
                    } else {
                        sink::each("on_gap", session_id, |s| s.on_gap(&session, numbered.seq, &gap));
                    }
                } else {
                    rejected.push(Rejected {
                        seq: numbered.seq,
                        reason: format!("element {index}: a gap needs from_seq <= to_seq < its own number"),
                    });
                }
            }
            // The pane's own items: numbered with the events, never a turn's.
            LinkItem::Log(log) => {
                *counts.kinds.entry("log").or_default() += 1;
                counts.stored += 1;
                pane_items::on_log(&session, &log);
            }
            LinkItem::Audit(audit) => {
                *counts.kinds.entry("audit").or_default() += 1;
                counts.stored += 1;
                pane_items::on_audit(&session, numbered.seq, &audit);
            }
        }
    }
    counts.rejected = rejected.len();
    out_of_turn.re_announced = announced_session && only_re_announced;
    let db = k2_core::db::try_shared().ok_or_else(store_busy)?;
    let conn = db.lock();
    let now = k2_core::pane::now_ms();
    if role == Role::Next {
        // A run taking over: its numbers are its own until it is current;
        // its first `session` event (its agent is ready) hands the session
        // over to it.
        if let Some(vendor) = session_event.clone() {
            // The hand-over first, so the write-back reads the new run's
            // harness and launch spec; then the takeover's first report is
            // written back before the session event is stored. A write-back
            // that fails leaves the hand-over standing and the rest to the
            // re-sent batch, which comes as the current run's and writes it
            // back. The hand-over re-checks, in its own transaction under
            // this lock, that the session is not dead and this run is still
            // the one taking over (the row was read before the lock): a
            // takeover that ended, was cancelled or was replaced meanwhile
            // promotes nothing and writes nothing back.
            match sessions::promote_next_of(&conn, session_id, row.next_run_id.as_deref(), now) {
                Err(e) => {
                    // Nothing of this batch is recorded, so the pane sends
                    // it again, `session` event and all, and the hand-over
                    // is tried again.
                    log_debug!("[pane-link] session={session_id}: ALARM the hand-over to the run taking over failed: {e}; the batch is not acknowledged and will be sent again");
                    return Err(store_busy());
                }
                Ok(Some(hand)) => {
                    // The batch is the new current run's: its numbers and
                    // its turn are the session's now.
                    let noted = write_back_first(&conn, session_id, &session_event).map_err(|_| "the write-back failed".to_owned()).and_then(|()| {
                        match hand.new_run_id.as_deref() {
                            Some(run) => sessions::note_events_for_run(&conn, session_id, run, through, last_at, &turn, &out_of_turn, now)
                                .map(drop)
                                .map_err(|e| e.to_string()),
                            None => Ok(()),
                        }
                    });
                    if noted.is_ok() {
                        let _ = sessions::note_session_event(&conn, session_id, vendor.as_deref(), now);
                    }
                    drop(conn);
                    // The promotion has committed, so the hand-over is told
                    // whatever the write after it did: the re-sent batch
                    // comes as the current run's and never promotes again.
                    hand_over(session_id, &hand);
                    tell_held(session_id, &session, held);
                    if let Err(e) = noted {
                        log_debug!("[pane-link] session={session_id}: ALARM the batch after the hand-over could not be recorded: {e}; the hand-over stands and the batch will be sent again");
                        return Err(store_busy());
                    }
                    return Ok((EventsResponse { stored_through: through, rejected }, counts));
                }
                Ok(None) => {
                    // This run was promoted meanwhile (by
                    // its own previous batch): it is the current run now, so
                    // the batch is sent again and handled as the current
                    // run's, write-back and all.
                    let now_row = sessions::get(&conn, session_id).map_err(|_| store_busy())?;
                    if now_row.is_some_and(|r| r.state != PaneState::Dead && r.pane_run_id.is_some() && r.pane_run_id == row.next_run_id) {
                        return Err(store_busy());
                    }
                }
            }
        }
        sessions::note_next_events(&conn, session_id, through, now).map_err(|_| store_busy())?;
        drop(conn);
        drop(db);
        tell_held(session_id, &session, held);
        return Ok((EventsResponse { stored_through: through, rejected }, counts));
    }
    // Only while this batch's run is still the current one.
    let run = row.pane_run_id.as_deref().unwrap_or("");
    if session_event.as_ref().is_some_and(Option::is_some) {
        // The write-back only for the current run, checked
        // under this same lock.
        let current = sessions::get(&conn, session_id).map_err(|_| store_busy())?.and_then(|r| r.pane_run_id);
        if current.as_deref() != row.pane_run_id.as_deref() {
            return Err(Reply::stale());
        }
        write_back_first(&conn, session_id, &session_event)?;
    }
    if !sessions::note_events_for_run(&conn, session_id, run, through, last_at, &turn, &out_of_turn, now).map_err(|_| store_busy())? {
        return Err(Reply::stale());
    }
    // In the batch's own order: a `raw_open` after the `session` event
    // leaves the agent not ready, whatever their order in this code.
    if session_before_raw {
        if let Some(vendor) = &session_event {
            let _ = sessions::note_session_event(&conn, session_id, vendor.as_deref(), now);
        }
    }
    if let Some(r) = raw {
        let _ = sessions::set_raw(&conn, session_id, r, now);
    }
    if !session_before_raw {
        if let Some(vendor) = &session_event {
            let _ = sessions::note_session_event(&conn, session_id, vendor.as_deref(), now);
        }
    }
    // The store's guard goes first: the flip takes the session map and the
    // Term lock, never under the store's.
    drop(conn);
    drop(db);
    if let Some(r) = raw {
        keep_screen(session_id, r.is_none());
    }
    Ok((EventsResponse { stored_through: through, rejected }, counts))
}

async fn ack(session_id: &str, row: PaneSession, body: Vec<u8>) -> Reply {
    if body.len() > MAX_SMALL_BODY {
        return Reply::too_large("ack body over its limit");
    }
    let req: AckRequest = match serde_json::from_slice(&body) {
        Ok(r) => r,
        Err(e) => return Reply::bad(&format!("ack body: {}", serde_category(&e))),
    };
    if !row.is_current_run(&req.pane_run_id) {
        return Reply::stale();
    }
    let sid = session_id.to_owned();
    let run = row.pane_run_id.clone();
    let outcome = blocking(move || {
        let recorded = {
            let db = k2_core::db::try_shared()?;
            let conn = db.lock();
            commands::record_ack(&conn, &sid, req.command_seq, &req.result, k2_core::pane::now_ms()).ok()?
        };
        let session = PaneSessionRef { session_id: &sid, pane_run_id: run.as_deref() };
        match &recorded {
            AckRecorded::Recorded { .. } => sink::each("on_ack", &sid, |s| s.on_ack(&session, &req)),
            // Already settled: a daemon that died between the commit and
            // the sinks leaves them untold; they check (S4a).
            AckRecorded::Repeated => sink::each("on_ack_repeated", &sid, |s| s.on_ack_repeated(&session, req.command_seq)),
            _ => {}
        }
        Some((recorded, req.command_seq, req.result.delivery_state()))
    })
    .await
    .flatten();
    match outcome {
        Some((AckRecorded::Recorded { kind, .. }, seq, state)) => {
            log_debug!("[pane-link] session={session_id}: ack command={seq} kind={kind} state={state}");
            Reply::no_content()
        }
        Some((AckRecorded::Repeated, _, _)) => Reply::no_content(),
        Some((AckRecorded::Unknown, _, _)) => Reply::status("404 Not Found", "no command with that number"),
        Some((AckRecorded::NotSent, _, _)) => Reply::status("409 Conflict", "that command was never sent"),
        None => store_busy(),
    }
}

/// The poll's query: `pane_run_id`, `from`, `wait`.
fn parse_query(query: &str) -> Result<(PaneRunId, u64, u64), &'static str> {
    let mut run = None;
    let mut from = None;
    let mut wait = None;
    let mut seen: Vec<&str> = Vec::new();
    for kv in query.split('&').filter(|s| !s.is_empty()) {
        let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
        if matches!(k, "pane_run_id" | "from" | "wait") {
            // A repeated key fails closed, whichever copy a reader would
            // take.
            if seen.contains(&k) {
                return Err("a query key is repeated");
            }
            seen.push(k);
        }
        match k {
            "pane_run_id" => run = PaneRunId::new(v),
            "from" => from = v.parse::<u64>().ok(),
            "wait" => wait = v.parse::<u64>().ok(),
            _ => {}
        }
    }
    Ok((
        run.ok_or("pane_run_id is missing or malformed")?,
        from.ok_or("from is missing or not a number")?,
        wait.unwrap_or(POLL_WAIT_SECS).min(POLL_WAIT_SECS),
    ))
}

async fn commands_poll(stream: &mut UnixStream, session_id: &str, row: PaneSession, role: Role, query: &str) -> Reply {
    let (run, from, wait) = match parse_query(query) {
        Ok(q) => q,
        Err(why) => return Reply::bad(why),
    };
    // A run taking over may poll: it is served nothing until its agent is
    // ready and it is current (the poll then serves it at once).
    if !run_matches(&row, role, &run) {
        return Reply::stale();
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs(wait);
    death::note_seen(session_id);
    {
        let sid = session_id.to_owned();
        blocking(move || {
            if let Some(db) = k2_core::db::try_shared() {
                let _ = sessions::note_poll(&db.lock(), &sid, k2_core::pane::now_ms());
            }
        })
        .await;
    }
    let notify = k2_core::pane::notify::waiter(session_id);
    let started = Instant::now();
    loop {
        let notified = notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        // A pane that hung up gets nothing marked sent.
        if crate::cell_server::peer_hung_up(stream) {
            return answered();
        }
        let sid = session_id.to_owned();
        let run_id = run.as_str().to_owned();
        let taken = blocking(move || take_for_poll(&sid, &run_id, from)).await;
        let (cmds, too_large, settled) = match taken {
            Some(Ok(Taken::Commands(cmds, too_large, settled))) => (cmds, too_large, settled),
            Some(Ok(Taken::Dead)) => return Reply::ended(),
            Some(Ok(Taken::Stale)) => return Reply::stale(),
            Some(Err(())) | None => return store_busy(),
        };
        if too_large > 0 {
            log_debug!("[pane-link] session={session_id}: {too_large} command(s) over the link's size limit failed, not served");
        }
        if !settled.is_empty() {
            // The daemon failed these itself: the sinks tell their senders
            // (with no store guard held).
            let sid = session_id.to_owned();
            blocking(move || {
                let session = PaneSessionRef { session_id: &sid, pane_run_id: None };
                for seq in &settled {
                    sink::each("on_settled", &sid, |s| s.on_settled(&session, *seq));
                }
            })
            .await;
        }
        if !cmds.is_empty() {
            death::note_seen(session_id);
            let seqs: Vec<u64> = cmds.iter().map(|c| c.seq).collect();
            let kinds: Vec<&str> = cmds.iter().map(|c| commands::kind_of(&c.body)).collect();
            let summary = format!("{}..={} kinds=[{}]", seqs[0], seqs[seqs.len() - 1], kinds.join(","));
            if write(stream, Reply::ok(&CommandsResponse { commands: cmds })).await {
                log_debug!(
                    "[pane-link] session={session_id}: served commands {summary} after {} ms",
                    started.elapsed().as_millis()
                );
            } else {
                // Never reached the pane: not sent, so any run may have them.
                let sid = session_id.to_owned();
                let undone = blocking(move || {
                    let db = k2_core::db::try_shared()?;
                    let conn = db.lock();
                    commands::unmark_sent(&conn, &sid, &seqs).ok()
                })
                .await
                .flatten();
                log_debug!(
                    "[pane-link] session={session_id}: commands {summary} could not be written; {} unmarked",
                    undone.map_or_else(|| "none".to_owned(), |n| n.to_string())
                );
            }
            return answered();
        }
        if tokio::time::Instant::now() >= deadline {
            death::note_seen(session_id);
            return Reply::ok(&CommandsResponse::<Numbered<k5_agent_link::Command>> { commands: Vec::new() });
        }
        let mut hangup = tokio::time::interval(HANGUP_CHECK);
        hangup.tick().await;
        loop {
            tokio::select! {
                _ = &mut notified => break,
                _ = tokio::time::sleep_until(deadline) => break,
                _ = hangup.tick() => {
                    if crate::cell_server::peer_hung_up(stream) {
                        return answered();
                    }
                }
            }
        }
    }
}

/// What one look at the queue found.
enum Taken {
    /// The commands to serve, how many were over the size limit (failed),
    /// and every command the look failed (over the limit, or an unreadable
    /// row) for the sinks.
    Commands(Vec<Numbered<k5_agent_link::Command>>, usize, Vec<u64>),
    /// The session died while the poll was held.
    Dead,
    /// A newer pane run said hello while the poll was held (a re-mint).
    Stale,
}

/// Take what the poll may serve and pass each command through the gate: a
/// command over its limit is failed (`too_large`), never served.
fn take_for_poll(session_id: &str, run: &str, from: u64) -> Result<Taken, ()> {
    let db = k2_core::db::try_shared().ok_or(())?;
    let conn = db.lock();
    let row = sessions::get(&conn, session_id).map_err(|_| ())?.ok_or(())?;
    if row.state == PaneState::Dead {
        return Ok(Taken::Dead);
    }
    if row.pane_run_id.as_deref() != Some(run) {
        // A run taking over waits (nothing is served to it before it is
        // current); any other run is stale. A command is only ever served
        // to the current run.
        if row.takeover_pending() && row.next_run_id.as_deref() == Some(run) {
            return Ok(Taken::Commands(Vec::new(), 0, Vec::new()));
        }
        return Ok(Taken::Stale);
    }
    let (taken, mut settled) =
        commands::take_unsent_reporting(&conn, session_id, from, run, k2_core::pane::now_ms()).map_err(|_| ())?;
    drop(conn);
    // A queued message is asked about again as the pane takes it, with the
    // lock let go: the question looks at the live sessions too.
    let asked: Vec<_> = taken
        .into_iter()
        .map(|cmd| {
            let may = match &cmd.body {
                k5_agent_link::Command::Deliver { delivery_id, .. } => crate::typing_rights::queued_may_go(delivery_id, session_id),
                _ => Ok(()),
            };
            (cmd, may)
        })
        .collect();
    let conn = db.lock();
    let gate = GateSession { socket_session: session_id, credential_session: &row.session_id };
    let mut serve = Vec::with_capacity(asked.len());
    let mut too_large = 0;
    for (cmd, may) in asked {
        let deliver = matches!(cmd.body, k5_agent_link::Command::Deliver { .. });
        let len = k5_agent_link::encoded_len(&cmd.body).unwrap_or(usize::MAX);
        if let Err(why) = may {
            let mv = commands::Move::to(k5_agent_link::DeliveryState::Failed).reason(why);
            if let Ok(commands::Settled::Moved { .. }) =
                commands::settle(&conn, commands::Target::Seq { session_id, seq: cmd.seq }, &mv, k2_core::pane::now_ms())
            {
                settled.push(cmd.seq);
            }
            continue;
        }
        match pane_gate::check(gate, Direction::TurnIn { deliver }, len) {
            Ok(()) => serve.push(cmd),
            Err(refusal) => {
                too_large += 1;
                // Through the settle function (S4a), so the delivery row and
                // the sender hear of it ([`sink::PaneEventSink::on_settled`]).
                let mv = commands::Move::to(k5_agent_link::DeliveryState::Failed).reason(refusal.as_str());
                if let Ok(commands::Settled::Moved { .. }) =
                    commands::settle(&conn, commands::Target::Seq { session_id, seq: cmd.seq }, &mv, k2_core::pane::now_ms())
                {
                    settled.push(cmd.seq);
                }
            }
        }
    }
    Ok(Taken::Commands(serve, too_large, settled))
}

/// A poll's look: the delivery ids it serves, and the commands it failed.
#[cfg(test)]
pub(crate) fn poll_for_tests(session_id: &str, run: &str, from: u64) -> (Vec<String>, Vec<u64>) {
    match take_for_poll(session_id, run, from) {
        Ok(Taken::Commands(serve, _, settled)) => {
            let ids = serve
                .into_iter()
                .filter_map(|c| match c.body {
                    k5_agent_link::Command::Deliver { delivery_id, .. } => Some(delivery_id),
                    _ => None,
                })
                .collect();
            (ids, settled)
        }
        _ => panic!("the poll took no commands"),
    }
}

#[cfg(test)]
pub(crate) fn parse_query_for_tests(query: &str) -> Result<(PaneRunId, u64, u64), &'static str> {
    parse_query(query)
}
