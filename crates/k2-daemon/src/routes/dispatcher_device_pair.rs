//! The dispatcher's phone pairing pieces (0.46.20): the `/cli/auth/device*`
//! caller and audit row, remote desktop's "same machine" rule, the owner
//! token's own check before a pairing code, the audited
//! `POST /cli/users/set-disabled`, `POST /cli/auth/device/keep`, and the
//! check before the owner token removes a phone on the review list. Also a
//! watch's code and its redeem (pair.child.v1, 0.47.7) and the
//! change-password ticket.
//!
//! A child of the dispatcher (`#[path]`), so it uses the dispatcher's own
//! helpers; the dispatcher keeps one-line calls.

use super::{client_ip_for, login_client_trust, login_throttle_key, peer_ip, relay_client_ip, trusted_proxies_from_env, Ingress, ThrottleKey};
use crate::cli_response::CliResponse;
use crate::routes::http;
use std::time::Duration;
use tokio::net::TcpStream;

/// phone-web-off: the caller of a `/cli/auth/device*` route, from the token
/// only: the owner token, or a live Connect login (with whether its role is
/// Owner). Everything else (no token, an agent passport, an App pass, an
/// API key) is `None`.
pub(super) fn device_caller(
    query: &str,
    owner_token: &str,
) -> Option<crate::connect_device_routes::Caller> {
    use crate::connect_device_routes::Caller;
    let tok = http::extract_token(query).filter(|t| !t.is_empty())?;
    if http::ct_eq_token(tok, owner_token) {
        return Some(Caller::OwnerToken);
    }
    // Review L3: anything not shaped like a session token never reaches the
    // session store (or its lock).
    if !k2_core::connect_users::looks_like_session_token(tok) {
        return None;
    }
    // pair.child.v1 (D9, belt): a watch's session is never a caller here
    // (no code, no list, no revoke); the route gate refuses it first.
    let username = match k2_core::connect_users::session_device(tok)? {
        k2_core::connect_users::SessionDevice::Watch { .. } => return None,
        k2_core::connect_users::SessionDevice::Password { username } => username,
        k2_core::connect_users::SessionDevice::Phone { username, .. } => username,
    };
    let role = k2_core::connect_users::role_for_user(&username)?;
    Some(Caller::Login {
        owner_role: k2_core::connect_users::can_change_roles(role),
        username,
    })
}

/// One `device-pair-code` / `device-pair` / `device-revoke` audit row.
pub(super) fn device_audit(
    event: &str,
    user: &str,
    outcome: &str,
    ingress: Ingress,
    ip: &str,
    web: bool,
    actor: Option<&str>,
) {
    let mut ev = k2_core::auth_audit::AuditEvent::new(
        event,
        user,
        outcome,
        ingress.as_str(),
        ip,
        if web { "web" } else { "api" },
    );
    if let Some(a) = actor {
        ev = ev.with_actor(a);
    }
    k2_core::auth_audit::record(&ev);
}

impl Ingress {
    /// 0.46.20, remote desktop's "same machine": a request whose socket is
    /// loopback is this computer whatever proxy headers it sends. No proxy
    /// of ours reaches the main listener from loopback (the Connect tunnel
    /// has its own listener, `Tunnel`), so an `X-Forwarded-For` there names
    /// nothing we can trust.
    pub fn for_desktop(self, peer: Option<std::net::IpAddr>) -> Self {
        if self == Ingress::Lan && peer.is_some_and(|ip| ip.is_loopback()) {
            Ingress::Loopback
        } else {
            self
        }
    }
}

/// `POST /cli/auth/device/pair-code` with the owner token (0.46.20): the
/// owner token pairs the owner's own login only after this computer's own
/// user check: Touch ID or the Mac's password right here, or a token from
/// it (an owner login's password on a Linux server). Any other caller:
/// `Ok` (its own checks ran before).
pub(super) async fn owner_pair_check(
    caller: &crate::connect_device_routes::Caller,
    target: &str,
    confirm_token: Option<String>,
) -> Result<(), CliResponse> {
    if *caller != crate::connect_device_routes::Caller::OwnerToken {
        return Ok(());
    }
    let (binding_user, token) = (target.to_string(), confirm_token);
    crate::rt::spawn_blocking(move || {
        crate::connect_users_routes::owner_login_gate("pair", &binding_user, token.as_deref())
    })
    .await
    .unwrap_or_else(|e| Err(CliResponse::internal_error(format!("worker join: {e}"))))
}

/// `POST /cli/users/set-disabled` past the manage gate (0.46.20): turning
/// an Owner or Admin login back on with the owner token runs this
/// computer's own user check (up to two minutes on a prompt): off the
/// accept loop, and audited.
pub(super) async fn set_disabled_audited(
    actor_role: k2_core::connect_users::Role,
    query: &str,
    owner_token: &str,
    ingress: Ingress,
    web_client_header: bool,
    body_bytes: Vec<u8>,
) -> CliResponse {
    let by_owner_token = http::token_is_owner(query, owner_token);
    let actor_for_audit = if by_owner_token {
        "owner-token".to_string()
    } else {
        http::extract_token(query)
            .and_then(k2_core::connect_users::validate_session)
            .map(|u| format!("user:{u}"))
            .unwrap_or_else(|| "-".to_string())
    };
    let target_for_audit = crate::connect_users_routes::login_body_username(&body_bytes);
    let turning_on = serde_json::from_slice::<serde_json::Value>(&body_bytes)
        .ok()
        .and_then(|v| v.get("disabled").and_then(serde_json::Value::as_bool))
        .map(|d| !d);
    let r = crate::rt::spawn_blocking(move || {
        crate::connect_users_routes::handle_set_disabled_as(actor_role, by_owner_token, &body_bytes)
    })
    .await
    .unwrap_or_else(|e| CliResponse::internal_error(format!("worker join: {e}")));
    let outcome = if r.status.starts_with("200") {
        match turning_on {
            Some(true) => "enabled".to_string(),
            _ => "disabled".to_string(),
        }
    } else {
        format!(
            "rejected:{}",
            r.status.split_whitespace().next().unwrap_or("?")
        )
    };
    k2_core::auth_audit::record(
        &k2_core::auth_audit::AuditEvent::new(
            "set-disabled",
            &target_for_audit,
            outcome,
            ingress.as_str(),
            "-",
            if web_client_header { "web" } else { "api" },
        )
        .with_actor(&actor_for_audit),
    );
    r
}

/// `POST /cli/auth/device/keep {id, confirmToken?}` (0.46.20): the owner
/// token keeps a phone paired from the owner token without the check,
/// after this computer's own user check (`keep:<id>`). Anyone else (a
/// login, an agent passport, an App pass) is refused. Audited, refusals
/// included. `false`: refused as not a POST, and the connection is done.
pub(super) async fn keep(
    stream: &mut TcpStream,
    buf: &mut [u8],
    is_post: bool,
    query: &str,
    owner_token: &str,
    ingress: Ingress,
    web_client_header: bool,
) -> bool {
    if !http::require_post(&mut *stream, buf, is_post).await {
        return false;
    }
    let body_bytes = http::read_post_body(&mut *stream, buf).await;
    let ip = client_ip_for(ingress, stream)
        .map(|i| i.to_string())
        .unwrap_or_else(|| "-".to_string());
    let caller = device_caller(query, owner_token);
    let actor = caller
        .as_ref()
        .map(|c| c.actor())
        .unwrap_or_else(|| "not-owner".to_string());
    let (r, kept_for, target) = if caller != Some(crate::connect_device_routes::Caller::OwnerToken)
    {
        (
            crate::connect_device_routes::keep_owner_only(),
            None,
            String::new(),
        )
    } else {
        crate::rt::spawn_blocking(move || {
            let Some((id, token)) = crate::connect_device_routes::id_and_token(&body_bytes) else {
                return (
                    crate::connect_device_routes::handle_keep(&body_bytes).0,
                    None,
                    String::new(),
                );
            };
            if let Err(r) =
                crate::connect_users_routes::owner_login_gate("keep", &id, token.as_deref())
            {
                return (r, None, id);
            }
            let (r, user) = crate::connect_device_routes::handle_keep(&body_bytes);
            (r, user, id)
        })
        .await
        .unwrap_or_else(|e| {
            (
                CliResponse::internal_error(format!("worker join: {e}")),
                None,
                String::new(),
            )
        })
    };
    let outcome = if kept_for.is_some() {
        "ok".to_string()
    } else {
        format!(
            "refused:{}",
            r.status.split_whitespace().next().unwrap_or("?")
        )
    };
    let who = kept_for.clone().unwrap_or(target);
    device_audit(
        "device-keep",
        &who,
        &outcome,
        ingress,
        &ip,
        web_client_header,
        Some(&actor),
    );
    http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
    true
}

/// `POST /cli/auth/device/revoke` (0.46.20; blocking): with the owner
/// token, a phone on the review list (kept automatically, or waiting for
/// Keep) is removed only after this computer's own user check. `Some`:
/// the refusal.
pub(super) fn review_remove_check(
    caller: &crate::connect_device_routes::Caller,
    body_bytes: &[u8],
) -> Option<CliResponse> {
    if *caller == crate::connect_device_routes::Caller::OwnerToken {
        if let Some((id, token)) = crate::connect_device_routes::id_and_token(body_bytes) {
            if k2_core::connect_users::device_session_in_review(&id) {
                if let Err(r) =
                    crate::connect_users_routes::owner_login_gate("remove", &id, token.as_deref())
                {
                    return Some(r);
                }
            }
        }
    }
    None
}

/// pair.child.v1 (0.47.7): `POST /cli/auth/device/child/pair-code`. Only a
/// paired phone's own live device session mints (D1): the owner token, a
/// password login's session and a watch's own are 403 `child_needs_phone`.
/// Then the browser refusal, Voice & Chat only, the body, the throttles
/// (5 per phone session and the login's `pair-code:` bucket, D16), the
/// mint, and one `device-child-pair-code` audit row.
#[allow(clippy::too_many_arguments)]
async fn device_child_pair_code(
    limiter: &crate::login_throttle::LoginLimiter,
    owner_token: &str,
    stream: &tokio::net::TcpStream,
    ingress: Ingress,
    query: &str,
    headers_blob: &str,
    cookie_only: bool,
    web: bool,
    body: Vec<u8>,
) -> crate::cli_response::CliResponse {
    use crate::connect_device_routes as dev;
    use k2_core::connect_users::SessionDevice;
    let ip = client_ip_for(ingress, stream).map(|i| i.to_string()).unwrap_or_else(|| "-".to_string());
    let Some(tok) = http::extract_token(query).filter(|t| !t.is_empty()).map(str::to_string) else {
        return dev::login_required();
    };
    let audit = |user: &str, actor: &str, outcome: &str| device_audit("device-child-pair-code", user, outcome, ingress, &ip, web, Some(actor));
    if http::ct_eq_token(&tok, owner_token) {
        audit("", "owner-token", "refused_not_phone");
        return dev::child_needs_phone();
    }
    if !k2_core::connect_users::looks_like_session_token(&tok) {
        return dev::login_required();
    }
    let t = tok.clone();
    let device = crate::rt::spawn_blocking(move || k2_core::connect_users::session_device(&t)).await.unwrap_or(None);
    let (username, parent_id) = match device {
        None => return dev::login_required(),
        Some(SessionDevice::Phone { username, session_id }) => (username, session_id),
        Some(SessionDevice::Password { username }) | Some(SessionDevice::Watch { username, .. }) => {
            audit(&username, &format!("user:{username}"), "refused_not_phone");
            return dev::child_needs_phone();
        }
    };
    let actor = format!("user:{username}");
    if cookie_only || http::request_is_browser_shaped(headers_blob) {
        audit(&username, &actor, "refused_browser");
        return dev::browser_refused();
    }
    if k2_core::connect_users::is_voice_chat_only(&username) {
        audit(&username, &actor, "refused");
        return dev::voice_chat_no_watch();
    }
    if k2_core::connect_users::must_change_password(&username) {
        audit(&username, &actor, "refused");
        return dev::password_change_required_for(&username);
    }
    let req = match dev::parse_child_pair_code_body(&body) {
        Ok(r) => r,
        Err(r) => {
            audit(&username, &actor, "refused");
            return r;
        }
    };
    let child = req.child_id.clone();
    if crate::rt::spawn_blocking(move || k2_core::connect_users::is_phone_device_id(&child)).await.unwrap_or(true) {
        audit(&username, &actor, "refused");
        return dev::child_id_is_a_phones();
    }
    // The login's own limit first, without counting: at it, this phone's few
    // tries aren't spent too.
    if limiter.is_limited(&format!("pair-code:{username}"), dev::MINT_LIMIT, limiter.now())
        || limiter.check_and_record_with_limit(&format!("child-pair-code:{parent_id}"), dev::CHILD_MINT_LIMIT, limiter.now())
            == crate::login_throttle::Verdict::Limited
        || limiter.check_and_record_with_limit(&format!("pair-code:{username}"), dev::MINT_LIMIT, limiter.now())
            == crate::login_throttle::Verdict::Limited
    {
        audit(&username, &actor, "rate_limited");
        return dev::rate_limited();
    }
    let (u, pid, method) = (username.clone(), parent_id.clone(), req.method.clone());
    let r = crate::rt::spawn_blocking(move || dev::child_mint_response(&u, &pid, &req))
        .await
        .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
    let minted = r.status.starts_with("200");
    // The row keeps what the phone says it checked (its claim, D3).
    k2_core::auth_audit::record(
        &k2_core::auth_audit::AuditEvent::new(
            "device-child-pair-code",
            &username,
            if minted { "ok" } else { "refused" },
            ingress.as_str(),
            &ip,
            if web { "web" } else { "api" },
        )
        .with_actor(&actor)
        .with_detail(&method),
    );
    if minted {
        dev::schedule_child_expiry_sweep();
    }
    r
}

/// pair.child.v1: `POST /cli/auth/device/child/pair` (Public): the
/// browser-page refusal, the `/pair` buckets keyed `child-pair:` and the
/// global ceiling (D16), the redeem, one `device-child-pair` audit row
/// (actor: the minting phone's session id) and the paired notice.
async fn device_child_pair(
    limiter: &crate::login_throttle::LoginLimiter,
    stream: &tokio::net::TcpStream,
    ingress: Ingress,
    headers_blob: &str,
    web: bool,
    body: Vec<u8>,
) -> crate::cli_response::CliResponse {
    use crate::connect_device_routes as dev;
    if http::pair_request_is_browser_shaped(headers_blob) {
        return dev::pair_browser_refused();
    }
    let trusted = trusted_proxies_from_env();
    let peer = peer_ip(stream);
    let relay = relay_client_ip(ingress, stream);
    let key = login_throttle_key(ingress, None, peer, headers_blob, &trusted, relay);
    let anonymous = login_client_trust(ingress, None, peer, headers_blob, &trusted, relay).under_global_ceiling();
    let bucket = match &key {
        ThrottleKey::Client(ip) => Some((format!("child-pair:{ip}"), dev::PAIR_LIMIT)),
        ThrottleKey::TunnelShared => Some(("child-pair:tunnel:-".to_string(), crate::login_throttle::TUNNEL_SHARED_LIMIT)),
        ThrottleKey::Uncapped => None,
    };
    if let Some((b, limit)) = bucket {
        if limiter.check_and_record_with_limit(&b, limit, limiter.now()) == crate::login_throttle::Verdict::Limited {
            return dev::rate_limited();
        }
    }
    if anonymous && limiter.global_ceiling_reached(crate::login_throttle::Door::DevicePair, limiter.now()) {
        return dev::rate_limited();
    }
    let reply = crate::rt::spawn_blocking(move || {
        let host = crate::boot_status::public_host();
        dev::handle_child_pair(&body, host.as_deref())
    })
    .await
    .unwrap_or_else(|e| dev::PairReply {
        response: crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")),
        user: String::new(),
        outcome: "error",
        paired: None,
        redeem_ms: None,
        refused_phone: None,
    });
    if reply.response.status.starts_with("401") && anonymous {
        limiter.record_global_failure(crate::login_throttle::Door::DevicePair, limiter.now());
    }
    let ip = client_ip_for(ingress, stream).map(|i| i.to_string()).unwrap_or_else(|| "-".to_string());
    let phone = reply.paired.as_ref().map(|(_, parent, _)| parent).or(reply.refused_phone.as_ref()).map(|p| format!("phone:{p}"));
    device_audit("device-child-pair", &reply.user, reply.outcome, ingress, &ip, web, phone.as_deref());
    if let Some((name, parent, _)) = reply.paired.clone() {
        let user = reply.user.clone();
        let _ = crate::rt::spawn_blocking(move || dev::notify_watch_paired(&user, &name, &parent)).await;
    }
    reply.response
}

/// pair.child.v1: the two watch routes ([`device_child_pair_code`],
/// [`device_child_pair`]). `false`: refused as not a POST, and the
/// connection is done.
#[allow(clippy::too_many_arguments)]
pub(super) async fn child(
    stream: &mut TcpStream,
    buf: &mut [u8],
    is_post: bool,
    path: &str,
    state: &crate::DaemonState,
    query: &str,
    headers_blob: &str,
    cookie_only: bool,
    web: bool,
    ingress: Ingress,
) -> bool {
    if !http::require_post(&mut *stream, buf, is_post).await {
        return false;
    }
    let body = http::read_post_body(&mut *stream, buf).await;
    let r = if path == crate::connect_device_routes::CHILD_PAIR_CODE {
        device_child_pair_code(&state.login_limiter, state.token.as_str(), stream, ingress, query, headers_blob, cookie_only, web, body).await
    } else {
        device_child_pair(&state.login_limiter, stream, ingress, headers_blob, web, body).await
    };
    http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
    true
}

/// `POST /cli/auth/device/password-ticket` (Public, K2 Companion
/// 2026-11-17): the browser-page refusal, the login limiter's per-client
/// and global buckets (as a login's password re-check for a pairing code),
/// the ticket attempt through the login's lockout, one audit row
/// (`device-password-ticket`), and the login's fixed delay on a 401.
pub(super) async fn device_password_ticket(
    limiter: &crate::login_throttle::LoginLimiter,
    stream: &tokio::net::TcpStream,
    ingress: Ingress,
    headers_blob: &str,
    web: bool,
    body: Vec<u8>,
) -> crate::cli_response::CliResponse {
    use crate::connect_device_routes as dev;
    if http::pair_request_is_browser_shaped(headers_blob) {
        return dev::ticket_browser_refused();
    }
    let trusted = trusted_proxies_from_env();
    let peer = peer_ip(stream);
    let relay = relay_client_ip(ingress, stream);
    let key = login_throttle_key(ingress, None, peer, headers_blob, &trusted, relay);
    let anonymous = login_client_trust(ingress, None, peer, headers_blob, &trusted, relay).under_global_ceiling();
    if let Some((bucket, limit, _)) = key.connect_bucket() {
        if limiter.check_and_record_with_limit(&bucket, limit, limiter.now()) == crate::login_throttle::Verdict::Limited {
            return dev::rate_limited();
        }
    }
    if anonymous && limiter.global_ceiling_reached(crate::login_throttle::Door::Connect, limiter.now()) {
        return dev::rate_limited();
    }
    let lock_ip: Option<String> = key.connect_bucket().map(|(_, _, ip)| ip.to_string());
    let reply = crate::rt::spawn_blocking(move || dev::handle_password_ticket(&body, lock_ip.as_deref()))
        .await
        .unwrap_or_else(|e| dev::TicketReply {
            response: crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")),
            user: String::new(),
            outcome: "error",
        });
    let ip = client_ip_for(ingress, stream).map(|i| i.to_string()).unwrap_or_else(|| "-".to_string());
    device_audit("device-password-ticket", &reply.user, reply.outcome, ingress, &ip, web, None);
    if reply.response.status.starts_with("401") {
        if anonymous {
            limiter.record_global_failure(crate::login_throttle::Door::Connect, limiter.now());
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    reply.response
}

#[cfg(test)]
mod tests {
    use super::*;

    /// pair.child.v1 (D9, belt): behind the route gate, a watch is no
    /// caller of the pairing routes; its phone is.
    #[test]
    fn a_watch_is_never_a_device_route_caller() {
        use crate::connect_device_routes::Caller;
        use k2_core::connect_users as cu;
        crate::test_support::with_temp_home(|| {
            cu::add_user("beltpc", "password123").expect("add_user");
            let epoch = cu::live_user_epoch("beltpc").expect("epoch");
            let phone = cu::create_device_session("beltpc", epoch, "ios-b", "Phone", "user:beltpc", true).expect("phone");
            let sid = cu::validate_device_session(&phone).expect("live").1;
            let watch = cu::create_child_session("beltpc", epoch, &sid, "watch-b", "Watch", true).expect("watch");
            let caller = |tok: &str| device_caller(&format!("token={tok}"), "owner-token-belt");
            assert_eq!(caller(&watch.token), None);
            assert_eq!(caller(&phone), Some(Caller::Login { username: "beltpc".into(), owner_role: false }));
            let pw = cu::create_session("beltpc");
            assert_eq!(caller(&pw), Some(Caller::Login { username: "beltpc".into(), owner_role: false }));
        });
    }

    /// Pairing is public: a caller who still sends a session whose login must
    /// change its password is judged by the code, not by that session.
    #[test]
    fn pairing_is_open_while_holding_a_session_that_must_change_its_password() {
        use crate::connect_device_routes as dev;
        use k2_core::connect_users as cu;
        crate::test_support::with_temp_home(|| {
            cu::add_user("mustpc", "password123").expect("add_user");
            cu::set_must_change_password("mustpc", true).expect("flag");
            let query = format!("token={}", cu::create_session("mustpc"));
            let refused = |path: &str| http::session_password_gate(path, &query, "owner-token-must", true).is_some();
            assert!(refused("/cli/thread/post"), "the gate is on for this session");
            for path in [dev::PAIR, dev::PAIR_CHECK, dev::CHILD_PAIR] {
                assert!(!refused(path), "{path}");
            }
            assert!(refused(dev::CHILD_PAIR_CODE), "making a code still waits for the new password");
        });
    }

    /// 0.46.20 (M1): for remote desktop, a loopback socket is this computer
    /// whatever proxy headers it sends (they reclassify it Lan for logins);
    /// a LAN peer stays Lan and the tunnel stays the tunnel.
    #[test]
    fn a_loopback_socket_is_this_computer_for_remote_desktop() {
        let loopback = Some(std::net::IpAddr::from([127, 0, 0, 1]));
        let lan = Some(std::net::IpAddr::from([192, 168, 1, 20]));
        let proxied = Ingress::Loopback.reclassify_proxied(
            "GET /cli/desktop/ticket HTTP/1.1\r\nX-Forwarded-For: 203.0.113.9\r\n\r\n",
        );
        assert_eq!(proxied, Ingress::Lan, "logins still count it as Lan");
        assert_eq!(proxied.for_desktop(loopback), Ingress::Loopback);
        assert_eq!(Ingress::Lan.for_desktop(lan), Ingress::Lan);
        assert_eq!(Ingress::Loopback.for_desktop(loopback), Ingress::Loopback);
    }

    /// 0.46.20 (M1): a request through the tunnel is never this computer for
    /// remote desktop, even though the tunnel's own listener sees its local
    /// relay client as a loopback socket peer.
    #[test]
    fn a_tunnel_request_is_never_this_computer_for_remote_desktop() {
        use super::super::TlsOrigin;
        let peers = [
            Some(std::net::IpAddr::from([127, 0, 0, 1])),
            Some(std::net::IpAddr::from(std::net::Ipv6Addr::LOCALHOST)),
            Some(std::net::IpAddr::from([192, 168, 1, 20])),
            None,
        ];
        for tls in [TlsOrigin::Daemon, TlsOrigin::Upstream] {
            let tunnel = Ingress::Tunnel { tls };
            for peer in peers {
                assert_eq!(
                    tunnel.for_desktop(peer),
                    tunnel,
                    "the tunnel stays the tunnel ({tls:?}, peer {peer:?})"
                );
            }
        }
    }
}
