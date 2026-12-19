//! Pure HTTP token, header, and framing helpers shared by `k2-daemon` and
//! extracted subsystem crates.

use subtle::ConstantTimeEq;

/// Constant-time equality for the owner token compare. A plain `==` on
/// `&str` short-circuits on the first byte that differs, leaking a
/// timing side-channel. Unequal lengths short-circuit (the token is a
/// fixed-width hex string); equal lengths compare every byte in constant
/// time.
pub fn ct_eq_token(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    a.len() == b.len() && a.ct_eq(b).into()
}

/// Presented bearer for dual-auth failure classification (Authorization
/// header or query token). Empty when neither is present.
pub fn presented_bearer<'a>(query: &'a str, bearer: Option<&'a str>) -> &'a str {
    bearer
        .filter(|s| !s.is_empty())
        .or_else(|| extract_token(query))
        .unwrap_or("")
}

/// Whether `s` is written the way every credential of ours is: letters,
/// digits, `.`, `_`, `~` and `-`, nothing else. Each reader below takes only
/// such a value: a credential reads the same in a header, a cookie and a
/// query. Anything else is no credential.
pub fn is_credential(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'~' | b'-'))
}

/// Extract the raw `token=<value>` from a URL-encoded query string. A query
/// that names `token` more than once returns `None` so every reader agrees
/// with the dispatcher's duplicate-key refusal, and so does a value that
/// isn't [`is_credential`] (an empty one stays `Some("")`).
pub fn extract_token(query: &str) -> Option<&str> {
    let mut found = None;
    let mut named = false;
    for pair in query.split('&') {
        if pair == "token" || pair.starts_with("token=") {
            if named {
                return None;
            }
            named = true;
            found = pair.strip_prefix("token=");
        }
    }
    found.filter(|t| t.is_empty() || is_credential(t))
}

/// The header lines of a request head: up to the blank line that ends it.
fn header_lines(headers_blob: &str) -> impl Iterator<Item = &str> {
    headers_blob.lines().take_while(|l| !l.is_empty())
}

/// What the first `Authorization: Bearer` line with a value carries, as it
/// was sent. Field name and scheme match case-insensitively (RFC 9110 §5.6).
fn bearer_as_sent(headers_blob: &str) -> Option<&str> {
    header_lines(headers_blob).find_map(|line| {
        let (name, value) = line.split_once(':')?;
        let (scheme, cred) = value.trim().split_once(char::is_whitespace)?;
        let cred = cred.trim();
        (name.eq_ignore_ascii_case("authorization") && scheme.eq_ignore_ascii_case("bearer") && !cred.is_empty()).then_some(cred)
    })
}

/// Extract the `Authorization: Bearer <token>` credential from a raw
/// request-headers blob. It is case-sensitive and must be
/// [`is_credential`]: the first Bearer line decides.
pub fn extract_bearer(headers_blob: &str) -> Option<&str> {
    bearer_as_sent(headers_blob).filter(|c| is_credential(c))
}

/// Whether the request has a Bearer that is no credential: it then has none,
/// and no other source stands in for it.
pub fn bearer_is_malformed(headers_blob: &str) -> bool {
    bearer_as_sent(headers_blob).is_some_and(|c| !is_credential(c))
}

/// A `Content-Length` that isn't one plain number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BadContentLength;

/// The body length a request head declares: the one reader for every check
/// and every read. The field name exactly (no space around it), digits
/// only, and the same number when it is sent twice; anything else is
/// [`BadContentLength`], never a guess.
pub fn content_length(head: &str) -> Result<Option<usize>, BadContentLength> {
    let mut found = None;
    for line in header_lines(head) {
        let Some((name, value)) = line.split_once(':') else { continue };
        if !name.trim().eq_ignore_ascii_case("content-length") {
            continue;
        }
        let value = value.trim_matches([' ', '\t']);
        if name.trim() != name || value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
            return Err(BadContentLength);
        }
        let n: usize = value.parse().map_err(|_| BadContentLength)?;
        if found.is_some_and(|f| f != n) {
            return Err(BadContentLength);
        }
        found = Some(n);
    }
    Ok(found)
}

/// Returns `true` when any `Transfer-Encoding` header carries a `chunked`
/// token (case-insensitive, comma-separated per RFC 9110 §5.6).
pub fn request_is_chunked(headers_blob: &str) -> bool {
    for line in header_lines(headers_blob) {
        let Some(colon) = line.find(':') else {
            continue;
        };
        let name = &line[..colon];
        if !name.eq_ignore_ascii_case("transfer-encoding") {
            continue;
        }
        let value = line[colon + 1..].trim();
        for tok in value.split(',') {
            if tok.trim().eq_ignore_ascii_case("chunked") {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ct_eq_token_checks_bytes_and_length() {
        assert!(ct_eq_token("abc123", "abc123"));
        assert!(!ct_eq_token("abc123", "abc124"));
        assert!(!ct_eq_token("abc", "abc123"));
        assert!(!ct_eq_token("ABC123", "abc123"));
        assert!(ct_eq_token("", ""));
    }

    #[test]
    fn extract_token_rejects_duplicates() {
        assert_eq!(extract_token("a=1&token=xyz&b=2"), Some("xyz"));
        assert_eq!(extract_token("token=a&token=b"), None);
        assert_eq!(extract_token("token&token=b"), None);
        assert_eq!(extract_token("a=1"), None);
    }

    #[test]
    fn extract_bearer_is_case_insensitive_on_header_and_scheme() {
        let h = "Host: localhost\r\nauthorization: bEaReR AbC123\r\n";
        assert_eq!(extract_bearer(h), Some("AbC123"));
        assert_eq!(extract_bearer("Authorization: Basic abc\r\n"), None);
        assert_eq!(extract_bearer("Authorization: Bearer   \r\n"), None);
    }

    /// One spelling for a credential everywhere: what isn't letters, digits,
    /// `.`, `_`, `~` or `-` is no credential, in a header or a query.
    #[test]
    fn only_credential_characters_are_a_credential() {
        let ours = ["0a1b2c", "sid-1.secret_2", "k2skn_Ab-9", "a.b.c~"];
        for t in ours {
            assert!(is_credential(t), "{t}");
            assert_eq!(extract_token(&format!("a=1&token={t}")), Some(t));
            assert_eq!(extract_bearer(&format!("Authorization: Bearer {t}\r\n")), Some(t));
        }
        for sep in ["&", "=", "?", "#", "%", "+", "/", ";", ",", ":", "\"", " x", "\tx", "\u{e9}", "\0"] {
            let t = format!("0a1b2c{sep}x=1");
            assert!(!is_credential(&t), "{t:?}");
            assert_eq!(extract_bearer(&format!("Authorization: Bearer {t}\r\n")), None, "{t:?}");
            if sep != "&" {
                assert_eq!(extract_token(&format!("a=1&token={t}&b=2")), None, "{t:?}");
            }
        }
        assert_eq!(extract_token("token="), Some(""), "an empty one is still an empty one");
        assert_eq!(extract_bearer("Authorization: Bearer a&b\r\nAuthorization: Bearer ok\r\n"), None, "the first decides");
    }

    #[test]
    fn headers_end_at_the_blank_line() {
        let req = |line: &str| format!("POST /x HTTP/1.1\r\nHost: x\r\n\r\n{line}\r\n");
        assert_eq!(extract_bearer(&req("Authorization: Bearer a1")), None);
        assert!(!bearer_is_malformed(&req("Authorization: Bearer a&1")));
        assert!(!request_is_chunked(&req("Transfer-Encoding: chunked")));
        assert_eq!(content_length(&req("Content-Length: 5")), Ok(None));
    }

    #[test]
    fn a_body_length_is_one_plain_number() {
        let of = |lines: &str| content_length(&format!("POST /x HTTP/1.1\r\nHost: x\r\n{lines}\r\n"));
        assert_eq!(of(""), Ok(None));
        for (lines, n) in [("Content-Length: 0\r\n", 0), ("content-length:12\r\n", 12), ("CONTENT-LENGTH: \t7 \r\n", 7), ("Content-Length: 5\r\ncontent-length: 5\r\n", 5)] {
            assert_eq!(of(lines), Ok(Some(n)), "{lines:?}");
        }
        for lines in [
            "Content-Length : 0\r\n",
            " Content-Length: 0\r\n",
            "\tContent-Length: 0\r\n",
            "Content-Length: +5\r\n",
            "Content-Length: -5\r\n",
            "Content-Length: 5, 5\r\n",
            "Content-Length: 0x5\r\n",
            "Content-Length:\r\n",
            "Content-Length: 5 5\r\n",
            "Content-Length: 99999999999999999999999999\r\n",
            "Content-Length: 0\r\nContent-Length: 9\r\n",
            "Content-Length : 0\r\nContent-Length: 9\r\n",
        ] {
            assert_eq!(of(lines), Err(BadContentLength), "{lines:?}");
        }
    }

    #[test]
    fn presented_bearer_prefers_header_over_query() {
        assert_eq!(presented_bearer("token=q", Some("h")), "h");
        assert_eq!(presented_bearer("token=q", None), "q");
        assert_eq!(presented_bearer("", None), "");
    }

    #[test]
    fn request_is_chunked_detects_token_in_list() {
        assert!(!request_is_chunked("Content-Length: 5\r\n"));
        assert!(request_is_chunked("Transfer-Encoding: chunked\r\n"));
        assert!(request_is_chunked("transfer-encoding: gzip, CHUNKED\r\n"));
        assert!(!request_is_chunked("Transfer-Encoding: gzip\r\n"));
    }
}
