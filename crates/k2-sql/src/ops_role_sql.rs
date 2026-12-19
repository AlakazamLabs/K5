//! Role SQL guards: the refusal of a role statement that would grant
//! SUPERUSER, CREATEDB or BYPASSRLS (and the compat layer's one narrow
//! service_role allow).

use super::*;

/// [`refuse_dangerous_role_sql`] with one narrow allow: K2's own
/// `service_role` statement ([`k2_root_proto::k2_auth::SERVICE_ROLE_BYPASS_SQL`],
/// NOLOGIN, exact text) may carry BYPASSRLS. Anything else is checked as usual.
/// Stricter than the plain check, which passes any text that also says
/// NOBYPASSRLS somewhere: here every SUPERUSER, CREATEDB and BYPASSRLS in
/// the rest must be the NO… form.
pub(crate) fn refuse_dangerous_role_sql_compat(sql: &str) -> Result<(), OpsError> {
    let rest = sql.replace(k2_root_proto::k2_auth::SERVICE_ROLE_BYPASS_SQL, "");
    let up = rest.to_ascii_uppercase();
    for word in ["SUPERUSER", "CREATEDB", "BYPASSRLS", "CREATEROLE", "REPLICATION"] {
        if up.matches(word).count() > up.matches(&format!("NO{word}")).count() {
            return Err(OpsError::Engine(format!("internal: {} leaked into role SQL", word.to_ascii_lowercase())));
        }
    }
    refuse_dangerous_role_sql(&rest)
}

pub(crate) fn refuse_dangerous_role_sql(sql: &str) -> Result<(), OpsError> {
    let up = sql.to_ascii_uppercase();
    if up.contains("SUPERUSER") && !up.contains("NOSUPERUSER") {
        return Err(OpsError::Engine(
            "internal: superuser leaked into role SQL".into(),
        ));
    }
    if up.contains("CREATEDB") && !up.contains("NOCREATEDB") {
        return Err(OpsError::Engine(
            "internal: createdb leaked into role SQL".into(),
        ));
    }
    if up.contains("BYPASSRLS") && !up.contains("NOBYPASSRLS") {
        return Err(OpsError::Engine(
            "internal: bypassrls leaked into role SQL".into(),
        ));
    }
    if up.contains("FORCE ROW LEVEL") {
        return Err(OpsError::Engine("internal: FORCE RLS is not v1".into()));
    }
    Ok(())
}
