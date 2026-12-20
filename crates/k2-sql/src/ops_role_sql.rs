//! Role SQL guards: the refusal of a role statement that would grant
//! SUPERUSER, CREATEDB, CREATEROLE, REPLICATION or BYPASSRLS (and the
//! compat layer's one narrow service_role allow). Also the statements that
//! make K2's own logins and an App's.

use super::*;

/// [`refuse_dangerous_role_sql`] with one narrow allow: K2's own
/// `service_role` statement ([`k2_root_proto::k2_auth::SERVICE_ROLE_BYPASS_SQL`],
/// NOLOGIN, exact text) may carry BYPASSRLS. Anything else is checked as usual.
pub(crate) fn refuse_dangerous_role_sql_compat(sql: &str) -> Result<(), OpsError> {
    refuse_dangerous_role_sql(&sql.replace(k2_root_proto::k2_auth::SERVICE_ROLE_BYPASS_SQL, ""))
}

/// Every SUPERUSER, CREATEDB, CREATEROLE, REPLICATION and BYPASSRLS in K2's
/// own role SQL must be the NO… form: whole words, with quoted names and
/// literals left out, so one `NOSUPERUSER` doesn't cover for a `SUPERUSER`
/// and a role may be called `app_bypassrls`.
pub(crate) fn refuse_dangerous_role_sql(sql: &str) -> Result<(), OpsError> {
    crate::db_roles::sql::check_own_sql(sql, false).map_err(|e| OpsError::Engine(e.hint))?;
    if sql.to_ascii_uppercase().contains("FORCE ROW LEVEL") {
        return Err(OpsError::Engine("internal: FORCE RLS is not v1".into()));
    }
    Ok(())
}


/// CREATE ROLE SQL — no SUPERUSER / CREATEDB / CREATEROLE / BYPASSRLS. The
/// password goes out as its SCRAM verifier, here and in
/// [`alter_role_password_sql`] and [`app_roles_sql`]; run with [`su_role_sql`].
pub fn create_role_sql(role: &str, password: &str) -> String {
    format!(
        "CREATE ROLE {role} LOGIN PASSWORD {pw} NOSUPERUSER NOCREATEDB NOCREATEROLE NOBYPASSRLS NOINHERIT;",
        role = pg_quote_ident(role),
        pw = pg_quote_literal(&crate::db_roles::sql::verifier(password)),
    )
}

/// Idempotent CREATE ROLE. A prior `k2 db grant` may have minted the
/// grantee's `ws_*_agent` role; a later `k2 db create` must not fail.
pub fn ensure_role_sql(role: &str, password: &str) -> String {
    let create = create_role_sql(role, password);
    // CREATE ROLE must keep its trailing semicolon so PL/pgSQL does not
    // parse EXCEPTION as a role option (AX41: "unrecognized role option").
    format!("DO $$\nBEGIN\n  {create}\nEXCEPTION WHEN duplicate_object THEN NULL;\nEND $$;")
}

/// Reset LOGIN + password on an existing role (grant-then-create). The
/// helper runs as postgres, so this never prints the password.
pub fn alter_role_password_sql(role: &str, password: &str) -> String {
    format!(
        "ALTER ROLE {role} WITH LOGIN PASSWORD {pw} NOSUPERUSER NOCREATEDB NOCREATEROLE NOBYPASSRLS NOINHERIT;",
        role = pg_quote_ident(role),
        pw = pg_quote_literal(&crate::db_roles::sql::verifier(password)),
    )
}

/// CREATE ROLE NOLOGIN for an owned `bind_role`. Membership GRANT is separate.
pub fn create_nologin_role_sql(role: &str) -> String {
    format!(
        "CREATE ROLE {role} NOLOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;",
        role = pg_quote_ident(role),
    )
}

/// SECURITY DEFINER helpers must be owned by the migrator, never by the
/// superuser that installs them. `CREATE OR REPLACE` keeps the owner (and
/// the grants), so every install runs this after the helpers.
///
/// It also settles who may run `k2.set_principal` / `k2.clear_principal`:
/// only the database's server login, `{db}_agent` (the login an App's own
/// server connects as: `k2 db dsn` / `k2 db run`; an App's own login from
/// `k2 app db connect` on a database its workspace owns inherits it), never
/// PUBLIC. Grantees (`ws_*_agent` of other workspaces), bind roles and the
/// migrator don't get it, and any other grantee loses it. Idempotent: on an
/// existing database (the boot pass, migrate, a move) the REVOKE takes
/// PUBLIC's grant away once. With no server login the grant is skipped
/// (the output says [`k2_root_proto::k2_db::SERVER_LOGIN_MISSING`]) and the
/// rest of the setup still runs.
///
/// `roles`: what the database's agent made there (K2's records). Those it
/// gave `set_principal` keep it, or the next start would take it away; its
/// owner role may read `k2.platform_roles()`. Each only with its mark.
pub(crate) fn k2_helper_owner_sql(db_name: &str, roles: &[crate::db_roles::record::Role]) -> String {
    let migrator = pg_quote_ident(&format!("{db_name}_migrator"));
    format!(
        "ALTER FUNCTION k2.skin_uid() OWNER TO {migrator};\n\
         ALTER FUNCTION k2.actor_info() OWNER TO {migrator};\n\
         ALTER FUNCTION k2.platform_roles() OWNER TO {migrator};\n{SUPERUSER_OWNED_SQL}{rights}{alone}",
        rights = k2_function_rights_sql(db_name, roles),
        // The owner role has no members; a restore K5 stopped in may have
        // left the migrator in it.
        alone = roles.iter().filter(|r| r.owner).map(|r| owner_has_no_members_sql(&r.pg_role, &format!("{db_name}_migrator"))).collect::<String>(),
    )
}

/// Who may run `k2.platform_roles()`, `k2.set_principal` and
/// `k2.clear_principal` in a database, and no one else.
pub(crate) fn k2_function_rights_sql(db_name: &str, roles: &[crate::db_roles::record::Role]) -> String {
    let marked = |f: fn(&crate::db_roles::record::Role) -> bool| roles.iter().filter(|r| f(r)).map(|r| r.marked()).collect::<Vec<_>>();
    let readers = [server_login_for(db_name), crate::db_roles::names::pg_name(db_name, "inspect")];
    format!(
        "{}{}",
        k2_root_proto::k2_db::platform_readers_sql(&readers, &marked(|r| r.owner)),
        k2_root_proto::k2_db::server_role_grant_sql(&server_login_for(db_name), &marked(|r| r.set_principal)),
    )
}

/// The database's server login (see [`k2_helper_owner_sql`]).
pub(crate) fn server_login_for(db_name: &str) -> String {
    format!("{db_name}_agent")
}

/// K2 never takes over a role an agent made for its database.
pub(super) fn refuse_agents_role(role: &str) -> Result<(), OpsError> {
    let held = crate::db_roles::record::holders_of(role).map_err(|e| OpsError::Engine(e.hint))?;
    match held.first() {
        Some(_) => Err(OpsError::Refused("name_not_free", format!("The name {role}, which {PRODUCT_NAME} needs here, is a role of a database on this server. Choose another name."))),
        None => Ok(()),
    }
}

/// The SQL (cluster superuser, database `postgres`) that makes or refreshes
/// an App's group and login roles on `db`. Idempotent: an existing login
/// gets the new password and K2's options again. The App uses the rights of
/// `inherit_from` and never acts as it.
pub fn app_roles_sql(db: &str, group: &str, login: &str, password: &str, inherit_from: &str) -> String {
    let (g, l) = (pg_quote_ident(group), pg_quote_ident(login));
    let opts = format!(
        "INHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS CONNECTION LIMIT {APP_LOGIN_CONNECTION_LIMIT}"
    );
    format!(
        "DO $k2app$\nBEGIN\n  CREATE ROLE {g} NOLOGIN INHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;\n\
         EXCEPTION WHEN duplicate_object THEN NULL;\nEND $k2app$;\n\
         ALTER ROLE {g} WITH NOLOGIN INHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;\n\
         DO $k2app$\nBEGIN\n  CREATE ROLE {l} LOGIN PASSWORD {pw} {opts};\n\
         EXCEPTION WHEN duplicate_object THEN NULL;\nEND $k2app$;\n\
         ALTER ROLE {l} WITH LOGIN PASSWORD {pw} {opts};\n\
         GRANT {g} TO {l} WITH INHERIT TRUE, SET TRUE;\n\
         GRANT {from} TO {g} WITH INHERIT TRUE, SET FALSE;\n\
         GRANT CONNECT ON DATABASE {d} TO {g};\n",
        pw = pg_quote_literal(&crate::db_roles::sql::verifier(password)),
        from = pg_quote_ident(inherit_from),
        d = pg_quote_ident(db),
    )
}

/// The SQL that takes an App's access to `db` away: each login stops
/// logging in and its open sessions end now; with `group_too` (the App's
/// last connection there) its group also loses the workspace role and
/// CONNECT. `drop`: the roles go too, where they own nothing.
pub(crate) fn app_roles_revoke_sql(db: &str, group: &str, logins: &[String], group_too: bool, drop: bool) -> String {
    let mut s = String::new();
    if group_too {
        s.push_str(&format!(
            "DO $k2app$\nDECLARE\n  m record;\nBEGIN\n  IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = {gl}) THEN\n\
             \x20   IF EXISTS (SELECT 1 FROM pg_database WHERE datname = {dl}) THEN\n\
             \x20     EXECUTE format('REVOKE CONNECT ON DATABASE %I FROM %I', {dl}, {gl});\n\
             \x20   END IF;\n\
             \x20   FOR m IN SELECT pg_get_userbyid(x.roleid) AS grp, pg_get_userbyid(x.grantor) AS gby FROM pg_auth_members x WHERE pg_get_userbyid(x.member) = {gl} LOOP\n\
             \x20     EXECUTE format('REVOKE %I FROM %I GRANTED BY %I CASCADE', m.grp, {gl}, m.gby);\n\
             \x20   END LOOP;\n\
             \x20 END IF;\nEND $k2app$;\n",
            gl = pg_quote_literal(group),
            dl = pg_quote_literal(db),
        ));
    }
    for l in logins {
        let ll = pg_quote_literal(l);
        s.push_str(&format!(
            "DO $k2app$\nBEGIN\n  IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = {ll}) THEN\n\
             \x20   EXECUTE format('ALTER ROLE %I NOLOGIN', {ll});\n\
             \x20 END IF;\nEND $k2app$;\n\
             SELECT count(pg_terminate_backend(pid)) FROM pg_stat_activity WHERE usename = {ll};\n"
        ));
    }
    if drop {
        for r in logins.iter().map(String::as_str).chain(group_too.then_some(group)) {
            s.push_str(&format!(
                "DO $k2app$BEGIN DROP ROLE IF EXISTS {q}; EXCEPTION WHEN dependent_objects_still_exist THEN \
                 RAISE WARNING 'k2: role % still holds objects; kept', {l}; END$k2app$;\n",
                q = pg_quote_ident(r),
                l = pg_quote_literal(r),
            ));
        }
    }
    s
}

/// Make (or refresh) the App's roles on `target` with `password` for its
/// login. Returns the database's cluster.
pub fn provision_app_roles(
    ops: &dyn SystemOps,
    target: &AppDbTarget,
    group: &str,
    login: &str,
    password: &str,
) -> Result<Cluster, OpsError> {
    require_running()?;
    refuse_if_moving(&target.name)?;
    let (_busy, row) = settle::changing(ops, &active_row_by_name(&target.name)?)?;
    if row.id != target.id || row.project_id != target.project_id {
        return Err(OpsError::Refused("db_changed", format!("{} changed while this waited for its turn. Nothing was changed. Look again and run it again if it still applies.", target.name)));
    }
    let cl = cluster::for_database(&target.id, &target.name).map_err(OpsError::NotReady)?;
    groups::settle_roles(ops, &row, &[])?;
    for own in [group, login] {
        refuse_agents_role(own)?;
    }
    let mut sql = app_roles_sql(&target.name, group, login, password, &target.inherit_from);
    // The time limits an agent set on this App's login come with a new one.
    sql.push_str(&crate::db_roles::steps::app_timeouts_sql(&target.id, &target.name, group, login, cl.major).map_err(|e| OpsError::Engine(e.hint))?);
    refuse_dangerous_role_sql(&sql)?;
    su_role_sql(ops, &cl, &sql)?;
    if target.owned {
        groups::bind_app(ops, &row, group)?;
    }
    Ok(cl)
}
