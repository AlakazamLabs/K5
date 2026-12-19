//! Which Postgres roles are K2's own: the one answer, for `db bind`, for a
//! restore's rights and for `db doctor`.
//!
//! It is [`settle::k2_role_sql`]'s: only with a record of it, never by its
//! name. Every recorded database's own logins (dropped databases too),
//! every App's recorded roles, the login of every workspace on record or
//! with a grant, and the role of a grant of any of those workspaces on any
//! of those databases (its name is the pair's hash). A role named like one
//! of them without such a record is its owner's.
//!
//! [`K2Roles::holds`] says the same in Rust, from the same records, where
//! nothing asks a server; the real-Postgres test holds the two to one
//! answer. [`K2Roles::keeps`] adds the names nobody binds whoever made them:
//! Postgres's, the Supabase layer's and the server's. [`K2Roles::free_for_a_new_role`]
//! is the one rule for a new bind role's name.

use super::groups::group_role;
use super::settle::{agent_of, authenticator_of, migrator_of, pg_name};
use super::*;

/// The records' roles, and the grants' roles of every recorded workspace on
/// every recorded database.
///
/// The roles agents made (`db_roles`) count by their record alone only where
/// the answer refuses or spares ([`K2Roles::keeps`], the bind refusal): never
/// to strip, revoke or change a role, which asks the server, mark included.
pub(super) struct K2Roles {
    names: Vec<String>,
    grants: Vec<String>,
    /// The roles agents made, on record and not dropped.
    agents_made: Vec<String>,
    /// Each recorded grant: the workspace and its role on the database.
    recorded_grants: Vec<(String, String)>,
}

impl K2Roles {
    /// Read as [`settle::k2_role_sql`] reads them: a new record source goes
    /// in both (`own_roles_real_pg` keeps the two equal).
    pub(super) fn load() -> Result<Self, OpsError> {
        let h = k2_core::db::shared();
        let conn = h.lock();
        let read = |sql: &str| -> Result<Vec<String>, OpsError> {
            conn.prepare(sql)
                .and_then(|mut s| s.query_map([], |r| r.get::<_, String>(0))?.collect())
                .map_err(|e| OpsError::Engine(format!("read the records: {e}")))
        };
        let dbs = read("SELECT DISTINCT name FROM sql_databases")?;
        let ids = read("SELECT id FROM projects UNION SELECT project_id FROM sql_grants")?;
        let mut names: Vec<String> = Vec::new();
        for db in &dbs {
            names.extend([agent_of(db), migrator_of(db)]);
            names.extend(authenticator_of(db));
        }
        for r in read("SELECT DISTINCT group_role FROM app_db_connections UNION SELECT login_role FROM app_db_connections")? {
            names.push(pg_name(&r));
        }
        names.extend(ids.iter().map(|p| pg_name(&default_agent_role(p))));
        let mut grants: Vec<String> = dbs.iter().flat_map(|d| ids.iter().map(move |p| group_role(d, p))).collect();
        let has_db_roles = conn.query_row("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'db_roles'", [], |_| Ok(())).is_ok();
        let mut agents_made =
            if has_db_roles { read("SELECT pg_role FROM db_roles WHERE state <> 'dropped'")?.iter().map(|r| pg_name(r)).collect() } else { Vec::new() };
        let mut recorded_grants: Vec<(String, String)> = conn
            .prepare("SELECT d.name, g.project_id FROM sql_grants g JOIN sql_databases d ON d.id = g.database_id")
            .and_then(|mut s| s.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>())
            .map_err(|e| OpsError::Engine(format!("read the records: {e}")))?
            .into_iter()
            .map(|(db, p)| (group_role(&db, &p), p))
            .map(|(role, p)| (p, role))
            .collect();
        recorded_grants.sort();
        for v in [&mut names, &mut grants, &mut agents_made] {
            v.sort();
            v.dedup();
        }
        Ok(Self { names, grants, agents_made, recorded_grants })
    }

    /// Is `role` one K2 made? The same answer as `settle::k2_role_sql`, from
    /// the records (a mark on the server it can't see).
    pub(super) fn holds(&self, role: &str) -> bool {
        let role = pg_name(role);
        self.names.binary_search(&role).is_ok() || self.grants.binary_search(&role).is_ok()
    }

    /// Is `role` one an agent made, by its record? Only for an answer that
    /// refuses or spares.
    pub(super) fn made_by_an_agent(&self, role: &str) -> bool {
        self.agents_made.binary_search(&pg_name(role)).is_ok()
    }

    /// Is `role` the role of a grant recorded for workspace `project`: how
    /// that workspace shares another's database?
    pub(super) fn granted_to(&self, project: &str, role: &str) -> bool {
        self.recorded_grants.binary_search(&(project.to_string(), pg_name(role))).is_ok()
    }

    /// Is `role` one no database has for its bind role: K2's, the Supabase
    /// layer's, the server's or Postgres's own?
    pub(super) fn keeps(&self, role: &str) -> bool {
        role.starts_with("pg_")
            || role.starts_with("k2_")
            || role == "postgres"
            || k2_root_proto::k2_auth::STANDARD_ROLES.contains(&role)
            || self.holds(role)
            || self.made_by_an_agent(role)
    }

    /// May a new role have this name? Not one that is kept, nor one with the
    /// endings a later database's or App's roles will have.
    pub(super) fn free_for_a_new_role(&self, role: &str) -> bool {
        let r = role.to_ascii_lowercase();
        !self.keeps(role)
            && !self.keeps(&r)
            && !r.starts_with("ws_")
            && !r.contains("__ws_")
            && !r.contains("_app_")
            && !["_agent", "_migrator", "_authenticator", "_authn"].iter().any(|s| r.ends_with(s))
    }
}

#[cfg(test)]
#[path = "ops_own_roles_tests.rs"]
pub(super) mod tests;
