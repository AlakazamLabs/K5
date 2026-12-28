//! Who may sign in now, whichever way they come.

use rusqlite::{params, Connection};

use super::{
    enabled_app_grant, grant_login_policy, normalize_app_target, principal_has_chat_grant_conn, role_by_id_or_name, test_guests, thread_only_policy,
    ties, with_conn, RoomPolicy, SkinGrant, HOST_APP_ID,
};

/// Which way a person comes to a Service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Way {
    /// A session of ours: a password, a link, a device, a pairing.
    Own,
    /// A token of an issuer the App trusts, which says who the person is.
    Vouched,
}

/// Why a person may not sign in to a Service now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoSignIn {
    /// No login there, or it is switched off.
    NoLogin,
    /// A test guest: past its end, or of another App (by our own sign-in also:
    /// not through the App's link).
    TestGuest(&'static str),
    /// Tied to an agent, and the App is outside what the tie allows. Else nothing
    /// speaks against it; a test guest's end still holds.
    Tied(Option<i64>),
    /// The login's role on the App is gone.
    RoleGone,
}

/// What a sign-in gives.
pub(super) struct SignInNow {
    /// It ends then, whatever else says longer.
    pub(super) until: Option<i64>,
    pub(super) policy: RoomPolicy,
    pub(super) role_name: Option<String>,
}

/// THE question before every sign-in, whichever way it comes: may `principal_id`
/// sign in to `app` now? Our own sign-ins ask it in [`mint_app_session_conn`], a
/// trusted issuer's token in [`vouched_sign_in`]: a state that ends one ends the
/// other. `Err`: it couldn't be read (a role that is gone), which is no yes.
///
/// `app_ws`: as for [`mint_app_session_conn`].
pub(super) fn sign_in_now_conn(conn: &Connection, principal_id: &str, app: &str, app_ws: Option<&str>, way: Way, now: i64) -> Result<Result<SignInNow, NoSignIn>, String> {
    let mut until = None;
    // 0.46.4: a test guest gets a session only for its App, only
    // through that App's link, never past its own end (every door:
    // login, device sign-in, refresh, the browser helper).
    if let Some(t) = test_guests::get_conn(conn, principal_id)? {
        let open = match way {
            Way::Own => test_guests::session_allowed(&t, app, now),
            Way::Vouched => test_guests::open_to(&t, app, now),
        };
        match open {
            Ok(end) => until = Some(end),
            Err(why) => return Ok(Err(NoSignIn::TestGuest(why))),
        }
    }
    let tie = ties::get_conn(conn, principal_id)?;
    let (policy, role_name) = match enabled_app_grant(conn, principal_id, app)? {
        // Our own sign-in says so in its own words, below.
        Some(SkinGrant { role_id: Some(role), .. }) if way == Way::Vouched && role_by_id_or_name(conn, &role)?.is_none() => return Ok(Err(NoSignIn::RoleGone)),
        Some(grant) => grant_login_policy(conn, &grant)?,
        // Sew S28 §13 (G7): chat-only login. A box login (`host`) with
        // no host grant but a `chat` grant gets a session with an
        // EMPTY room policy (Thread, files, tickets, wiki and store
        // stay dark): it exists to mint chat passes. App logins keep
        // needing that App's own grant (rev 147). A tied guest never
        // (a chat grant is box-wide: agent-app-users A3).
        None if app == HOST_APP_ID && tie.is_none() && principal_has_chat_grant_conn(conn, principal_id)? => {
            (thread_only_policy(&[]), None)
        }
        None => return Ok(Err(NoSignIn::NoLogin)),
    };
    let app_rooms = ties::app_rooms_conn(conn, app)?;
    Ok(match ties::clamp(tie.as_ref(), app, app_ws, &app_rooms, policy) {
        Ok(policy) => Ok(SignInNow { until, policy, role_name }),
        Err(ties::Denied) => Err(NoSignIn::Tied(until)),
    })
}

/// May this person sign in to App `app` at `now`, when an issuer the App trusts says
/// who they are? Asked at every request with such a token: it opens no session of
/// ours. `Ok(Some(end))`: a test guest, and nothing it is given may outlast `end`.
/// The App's link isn't asked for: the issuer's token was made for this App and
/// checked against the issuer and audience pinned for it, so it can't come from
/// another App's door. Never call it under the skin mutex.
pub fn vouched_sign_in(principal_id: &str, app: &str, now: i64) -> Result<Result<Option<i64>, NoSignIn>, String> {
    let app = normalize_app_target(Some(app));
    let app_ws = ties::app_workspace(&app);
    with_conn(|conn| Ok(sign_in_now_conn(conn, principal_id, &app, app_ws.as_deref(), Way::Vouched, now)?.map(|s| s.until)))
}

/// The logins of App `app` whose tie doesn't reach it and who come in by a trusted
/// issuer's token all the same, as `(id, username)`. Reads the tied ones only.
/// Never call it under the skin mutex.
pub fn tied_elsewhere(app: &str, now: i64) -> Result<Vec<(String, String)>, String> {
    let tied: Vec<(String, String)> = with_conn(|conn| {
        let err = |e: rusqlite::Error| format!("tied logins: {e}");
        let mut st = conn
            .prepare(
                "SELECT p.id, p.username FROM principal_agent_ties t JOIN principals p ON p.id = t.principal_id
                 JOIN grants g ON g.subject_kind = 'principal' AND g.subject_id = p.id AND g.kind = 'app' AND g.target_id = ?1 AND g.enabled != 0
                 ORDER BY p.username",
            )
            .map_err(err)?;
        let rows = st.query_map(params![app], |r| Ok((r.get(0)?, r.get(1)?))).map_err(err)?;
        rows.collect::<rusqlite::Result<_>>().map_err(err)
    })?;
    let mut out = Vec::new();
    for (id, name) in tied {
        if matches!(vouched_sign_in(&id, app, now), Ok(Err(NoSignIn::Tied(_)))) {
            out.push((id, name));
        }
    }
    Ok(out)
}
