//! `POST /v1/w/<ws>/message` — message a workspace's CANONICAL agent session via
//! the API (the "workspace IS an agent" payoff: drive the real agent people use,
//! not a sandbox cell). Reuses the exact `k2 talk` engine
//! ([`workspace_msg::deliver_live`], wake=true): inject if the canonical session
//! is live, wake+resume+inject if dormant.
//!
//! Three gates, in order:
//! 1. **Auth** — V1 principal must be authorized for `<ws>` (per-key grant).
//! 2. **Consent** — the per-workspace remote-instruct opt-in (the SAME gate
//!    federation uses for canonical-chat drive). OFF → `declined`.
//! 3. **Busy** — never inject into an agent that is mid-work (`working`) or
//!    sitting on a HITL permission prompt (`permission`), since the injected
//!    text could be consumed as the prompt's answer. Busy → `409 agent_busy`.
//!
//! **`kind: "postal"`** (prd-postal-in-k2-v1 S0, P15–P18, P21): p5's knock
//! for a Postal message. Accepted only from the p5 link key K2 made for this
//! workspace (label `postal-link:<ws>`); `from` must be a Postal address;
//! K2 writes the `[postal <from> · m_…]` label on its own line and quotes
//! every body line; never a command; one delivery per `idempotency_key`
//! (the Postal message id) for that key.

use crate::cli_response::CliResponse;
use crate::routes::http::{V1Capability, V1Principal};

/// Percent-decode + validate a `<ws>` URL segment (reject empty/slash/traversal).
/// Mirrors `v1_sandboxes::decode_and_validate_segment` (private there).
fn decode_ws_segment(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = |c: u8| (c as char).to_digit(16);
            if let (Some(a), Some(b)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push((a * 16 + b) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    let s = String::from_utf8(out).ok()?;
    if s.is_empty() || s.contains('/') || s.contains("..") {
        return None;
    }
    Some(s)
}

/// A31 (prd-daemon-activity-and-thread-working-v1): whether a display
/// refuses a `/v1` message, and the old word it is reported as. Busy =
/// `working` or `waiting` only; `monitoring` (lead idle, background work),
/// `unverifiable` and `idle` accept the message, so integrators see no
/// more refusals than the old hook-only gate gave them.
pub fn busy_word(display: k2_core::activity::Display) -> Option<&'static str> {
    use k2_core::activity::Display;
    match display {
        Display::Working | Display::Waiting => Some(crate::activity_events::legacy_word(display)),
        Display::Monitoring | Display::Unverifiable | Display::Idle => None,
    }
}

/// `working` | `permission` when a live session at `project_path` is busy
/// (its activity-store row, the SAME rows the ops overview reads), else
/// `None`.
pub fn busy_status_for_path(project_path: &str) -> Option<&'static str> {
    let displays = crate::activity_events::displays();
    crate::v2_session_map::snapshot().into_iter().find_map(|(_addr, session)| {
        let matches = session
            .cwd
            .as_ref()
            .is_some_and(|p| p.to_string_lossy() == project_path);
        if !matches {
            return None;
        }
        displays
            .get(&session.session_id.to_string())
            .and_then(|(d, row)| busy_word(crate::activity_events::work_display(*d, row)))
    })
}

/// [`busy_status_for_path`] for the gates that keep a busy agent from taking
/// an outsider's message as its answer (`/v1`'s gate (3), Postal's terminal
/// target): a pane session is passed over. Its pane holds a message that
/// arrives during a turn (`waiting_in_turn`) and settles it when the turn
/// ends, so the message goes on to the pane branch. "A pane session" is the
/// choke point's own check, [`pane_deliveries::route`] not
/// [`Route::Typed`](pane_deliveries::Route::Typed). A typed-keys session is
/// read exactly as [`busy_status_for_path`] reads it.
///
/// [`pane_deliveries::route`]: crate::pane_deliveries::route
///
/// **S5a: the delivery's target first.** When the workspace's live
/// canonical session (its `active_terminal_id`, where the delivery goes)
/// is a pane session, the gate reads no other session at all: a busy typed
/// tab at the same folder never sends to the inbox a message the idle pane
/// would take (or hold in its turn). With a typed
/// target, any busy tab at the folder refuses.
///
/// **A raw CLI.** A pane session whose raw CLI is open routes
/// typed, and its row is muted while raw: the gate reads its terminal
/// title instead ([`crate::activity_store::raw_pane_busy_display`]), so a
/// busy vendor app is never typed into mid-work.
pub fn busy_status_for_path_but_panes(project_path: &str) -> Option<&'static str> {
    if target_is_a_pane(project_path) {
        return None;
    }
    let displays = crate::activity_events::displays();
    crate::v2_session_map::snapshot().into_iter().find_map(|(_addr, session)| {
        let matches = session
            .cwd
            .as_ref()
            .is_some_and(|p| p.to_string_lossy() == project_path);
        if !matches {
            return None;
        }
        let session_id = session.session_id.to_string();
        if crate::pane_deliveries::route(&session_id) != crate::pane_deliveries::Route::Typed {
            return None;
        }
        // A pane session with its raw CLI open: its row is
        // muted while raw, so the vendor's own title says whether it is
        // busy.
        if crate::activity_store::is_protocol(&session_id) {
            return crate::activity_store::raw_pane_busy_display(&session_id).and_then(busy_word);
        }
        displays.get(&session_id).and_then(|(d, _)| busy_word(*d))
    })
}

/// The session a delivery to the workspace at `project_path` goes to (its
/// live `active_terminal_id`) is a pane session.
fn target_is_a_pane(project_path: &str) -> bool {
    let target = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::workspace::agent_identity::resolve_project_id(&conn, project_path)
            .and_then(|pid| k2_core::db::schema::WorkspaceSession::get(&conn, &pid).ok().flatten())
            .and_then(|row| row.active_terminal_id)
            .filter(|t| !t.is_empty())
    };
    let Some(target) = target else { return false };
    let live = k2_core::session::SessionId::parse(&target).and_then(|id| crate::v2_session_map::lookup_by_session_id(&id)).is_some();
    live && crate::pane_deliveries::route(&target) != crate::pane_deliveries::Route::Typed
}

/// Gates (2) and (3): `Some(answer)` when the message must not be typed in.
pub(crate) fn consent_and_busy(project_path: &str) -> Option<CliResponse> {
    // (2) CONSENT — per-workspace remote-instruct opt-in (same gate as federation).
    if !k2_core::workspace::settings::remote_instruct_allowed_for_path(project_path) {
        return Some(CliResponse::ok_json(
            serde_json::json!({
                "delivered": false,
                "mode": "declined",
                "reason": "remote_instruction_disabled",
            })
            .to_string(),
        ));
    }
    // (3) BUSY — refuse to inject into a working / HITL-permission agent.
    // A pane session holds the message in its turn instead.
    busy_status_for_path_but_panes(project_path).map(|status| CliResponse {
        status: "409 Conflict",
        content_type: "application/json",
        body: serde_json::json!({
            "delivered": false,
            "reason": "agent_busy",
            "agentStatus": status,
        })
        .to_string(),
    })
}

pub(crate) fn handle_v1_ws_message(principal: &V1Principal, ws_raw: &str, body: &[u8]) -> CliResponse {
    // Phase 0 — canonical-message capability (owner always has it). Missing
    // cap → uniform 404 (same as ungranted workspace; no existence oracle).
    if !principal.has_capability(V1Capability::CanonicalMessage) {
        return crate::v1_sandboxes::uniform_ws_404();
    }
    let Some(slug) = decode_ws_segment(ws_raw) else {
        return CliResponse::not_found();
    };

    // (1) AUTH — resolve the slug to its registered path + enforce the key's grant.
    let project_path = match crate::v1_sandboxes::resolve_authorized_workspace_door(
        principal,
        &slug,
        k2_core::hire::limits::ReachDoor::Message,
    ) {
        Ok(p) => p,
        Err(resp) => return resp,
    };

    // Parse the body: text (required), from (optional), wake (optional, def true).
    let v: serde_json::Value = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(_) => return CliResponse::bad_request("invalid JSON body"),
    };
    if v.get("kind").and_then(|x| x.as_str()).map(str::trim) == Some("postal") {
        return crate::v1_ws_postal::handle(principal, &project_path, &v);
    }
    let text = v
        .get("text")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if text.is_empty() {
        return CliResponse::bad_request("Missing 'text'");
    }
    let from = v
        .get("from")
        .and_then(|x| x.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
        .unwrap_or_else(crate::workspace_msg::resolve_owner_from);
    let wake = v.get("wake").and_then(|x| x.as_bool()).unwrap_or(true);

    if let Some(refused) = consent_and_busy(&project_path) {
        return refused;
    }

    // Deliver via the SAME engine as `k2 talk` (wake=true → live-inject or
    // wake+resume+inject a dormant canonical session).
    // S7: recorded, so the recipient can check the sender (`k2 msg who`).
    let on_behalf_of = v
        .get("onBehalfOf")
        .and_then(|x| x.as_str())
        .map(|s| s.trim().chars().take(200).collect::<String>())
        .filter(|s| !s.is_empty());
    let sender = match principal {
        V1Principal::Owner => crate::hire_routes::Sender {
            workspace_id: None,
            via: "owner",
            actor: "owner-token".into(),
            on_behalf_of: None,
        },
        V1Principal::Api(p) => crate::hire_routes::Sender {
            workspace_id: None,
            via: "api-key",
            actor: format!("api-key:{}", p.id),
            on_behalf_of,
        },
    };
    let (result, delivery) = crate::hire_routes::deliver_recorded(
        &project_path,
        &text,
        &from,
        "",
        wake,
        crate::workspace_msg::DEFAULT_WAKE_TIMEOUT,
        "v1",
        &sender,
    );
    CliResponse::ok_json(
        serde_json::json!({
            // A message K2's hold keeps is taken, not typed in yet, and a
            // held pane delivery is a success with its state (S4a):
            // delivered only once typed or accepted.
            "delivered": result.delivered(),
            "state": result.state,
            "mode": "live",
            "result": public_result(&result),
            "deliveryId": delivery,
        })
        .to_string(),
    )
}

/// Integration tests: `/v1`'s message door (`POST /v1/w/<ws>/message`) as
/// the owner, as `(status, body)`.
#[doc(hidden)]
pub fn handle_as_owner_for_tests(ws_slug: &str, body: &[u8]) -> (String, String) {
    let r = handle_v1_ws_message(&crate::routes::http::V1Principal::Owner, ws_slug, body);
    (r.status.to_string(), r.body)
}

/// A delivery result as a `/v1` caller sees it: without
/// `target_session_id`, the daemon id of the agent's live terminal (0.46.17).
/// An API key never needs it, and no `/v1` door takes it.
pub(crate) fn public_result(result: &crate::workspace_msg::MsgResponse) -> serde_json::Value {
    let mut v = serde_json::to_value(result).unwrap_or_else(|_| serde_json::json!({}));
    if let Some(o) = v.as_object_mut() {
        o.remove("target_session_id");
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::routes::http::V1Principal;

    /// T-S4g (A31): `monitoring` accepts a message, `working` and
    /// `waiting` refuse it with the old word.
    /// `/v1` delivery answers never carry the agent terminal's daemon id.
    #[test]
    fn public_result_drops_the_terminal_id() {
        let mut r = crate::workspace_msg::MsgResponse::fail(crate::workspace_msg::MsgReason::WorkspaceNotFound);
        r.success = true;
        r.target_session_id = Some("11111111-2222-3333-4444-555555555555".to_string());
        let v = public_result(&r);
        assert!(v.get("target_session_id").is_none(), "{v}");
        assert!(!v.to_string().contains("11111111-2222-3333-4444-555555555555"), "{v}");
        assert_eq!(v["success"], serde_json::json!(true));
    }

    #[test]
    fn busy_is_working_or_waiting_only() {
        use k2_core::activity::Display;
        assert_eq!(busy_word(Display::Working), Some("working"));
        assert_eq!(busy_word(Display::Waiting), Some("permission"));
        assert_eq!(busy_word(Display::Monitoring), None);
        assert_eq!(busy_word(Display::Unverifiable), None);
        assert_eq!(busy_word(Display::Idle), None);
    }

    /// Phase 0 — missing `canonical_message` capability → uniform 404.
    #[test]
    fn canonical_message_requires_capability() {
        k2_core::db::init_for_tests();
        // Register a workspace so a full-cap key would get past the grant.
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.execute(
                "INSERT INTO projects (id, name, path) VALUES (?1, ?2, ?3)",
                rusqlite::params![
                    uuid::Uuid::new_v4().to_string(),
                    "v1msg-cap-deny",
                    "/tmp/k2-v1msg-cap-deny",
                ],
            )
            .expect("insert project");
        }
        let no_canon = V1Principal::Api(k2_core::api_keys::ApiPrincipal {
            id: "k-msg-no-cap".to_string(),
            anthropic_key: None,
            provider: None,
            base_url: None,
            scope: "owner".to_string(),
            allowed_workspaces: Some("*".to_string()),
            capabilities: k2_core::api_keys::ApiCapabilities::new_key_default(), // canon OFF
        });
        let r = handle_v1_ws_message(
            &no_canon,
            "v1msg-cap-deny",
            br#"{"text":"hello"}"#,
        );
        assert_eq!(r.status, "404 Not Found", "body={}", r.body);
        assert!(r.body.contains("no such workspace"), "uniform body: {}", r.body);
    }
}

/// A busy pane session passes `/v1`'s gate (3) and Postal's (both read
/// [`busy_status_for_path_but_panes`]); a busy typed-keys session is
/// refused; consent runs first.
#[cfg(all(test, unix))]
mod pane_busy_gate_tests {
    use super::*;

    #[test]
    fn a_busy_pane_session_passes_the_busy_gate_and_a_typed_one_does_not() {
        let _home = crate::test_support::TempHome::new();
        let _ = k2_core::db::init_for_tests();
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("tokio");
        let _enter = rt.enter();
        let dir = std::env::temp_dir().join(format!("k2-busy-gate-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.display().to_string();
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.execute(
                "INSERT INTO projects (id, name, path) VALUES (?1, 'busy-gate', ?2)",
                rusqlite::params![format!("p-busy-{}", uuid::Uuid::new_v4().simple()), path],
            )
            .expect("project");
        }
        k2_core::workspace::settings::update_project_setting(&path, "allow_remote_instruct", "1").expect("consent on");
        let session = k2_core::terminal::DaemonPtySession::spawn(k2_core::terminal::DaemonPtyConfig {
            session_id: k2_core::session::SessionId::new(),
            program: Some("/bin/cat".into()),
            cwd: Some(dir.clone()),
            cols: 80,
            rows: 10,
            ..k2_core::terminal::DaemonPtyConfig::default()
        })
        .expect("a session");
        let sid = session.session_id.to_string();
        let key = format!("tab-busy-gate-{sid}");
        crate::v2_session_map::register(key.clone(), std::sync::Arc::clone(&session));
        crate::activity_store::apply(&sid, k2_core::activity::Evidence::LegacyHook("start"));
        assert!(busy_status_for_path(&path).is_some(), "the session reads busy");

        // Typed keys: refused, on both gates' reader.
        assert!(busy_status_for_path_but_panes(&path).is_some(), "a busy typed-keys session is busy");
        let refused = consent_and_busy(&path).expect("refused");
        assert_eq!(refused.status, "409 Conflict");
        assert!(refused.body.contains("agent_busy"), "{}", refused.body);

        // The same session as a pane session: passed over, for the pane
        // branch to hold the message in its turn. The busy reading itself
        // is unchanged.
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            k2_core::pane::sessions::mint_claim_in(&conn, &sid, 1).expect("a pane session");
            k2_core::pane::sessions::pty_cache::sync(&conn, &sid);
        }
        assert_ne!(crate::pane_deliveries::route(&sid), crate::pane_deliveries::Route::Typed);
        assert_eq!(busy_status_for_path_but_panes(&path), None, "a busy pane session passes");
        assert!(consent_and_busy(&path).is_none(), "the gate lets it through to the pane branch");
        assert!(busy_status_for_path(&path).is_some(), "still busy for every other reader");

        // Consent still runs first, for a pane session too.
        k2_core::workspace::settings::update_project_setting(&path, "allow_remote_instruct", "0").expect("consent off");
        let declined = consent_and_busy(&path).expect("declined");
        assert!(declined.body.contains("remote_instruction_disabled"), "{}", declined.body);

        crate::v2_session_map::unregister(&key);
        session.kill();
    }

    /// S5a: the gate reads the delivery's target. A busy typed tab at
    /// the same folder doesn't inbox a message whose target, the
    /// workspace's live canonical session, is an idle pane; with a typed
    /// target, the same busy tab refuses it.
    #[test]
    fn a_busy_typed_tab_beside_an_idle_canonical_pane_does_not_block_its_mail() {
        let _home = crate::test_support::TempHome::new();
        let _ = k2_core::db::init_for_tests();
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("tokio");
        let _enter = rt.enter();
        let dir = std::env::temp_dir().join(format!("k2-busy-target-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.display().to_string();
        let pid = format!("p-target-{}", uuid::Uuid::new_v4().simple());
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.execute("INSERT INTO projects (id, name, path) VALUES (?1, 'busy-target', ?2)", rusqlite::params![pid, path]).expect("project");
            k2_core::db::schema::WorkspaceSession::upsert(&conn, &format!("ws-{pid}"), &pid, None, None, "grok", "system", "running").expect("row");
        }
        k2_core::workspace::settings::update_project_setting(&path, "allow_remote_instruct", "1").expect("consent on");
        let spawn = || {
            k2_core::terminal::DaemonPtySession::spawn(k2_core::terminal::DaemonPtyConfig {
                session_id: k2_core::session::SessionId::new(),
                program: Some("/bin/cat".into()),
                cwd: Some(dir.clone()),
                cols: 80,
                rows: 10,
                ..k2_core::terminal::DaemonPtyConfig::default()
            })
            .expect("a session")
        };
        // The busy typed tab.
        let tab = spawn();
        let tab_key = format!("tab-busy-target-{}", tab.session_id);
        crate::v2_session_map::register(tab_key.clone(), std::sync::Arc::clone(&tab));
        crate::activity_store::apply(&tab.session_id.to_string(), k2_core::activity::Evidence::LegacyHook("start"));
        // The workspace's canonical session, idle.
        let main = spawn();
        let main_sid = main.session_id.to_string();
        crate::v2_session_map::register(pid.clone(), std::sync::Arc::clone(&main));
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            k2_core::db::schema::WorkspaceSession::save_active_terminal_id(&conn, &pid, &main_sid).expect("active terminal");
        }
        assert!(busy_status_for_path_but_panes(&path).is_some(), "a typed target: the busy tab refuses it");
        assert!(consent_and_busy(&path).is_some());
        // The canonical session is a pane session (idle).
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            k2_core::pane::sessions::mint_claim_in(&conn, &main_sid, 1).expect("a pane session");
            k2_core::pane::sessions::pty_cache::sync(&conn, &main_sid);
        }
        assert_eq!(busy_status_for_path_but_panes(&path), None, "the target is a pane: no other session is read");
        assert!(consent_and_busy(&path).is_none());
        assert!(busy_status_for_path(&path).is_some(), "the busy tab is still busy for every other reader");
        for (key, s) in [(tab_key, tab), (pid, main)] {
            crate::v2_session_map::unregister(&key);
            s.kill();
        }
    }

    /// A pane session with its raw CLI open routes typed and its
    /// row is muted; its own title says busy, so Postal's and `/v1`'s gate
    /// (both read here) hold the mail instead of typing it mid-work. The
    /// row never takes the title; back in the pane, the pane holds it.
    #[test]
    fn a_raw_pane_whose_title_says_busy_holds_its_mail() {
        let _home = crate::test_support::TempHome::new();
        let _ = k2_core::db::init_for_tests();
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("tokio");
        let _enter = rt.enter();
        let dir = std::env::temp_dir().join(format!("k2-busy-raw-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.display().to_string();
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.execute(
                "INSERT INTO projects (id, name, path) VALUES (?1, 'busy-raw', ?2)",
                rusqlite::params![format!("p-raw-{}", uuid::Uuid::new_v4().simple()), path],
            )
            .expect("project");
        }
        k2_core::workspace::settings::update_project_setting(&path, "allow_remote_instruct", "1").expect("consent on");
        let session = k2_core::terminal::DaemonPtySession::spawn(k2_core::terminal::DaemonPtyConfig {
            session_id: k2_core::session::SessionId::new(),
            program: Some("/bin/cat".into()),
            cwd: Some(dir.clone()),
            cols: 80,
            rows: 10,
            ..k2_core::terminal::DaemonPtyConfig::default()
        })
        .expect("a session");
        let sid = session.session_id.to_string();
        // A pane session (minted before its row registers, as a spawn does)
        // whose raw CLI is open.
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            k2_core::pane::sessions::mint_claim_in(&conn, &sid, 1).expect("a pane session");
            conn.execute("UPDATE pane_sessions SET state = 'live', contract_version = 3 WHERE session_id = ?1", rusqlite::params![sid]).expect("live");
            k2_core::pane::sessions::set_raw(&conn, &sid, Some(k2_core::pane::sessions::RawFor::RawCli), 2).expect("raw");
            k2_core::pane::sessions::pty_cache::sync(&conn, &sid);
        }
        let key = format!("tab-busy-raw-{sid}");
        crate::v2_session_map::register(key.clone(), std::sync::Arc::clone(&session));
        assert!(crate::activity_store::is_protocol(&sid), "a pane row");
        assert_eq!(crate::pane_deliveries::route(&sid), crate::pane_deliveries::Route::Typed, "raw: typed");
        assert_eq!(busy_status_for_path_but_panes(&path), None, "no title yet: idle");

        crate::activity_store::apply_title(&sid, k2_core::activity::TitleSignal::Working);
        assert_eq!(busy_status_for_path_but_panes(&path), Some("working"), "the vendor's title says busy");
        let held = consent_and_busy(&path).expect("held");
        assert_eq!(held.status, "409 Conflict");
        assert!(held.body.contains("agent_busy"), "{}", held.body);
        let row = crate::activity_store::row_json(&sid).expect("a row");
        assert_eq!(row["lead"]["state"], "idle", "the row never took the title: {row}");
        crate::activity_store::apply_title(&sid, k2_core::activity::TitleSignal::Permission);
        assert!(busy_status_for_path_but_panes(&path).is_some(), "a permission prompt is busy too");
        crate::activity_store::apply_title(&sid, k2_core::activity::TitleSignal::Idle);
        assert_eq!(busy_status_for_path_but_panes(&path), None, "idle again");
        assert!(consent_and_busy(&path).is_none());

        // Back in the pane: the pane holds a message itself, whatever the title.
        crate::activity_store::apply_title(&sid, k2_core::activity::TitleSignal::Working);
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            k2_core::pane::sessions::set_raw(&conn, &sid, None, 3).expect("back");
            k2_core::pane::sessions::pty_cache::sync(&conn, &sid);
        }
        assert_eq!(busy_status_for_path_but_panes(&path), None, "the pane route passes");
        crate::v2_session_map::unregister(&key);
        session.kill();
    }
}
