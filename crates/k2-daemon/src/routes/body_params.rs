//! What a request's body may set in the params.

use super::http::{parse_form_body, parse_params};

/// May a request's body set the param `key`? Never the credential (the
/// request was let in by its query, header or cookie before the body was
/// read) and never a key only the server writes about who asks
/// (`caller_workspace::strip_request_stamps`). Every merge of a body into
/// the params asks this.
pub(crate) fn body_may_set(key: &str) -> bool {
    use crate::caller_workspace::{CELL_SESSION_KEY, CLIENT_PROJECT_KEY, PRINCIPAL_BOUND_KEY};
    !matches!(key, "token" | PRINCIPAL_BOUND_KEY | CELL_SESSION_KEY | CLIENT_PROJECT_KEY | crate::workspace_sessions_routes::CALLER_KIND_KEY)
}

/// The params of a request that was let in: its query, then its form body
/// over it ([`body_may_set`]), without the keys only the server writes,
/// wherever they came from. The arm stamps a passport after this.
pub(crate) fn params_with_form_body(path: &str, query: &str, body: &[u8]) -> std::collections::HashMap<String, String> {
    let mut params = parse_params(path, query);
    for (k, v) in parse_form_body(body) {
        if body_may_set(&k) {
            params.insert(k, v);
        } else if k == "token" {
            crate::agent_isolation::audit_body_passport(&v, "a TCP form body");
        }
    }
    crate::caller_workspace::strip_request_stamps(&mut params);
    params
}
