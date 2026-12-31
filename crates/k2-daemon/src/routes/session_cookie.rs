//! What this server's own session cookie is for: signing out, nothing else.
//!
//! The web client names its session in every request (`Authorization` or
//! `?token=`); the cookie signs nobody in, on any route or socket
//! ([`super::http::effective_auth_query`] never reads it). Only
//! `POST /cli/auth/logout` takes a session from it, for a page that names
//! none, and only behind both cookie gates. The cookie also goes on marking a
//! request as a browser's ([`super::http::is_web_client_request`]).

use super::forwarded::Facts;
use super::http;
use crate::cli_response::CliResponse;

/// Whether a request says itself who it is, well or badly: a `token` in the
/// query as it was sent, or an `Authorization: Bearer`, an empty or malformed
/// one too. The cookie then stands in for nothing.
pub(crate) fn names_a_session(raw_query: &str, head: &str) -> bool {
    let bearer = |line: &str| {
        line.split_once(':').is_some_and(|(name, value)| {
            name.trim().eq_ignore_ascii_case("authorization")
                && value.split_whitespace().next().is_some_and(|scheme| scheme.eq_ignore_ascii_case("bearer"))
        })
    };
    raw_query.split('&').any(|p| p == "token" || p.starts_with("token=")) || http::request_head(head).lines().any(bearer)
}

/// What a sign-out ends, and the `Set-Cookie:` lines of its answer. The
/// session it names by `?token=` or Bearer (`query`, folded); one that `names`
/// none ends its cookie's. `Err`: refused, and nothing is cleared.
pub(crate) fn sign_out(names: bool, query: &str, method: &str, path: &str, head: &str, facts: &Facts, secure: bool) -> Result<(String, String), CliResponse> {
    let by_cookie = if names { None } else { to_sign_out(method, path, head, facts, secure)? };
    let ended = by_cookie.unwrap_or_else(|| http::extract_token(query).unwrap_or_default().to_string());
    let clear = clear_lines(head, secure, &ended);
    Ok((ended, clear))
}

/// The session a logout that names none ends: the cookie's. `None` without a
/// cookie and on an App's address. `Err`: refused by a cookie gate, before
/// the cookie is looked up anywhere; such an answer clears no cookie.
pub(crate) fn to_sign_out(method: &str, path: &str, head: &str, facts: &Facts, secure: bool) -> Result<Option<String>, CliResponse> {
    let Some(cookie) = own_cookie(head, secure) else { return Ok(None) };
    if let Some(refused) = http::cookie_csrf_gate(method, path, true, head) {
        return Err(refused);
    }
    if let Some(refused) = http::cookie_origin_gate(true, method, head, facts, http::own_label().as_deref()) {
        return Err(refused);
    }
    Ok(Some(cookie.to_string()))
}

/// The `Set-Cookie:` lines of a logout that ended `ended`: they clear the
/// cookie, unless it names another session. A browser has one cookie for all
/// its tabs, and it may be another tab's sign-in. An App's address has
/// nothing of ours to clear.
pub(crate) fn clear_lines(head: &str, secure: bool, ended: &str) -> String {
    let another = own_cookie(head, secure).is_some_and(|cookie| cookie != ended);
    if another || http::host_is_skin_cookie_class(head) {
        return String::new();
    }
    http::session_cookie_clear_lines(secure)
}

fn own_cookie(head: &str, secure: bool) -> Option<&str> {
    let head = http::request_head(head);
    if http::host_is_skin_cookie_class(head) {
        return None;
    }
    http::extract_session_cookie(head, secure).filter(|c| !c.is_empty())
}

#[cfg(test)]
#[path = "session_cookie_tests.rs"]
mod tests;
