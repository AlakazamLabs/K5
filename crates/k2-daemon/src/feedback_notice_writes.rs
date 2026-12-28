//! Ticket write checks and audit entries for server notices ([`is_owner_notice`]).

use k2_core::auth_audit::AuditEvent;
use k2_core::feedback;

use super::{is_owner_notice, prefix_error_response, CreateDoor};
use crate::cli_response::CliResponse;
use crate::routes::dispatcher::Ingress;

/// Who sees the server's own notices, by the credential of a request or an
/// open socket: the owner token, an Owner or an Admin. The one question of
/// every door that shows a notice, takes a write to it or sends word of it.
pub(crate) fn sees_notices(query: &str, owner_token: &str) -> bool {
    crate::routes::http::token_is_owner_or_admin(query, owner_token)
}

/// Who writes: may they see the notices, and what the audit line says of them.
pub(crate) struct Asker {
    sees_notices: bool,
    who: String,
    ingress: &'static str,
    ip: String,
    client: &'static str,
}

impl Asker {
    pub(crate) fn of(query: &str, owner_token: &str, ingress: Ingress, ip: Option<std::net::IpAddr>, web: bool) -> Asker {
        use crate::routes::http;
        Asker {
            sees_notices: sees_notices(query, owner_token),
            who: http::extract_token(query).and_then(k2_core::connect_users::validate_session).unwrap_or_else(|| "owner-token".to_string()),
            ingress: ingress.as_str(),
            ip: ip.map(|i| i.to_string()).unwrap_or_else(|| "-".to_string()),
            client: if web { "web" } else { "api" },
        }
    }
}

/// A ticket write (`/cli/feedback/*`). The server's own notices are the
/// Owner's and Admins', to write to as to read ([`look`]); an App guest's
/// write has the App's own checks.
pub(crate) fn post(path: &str, body: Vec<u8>, session_author: &str, skin: Option<k2_core::skin::SkinPass>, door: CreateDoor, actor: Option<&crate::notify_routes::Actor>, asker: &Asker) -> CliResponse {
    use crate::first_run_routes::feedback_post;
    if skin.is_some() {
        return feedback_post(path, &body, session_author, skin, door, actor);
    }
    let write = match look(path, body, asker.sees_notices) {
        Ok(write) => write,
        Err(refused) => return refused,
    };
    let done = feedback_post(path, &write.body, session_author, None, door, actor);
    if let Some(line) = audit_of(path, write.notice, &done, asker) {
        k2_core::auth_audit::record(&line);
    }
    done
}

/// A write to a ticket, looked at before it is done.
struct Write {
    body: Vec<u8>,
    /// What the audit line says of the notice it is about: who filed it and
    /// the start of its id, never its words.
    notice: Option<String>,
}

/// The write `body` to `path`, or the refusal. For a caller who may not see
/// the notices the body names the ticket by its whole id from here on.
fn look(path: &str, body: Vec<u8>, sees_notices: bool) -> Result<Write, CliResponse> {
    let plain = |body| Ok(Write { body, notice: None });
    if path == "/cli/feedback/create" {
        return plain(body);
    }
    // A body with no id is the route's own refusal.
    let Ok(mut v) = serde_json::from_slice::<serde_json::Value>(&body) else { return plain(body) };
    let Some(given) = v["id"].as_str().filter(|i| !i.trim().is_empty()).map(str::to_string) else { return plain(body) };
    if sees_notices {
        let item = feedback::resolve_id_prefix(&given).ok().and_then(|full| feedback::get_item(&full));
        let notice = item.filter(|i| is_owner_notice(&i.project_id)).map(|i| format!("{} {}", i.agent_name, i.id.get(..8).unwrap_or(&i.id)));
        return Ok(Write { body, notice });
    }
    let full = feedback::resolve_id_prefix_among(&given, &|project| !is_owner_notice(project)).map_err(|e| prefix_error_response(&given, e))?;
    v["id"] = full.into();
    plain(v.to_string().into_bytes())
}

/// The audit line of a done write that closed a notice or passed it on.
fn audit_of(path: &str, notice: Option<String>, done: &CliResponse, asker: &Asker) -> Option<AuditEvent> {
    let notice = notice.filter(|_| done.status.starts_with("200"))?;
    let outcome = match path {
        "/cli/feedback/assign" => "assigned".to_string(),
        "/cli/feedback/answer" | "/cli/feedback/resolve" => serde_json::from_str::<serde_json::Value>(&done.body).ok().and_then(|v| v["status"].as_str().map(str::to_string)).unwrap_or_else(|| "answered".into()),
        _ => return None,
    };
    Some(AuditEvent::new("notice", &asker.who, outcome, asker.ingress, &asker.ip, asker.client).with_detail(&notice))
}
