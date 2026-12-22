//! The `Retry-After` line of an answer ([`super::http`]'s headers): a `429`
//! that says in its body when to ask again says it as a header too.

/// A `429` whose body says when to ask again (`retryAfterSecs`, at the top or
/// in `error`) says it as `Retry-After` too, unless `extra` already does.
pub(super) fn line(status: &str, body: &str, extra: &str) -> String {
    if !status.starts_with("429") || extra.to_ascii_lowercase().contains("retry-after:") {
        return String::new();
    }
    let Ok(v) = serde_json::from_str::<serde_json::Value>(body) else { return String::new() };
    match v.get("retryAfterSecs").or_else(|| v.get("error").and_then(|e| e.get("retryAfterSecs"))).and_then(serde_json::Value::as_u64) {
        Some(s) => format!("Retry-After: {s}\r\n"),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::routes::http::wire_response;

    #[test]
    fn a_429_that_says_when_says_it_as_retry_after() {
        let nested = r#"{"ok":false,"error":{"code":"boards_busy","retryAfterSecs":5}}"#;
        assert_eq!(line("429 Too Many Requests", nested, ""), "Retry-After: 5\r\n");
        assert_eq!(line("429 Too Many Requests", r#"{"error":"rate_limited","retryAfterSecs":42}"#, ""), "Retry-After: 42\r\n");
        assert_eq!(line("429 Too Many Requests", nested, "Retry-After: 9\r\n"), "", "never twice");
        assert_eq!(line("400 Bad Request", nested, ""), "");
        let (_, bytes) = wire_response("429 Too Many Requests", "application/json", nested, "");
        assert!(String::from_utf8_lossy(&bytes).contains("\r\nRetry-After: 5\r\n"));
    }
}
