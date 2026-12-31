//! How much of a body is read before anyone is known (0.47.7).
//!
//! A public route (signing in, pairing, an email link, claiming a new
//! server) and a request that carries no credential at all get a small cap,
//! judged from `Content-Length` before any of the body is read: 413, and the
//! connection closes. Routes whose own handler caps its body are left to it
//! ([`CAPPED_BY_HANDLER`]). The same cap is held again where the body is read
//! ([`limit`]), and there any other `/cli` route takes more only for a
//! credential that is live. The answers the dispatcher gives before its gates
//! read at most the same ([`answer_early`]).

use std::cell::RefCell;
use std::future::Future;

use tokio::net::TcpStream;

use super::http::{self, BodyTooLarge};

/// The cap: a sign-in, a code and a device name fit many times over.
pub const SMALL: usize = 16 * 1024;

/// Public POST routes (no credential needed) that take [`SMALL`], plus the
/// routes that make a pairing code and the sign-out.
pub const SMALL_ROUTES: &[&str] = &[
    "/cli/auth/device/child/pair",
    "/cli/auth/device/child/pair-code",
    "/cli/auth/device/pair",
    "/cli/auth/device/pair-code",
    "/cli/auth/device/pair/check",
    "/cli/auth/device/password-ticket",
    "/cli/auth/login",
    "/cli/auth/logout",
    "/cli/auth/mfa/verify",
    "/cli/auth/password/link/use",
    "/cli/email/stop",
    "/cli/email/verify",
    "/cli/federation/pair/request",
    "/cli/skin/auth/exchange",
    "/cli/skin/login",
    "/cli/skin/logout",
    "/cli/skin/pair",
    "/cli/skin/pair/check",
    "/cli/skin/password/change",
    "/cli/skin/password/forgot",
    "/cli/skin/password/reset",
    "/cli/skin/refresh",
    "/cli/users/claim-first-owner",
];

/// Public POST routes whose handler reads a capped body itself (signed
/// envelopes and the mail server's events, larger than [`SMALL`]).
pub const CAPPED_BY_HANDLER: &[&str] = &[
    "/cli/email/events",
    "/cli/federation/address",
    "/cli/federation/compute-seat",
    "/cli/federation/compute-share",
    "/cli/federation/inbound",
    "/cli/federation/vault-handoff",
    "/cli/federation/vault-recipient",
];

/// The cap for this request, when it has one. `credential`: it carries a
/// Bearer, a `token=` or, on an App's address, the App's session cookie.
pub fn cap(path: &str, credential: bool) -> Option<usize> {
    if SMALL_ROUTES.contains(&path) {
        return Some(SMALL);
    }
    (!credential && path.starts_with("/cli/") && !CAPPED_BY_HANDLER.contains(&path)).then_some(SMALL)
}

/// Whether `head` (the peeked request, for `path_and_query`) declares more
/// than its route takes.
fn over_cap(head: &str, path_and_query: &str, bearer: Option<&str>) -> Result<Option<usize>, http::BadContentLength> {
    let Some(len) = http::content_length(head)? else { return Ok(None) };
    let (path, query) = path_and_query.split_once('?').unwrap_or((path_and_query, ""));
    let credential = bearer.is_some()
        || http::extract_token(query).is_some_and(|t| !t.is_empty())
        || (http::host_is_skin_cookie_class(head) && http::app_cookie_values(head).into_iter().any(http::is_credential));
    Ok(cap(path, credential).filter(|max| len > *max).map(|_| len))
}

/// One request's body: what it may send, and whether it was left unread.
#[derive(Default)]
struct Request {
    path: String,
    /// The credential every gate judged (`effective_auth_query`'s).
    credential: Option<String>,
    owner_token: String,
    /// Whether that credential is a live one; asked at most once.
    known: Option<bool>,
    /// Set by [`note_unread`]: the bytes still to come, when they're known.
    unread: Option<Option<usize>>,
    /// A declared body that hadn't all come with the head: the bytes of head
    /// and body together. Cleared once the body is read ([`note_read`]).
    awaited: Option<usize>,
}

tokio::task_local! {
    static REQUEST: RefCell<Request>;
}

/// Run one connection's keep-alive loop with its request's body rules.
pub(crate) fn scope<F: Future>(f: F) -> impl Future<Output = F::Output> {
    REQUEST.scope(RefCell::new(Request::default()), f)
}

/// Forget the last request on this connection, before the next one's head.
pub(crate) fn reset() {
    let _ = REQUEST.try_with(|r| *r.borrow_mut() = Request::default());
}

/// A new request, for `path`: nobody is known yet. `arrived`: how many bytes
/// of it (`head` first) had come when its head was whole.
pub(crate) fn start(path: &str, owner_token: &str, head: &str, arrived: usize) {
    let whole = head_len(head).saturating_add(http::content_length(head).ok().flatten().unwrap_or(0));
    let awaited = (whole > arrived).then_some(whole);
    let _ = REQUEST.try_with(|r| {
        *r.borrow_mut() = Request { path: path.to_string(), owner_token: owner_token.to_string(), awaited, ..Request::default() }
    });
}

/// The bytes of a request head, its blank line included.
fn head_len(head: &str) -> usize {
    head.find("\r\n\r\n").map_or(head.len(), |i| i + 4)
}

/// The request's one credential, once its sources are folded together.
pub(crate) fn note_credential(token: Option<&str>) {
    let _ = REQUEST.try_with(|r| r.borrow_mut().credential = token.filter(|t| !t.is_empty()).map(str::to_string));
}

/// How much body the request being read may send, at the one place a body is
/// read ([`http::read_post_body`] and its capped twin). A route with a cap
/// takes that. Any other `/cli` route takes more than [`SMALL`] only for a
/// credential that is live: looked up once, and only for a body that big.
/// Outside a connection's [`scope`]: no limit of ours.
pub(crate) fn limit(declared: Option<usize>) -> usize {
    REQUEST
        .try_with(|r| {
            let mut r = r.borrow_mut();
            if let Some(max) = cap(&r.path, r.credential.is_some()) {
                return max;
            }
            if !r.path.starts_with("/cli/") || CAPPED_BY_HANDLER.contains(&r.path.as_str()) || declared.is_some_and(|len| len <= SMALL) {
                return usize::MAX;
            }
            let known = match (r.known, &r.credential) {
                (Some(known), _) => known,
                (None, Some(t)) => is_live(t, &r.owner_token),
                (None, None) => false,
            };
            r.known = Some(known);
            if known { usize::MAX } else { SMALL }
        })
        .unwrap_or(usize::MAX)
}

/// Is `token` a live credential of a kind the `/cli` routes take: the owner
/// token, an agent's passport, a sign-in, an App pass or a remote grant?
/// What it may do there is each route's own question. Only reads: nothing
/// counts as used or is tidied up. Its shape comes first, then the lookup.
fn is_live(token: &str, owner_token: &str) -> bool {
    if http::ct_eq_token(token, owner_token) || crate::session_token::validate_hook(token).is_some() {
        return true;
    }
    let shaped = |prefix: &str| token.strip_prefix(prefix).is_some_and(|b| b.len() == 43 && b.bytes().all(|c| c.is_ascii_alphanumeric()));
    if k2_core::connect_users::looks_like_session_token(token) {
        return crate::rt::blocking(|| k2_core::connect_users::session_is_live(token));
    }
    if shaped(k2_core::skin::SKIN_KEY_PREFIX) && !super::pass_gate::fenced() {
        let link = crate::apps::gateway::current();
        return crate::rt::blocking(|| matches!(crate::apps::gateway::try_resolve_pass_on(link.as_deref(), token), Ok(Some(_))));
    }
    shaped(k2_core::remote_sessions::GRANT_TOKEN_PREFIX)
        && crate::rt::blocking(|| k2_core::remote_sessions::validate_grant_token(token).is_ok())
}

/// The request's body was read.
pub(crate) fn note_read() {
    let _ = REQUEST.try_with(|r| r.borrow_mut().awaited = None);
}

/// Part of the request was left unread: the connection closes after its
/// answer ([`close_due`]). `remaining`: the bytes still to come, when known.
pub(crate) fn note_unread(remaining: Option<usize>) {
    let _ = REQUEST.try_with(|r| r.borrow_mut().unread = Some(remaining));
}

/// `Some` when this connection must close after the request's answer, with
/// what is still to come when that is known: a reader refused the body, or
/// the answer goes out while a body that hadn't all come was never read (a
/// refusal before anyone looked at it). Either way the rest is dropped. Asked
/// by the answer's writer (for its `Connection: close`) and by the
/// connection's loop.
pub(crate) fn close_due() -> Option<Option<usize>> {
    REQUEST
        .try_with(|r| {
            let r = r.borrow();
            r.unread.or(r.awaited.map(Some))
        })
        .unwrap_or(None)
}

fn too_large_body() -> String {
    serde_json::json!({
        "ok": false,
        "error": { "code": "body_too_large", "hint": format!("request bodies here are at most {} KiB", SMALL / 1024) },
    })
    .to_string()
}

/// The dispatcher's first checks, before anything reads the body: a body
/// length that isn't one plain number (400), more than the route takes (413),
/// then a security key named twice (400). `true`: answered, and the
/// connection closes.
pub async fn refuse_first(stream: &mut TcpStream, head: &str, path_and_query: &str, bearer: Option<&str>) -> bool {
    // Nothing was consumed (the head is only peeked): all of it remains.
    let refused = |len: Option<usize>| BodyTooLarge { declared: len, read: 0, remaining: len.map(|l| l.saturating_add(head_len(head))) };
    match over_cap(head, path_and_query, bearer) {
        Err(_) => {
            let body = r#"{"ok":false,"error":{"code":"usage","hint":"send one Content-Length, as a plain number"}}"#;
            http::refuse_body_too_large(stream, &refused(None), "400 Bad Request", "application/json", body).await;
            return true;
        }
        Ok(Some(len)) => {
            http::refuse_body_too_large(stream, &refused(Some(len)), "413 Payload Too Large", "application/json", &too_large_body()).await;
            return true;
        }
        Ok(None) => {}
    }
    let query = path_and_query.split_once('?').map(|(_, q)| q).unwrap_or("");
    let Some(key) = http::repeated_security_key(query) else { return false };
    // Its own buffer: the dispatcher's still holds the peeked head.
    answer_early(stream, &mut vec![0u8; SMALL], "400 Bad Request", &http::repeated_key_body(key)).await;
    true
}

/// Answer before the gates, reading at most [`SMALL`] of the body. `false`:
/// the rest was not read, so the connection must close.
pub async fn answer_early(stream: &mut TcpStream, buf: &mut [u8], status: &str, body: &str) -> bool {
    match http::read_post_body_capped(stream, buf, SMALL).await {
        Ok(_) => {
            http::send_response(stream, status, "application/json", body).await;
            true
        }
        Err(refused) => {
            http::refuse_body_too_large(stream, &refused, status, "application/json", body).await;
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::routes::route_policy::{Floor, ROUTES};

    /// Every public POST route is on exactly one of the two lists, so a new
    /// one can't be added without deciding its cap.
    #[test]
    fn every_public_post_route_has_a_cap() {
        for r in ROUTES.iter().filter(|r| r.post == Some(Floor::Public)) {
            let n = usize::from(SMALL_ROUTES.contains(&r.path)) + usize::from(CAPPED_BY_HANDLER.contains(&r.path));
            assert_eq!(n, 1, "{}: put it on SMALL_ROUTES, or on CAPPED_BY_HANDLER if its handler caps the body", r.path);
        }
        for p in SMALL_ROUTES.iter().chain(CAPPED_BY_HANDLER) {
            assert!(ROUTES.iter().any(|r| r.path == *p && r.post.is_some()), "{p} is not a POST route");
        }
    }

    #[test]
    fn the_cap_is_judged_from_the_head() {
        let head = |p: &str, len: usize, extra: &str| format!("POST {p} HTTP/1.1\r\nHost: x\r\n{extra}Content-Length: {len}\r\n\r\n");
        let over = |p: &str, len: usize, extra: &str, bearer: Option<&str>| over_cap(&head(p, len, extra), p, bearer).expect("one plain length");
        for p in ["/cli/auth/login", "/cli/auth/logout", "/cli/auth/device/pair", "/cli/auth/device/pair-code"] {
            assert_eq!(over(p, SMALL, "", None), None, "{p}: at the cap");
            assert_eq!(over(p, SMALL + 1, "", None), Some(SMALL + 1), "{p}");
            assert_eq!(over(p, SMALL + 1, "", Some("tok")), Some(SMALL + 1), "{p}: with a credential too");
        }
        // Any other route: only without a credential.
        let p = "/cli/fs/write-file";
        assert_eq!(over(p, 1 << 30, "", None), Some(1 << 30));
        assert_eq!(over(p, 1 << 30, "", Some("tok")), None);
        assert_eq!(over("/cli/fs/write-file?token=tok", 1 << 30, "", None), None);
        let on_app = |cookie: &str| {
            let head = format!("POST {p} HTTP/1.1\r\nHost: skin.studio.k2.dev\r\nCookie: {cookie}=tok\r\nContent-Length: {}\r\n\r\n", 1 << 30);
            over_cap(&head, p, None).expect("one plain length")
        };
        assert_eq!(on_app("__Host-k2_skin_session"), None, "an App's cookie on its address");
        assert_eq!(on_app("__Host-k2_session"), Some(1 << 30), "our cookie is no credential");
        for ours in ["__Host-k2_session", "k2_session", "__Host-k2_skin_session"] {
            assert_eq!(over(p, 1 << 30, &format!("Cookie: {ours}=tok\r\n"), None), Some(1 << 30), "{ours} on this server's address");
        }
        assert_eq!(over("/cli/federation/inbound", 1 << 20, "", None), None, "its handler caps it");
        assert_eq!(over("/v1/sandboxes", 1 << 20, "", None), None, "not a /cli route");
    }

    /// The limit at the reader: more than the small cap takes a live
    /// credential.
    #[tokio::test]
    async fn a_large_body_needs_a_live_credential() {
        let _home = crate::test_support::TempHome::new();
        k2_core::connect_users::add_user("capslive", "password123").expect("add");
        let session = k2_core::connect_users::create_session("capslive");
        let at = |path: &'static str, token: Option<&str>, len: Option<usize>| {
            start(path, "owner-token-caps", "", 0);
            note_credential(token);
            limit(len)
        };
        scope(async {
            let p = "/cli/fs/write-file";
            for live in ["owner-token-caps", session.as_str()] {
                assert_eq!(at(p, Some(live), Some(1 << 30)), usize::MAX);
            }
            for dead in ["x", "a.b", "k2skn_none", "k2rs_none", "k2sk_none"] {
                assert_eq!(at(p, Some(dead), Some(1 << 30)), SMALL, "{dead}");
                assert_eq!(at(p, Some(dead), None), SMALL, "{dead}: no length declared");
                assert_eq!(at(p, Some(dead), Some(SMALL)), usize::MAX, "{dead}: small enough for anyone");
            }
            assert_eq!(at(p, None, Some(1 << 30)), SMALL);
            assert_eq!(at("/cli/auth/login", Some(&session), Some(1 << 30)), SMALL, "a capped route: for everyone");
            assert_eq!(at("/cli/federation/inbound", None, Some(1 << 20)), usize::MAX, "its handler caps it");
            assert_eq!(at("/v1/sandboxes", Some("x"), Some(1 << 20)), usize::MAX, "judged before its body is read");
        })
        .await;
        assert_eq!(limit(Some(1 << 30)), usize::MAX, "outside a connection");
    }

    /// The shape alone decides here: nothing is looked up.
    #[test]
    fn a_credential_is_checked_for_its_shape_first() {
        let _home = crate::test_support::TempHome::new();
        let db = k2_core::db::shared();
        let held = db.lock();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let other_shapes = ["x", "a.b", "k2skn_", "k2skn_short", "k2rs_short", "k2sk_none", "k2skn_has-a-dash-in-it-aaaaaaaaaaaaaaaaaaaaaaaaaa"];
            let _ = tx.send(other_shapes.iter().any(|t| is_live(t, "owner-token-caps")));
        });
        let live = rx.recv_timeout(std::time::Duration::from_secs(5)).expect("an answer from the shape");
        assert!(!live);
        drop(held);
    }

    /// When a connection must close after its answer: a body a reader
    /// refused, or one that hadn't all come and was never read.
    #[tokio::test]
    async fn an_unread_body_closes_the_connection() {
        let head = "POST /x HTTP/1.1\r\nContent-Length: 100\r\n\r\n";
        scope(async {
            start("/x", "o", head, head.len() + 100);
            assert_eq!(close_due(), None, "it all came with the head");
            start("/x", "o", head, head.len());
            assert_eq!(close_due(), Some(Some(head.len() + 100)), "answered before it was read");
            note_read();
            assert_eq!(close_due(), None, "read");
            note_unread(None);
            assert_eq!(close_due(), Some(None), "refused");
            reset();
            assert_eq!(close_due(), None, "the next request starts clean");
        })
        .await;
        assert_eq!(close_due(), None, "outside a connection");
    }

    /// One function settles what happens to a body that isn't taken: nobody
    /// else calls the raw reader.
    #[test]
    fn one_place_reads_a_body() {
        let src = include_str!("http.rs");
        let code = &src[..src.find("#[cfg(test)]\nmod tests").expect("test module")];
        assert_eq!(code.matches("read_post_body_capped_raw(").count() + code.matches("read_post_body_capped_raw<").count(), 2, "its definition and read_body");
    }

    /// What isn't written like a credential is none, wherever it comes from:
    /// it is never folded into the query, and no cookie stands in for it.
    #[test]
    fn only_a_credential_is_folded_into_the_query() {
        let head = |h: &str| format!("GET / HTTP/1.1\r\nHost: skin.studio.k2.dev\r\n{h}\r\n\r\n");
        let fold = |q: &str, h: &str| http::effective_auth_query(q, &head(h), true);
        let none = ("session=a".to_string(), false);
        for odd in ["tok&session=b", "tok=1", "tok%26b", "tok b", "tok#b", "tok+b"] {
            assert_eq!(fold("session=a", &format!("Authorization: Bearer {odd}")), none, "{odd}");
            assert_eq!(fold("session=a", &format!("Cookie: __Host-k2_skin_session={odd}; k2_skin_session=ok")), none, "a cookie: {odd}");
        }
        for odd in ["tok%26b", "t%6fk", "tok+b", "a=b"] {
            assert_eq!(fold(&format!("token={odd}&session=a"), "X-A: b"), none, "taken out of the query: {odd}");
            assert_eq!(fold(&format!("token={odd}&session=a"), "Authorization: Bearer ok").0, "token=ok&session=a");
        }
        for (q, h) in [("session=a", "Authorization: Bearer a&b\r\n"), ("token=a%26b&session=a", ""), ("token=ok&session=a", "Authorization: Bearer a&b\r\n")] {
            assert_eq!(fold(q, &format!("{h}Cookie: __Host-k2_skin_session=ok")), none, "no cookie stands in: {q} {h}");
        }
        assert_eq!(fold("", "Cookie: __Host-k2_skin_session=ok"), ("token=ok".to_string(), true), "a cookie alone: its CSRF rules apply");
        assert_eq!(fold("token=&session=a", "Cookie: __Host-k2_skin_session=ok"), ("token=ok&session=a".to_string(), true), "an empty one is none");
    }
}
