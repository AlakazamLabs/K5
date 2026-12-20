//! A workspace's own login in Postgres (`ws_<id>_agent`): one for all the
//! databases it uses, with one password.
//!
//! It is made, changed and dropped under the server-wide [`turn`]. One an
//! operator switched off stays off. One that signs in with a password this
//! server has no record of (its last grant was revoked) gets a new one, and
//! the answer says so.

use super::{
    alter_role_password_sql, default_agent_role, ensure_role_sql, passwords, pg_quote_literal, pg_role_exists,
    refuse_dangerous_role_sql, su_psql, sync_grant_secret_refs_for_role, turn, vaulted_secret_for_role, OpsError,
};
use crate::cluster::Cluster;
use crate::secrets::{generate_secret, SecretStore};
use crate::sysops::SystemOps;
use k2_core::brand::{CLI_NAME, PRODUCT_NAME};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Login {
    Missing,
    /// There without a password: a name a policy needs, or a login that
    /// can't sign in yet.
    NameOnly,
    /// With a password, and switched off (`NOLOGIN`).
    Off,
    On,
}

pub(super) fn state(ops: &dyn SystemOps, cl: &Cluster, role: &str) -> Result<Login, OpsError> {
    if !pg_role_exists(ops, cl, role)? {
        return Ok(Login::Missing);
    }
    let sql = format!(
        "SELECT CASE WHEN rolpassword IS NULL THEN 'k2name' WHEN rolcanlogin THEN 'k2on' ELSE 'k2off' END FROM pg_catalog.pg_authid WHERE rolname = {};",
        pg_quote_literal(role)
    );
    Ok(match su_psql(ops, cl, "postgres", &["-v", "ON_ERROR_STOP=1", "-tA"], Some(sql.as_bytes()))?.trim() {
        "k2name" => Login::NameOnly,
        "k2off" => Login::Off,
        _ => Login::On,
    })
}

/// `role` is [`default_agent_role`] of a workspace on this server.
pub(super) fn is_workspace_login(conn: &rusqlite::Connection, role: &str) -> Result<bool, OpsError> {
    let mut stmt = conn
        .prepare("SELECT id FROM projects")
        .map_err(|e| OpsError::Engine(format!("prepare workspaces: {e}")))?;
    let mut ids = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(|e| OpsError::Engine(format!("query workspaces: {e}")))?;
    Ok(ids.any(|id| id.is_ok_and(|id| default_agent_role(&id) == role)))
}

pub(super) struct Minted {
    pub sref: String,
    pub password: String,
    /// For the person or agent who asked: the login is off, or had a
    /// password this server has no record of.
    pub note: Option<String>,
    replaced: Replaced,
}

impl Minted {
    /// `e`, of a later step, with what happened to the password before it.
    pub fn and_password(&self, e: OpsError) -> OpsError {
        self.replaced.tell(e)
    }
}

/// The login whose password was another one before this step.
struct Replaced(Option<String>);

impl Replaced {
    fn tell(&self, e: OpsError) -> OpsError {
        let Some(role) = &self.0 else { return e };
        let more = format!("{role} has a new password since this step; its old one is refused");
        let with = |h: String| format!("{}. {more}", h.trim_end_matches(['.', '\n']));
        match e {
            OpsError::Usage(h) => OpsError::Usage(with(h)),
            OpsError::NotFound(h) => OpsError::NotFound(with(h)),
            OpsError::CapReached(h) => OpsError::CapReached(with(h)),
            OpsError::NotReady(h) => OpsError::NotReady(with(h)),
            OpsError::ChecksumMismatch(h) => OpsError::ChecksumMismatch(with(h)),
            OpsError::Forbidden(h) => OpsError::Forbidden(with(h)),
            OpsError::Engine(h) => OpsError::Engine(with(h)),
            OpsError::RowCap(h) => OpsError::RowCap(with(h)),
            OpsError::StatementTimeout(h) => OpsError::StatementTimeout(with(h)),
            OpsError::Refused(code, h) => OpsError::Refused(code, with(h)),
            OpsError::Statement(mut p) => {
                p.message = with(std::mem::take(&mut p.message));
                OpsError::Statement(p)
            }
            OpsError::RoleRequired => OpsError::RoleRequired,
        }
    }
}

/// The password of `role`'s login, with the login there for it. One on
/// record is used as it is. `make`: a missing login is made (a grant);
/// without it a missing one is an error.
///
/// `role` is the login of a workspace on this server; anything else is an
/// error. A caller that puts the reference on record itself holds the
/// [`turn`] until then.
pub(super) fn mint(ops: &dyn SystemOps, secrets: &dyn SecretStore, role: &str, make: bool, cl: &Cluster) -> Result<Minted, OpsError> {
    let _turn = turn::take();
    let found = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        if !is_workspace_login(&conn, role)? {
            return Err(OpsError::Usage(format!("{role} is not the login of a workspace on this server")));
        }
        vaulted_secret_for_role(&conn, secrets, role)?
    };
    let run = |sql: String| {
        refuse_dangerous_role_sql(&sql)?;
        su_psql(ops, cl, "postgres", &["-v", "ON_ERROR_STOP=1"], Some(sql.as_bytes())).map(|_| ())
    };
    let off = || format!("{role} is switched off in Postgres {} (NOLOGIN) and stays off: whoever uses it can't sign in until it is switched on there again", cl.label());
    if let Some((sref, password)) = found {
        let mut note = None;
        if make {
            // Made for another database, maybe on another cluster: the
            // password it has.
            match state(ops, cl, role)? {
                Login::Missing => run(ensure_role_sql(role, &password))?,
                Login::NameOnly => run(alter_role_password_sql(role, &password))?,
                Login::Off => note = Some(off()),
                Login::On => {}
            }
        }
        return Ok(Minted { sref, password, note, replaced: Replaced(None) });
    }
    let password = generate_secret().map_err(OpsError::Engine)?;
    let (mut note, mut replaced) = (None, Replaced(None));
    match state(ops, cl, role)? {
        Login::Missing if !make => {
            return Err(OpsError::Engine(format!("Postgres role {role} is missing — re-grant this workspace so the LOGIN exists")));
        }
        Login::Missing => run(format!("{}\n{}", ensure_role_sql(role, &password), alter_role_password_sql(role, &password)))?,
        Login::NameOnly => run(alter_role_password_sql(role, &password))?,
        Login::Off => note = Some(format!("{}. Then '{CLI_NAME} db reset-password {role} --yes' gives it the password {PRODUCT_NAME} keeps", off())),
        Login::On => {
            let open = passwords::signed_in(ops, cl, role)?;
            run(alter_role_password_sql(role, &password))?;
            let said = format!("{role} signed in with a password {PRODUCT_NAME} had no record of, and has a new one now. What uses the old one is refused at its next sign-in ({open})");
            eprintln!("[db] {said}");
            note = Some(said);
            replaced = Replaced(Some(role.to_string()));
        }
    }
    let sref = secrets.store("agent", &password).map_err(|e| replaced.tell(OpsError::Engine(e)))?;
    sync_grant_secret_refs_for_role(role, &sref).map_err(|e| replaced.tell(e))?;
    Ok(Minted { sref, password, note, replaced })
}

#[cfg(test)]
#[path = "ops_ws_login_tests.rs"]
mod tests;
