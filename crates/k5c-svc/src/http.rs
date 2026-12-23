//! The HTTP API (`k5c service API, v1`): HTTP/1.1 and JSON on loopback or a
//! Unix socket. TLS ends in front of it.
//!
//! Bounds: the request head by size and time, every body by size and by how
//! long it may stand still, a response nobody reads, the number of
//! connections (one past it is closed unanswered), each account's
//! connections from the first request with its token, and token checks at
//! once. Connections that never show a token are bounded only by the head's
//! time and the total: the TLS proxy in front limits those by address.
//!
//! One log line per request: the route's name, the status, the token's and
//! the run's id. Never the raw path, the token, a body or a query.

use std::convert::Infallible;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use http_body_util::{BodyExt, Limited};
use hyper::body::{Body, Bytes, Frame, Incoming, SizeHint};
use hyper::header::{AUTHORIZATION, CONNECTION, CONTENT_LENGTH, CONTENT_TYPE};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response};
use hyper_util::rt::{TokioIo, TokioTimer};
use k2_node::util::now;
use k2_node_proto::crypto::b64;
use serde_json::{json, Value};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::sync::{mpsc, Semaphore};
use tokio::time::{timeout, Sleep};

use crate::config::Listen;
use crate::log;
use crate::runlog::Reader;
use crate::service::{err, internal, Api, Counted, Service, Upload};
use crate::store::{month_of, Token};

/// A run as JSON: the guest wire takes at most 1 MiB of it.
const JSON_MAX: usize = 1 << 20;
/// The request head; also what one read of a body takes.
const HEAD_MAX: usize = 64 * 1024;
/// Log bytes per response chunk.
const LOG_CHUNK: usize = 256 * 1024;
/// An upload's bytes are counted in the disk budget and written in parts of
/// this size: one look at the budget and the free space a part.
const UPLOAD_PART: usize = 64 * 1024;
/// How long bytes wait for more before they are counted and written.
const UPLOAD_LINGER: Duration = Duration::from_millis(20);
const LIST_MAX: usize = 200;

// ── The listener ──────────────────────────────────────────────────────

pub enum Bound {
    Tcp(tokio::net::TcpListener),
    Unix(tokio::net::UnixListener),
}

/// Bind `listen` (call inside a tokio runtime).
pub fn bind(listen: &Listen) -> Result<Bound, String> {
    match listen {
        Listen::Tcp(a) => {
            let l = std::net::TcpListener::bind(a).map_err(|e| format!("listen on {a}: {e}"))?;
            l.set_nonblocking(true).map_err(|e| e.to_string())?;
            tokio::net::TcpListener::from_std(l).map(Bound::Tcp).map_err(|e| e.to_string())
        }
        // 0660: the TLS proxy in front joins our group. It replaces a stale
        // socket only.
        Listen::Unix(p) => {
            let l = k2_node::admin::server::bind(p, None)?;
            l.set_nonblocking(true).map_err(|e| e.to_string())?;
            tokio::net::UnixListener::from_std(l).map(Bound::Unix).map_err(|e| e.to_string())
        }
    }
}

/// Serve until the process ends.
pub async fn serve(svc: Arc<Service>, l: Bound) {
    let room = Arc::new(Semaphore::new(svc.cfg.limits.max_connections));
    loop {
        let sock: std::io::Result<Box<dyn Socket>> = match &l {
            Bound::Tcp(l) => l.accept().await.map(|(s, _)| Box::new(s) as Box<dyn Socket>),
            Bound::Unix(l) => l.accept().await.map(|(s, _)| Box::new(s) as Box<dyn Socket>),
        };
        let Ok(sock) = sock else {
            // Out of descriptors, most likely: don't spin.
            tokio::time::sleep(Duration::from_millis(50)).await;
            continue;
        };
        let Ok(permit) = room.clone().try_acquire_owned() else { continue };
        let svc = svc.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let io = TokioIo::new(Stall { io: sock, limit: svc.tune.stall, waiting: None });
            let (head, svc) = (svc.tune.header_read, svc);
            // Whose it is, once a token said so; let go when it closes.
            let whose: Whose = Arc::default();
            let handler = service_fn(move |req| {
                let (svc, whose) = (svc.clone(), whose.clone());
                async move { Ok::<_, Infallible>(answer(svc, req, &whose).await) }
            });
            let _ = http1::Builder::new().timer(TokioTimer::new()).header_read_timeout(head).max_buf_size(HEAD_MAX).serve_connection(io, handler).await;
        });
    }
}

/// The account a connection counts for. A proxy may send another account's
/// request on it next: then it counts for that one.
type Whose = Arc<Mutex<Option<Counted>>>;

fn count_for(svc: &Service, whose: &Whose, account: &str) -> Api<()> {
    let mut w = whose.lock().unwrap_or_else(|p| p.into_inner());
    if !w.as_ref().is_some_and(|c| c.is(account)) {
        *w = None;
        *w = Some(svc.connection(account)?);
    }
    Ok(())
}

trait Socket: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Socket for T {}

/// A socket whose writes fail once the client has read nothing for `limit`.
struct Stall {
    io: Box<dyn Socket>,
    limit: Duration,
    waiting: Option<Pin<Box<Sleep>>>,
}

impl Stall {
    fn watch<T>(&mut self, cx: &mut Context<'_>, p: Poll<std::io::Result<T>>) -> Poll<std::io::Result<T>> {
        if p.is_ready() {
            self.waiting = None;
            return p;
        }
        let limit = self.limit;
        let sleep = self.waiting.get_or_insert_with(|| Box::pin(tokio::time::sleep(limit)));
        sleep.as_mut().poll(cx).map(|_| Err(std::io::ErrorKind::TimedOut.into()))
    }
}

impl AsyncRead for Stall {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, b: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.io).poll_read(cx, b)
    }
}

impl AsyncWrite for Stall {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, b: &[u8]) -> Poll<std::io::Result<usize>> {
        let p = Pin::new(&mut self.io).poll_write(cx, b);
        self.watch(cx, p)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        let p = Pin::new(&mut self.io).poll_flush(cx);
        self.watch(cx, p)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.io).poll_shutdown(cx)
    }
}

/// A response body: whole, or chunks as they come.
pub enum Out {
    Full(Option<Bytes>),
    Stream(mpsc::Receiver<Bytes>),
}

impl Body for Out {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        match &mut *self {
            Out::Full(b) => Poll::Ready(b.take().map(|b| Ok(Frame::data(b)))),
            Out::Stream(rx) => rx.poll_recv(cx).map(|b| b.map(|b| Ok(Frame::data(b)))),
        }
    }
    fn is_end_stream(&self) -> bool {
        matches!(self, Out::Full(None))
    }
    fn size_hint(&self) -> SizeHint {
        match self {
            Out::Full(b) => SizeHint::with_exact(b.as_ref().map_or(0, |b| b.len() as u64)),
            Out::Stream(_) => SizeHint::default(),
        }
    }
}

// ── One request ───────────────────────────────────────────────────────

fn reply(status: u16, v: &Value) -> Response<Out> {
    let mut r = Response::new(Out::Full(Some(v.to_string().into())));
    *r.status_mut() = hyper::StatusCode::from_u16(status).unwrap_or(hyper::StatusCode::INTERNAL_SERVER_ERROR);
    r.headers_mut().insert(CONTENT_TYPE, hyper::header::HeaderValue::from_static("application/json"));
    r
}

/// What a request asks for, with the name its log line gets.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Route {
    Create,
    List,
    Get(String),
    Source(String),
    Cancel(String),
    Logs(String),
    Me,
    Usage,
    RevokeSelf,
}

impl Route {
    fn of(method: &Method, path: &str) -> Option<Route> {
        let parts: Vec<&str> = path.strip_prefix("/v1/")?.split('/').collect();
        let id = |s: &str| (s.len() == 18 && s.starts_with("r_") && s[2..].bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))).then(|| s.to_string());
        Some(match (method.as_str(), parts.as_slice()) {
            ("POST", ["runs"]) => Route::Create,
            ("GET", ["runs"]) => Route::List,
            ("GET", ["runs", r]) => Route::Get(id(r)?),
            ("PUT", ["runs", r, "source"]) => Route::Source(id(r)?),
            ("POST", ["runs", r, "cancel"]) => Route::Cancel(id(r)?),
            ("GET", ["runs", r, "logs"]) => Route::Logs(id(r)?),
            ("GET", ["me"]) => Route::Me,
            ("GET", ["usage"]) => Route::Usage,
            ("DELETE", ["tokens", "self"]) => Route::RevokeSelf,
            _ => return None,
        })
    }

    fn name(&self) -> (&'static str, &str) {
        match self {
            Route::Create => ("runs.create", "-"),
            Route::List => ("runs.list", "-"),
            Route::Get(r) => ("runs.get", r),
            Route::Source(r) => ("runs.source", r),
            Route::Cancel(r) => ("runs.cancel", r),
            Route::Logs(r) => ("runs.logs", r),
            Route::Me => ("me", "-"),
            Route::Usage => ("usage", "-"),
            Route::RevokeSelf => ("tokens.revoke_self", "-"),
        }
    }

    /// Any one of these.
    fn scopes(&self) -> &'static [&'static str] {
        match self {
            Route::Create | Route::Source(_) | Route::Cancel(_) => &["run"],
            Route::List | Route::Get(_) | Route::Logs(_) => &["read", "run"],
            Route::Usage => &["usage"],
            Route::Me | Route::RevokeSelf => &[],
        }
    }
}

async fn answer(svc: Arc<Service>, req: Request<Incoming>, whose: &Whose) -> Response<Out> {
    let began = Instant::now();
    let route = Route::of(req.method(), req.uri().path());
    let (name, run) = route.as_ref().map_or(("unknown", "-"), |r| r.name());
    let (name, run) = (name, run.to_string());
    let mut token_id = "-".to_string();
    let r = handle(&svc, req, route, &mut token_id, whose).await.unwrap_or_else(|e| {
        let mut r = reply(e.status(), &e.json());
        if e.status() >= 400 {
            // The body may not have been read: don't parse it as a request.
            r.headers_mut().insert(CONNECTION, hyper::header::HeaderValue::from_static("close"));
        }
        r
    });
    log(&format!("{name} {} token {token_id} run {run} {} ms", r.status().as_u16(), began.elapsed().as_millis()));
    r
}

/// The service's calls block (SQLite, root's socket).
async fn blocking<T: Send + 'static>(svc: &Arc<Service>, f: impl FnOnce(&Service) -> Api<T> + Send + 'static) -> Api<T> {
    let svc = svc.clone();
    tokio::task::spawn_blocking(move || f(&svc)).await.map_err(internal)?
}

fn query<'a>(req: &'a Request<Incoming>, key: &str) -> Option<&'a str> {
    req.uri().query()?.split('&').filter_map(|p| p.split_once('=')).find(|(k, _)| *k == key).map(|(_, v)| v)
}

fn number(req: &Request<Incoming>, key: &str, default: u64) -> Api<u64> {
    query(req, key).map_or(Ok(default), |v| v.parse().map_err(|_| err("bad_request", format!("{key}: a number"))))
}

async fn handle(svc: &Arc<Service>, req: Request<Incoming>, route: Option<Route>, token_id: &mut String, whose: &Whose) -> Api<Response<Out>> {
    let presented = req.headers().get(AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.split_once(' ')).filter(|(s, _)| s.eq_ignore_ascii_case("bearer")).map(|(_, t)| t.trim().to_string()).unwrap_or_default();
    // Our copy is wiped once it's checked.
    let presented = zeroize::Zeroizing::new(presented);
    // Few at a time, so tokens that are no good can't crowd the database.
    let turn = timeout(svc.tune.auth_wait, svc.auths.acquire()).await.map_err(|_| svc.too_busy())?.map_err(internal)?;
    let t: Token = blocking(svc, move |s| s.auth(&presented)).await?;
    drop(turn);
    // Known from here on: a refusal's log line names it too.
    token_id.clone_from(&t.id);
    svc.rate(&t.account_id)?;
    count_for(svc, whose, &t.account_id)?;
    let route = route.ok_or_else(|| err("not_found", "no such route"))?;
    if !route.scopes().is_empty() && !route.scopes().iter().any(|s| t.may(s)) {
        return Err(err("token_scope", format!("the token needs the scope {}", route.scopes().join(" or "))));
    }
    let account = t.account_id.clone();
    match route {
        Route::Create => {
            let body = body_json(svc, req).await?;
            Ok(reply(201, &blocking(svc, move |s| s.create(&t, &body)).await?))
        }
        Route::List => {
            let limit = number(&req, "limit", 50)?;
            if !(1..=LIST_MAX as u64).contains(&limit) {
                return Err(err("bad_request", format!("limit: 1-{LIST_MAX}")));
            }
            let before = query(&req, "before").map(str::to_string);
            if before.as_deref() == Some("") {
                return Err(err("bad_request", "before: a run's id"));
            }
            Ok(reply(200, &blocking(svc, move |s| s.runs_json(&account, limit as usize, before.as_deref())).await?))
        }
        Route::Get(id) => Ok(reply(200, &blocking(svc, move |s| s.run_json(&account, &id)).await?)),
        Route::Source(id) => source(svc, req, t, id).await,
        Route::Cancel(id) => {
            let (open, run) = blocking(svc, move |s| s.cancel(&account, &id)).await?;
            Ok(reply(if open { 202 } else { 200 }, &run))
        }
        Route::Logs(id) => {
            let follow = match query(&req, "follow") {
                None | Some("0") => false,
                Some("1") => true,
                Some(_) => return Err(err("bad_request", "follow: 0 or 1")),
            };
            let from = number(&req, "from", 0)?;
            logs(svc, from, follow, t, id).await
        }
        Route::Me => {
            let l = &svc.cfg.limits;
            Ok(reply(
                200,
                &json!({
                    "account": t.account_id,
                    "token": { "id": t.id, "scopes": t.scopes, "expires_at": t.expires_at, "max_size": t.max_size.label(), "cap_microusd": t.cap_microusd },
                    "limits": { "running": l.running, "queued": l.queued },
                }),
            ))
        }
        Route::Usage => {
            let month = query(&req, "month").map_or_else(|| month_of(now()), str::to_string);
            if !valid_month(&month) {
                return Err(err("bad_request", "month: like 2026-12"));
            }
            let m = month.clone();
            let u = blocking(svc, move |s| s.store.usage(&account, &m).map_err(internal)).await?;
            Ok(reply(200, &json!({ "month": month, "runs": u.runs, "billed_secs": { "s": u.secs[0], "m": u.secs[1], "l": u.secs[2], "xl": u.secs[3] }, "cost_microusd": u.cost_microusd })))
        }
        Route::RevokeSelf => {
            blocking(svc, move |s| s.store.token_revoke(&t.id).map_err(internal)).await?;
            Ok(reply(200, &json!({ "revoked": true })))
        }
    }
}

pub fn valid_month(m: &str) -> bool {
    let b = m.as_bytes();
    b.len() == 7 && b[4] == b'-' && b.iter().enumerate().all(|(i, c)| i == 4 || c.is_ascii_digit()) && ("01"..="12").contains(&&m[5..])
}

async fn body_json(svc: &Service, req: Request<Incoming>) -> Api<Bytes> {
    match timeout(svc.tune.stall, Limited::new(req.into_body(), JSON_MAX).collect()).await {
        Ok(Ok(b)) => Ok(b.to_bytes()),
        Ok(Err(_)) => Err(err("bad_request", format!("the body broke off or is over {JSON_MAX} bytes"))),
        Err(_) => Err(err("bad_request", "the body came too slowly")),
    }
}

/// `PUT …/source`: to a file of ours (0600), counted as it comes. Bytes are
/// written in parts of [`UPLOAD_PART`], or after [`UPLOAD_LINGER`] with no
/// more; each part is counted in the disk budget before it is written.
/// Every `stream_check` the token, its account and the switch are looked at
/// again, also while no byte comes.
async fn source(svc: &Arc<Service>, req: Request<Incoming>, t: Token, id: String) -> Api<Response<Out>> {
    let _stream = svc.stream(&t.account_id)?;
    let token_id = t.id.clone();
    let max = svc.cfg.limits.source_bytes;
    let too_big = || err("source_too_big", format!("the source is over {max} bytes"));
    let said = req.headers().get(CONTENT_LENGTH).and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<u64>().ok());
    let mut up = blocking(svc, move |s| s.upload(&t, &id, said.filter(|n| *n <= max))).await?;
    if said.is_some_and(|n| n > max) {
        return Err(too_big());
    }
    let mut f = tokio::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&up.part).await.map_err(internal)?;
    let until = Instant::now() + up.until;
    let mut body = req.into_body();
    // What came and isn't written yet; `n` counts it too.
    let mut part: Vec<u8> = Vec::with_capacity(UPLOAD_PART);
    let mut n = 0u64;
    let (mut moved, mut checked) = (Instant::now(), Instant::now());
    loop {
        if checked.elapsed() >= svc.tune.stream_check {
            let who = token_id.clone();
            blocking(svc, move |s| s.still_admitted(&who)).await?;
            checked = Instant::now();
        }
        let give_up = until.min(moved + svc.tune.stall);
        let mut wake = give_up.min(checked + svc.tune.stream_check);
        if !part.is_empty() {
            wake = wake.min(moved + UPLOAD_LINGER);
        }
        let frame = match timeout(wake.saturating_duration_since(Instant::now()), body.frame()).await {
            Err(_) if Instant::now() < give_up => {
                put(&mut up, svc, n, &mut part, &mut f).await?;
                continue;
            }
            Err(_) => return Err(err("bad_request", "the source came too slowly")),
            Ok(None) => break,
            Ok(Some(Err(_))) => return Err(err("bad_request", "the source broke off")),
            Ok(Some(Ok(f))) => f,
        };
        moved = Instant::now();
        let Ok(b) = frame.into_data() else { continue };
        n += b.len() as u64;
        if n > max {
            return Err(too_big());
        }
        up.still_open()?;
        part.extend_from_slice(&b);
        if part.len() >= UPLOAD_PART {
            put(&mut up, svc, n, &mut part, &mut f).await?;
        }
    }
    put(&mut up, svc, n, &mut part, &mut f).await?;
    f.flush().await.map_err(internal)?;
    drop(f);
    Ok(reply(200, &blocking(svc, move |s| s.uploaded(up)).await?))
}

/// Write `part`, the end of the upload's first `n` bytes: counted first, so
/// the disk budget holds for every byte on disk.
async fn put(up: &mut Upload, svc: &Service, n: u64, part: &mut Vec<u8>, f: &mut tokio::fs::File) -> Api<()> {
    if part.is_empty() {
        return Ok(());
    }
    up.count(n, svc)?;
    f.write_all(part).await.map_err(internal)?;
    part.clear();
    Ok(())
}

// ── Logs ──────────────────────────────────────────────────────────────

async fn logs(svc: &Arc<Service>, from: u64, follow: bool, t: Token, id: String) -> Api<Response<Out>> {
    let (account, token_id) = (t.account_id, t.id);
    let stream = svc.stream(&account)?;
    let (a, r) = (account.clone(), id.clone());
    let reader = blocking(svc, move |s| open_log(s, &a, &r, from)).await?;
    let (tx, rx) = mpsc::channel(2);
    let svc = svc.clone();
    tokio::spawn(async move {
        // Counted until the stream ends.
        let _stream = stream;
        // An error ends the stream without its `end` line: the client
        // reconnects from its last offset.
        if let Err(e) = send_log(&svc, (&account, &token_id), &id, follow, from, reader, &tx).await {
            log(&format!("run {id}: send its log: {}", e.message));
        }
    });
    let mut r = Response::new(Out::Stream(rx));
    r.headers_mut().insert(CONTENT_TYPE, hyper::header::HeaderValue::from_static("application/x-ndjson"));
    Ok(r)
}

/// `None`: there is no log file (yet, or it is deleted).
fn open_log(s: &Service, account: &str, id: &str, from: u64) -> Api<Option<Reader>> {
    // Is it this account's? Before anything is said about its log.
    let run = s.run_row(account, id)?;
    let past = || err("bad_request", "from: past the end of the log");
    match Reader::open(&s.log_path(id), from) {
        Ok(Some(r)) => Ok(Some(r)),
        Ok(None) => Err(past()),
        // An ended run's log may just have gone to make room.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (from == 0 || run.state == "ended").then_some(None).ok_or_else(past),
        Err(e) => Err(internal(e)),
    }
}

async fn send_log(svc: &Arc<Service>, (account, token_id): (&str, &str), id: &str, follow: bool, from: u64, mut reader: Option<Reader>, tx: &mpsc::Sender<Bytes>) -> Api<()> {
    let mut checked = Instant::now();
    loop {
        // Revoked or expired since: the stream ends here, without its `end`
        // line, and the client that comes back is told `token_bad`.
        if checked.elapsed() >= svc.tune.stream_check {
            checked = Instant::now();
            let who = token_id.to_string();
            if !blocking(svc, move |s| s.may_read_on(&who)).await? {
                log(&format!("run {id}: its log stream ends: token {token_id} is revoked or expired"));
                return Ok(());
            }
        }
        // Whether it has ended comes before the last look at the log: so
        // after the end nothing is missed.
        let news = svc.news(id);
        let (a, r) = (account.to_string(), id.to_string());
        let (back, lines, run) = blocking(svc, move |s| {
            let read = |reader: &mut Option<Reader>| {
                if reader.is_none() {
                    *reader = open_log(s, &a, &r, from)?;
                }
                reader.as_mut().map_or(Ok(vec![]), |x| x.read(LOG_CHUNK).map_err(internal))
            };
            let mut recs = read(&mut reader)?;
            // The run is looked up only once the log has nothing new, not for
            // every chunk.
            let mut run = Value::Null;
            if recs.is_empty() && follow {
                run = s.run_json(&a, &r)?;
                recs = read(&mut reader)?;
            }
            let lines: String = recs.iter().map(|x| format!("{{\"o\":{},\"s\":\"{}\",\"d\":\"{}\"}}\n", x.next, x.stream, b64(&x.data))).collect();
            Ok((reader, lines, run))
        })
        .await?;
        reader = back;
        if !lines.is_empty() {
            if tx.send(lines.into()).await.is_err() {
                return Ok(());
            }
            continue;
        }
        if !follow {
            return Ok(());
        }
        if run["state"] == "ended" {
            if tx.send(format!("{}\n", json!({ "end": run })).into()).await.is_ok() {
                // Read to the end: zero retention deletes the files now.
                let (a, r) = (account.to_string(), id.to_string());
                blocking(svc, move |s| s.read_to_end(&a, &r)).await?;
            }
            return Ok(());
        }
        let Some(mut news) = news else { continue };
        tokio::select! {
            _ = tx.closed() => return Ok(()),
            _ = news.changed() => {}
            _ = tokio::time::sleep(svc.tune.ping) => {
                if tx.send(Bytes::from_static(b"{\"ping\":1}\n")).await.is_err() {
                    return Ok(());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes_are_exact() {
        let of = |m: &str, p: &str| Route::of(&m.parse().unwrap(), p);
        let id = "r_0123456789abcdef".to_string();
        assert_eq!(of("POST", "/v1/runs"), Some(Route::Create));
        assert_eq!(of("GET", &format!("/v1/runs/{id}/logs")), Some(Route::Logs(id.clone())));
        assert_eq!(of("PUT", &format!("/v1/runs/{id}/source")), Some(Route::Source(id.clone())));
        for (m, p) in [("GET", "/v1/runs/"), ("GET", "/v1/runs/r_x"), ("GET", "/v1/runs/../../etc"), ("GET", "/v1/runs/r_0123456789ABCDEF"), ("DELETE", "/v1/runs"), ("GET", "/"), ("GET", "/v1/me/")] {
            assert_eq!(of(m, p), None, "{m} {p}");
        }
        assert!(valid_month("2026-12") && !valid_month("2026-13") && !valid_month("2026-00") && !valid_month("2026/12") && !valid_month("26-12"));
    }
}
