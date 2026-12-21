//! A workspace's own login in Postgres (`ws_<id>_agent`): one for all the
//! databases it uses, with one password.
//!
//! It is made, changed and dropped under the server-wide [`turn`]. One an
//! operator switched off stays off. One that signs in with a password this
//! server has no record of (its last grant was revoked) gets a new one, and
//! the answer says so.

use super::{
    alter_role_password_sql, default_agent_role, passwords, pg_quote_literal, pg_role_exists,
    refuse_dangerous_role_sql, su_psql, sync_grant_secret_refs_for_role, turn, vaulted_secret_for_role, OpsError,
};
use crate::cluster::Cluster;
use crate::secrets::{generate_secret, SecretStore};
use crate::sysops::SystemOps;
use k2_core::brand::{CLI_NAME, PRODUCT_NAME};

/// SQL: the role `a` (in `pg_authid`), the login `role` of a workspace, is
/// only a name. It can't sign in, has no password and no power, owns
/// nothing, and no role is a member of it. It is a member of no role but its
/// workspace's own grant roles, and has rights only in databases that
/// workspace owns or that are shared with it, by K5's records (never by a
/// name). A restore leaves such names for the rights a dump names. Anything
/// else that can't sign in is [`Login::Off`].
///
/// It reads the records: build it before taking their lock.
pub(super) fn only_a_name(role: &str) -> Result<String, OpsError> {
    let (groups, dbs) = {
        let h = k2_core::db::shared();
        let conn = h.lock();
        let read = |sql: &str, p: &str| -> Result<Vec<String>, OpsError> {
            conn.prepare(sql)
                .and_then(|mut s| s.query_map([p], |r| r.get::<_, String>(0))?.collect())
                .map_err(|e| OpsError::Engine(format!("read the records: {e}")))
        };
        match project_of(&conn, role)? {
            None => (Vec::new(), Vec::new()),
            Some(p) => {
                let shared = read("SELECT DISTINCT d.name FROM sql_grants g JOIN sql_databases d ON d.id = g.database_id WHERE g.project_id = ?1", &p)?;
                let mut dbs = read("SELECT DISTINCT name FROM sql_databases WHERE project_id = ?1", &p)?;
                let groups = shared.iter().map(|d| super::groups::group_role(d, &p)).collect();
                dbs.extend(shared);
                (groups, dbs)
            }
        }
    };
    let array = |names: &[String]| format!("ARRAY[{}]::pg_catalog.text[]", names.iter().map(|n| pg_quote_literal(n)).collect::<Vec<_>>().join(", "));
    let in_its_databases = format!(
        "COALESCE((SELECT pg_catalog.array_agg(x.oid) FROM pg_catalog.pg_database x WHERE x.datname = ANY ({})), '{{}}'::pg_catalog.oid[])",
        array(&dbs)
    );
    Ok(format!(
        "NOT a.rolcanlogin AND a.rolpassword IS NULL AND NOT a.rolsuper AND NOT a.rolcreatedb AND NOT a.rolcreaterole \
         AND NOT a.rolreplication AND NOT a.rolbypassrls \
         AND NOT EXISTS (SELECT 1 FROM pg_catalog.pg_shdepend d WHERE d.refclassid = 'pg_catalog.pg_authid'::pg_catalog.regclass AND d.refobjid = a.oid \
           AND d.deptype <> 'r' AND NOT (d.deptype = 'a' AND (d.dbid = ANY ({its}) \
             OR (d.dbid = 0 AND d.classid = 'pg_catalog.pg_database'::pg_catalog.regclass AND d.objid = ANY ({its}))))) \
         AND NOT EXISTS (SELECT 1 FROM pg_catalog.pg_auth_members m WHERE m.roleid = a.oid) \
         AND NOT EXISTS (SELECT 1 FROM pg_catalog.pg_auth_members m JOIN pg_catalog.pg_authid g ON g.oid = m.roleid \
           WHERE m.member = a.oid AND (g.rolcanlogin OR NOT (g.rolname = ANY ({groups})))) ",
        its = in_its_databases,
        groups = array(&groups),
    ))
}

/// SQL that lets `role` sign in with `password` only while it is still only
/// a name: nobody changes a role or a membership between the look and the
/// ALTER. Otherwise it fails with [`CHANGED`] and changes nothing.
pub(super) fn sign_in_sql(role: &str, password: &str) -> Result<String, OpsError> {
    let sql = format!(
        "DO $k2own$ BEGIN LOCK TABLE pg_catalog.pg_authid, pg_catalog.pg_auth_members IN SHARE ROW EXCLUSIVE MODE; \
         IF NOT EXISTS (SELECT 1 FROM pg_catalog.pg_authid a WHERE a.rolname = {l} AND {only}) THEN \
         RAISE EXCEPTION '{CHANGED}'; END IF; {alter} END $k2own$;",
        l = pg_quote_literal(role),
        only = only_a_name(role)?,
        alter = alter_role_password_sql(role, password),
    );
    refuse_dangerous_role_sql(&sql)?;
    Ok(sql)
}

/// What [`sign_in_sql`] says when the role changed after the look.
pub(super) const CHANGED: &str = "the login already exists, or changed meanwhile";

/// The workspace whose login `role` is.
fn project_of(conn: &rusqlite::Connection, role: &str) -> Result<Option<String>, OpsError> {
    let mut stmt = conn.prepare("SELECT id FROM projects").map_err(|e| OpsError::Engine(format!("prepare workspaces: {e}")))?;
    let ids = stmt.query_map([], |r| r.get::<_, String>(0)).map_err(|e| OpsError::Engine(format!("query workspaces: {e}")))?;
    for id in ids {
        let id = id.map_err(|e| OpsError::Engine(format!("read workspaces: {e}")))?;
        if default_agent_role(&id) == role {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Login {
    Missing,
    /// Only a name ([`only_a_name`]): it may be made a login.
    NameOnly,
    /// Can't sign in, and isn't only a name: switched off by somebody, or
    /// with rights of its own. It stays as it is.
    Off,
    On,
}

pub(super) fn state(ops: &dyn SystemOps, cl: &Cluster, role: &str) -> Result<Login, OpsError> {
    if !pg_role_exists(ops, cl, role)? {
        return Ok(Login::Missing);
    }
    let sql = format!(
        "SELECT CASE WHEN a.rolcanlogin THEN 'k2on' WHEN {} THEN 'k2name' ELSE 'k2off' END FROM pg_catalog.pg_authid a WHERE a.rolname = {};",
        only_a_name(role)?,
        pg_quote_literal(role)
    );
    Ok(match su_psql(ops, cl, "postgres", &["-v", "ON_ERROR_STOP=1", "-tA"], Some(sql.as_bytes()))?.trim() {
        "k2name" => Login::NameOnly,
        "k2off" => Login::Off,
        _ => Login::On,
    })
}

/// Does `role` have no password on `cl`?
fn has_no_password(ops: &dyn SystemOps, cl: &Cluster, role: &str) -> Result<bool, OpsError> {
    let sql = format!("SELECT 'k2nopw' FROM pg_catalog.pg_authid WHERE rolname = {} AND rolpassword IS NULL;", pg_quote_literal(role));
    Ok(su_psql(ops, cl, "postgres", &["-v", "ON_ERROR_STOP=1", "-tA"], Some(sql.as_bytes()))?.trim() == "k2nopw")
}

/// `role` is [`default_agent_role`] of a workspace on this server.
pub(super) fn is_workspace_login(conn: &rusqlite::Connection, role: &str) -> Result<bool, OpsError> {
    Ok(project_of(conn, role)?.is_some())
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
        su_psql(ops, cl, "postgres", &["-v", "ON_ERROR_STOP=1"], Some(sql.as_bytes())).map(|_| ()).map_err(|e| {
            if !e.hint().contains("already exists") && !e.hint().contains(CHANGED) {
                return e;
            }
            OpsError::NotReady(format!("{role} was made or changed in Postgres {} while this ran, and was left as it is: try again", cl.label()))
        })
    };
    // Made only when it isn't there, let in only while it is only a name.
    let make_it = |password: &str| run(super::create_role_sql(role, password));
    let let_in = |password: &str| sign_in_sql(role, password).and_then(run);
    let off = || match has_no_password(ops, cl, role) {
        Ok(true) => format!(
            "{role} can't sign in on Postgres {} and has rights of its own there, so it stays as it is: whoever uses it can't sign in until a person makes it a login there",
            cl.label()
        ),
        _ => format!("{role} is switched off in Postgres {} (NOLOGIN) and stays off: whoever uses it can't sign in until it is switched on there again", cl.label()),
    };
    if let Some((sref, password)) = found {
        let mut note = None;
        if make {
            // Made for another database, maybe on another cluster: the
            // password it has.
            match state(ops, cl, role)? {
                Login::Missing => make_it(&password)?,
                Login::NameOnly => let_in(&password)?,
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
        Login::Missing => make_it(&password)?,
        Login::NameOnly => let_in(&password)?,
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
